//! Realistic orders of server events, and what the session and the server get for them.

use std::time::Duration;

use super::*;
use crate::config::Speed;

/// A connection with scripted server events in place of its socket.
struct Wire {
  client: Client,
  sent: mpsc::UnboundedReceiver<Message>,
  events: mpsc::UnboundedReceiver<ProviderEvent>,
  reports: mpsc::UnboundedReceiver<Report>,
}

impl Wire {
  fn open() -> Self {
    let mut client = Client::new(SessionSetup {
      api_key: "k".to_owned(),
      model: "grok-voice-latest".to_owned(),
      voice: "eve".to_owned(),
      instructions: "Be brief.".to_owned(),
      language_hint: None,
      reasoning: false,
      tools: Vec::new(),
      speed: Speed::NORMAL,
      delegation: None,
    });
    let reports = client.report_receiver.take().unwrap();
    let (sent, events) = Self::connect(&mut client);
    let mut wire = Self {
      client,
      sent,
      events,
      reports,
    };
    wire.get(&json!({"type": "session.updated"}));
    assert_eq!(wire.seen(), [ProviderEvent::Ready]);
    wire
  }

  fn connect(client: &mut Client) -> (mpsc::UnboundedReceiver<Message>, mpsc::UnboundedReceiver<ProviderEvent>) {
    let (out, sent) = mpsc::unbounded_channel();
    let (events, seen) = mpsc::unbounded_channel();
    client.next_id += 1;
    client.connection = Some(Connection {
      id: client.next_id,
      out,
      events,
      _socket: Task::spawn(std::future::pending()),
    });
    (sent, seen)
  }

  fn get(&mut self, event: &Value) {
    self.client.report(Report::Text(self.client.next_id, event.to_string()));
  }

  /// Lets `time` pass and delivers the timers that ran out.
  async fn pass(&mut self, time: Duration) {
    tokio::time::sleep(time + Duration::from_millis(10)).await;
    while let Ok(report) = self.reports.try_recv() {
      self.client.report(report);
    }
  }

  /// The events the session got since the last call.
  fn seen(&mut self) -> Vec<ProviderEvent> {
    std::iter::from_fn(|| self.events.try_recv().ok()).collect()
  }

  /// The types of the events sent since the last call.
  fn sent(&mut self) -> Vec<String> {
    std::iter::from_fn(|| self.sent.try_recv().ok())
      .map(|message| {
        let event: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
        event["type"].as_str().unwrap().to_owned()
      })
      .collect()
  }

  fn speech_started(&mut self, item: &str) {
    self.get(&json!({"type": "input_audio_buffer.speech_started", "item_id": item}));
  }

  fn speech_stopped(&mut self, item: &str) {
    self.get(&json!({"type": "input_audio_buffer.speech_stopped", "item_id": item}));
    self.get(&json!({"type": "input_audio_buffer.committed", "item_id": item}));
  }

  fn words(&mut self, item: &str, words: &str) {
    self.get(&json!({
      "type": "conversation.item.input_audio_transcription.completed", "item_id": item, "transcript": words,
    }));
  }

  /// A whole utterance, transcribed.
  fn utterance(&mut self, item: &str, words: &str) {
    self.speech_started(item);
    self.speech_stopped(item);
    self.words(item, words);
  }

  fn response(&mut self, id: &str) {
    self.get(&json!({"type": "response.created", "response": {"id": id, "status": "in_progress"}}));
  }

  fn done(&mut self, id: &str, status: &str) {
    self.get(&json!({"type": "response.done", "response": {"id": id, "status": status}}));
  }

  fn text(&mut self, id: &str, delta: &str) {
    self.get(&json!({"type": "response.output_audio_transcript.delta", "response_id": id, "delta": delta}));
  }

  fn voice(&mut self, sample: i16) {
    let bytes = sample.to_le_bytes().to_vec();
    self.client.report(Report::Binary(self.client.next_id, bytes));
  }

  fn call(&mut self, id: &str, call: &str) {
    self.get(&json!({
      "type": "response.function_call_arguments.done", "response_id": id, "call_id": call, "name": "check_agents",
      "arguments": "{}",
    }));
  }
}

/// The person's turn as the session gets it, then `rest`.
fn turn(words: &str, rest: &[ProviderEvent]) -> Vec<ProviderEvent> {
  let mut events = vec![
    ProviderEvent::UserSpeechStarted,
    ProviderEvent::UserSpeechStopped,
    heard(words),
  ];
  events.extend_from_slice(rest);
  events
}

