//! The one ordered queue of a realtime conversation: function outputs, user text and follow-ups, and
//! `response.create`, sent only when it is safe.
//!
//! Every method returns the client events to send now, in order. Items are held while the connection is down;
//! messages wait between responses so they never split a function call from its output; and `response.create` goes
//! out only when no response is in flight, no function output is missing, and the user is not mid-utterance.

use std::collections::HashSet;

use serde_json::{Value, json};

#[derive(Debug, Default)]
#[expect(
  clippy::struct_excessive_bools,
  reason = "four independent facts about the turn, as the protocol has them"
)]
pub struct Sequencer {
  ready: bool,
  /// Function calls of the current turn still waiting for an output.
  pending_calls: HashSet<String>,
  response_in_progress: bool,
  /// Items were added that the model has not answered yet; sent as `response.create` once safe.
  response_owed: bool,
  /// Server VAD heard the user start speaking and not yet stop.
  user_speaking: bool,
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
    self.user_speaking = false;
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

  pub const fn response_created(&mut self) {
    self.response_in_progress = true;
    // Items already added are in this response's context.
    self.response_owed = false;
  }

  pub fn response_done(&mut self) -> Vec<Value> {
    self.response_in_progress = false;
    self.pump()
  }

  pub const fn speech_started(&mut self) {
    self.user_speaking = true;
  }

  pub const fn speech_stopped(&mut self) {
    self.user_speaking = false;
  }

  /// What is safe to send now.
  pub fn pump(&mut self) -> Vec<Value> {
    if !self.ready {
      return Vec::new();
    }
    let mut out: Vec<Value> = self.outbox.drain(..).map(item_create).collect();
    if self.response_in_progress || !self.pending_calls.is_empty() {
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
    if self.user_speaking {
      tracing::debug!("response owed; waiting for the user's turn to end");
      return out;
    }
    self.response_owed = false;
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
    s.speech_started();
    assert_eq!(
      kinds(&s.queue_message("x".to_owned())),
      ["conversation.item.create:message"]
    );
    s.speech_stopped();
    assert_eq!(kinds(&s.pump()), ["response.create"]);
  }

  #[test]
  fn the_server_answering_the_turn_covers_owed_items() {
    let mut s = ready();
    s.speech_started();
    let _ = s.queue_message("x".to_owned());
    s.speech_stopped();
    s.response_created();
    assert_eq!(kinds(&s.response_done()), NONE);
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
}
