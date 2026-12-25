//! The one ordered queue of a GPT-Live session's client events: context for the Live model, and the items and
//! `response.create` of the Responses backend it delegates to, sent only when it is safe.
//!
//! Every method returns the client events to send now, in order. Everything is held while the connection is down.
//! Backend messages wait between backend responses so they never split a function call from its output, and
//! `response.create` goes out only when no backend response is in flight and no function output is missing.
//!
//! What the app starts on its own runs after everything the person is owed, in a response of its own, so an answer
//! is either the person's or the app's news. Messages carry data (tool results, agent reports, quoted speech), so
//! all of them are `user` items: none speaks with the authority of a `developer` one.
//!
//! A new connection is a new Live session, so the function calls of a dropped one cannot be answered by id any
//! more: their results reach the backend of the new session as messages instead.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::thinking;
use crate::prompts;

/// The `event_id` prefix of a function output, before its call id, and of a message, before its number.
pub const FUNCTION_OUTPUT: &str = "output_";
const MESSAGE: &str = "message_";
/// The `event_id` prefix of every `response.create`, so an `error` that names one ends the wait for its response.
pub const RESPONSE_CREATE: &str = "response_create_";

/// Why a message goes to the backend.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Source {
  /// The person typed it, or it goes on with what they asked for. The backend answers it.
  #[default]
  Person,
  /// The app started it on its own (news, a briefing). The backend answers it.
  App,
  /// Context the backend takes in without answering.
  Note,
}

#[derive(Debug, Default)]
pub struct Sequencer {
  ready: bool,
  /// Function calls of the backend response in flight still waiting for an output, with the function's name.
  pending_calls: HashMap<String, String>,
  /// Function calls of a dropped connection whose output has not arrived yet.
  orphans: HashMap<String, String>,
  /// A backend response is running, or was asked for and has not started yet.
  response_in_progress: bool,
  /// Function outputs were added that the backend has not answered yet; sent as `response.create` once safe.
  response_owed: bool,
  /// Who asked for the next answer. A context note never changes this.
  source: Source,
  /// Context events for the Live model created while the connection was down.
  held: Vec<Value>,
  /// Messages for the backend, added only between its responses. Survives reconnects.
  queued: Vec<(Source, String)>,
  created: u64,
  /// Messages sent so far, for their `event_id`.
  messages: u64,
}

impl Sequencer {
  pub const fn is_ready(&self) -> bool {
    self.ready
  }

  /// Nothing is running in the backend and nothing waits to be sent to it.
  pub fn is_idle(&self) -> bool {
    !self.response_in_progress && !self.response_owed && self.pending_calls.is_empty() && self.queued.is_empty()
  }

  /// What the backend is doing and what waits for it, for the log.
  pub fn describe(&self) -> String {
    let mut calls: Vec<&str> = self.pending_calls.values().map(String::as_str).collect();
    calls.sort_unstable();
    format!(
      "ready={} response_in_progress={} response_owed={} app_work={} waiting_for_outputs_of={calls:?} \
       queued_messages={} held_context={}",
      self.ready,
      self.response_in_progress,
      self.response_owed,
      self.source == Source::App,
      self.queued.len(),
      self.held.len()
    )
  }

  /// The connection ended: its backend response is gone and its unanswered calls become orphans; held work stays.
  pub fn reset(&mut self) {
    self.ready = false;
    self.orphans.extend(self.pending_calls.drain());
    self.response_in_progress = false;
    self.response_owed = false;
    self.source = Source::Person;
  }

  pub fn ready(&mut self) -> Vec<Value> {
    self.ready = true;
    let mut out = std::mem::take(&mut self.held);
    out.extend(self.pump());
    out
  }

  /// A context event for the Live model (`session.*.append`): sent now, or once the connection is ready.
  pub fn append(&mut self, event: Value) -> Vec<Value> {
    if self.ready {
      return vec![event];
    }
    self.held.push(event);
    Vec::new()
  }

  /// A message for the backend.
  pub fn queue(&mut self, source: Source, text: String) -> Vec<Value> {
    self.queued.push((source, text));
    self.pump()
  }

  /// The tools for the agent in front went away. Drop unsent notes, never a message awaiting an answer.
  pub fn discard_notes(&mut self) {
    self.queued.retain(|(source, _)| *source != Source::Note);
  }

  /// The voice model handed over a request of the person's: the next answer is theirs, not the app's.
  pub const fn person_took_over(&mut self) {
    self.source = Source::Person;
  }

  /// Whether the answer that just came is the first one to work the app started.
  pub const fn take_app_answer(&mut self) -> bool {
    matches!(std::mem::replace(&mut self.source, Source::Person), Source::App)
  }

  pub fn function_called(&mut self, call_id: &str, name: &str) {
    self.pending_calls.insert(call_id.to_owned(), name.to_owned());
  }

