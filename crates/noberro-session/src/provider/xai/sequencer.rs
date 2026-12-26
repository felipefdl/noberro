//! The one ordered queue of a realtime conversation: function outputs, user text and follow-ups, and
//! `response.create`, sent only when it is safe.
//!
//! Items wait while the connection is down. Function outputs go out as soon as it is ready. Messages and
//! `response.create` wait for all outputs and for any response to finish. The server ignores text added during
//! speech, so they also wait for its answer to the spoken turn or a short pause if it never answers. While the client
//! works through events it held back, they wait until it is caught up.
//!
//! A conversation that is abandoned takes its function calls with it: their results go to the next one as messages.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::prompts;

#[derive(Debug, Default)]
enum Link {
  #[default]
  Down,
  Ready,
  /// Ready, but events the server already sent are still to be handled: the turn state here is behind.
  CatchingUp,
}

#[derive(Debug, Default)]
enum Speech {
  #[default]
  Idle,
  Speaking,
  /// Speech stopped. Give the server time to start its own answer.
  Settling,
}

/// Where items added by the app stand in relation to the server's response.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Items {
  #[default]
  None,
  /// We sent `response.create`, but its response has not started yet.
  Requested,
  /// The server can answer the items, possibly along with a spoken request.
  InContext,
}

#[derive(Debug)]
struct Answerable {
  /// The value of `results_taken` before this result.
  position: u64,
  name: String,
  output: String,
}

#[derive(Debug, Default)]
pub struct Sequencer {
  link: Link,
  /// Function calls of the current turn still waiting for an output, with the function's name.
  pending_calls: HashMap<String, String>,
  /// Calls this conversation made on an earlier connection. It still takes their outputs by id.
  earlier_calls: HashMap<String, String>,
  /// Calls of an abandoned conversation. No other conversation knows their ids.
  orphans: HashMap<String, String>,
  /// Results this conversation has not answered yet, oldest first.
  results: Vec<Answerable>,
  /// Results that ask for an answer, taken so far. Only grows.
  results_taken: u64,
  /// How many of `results`, from the first, the response in flight can answer.
  in_context: usize,
  response_in_progress: bool,
  /// Items were added that the model has not answered yet; sent as `response.create` once safe.
  response_owed: bool,
  items: Items,
  speech: Speech,
  /// Items created while the connection was down, sent once the resumed session is ready.
  outbox: Vec<Value>,
  /// User text and app follow-ups, added only between responses. Survives reconnects.
  queued: Vec<String>,
}

impl Sequencer {
  pub const fn is_ready(&self) -> bool {
    !matches!(self.link, Link::Down)
  }

  pub(super) fn pending_work(&self) -> bool {
    !self.pending_calls.is_empty() || self.response_owed || !matches!(self.items, Items::None)
  }

  /// The connection ended: the turn state of that connection is gone, held work stays. With `abandon` the next
  /// connection starts a new conversation, so results this one has not answered go there as messages.
  pub fn reset(&mut self, abandon: bool) {
    self.link = Link::Down;
    self.in_context = 0;
    self.earlier_calls.extend(self.pending_calls.drain());
    if abandon {
      self.orphans.extend(self.earlier_calls.drain());
      self.outbox.clear();
      let results = self.results.drain(..);
      self.queued.splice(
        ..0,
        results.map(|result| prompts::orphaned_result(&result.name, &result.output)),
      );
    }
    self.response_in_progress = false;
    self.speech = Speech::Idle;
    self.items = Items::None;
  }

  pub fn ready(&mut self) -> Vec<Value> {
    self.link = Link::Ready;
    self.pump()
  }

  /// Holds messages and `response.create` until [`Sequencer::caught_up`]; function outputs still go out. Does nothing
  /// while the connection is down.
  pub(super) const fn defer_messages(&mut self) {
    if self.is_ready() {
      self.link = Link::CatchingUp;
    }
  }

  /// Every event the server sent has been handled: returns what the turn state now lets go out.
  pub(super) fn caught_up(&mut self) -> Vec<Value> {
    if self.is_ready() {
      self.link = Link::Ready;
    }
    self.pump()
  }

  pub fn queue_message(&mut self, text: String) -> Vec<Value> {
    self.queued.push(text);
    self.pump()
  }

  pub fn function_called(&mut self, call_id: &str, name: &str) {
    self.pending_calls.insert(call_id.to_owned(), name.to_owned());
  }

