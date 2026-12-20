//! Agent digests: a few sentences per agent about what its work is about, made in the background by the provider's
//! text model and put in the prompt of the next session, so a conversation starts knowing each agent's work. In
//! memory only.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Semaphore;

use crate::prompts::{self, DigestEntry};
use crate::tools::Mention;
use crate::util::Task;

/// Longest digest kept, in characters.
pub(super) const DIGEST_CHARS: usize = 250;
/// Digests made at once; the others wait their turn.
const CONCURRENCY: usize = 2;
/// Most agents digested when the agents are first watched.
pub(super) const SEED_MAX: usize = 12;
/// Longest prompt section of digests, in characters: twelve digests at [`DIGEST_CHARS`] fit with their headings.
const SECTION_CHARS: usize = 4_000;

struct Digest {
  /// The agent, as last seen: its activity time orders the section.
  agent: Mention,
  text: String,
}

pub(super) struct Digests {
  kept: HashMap<String, Digest>,
  /// Digests being made, by address: the token of the newest request and its task. A newer request drops (cancels)
  /// the older one.
  making: HashMap<String, (u64, Task)>,
  token: u64,
  permits: Arc<Semaphore>,
  /// The agents that existed when the agents were first watched were digested (once per session task).
  pub(super) seeded: bool,
}

impl Default for Digests {
  fn default() -> Self {
    Self {
      kept: HashMap::new(),
      making: HashMap::new(),
      token: 0,
      permits: Arc::new(Semaphore::new(CONCURRENCY)),
      seeded: false,
    }
  }
}

impl Digests {
  /// Limits how many digests are made at once.
  pub(super) fn permits(&self) -> Arc<Semaphore> {
    self.permits.clone()
  }

  /// A token for a new request.
  pub(super) const fn next_token(&mut self) -> u64 {
    self.token += 1;
    self.token
  }

  /// `task` makes the digest of `address` for request `token`, in place of any older request.
  pub(super) fn making(&mut self, address: String, token: u64, task: Task) {
    self.making.insert(address, (token, task));
  }

  /// Whether `address` has a digest or one is being made.
  pub(super) fn has(&self, address: &str) -> bool {
    self.kept.contains_key(address) || self.making.contains_key(address)
  }

  /// Request `token` for `address` is done: false when a newer request replaced it.
  pub(super) fn done(&mut self, address: &str, token: u64) -> bool {
    if self.making.get(address).is_none_or(|(newest, _)| *newest != token) {
      return false;
    }
    self.making.remove(address);
    true
  }

  /// Keeps `text` as the digest of `agent`, capped at [`DIGEST_CHARS`]; returns its length in characters.
  pub(super) fn keep(&mut self, mut agent: Mention, text: &str) -> usize {
    if agent.active_ms.is_none() {
      // An activity time seen before still holds.
      agent.active_ms = self.kept.get(&agent.address).and_then(|digest| digest.agent.active_ms);
    }
    let text = prompts::shorten(text.trim(), DIGEST_CHARS);
    let chars = text.chars().count();
    self.kept.insert(agent.address.clone(), Digest { agent, text });
    chars
  }

  /// `agent` was seen again: its digest takes its latest activity time.
  pub(super) fn seen(&mut self, agent: &Mention) {
    if let Some(digest) = self.kept.get_mut(&agent.address)
      && agent.active_ms.is_some()
    {
      digest.agent.active_ms = agent.active_ms;
    }
  }

  /// `live` are the agents that exist: the digests of others are dropped, and the rest take their activity times.
  pub(super) fn retain(&mut self, live: &[Mention]) {
    self
      .kept
      .retain(|address, _| live.iter().any(|agent| agent.address == *address));
    for agent in live {
      self.seen(agent);
    }
  }

  pub(super) fn is_empty(&self) -> bool {
    self.kept.is_empty()
  }

  /// The prompt section, the most recently active agents first, at most [`SECTION_CHARS`].
  pub(super) fn section(&self) -> Option<String> {
    let mut digests: Vec<&Digest> = self.kept.values().collect();
    digests.sort_by_key(|digest| std::cmp::Reverse(digest.agent.active_ms));
    let now_ms = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |now| u64::try_from(now.as_millis()).unwrap_or(u64::MAX));
    let entries: Vec<DigestEntry> = digests
      .into_iter()
      .map(|digest| DigestEntry {
        project: digest.agent.project.clone(),
        address: digest.agent.address.clone(),
        age: digest
          .agent
          .active_ms
          .map(|active| age(Duration::from_millis(now_ms.saturating_sub(active)))),
        text: digest.text.clone(),
      })
      .collect();
    prompts::digests_section(&entries, SECTION_CHARS)
  }
}

/// How long ago, in words: "just now", "12 min ago", "3 h ago", "2 days ago".
fn age(elapsed: Duration) -> String {
  let minutes = elapsed.as_secs() / 60;
  match minutes {
    0 => "just now".to_owned(),
    1..60 => format!("{minutes} min ago"),
    60..1440 => format!("{} h ago", minutes / 60),
    _ => format!("{} days ago", minutes / 1440),
  }
}
