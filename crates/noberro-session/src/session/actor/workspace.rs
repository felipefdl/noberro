//! One job per agent reads the visible answer for a report and, for a followed agent, has the text model review it.
//! A newer report replaces the job. An agent that is only being discussed gets the read without a model call.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::time::{Instant, timeout};

use super::super::digests;
use super::updates::Report;
use super::{Actor, Internal, LIVE_AGENTS_WAIT, Mention, RestState, Task, prompts};

const REVIEW_TIMEOUT: Duration = Duration::from_secs(50);
const CONCURRENCY: usize = 2;

/// What a followed agent's report needs to become news.
pub(super) struct Review {
  /// The watcher that supplied the report. A removed source's news cannot pass to a different set of tools.
  pub(super) source: Arc<str>,
  /// The report as the source wrote it: input for the review, never shown.
  pub(super) report: String,
  /// The agent's project has other agents.
  pub(super) shared: bool,
  /// The agent's follow as the review input states it, set when that input is built.
  pub(super) follow: Option<u64>,
}

struct Job {
  token: u64,
  /// `None` for an agent that is only being discussed: its terminal context is refreshed and nothing is told.
  review: Option<Review>,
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

  /// The job of `address` goes on for the agent's context alone: nothing it finds is told.
  pub(super) fn demote(&mut self, address: &str) {
    if let Some(job) = self.jobs.get_mut(address) {
      job.review = None;
    }
  }

  /// The job of `address`, if `token` is still its latest.
  fn take(&mut self, address: &str, token: u64) -> Option<Job> {
    if self.jobs.get(address)?.token != token {
      return None;
    }
    self.jobs.remove(address)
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

  /// Reads the agent's visible answer, replacing its job. With `review` the report then becomes news.
  pub(super) fn read_report(&mut self, agent: Mention, review: Option<Review>) {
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
    self.background.jobs.insert(
      address,
      Job {
        token,
        review,
        _task: task,
      },
    );
  }

  fn screen_read(&mut self, agent: Mention, token: u64, screen: Option<&str>) {
    let Some(job) = self.background.take(&agent.address, token) else {
      return;
    };
    let terminal = screen.map(|s| digests::tail(s, digests::DETAIL_CHARS));
    let answer = terminal.map(Arc::<str>::from);
    // Only an agent under discussion keeps the answer for follow-up questions.
    self.digests.answer(&agent, answer);
    let Some(mut review) = job.review else {
      return;
    };
    let Some(model) = self.text_model() else {
      self.reviewed(&agent, review, None);
      return;
    };
    let address = agent.address.clone();
    let language = self.config.profile.provider_settings().language_hint;
    review.follow = self.follows.version(&address);
    let input = prompts::update_input(&prompts::UpdateInput {
      agent: &agent,
      shared: review.shared,
      report: &review.report,
      // The review reads the whole answer. Only the conversation context keeps to its budget.
      terminal: screen.unwrap_or_default(),
      request: self.follows.request(&address),
      asked: self.follows.asked(&address),
      told: &self.follows.told(&address),
      language: language.as_deref(),
    });
    let captured = Instant::now();
    let has_screen = terminal.is_some();
    let permits = self.background.reviews.summaries.clone();
    let internal = self.internal.clone();
    let task = Task::spawn(async move {
      let report = bounded(
        permits,
        REVIEW_TIMEOUT,
        model.complete(prompts::UPDATE_INSTRUCTIONS, &input),
      )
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
    self.background.jobs.insert(
      address,
      Job {
        token,
        review: Some(review),
        _task: task,
      },
    );
  }

  fn summarized(&mut self, agent: Mention, token: u64, captured: Instant, has_screen: bool, report: Option<Report>) {
    let Some(job) = self.background.take(&agent.address, token) else {
      return;
    };
    if let Some(review) = job.review {
      self.reviewed(&agent, review, report.as_ref());
    }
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

  pub(super) fn select_topic(&mut self, address: &str) {
    if let Some(agent) = self.digests.agent(address).cloned() {
      self.digests.discuss(&agent, self.follows.request(address), false);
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
