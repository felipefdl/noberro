//! The one ordered queue of a realtime conversation: function outputs, user text and follow-ups, and
//! `response.create`, sent only when it is safe.
//!
//! Items wait while the connection is down. Function outputs go out as soon as it is ready. Messages and
//! `response.create` wait for all outputs and for any response to finish. The server ignores text added during
//! speech, so they also wait for its answer to the spoken turn or a short pause if it never answers.

use std::collections::HashSet;

use serde_json::{Value, json};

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

#[derive(Debug, Default)]
pub struct Sequencer {
  ready: bool,
  /// Function calls of the current turn still waiting for an output.
  pending_calls: HashSet<String>,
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
    self.ready
  }

  /// The connection ended: the turn state of that connection is gone, held work stays.
  pub fn reset(&mut self) {
    self.ready = false;
    self.pending_calls.clear();
    self.response_in_progress = false;
    self.speech = Speech::Idle;
    self.items = Items::None;
  }

  pub fn ready(&mut self) -> Vec<Value> {
    self.ready = true;
    self.pump()
  }

  pub fn queue_message(&mut self, text: String) -> Vec<Value> {
    self.queued.push(text);
    self.pump()
  }

  pub fn function_called(&mut self, call_id: &str) {
    self.pending_calls.insert(call_id.to_owned());
  }

  pub fn function_output(&mut self, call_id: &str, output: &str) -> Vec<Value> {
    self.output(call_id, output, true)
  }

  /// A function output that asks for no answer: the call ends the conversation.
  pub fn function_acknowledged(&mut self, call_id: &str, output: &str) -> Vec<Value> {
    self.output(call_id, output, false)
  }

  fn output(&mut self, call_id: &str, output: &str, answer: bool) -> Vec<Value> {
    let item = json!({"type": "function_call_output", "call_id": call_id, "output": output});
    let mut out = Vec::new();
    if self.ready {
      out.push(item_create(item));
    } else {
      self.outbox.push(item);
    }
    self.pending_calls.remove(call_id);
    if answer && self.pending_calls.is_empty() {
      self.response_owed = true;
    }
    out.extend(self.pump());
    out
  }

  /// A response started. Returns whether it is one this queue asked for, not the server's own answer to speech.
  pub const fn response_created(&mut self) -> bool {
    self.clear_settling();
    self.response_in_progress = true;
    // Items already added are in this response's context.
    let ours = matches!(self.items, Items::Requested);
    if ours || self.response_owed {
      self.items = Items::InContext;
    }
    self.response_owed = false;
    ours
  }

  /// The response in flight ended with nothing said or called; `to_speech` when it was the server's answer to
  /// speech. The items it was to answer are owed again if speech is why: the model ignored that speech, or it cut the
  /// response off. Returns whether they are. Call before [`Sequencer::response_done`].
  pub const fn unanswered(&mut self, to_speech: bool) -> bool {
    let again = !matches!(self.items, Items::None) && (to_speech || !matches!(self.speech, Speech::Idle));
    if again {
      self.response_owed = true;
    }
    again
  }

  pub fn response_done(&mut self) -> Vec<Value> {
    self.response_in_progress = false;
    self.items = Items::None;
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
    if !self.ready {
      return Vec::new();
    }
    let mut out: Vec<Value> = self.outbox.drain(..).map(item_create).collect();
    if self.response_in_progress || !self.pending_calls.is_empty() || !matches!(self.speech, Speech::Idle) {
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
    s.function_called("c1");
    s.function_called("c2");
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
    s.function_called("c1");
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
    s.function_called("end");
    assert_eq!(
      kinds(&s.function_acknowledged("end", "Ending.")),
      ["conversation.item.create:function_call_output"]
    );
    assert_eq!(kinds(&s.response_done()), NONE);
  }

  #[test]
  fn an_owed_response_waits_while_the_user_speaks() {
    let mut s = ready();
    s.function_called("c1");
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
    s.function_called("c1");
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
    s.function_called("c1");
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
    s.reset();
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
    s.function_called("c1");
    s.reset();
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
    s.function_called("c1");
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
}
