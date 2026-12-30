//! Read the visible answer for a report. Watch can speak as soon as the read finishes, before the review returns.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::time::{Instant, timeout};

use super::super::digests::{self, Evidence};
use super::{Actor, Internal, LIVE_AGENTS_WAIT, Mention, News, Report, RestState, Task, prompts};

const REVIEW_TIMEOUT: Duration = Duration::from_secs(50);
const CONCURRENCY: usize = 2;

struct Job {
  token: u64,
  _task: Task,
}

struct Lane {
  reads: Arc<Semaphore>,
  summaries: Arc<Semaphore>,
}

impl Default for Lane {
  fn default() -> Self {
    Self {
      reads: Arc::new(Semaphore::new(CONCURRENCY)),
      summaries: Arc::new(Semaphore::new(CONCURRENCY)),
    }
  }
}

#[derive(Default)]
pub(super) struct Background {
  jobs: HashMap<String, Job>,
  token: u64,
  reviews: Lane,
}

impl Background {
  pub(super) fn reset(&mut self) {
    self.jobs.clear();
  }

  pub(super) fn cancel(&mut self, address: &str) {
    self.jobs.remove(address);
  }
}

/// The deadline includes time waiting for a permit.
async fn bounded<T>(permits: Arc<Semaphore>, limit: Duration, work: impl Future<Output = T> + Send) -> Option<T> {
  timeout(limit, async {
    let _permit = permits.acquire().await.ok()?;
    Some(work.await)
  })
  .await
  .ok()?
}

pub(super) enum Event {
  Started {
    source: Arc<str>,
    agents: Vec<Mention>,
  },
  Read {
    agent: Mention,
    token: u64,
    screen: Option<String>,
  },
  Summarized {
    agent: Mention,
    token: u64,
    captured: Instant,
    has_screen: bool,
    report: Option<Report>,
  },
}

impl Actor {
  pub(super) fn workspace_event(&mut self, event: Event) {
    match event {
      Event::Started { source, agents } => {
        if self.current_watch(&source)
          && self
            .registry
            .source("check_agents")
            .is_some_and(|agents| agents.key() == source.as_ref())
        {
          for agent in agents {
            if !self.background.jobs.contains_key(&agent.address) {
              self.digests.invalidate(&agent.address);
              self.digests.answer(&agent, None);
            }
          }
        }
      }
      Event::Read { agent, token, screen } => self.screen_read(agent, token, screen.as_deref()),
      Event::Summarized {
        agent,
        token,
        captured,
        has_screen,
        report,
      } => {
        self.summarized(agent, token, captured, has_screen, report);
      }
    }
  }

  pub(super) fn read_report(&mut self, agent: Mention) -> u64 {
    self.background.token += 1;
    let token = self.background.token;
    let address = agent.address.clone();
    let registry = self.registry.clone();
    let internal = self.internal.clone();
    let reads = self.background.reviews.reads.clone();
    let task = Task::spawn(async move {
      let read = registry.digest_material(&agent.address);
      let screen = bounded(reads, LIVE_AGENTS_WAIT, read)
        .await
        .and_then(Result::ok)
        .flatten()
        .filter(|s| !s.trim().is_empty());
      let _ = internal.send(Internal::Workspace(Event::Read { agent, token, screen }));
    });
    self.background.jobs.insert(address, Job { token, _task: task });
    token
  }

