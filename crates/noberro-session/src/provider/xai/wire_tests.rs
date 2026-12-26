//! Realistic orders of server events, and what the session and the server get for them.

use std::time::Duration;

use super::*;
use crate::config::Speed;

const ONSET: ProviderEvent = ProviderEvent::SpeechOnset;
const IGNORED: ProviderEvent = ProviderEvent::SpeechIgnored;
const DISCARD: ProviderEvent = ProviderEvent::DiscardPreview;
const PENDING: ProviderEvent = ProviderEvent::SpeechCheck(SpeechCheck::Pending);
const DIRECTED: ProviderEvent = ProviderEvent::SpeechCheck(SpeechCheck::Directed);
const ROOM: ProviderEvent = ProviderEvent::SpeechCheck(SpeechCheck::Room);
const UNCLEAR: ProviderEvent = ProviderEvent::SpeechCheck(SpeechCheck::Unclear);

/// A scripted answer or an unresolved check. The wire never reaches a provider.
struct Judge(Option<&'static str>);

impl super::super::TextProvider for Judge {
  fn complete<'a>(&'a self, _: &'a str, _: &'a str) -> crate::util::BoxFuture<'a, Result<String, String>> {
    match self.0 {
      Some(reply) => Box::pin(std::future::ready(Ok(reply.to_owned()))),
      None => Box::pin(std::future::pending()),
    }
  }
}

struct Unavailable;

impl super::super::TextProvider for Unavailable {
  fn complete<'a>(&'a self, _: &'a str, _: &'a str) -> crate::util::BoxFuture<'a, Result<String, String>> {
    Box::pin(std::future::ready(Err("xAI 403: access denied".to_owned())))
  }
}

struct RecordingJudge(mpsc::UnboundedSender<Value>);

impl super::super::TextProvider for RecordingJudge {
  fn complete<'a>(&'a self, _: &'a str, input: &'a str) -> crate::util::BoxFuture<'a, Result<String, String>> {
    self.0.send(serde_json::from_str(input).unwrap()).unwrap();
    Box::pin(std::future::ready(Ok(r#"{"addressed":true,"excerpt":""}"#.to_owned())))
  }
}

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
    client.address.reviewer = std::sync::Arc::new(Judge(None));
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

  fn propose(&mut self, id: &str) {
    self.get(&json!({"type": "response.created", "response": {"id": id, "status": "in_progress"}}));
  }

  fn accept(&mut self) {
    if self.client.address.pending()
      && let Some(words) = self.client.speech.words()
    {
      self
        .client
        .report(Report::Reviewed(self.client.address.token, Decision::Direct(words)));
    }
  }

  fn response(&mut self, id: &str) {
    self.propose(id);
    self.accept();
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

  fn verdict(&mut self, decision: Decision) {
    self
      .client
      .report(Report::Reviewed(self.client.address.token, decision));
  }
}

/// The person's turn as the session gets it, then `rest`.
fn turn(words: &str, rest: &[ProviderEvent]) -> Vec<ProviderEvent> {
  let mut events = vec![ONSET, PENDING];
  events.extend(admitted(words, rest));
  events
}

fn admitted(words: &str, rest: &[ProviderEvent]) -> Vec<ProviderEvent> {
  let mut events = vec![
    DIRECTED,
    ProviderEvent::UserSpeechStarted,
    ProviderEvent::UserSpeechStopped,
    heard(words),
  ];
  events.extend_from_slice(rest);
  events
}

fn preview(sample: i16) -> ProviderEvent {
  ProviderEvent::PreviewAudio(vec![sample])
}

fn audio(sample: i16) -> ProviderEvent {
  ProviderEvent::Audio(vec![sample])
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
  assert_eq!(wire.seen(), [ONSET, PENDING, DIRECTED, IGNORED]);
  assert_eq!(wire.sent(), [""; 0]);

  wire.utterance("b", "How is web?");
  wire.response("r2");
  assert_eq!(
    wire.seen(),
    [ONSET, PENDING],
    "a response that only started is no answer"
  );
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
async fn a_tool_call_admits_the_speech_and_waits_for_its_late_words() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.call("r1", "c1");
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [ONSET, PENDING]);
  wire.words("a", "How is web?");
  assert_eq!(wire.seen(), [], "the transcript is not a verdict");
  wire.accept();
  assert_eq!(
    wire.seen(),
    admitted("How is web?", &[called("c1"), ProviderEvent::TurnDone])
  );
  wire.words("a", "How is web?");
  wire.pass(WORDS_WAIT).await;
  assert_eq!(wire.seen(), [], "told once");
  assert_eq!(wire.sent(), [""; 0], "the call still has no output");
}

