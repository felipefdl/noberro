//! Realistic orders of server events, and what the session and the server get for them.

use std::time::Duration;

use super::*;
use crate::config::Speed;

const ONSET: ProviderEvent = ProviderEvent::SpeechOnset;
const IGNORED: ProviderEvent = ProviderEvent::SpeechIgnored;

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

  /// Audio from a server that fell back to JSON transport.
  fn json_voice(&mut self, id: &str, sample: i16) {
    let delta = base64::engine::general_purpose::STANDARD.encode(sample.to_le_bytes());
    self.get(&json!({"type": "response.output_audio.delta", "response_id": id, "delta": delta}));
  }
}

/// The person's turn as the session gets it, then `rest`.
fn turn(words: &str, rest: &[ProviderEvent]) -> Vec<ProviderEvent> {
  let mut events = vec![ONSET];
  events.extend(admitted(words, rest));
  events
}

/// An answered turn whose onset the session already has, then `rest`.
fn admitted(words: &str, rest: &[ProviderEvent]) -> Vec<ProviderEvent> {
  let mut events = vec![
    ProviderEvent::UserSpeechStarted,
    ProviderEvent::UserSpeechStopped,
    heard(words),
  ];
  events.extend_from_slice(rest);
  events
}

fn audio(sample: i16) -> ProviderEvent {
  ProviderEvent::Audio(vec![sample])
}

fn heard(words: &str) -> ProviderEvent {
  ProviderEvent::UserTranscript(words.to_owned())
}

fn recorded(words: &str) -> ProviderEvent {
  ProviderEvent::UserRecord(words.to_owned())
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
async fn speech_the_model_ignores_is_only_recorded_and_only_once() {
  let mut wire = Wire::open();
  wire.utterance("a", "did you feed the cat");
  wire.response("r1");
  wire.text("r1", " ");
  wire.voice(0);
  wire.done("r1", "completed");
  wire.pass(SETTLE).await;
  wire.words("a", "did you feed the cat?");
  assert_eq!(wire.seen(), [ONSET, recorded("did you feed the cat"), IGNORED]);
  assert_eq!(wire.sent(), [""; 0]);

  wire.utterance("b", "How is web?");
  wire.response("r2");
  assert_eq!(wire.seen(), [ONSET], "a response that only started is no answer");
  wire.text("r2", "Web is");
  wire.text("r2", " done.");
  wire.done("r2", "completed");
  assert_eq!(
    wire.seen(),
    admitted(
      "How is web?",
      &[delta("Web is"), delta(" done."), ProviderEvent::TurnDone]
    )
  );
}

#[tokio::test(start_paused = true)]
async fn a_request_answered_only_by_a_tool_call_runs_at_once_and_so_does_the_next_one() {
  let mut wire = Wire::open();
  wire.utterance("a", "Open the release notes.");
  wire.response("r1");
  wire.call("r1", "c1");
  assert_eq!(
    wire.seen(),
    turn("Open the release notes.", &[called("c1")]),
    "nothing else decides whether the request counts"
  );
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [ProviderEvent::TurnDone]);

  // The first result is still out when the person goes on.
  wire.pass(Duration::from_secs(10)).await;
  wire.utterance("b", "Now show me web.");
  wire.response("r2");
  wire.call("r2", "c2");
  wire.done("r2", "completed");
  assert_eq!(
    wire.seen(),
    turn("Now show me web.", &[called("c2"), ProviderEvent::TurnDone])
  );
  wire.pass(Duration::from_secs(10)).await;
  assert_eq!(wire.seen(), [], "no late change of mind about either request");
  assert_eq!(wire.sent(), [""; 0], "both requests stay in the conversation as spoken");

  for (call, sent) in [
    ("c1", &["conversation.item.create"][..]),
    ("c2", &["conversation.item.create", "response.create"][..]),
  ] {
    wire.client.command(Command::FunctionOutput {
      call_id: call.to_owned(),
      output: "opened".to_owned(),
    });
    assert_eq!(wire.sent(), sent);
  }
  wire.response("r3");
  wire.voice(1);
  wire.done("r3", "completed");
  assert_eq!(wire.seen(), [audio(1), ProviderEvent::TurnDone]);
}