  pub fn function_output(&mut self, call_id: &str, output: impl Into<String>) -> Vec<Value> {
    self.output(call_id, output.into(), true)
  }

  /// A function output that asks for no answer: the call ends the conversation.
  pub fn function_acknowledged(&mut self, call_id: &str, output: impl Into<String>) -> Vec<Value> {
    self.output(call_id, output.into(), false)
  }

  fn output(&mut self, call_id: &str, output: String, answer: bool) -> Vec<Value> {
    if let Some(name) = self.orphans.remove(call_id) {
      if answer {
        tracing::info!(
          provider = "xai",
          decision = "resend",
          reason = "the conversation that asked for this result was abandoned",
          "voice recovery"
        );
        self.queued.push(prompts::orphaned_result(&name, &output));
      }
      return self.pump();
    }
    let item = json!({"type": "function_call_output", "call_id": call_id, "output": output});
    let mut out = Vec::new();
    if self.is_ready() {
      out.push(item_create(item));
    } else {
      self.outbox.push(item);
    }
    let name = self
      .pending_calls
      .remove(call_id)
      .or_else(|| self.earlier_calls.remove(call_id));
    if answer && let Some(name) = name {
      self.results.push(Answerable {
        position: self.results_taken,
        name,
        output,
      });
      self.results_taken += 1;
    }
    if answer && self.pending_calls.is_empty() {
      self.response_owed = true;
    }
    out.extend(self.pump());
    out
  }

  /// Marks which results were taken so far. Read it when `response.created` arrives, for
  /// [`Sequencer::response_created_at`].
  pub(super) const fn result_cursor(&self) -> u64 {
    self.results_taken
  }

  /// A response started; `cursor` is [`Sequencer::result_cursor`] from when its event arrived. The response cannot
  /// answer results taken since, so those stay owed. Returns whether it is one this queue asked for, not the server's
  /// own answer to speech.
  pub(super) fn response_created_at(&mut self, cursor: u64) -> bool {
    self.clear_settling();
    self.response_in_progress = true;
    self.in_context = self.results.partition_point(|result| result.position < cursor);
    // Items already added are in this response's context.
    let ours = matches!(self.items, Items::Requested);
    if ours || self.response_owed {
      self.items = Items::InContext;
    }
    self.response_owed &= self.in_context < self.results.len();
    ours
  }

  /// The response in flight ended with nothing said or called; `to_speech` when it was the server's answer to
  /// speech. The items it was to answer are owed again if speech is why: the model ignored that speech, or it cut the
  /// response off. Returns whether they are. Call before [`Sequencer::response_done`].
  pub const fn unanswered(&mut self, to_speech: bool) -> bool {
    let ignored = to_speech || !matches!(self.speech, Speech::Idle);
    if ignored {
      self.in_context = 0;
    }
    let again = ignored && !matches!(self.items, Items::None);
    if again {
      self.response_owed = true;
    }
    again
  }

  pub fn response_done(&mut self) -> Vec<Value> {
    self.response_in_progress = false;
    self.items = Items::None;
    self.results.drain(..std::mem::take(&mut self.in_context));
    self.pump()
  }

  pub const fn speech_started(&mut self) {
    self.speech = Speech::Speaking;
  }

  pub const fn speech_stopped(&mut self) {
    self.speech = Speech::Settling;
    // A requested response starts well within an utterance. This one never did, so the next is the server's.
    if matches!(self.items, Items::Requested) {
      self.items = Items::InContext;
    }
  }

  const fn clear_settling(&mut self) {
    if matches!(self.speech, Speech::Settling) {
      self.speech = Speech::Idle;
    }
  }

  pub fn settled(&mut self) -> Vec<Value> {
    self.clear_settling();
    self.pump()
  }

  /// What is safe to send now.
  fn pump(&mut self) -> Vec<Value> {
    if !self.is_ready() {
      return Vec::new();
    }
    let mut out: Vec<Value> = self.outbox.drain(..).map(item_create).collect();
    if matches!(self.link, Link::CatchingUp)
      || self.response_in_progress
      || !self.pending_calls.is_empty()
      || !matches!(self.speech, Speech::Idle)
    {
      return out;
    }
    for text in self.queued.drain(..) {
      out.push(item_create(json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
      })));
      self.response_owed = true;
    }
    if !self.response_owed {
      return out;
    }
    self.response_owed = false;
    self.items = Items::Requested;
    out.push(json!({"type": "response.create"}));
    out
  }
}

