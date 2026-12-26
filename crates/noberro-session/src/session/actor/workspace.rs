//! Silent, local checks run independently of Watch. Both paths use the same bounded visible read;
//! Watch can speak about current work as soon as that read finishes, without waiting on a text model.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::time::{Instant, sleep, timeout, timeout_at};

use super::super::digests::{self, Evidence, Sample};
use super::{Actor, Internal, LIVE_AGENTS_WAIT, Mention, News, Report, RestState, Task, prompts};

const REFRESH: Duration = Duration::from_secs(120);
const MAX_REFRESH: usize = 12;
const REVIEW_TIMEOUT: Duration = Duration::from_secs(50);
const CONCURRENCY: usize = 2;

struct Monitor {
  source: Arc<str>,
  revision: u64,
  _task: Task,
}

#[derive(Clone, Copy)]
pub(super) enum Read {
  Refresh,
  Report { review: bool },
}

struct Job {
  token: u64,
  kind: Read,
  _task: Task,
}

impl Job {
  const fn report(&self) -> bool {
    matches!(self.kind, Read::Report { .. })
  }
}

/// Reviews have permits of their own so silent work can't delay an announcement.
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
  monitor: Option<Monitor>,
  jobs: HashMap<String, Job>,
  token: u64,
  /// When each agent last started work while a tool call ran, as a token.
  starts: HashMap<String, u64>,
  sweep: Lane,
  reviews: Lane,
}

impl Background {
  pub(super) const fn monitoring(&self) -> bool {
    self.monitor.is_some()
  }

  pub(super) fn reset(&mut self) {
    self.jobs.clear();
    self.starts.clear();
  }

  pub(super) fn cancel(&mut self, address: &str) {
    self.jobs.remove(address);
  }

  /// What a tool call records at launch, to compare with later starts.
  pub(super) const fn now(&self) -> u64 {
    self.token
  }

  fn started(&mut self, address: &str) {
    self.token += 1;
    self.starts.insert(address.to_owned(), self.token);
  }

  /// Watch can see a task start, and even finish summarizing it, before the tool that sent it returns.
  pub(super) fn started_since(&self, address: &str, launched: u64) -> bool {
    self.starts.get(address).is_some_and(|start| *start > launched)
  }

  const fn lane(&self, review: bool) -> &Lane {
    if review { &self.reviews } else { &self.sweep }
  }
}

/// A review's deadline includes the wait for a permit. Silent work gets the full limit once scheduled.
async fn bounded<T>(
  permits: Arc<Semaphore>,
  limit: Duration,
  review: bool,
  work: impl Future<Output = T> + Send,
) -> Option<T> {
  let deadline = Instant::now() + limit;
  let turn = permits.acquire_owned();
  let (_permit, deadline) = if review {
    (timeout_at(deadline, turn).await.ok()?.ok()?, deadline)
  } else {
    (turn.await.ok()?, Instant::now() + limit)
  };
  timeout_at(deadline, work).await.ok()
}

pub(super) enum Event {
  Listed {
    revision: u64,
    agents: Vec<Mention>,
  },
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
    sample: Sample,
    reviewed: bool,
    result: Result<String, String>,
  },
}