  /// A call that will never run: nothing waits for its output.
  pub fn forget_call(&mut self, call_id: &str) {
    self.pending_calls.remove(call_id);
  }

  pub fn function_output(&mut self, call_id: &str, output: &str) -> Vec<Value> {
    self.output(call_id, output, true)
  }

  /// A function output that asks for no answer: the call ends the conversation.
  pub fn function_acknowledged(&mut self, call_id: &str, output: &str) -> Vec<Value> {
    self.output(call_id, output, false)
  }

  fn output(&mut self, call_id: &str, output: &str, answer: bool) -> Vec<Value> {
    if self.ready && self.pending_calls.remove(call_id).is_some() {
      let mut out = vec![item_create(
        json!({"type": "function_call_output", "call_id": call_id, "output": output}),
        format!("{FUNCTION_OUTPUT}{call_id}"),
      )];
      if answer {
        self.response_owed = true;
      }
      out.extend(self.pump());
      return out;
    }
    // The call belongs to a connection that is gone (or is unknown): the session that made it cannot take its
    // output by id.
    let name = self
      .pending_calls
      .remove(call_id)
      .or_else(|| self.orphans.remove(call_id));
    if let (true, Some(name)) = (answer, name) {
      tracing::info!(
        provider = "openai",
        decision = "resend",
        reason = "the connection that asked for this result is gone",
        "voice recovery"
      );
      self
        .queued
        .push((Source::Person, prompts::orphaned_result(&name, output)));
    }
    self.pump()
  }

  pub const fn response_created(&mut self) {
    self.response_in_progress = true;
  }

  /// The backend response ended, or the request for one was refused.
  pub fn response_done(&mut self) -> Vec<Value> {
    self.response_in_progress = false;
    self.pump()
  }

  /// What is safe to send now.
  fn pump(&mut self) -> Vec<Value> {
    if !self.ready || self.response_in_progress || !self.pending_calls.is_empty() {
      return Vec::new();
    }
    let person = self.queued.iter().any(|(source, _)| *source == Source::Person);
    if person || !self.response_owed {
      self.source = Source::Person;
    }
    // The app's own work waits until nothing is owed to what already runs or to the person.
    let app_waits = person || self.response_owed;
    let mut out = Vec::new();
    for (source, text) in std::mem::take(&mut self.queued) {
      if source == Source::App {
        if app_waits {
          self.queued.push((source, text));
          continue;
        }
        if self.source != Source::App {
          self.source = Source::App;
          // The voice model learns of backend work it did not delegate and speaks it like its own, acknowledgement
          // included: it is told right before that the person asked nothing.
          out.push(thinking(prompts::APP_WORK_NOTE));
        }
      }
      self.response_owed |= source != Source::Note;
      self.messages += 1;
      out.push(item_create(
        json!({
          "type": "message",
          "role": "user",
          "content": [{"type": "input_text", "text": text}],
        }),
        format!("{MESSAGE}{}", self.messages),
      ));
    }
    if self.response_owed {
      self.response_owed = false;
      // Counted as in flight from here, so nothing is added between the request and the response it starts.
      self.response_in_progress = true;
      self.created += 1;
      out.push(json!({"type": "response.create", "event_id": format!("{RESPONSE_CREATE}{}", self.created)}));
    }
    out
  }
}