#[tokio::test(start_paused = true)]
async fn missing_words_do_not_release_a_call_or_its_siblings() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.call("r1", "c1");
  assert_eq!(wire.seen(), [ONSET, PENDING]);
  wire.pass(WORDS_WAIT).await;
  assert_eq!(wire.seen(), [UNCLEAR]);
  wire.call("r1", "c2");
  wire.done("r1", "completed");
  wire.words("a", "How is web?");
  assert_eq!(wire.seen(), []);
  wire.client.command(Command::Message {
    text: "Now check api.".to_owned(),
    follow_up: false,
  });
  assert_eq!(
    wire.sent(),
    [
      "conversation.item.delete",
      "conversation.item.create",
      "response.create"
    ]
  );
}

#[tokio::test(start_paused = true)]
async fn a_spoken_answer_is_heard_before_its_words_and_verdict_but_not_reported() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.voice(7);
  assert_eq!(wire.seen(), [ONSET, PENDING, preview(7)]);
  wire.words("a", "Hello.");
  assert_eq!(wire.seen(), []);
  wire.accept();
  assert_eq!(wire.seen(), admitted("Hello.", &[]), "the sound is not sent twice");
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
    [ONSET, ProviderEvent::TurnDone, PENDING, DIRECTED, IGNORED]
  );

  wire.utterance("c", "Stop, check api.");
  assert_eq!(wire.seen(), [ONSET]);
  wire.response("r3");
  wire.text("r1", "late");
  assert_eq!(wire.seen(), [PENDING], "a late delta cannot speak for a different turn");
  wire.voice(3);
  assert_eq!(
    wire.seen(),
    admitted("Stop, check api.", &[ProviderEvent::Audio(vec![3])])
  );
}

#[tokio::test(start_paused = true)]
async fn speech_split_by_a_pause_is_one_turn() {
  let mut wire = Wire::open();
  wire.utterance("a", "Can you check");
  wire.response("r1");
  wire.speech_started("b");
  wire.done("r1", "cancelled");
  assert_eq!(
    wire.seen(),
    [ONSET, PENDING, ONSET, DIRECTED],
    "no playback or transcript from the cut-off proposal"
  );
  wire.speech_stopped("b");
  wire.words("b", "the web agent?");
  wire.response("r2");
  assert_eq!(wire.seen(), [PENDING]);
  wire.call("r2", "c1");
  assert_eq!(wire.seen(), admitted("Can you check the web agent?", &[called("c1")]));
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
  assert_eq!(wire.seen(), turn("How is web?", &[delta("Done.")]));
}

#[tokio::test(start_paused = true)]
async fn a_late_response_still_admits_its_speech() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.pass(SETTLE).await;
  assert_eq!(wire.seen(), [ONSET, IGNORED]);
  wire.response("r1");
  assert_eq!(wire.seen(), [PENDING]);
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
  wire.pass(WORDS_WAIT).await;
  assert_eq!(wire.sent(), ["conversation.item.delete", "response.create"]);
  assert_eq!(
    wire.seen(),
    [ONSET, PENDING, UNCLEAR],
    "reads can continue, but changes need confirmation"
  );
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
async fn a_lost_connection_drops_unchecked_calls_and_late_verdicts() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.response("r1");
  wire.call("r1", "c1");
  wire.utterance("b", "pass me the salt");
  let token = wire.client.address.token;
  wire.client.command(Command::Disconnect);
  assert_eq!(
    wire.seen(),
    [
      ONSET,
      PENDING,
      ONSET,
      UNCLEAR,
      ProviderEvent::Closed(Some("disconnected".to_owned()))
    ]
  );

  (wire.sent, wire.events) = Wire::connect(&mut wire.client);
  wire.get(&json!({"type": "session.updated"}));
  wire
    .client
    .report(Report::Reviewed(token, Decision::Direct("Too late".to_owned())));
  wire.words("b", "pass me the salt");
  wire.response("r2");
  wire.text("r2", "Hello.");
  assert_eq!(wire.seen(), [ProviderEvent::Ready, delta("Hello.")]);
}

