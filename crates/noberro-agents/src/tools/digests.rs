//! Background summaries use only the visible screen: reading history can scroll the person's window.

use std::cmp::Reverse;

use super::{Agents, Mention, failed};
use crate::{overview, shape};

const KEPT_LINES: usize = 200;
const MATERIAL_CHARS: usize = 6_000;

impl Agents {
  /// The agents that exist now (not helpers), most recently active first, each with its state.
  pub async fn agents_now(&self) -> Result<Vec<Mention>, String> {
    let mut agents = self.snapshot().await.map_err(|error| failed(&error))?.agents;
    agents.sort_by_key(|agent| Reverse(overview::activity_ms(agent)));
    Ok(agents.iter().map(Mention::of).collect())
  }

  /// Capture the bounded tail of an agent's visible screen, or `None` if it has no text.
  pub async fn digest_screen(&self, address: &str) -> Result<Option<String>, String> {
    let screen = self.hc.read(address, 0).await.map_err(|error| failed(&error))?;
    let tail = shape::screen_tail(&screen.text, KEPT_LINES, MATERIAL_CHARS);
    Ok((!tail.text.trim().is_empty()).then_some(tail.text))
  }
}