/// `response.item.create` for `item`. It has no acknowledgement of its own: `id` is what an `error` names when the
/// item is refused.
fn item_create(item: Value, id: String) -> Value {
  let mut event = serde_json::Map::new();
  event.insert("type".to_owned(), Value::String("response.item.create".to_owned()));
  event.insert("event_id".to_owned(), Value::String(id));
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
  fn a_backend_message_goes_out_with_a_response_when_idle_and_counts_as_in_flight() {
    let mut s = ready();
    let out = s.queue(Source::App, "news".to_owned());
    assert_eq!(
      kinds(&out),
      [
        "session.thinking.append",
        "response.item.create:message",
        "response.create"
      ]
    );
    assert_eq!(
      out[1]["item"]["role"], "user",
      "what the app relays has no authority of its own"
    );
    assert_eq!(out[2]["event_id"], "response_create_1");
    assert!(!s.is_idle(), "the response asked for has not ended");
    assert_eq!(kinds(&s.queue(Source::Person, "more".to_owned())), NONE);
    s.response_created();
    assert_eq!(
      kinds(&s.response_done()),
      ["response.item.create:message", "response.create"]
    );
  }

  #[test]
  fn outputs_go_at_once_and_the_response_continues_after_the_last_one_and_the_end_of_the_response() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "check_agents");
    s.function_called("c2", "read_agent");
    assert_eq!(
      kinds(&s.function_output("c1", "one")),
      ["response.item.create:function_call_output"]
    );
    assert_eq!(kinds(&s.queue(Source::Person, "follow".to_owned())), NONE);
    assert_eq!(
      kinds(&s.response_done()),
      NONE,
      "an output is missing: nothing continues"
    );
    let out = s.function_output("c2", "two");
    assert_eq!(
      kinds(&out),
      [
        "response.item.create:function_call_output",
        "response.item.create:message",
        "response.create"
      ]
    );
    assert_eq!(out[0]["item"]["call_id"], "c2");
    assert_eq!(out[0]["item"]["output"], "two");
  }

  #[test]
  fn the_apps_own_work_waits_for_the_persons_and_has_an_answer_of_its_own() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "check_agents");
    assert_eq!(kinds(&s.queue(Source::App, "news".to_owned())), NONE);
    assert_eq!(kinds(&s.response_done()), NONE);
    assert_eq!(
      kinds(&s.function_output("c1", "one")),
      ["response.item.create:function_call_output", "response.create"],
      "the person's answer comes first, without the news"
    );
    s.response_created();
    assert!(!s.take_app_answer());
    assert_eq!(
      kinds(&s.response_done()),
      [
        "session.thinking.append",
        "response.item.create:message",
        "response.create"
      ]
    );
    // The app's work calls a tool: the answer after it is still the app's.
    s.response_created();
    s.function_called("c2", "read_agent");
    assert_eq!(kinds(&s.response_done()), NONE);
    assert_eq!(
      kinds(&s.function_output("c2", "two")),
      ["response.item.create:function_call_output", "response.create"]
    );
    assert!(s.take_app_answer());
    assert!(!s.take_app_answer(), "told once");
  }

  #[test]
  fn outputs_that_arrive_before_the_response_ends_wait_for_it_to_continue() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "check_agents");
    assert_eq!(
      kinds(&s.function_output("c1", "one")),
      ["response.item.create:function_call_output"]
    );
    assert!(!s.is_idle());
    assert_eq!(kinds(&s.response_done()), ["response.create"]);
  }

  #[test]
  fn an_acknowledged_call_asks_for_no_answer() {
    let mut s = ready();
    s.response_created();
    s.function_called("end", "end_conversation");
    assert_eq!(kinds(&s.response_done()), NONE);
    assert_eq!(
      kinds(&s.function_acknowledged("end", "Ending.")),
      ["response.item.create:function_call_output"]
    );
    assert!(s.is_idle());
  }

  #[test]
  fn work_is_held_while_the_connection_is_down_and_lost_calls_come_back_as_messages() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "check_agents");
    s.function_called("end", "end_conversation");
    s.reset();
    assert_eq!(kinds(&s.append(json!({"type": "session.thinking.append"}))), NONE);
    assert_eq!(kinds(&s.queue(Source::App, "update".to_owned())), NONE);
    assert_eq!(kinds(&s.function_output("c1", "3 agents")), NONE);
    assert_eq!(kinds(&s.function_acknowledged("end", "Ending.")), NONE);
    let out = s.ready();
    assert_eq!(
      kinds(&out),
      [
        "session.thinking.append",
        "response.item.create:message",
        "response.create"
      ]
    );
    assert_eq!(out[1]["item"]["role"], "user", "a tool's words are never a developer's");
    let lost = out[1]["item"]["content"][0]["text"].as_str().unwrap();
    assert!(lost.contains("check_agents") && lost.contains("3 agents"), "{lost}");
    s.response_created();
    let out = s.response_done();
    assert_eq!(out[0], thinking(prompts::APP_WORK_NOTE));
    assert_eq!(out[1]["item"]["content"][0]["text"], "update");
  }

  #[test]
  fn a_lost_call_answered_after_the_reconnect_is_a_message_too() {
    let mut s = ready();
    s.response_created();
    s.function_called("c1", "check_agents");
    s.reset();
    assert_eq!(kinds(&s.ready()), NONE);
    assert_eq!(
      kinds(&s.function_output("c1", "3 agents")),
      ["response.item.create:message", "response.create"]
    );
    assert_eq!(
      kinds(&s.function_output("c1", "again")),
      NONE,
      "an unknown call is dropped"
    );
  }

  #[test]
  fn a_note_goes_to_the_backend_with_no_response_asked_for() {
    let mut s = ready();
    let out = s.queue(Source::Note, "in front".to_owned());
    assert_eq!(kinds(&out), ["response.item.create:message"]);
    assert_eq!(out[0]["item"]["role"], "user");
    assert!(s.is_idle(), "nothing was asked of the backend");
  }

  #[test]
  fn a_note_waits_for_the_backend_and_asks_for_nothing_when_it_goes() {
    let mut s = ready();
    s.response_created();
    assert_eq!(kinds(&s.queue(Source::Note, "in front".to_owned())), NONE);
    assert_eq!(kinds(&s.response_done()), ["response.item.create:message"]);
    assert!(s.is_idle());
  }
}
