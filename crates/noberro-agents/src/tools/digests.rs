//! What a client needs to keep a short digest of each agent's work: the agents that exist now, and an agent's
//! visible screen cleaned for a summary. No model runs here; the client summarizes.

use std::cmp::Reverse;

use super::{Agents, Mention, failed};
use crate::{overview, shape};

/// Lines kept for a digest, from the end, after the screen is cleaned.
const KEPT_LINES: usize = 200;
/// Most characters of digest material, from the end.
const MATERIAL_CHARS: usize = 6_000;

impl Agents {
  /// The agents that exist now (not helpers), most recently active first, each with its state.
  pub async fn agents_now(&self) -> Result<Vec<Mention>, String> {
    let mut agents = self.snapshot().await.map_err(|error| failed(&error))?.agents;
    agents.sort_by_key(|agent| Reverse(overview::activity_ms(agent)));
    Ok(agents.iter().map(Mention::of).collect())
  }

  /// What the agent at `address` shows, for a summary of its work: its visible screen only (this runs in the
  /// background, and reading history scrolls a full-screen program in the person's window), the input box and
  /// status bars left out, the last [`MATERIAL_CHARS`] characters at most. `None` when nothing is on it.
  pub async fn digest_material(&self, address: &str) -> Result<Option<String>, String> {
    let terminal = self.hc.get(address).await.map_err(|error| failed(&error))?;
    let screen = self.hc.read(address, 0).await.map_err(|error| failed(&error))?;
    let tail = shape::screen_tail(&screen.text, terminal.status.is_some(), KEPT_LINES, MATERIAL_CHARS);
    Ok((!tail.text.trim().is_empty()).then_some(tail.text))
  }
}