impl Actor {
  /// The same installed source survives opening, parking and closing voice and chat. Replacing
  /// the source cancels its work, including reads waiting for a permit.
  pub(super) fn sync_monitor(&mut self) {
    let source = self.registry.source("check_agents");
    if source.is_none()
      || self.background.monitor.as_ref().is_some_and(|monitor| {
        source
          .as_ref()
          .is_none_or(|source| source.key() != monitor.source.as_ref())
      })
    {
      self.background.monitor = None;
      self.background.reset();
      self.digests = super::Digests::default();
      self.touched.clear();
      self.recipients = super::permissions::Recipients::default();
    }
    let Some(source) = source else { return };
    if self.text_model().is_none() {
      self.background.monitor = None;
      self.background.jobs.retain(|_, job| job.report());
      return;
    }
    if self.background.monitoring() {
      return;
    }
    let revision = self.tool_revision;
    let internal = self.internal.clone();
    let key = Arc::from(source.key());
    let task = Task::spawn(async move {
      loop {
        let Some(listing) = source.agents_to_digest() else {
          return;
        };
        match timeout(LIVE_AGENTS_WAIT, listing).await {
          Ok(Ok(agents)) => {
            if internal
              .send(Internal::Workspace(Event::Listed { revision, agents }))
              .is_err()
            {
              return;
            }
          }
          Ok(Err(_)) => tracing::debug!("could not list agents for background context"),
          Err(_) => tracing::debug!("listing agents for background context timed out"),
        }
        // Never replay missed intervals after sleep.
        sleep(REFRESH).await;
      }
    });
    self.background.monitor = Some(Monitor {
      source: key,
      revision,
      _task: task,
    });
  }

  pub(super) fn workspace_event(&mut self, event: Event) {
    match event {
      Event::Started { source, agents } => {
        if self
          .background
          .monitor
          .as_ref()
          .is_some_and(|monitor| monitor.source == source)
        {
          if self.tools.is_empty() {
            self.background.starts.clear();
          } else {
            for agent in &agents {
              self.background.started(&agent.address);
            }
          }
          for agent in agents.into_iter().take(MAX_REFRESH) {
            if self.background.jobs.get(&agent.address).is_some_and(Job::report) {
              continue;
            }
            self.digests.invalidate(&agent.address);
            self.digests.answer(&agent, None);
            self.read_for_context(agent, Read::Refresh);
          }
        }
      }
      Event::Listed { revision, agents } => {
        if self
          .background
          .monitor
          .as_ref()
          .is_some_and(|monitor| monitor.revision == revision)
        {
          self.refresh_agents(agents, true);
        }
      }
      Event::Read { agent, token, screen } => self.screen_read(agent, token, screen.as_deref()),
      Event::Summarized {
        agent,
        token,
        sample,
        reviewed,
        result,
      } => {
        self.summarized(agent, token, sample, reviewed, result);
      }
    }
  }

  /// A state timestamp is not an output timestamp. Recheck a working terminal even if its state
  /// hasn't changed. Dormant agents need no read unless they are new, their state changed, or the
  /// conversation turned to one whose answer was never kept.
  pub(super) fn refresh_agents(&mut self, mut agents: Vec<Mention>, periodic: bool) {
    self.digests.retain(&agents);
    self
      .background
      .jobs
      .retain(|address, job| job.report() || agents.iter().any(|a| a.address == *address));
    if self.background.monitor.is_none() {
      return;
    }
    agents.retain(|agent| {
      !self.background.jobs.contains_key(&agent.address)
        && (periodic && agent.state == "working"
          || self
            .digests
            .agent(&agent.address)
            .map_or(periodic || agent.state == "working", |old| {
              old.state != agent.state || self.digests.needs_answer(&agent.address)
            }))
    });
    agents.sort_by_key(|agent| {
      (
        !self.digests.current(&agent.address),
        self.digests.last_check(agent),
        agent.state != "working",
      )
    });
    let count = agents.len().min(MAX_REFRESH);
    tracing::debug!(count, periodic, "checking visible agent output for background context");
    for agent in agents.into_iter().take(MAX_REFRESH) {
      self.read_for_context(agent, Read::Refresh);
    }
  }

  /// A report replaces a sweep, even when it stays silent. Only pending announcements get priority.
  pub(super) fn read_for_context(&mut self, agent: Mention, kind: Read) -> u64 {
    self.background.token += 1;
    let token = self.background.token;
    let address = agent.address.clone();
    self.digests.checking(&address, token);
    let registry = self.registry.clone();
    let internal = self.internal.clone();
    let review = matches!(kind, Read::Report { review: true });
    let reads = self.background.lane(review).reads.clone();
    let task = Task::spawn(async move {
      let read = registry.digest_material(&agent.address);
      let screen = bounded(reads, LIVE_AGENTS_WAIT, review, read)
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
        kind,
        _task: task,
      },
    );
    token
  }

