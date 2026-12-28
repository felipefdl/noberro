//! The one ordered queue of a realtime conversation: function outputs, user text and follow-ups, and
//! `response.create`, sent only when it is safe.
//!
//! Items wait while the connection is down. Function outputs go out as soon as it is ready. Messages and
//! `response.create` wait for all outputs, for any response to finish, and for one already asked for to start. The
//! server ignores text added during speech, so they also wait for its answer to the spoken turn or a short pause if it
//! never answers. A response may answer only the latest item it finds, so tool results go first, then one message
//! per response.

use std::collections::{HashSet, VecDeque};

use serde_json::{Value, json};

#[derive(Debug, Default)]
enum Speech {
  #[default]
  Idle,
  Speaking,
  /// Speech stopped. Give the server time to start its own answer.
  Settling,
}

/// The item already in the conversation for which we still need an answer, not another copy of the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
  Result,
  Message,
}

#[derive(Debug, Default)]
enum Response {
  #[default]
  Idle,
  /// Until the first word, sound or call, an interrupted answer can still owe an item.
  Active(Option<Item>),
}

#[derive(Debug, Default)]
pub struct Sequencer {
  ready: bool,
  /// The session keeps running calls over a reconnect. Their outputs still take priority.
  pending_calls: HashSet<String>,
  /// A request in the socket queue or on the wire. An automatic response can start before it goes out.
  requested: Option<Item>,
  response: Response,
  result_owed: bool,
  message_owed: bool,
  speech: Speech,
  /// Items created while the connection was down, sent once the resumed session is ready.
  outbox: Vec<Value>,
  /// User text and app follow-ups, added only between responses. Survives reconnects.
  queued: VecDeque<String>,
}

impl Sequencer {
  pub const fn is_ready(&self) -> bool {
    self.ready
  }

  pub fn waiting_for_reply(&self) -> bool {
    self.requested.is_some()
      || !matches!(self.response, Response::Idle)
      || !self.pending_calls.is_empty()
      || self.result_owed
      || self.message_owed
      || !self.queued.is_empty()
      || self.speech_pending()
  }

  pub const fn speaking(&self) -> bool {
    matches!(self.speech, Speech::Speaking)
  }

  pub const fn speech_pending(&self) -> bool {
    !matches!(self.speech, Speech::Idle)
  }

  /// Ask only for the missing confirmation on the resumed conversation. Never repeat an action or replay a
  /// message that already went out. The session handles interrupted announcements.
  pub const fn reset(&mut self) {
    self.ready = false;
    self.result_owed |=
      matches!(self.requested, Some(Item::Result)) || matches!(self.response, Response::Active(Some(Item::Result)));
    self.message_owed = false;
    self.requested = None;
    self.response = Response::Idle;
    self.speech = Speech::Idle;
  }

  pub fn ready(&mut self) -> Vec<Value> {
    self.ready = true;
    self.pump()
  }

  pub fn queue_message(&mut self, text: String) -> Vec<Value> {
    self.queued.push_back(text);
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
    self.result_owed |= answer;
    out.extend(self.pump());
    out
  }

  /// The reply to speech began before the socket sent the app's items. It cannot cover them.
  pub const fn automatic_response(&mut self) {
    self.begin_response(None);
  }

  /// Returns whether the response is ours, rather than the server's answer to speech. If speech ended since
  /// the request went out, the server can answer the spoken turn and the item together.
  pub const fn response_created(&mut self) -> bool {
    if let Some(item) = self.requested.take() {
      let ours = !matches!(self.speech, Speech::Settling);
      self.begin_response(Some(item));
      return ours;
    }
    let item = self.take_owed();
    self.begin_response(item);
    false
  }

  const fn begin_response(&mut self, item: Option<Item>) {
    self.clear_settling();
    if let Response::Active(Some(previous)) = self.response {
      self.owe(previous);
    }
    self.response = Response::Active(item);
  }

  pub const fn answered(&mut self) {
    self.response = Response::Active(None);
  }

  const fn owe(&mut self, item: Item) {
    match item {
      Item::Result => self.result_owed = true,
      Item::Message => self.message_owed = true,
    }
  }

  const fn take_owed(&mut self) -> Option<Item> {
    if self.result_owed {
      self.result_owed = false;
      Some(Item::Result)
    } else if self.message_owed {
      self.message_owed = false;
      Some(Item::Message)
    } else {
      None
    }
  }

  /// An empty reply to speech, or one that speech cut off, did not answer its items. A cancellation can arrive
  /// after the newer speech has already settled.
  pub const fn unanswered(&mut self, interrupted: bool) -> bool {
    if let Response::Active(Some(item)) = self.response
      && (interrupted || self.speech_pending())
    {
      self.owe(item);
      return true;
    }
    false
  }

  pub fn response_done(&mut self) -> Vec<Value> {
    self.response = Response::Idle;
    self.pump()
  }