#[tokio::test(start_paused = true)]
async fn a_tool_call_does_not_wait_for_late_words() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.call("r1", "c1");
  assert_eq!(
    wire.seen(),
    [
      ONSET,
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::UserSpeechStopped,
      called("c1"),
    ],
    "without a timer or the transcript"
  );
  wire.done("r1", "completed");
  wire.pass(Duration::from_secs(10)).await;
  assert_eq!(wire.seen(), [ProviderEvent::TurnDone]);
  wire.words("a", "How is web?");
  assert_eq!(wire.seen(), [heard("How is web?")]);
  wire.words("a", "How is web?");
  assert_eq!(wire.seen(), [], "told once");
  assert_eq!(wire.sent(), [""; 0], "the call still has no output");
}

#[tokio::test(start_paused = true)]
async fn a_spoken_answer_does_not_wait_for_late_words() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.voice(7);
  assert_eq!(
    wire.seen(),
    [
      ONSET,
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::UserSpeechStopped,
      audio(7),
    ]
  );
  wire.words("a", "Hello.");
  wire.voice(8);
  assert_eq!(
    wire.seen(),
    [heard("Hello."), audio(8)],
    "the words do not cut or repeat the answer"
  );
}

#[tokio::test(start_paused = true)]
async fn late_words_are_a_request_only_for_the_turn_they_belong_to_and_are_never_lost() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.call("r1", "c1");
  wire.done("r1", "completed");
  wire.speech_started("b");
  wire.speech_stopped("b");
  wire.response("r2");
  wire.done("r2", "completed");
  wire.seen();
  wire.words("b", "Pass the salt.");
  assert_eq!(wire.seen(), [recorded("Pass the salt.")], "speech the model ignored");
  wire.words("a", "How is web?");
  assert_eq!(wire.seen(), [heard("How is web?")]);

  // The next request does not wait for the words of the one before it, which can no longer pass for its own.
  wire.speech_started("c");
  wire.speech_stopped("c");
  wire.response("r3");
  wire.voice(1);
  wire.done("r3", "completed");
  wire.seen();
  wire.utterance("d", "Show me api.");
  wire.response("r4");
  wire.call("r4", "c2");
  assert_eq!(wire.seen(), turn("Show me api.", &[called("c2")]));
  wire.words("c", "Thanks.");
  assert_eq!(wire.seen(), [recorded("Thanks.")]);
}

#[tokio::test(start_paused = true)]
async fn a_split_request_is_told_once_all_its_words_are_in() {
  let mut wire = Wire::open();
  wire.utterance("a", "Can you check");
  wire.response("r1");
  wire.speech_started("b");
  wire.done("r1", "cancelled");
  wire.speech_stopped("b");
  wire.seen();
  wire.response("r2");
  wire.call("r2", "c1");
  assert_eq!(
    wire.seen(),
    [
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::UserSpeechStopped,
      called("c1"),
    ],
    "half a request is not reported as the request"
  );
  wire.words("b", "the web agent?");
  assert_eq!(wire.seen(), [heard("Can you check the web agent?")]);
}

#[tokio::test(start_paused = true)]
async fn a_reply_goes_out_as_it_arrives() {
  let mut wire = Wire::open();
  wire.utterance("a", "Check web.");
  wire.response("r1");
  wire.voice(0);
  assert_eq!(wire.seen(), [ONSET], "silence is no answer");
  wire.voice(5);
  assert_eq!(wire.seen(), admitted("Check web.", &[audio(5)]));
  wire.text("r1", "Checking.");
  wire.voice(0);
  wire.json_voice("r1", 6);
  assert_eq!(wire.seen(), [delta("Checking."), audio(0), audio(6)]);
  wire.call("r1", "c1");
  wire.voice(7);
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [called("c1"), audio(7), ProviderEvent::TurnDone]);
  assert_eq!(wire.sent(), [""; 0]);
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
  assert_eq!(
    wire.seen(),
    [ONSET, ProviderEvent::TurnDone, recorded("uh-huh"), IGNORED]
  );

  wire.utterance("c", "Stop, check api.");
  assert_eq!(wire.seen(), [ONSET]);
  wire.response("r3");
  wire.text("r1", "late");
  wire.json_voice("r1", 2);
  wire.call("r1", "stale");
  assert_eq!(wire.seen(), [], "late output cannot speak for a different turn");
  wire.voice(3);
  assert_eq!(wire.seen(), admitted("Stop, check api.", &[audio(3)]));
}

