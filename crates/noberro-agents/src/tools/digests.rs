//! Reports and timers read an agent's last answer without ever scrolling the person's window. hc scrolls only a
//! full-screen program, and only when it is not working, so a history read is asked only of a terminal known to
//! answer from scrollback. Every other terminal gives its visible screen.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use super::checks::{FETCH_BOUND, Snapshot, mark_of};
use super::{Agents, Mention, failed};
use crate::memory::Memory;
use crate::{overview, shape};

/// Enough lines and characters for a long answer to fit whole.
const KEPT_LINES: usize = 600;
const MATERIAL_CHARS: usize = 20_000;
/// Raw history asked for beside the screen: padding and blank rows leave fewer lines than this.
const HISTORY_LINES: u32 = 800;

/// How a terminal answers a history read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum History {
  /// Being asked.
  Probing,
  /// From its scrollback: free to read.
  Scrollback,
  /// By scrolling the program, or not at all: never asked.
  Scrolls,
}

/// What is known about the terminals' history, by address. Learned only from reads that cannot scroll.
#[derive(Default)]
pub(super) struct Scrollback(Mutex<HashMap<String, History>>);

impl Scrollback {
  fn known(&self) -> std::sync::MutexGuard<'_, HashMap<String, History>> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Whether nothing was known about `address`, which is now being asked.
  fn begin(&self, address: &str) -> bool {
    let mut known = self.known();
    if known.contains_key(address) {
      return false;
    }
    known.insert(address.to_owned(), History::Probing);
    true
  }

  /// What a probe found, or `None` when it failed and the next poll may ask again.
  fn learned(&self, address: &str, scrollback: Option<bool>) {
    let mut known = self.known();
    match scrollback {
      Some(true) => known.insert(address.to_owned(), History::Scrollback),
      Some(false) => known.insert(address.to_owned(), History::Scrolls),
      None => known.remove(address),
    };
  }

  fn reads_history(&self, address: &str) -> bool {
    self.known().get(address) == Some(&History::Scrollback)
  }
}

impl Agents {
  /// The agents that exist now (not helpers), ignored ones too, most recently active first, each with its state.
  pub async fn agents_now(&self) -> Result<Vec<Mention>, String> {
    let snapshot = self.by_activity().await?;
    Ok(snapshot.agents.iter().map(Mention::of).collect())
  }

  /// Agents whose reports the conversation can keep. Apply Watch's exclusions without ending an expired
  /// ignore or marking anything as reported.
  pub async fn agents_for_reports(&self) -> Result<Vec<Mention>, String> {
    let Snapshot { core, agents, .. } = self.by_activity().await?;
    let memory = self.memory().load();
    let shown = agents
      .iter()
      .filter(|agent| !memory.hides(&Memory::key(&core, &agent.address), &mark_of(agent)));
    Ok(shown.map(Mention::of).collect())
  }

  /// The snapshot with its agents most recently active first.
  async fn by_activity(&self) -> Result<Snapshot, String> {
    let mut snapshot = self.snapshot().await.map_err(|error| failed(&error))?;
    snapshot
      .agents
      .sort_by_key(|agent| Reverse(overview::activity_ms(agent)));
    Ok(snapshot)
  }

  /// Asks each working agent nothing is known about, in the background, how it answers a history read. hc never
  /// scrolls a working program, so the question cannot move the person's window. Nobody waits for the answer.
  pub(super) fn learn_scrollback(&self, snapshot: &Snapshot) {
    for agent in &snapshot.agents {
      if mark_of(agent).state != "working" || !self.scrollback.begin(&agent.address) {
        continue;
      }
      let (hc, scrollback, address) = (self.hc.clone(), self.scrollback.clone(), agent.address.clone());
      tokio::spawn(async move {
        let read = tokio::time::timeout(FETCH_BOUND, hc.read(&address, 1)).await;
        let found = read
          .ok()
          .and_then(Result::ok)
          .map(|read| read.how.as_deref() == Some("history"));
        scrollback.learned(&address, found);
      });
    }
  }

  /// Capture the bounded end of an agent's last answer, or `None` if it shows no text: with its history when the
  /// terminal is known to answer from scrollback, else its visible screen alone.
  pub async fn digest_screen(&self, address: &str) -> Result<Option<String>, String> {
    let history = self.scrollback.reads_history(address);
    let lines = if history { HISTORY_LINES } else { 0 };
    let read = self.hc.read(address, lines).await.map_err(|error| failed(&error))?;
    if history && read.how.as_deref() == Some("stitched") {
      // The program was scrolled to answer. Never ask it for history again.
      self.scrollback.learned(address, Some(false));
    }
    let tail = shape::screen_tail(&read.text, KEPT_LINES, MATERIAL_CHARS);
    Ok((!tail.text.trim().is_empty()).then_some(tail.text))
  }
}
