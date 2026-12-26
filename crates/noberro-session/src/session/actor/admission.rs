//! What an accepted request does to the changes proposed before it. Speech nobody answered decides nothing here.

use super::{Actor, prompts};
use crate::tools::screen;

const OUT_OF_DATE: &str = "Not run: the person spoke or typed again before this ran. Follow their latest words, and make the call again only if they still want it.";

/// The person spoke or typed while the backend works. Its changes are declined until it can have read that.
#[derive(Default)]
pub(super) struct Correction {
  /// Empty until the words arrive.
  words: String,
  /// A declined call told the backend.
  reported: bool,
}

impl Correction {
  fn add(&mut self, text: &str) {
    if !self.words.is_empty() {
      self.words.push(' ');
    }
    self.words.push_str(text);
  }
}

impl Actor {
  pub(super) fn changes(&self, name: &str) -> bool {
    matches!(
      name,
      prompts::SET_TIMER
        | prompts::CANCEL_TIMER
        | prompts::TURN_ON_WATCH
        | prompts::TURN_OFF_WATCH
        | prompts::END_CONVERSATION
        | screen::LOOK_AT_SCREEN
        | screen::SHOW_SCREEN_TO_AGENT
    ) || self.registry.changes(name)
  }

  pub(super) fn declined_after_correction(&mut self, call_id: &str, name: &str) -> bool {
    if !self.changes(name) {
      return false;
    }
    let Some(correction) = &mut self.work.correction else {
      return false;
    };
    correction.reported = true;
    let output = if correction.words.is_empty() {
      OUT_OF_DATE.to_owned()
    } else {
      prompts::unconfirmed_call(&correction.words)
    };
    tracing::info!(%name, reason = "pending correction", "action declined");
    self.decline(call_id, name, output);
    true
  }

  pub(super) fn screen_request_missing(&mut self, call_id: &str, name: &str, arguments: &str) -> bool {
    if screen::quoted_request(name, arguments, &self.turns.asked) {
      return false;
    }
    tracing::info!(%name, reason = "missing current screen request", "action declined");
    self.decline(call_id, name, "Not run: the screen call needs complete arguments and an exact quote from the current request. If permission is unclear, ask the person. Never invent a quote.".to_owned());
    true
  }

  /// The person took the floor with a new request, whose words may still be on their way. Changes that have not
  /// started belong to an earlier one, and so does the work under way.
  pub(super) fn interrupt_work(&mut self) {
    if self.work.working {
      self.work.correction.get_or_insert_default().reported = false;
    }
    self.decline_unstarted();
  }

  /// The words of the request that interrupted. If the backend already answered its refusal, they reach it with that
  /// request.
  pub(super) fn word_correction(&mut self, text: &str) {
    if let Some(correction) = &mut self.work.correction {
      correction.add(text);
    }
  }

  /// A new request that came with its words.
  pub(super) fn supersede(&mut self, text: &str) {
    if self.work.working {
      let correction = self.work.correction.get_or_insert_default();
      correction.add(text);
      correction.reported = false;
    }
    self.decline_unstarted();
  }

  /// Declines the changes that still wait for their target or permission. Left to finish, a lookup could run the
  /// change of an earlier request after a later one was accepted.
  fn decline_unstarted(&mut self) {
    let resolving: Vec<String> = self
      .tools
      .iter()
      .filter(|(_, run)| run.unstarted() && self.changes(&run.name))
      .map(|(call_id, _)| call_id.clone())
      .collect();
    for call_id in resolving {
      if let Some(run) = self.tools.remove(&call_id)
        && !self.declined_after_correction(&call_id, &run.name)
      {
        tracing::info!(name = %run.name, reason = "newer request", "action declined");
        self.decline(&call_id, &run.name, OUT_OF_DATE.to_owned());
      }
    }
  }

  /// A response already on its way when the person interrupted cannot have seen the refusal.
  pub(super) fn backend_response_started(&mut self) {
    if self
      .work
      .correction
      .as_ref()
      .is_some_and(|correction| correction.reported)
    {
      self.work.correction = None;
    }
  }
}