#[tokio::test(start_paused = true)]
async fn an_answer_to_an_aside_never_reaches_playback_history_or_tools() {
  let mut wire = Wire::open();
  wire.client.address.reviewer = std::sync::Arc::new(Judge(Some(r#"{"addressed":false,"excerpt":""}"#)));
  wire.utterance("a", "Could you pass me the salt?");
  wire.propose("r1");
  wire.get(&json!({"type":"response.output_item.added","response_id":"r1","item":{"id":"reply","type":"message"}}));
  wire.text("r1", "Of course.");
  wire.voice(8);
  wire.get(
    &json!({"type":"response.output_item.added","response_id":"r1","item":{"id":"action","type":"function_call"}}),
  );
  wire.call("r1", "c1");
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [ONSET, PENDING, preview(8)]);
  // A second turn arrives before the first review, with its transcript after its proposed reply.
  wire.speech_started("b");
  wire.speech_stopped("b");
  wire.propose("r2");
  wire.text("r2", "Web finished.");
  wire.words("b", "How is web?");
  wire.done("r2", "completed");
  let reply = wire.reports.recv().await.unwrap();
  wire.client.report(reply);
  assert_eq!(
    wire.seen(),
    [ONSET, DISCARD, PENDING],
    "no release before the second decision"
  );
  for item in ["action", "reply", "a"] {
    let sent = wire.sent.try_recv().unwrap();
    let event: Value = serde_json::from_str(sent.to_text().unwrap()).unwrap();
    assert_eq!(event, json!({"type":"conversation.item.delete","item_id":item}));
  }
  wire.accept();
  wire.text("r1", "Late.");
  assert_eq!(
    wire.seen(),
    admitted("How is web?", &[delta("Web finished."), ProviderEvent::TurnDone])
  );
}

#[tokio::test(start_paused = true)]
async fn repeated_vad_starts_for_one_item_need_only_one_transcript() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.get(&json!({"type":"input_audio_buffer.speech_stopped","item_id":"a"}));
  wire.utterance("a", "Tell web to run the tests.");
  wire.response("r1");
  assert_eq!(wire.seen(), [ONSET, ONSET, PENDING]);
  wire.call("r1", "c1");
  assert_eq!(wire.seen(), admitted("Tell web to run the tests.", &[called("c1")]));
}

#[tokio::test(start_paused = true)]
async fn only_the_exact_request_in_a_mixed_turn_goes_back_for_a_fresh_answer() {
  let mut wire = Wire::open();
  wire.client.address.reviewer = std::sync::Arc::new(Judge(Some(r#"{"addressed":true,"excerpt":"Do not send it."}"#)));
  wire.utterance("a", "Here is your coffee. Do not send it.");
  wire.propose("r1");
  wire.call("r1", "untrusted");
  wire.done("r1", "completed");
  wire.pass(Duration::from_millis(10)).await;
  assert_eq!(wire.seen(), turn("Do not send it.", &[]));
  let messages: Vec<Value> = std::iter::from_fn(|| wire.sent.try_recv().ok())
    .map(|m| serde_json::from_str(m.to_text().unwrap()).unwrap())
    .collect();
  assert_eq!(messages[0]["type"], "conversation.item.delete");
  assert_eq!(messages[1]["item"]["content"][0]["text"], "Do not send it.");
  assert_eq!(messages[2]["type"], "response.create");
  wire.response("r2");
  wire.text("r2", "I won't.");
  wire.done("r2", "completed");
  assert_eq!(wire.seen(), [delta("I won't."), ProviderEvent::TurnDone]);
}

#[tokio::test(start_paused = true)]
async fn failed_or_fabricated_verdicts_cannot_authorize_anything() {
  for reply in [
    None,
    Some("not JSON"),
    Some(r#"{"addressed":true,"excerpt":"Send it."}"#),
    Some(r#"{"addressed":false,"excerpt":"Wait."}"#),
  ] {
    let mut wire = Wire::open();
    wire.client.address.reviewer = std::sync::Arc::new(Judge(reply));
    wire.utterance("a", "Wait.");
    wire.propose("r1");
    wire.voice(8);
    wire.call("r1", "c1");
    wire.done("r1", "completed");
    wire.pass(Duration::from_secs(6)).await;
    assert_eq!(wire.seen(), [ONSET, PENDING, preview(8), DISCARD, UNCLEAR]);
    assert_eq!(wire.sent(), ["conversation.item.delete"]);
  }
}

#[tokio::test(start_paused = true)]
async fn a_failed_speech_check_blocks_changes_before_an_owed_reply() {
  let mut wire = Wire::open();
  wire.utterance("a", "If the tests pass, send the release message.");
  wire.response("r1");
  wire.call("r1", "read");
  wire.done("r1", "completed");
  wire.seen();
  wire.speech_started("b");
  wire.client.command(Command::FunctionOutput {
    call_id: "read".to_owned(),
    output: "tests passed".to_owned(),
  });
  wire.speech_stopped("b");
  wire.words("b", "Wait. Don't send it.");
  wire.client.address.reviewer = std::sync::Arc::new(Unavailable);
  wire.propose("r2");
  wire.done("r2", "completed");
  wire.pass(Duration::ZERO).await;
  assert_eq!(wire.seen(), [ONSET, PENDING, UNCLEAR]);
  assert_eq!(
    wire.sent(),
    [
      "conversation.item.create",
      "conversation.item.delete",
      "response.create"
    ]
  );
}

#[tokio::test(start_paused = true)]
async fn a_rejection_deletes_each_item_once_across_both_wire_formats() {
  let mut wire = Wire::open();
  wire.client.address.reviewer = std::sync::Arc::new(Judge(Some(r#"{"addressed":false,"excerpt":""}"#)));
  wire.utterance("a", "Here is the salt.");
  wire.propose("r1");
  wire.pass(Duration::ZERO).await;
  assert_eq!(wire.seen(), [ONSET, PENDING, ROOM]);
  for kind in ["response.output_item.added", "response.output_item.done"] {
    wire.get(&json!({"type":kind,"response_id":"r1","item":{"id":"reply","type":"web_search_call"}}));
  }
  wire.get(
    &json!({"type":"response.done","response":{"id":"r1","status":"completed",
    "output":[{"id":"reply"},{"id":"action"}]}}),
  );
  for item in ["action", "reply", "a"] {
    let sent = wire.sent.try_recv().unwrap();
    let event: Value = serde_json::from_str(sent.to_text().unwrap()).unwrap();
    assert_eq!(event, json!({"type":"conversation.item.delete","item_id":item}));
  }
  assert_eq!(wire.sent(), [""; 0]);
  assert_eq!(wire.seen(), []);
}

#[tokio::test(start_paused = true)]
async fn a_held_response_does_not_send_messages_between_queued_speech_turns() {
  let mut wire = Wire::open();
  wire.client.address.reviewer = std::sync::Arc::new(Judge(Some(r#"{"addressed":false,"excerpt":""}"#)));
  wire.utterance("a", "Here is the salt.");
  wire.propose("r1");
  wire.done("r1", "completed");
  wire.speech_started("b");
  wire.client.command(Command::Message {
    text: "Web finished.".to_owned(),
    follow_up: true,
  });
  wire.pass(SETTLE).await;
  assert_eq!(
    wire.seen(),
    [ONSET, PENDING, ONSET],
    "even an onset in the backlog keeps changes on hold"
  );
  assert_eq!(
    wire.sent(),
    ["conversation.item.delete"],
    "the microphone is already busy again"
  );
  wire.speech_stopped("b");
  wire.words("b", "What is in the oven?");
  wire.propose("r2");
  wire.done("r2", "completed");
  wire.pass(Duration::ZERO).await;
  assert_eq!(wire.seen(), [PENDING, ROOM]);
  assert_eq!(
    wire.sent(),
    [
      "conversation.item.delete",
      "conversation.item.create",
      "response.create"
    ]
  );
}

#[tokio::test(start_paused = true)]
async fn a_correction_without_a_server_answer_cannot_be_cleared_by_an_earlier_aside() {
  let mut wire = Wire::open();
  wire.client.address.reviewer = std::sync::Arc::new(Judge(Some(r#"{"addressed":false,"excerpt":""}"#)));
  wire.utterance("a", "Pass the salt.");
  wire.propose("r1");
  wire.done("r1", "completed");
  wire.utterance("b", "Wait, don't send it.");
  wire.pass(Duration::ZERO).await;
  assert_eq!(wire.seen(), [ONSET, PENDING, ONSET]);
  wire.pass(SETTLE).await;
  assert_eq!(wire.seen(), [UNCLEAR]);
}

#[tokio::test(start_paused = true)]
async fn a_buffered_answer_does_not_take_credit_for_a_result_that_arrived_later() {
  let mut wire = Wire::open();
  wire.utterance("a", "Check web.");
  wire.response("r1");
  wire.call("r1", "lookup");
  wire.done("r1", "completed");
  wire.seen();
  wire.utterance("b", "Pass the salt.");
  wire.propose("r2");
  let token = wire.client.address.token;
  wire.done("r2", "completed");
  wire.utterance("c", "Wait. Don't send anything.");
  wire.propose("r3");
  wire.text("r3", "I won't.");
  wire.done("r3", "completed");
  wire.client.command(Command::FunctionOutput {
    call_id: "lookup".to_owned(),
    output: "web finished".to_owned(),
  });
  assert_eq!(wire.sent(), ["conversation.item.create"]);
  wire.client.report(Report::Reviewed(token, Decision::Room));
  assert_eq!(
    wire.seen(),
    [ONSET, PENDING, ONSET, PENDING],
    "never authorize the earlier change"
  );
  assert_eq!(wire.sent(), ["conversation.item.delete"]);
  wire.accept();
  assert_eq!(
    wire.seen(),
    admitted(
      "Wait. Don't send anything.",
      &[delta("I won't."), ProviderEvent::TurnDone]
    )
  );
  assert_eq!(wire.sent(), ["response.create"], "the lookup still needs an answer");
  wire.response("r4");
  wire.text("r4", "Web finished.");
  wire.done("r4", "completed");
  assert_eq!(wire.seen(), [delta("Web finished."), ProviderEvent::TurnDone]);
  assert_eq!(wire.sent(), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_check_lost_during_a_lookup_carries_the_result_to_the_fresh_conversation() {
  let mut wire = Wire::open();
  wire.get(&json!({"type":"conversation.created","conversation":{"id":"old"}}));
  wire.utterance("a", "How is web?");
  wire.response("r1");
  wire.call("r1", "c1");
  wire.done("r1", "completed");
  wire.seen();
  wire.utterance("b", "Wait.");
  wire.propose("r2");
  wire.client.command(Command::Disconnect);
  assert_eq!(
    wire.seen(),
    [
      ONSET,
      PENDING,
      UNCLEAR,
      ProviderEvent::Closed(Some("disconnected".to_owned()))
    ]
  );
  assert_eq!(wire.client.conversation_id, None);
  wire.client.command(Command::FunctionOutput {
    call_id: "c1".to_owned(),
    output: "web finished".to_owned(),
  });
  (wire.sent, wire.events) = Wire::connect(&mut wire.client);
  wire.get(&json!({"type":"session.updated"}));
  let sent = wire.sent.try_recv().unwrap();
  let message: Value = serde_json::from_str(sent.to_text().unwrap()).unwrap();
  assert_eq!(message["item"]["type"], "message");
  let text = message["item"]["content"][0]["text"].as_str().unwrap();
  assert!(text.contains("check_agents") && text.contains("web finished"));
  assert_eq!(wire.sent(), ["response.create"]);
}

#[tokio::test(start_paused = true)]
async fn a_short_answer_is_checked_against_what_the_person_heard_and_the_work_in_flight() {
  let mut wire = Wire::open();
  let (tx, mut inputs) = mpsc::unbounded_channel();
  wire.client.address.reviewer = std::sync::Arc::new(RecordingJudge(tx));
  wire.utterance("a", "Check web.");
  wire.propose("r1");
  wire.text("r1", "Web is still working.");
  wire.done("r1", "completed");
  wire.pass(Duration::ZERO).await;
  assert_eq!(inputs.try_recv().unwrap()["previous_request"], "");
  wire.client.command(Command::Message {
    text: "Internal update for the next answer.".to_owned(),
    follow_up: true,
  });
  wire.response("r2");
  wire.text("r2", "Web finished. ");
  wire.text("r2", "Read the result?");
  wire.done("r2", "completed");
  wire.seen();
  wire.utterance("b", "Yes.");
  wire.propose("r3");
  wire.call("r3", "c1");
  wire.done("r3", "completed");
  wire.pass(Duration::ZERO).await;
  assert_eq!(
    inputs.try_recv().unwrap(),
    json!({
      "speech":"Yes.", "previous_request":"Check web.",
      "previous_answer":"Web finished. Read the result?", "pending_work":false
    })
  );
  assert_eq!(wire.seen(), turn("Yes.", &[called("c1"), ProviderEvent::TurnDone]));
  wire.utterance("c", "Wait.");
  wire.propose("r4");
  wire.text("r4", "Waiting.");
  wire.pass(Duration::ZERO).await;
  assert_eq!(
    inputs.try_recv().unwrap(),
    json!({
      "speech":"Wait.", "previous_request":"Yes.", "previous_answer":"", "pending_work":true
    })
  );
  assert_eq!(wire.seen(), turn("Wait.", &[delta("Waiting.")]));
}

#[tokio::test(start_paused = true)]
async fn a_slow_check_holds_back_everything_but_the_sound_and_repeats_none_of_it() {
  let mut wire = Wire::open();
  wire.utterance("a", "Check web.");
  wire.propose("r1");
  wire.voice(0);
  assert_eq!(wire.seen(), [ONSET, PENDING], "silence is no answer");
  wire.text("r1", "Checking.");
  wire.voice(5);
  assert_eq!(wire.seen(), [preview(5)], "without waiting for the check");
  wire.voice(0);
  wire.json_voice("r1", 6);
  wire.call("r1", "c1");
  assert_eq!(wire.seen(), [preview(0), preview(6)]);
  wire.accept();
  wire.voice(7);
  wire.done("r1", "completed");
  assert_eq!(
    wire.seen(),
    admitted(
      "Check web.",
      &[delta("Checking."), called("c1"), audio(7), ProviderEvent::TurnDone]
    )
  );
  assert_eq!(wire.sent(), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn an_answer_of_sound_alone_is_admitted_after_its_preview() {
  let mut wire = Wire::open();
  wire.utterance("a", "Hello.");
  wire.propose("r1");
  wire.voice(5);
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [ONSET, PENDING, preview(5)]);
  wire.accept();
  assert_eq!(wire.seen(), admitted("Hello.", &[ProviderEvent::TurnDone]));
}

#[tokio::test(start_paused = true)]
async fn a_rejected_reply_takes_its_preview_back() {
  let mut wire = Wire::open();
  wire.utterance("a", "Pass the salt.");
  wire.propose("r1");
  wire.voice(1);
  wire.call("r1", "c1");
  wire.verdict(Decision::Room);
  wire.voice(2);
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [ONSET, PENDING, preview(1), DISCARD, ROOM]);

  wire.utterance("b", "How is web?");
  wire.propose("r2");
  wire.json_voice("r1", 3);
  assert_eq!(wire.seen(), [ONSET, PENDING], "late sound of the rejected reply");
  wire.json_voice("r2", 4);
  assert_eq!(wire.seen(), [preview(4)]);
}

#[tokio::test(start_paused = true)]
async fn a_preview_of_a_mixed_turn_is_gone_before_the_request_takes_the_floor() {
  let mut wire = Wire::open();
  wire.utterance("a", "Here is your coffee. Do not send it.");
  wire.propose("r1");
  wire.voice(1);
  wire.call("r1", "c1");
  wire.verdict(Decision::Mixed("Do not send it.".to_owned()));
  assert_eq!(wire.seen(), [ONSET, PENDING, preview(1), DISCARD]);
  wire.voice(2);
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), admitted("Do not send it.", &[]));
}

#[tokio::test(start_paused = true)]
async fn missing_words_and_a_lost_connection_take_the_preview_back() {
  let mut wire = Wire::open();
  wire.speech_started("a");
  wire.speech_stopped("a");
  wire.propose("r1");
  wire.voice(1);
  wire.pass(WORDS_WAIT).await;
  wire.voice(2);
  wire.done("r1", "completed");
  assert_eq!(wire.seen(), [ONSET, PENDING, preview(1), DISCARD, UNCLEAR]);

  wire.utterance("b", "How is web?");
  wire.propose("r2");
  wire.voice(3);
  wire.client.command(Command::Disconnect);
  assert_eq!(
    wire.seen(),
    [
      ONSET,
      PENDING,
      preview(3),
      DISCARD,
      UNCLEAR,
      ProviderEvent::Closed(Some("disconnected".to_owned()))
    ]
  );
}

#[tokio::test(start_paused = true)]
async fn no_sound_of_an_earlier_turn_follows_newer_speech() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.propose("r1");
  wire.voice(1);
  wire.speech_started("b");
  assert_eq!(wire.seen(), [ONSET, PENDING, preview(1), ONSET], "at once");
  wire.voice(2);
  assert_eq!(wire.seen(), []);
  wire.accept();
  assert_eq!(wire.seen(), admitted("How is web?", &[]));

  // The same without a backlog: the check was over, but the reply had not said anything yet.
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.response("r1");
  wire.speech_started("b");
  wire.voice(3);
  assert_eq!(
    wire.seen(),
    [vec![ONSET, PENDING, ONSET], admitted("How is web?", &[])].concat()
  );
}

#[tokio::test(start_paused = true)]
async fn an_interrupted_answer_stays_silent_until_the_next_reply() {
  let mut wire = Wire::open();
  wire.client.command(Command::Message {
    text: "web finished".to_owned(),
    follow_up: true,
  });
  wire.propose("r1");
  wire.voice(1);
  wire.speech_started("a");
  wire.voice(2);
  wire.speech_stopped("a");
  wire.json_voice("r1", 3);
  wire.done("r1", "cancelled");
  wire.voice(4);
  assert_eq!(wire.seen(), [audio(1), ONSET, ProviderEvent::TurnDone]);
  wire.words("a", "Which one?");
  wire.propose("r2");
  wire.voice(5);
  assert_eq!(wire.seen(), [PENDING, preview(5)]);
  wire.accept();
  wire.voice(6);
  assert_eq!(wire.seen(), admitted("Which one?", &[audio(6)]));
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_begins_while_someone_speaks_is_not_played_over_them() {
  let mut wire = Wire::open();
  wire.utterance("a", "How is web?");
  wire.speech_started("b");
  wire.propose("r1");
  wire.voice(1);
  assert_eq!(wire.seen(), [ONSET, ONSET, PENDING]);
  wire.accept();
  wire.call("r1", "c1");
  assert_eq!(wire.seen(), admitted("How is web?", &[called("c1")]));
}

#[tokio::test(start_paused = true)]
async fn a_preview_rejected_under_newer_speech_does_not_release_held_changes() {
  let mut wire = Wire::open();
  wire.utterance("a", "Pass the salt.");
  wire.propose("r1");
  wire.voice(1);
  wire.speech_started("b");
  wire.done("r1", "cancelled");
  wire.verdict(Decision::Room);
  assert_eq!(
    wire.seen(),
    [ONSET, PENDING, preview(1), ONSET, DISCARD],
    "Room would let changes through before the newer speech is checked"
  );
  wire.speech_stopped("b");
  wire.pass(SETTLE).await;
  assert_eq!(wire.seen(), [UNCLEAR], "the newer speech got no response");
}

#[tokio::test(start_paused = true)]
async fn a_queued_reply_is_previewed_once_its_own_check_begins() {
  for newer in [false, true] {
    let mut wire = Wire::open();
    wire.utterance("a", "How is web?");
    wire.propose("r1");
    wire.voice(1);
    wire.done("r1", "completed");
    wire.utterance("b", "And api?");
    wire.propose("r2");
    wire.voice(2);
    wire.done("r2", "completed");
    let mut onsets = vec![ONSET, PENDING, preview(1), ONSET];
    if newer {
      wire.speech_started("c");
      onsets.push(ONSET);
    }
    assert_eq!(wire.seen(), onsets, "nothing of a reply behind an undecided one");

    wire.accept();
    let mut first = admitted("How is web?", &[ProviderEvent::TurnDone, PENDING]);
    if !newer {
      first.push(preview(2));
    }
    assert_eq!(wire.seen(), first);

    wire.accept();
    assert_eq!(wire.seen(), admitted("And api?", &[ProviderEvent::TurnDone]));
  }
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
