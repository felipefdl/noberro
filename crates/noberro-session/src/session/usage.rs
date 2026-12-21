//! What an open conversation has taken so far ([`crate::SessionEvent::Usage`]): its time, an estimate of its cost
//! from the provider's published prices ([`crate::provider::ProviderInfo::voice_prices`]), and an estimate of the
//! context the model holds.

use std::time::Duration;

use tokio::time::Instant;

use super::Usage;
use crate::provider::VoicePrices;
use crate::util::Task;

/// The running count of one conversation. Reset with the conversation.
#[derive(Default)]
pub(super) struct Meter {
  opened: Option<Instant>,
  /// The connection up now: since its `Ready`.
  up_since: Option<Instant>,
  /// Time the conversation's earlier connections were up.
  up: Duration,
  /// Text items the session had the provider create (typed text, follow-ups).
  texts: u32,
  /// The instructions the session last gave the provider, and the context it last added to them, with their
  /// characters.
  instructions: String,
  instructions_chars: usize,
  note: Option<String>,
  note_chars: usize,
  /// Reports the usage once a second.
  pub tick: Option<Task>,
}

impl Meter {
  pub fn open(&mut self) {
    self.opened = Some(Instant::now());
  }

  /// A connection became ready.
  pub fn up(&mut self) {
    self.up_since.get_or_insert_with(Instant::now);
  }

  /// The connection ended (dropped, rested, closed).
  pub fn down(&mut self) {
    if let Some(since) = self.up_since.take() {
      self.up += since.elapsed();
    }
  }

  /// The instructions the provider was given.
  pub fn instructions(&mut self, text: &str) {
    self.instructions_chars = text.chars().count();
    text.clone_into(&mut self.instructions);
  }

  /// The context the session last added to the instructions.
  pub fn note(&mut self, text: &str) {
    self.note_chars = text.chars().count();
    self.note = Some(text.to_owned());
  }

  /// The agent in front no longer belongs in the provider's context.
  pub fn clear_note(&mut self) {
    self.note = None;
    self.note_chars = 0;
  }

  /// What the provider was last given: its instructions and the latest context.
  pub fn given(&self) -> (&str, Option<&str>) {
    (&self.instructions, self.note.as_deref())
  }

  /// The characters the context estimate counts: what the provider was given plus `record`.
  pub const fn context_chars(&self, record: usize) -> usize {
    self.instructions_chars + self.note_chars + record
  }

  /// How long the conversation has been open.
  pub fn open_for(&self) -> Duration {
    self.opened.map_or(Duration::ZERO, |opened| opened.elapsed())
  }

  /// The session had the provider create a text item.
  pub const fn text(&mut self) {
    self.texts = self.texts.saturating_add(1);
  }

  /// The usage now. `prices` are the provider's ([`None`]: no cost); `record_chars` is the size of the running
  /// conversation record when the context is estimated from text ([`None`]: no estimate).
  pub fn usage(&self, prices: Option<VoicePrices>, record_chars: Option<usize>, resting: bool) -> Usage {
    let up = self.up + self.up_since.map_or(Duration::ZERO, |since| since.elapsed());
    let cost_usd = prices.map(|prices| {
      let minutes = up.as_secs_f64() / 60.0;
      let texts = f64::from(self.texts) * f64::from(prices.text_micro_usd);
      let micro = minutes.mul_add(f64::from(prices.minute_micro_usd), texts);
      micro / 1_000_000.0
    });
    let context_chars = record_chars.map(|record| u32::try_from(self.context_chars(record)).unwrap_or(u32::MAX));
    Usage {
      open: self.open_for(),
      connected: up,
      cost_usd,
      context_chars,
      context_window: None,
      resting,
    }
  }
}