fn heard(words: &str) -> ProviderEvent {
  ProviderEvent::UserTranscript(words.to_owned())
}

fn delta(text: &str) -> ProviderEvent {
  ProviderEvent::AssistantDelta(text.to_owned())
}

fn called(call: &str) -> ProviderEvent {
  ProviderEvent::FunctionCall {
    call_id: call.to_owned(),
    name: "check_agents".to_owned(),
    arguments: "{}".to_owned(),
  }
}

#[tokio::test(start_paused = true)]
async fn speech_the_model_ignores_leaves_no_trace() {
  let mut wire = Wire::open();
  wire.utterance("a", "did you feed the cat");
  wire.response("r1");
  wire.text("r1", " ");
  wire.voice(0);
  wire.done("r1", "completed");
  wire.pass(SETTLE).await;
  wire.words("a", "did you feed the cat?");
  assert_eq!(wire.seen(), []);
  assert_eq!(wire.sent(), [""; 0]);

  wire.utterance("b", "How is web?");
  wire.response("r2");
  assert_eq!(wire.seen(), [], "a response that only started is no answer");
  wire.text("r2", "Web is");
  wire.text("r2", " done.");
  wire.done("r2", "completed");
  assert_eq!(
    wire.seen(),
    turn(
      "How is web?",
      &[delta("Web is"), delta(" done."), ProviderEvent::TurnDone]
    )
  );
}

#[tokio::test(start_paused = true)]
async fn a_tool_call_admits_the_speech_and_waits_for_its_late_words() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.call("r1", "c1");
  wire.done("r1", "completed");
  assert_eq!(
    wire.seen(),
    [ProviderEvent::UserSpeechStarted, ProviderEvent::UserSpeechStopped]
  );
  wire.words("a", "How is web?");
  let rest = [heard("How is web?"), called("c1"), ProviderEvent::TurnDone];
  assert_eq!(wire.seen(), rest);
  wire.words("a", "How is web?");
  wire.pass(WORDS_WAIT).await;
  assert_eq!(wire.seen(), [], "told once");
  assert_eq!(wire.sent(), [""; 0], "the call still has no output");
}

#[tokio::test(start_paused = true)]
async fn a_tool_call_does_not_wait_forever_for_words() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.call("r1", "c1");
  wire.seen();
  wire.pass(WORDS_WAIT).await;
  assert_eq!(wire.seen(), [called("c1")]);
  wire.call("r1", "c2");
  assert_eq!(wire.seen(), [called("c2")], "the same words are not waited for twice");
  wire.words("a", "How is web?");
  assert_eq!(wire.seen(), [heard("How is web?")]);
}

#[tokio::test(start_paused = true)]
async fn spoken_answers_do_not_wait_for_late_words() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.voice(7);
  assert_eq!(
    wire.seen(),
    [
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::UserSpeechStopped,
      ProviderEvent::Audio(vec![7]),
    ]
  );
  wire.words("a", "Hello.");
  assert_eq!(wire.seen(), [heard("Hello.")]);
}

#[tokio::test(start_paused = true)]
async fn only_an_answered_interruption_takes_the_floor() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.response("r1");
  wire.voice(1);
  wire.seen();

  // A backchannel: the rest of the interrupted answer is no evidence for it, and its own response is empty.
  wire.speech_started("b");
  wire.voice(2);
  wire.done("r1", "cancelled");
  wire.speech_stopped("b");
  wire.words("b", "uh-huh");
  wire.response("r2");
  wire.done("r2", "completed");
  assert_eq!(wire.seen(), [ProviderEvent::Audio(vec![2]), ProviderEvent::TurnDone]);

  wire.utterance("c", "Stop, check api.");
  assert_eq!(wire.seen(), []);
  wire.response("r3");
  wire.text("r1", "late");
  assert_eq!(wire.seen(), [delta("late")], "output of another response");
  wire.voice(3);
  assert_eq!(wire.seen(), turn("Stop, check api.", &[ProviderEvent::Audio(vec![3])]));
}

#[tokio::test(start_paused = true)]
async fn speech_split_by_a_pause_is_one_turn() {
  let mut wire = Wire::open();
  wire.utterance("a", "Can you check");
  wire.response("r1");
  wire.speech_started("b");
  wire.done("r1", "cancelled");
  wire.speech_stopped("b");
  wire.words("b", "the web agent?");
  wire.response("r2");
  wire.call("r2", "c1");
  assert_eq!(wire.seen(), turn("Can you check the web agent?", &[called("c1")]));
}