  fn screen_read(&mut self, agent: Mention, token: u64, screen: Option<&str>) {
    let address = &agent.address;
    let Some(job) = self.background.jobs.get(address).filter(|job| job.token == token) else {
      return;
    };
    let kind = job.kind;
    let terminal = screen.map(|s| digests::tail(s, digests::DETAIL_CHARS));
    let hash = terminal.map(digests::fingerprint);
    if !job.report() && (terminal.is_none() || self.digests.unchanged(&agent, hash)) {
      if let Some(terminal) = terminal
        && self.digests.needs_answer(address)
      {
        self.digests.answer(&agent, Some(Arc::from(terminal)));
      }
      self.background.cancel(address);
      return;
    }
    let detailed = self.attach_answer(&agent, token, terminal);
    let Some(model) = self.text_model() else {
      self.background.cancel(address);
      self.reviewed(&agent, token, None);
      return;
    };
    let review = self
      .pending
      .iter()
      .find(|held| matches!(held.news, News::Reviewing(id) if id == token));
    let reviewed = review.is_some();
    let (instructions, input) = if let Some(held) = review {
      let instructions = if self.review_for_notification() {
        prompts::NOTIFICATION_INSTRUCTIONS
      } else {
        prompts::UPDATE_INSTRUCTIONS
      };
      let request = self.touched.get(address).and_then(Option::as_deref);
      let language = self.config.provider_settings().language_hint;
      (
        instructions,
        prompts::update_input(
          &agent,
          &held.update.text,
          terminal.unwrap_or_default(),
          request,
          language.as_deref(),
        ),
      )
    } else if let Some(terminal) = terminal {
      (prompts::DIGEST_INSTRUCTIONS, prompts::digest_input(&agent, terminal))
    } else {
      self.background.cancel(address);
      return;
    };
    let sample = Sample {
      captured: Instant::now(),
      fingerprint: hash,
    };
    let permits = self.background.lane(reviewed).summaries.clone();
    let internal = self.internal.clone();
    let address = address.clone();
    let task = Task::spawn(async move {
      let result = bounded(permits, REVIEW_TIMEOUT, reviewed, model.complete(instructions, &input))
        .await
        .unwrap_or_else(|| Err("background summary timed out".to_owned()));
      let _ = internal.send(Internal::Workspace(Event::Summarized {
        agent,
        token,
        sample,
        reviewed,
        result,
      }));
    });
    self.background.jobs.insert(
      address,
      Job {
        token,
        kind,
        _task: task,
      },
    );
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

  fn summarized(&mut self, agent: Mention, token: u64, sample: Sample, reviewed: bool, result: Result<String, String>) {
    let Some(job) = self
      .background
      .jobs
      .get(&agent.address)
      .filter(|job| job.token == token)
    else {
      return;
    };
    let periodic = !job.report();
    self.background.cancel(&agent.address);
    let result = if reviewed {
      let report =
        result.and_then(|text| Report::parse(&text).ok_or_else(|| "invalid agent update summary".to_owned()));
      self.reviewed(&agent, token, report.as_ref().ok());
      report.map(|report| report.digest)
    } else {
      result
    };
    let ms = sample.captured.elapsed().as_millis();
    match result {
      // Without a screen, an empty summary says nothing about the agent.
      Ok(text) if sample.fingerprint.is_some() || !text.trim().is_empty() => {
        let chars = self.digests.keep(agent, &text, sample);
        tracing::info!(chars, ms, periodic, "digest made");
      }
      Ok(_) => tracing::debug!(ms, "no agent work to summarize"),
      Err(_) => tracing::info!(ms, "could not summarize agent work"),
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
      if !self.background.jobs.contains_key(address) {
        self.read_for_context(agent, Read::Refresh);
      }
    }
  }

  /// A silent refresh is published only at a pause, never by waking a resting connection.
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