fn item_create(item: Value) -> Value {
  let mut event = serde_json::Map::new();
  event.insert("type".to_owned(), Value::String("conversation.item.create".to_owned()));
  event.insert("item".to_owned(), item);
  Value::Object(event)
}

#[cfg(test)]
mod tests {
  use super::*;

  impl Sequencer {
    /// A response whose event is handled as it arrives.
    fn response_created(&mut self) -> bool {
      self.response_created_at(self.result_cursor())
    }
  }

  const NONE: [&str; 0] = [];

  fn kinds(out: &[Value]) -> Vec<String> {
    out
      .iter()
      .map(|event| {
        let kind = event["type"].as_str().unwrap();
        event["item"]["type"]
          .as_str()
          .map_or_else(|| kind.to_owned(), |item| format!("{kind}:{item}"))
      })
      .collect()
  }

  fn message(out: &[Value]) -> &str {
    out[0]["item"]["content"][0]["text"].as_str().unwrap()
  }

  fn ready() -> Sequencer {
    let mut sequencer = Sequencer::default();
    assert_eq!(kinds(&sequencer.ready()), NONE);
    sequencer
  }

  #[test]
  fn text_goes_out_with_a_response_when_idle() {
    let mut s = ready();
    assert_eq!(
      kinds(&s.queue_message("hi".to_owned())),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn text_waits_for_the_response_in_flight() {
    let mut s = ready();
    s.response_created();
    assert_eq!(kinds(&s.queue_message("later".to_owned())), NONE);
    assert_eq!(
      kinds(&s.response_done()),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn text_never_splits_a_function_call_from_its_output() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "list_agents");
    s.function_called("c2", "list_agents");
    assert_eq!(kinds(&s.response_done()), NONE, "outputs missing: nothing goes out");
    assert_eq!(kinds(&s.queue_message("follow".to_owned())), NONE);
    assert_eq!(
      kinds(&s.function_output("c1", "one")),
      ["conversation.item.create:function_call_output"]
    );
    assert_eq!(
      kinds(&s.function_output("c2", "two")),
      [
        "conversation.item.create:function_call_output",
        "conversation.item.create:message",
        "response.create"
      ]
    );
  }

  #[test]
  fn a_function_output_during_a_response_is_answered_after_it() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "list_agents");
    assert_eq!(
      kinds(&s.function_output("c1", "x")),
      ["conversation.item.create:function_call_output"]
    );
    assert_eq!(kinds(&s.response_done()), ["response.create"]);
    s.response_created();
    assert_eq!(kinds(&s.response_done()), NONE, "the owed response was sent once");
  }

  #[test]
  fn an_acknowledged_output_asks_for_no_answer() {
    let mut s = ready();
    s.response_created();
    s.function_called("end", "end_conversation");
    assert_eq!(
      kinds(&s.function_acknowledged("end", "Ending.")),
      ["conversation.item.create:function_call_output"]
    );
    assert_eq!(kinds(&s.response_done()), NONE);
  }

  #[test]
  fn an_owed_response_waits_while_the_user_speaks() {
    let mut s = ready();
    s.function_called("c1", "list_agents");
    s.speech_started();
    assert_eq!(
      kinds(&s.function_output("c1", "done")),
      ["conversation.item.create:function_call_output"]
    );
    s.speech_stopped();
    assert_eq!(kinds(&s.pump()), NONE);
    assert_eq!(kinds(&s.settled()), ["response.create"]);
  }

