//! Background summaries use only the visible screen: reading history can scroll the person's window.

use std::cmp::Reverse;

use super::checks::{Snapshot, mark_of};
use super::{Agents, Mention, failed};
use crate::memory::Memory;
use crate::{overview, shape};

const KEPT_LINES: usize = 200;
const MATERIAL_CHARS: usize = 6_000;

impl Agents {
  /// The agents that exist now (not helpers), ignored ones too, most recently active first, each with its state.
  pub async fn agents_now(&self) -> Result<Vec<Mention>, String> {
    let snapshot = self.by_activity().await?;
    Ok(snapshot.agents.iter().map(Mention::of).collect())
  }

  /// [`Self::agents_now`] without the ignored agents: those to summarize in the background. Ignores hold as they do
  /// for `watch`: this neither ends one that ran out nor marks anything as reported.
  pub async fn agents_to_digest(&self) -> Result<Vec<Mention>, String> {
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

  /// Capture the bounded tail of an agent's visible screen, or `None` if it has no text.
  pub async fn digest_screen(&self, address: &str) -> Result<Option<String>, String> {
    let screen = self.hc.read(address, 0).await.map_err(|error| failed(&error))?;
    let tail = shape::screen_tail(&screen.text, KEPT_LINES, MATERIAL_CHARS);
    Ok((!tail.text.trim().is_empty()).then_some(tail.text))
  }
}