#[tokio::test(start_paused = true)]
async fn speech_without_a_response_does_not_join_the_next_turn() {
  let mut wire = Wire::open();
  wire.utterance("a", "pass me the salt");
  wire.pass(SETTLE).await;
  wire.utterance("b", "How is web?");
  wire.response("r1");
  wire.text("r1", "Done.");
  assert_eq!(wire.seen(), turn("How is web?", &[delta("Done.")]));
}

#[tokio::test(start_paused = true)]
async fn a_late_response_still_admits_its_speech() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.pass(SETTLE).await;
  wire.response("r1");
  wire.text("r1", "Done.");
  assert_eq!(wire.seen(), turn("How is web?", &[delta("Done.")]));
}

#[tokio::test(start_paused = true)]
async fn an_app_message_is_no_answer_to_unanswered_speech() {
  let mut wire = Wire::open();
  wire.utterance("a", "pass me the salt");
  wire.client.command(Command::Message {
    text: "web finished".to_owned(),
    follow_up: true,
  });
  assert_eq!(wire.sent(), [""; 0]);
  wire.pass(SETTLE).await;
  assert_eq!(wire.sent(), ["conversation.item.create", "response.create"]);
  wire.response("r1");
  wire.text("r1", "Web finished.");
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [delta("Web finished."), ProviderEvent::TurnDone]);
}

#[tokio::test(start_paused = true)]
async fn an_empty_answer_to_a_typed_message_ends_its_turn() {
  let mut wire = Wire::open();
  wire.client.command(Command::Message {
    text: "Thanks".to_owned(),
    follow_up: false,
  });
  wire.response("r1");
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [ProviderEvent::TurnDone]);
  assert_eq!(wire.sent(), ["conversation.item.create", "response.create"]);
}

#[tokio::test(start_paused = true)]
async fn noise_does_not_swallow_a_tool_result() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.response("r1");
  wire.call("r1", "c1");
  wire.done("r1", "completed");
  wire.seen();
  wire.speech_started("b");
  wire.client.command(Command::FunctionOutput {
    call_id: "c1".to_owned(),
    output: "web is done".to_owned(),
  });
  wire.speech_stopped("b");
  assert_eq!(wire.sent(), ["conversation.item.create"]);
  wire.response("r2");
  wire.done("r2", "completed");
  assert_eq!(wire.sent(), ["response.create"]);
  assert_eq!(wire.seen(), [], "the turn goes on");
  wire.response("r3");
  wire.text("r3", "Web is done.");
  wire.done("r3", "completed");
  assert_eq!(wire.seen(), [delta("Web is done."), ProviderEvent::TurnDone]);
  assert_eq!(wire.sent(), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_provider_run_tool_admits_the_speech() {
  let mut wire = Wire::open();
  wire.utterance("a", "Search for tide times.");
  wire.response("r1");
  wire.get(&json!({
    "type": "response.output_item.added", "response_id": "r1", "item": {"type": "web_search_call"},
  }));
  assert_eq!(
    wire.seen(),
    turn(
      "Search for tide times.",
      &[ProviderEvent::HostedTool("web_search".to_owned())]
    )
  );
}

#[tokio::test(start_paused = true)]
async fn a_lost_connection_takes_unanswered_speech_with_it_but_not_a_held_call() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.call("r1", "c1");
  wire.utterance("b", "pass me the salt");
  wire.client.command(Command::Disconnect);
  assert_eq!(
    wire.seen(),
    [
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::UserSpeechStopped,
      called("c1"),
      ProviderEvent::Closed(Some("disconnected".to_owned())),
    ]
  );

  (wire.sent, wire.events) = Wire::connect(&mut wire.client);
  wire.get(&json!({"type": "session.updated"}));
  wire.words("b", "pass me the salt");
  wire.response("r2");
  wire.text("r2", "Hello.");
  assert_eq!(wire.seen(), [ProviderEvent::Ready, delta("Hello.")]);
}

#[test]
fn the_wire_log_leaves_out_what_the_microphone_picked_up() {
  for event in [
    json!({
      "type": "conversation.item.input_audio_transcription.completed", "item_id": "a", "transcript": "the salt",
    }),
    json!({
      "type": "conversation.item.added",
      "item": {"id": "a", "role": "user", "content": [{"type": "input_audio", "transcript": "the salt"}]},
    }),
  ] {
    let logged = without_user_words(event.as_object().unwrap()).to_string();
    assert!(!logged.contains("salt"), "{logged}");
    assert!(logged.contains(event["type"].as_str().unwrap()), "{logged}");
  }
}