#[tokio::test(start_paused = true)]
async fn speech_split_by_a_pause_is_one_turn() {
  let mut wire = Wire::open();
  wire.utterance("a", "Can you check");
  wire.response("r1");
  wire.speech_started("b");
  wire.done("r1", "cancelled");
  assert_eq!(wire.seen(), [ONSET, ONSET], "the request is not over");
  wire.speech_stopped("b");
  wire.words("b", "the web agent?");
  wire.response("r2");
  assert_eq!(wire.seen(), []);
  wire.call("r2", "c1");
  assert_eq!(wire.seen(), admitted("Can you check the web agent?", &[called("c1")]));
}

#[tokio::test(start_paused = true)]
async fn repeated_vad_starts_for_one_item_need_only_one_transcript() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.get(&json!({"type":"input_audio_buffer.speech_stopped","item_id":"a"}));
  wire.utterance("a", "Tell web to run the tests.");
  wire.response("r1");
  assert_eq!(wire.seen(), [ONSET, ONSET]);
  wire.call("r1", "c1");
  assert_eq!(wire.seen(), admitted("Tell web to run the tests.", &[called("c1")]));
}

#[tokio::test(start_paused = true)]
async fn speech_without_a_response_does_not_join_the_next_turn() {
  let mut wire = Wire::open();
  wire.utterance("a", "pass me the salt");
  wire.pass(SETTLE).await;
  assert_eq!(wire.seen(), [ONSET, IGNORED], "nothing else would settle its onset");
  wire.utterance("b", "How is web?");
  wire.response("r1");
  wire.text("r1", "Done.");
  let mut expected = turn("How is web?", &[delta("Done.")]);
  expected.insert(1, recorded("pass me the salt"));
  assert_eq!(wire.seen(), expected);
}

#[tokio::test(start_paused = true)]
async fn a_late_response_still_admits_its_speech() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.pass(SETTLE).await;
  assert_eq!(wire.seen(), [ONSET, IGNORED]);
  wire.response("r1");
  wire.text("r1", "Done.");
  assert_eq!(wire.seen(), admitted("How is web?", &[delta("Done.")]));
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
  assert_eq!(wire.seen(), [ONSET, IGNORED]);
  assert_eq!(wire.sent(), ["conversation.item.create", "response.create"]);
  wire.response("r1");
  wire.text("r1", "Web finished.");
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [delta("Web finished."), ProviderEvent::TurnDone]);
}