  #[test]
  fn an_earlier_response_ending_during_speech_does_not_release_text() {
    let mut s = ready();
    s.speech_started();
    s.response_created();
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    assert_eq!(kinds(&s.response_done()), NONE);
    s.speech_stopped();
    assert_eq!(
      kinds(&s.settled()),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn the_server_answering_the_turn_covers_owed_items() {
    let mut s = ready();
    s.function_called("c1", "list_agents");
    s.speech_started();
    s.speech_stopped();
    assert_eq!(
      kinds(&s.function_output("c1", "done")),
      ["conversation.item.create:function_call_output"]
    );
    s.response_created();
    assert_eq!(kinds(&s.response_done()), NONE);
  }

  #[test]
  fn text_during_speech_gets_its_own_answer_after_the_spoken_turn() {
    let mut s = ready();
    s.speech_started();
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    s.speech_stopped();
    s.response_created();
    assert_eq!(
      kinds(&s.response_done()),
      ["conversation.item.create:message", "response.create"]
    );
    s.response_created();
    assert_eq!(kinds(&s.response_done()), NONE);
  }

  #[test]
  fn text_after_speech_waits_for_the_server_answer_and_its_function_output() {
    let mut s = ready();
    s.speech_started();
    s.speech_stopped();
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    s.response_created();
    s.function_called("c1", "list_agents");
    assert_eq!(kinds(&s.response_done()), NONE);
    assert_eq!(
      kinds(&s.function_output("c1", "done")),
      [
        "conversation.item.create:function_call_output",
        "conversation.item.create:message",
        "response.create"
      ]
    );
  }

  #[test]
  fn text_goes_out_after_the_pause_if_the_server_does_not_answer() {
    let mut s = ready();
    s.speech_started();
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    s.speech_stopped();
    assert_eq!(
      kinds(&s.settled()),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn speaking_again_keeps_text_queued_past_the_first_pause() {
    let mut s = ready();
    s.speech_started();
    s.speech_stopped();
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    s.speech_started();
    assert_eq!(kinds(&s.settled()), NONE);
    s.speech_stopped();
    assert_eq!(
      kinds(&s.settled()),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn reset_during_the_pause_keeps_the_message_but_not_the_wait() {
    let mut s = ready();
    s.speech_started();
    s.speech_stopped();
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    s.reset(false);
    assert_eq!(
      kinds(&s.ready()),
      ["conversation.item.create:message", "response.create"]
    );
    assert_eq!(kinds(&s.settled()), NONE);
  }

  #[test]
  fn items_are_held_while_down_and_replayed_when_ready() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "list_agents");
    s.reset(false);
    assert_eq!(kinds(&s.function_output("c1", "late")), NONE);
    assert_eq!(kinds(&s.queue_message("hello".to_owned())), NONE);
    assert_eq!(
      kinds(&s.ready()),
      [
        "conversation.item.create:function_call_output",
        "conversation.item.create:message",
        "response.create"
      ]
    );
  }

  #[test]
  fn a_tool_result_is_answered_again_when_speech_left_it_unanswered() {
    let mut s = ready();
    s.function_called("c1", "list_agents");
    s.speech_started();
    s.speech_stopped();
    s.function_output("c1", "done");
    assert!(!s.response_created(), "the server's own answer to the speech");
    assert!(s.unanswered(true));
    assert_eq!(kinds(&s.response_done()), ["response.create"]);
    assert!(s.response_created());
    assert!(!s.unanswered(false), "an empty answer of its own is final");
    assert_eq!(kinds(&s.response_done()), NONE);
  }

  #[test]
  fn a_response_speech_cut_off_is_owed_until_the_speech_is_answered() {
    let mut s = ready();
    s.queue_message("web finished".to_owned());
    assert!(s.response_created());
    s.speech_started();
    assert!(s.unanswered(false));
    assert_eq!(kinds(&s.response_done()), NONE, "not while someone speaks");
    s.speech_stopped();
    assert!(!s.response_created());
    assert_eq!(kinds(&s.response_done()), NONE, "the answer covered it");
  }

  #[test]
  fn only_function_outputs_go_out_while_catching_up() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "list_agents");
    s.defer_messages();
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    assert_eq!(
      kinds(&s.function_output("c1", "done")),
      ["conversation.item.create:function_call_output"]
    );
    assert_eq!(kinds(&s.response_done()), NONE);
    assert_eq!(kinds(&s.settled()), NONE);
    assert_eq!(
      kinds(&s.caught_up()),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn speech_found_while_catching_up_keeps_text_waiting() {
    let mut s = ready();
    s.response_created();
    s.queue_message("web finished".to_owned());
    s.defer_messages();
    assert_eq!(kinds(&s.response_done()), NONE, "the next held event may be speech");
    s.speech_started();
    assert_eq!(kinds(&s.caught_up()), NONE);
    s.speech_stopped();
    assert_eq!(
      kinds(&s.settled()),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn a_reset_ends_the_catching_up() {
    let mut s = ready();
    s.defer_messages();
    s.queue_message("web finished".to_owned());
    s.reset(false);
    assert_eq!(kinds(&s.caught_up()), NONE, "still down");
    assert_eq!(
      kinds(&s.ready()),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn a_late_result_of_an_abandoned_conversation_goes_out_as_text() {
    let mut s = ready();
    s.function_called("c1", "files__search");
    s.reset(true);
    assert_eq!(kinds(&s.ready()), NONE);
    let out = s.function_output("c1", "found");
    assert_eq!(kinds(&out), ["conversation.item.create:message", "response.create"]);
    assert_eq!(message(&out), prompts::orphaned_result("files__search", "found"));
  }

  #[test]
  fn a_call_from_an_earlier_connection_is_abandoned_with_its_conversation() {
    let mut s = ready();
    s.function_called("c1", "files__search");
    s.reset(false);
    s.ready();
    s.reset(true);
    s.reset(false);
    assert_eq!(kinds(&s.function_output("c1", "found")), NONE);
    let out = s.ready();
    assert_eq!(kinds(&out), ["conversation.item.create:message", "response.create"]);
    assert_eq!(message(&out), prompts::orphaned_result("files__search", "found"));
  }

  #[test]
  fn outputs_held_for_an_abandoned_conversation_become_text() {
    let mut s = ready();
    s.function_called("c1", "files__search");
    s.function_called("end", "end_conversation");
    s.reset(false);
    s.function_output("c1", "found");
    s.function_acknowledged("end", "Ending.");
    s.reset(true);
    let out = s.ready();
    assert_eq!(kinds(&out), ["conversation.item.create:message", "response.create"]);
    assert_eq!(message(&out), prompts::orphaned_result("files__search", "found"));
  }

  #[test]
  fn a_result_sent_but_not_answered_moves_to_the_next_conversation() {
    let mut s = ready();
    s.function_called("c1", "files__search");
    s.speech_started();
    s.function_output("c1", "found");
    s.speech_stopped();
    s.response_created();
    s.unanswered(true);
    s.response_done();
    s.reset(true);
    let out = s.ready();
    assert_eq!(kinds(&out), ["conversation.item.create:message", "response.create"]);
    assert_eq!(message(&out), prompts::orphaned_result("files__search", "found"));
  }

  #[test]
  fn an_answered_result_is_not_repeated_in_the_next_conversation() {
    let mut s = ready();
    s.function_called("c1", "files__search");
    s.function_output("c1", "found");
    s.response_created();
    s.response_done();
    s.reset(true);
    assert_eq!(kinds(&s.ready()), NONE);
  }

  #[test]
  fn a_late_acknowledgement_of_an_abandoned_conversation_is_dropped() {
    let mut s = ready();
    s.function_called("end", "end_conversation");
    s.reset(true);
    s.ready();
    assert_eq!(kinds(&s.function_acknowledged("end", "Ending.")), NONE);
  }

  #[test]
  fn a_result_taken_after_a_held_response_started_gets_its_own_answer() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "files__search");
    let held = s.result_cursor();
    assert_eq!(
      kinds(&s.function_output("c1", "found")),
      ["conversation.item.create:function_call_output"]
    );
    s.defer_messages();
    assert_eq!(kinds(&s.response_done()), NONE);
    assert!(!s.response_created_at(held));
    assert_eq!(kinds(&s.caught_up()), NONE, "the held response is still running");
    assert_eq!(kinds(&s.response_done()), ["response.create"]);
    assert!(s.response_created());
    assert_eq!(kinds(&s.response_done()), NONE);
  }

  #[test]
  fn a_held_response_answers_only_the_results_taken_before_it() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "files__search");
    s.function_called("c2", "list_agents");
    s.function_output("c1", "found");
    let held = s.result_cursor();
    s.function_output("c2", "two agents");
    s.defer_messages();
    s.response_done();
    s.response_created_at(held);
    s.response_done();
    s.reset(true);
    let out = s.ready();
    assert_eq!(kinds(&out), ["conversation.item.create:message", "response.create"]);
    assert_eq!(message(&out), prompts::orphaned_result("list_agents", "two agents"));
  }

  #[test]
  fn a_held_response_covers_a_result_taken_before_it() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "files__search");
    s.function_output("c1", "found");
    let held = s.result_cursor();
    s.defer_messages();
    s.response_done();
    s.response_created_at(held);
    s.response_done();
    assert_eq!(kinds(&s.caught_up()), NONE);
  }
}