  fn screen_read(&mut self, agent: Mention, token: u64, screen: Option<&str>) {
    let address = &agent.address;
    if self.background.jobs.get(address).is_none_or(|job| job.token != token) {
      return;
    }
    let terminal = screen.map(|s| digests::tail(s, digests::DETAIL_CHARS));
    let detailed = self.attach_answer(&agent, token, terminal);
    let Some(model) = self.text_model() else {
      self.background.cancel(address);
      self.reviewed(&agent, token, None);
      return;
    };
    let Some(held) = self
      .pending
      .iter()
      .find(|held| matches!(held.news, News::Reviewing(id) if id == token))
    else {
      self.background.cancel(address);
      return;
    };
    let instructions = if self.review_for_notification() {
      prompts::NOTIFICATION_INSTRUCTIONS
    } else {
      prompts::UPDATE_INSTRUCTIONS
    };
    let request = self.touched.get(address).and_then(Option::as_deref);
    let language = self.config.profile.provider_settings().language_hint;
    let input = prompts::update_input(
      &agent,
      &held.update.text,
      terminal.unwrap_or_default(),
      request,
      language.as_deref(),
    );
    let captured = Instant::now();
    let has_screen = terminal.is_some();
    let permits = self.background.reviews.summaries.clone();
    let internal = self.internal.clone();
    let address = address.clone();
    let task = Task::spawn(async move {
      let report = bounded(permits, REVIEW_TIMEOUT, model.complete(instructions, &input))
        .await
        .and_then(Result::ok)
        .and_then(|text| Report::parse(&text));
      let _ = internal.send(Internal::Workspace(Event::Summarized {
        agent,
        token,
        captured,
        has_screen,
        report,
      }));
    });
    self.background.jobs.insert(address, Job { token, _task: task });
    if detailed && self.watch {
      tracing::debug!(
        has_answer = terminal.is_some(),
        "agent answer ready for the conversation"
      );
      self.dispatch_updates();
    }
  }

  /// Once the local read returns, Watch can speak even while a slower background review runs.
  fn attach_answer(&mut self, agent: &Mention, token: u64, terminal: Option<&str>) -> bool {
    let address = &agent.address;
    let mut held = self
      .pending
      .iter_mut()
      .find(|held| matches!(held.news, News::Reading(id) | News::Reviewing(id) if id == token));
    let detailed = held.as_ref().is_some_and(|h| h.detail.is_some());
    if detailed || self.digests.discussing(address) {
      let answer = terminal.map(Arc::<str>::from);
      self.digests.answer(agent, answer.clone());
      if let Some(held) = held.as_mut() {
        held.news = News::Reviewing(token);
        if let Some(detail) = &mut held.detail {
          detail.terminal = answer;
        }
      }
    }
    detailed
  }

  fn summarized(&mut self, agent: Mention, token: u64, captured: Instant, has_screen: bool, report: Option<Report>) {
    if self
      .background
      .jobs
      .get(&agent.address)
      .is_none_or(|job| job.token != token)
    {
      return;
    }
    self.background.cancel(&agent.address);
    self.reviewed(&agent, token, report.as_ref());
    let ms = captured.elapsed().as_millis();
    if let Some(report) = report {
      if !has_screen && report.digest.trim().is_empty() {
        return;
      }
      let chars = self.digests.keep(agent, &report.digest, captured);
      tracing::info!(chars, ms, "digest made");
    } else {
      tracing::info!(ms, "could not review agent report");
    }
  }

  /// Work the person assigned stays relevant even if they move to another agent while waiting.
  /// Merely hearing an announcement does not give its next report this treatment.
  pub(super) fn evidence_for(&self, agent: &Mention) -> Option<Evidence> {
    let request = self.touched.get(&agent.address).and_then(Option::as_deref);
    (request.is_some() || self.digests.current(&agent.address)).then(|| Evidence {
      request: request.map(Arc::from),
      terminal: None,
    })
  }

  pub(super) fn select_topic(&mut self, address: &str) {
    if let Some(agent) = self.digests.agent(address).cloned() {
      let request = self.touched.get(address).and_then(Option::as_deref);
      self.digests.discuss(&agent, request, false);
    }
  }

  /// Publish report context only at a pause, never by waking a resting connection.
  pub(super) fn publish_context(&mut self) {
    if self.digests.changed()
      && self.chat.is_none()
      && self.turns.offered.check_agents
      && matches!(self.turns.rest.state, RestState::Awake)
      && !self.turn_in_progress()
      && let Some(provider) = self.provider.clone()
    {
      provider.update_tools(self.tool_update());
    }
  }
}