  pub fn refused(&mut self) -> Vec<Value> {
    self.requested = None;
    self.pump()
  }

  pub const fn speech_started(&mut self) {
    self.speech = Speech::Speaking;
  }

  pub const fn speech_stopped(&mut self) {
    self.speech = Speech::Settling;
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
    if !matches!(self.response, Response::Idle)
      || self.requested.is_some()
      || !self.pending_calls.is_empty()
      || self.speech_pending()
    {
      return out;
    }
    self.requested = if let Some(item) = self.take_owed() {
      Some(item)
    } else {
      let Some(text) = self.queued.pop_front() else {
        return out;
      };
      out.push(item_create(json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
      })));
      Some(Item::Message)
    };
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
      ["conversation.item.create:function_call_output", "response.create"]
    );
    assert!(s.response_created());
    assert_eq!(
      kinds(&s.response_done()),
      ["conversation.item.create:message", "response.create"]
    );
    assert!(s.response_created());
    assert_eq!(kinds(&s.response_done()), NONE, "the message was sent once");
  }

  #[test]
  fn text_waits_between_a_request_and_the_start_of_its_response() {
    let mut s = ready();
    s.function_called("c1");
    assert_eq!(
      kinds(&s.function_output("c1", "done")),
      ["conversation.item.create:function_call_output", "response.create"]
    );
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    assert!(s.response_created());
    assert_eq!(kinds(&s.queue_message("tests finished".to_owned())), NONE);
    let out = s.response_done();
    assert_eq!(kinds(&out), ["conversation.item.create:message", "response.create"]);
    assert_eq!(out[0]["item"]["content"][0]["text"], "web finished");
    assert!(s.response_created());
    let out = s.response_done();
    assert_eq!(kinds(&out), ["conversation.item.create:message", "response.create"]);
    assert_eq!(out[0]["item"]["content"][0]["text"], "tests finished");
    assert!(s.response_created());
    assert_eq!(kinds(&s.response_done()), NONE);
  }

  #[test]
  fn text_waits_for_the_whole_chain_of_tool_calls() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1");
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    assert_eq!(
      kinds(&s.function_output("c1", "one")),
      ["conversation.item.create:function_call_output"]
    );
    assert_eq!(kinds(&s.response_done()), ["response.create"]);
    assert!(s.response_created());
    s.function_called("c2");
    assert_eq!(kinds(&s.response_done()), NONE);
    assert_eq!(
      kinds(&s.function_output("c2", "two")),
      ["conversation.item.create:function_call_output", "response.create"]
    );
    assert!(s.response_created());
    assert_eq!(
      kinds(&s.response_done()),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn an_output_after_the_request_goes_out_at_once_and_gets_its_own_answer() {
    let mut s = ready();
    s.function_called("c1");
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    assert_eq!(
      kinds(&s.function_output("c1", "one")),
      ["conversation.item.create:function_call_output", "response.create"]
    );
    s.function_called("c2");
    assert_eq!(
      kinds(&s.function_output("c2", "two")),
      ["conversation.item.create:function_call_output"]
    );
    assert!(s.response_created());
    assert_eq!(kinds(&s.response_done()), ["response.create"]);
    assert!(s.response_created());
    assert_eq!(
      kinds(&s.response_done()),
      ["conversation.item.create:message", "response.create"]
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
      ["conversation.item.create:function_call_output", "response.create"]
    );
    assert!(s.response_created());
    assert_eq!(
      kinds(&s.response_done()),
      ["conversation.item.create:message", "response.create"]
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
      ["conversation.item.create:function_call_output", "response.create"]
    );
    assert!(s.response_created());
    assert_eq!(
      kinds(&s.response_done()),
      ["conversation.item.create:message", "response.create"]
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

  #[test]
  fn text_waits_for_the_answer_that_speech_cut_off() {
    let mut s = ready();
    s.function_called("c1");
    s.function_output("c1", "done");
    assert!(s.response_created());
    s.speech_started();
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    assert!(s.unanswered(false));
    assert_eq!(kinds(&s.response_done()), NONE);
    s.speech_stopped();
    assert_eq!(kinds(&s.settled()), ["response.create"], "the tool result comes first");
    assert!(s.response_created());
    assert_eq!(
      kinds(&s.response_done()),
      ["conversation.item.create:message", "response.create"]
    );
  }

  #[test]
  fn a_pause_without_an_answer_does_not_authorize_overlapping_requests() {
    let mut s = ready();
    s.function_called("c1");
    s.function_output("c1", "done");
    s.speech_started();
    assert_eq!(kinds(&s.queue_message("web finished".to_owned())), NONE);
    s.speech_stopped();
    assert_eq!(kinds(&s.settled()), NONE);
    assert!(s.response_created());
    assert_eq!(
      kinds(&s.response_done()),
      ["conversation.item.create:message", "response.create"]
    );
  }
}