#[tokio::test(start_paused = true)]
async fn an_app_message_waits_while_someone_speaks_again() {
  let mut wire = Wire::open();
  wire.utterance("a", "Here is the salt.");
  wire.response("r1");
  wire.done("r1", "completed");
  wire.speech_started("b");
  wire.client.command(Command::Message {
    text: "Web finished.".to_owned(),
    follow_up: true,
  });
  wire.pass(SETTLE).await;
  assert_eq!(wire.seen(), [ONSET, recorded("Here is the salt."), IGNORED, ONSET]);
  assert_eq!(wire.sent(), [""; 0], "the microphone is already busy again");
  wire.speech_stopped("b");
  wire.words("b", "What is in the oven?");
  wire.response("r2");
  wire.done("r2", "completed");
  assert_eq!(wire.seen(), [recorded("What is in the oven?"), IGNORED]);
  assert_eq!(wire.sent(), ["conversation.item.create", "response.create"]);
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
  assert_eq!(wire.seen(), [ONSET, IGNORED], "the turn goes on");
  wire.response("r3");
  wire.text("r3", "Web is done.");
  wire.done("r3", "completed");
  assert_eq!(wire.seen(), [delta("Web is done."), ProviderEvent::TurnDone]);
  assert_eq!(wire.sent(), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn an_answer_does_not_take_credit_for_a_result_that_arrived_during_it() {
  let mut wire = Wire::open();
  wire.utterance("a", "Check web.");
  wire.response("r1");
  wire.call("r1", "lookup");
  wire.done("r1", "completed");
  wire.seen();
  wire.utterance("b", "Wait. Don't send anything.");
  wire.response("r2");
  wire.client.command(Command::FunctionOutput {
    call_id: "lookup".to_owned(),
    output: "web finished".to_owned(),
  });
  assert_eq!(wire.sent(), ["conversation.item.create"]);
  wire.text("r2", "I won't.");
  wire.done("r2", "completed");
  assert_eq!(
    wire.seen(),
    turn(
      "Wait. Don't send anything.",
      &[delta("I won't."), ProviderEvent::TurnDone]
    )
  );
  assert_eq!(wire.sent(), ["response.create"], "the lookup still needs an answer");
  wire.response("r3");
  wire.text("r3", "Web finished.");
  wire.done("r3", "completed");
  assert_eq!(wire.seen(), [delta("Web finished."), ProviderEvent::TurnDone]);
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
async fn a_lost_connection_keeps_unanswered_words_and_the_result_of_a_call() {
  let mut wire = Wire::open();
  wire.get(&json!({"type":"conversation.created","conversation":{"id":"old"}}));
  wire.utterance("a", "How is web?");
  wire.response("r1");
  wire.call("r1", "c1");
  wire.utterance("b", "pass me the salt");
  wire.client.command(Command::Disconnect);
  assert_eq!(
    wire.seen(),
    [
      turn("How is web?", &[called("c1")]),
      vec![
        ONSET,
        recorded("pass me the salt"),
        ProviderEvent::Closed(Some("disconnected".to_owned())),
      ],
    ]
    .concat()
  );
  assert_eq!(wire.client.conversation_id.as_deref(), Some("old"));
  wire.client.command(Command::FunctionOutput {
    call_id: "c1".to_owned(),
    output: "web finished".to_owned(),
  });

  (wire.sent, wire.events) = Wire::connect(&mut wire.client);
  wire.get(&json!({"type": "session.updated"}));
  let sent = wire.sent.try_recv().unwrap();
  let output: Value = serde_json::from_str(sent.to_text().unwrap()).unwrap();
  assert_eq!(output["item"]["type"], "function_call_output");
  assert_eq!(output["item"]["call_id"], "c1");
  assert_eq!(wire.sent(), ["response.create"]);
  wire.words("b", "pass me the salt");
  wire.response("r2");
  wire.text("r2", "Web finished.");
  assert_eq!(wire.seen(), [ProviderEvent::Ready, delta("Web finished.")]);
}

#[tokio::test(start_paused = true)]
async fn no_sound_of_an_earlier_turn_follows_newer_speech() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.response("r1");
  wire.voice(1);
  assert_eq!(wire.seen(), turn("How is web?", &[audio(1)]));
  wire.speech_started("b");
  assert_eq!(wire.seen(), [ONSET], "at once");
  wire.voice(2);
  assert_eq!(wire.seen(), []);

  // The reply had not said anything yet. It still answers the first request.
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.response("r1");
  wire.speech_started("b");
  wire.voice(3);
  assert_eq!(wire.seen(), [vec![ONSET, ONSET], admitted("How is web?", &[])].concat());
}

#[tokio::test(start_paused = true)]
async fn an_interrupted_answer_stays_silent_until_the_next_reply() {
  let mut wire = Wire::open();
  wire.client.command(Command::Message {
    text: "web finished".to_owned(),
    follow_up: true,
  });
  wire.response("r1");
  wire.voice(1);
  wire.speech_started("a");
  wire.voice(2);
  wire.speech_stopped("a");
  wire.json_voice("r1", 3);
  wire.done("r1", "cancelled");
  wire.voice(4);
  assert_eq!(wire.seen(), [audio(1), ONSET, ProviderEvent::TurnDone]);
  wire.words("a", "Which one?");
  wire.response("r2");
  wire.voice(5);
  assert_eq!(wire.seen(), admitted("Which one?", &[audio(5)]));
  wire.voice(6);
  assert_eq!(wire.seen(), [audio(6)]);
}

#[tokio::test(start_paused = true)]
async fn speech_after_a_finished_turn_is_reported_at_once() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.response("r1");
  wire.voice(1);
  wire.done("r1", "completed");
  wire.seen();
  // The session can still be playing the reply.
  wire.speech_started("b");
  assert_eq!(wire.seen(), [ONSET]);
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_begins_while_someone_speaks_is_not_played_over_them() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.speech_started("b");
  wire.response("r1");
  wire.voice(1);
  wire.call("r1", "c1");
  assert_eq!(
    wire.seen(),
    [vec![ONSET, ONSET], admitted("How is web?", &[called("c1")])].concat()
  );
}

#[test]
fn the_wire_log_leaves_out_what_the_microphone_picked_up() {
  for event in [
    json!({"type":"response.function_call_arguments.done","arguments":"salt"}),
    json!({"type":"response.output_audio_transcript.delta","delta":"salt"}),
    json!({"type":"response.done","response":{"output":[{"text":"salt"}]}}),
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
