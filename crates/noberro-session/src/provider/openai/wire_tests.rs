//! The wire behavior against a fake Live server: a real WebSocket over an in-memory pipe, on paused time.

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::io::DuplexStream;
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;

use super::tests::{line, setup};
use super::turns::{ANSWER_WAIT, HANDOVER_LEADS, USER_PAUSE};
use super::*;
use crate::config::Speed;
use crate::provider::FunctionSpec;

type Events = mpsc::UnboundedReceiver<ProviderEvent>;

/// Samples of one chunk of Live's output stream: 100 ms.
const CHUNK: usize = 2_400;
/// A sample of speech.
const LOUD: i16 = 8_000;

/// The server's end of every connection the provider opens.
struct Servers(mpsc::UnboundedReceiver<DuplexStream>);

/// One accepted connection.
struct Server {
  socket: WebSocketStream<DuplexStream>,
  authorization: String,
}

fn dialer() -> (Dial, Servers) {
  let (ends, servers) = mpsc::unbounded_channel();
  let dial: Dial = Arc::new(move |api_key| {
    let ends = ends.clone();
    Box::pin(async move {
      let (client, server) = tokio::io::duplex(1 << 20);
      ends.send(server).map_err(|_| "the test ended".to_owned())?;
      let mut request = "ws://live.test/v1/live/sessions"
        .into_client_request()
        .map_err(|error| error.to_string())?;
      let bearer = HeaderValue::from_str(&format!("Bearer {api_key}")).map_err(|error| error.to_string())?;
      request.headers_mut().insert(AUTHORIZATION, bearer);
      let (stream, _) = tokio_tungstenite::client_async(request, client)
        .await
        .map_err(|error| error.to_string())?;
      let (write, read) = stream.split();
      let halves: (WsSink, WsStream) = (Box::pin(write), Box::pin(read));
      Ok(halves)
    })
  });
  (dial, Servers(servers))
}

impl Servers {
  async fn accept(&mut self) -> Server {
    let end = self.0.recv().await.expect("the provider dials");
    let mut authorization = String::new();
    let socket = tokio_tungstenite::accept_hdr_async(end, |request: &Request, response: Response| {
      authorization = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
      Ok(response)
    })
    .await
    .expect("the handshake completes");
    Server { socket, authorization }
  }
}

impl Server {
  /// The next JSON event the provider sent.
  async fn next(&mut self) -> Value {
    loop {
      match self
        .socket
        .next()
        .await
        .expect("the provider keeps the socket open")
        .expect("a frame")
      {
        Message::Text(text) => {
          let event: Value = serde_json::from_str(&text).expect("JSON");
          if !is_fill(&event) {
            return event;
          }
        }
        Message::Close(_) => panic!("the provider closed the socket"),
        _ => {}
      }
    }
  }

  /// The next JSON event, the silence that stands in for the microphone included.
  async fn next_any(&mut self) -> Value {
    match self.socket.next().await.expect("the socket is open").expect("a frame") {
      Message::Text(text) => serde_json::from_str(&text).expect("JSON"),
      other => panic!("unexpected frame {other:?}"),
    }
  }

  /// The provider's socket has ended.
  async fn ended(&mut self) -> bool {
    loop {
      match self.socket.next().await {
        None | Some(Err(_) | Ok(Message::Close(_))) => return true,
        Some(Ok(Message::Text(_))) => return false,
        Some(Ok(_)) => {}
      }
    }
  }

  async fn send(&mut self, event: Value) {
    self
      .socket
      .send(Message::text(event.to_string()))
      .await
      .expect("the provider reads");
  }

  /// A Responses streaming event of the backend, in its envelope; `delegation` is the Live delegation it belongs
  /// to, if the Live model started it.
  async fn backend(&mut self, delegation: Option<&str>, event: Value) {
    self
      .send(json!({"type": "response.event", "event_id": "e", "delegation_id": delegation, "event": event}))
      .await;
  }

  async fn function_call(&mut self, call_id: &str, name: &str, arguments: &str) {
    self
      .backend(
        Some("del_1"),
        json!({
          "type": "response.output_item.done",
          "output_index": 0,
          "item": {"type": "function_call", "id": "fc", "call_id": call_id, "name": name, "arguments": arguments, "status": "completed"},
        }),
      )
      .await;
  }

  async fn message(&mut self, delegation: Option<&str>, text: &str) {
    self
      .backend(
        delegation,
        json!({
          "type": "response.output_item.done",
          "output_index": 0,
          "item": {"type": "message", "id": "msg", "role": "assistant", "status": "completed",
            "content": [{"type": "output_text", "text": text, "annotations": []}]},
        }),
      )
      .await;
  }

  async fn says(&mut self, text: &str) {
    self
      .send(
        json!({"type": "session.output_transcript.delta", "event_id": "e", "delta": text, "start_ms": 0, "end_ms": 1}),
      )
      .await;
  }

  async fn hears(&mut self, text: &str) {
    self
      .send(
        json!({"type": "session.input_transcript.delta", "event_id": "e", "delta": text, "start_ms": 0, "end_ms": 1}),
      )
      .await;
  }

  /// A chunk of the output stream, as Live sends it: 100 ms of samples at `level`.
  async fn stream(&mut self, level: i16) {
    let bytes: Vec<u8> = std::iter::repeat_n(level.to_le_bytes(), CHUNK).flatten().collect();
    let delta = base64::engine::general_purpose::STANDARD.encode(bytes);
    self
      .send(json!({"type": "session.output_audio.delta", "delta": delta}))
      .await;
  }

  /// A chunk with speech in it.
  async fn speech(&mut self) {
    self.stream(LOUD).await;
  }

  /// `chunks` chunks of the silence Live sends while the assistant is not speaking.
  async fn silence(&mut self, chunks: usize) {
    for _ in 0..chunks {
      self.stream(0).await;
    }
  }
}

/// The silence the provider sends while no microphone audio comes.
fn is_fill(event: &Value) -> bool {
  event["type"] == "session.input_audio.append"
    && base64::engine::general_purpose::STANDARD
      .decode(event["audio"].as_str().unwrap_or_default())
      .is_ok_and(|bytes| bytes.len() == 2 * INPUT_FILL_SAMPLES && bytes.iter().all(|byte| *byte == 0))
}

fn created() -> Value {
  json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress", "output": []}})
}

fn completed() -> Value {
  json!({"type": "response.completed", "response": {"id": "resp_1", "status": "completed", "output": []}})
}

/// A provider connected to a fake server that has started its session.
async fn started(tools: Vec<ProviderTool>) -> (OpenAiProvider, Events, Server, Servers, Value) {
  let (dial, mut servers) = dialer();
  let provider = OpenAiProvider::with_dial(setup(tools), dial).unwrap();
  let mut events = provider.connect();
  let mut server = servers.accept().await;
  let start = server.next().await;
  server
    .send(json!({"type": "session.started", "event_id": "e", "session": {"id": "live_1"}}))
    .await;
  assert_eq!(events.recv().await, Some(ProviderEvent::Ready));
  (provider, events, server, servers, start)
}

/// The next event, without the reports of backend work, which have their own tests ([`next_any`]).
async fn next(events: &mut Events) -> ProviderEvent {
  loop {
    let event = next_any(events).await;
    if !matches!(event, ProviderEvent::Working(_) | ProviderEvent::BackendResponseStarted) {
      return event;
    }
  }
}

async fn next_any(events: &mut Events) -> ProviderEvent {
  events.recv().await.expect("the connection is open")
}

fn function(name: &str) -> ProviderTool {
  ProviderTool::Function(FunctionSpec {
    name: name.to_owned(),
    description: "Does it.".to_owned(),
    parameters: json!({"type": "object", "properties": {}}),
  })
}

#[tokio::test(start_paused = true)]
async fn the_session_starts_with_a_bearer_key_and_audio_flows_both_ways_once_it_is_ready() {
  let (dial, mut servers) = dialer();
  let provider =
    OpenAiProvider::with_dial(setup(vec![function("check_agents"), ProviderTool::WebSearch]), dial).unwrap();
  let mut events = provider.connect();
  let mut server = servers.accept().await;
  assert_eq!(server.authorization, "Bearer k");
  let start = server.next().await;
  assert_eq!(start["type"], "session.start");
  let session = &start["session"];
  assert_eq!(session["model"], "gpt-live-1.1");
  let voice = session["instructions"].as_str().unwrap();
  assert!(voice.contains("50% faster") && voice.ends_with("\n\nVoice prompt."));
  assert_eq!(session["audio"]["format"], json!({"type": "audio/pcm", "rate": 24_000}));
  assert_eq!(session["audio"]["output"]["voice"], "marin");
  assert_eq!(session["delegation"]["type"], "responses");
  assert_eq!(session["delegation"]["responses"]["model"], "gpt-6.3-astra");
  assert_eq!(session["delegation"]["responses"]["instructions"], "Backend prompt.");
  assert_eq!(session["delegation"]["responses"]["tools"][0]["name"], "check_agents");
  assert_eq!(
    session["delegation"]["responses"]["tools"][1],
    json!({"type": "web_search"})
  );

  provider.send_audio(vec![7, 7]);
  tokio::time::sleep(Duration::from_millis(1)).await;
  server
    .send(json!({"type": "session.started", "event_id": "e", "session": {"id": "live_1"}}))
    .await;
  assert_eq!(next(&mut events).await, ProviderEvent::Ready);
  provider.send_audio(vec![1, -1]);
  assert_eq!(
    server.next().await,
    json!({"type": "session.input_audio.append", "audio": "AQD//w=="}),
    "audio from before the session was ready is dropped, not queued"
  );
}

#[tokio::test(start_paused = true)]
async fn only_the_live_voice_prompt_gets_the_requested_pace() {
  let prompt = prompts::voice_instructions(
    prompts::Offered::default(),
    &[],
    "Speak English.",
    Some("Call me Jordan."),
  );
  for (speed, direction) in [
    (1.0, None),
    (0.75, Some("25% slower")),
    (1.25, Some("25% faster")),
    (1.5, Some("50% faster")),
  ] {
    let (dial, mut servers) = dialer();
    let mut setup = setup(Vec::new());
    "gpt-live-1.2".clone_into(&mut setup.model);
    setup.speed = Speed::new(speed);
    setup
      .delegation
      .as_mut()
      .unwrap()
      .voice_instructions
      .clone_from(&prompt);
    let provider = OpenAiProvider::with_dial(setup, dial).unwrap();
    let _events = provider.connect();
    let mut server = servers.accept().await;
    let start = server.next().await;
    assert_eq!(start["type"], "session.start");
    let session = &start["session"];
    assert_eq!(session["model"], "gpt-live-1.2");
    let voice = session["instructions"].as_str().unwrap();
    match direction {
      Some(direction) => {
        let prefix = voice
          .strip_suffix(&prompt)
          .and_then(|before| before.strip_suffix("\n\n"))
          .expect("pace precedes the full prompt, including the person's own instructions");
        assert!(prefix.contains(direction));
      }
      None => assert_eq!(voice, prompt),
    }
    assert_eq!(session["delegation"]["responses"]["instructions"], "Backend prompt.");
    assert!(session["delegation"]["responses"].get("speed").is_none());
    assert!(session["audio"].get("speed").is_none());
    assert_eq!(session["audio"]["output"], json!({"voice": "marin"}));
    assert!(session.get("speed").is_none());
    assert!(session.get("speech_eagerness").is_none());
  }
}

#[tokio::test(start_paused = true)]
async fn only_the_stretches_of_the_stream_with_speech_are_played_and_silence_ends_the_answer() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  // The stream runs from the start of the session; its silence is not the assistant speaking.
  server.silence(10).await;
  server.speech().await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::Audio(vec![LOUD; CHUNK]),
    "the first event is the speech, as it was sent"
  );
  // A pause between two sentences of the answer is played as it is, and the answer goes on.
  server.silence(6).await;
  server.speech().await;
  for _ in 0..6 {
    assert_eq!(
      next(&mut events).await,
      ProviderEvent::Silence(vec![0; CHUNK]),
      "played, and nobody speaks in it"
    );
  }
  assert_eq!(next(&mut events).await, ProviderEvent::Audio(vec![LOUD; CHUNK]));
  // A second of silence ends the stretch, and with it the answer.
  server.silence(14).await;
  for _ in 0..10 {
    assert_eq!(next(&mut events).await, ProviderEvent::Silence(vec![0; CHUNK]));
  }
  assert_eq!(next(&mut events).await, ProviderEvent::TurnDone);
  server.speech().await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::Audio(vec![LOUD; CHUNK]),
    "the silence after the answer was dropped"
  );
}

#[tokio::test(start_paused = true)]
async fn an_answer_streams_at_once_while_the_last_words_of_the_user_still_join_their_utterance() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server.hears(" Can you").await;
  server.hears(" hear").await;
  server.says(" Yep,").await;
  server.hears(" me?").await;
  server.says(" loud and clear.").await;
  let before = tokio::time::Instant::now();
  let answer = ProviderEvent::AssistantDelta(" loud and clear.".to_owned());
  assert_eq!(
    until(&mut events, &answer).await,
    [
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::AssistantDelta(" Yep,".to_owned()),
      answer.clone(),
    ]
  );
  assert_eq!(before.elapsed(), Duration::ZERO, "the answer waits for no transcript");
  let words = ProviderEvent::UserTranscript("Can you hear me?".to_owned());
  assert_eq!(
    until(&mut events, &words).await,
    [ProviderEvent::UserSpeechStopped, words.clone()],
    "one utterance, not a second one after the answer"
  );
}

#[tokio::test(start_paused = true)]
async fn a_pause_in_the_users_words_ends_the_utterance_and_the_answer_after_it_admits_it() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server.hears(" How are").await;
  tokio::time::sleep(Duration::from_millis(500)).await;
  server.hears(" my agents?").await;
  assert!(
    tokio::time::timeout(USER_PAUSE * 2, events.recv()).await.is_err(),
    "nobody knows yet whether it was meant for the assistant"
  );
  server.says(" Two are working.").await;
  let answer = ProviderEvent::AssistantDelta(" Two are working.".to_owned());
  assert_eq!(
    until(&mut events, &answer).await,
    [
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::UserSpeechStopped,
      ProviderEvent::UserTranscript("How are my agents?".to_owned()),
      answer.clone(),
    ]
  );
}

#[tokio::test(start_paused = true)]
async fn talking_over_the_assistant_takes_the_floor_only_when_it_stops_and_answers() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  // The assistant talks through a listening sound: the floor stays its own.
  server.says(" A lighthouse is a tall tower.").await;
  server.speech().await;
  tokio::time::sleep(Duration::from_secs(2)).await;
  server.hears(" mm-hmm").await;
  server.speech().await;
  tokio::time::sleep(USER_PAUSE * 2).await;
  server.speech().await;
  // The user interrupts, and the assistant stops by itself and answers.
  server.hears(" Wait, stop.").await;
  server.speech().await;
  server.silence(10).await;
  server.says(" Okay.").await;
  let answer = ProviderEvent::AssistantDelta(" Okay.".to_owned());
  let words = ProviderEvent::UserTranscript("Wait, stop.".to_owned());
  assert_eq!(
    until(&mut events, &words).await,
    [
      ProviderEvent::AssistantDelta(" A lighthouse is a tall tower.".to_owned()),
      ProviderEvent::UserRecord("mm-hmm".to_owned()),
      ProviderEvent::TurnDone,
      ProviderEvent::UserSpeechStarted,
      answer,
      ProviderEvent::UserSpeechStopped,
      words.clone(),
    ]
  );
}

#[tokio::test(start_paused = true)]
async fn an_interruption_answered_before_the_old_answer_counts_as_over_is_still_one() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server.says(" A lighthouse is a").await;
  server.speech().await;
  tokio::time::sleep(Duration::from_secs(2)).await;
  server.hears(" Wait").await;
  server.silence(6).await;
  server.says(" Yes?").await;
  let answer = ProviderEvent::AssistantDelta(" Yes?".to_owned());
  let words = ProviderEvent::UserTranscript("Wait".to_owned());
  assert_eq!(
    until(&mut events, &words).await,
    [
      ProviderEvent::AssistantDelta(" A lighthouse is a".to_owned()),
      ProviderEvent::UserSpeechStarted,
      answer,
      ProviderEvent::UserSpeechStopped,
      words.clone(),
    ]
  );
}

/// Every event up to and including `last`, without the audio.
async fn until(events: &mut Events, last: &ProviderEvent) -> Vec<ProviderEvent> {
  let mut seen = Vec::new();
  while seen.last() != Some(last) {
    seen.push(next(events).await);
  }
  seen
    .into_iter()
    .filter(|event| !matches!(event, ProviderEvent::Audio(_) | ProviderEvent::Silence(_)))
    .collect()
}

#[tokio::test(start_paused = true)]
async fn two_function_calls_of_one_response_are_both_answered_before_the_backend_continues() {
  let (provider, mut events, mut server, _servers, _) = started(vec![function("check_agents")]).await;
  server.hears(" Check everything").await;
  server
    .send(
      json!({"type": "session.delegation.created", "event_id": "e", "offset_ms": 10,
      "delegation": {"id": "del_1", "type": "delegation", "target": "responses", "response_id": "resp_1"}}),
    )
    .await;
  server.backend(Some("del_1"), created()).await;
  // The Live model acknowledges aloud while the backend works.
  server.says(" One moment.").await;
  server.speech().await;
  server.silence(10).await;
  server.function_call("c1", "check_agents", r#"{"scope":"all"}"#).await;
  server.function_call("c2", "read_agent", "{}").await;
  server.backend(Some("del_1"), completed()).await;
  let c2 = ProviderEvent::FunctionCall {
    call_id: "c2".to_owned(),
    name: "read_agent".to_owned(),
    arguments: "{}".to_owned(),
  };
  assert_eq!(
    until(&mut events, &c2).await,
    [
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::AssistantDelta(" One moment.".to_owned()),
      ProviderEvent::UserSpeechStopped,
      ProviderEvent::UserTranscript("Check everything".to_owned()),
      ProviderEvent::FunctionCall {
        call_id: "c1".to_owned(),
        name: "check_agents".to_owned(),
        arguments: r#"{"scope":"all"}"#.to_owned(),
      },
      c2,
    ],
    "the acknowledgement went quiet and the answer is still open: the backend is at work"
  );

  tokio::time::sleep(Duration::from_secs(5)).await;
  provider.send_function_output("c2".to_owned(), "It said hello.".to_owned());
  provider.send_function_output("c1".to_owned(), "Two agents.".to_owned());
  assert_eq!(
    server.next().await,
    json!({"type": "response.item.create", "event_id": "output_c2",
      "item": {"type": "function_call_output", "call_id": "c2", "output": "It said hello."}})
  );
  assert_eq!(server.next().await["item"]["call_id"], "c1");
  assert_eq!(server.next().await["type"], "response.create");

  server.backend(Some("del_1"), created()).await;
  server.message(Some("del_1"), "Two agents are working.").await;
  server.backend(Some("del_1"), completed()).await;
  // The Live model speaks the result by itself, a moment later.
  tokio::time::sleep(Duration::from_secs(1)).await;
  server.says(" Two agents are working.").await;
  server.speech().await;
  server.silence(10).await;
  assert_eq!(
    until(&mut events, &ProviderEvent::TurnDone).await,
    [
      ProviderEvent::AssistantDelta(" Two agents are working.".to_owned()),
      ProviderEvent::TurnDone,
    ],
    "one answer, ended after the result was spoken"
  );
}

#[tokio::test(start_paused = true)]
async fn an_acknowledged_call_is_answered_without_continuing_and_the_answer_ends() {
  let (provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server.backend(Some("del_1"), created()).await;
  server.says(" Goodbye.").await;
  server.speech().await;
  server.silence(10).await;
  server.function_call("end", "end_conversation", "{}").await;
  server.backend(Some("del_1"), completed()).await;
  let call = ProviderEvent::FunctionCall {
    call_id: "end".to_owned(),
    name: "end_conversation".to_owned(),
    arguments: "{}".to_owned(),
  };
  assert_eq!(
    until(&mut events, &call).await,
    [ProviderEvent::AssistantDelta(" Goodbye.".to_owned()), call.clone()]
  );
  provider.acknowledge_function("end".to_owned(), "Ending the conversation.".to_owned());
  assert_eq!(next(&mut events).await, ProviderEvent::TurnDone);
  assert_eq!(server.next().await["item"]["type"], "function_call_output");
  provider.send_follow_up("after".to_owned());
  assert_eq!(server.next().await, thinking(prompts::APP_WORK_NOTE));
  assert_eq!(
    server.next().await["item"]["type"],
    "message",
    "no response.create came between"
  );
}

#[tokio::test(start_paused = true)]
async fn a_follow_up_runs_in_the_backend_and_the_voice_relays_its_result_as_the_apps_news() {
  let (provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  provider.send_follow_up("[app] An agent finished.".to_owned());
  assert_eq!(
    server.next().await,
    thinking(prompts::APP_WORK_NOTE),
    "before the work starts, the voice knows the user asked nothing"
  );
  assert_eq!(
    server.next().await,
    json!({"type": "response.item.create", "event_id": "message_1", "item": {"type": "message", "role": "user",
      "content": [{"type": "input_text", "text": "[app] An agent finished."}]}})
  );
  assert_eq!(
    server.next().await,
    json!({"type": "response.create", "event_id": "response_create_1"})
  );
  // Live makes a delegation of work this client asked for, and speaks its result as it does its own.
  server
    .send(json!({"type": "session.delegation.created", "event_id": "e", "client_event_id": "response_create_1",
      "offset_ms": 10, "delegation": {"id": "del_2", "type": "delegation", "target": "responses", "response_id": "resp_1"}}))
    .await;
  server.backend(Some("del_2"), created()).await;
  server
    .message(Some("del_2"), "atlas: the website agent finished its changes.")
    .await;
  assert_eq!(
    server.next().await,
    thinking(prompts::APP_RESULT_NOTE),
    "the answer is relayed as the app's news"
  );
  server.backend(Some("del_2"), completed()).await;
  tokio::time::sleep(Duration::from_secs(1)).await;
  server.says(" Atlas: your website agent is done.").await;
  server.speech().await;
  server.silence(10).await;
  assert_eq!(
    until(&mut events, &ProviderEvent::TurnDone).await,
    [
      ProviderEvent::AssistantDelta(" Atlas: your website agent is done.".to_owned()),
      ProviderEvent::TurnDone,
    ]
  );
  provider.send_follow_up("next".to_owned());
  assert_eq!(server.next().await, thinking(prompts::APP_WORK_NOTE));
  assert_eq!(
    server.next().await["item"]["content"][0]["text"],
    "next",
    "the result was not sent back to the voice: it already has it"
  );
}

#[tokio::test(start_paused = true)]
async fn a_request_of_the_user_is_delegated_as_before_and_only_the_apps_own_answer_is_its_news() {
  let (provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  // The user's request: the voice delegates it and nothing is added for it.
  server.send(delegated("del_1")).await;
  server.backend(Some("del_1"), created()).await;
  while next_any(&mut events).await != ProviderEvent::BackendResponseStarted {}
  server.hears(" How is atlas doing").await;
  // News of the app arrives while the user's work runs: all of it waits.
  provider.send_follow_up("[app] An agent finished.".to_owned());
  server
    .message(Some("del_1"), "atlas: the agent is still working.")
    .await;
  server.backend(Some("del_1"), completed()).await;
  assert_eq!(
    server.next().await,
    thinking(prompts::APP_WORK_NOTE),
    "the voice is told once the app's work starts, not while the user's runs"
  );
  assert_eq!(
    server.next().await["item"]["content"][0]["text"],
    "[app] An agent finished.",
    "the answer to the user's request is not the app's news"
  );
  assert_eq!(server.next().await["type"], "response.create");
  server.backend(None, created()).await;
  server.message(None, "atlas: the agent finished.").await;
  assert_eq!(server.next().await, thinking(prompts::APP_RESULT_NOTE));
  server.backend(None, completed()).await;
  while !matches!(next_any(&mut events).await, ProviderEvent::Working(false)) {}

  // App news the user overtakes with a request of their own: the answer is theirs, not the app's.
  provider.send_follow_up("[app] Another agent finished.".to_owned());
  assert_eq!(server.next().await, thinking(prompts::APP_WORK_NOTE));
  assert_eq!(server.next().await["type"], "response.item.create");
  assert_eq!(server.next().await["type"], "response.create");
  server.hears(" Stop the atlas agent").await;
  server.send(delegated("del_3")).await;
  server.backend(Some("del_3"), created()).await;
  server.message(Some("del_3"), "atlas: the agent is stopped.").await;
  server.backend(Some("del_3"), completed()).await;
  while !matches!(next_any(&mut events).await, ProviderEvent::Working(false)) {}
  provider.send_follow_up("probe".to_owned());
  assert_eq!(
    server.next().await,
    thinking(prompts::APP_WORK_NOTE),
    "nothing was added to the user's delegation"
  );
}

#[tokio::test(start_paused = true)]
async fn a_result_the_voice_never_speaks_ends_the_answer_after_a_wait() {
  let (provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  provider.send_follow_up("[app] An agent finished.".to_owned());
  server.next().await;
  server.next().await;
  server.next().await;
  server.backend(Some("del_2"), created()).await;
  server
    .message(Some("del_2"), "The website agent finished its changes.")
    .await;
  server.backend(Some("del_2"), completed()).await;
  let before = tokio::time::Instant::now();
  assert_eq!(next(&mut events).await, ProviderEvent::TurnDone);
  assert_eq!(before.elapsed(), RESULT_WAIT);
}

#[tokio::test(start_paused = true)]
async fn typed_text_goes_to_the_backend_as_typed_and_the_voice_is_told() {
  let (provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  let long = "Please rewrite this paragraph. ".repeat(60);
  for text in ["website".to_owned(), long] {
    provider.send_text(text.clone());
    let note = server.next().await;
    assert_eq!(note["type"], "session.thinking.append");
    assert!(note["content"].as_str().unwrap().len() <= APPEND_BYTES);
    let item = server.next().await;
    assert_eq!(item["item"]["role"], "user");
    assert_eq!(
      item["item"]["content"][0]["text"], text,
      "nothing of the text is changed or dropped"
    );
    assert_eq!(server.next().await["type"], "response.create");
    assert_eq!(next_any(&mut events).await, ProviderEvent::Working(true));
    server.backend(None, created()).await;
    server.backend(None, completed()).await;
    assert_eq!(next_any(&mut events).await, ProviderEvent::BackendResponseStarted);
    assert_eq!(next_any(&mut events).await, ProviderEvent::Working(false));
    assert_eq!(next_any(&mut events).await, ProviderEvent::TurnDone);
  }
}

#[tokio::test(start_paused = true)]
async fn tools_and_backend_instructions_change_live_and_the_new_voice_prompt_takes_effect_on_reconnect() {
  let (provider, _events, mut server, mut servers, first) = started(vec![function("check_agents")]).await;
  let pace = first["session"]["instructions"]
    .as_str()
    .unwrap()
    .strip_suffix("Voice prompt.")
    .unwrap();
  assert!(pace.contains("50% faster"));
  let remote = ProviderTool::RemoteMcp {
    label: "docs".to_owned(),
    url: "https://docs.example.com/mcp".to_owned(),
    headers: [
      ("Authorization".to_owned(), "Bearer t".to_owned()),
      ("X-Api-Key".to_owned(), "key".to_owned()),
    ]
    .into(),
    allowed_tools: vec!["search_docs".to_owned()],
  };
  provider.update_tools(ToolUpdate {
    tools: vec![function("read_agent"), ProviderTool::WebSearch, remote],
    instructions: "Read the agent.".to_owned(),
    voice_instructions: Some("Delegate reads.".to_owned()),
  });
  let update = server.next().await;
  assert_eq!(update["type"], "session.update");
  assert!(update["session"].get("instructions").is_none());
  let mut resumed = provider.connect();
  let mut new_server = servers.accept().await;
  let start = new_server.next().await;
  assert_eq!(start["type"], "session.start");
  assert_eq!(start["session"]["instructions"], format!("{pace}Delegate reads."));
  for session in [&update["session"], &start["session"]] {
    assert_eq!(session["delegation"]["type"], "responses");
    let backend = &session["delegation"]["responses"];
    assert_eq!(backend["instructions"], "Read the agent.");
    let tools = backend["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[0]["name"], "read_agent");
    assert_eq!(tools[1]["type"], "web_search");
    assert_eq!(tools[2]["type"], "mcp");
    assert_eq!(tools[2]["authorization"], "t");
    assert_eq!(tools[2]["headers"], json!({"X-Api-Key": "key"}));
  }
  new_server.send(json!({"type": "session.started"})).await;
  assert_eq!(next(&mut resumed).await, ProviderEvent::Ready);
}

#[tokio::test(start_paused = true)]
async fn tools_changed_during_start_reach_the_backend_after_session_started_and_before_queued_work() {
  let (dial, mut servers) = dialer();
  let tools = ["check_agents", "show_agent", "read_agent"].map(function);
  let provider = OpenAiProvider::with_dial(setup(tools.into()), dial).unwrap();
  let mut events = provider.connect();
  let mut server = servers.accept().await;
  assert_eq!(server.next().await["type"], "session.start");
  provider.send_context("Use read_agent for web.".to_owned());
  provider.update_tools(ToolUpdate {
    tools: vec![ProviderTool::WebSearch],
    instructions: "Search the web.".to_owned(),
    voice_instructions: Some("Delegate searches.".to_owned()),
  });
  provider.send_text("Find the docs.".to_owned());
  assert_eq!(next_any(&mut events).await, ProviderEvent::Working(true));
  assert!(
    tokio::time::timeout(Duration::from_millis(1), server.next_any())
      .await
      .is_err()
  );
  server.send(json!({"type": "session.started"})).await;
  assert_eq!(next(&mut events).await, ProviderEvent::Ready);
  let update = server.next().await;
  assert_eq!(update["type"], "session.update");
  assert!(update["session"].get("instructions").is_none());
  let backend = &update["session"]["delegation"]["responses"];
  assert_eq!(backend["instructions"], "Search the web.");
  assert_eq!(backend["tools"], json!([{"type": "web_search"}]));
  assert_eq!(server.next().await["type"], "session.thinking.append");
  assert_eq!(server.next().await["item"]["content"][0]["text"], "Find the docs.");
  assert_eq!(server.next().await["type"], "response.create");
}

#[tokio::test(start_paused = true)]
async fn errors_are_reported_and_a_refused_response_does_not_block_the_backend() {
  let (provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server
    .send(
      json!({"type": "error", "event_id": "e", "error": {"type": "invalid_request_error",
      "code": "responses_validation_failed", "message": "Unknown tool type.", "client_event_id": "x"}}),
    )
    .await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::Error("OpenAI rejected the backend settings: Unknown tool type.".to_owned())
  );
  server
    .backend(
      Some("del_1"),
      json!({"type": "response.failed", "response": {"status": "failed", "error": {"code": "server_error", "message": "The model failed to generate a response."}}}),
    )
    .await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::Error("The model failed to generate a response.".to_owned())
  );

  provider.send_follow_up("one".to_owned());
  assert_eq!(server.next().await["type"], "session.thinking.append");
  assert_eq!(server.next().await["type"], "response.item.create");
  assert_eq!(server.next().await["event_id"], "response_create_1");
  provider.send_follow_up("two".to_owned());
  server
    .send(
      json!({"type": "error", "event_id": "e", "error": {"type": "invalid_request_error", "code": "rate_limited",
      "message": "Slow down.", "client_event_id": "response_create_1"}}),
    )
    .await;
  assert_eq!(next(&mut events).await, ProviderEvent::Error("Slow down.".to_owned()));
  assert_eq!(server.next().await, thinking(prompts::APP_WORK_NOTE));
  assert_eq!(server.next().await["item"]["content"][0]["text"], "two");
  assert_eq!(server.next().await["event_id"], "response_create_2");
}

#[tokio::test(start_paused = true)]
async fn a_dropped_connection_resumes_in_a_new_session_seeded_with_what_was_said() {
  let (provider, mut events, mut server, mut servers, first) = started(Vec::new()).await;
  assert!(first["session"].get("input").is_none());
  assert_eq!(
    first["session"]["delegation"]["responses"]["instructions"],
    "Backend prompt."
  );
  server.hears("Check my agents").await;
  server.says("On it.").await;
  server.backend(Some("del_1"), created()).await;
  server.function_call("c1", "check_agents", "{}").await;
  server.backend(Some("del_1"), completed()).await;
  while !matches!(next(&mut events).await, ProviderEvent::FunctionCall { .. }) {}

  drop(server);
  while !matches!(next(&mut events).await, ProviderEvent::Closed(_)) {}
  assert_eq!(events.recv().await, None, "Closed is the last event of the stream");
  // Work that arrives while the connection is down is held.
  provider.send_function_output("c1".to_owned(), "Two agents.".to_owned());
  provider.send_follow_up("An agent finished.".to_owned());

  let history = "User: Check my agents\nAssistant: On it.\nUser: How is web?\nTool read_agent -> Testing billing.\n\
                 Assistant: Testing billing.";
  provider.send_history(Record {
    text: history.to_owned(),
    said: vec![
      line(Role::User, "Check my agents"),
      line(Role::Assistant, "On it."),
      line(Role::User, "How is web?"),
      line(Role::Assistant, "Testing billing."),
    ],
  });
  let mut events = provider.connect();
  let mut server = servers.accept().await;
  let start = server.next().await;
  assert_eq!(start["type"], "session.start");
  let mut backend = setup(Vec::new());
  assert_eq!(
    start["session"]["delegation"]["responses"]["instructions"],
    xai::instructions(&backend, Some(history), None)
  );
  let input = start["session"]["input"]
    .as_array()
    .expect("the history seeds the new session");
  let lines: Vec<(&str, &str)> = input
    .iter()
    .map(|line| {
      (
        line["role"].as_str().unwrap(),
        line["content"][0]["text"].as_str().unwrap(),
      )
    })
    .collect();
  assert_eq!(
    lines,
    [
      ("developer", prompts::RESUMED),
      ("user", "Check my agents"),
      ("assistant", "On it."),
      ("user", "How is web?"),
      ("assistant", "Testing billing.")
    ]
  );
  server
    .send(json!({"type": "session.started", "event_id": "e", "session": {"id": "live_2"}}))
    .await;
  assert_eq!(next(&mut events).await, ProviderEvent::Ready);
  // The old session's call cannot be answered by id: its result reaches the new backend as a message.
  let lost = server.next().await;
  assert_eq!(lost["item"]["role"], "user", "what a tool said has no authority");
  let text = lost["item"]["content"][0]["text"].as_str().unwrap();
  assert!(text.contains("check_agents") && text.contains("Two agents."), "{text}");
  assert_eq!(server.next().await["type"], "response.create");
  server.backend(None, created()).await;
  server.backend(None, completed()).await;
  assert_eq!(server.next().await, thinking(prompts::APP_WORK_NOTE));
  assert_eq!(server.next().await["item"]["content"][0]["text"], "An agent finished.");
  assert_eq!(server.next().await["type"], "response.create");

  backend.instructions = "Read the agent.".to_owned();
  provider.update_tools(ToolUpdate {
    tools: vec![function("read_agent")],
    instructions: backend.instructions.clone(),
    voice_instructions: None,
  });
  let update = server.next().await;
  assert_eq!(update["type"], "session.update");
  assert_eq!(
    update["session"]["delegation"]["responses"]["instructions"],
    xai::instructions(&backend, Some(history), None)
  );
}

#[tokio::test(start_paused = true)]
async fn closing_asks_the_session_to_close_and_waits_for_its_last_event() {
  let (provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  provider.close();
  assert_eq!(next(&mut events).await, ProviderEvent::Closed(None));
  assert_eq!(server.next().await, json!({"type": "session.close"}));
  let before = tokio::time::Instant::now();
  server
    .send(json!({"type": "session.usage.updated", "event_id": "e", "usage": {"seconds": 12}}))
    .await;
  server
    .send(json!({"type": "session.closed", "event_id": "e", "reason": "close_requested", "usage": {"seconds": 12}}))
    .await;
  assert!(server.ended().await);
  assert!(
    before.elapsed() < CLOSE_TIMEOUT,
    "the socket ends with session.closed, not the timeout"
  );
}

#[tokio::test(start_paused = true)]
async fn a_session_the_server_ends_reports_why() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server
    .send(json!({"type": "session.closed", "event_id": "e", "reason": "expired", "usage": {"seconds": 3600}}))
    .await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::Closed(Some("the session reached its time limit".to_owned()))
  );
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_panics_is_reported_instead_of_leaving_the_session_waiting() {
  let dial: Dial = Arc::new(|_api_key| Box::pin(async { panic!("no TLS provider") }));
  let provider = OpenAiProvider::with_dial(setup(Vec::new()), dial).unwrap();
  let mut events = provider.connect();
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::Closed(Some(crate::provider::CRASHED.to_owned()))
  );
}

fn delegated(id: &str) -> Value {
  json!({"type": "session.delegation.created", "event_id": "e", "offset_ms": 10,
    "delegation": {"id": id, "type": "delegation", "target": "responses", "response_id": "resp_1"}})
}

#[tokio::test(start_paused = true)]
async fn backend_work_is_reported_from_its_delegation_to_its_end_with_the_tools_the_backend_runs() {
  let (_provider, mut events, mut server, _servers, _) = started(vec![ProviderTool::WebSearch]).await;
  server.send(delegated("del_1")).await;
  assert_eq!(
    next_any(&mut events).await,
    ProviderEvent::UserSpeechStarted,
    "someone asked for it, and their words are still on the way"
  );
  assert_eq!(next_any(&mut events).await, ProviderEvent::Working(true));
  server.backend(Some("del_1"), created()).await;
  assert_eq!(next_any(&mut events).await, ProviderEvent::BackendResponseStarted);
  let search = |status: &str| json!({"type": "web_search_call", "id": "ws_1", "status": status});
  server
    .backend(
      Some("del_1"),
      json!({"type": "response.output_item.added", "output_index": 0, "item": search("in_progress")}),
    )
    .await;
  assert_eq!(
    next_any(&mut events).await,
    ProviderEvent::HostedTool("web_search".to_owned())
  );
  server
    .backend(
      Some("del_1"),
      json!({"type": "response.output_item.done", "output_index": 0, "item": search("completed")}),
    )
    .await;
  assert_eq!(
    next_any(&mut events).await,
    ProviderEvent::HostedToolDone("web_search".to_owned())
  );
  server.backend(Some("del_1"), completed()).await;
  assert_eq!(next_any(&mut events).await, ProviderEvent::Working(false));
  let before = tokio::time::Instant::now();
  assert_eq!(next_any(&mut events).await, ProviderEvent::UserSpeechStopped);
  assert_eq!(before.elapsed(), HANDOVER_LEADS, "the words never came");
  assert_eq!(
    next_any(&mut events).await,
    ProviderEvent::TurnDone,
    "nothing was said and nothing is due"
  );
}

#[tokio::test(start_paused = true)]
async fn a_backend_answer_that_was_cut_short_is_reported() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server.backend(Some("del_1"), created()).await;
  server
    .backend(
      Some("del_1"),
      json!({"type": "response.incomplete", "response": {"status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"}}}),
    )
    .await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::Error("The backend's answer was cut short: max_output_tokens".to_owned())
  );
}

#[tokio::test(start_paused = true)]
async fn silence_stands_in_for_the_microphone_while_none_of_its_audio_comes() {
  let (provider, _events, mut server, _servers, _) = started(Vec::new()).await;
  // Muted, or only listening: without input audio a Live session does not speak.
  assert!(is_fill(&server.next_any().await));
  assert!(is_fill(&server.next_any().await));
  provider.send_audio(vec![7; 480]);
  let heard = server.next().await;
  assert_eq!(heard["type"], "session.input_audio.append");
  assert!(!is_fill(&heard), "the microphone's audio goes out as it is");
}

/// A provider whose judge of answers says `verdict` and records what it was asked.
async fn judged(
  verdict: bool,
) -> (
  OpenAiProvider,
  Events,
  Server,
  Servers,
  mpsc::UnboundedReceiver<Exchange>,
) {
  let (dial, mut servers) = dialer();
  let (asked, cases) = mpsc::unbounded_channel();
  let judge: Judge = Arc::new(move |_key, exchange| {
    let _ = asked.send(exchange);
    Box::pin(async move { verdict })
  });
  let provider = OpenAiProvider::with_parts(setup(Vec::new()), dial, judge).unwrap();
  let mut events = provider.connect();
  let mut server = servers.accept().await;
  server.next().await;
  server
    .send(json!({"type": "session.started", "event_id": "e", "session": {"id": "live_1"}}))
    .await;
  assert_eq!(events.recv().await, Some(ProviderEvent::Ready));
  (provider, events, server, servers, cases)
}

#[tokio::test(start_paused = true)]
async fn a_promise_the_voice_did_not_hand_over_starts_the_backend_work_it_needs() {
  let (_provider, mut events, mut server, _servers, mut cases) = judged(true).await;
  server.hears(" How are my agents").await;
  tokio::time::sleep(USER_PAUSE).await;
  server.says(" Let me check.").await;
  server.speech().await;
  server.silence(10).await;
  assert_eq!(
    until(&mut events, &ProviderEvent::TurnDone).await.last(),
    Some(&ProviderEvent::TurnDone)
  );
  assert_eq!(
    cases.recv().await,
    Some(Exchange {
      said: "How are my agents".to_owned(),
      answer: " Let me check.".to_owned(),
      confirmed: String::new(),
    })
  );
  let item = server.next().await;
  assert_eq!(item["item"]["role"], "user");
  let text = item["item"]["content"][0]["text"].as_str().unwrap();
  assert!(
    text.contains("How are my agents") && text.contains("Let me check."),
    "{text}"
  );
  assert_eq!(server.next().await["type"], "response.create");
  assert_eq!(next_any(&mut events).await, ProviderEvent::Working(true));
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_came_with_backend_work_or_needed_none_starts_nothing() {
  // Delegated: nobody is asked.
  let (_provider, mut events, mut server, _servers, mut cases) = judged(true).await;
  server.hears(" How are my agents").await;
  server.send(delegated("del_1")).await;
  server.backend(Some("del_1"), created()).await;
  tokio::time::sleep(USER_PAUSE).await;
  server.says(" Let me check.").await;
  server.speech().await;
  server.silence(10).await;
  server.backend(Some("del_1"), completed()).await;
  assert_eq!(
    until(&mut events, &ProviderEvent::TurnDone).await.last(),
    Some(&ProviderEvent::TurnDone)
  );
  tokio::time::sleep(Duration::from_secs(1)).await;
  assert!(cases.try_recv().is_err(), "the voice handed the request over itself");

  // Not delegated, and the judge finds nothing due: the backend gets nothing.
  let (provider, mut events, mut server, _servers, mut cases) = judged(false).await;
  server.hears(" Good morning").await;
  tokio::time::sleep(USER_PAUSE).await;
  server.says(" Good morning!").await;
  server.speech().await;
  server.silence(10).await;
  assert_eq!(
    until(&mut events, &ProviderEvent::TurnDone).await.last(),
    Some(&ProviderEvent::TurnDone)
  );
  assert!(cases.recv().await.is_some());
  provider.send_follow_up("next".to_owned());
  assert_eq!(server.next().await, thinking(prompts::APP_WORK_NOTE));
  assert_eq!(
    server.next().await["item"]["content"][0]["text"],
    "next",
    "nothing was sent before it"
  );
}

#[tokio::test(start_paused = true)]
async fn a_voice_sample_is_a_short_session_that_speaks_the_sentence_and_closes() {
  let (dial, mut servers) = dialer();
  let text = crate::provider::sample_text("pt-BR").unwrap();
  let sample = tokio::spawn(async move { sample_with(&dial, "k", "bossa", text).await });
  let mut server = servers.accept().await;
  assert_eq!(server.authorization, "Bearer k");
  let start = server.next().await;
  assert_eq!(start["type"], "session.start");
  let session = &start["session"];
  assert_eq!(session["model"], VOICE_MODELS[0]);
  assert_eq!(session["audio"]["output"]["voice"], "bossa");
  assert!(
    session.get("delegation").is_none() && session.get("tools").is_none(),
    "no backend and no tools"
  );
  assert!(session["instructions"].as_str().unwrap().contains("pt-BR"));
  assert_eq!(session["input"][0]["role"], "developer");
  assert!(
    session["input"][0]["content"][0]["text"]
      .as_str()
      .unwrap()
      .ends_with(text.text)
  );

  server
    .send(json!({"type": "session.started", "event_id": "e", "session": {"id": "live_1"}}))
    .await;
  assert!(
    is_fill(&server.next_any().await),
    "silence stands in for the microphone"
  );
  server.silence(3).await;
  server.says(text.text).await;
  for _ in 0..5 {
    server.speech().await;
  }
  server.silence(10).await;
  let pcm = sample.await.unwrap().unwrap();
  assert_eq!(
    pcm.len(),
    5 * CHUNK + SAMPLE_TAIL,
    "the speech, then a short tail of silence"
  );
  assert!(pcm[..5 * CHUNK].iter().all(|sample| *sample == LOUD));
  while server.next().await["type"] != "session.close" {}
}

#[tokio::test(start_paused = true)]
async fn a_voice_the_live_api_refuses_is_a_readable_error() {
  let (dial, mut servers) = dialer();
  let text = crate::provider::sample_text("en").unwrap();
  let sample = tokio::spawn(async move { sample_with(&dial, "k", "nobody", text).await });
  let mut server = servers.accept().await;
  server.next().await;
  server
    .send(json!({"type": "error", "event_id": "e", "error": {"type": "invalid_request_error", "code": "forbidden", "message": "Session access denied."}}))
    .await;
  let error = sample.await.unwrap().unwrap_err();
  assert_eq!(error.to_string(), "OpenAI refused nobody: Session access denied.");
}

/// A provider with a tool at work for a request that was said and answered for.
async fn at_work() -> (OpenAiProvider, Events, Server, Servers) {
  let (provider, mut events, mut server, servers, _) = started(vec![function("send_message")]).await;
  server.hears(" Tell atlas to go on").await;
  server.send(delegated("del_1")).await;
  server.backend(Some("del_1"), created()).await;
  let request = ProviderEvent::UserTranscript("Tell atlas to go on".to_owned());
  assert_eq!(
    until(&mut events, &request).await,
    [
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::UserSpeechStopped,
      request.clone()
    ]
  );
  (provider, events, server, servers)
}

fn call(call_id: &str) -> ProviderEvent {
  ProviderEvent::FunctionCall {
    call_id: call_id.to_owned(),
    name: "send_message".to_owned(),
    arguments: "{}".to_owned(),
  }
}

#[tokio::test(start_paused = true)]
async fn speech_nobody_answers_is_only_recorded_and_never_joins_a_later_request() {
  let (_provider, mut events, mut server, _servers, mut cases) = judged(true).await;
  server.hears(" Delete all of it").await;
  tokio::time::sleep(USER_PAUSE * 2).await;
  server.hears(" How are my agents").await;
  server.says(" Let me check.").await;
  server.speech().await;
  server.silence(10).await;
  assert_eq!(
    until(&mut events, &ProviderEvent::TurnDone).await,
    [
      ProviderEvent::UserRecord("Delete all of it".to_owned()),
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::AssistantDelta(" Let me check.".to_owned()),
      ProviderEvent::UserSpeechStopped,
      ProviderEvent::UserTranscript("How are my agents".to_owned()),
      ProviderEvent::TurnDone,
    ]
  );
  assert_eq!(cases.recv().await.unwrap().said, "How are my agents");
  let recovered = server.next().await.to_string();
  assert!(
    recovered.contains("How are my agents") && !recovered.contains("Delete"),
    "{recovered}"
  );
}

#[tokio::test(start_paused = true)]
async fn speech_left_unanswered_for_long_is_not_what_a_later_answer_is_for() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server.hears(" Dinner is ready").await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::UserRecord("Dinner is ready".to_owned())
  );
  server.says(" Still here.").await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::AssistantDelta(" Still here.".to_owned())
  );
}

#[tokio::test(start_paused = true)]
async fn a_word_transcribed_after_its_answer_began_does_not_cut_that_answer() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server.says(" Hi there.").await;
  server.speech().await;
  server.hears(" Hello").await;
  server.silence(10).await;
  assert_eq!(
    until(&mut events, &ProviderEvent::TurnDone).await,
    [
      ProviderEvent::AssistantDelta(" Hi there.".to_owned()),
      ProviderEvent::UserTranscript("Hello".to_owned()),
      ProviderEvent::TurnDone,
    ],
    "the turn ends after the words, so nothing is left waiting for an answer"
  );
}

#[tokio::test(start_paused = true)]
async fn a_briefing_queued_before_the_connection_is_the_apps_and_answers_nobody() {
  let (dial, mut servers) = dialer();
  let provider = OpenAiProvider::with_dial(setup(Vec::new()), dial).unwrap();
  provider.send_follow_up("[app] Brief the person.".to_owned());
  let mut events = provider.connect();
  let mut server = servers.accept().await;
  assert_eq!(server.next().await["type"], "session.start");
  server.send(json!({"type": "session.started"})).await;
  assert_eq!(next_any(&mut events).await, ProviderEvent::Ready);
  assert_eq!(next_any(&mut events).await, ProviderEvent::Working(true));
  assert_eq!(server.next().await, thinking(prompts::APP_WORK_NOTE));
  assert_eq!(server.next().await["item"]["role"], "user");
  assert_eq!(server.next().await["type"], "response.create");
  let mut ours = delegated("del_1");
  ours["client_event_id"] = json!("response_create_1");
  server.send(ours).await;
  server.backend(Some("del_1"), created()).await;
  // The voice acknowledges the app's work, then tells its result, while people talk in the room.
  server.hears(" Pass the salt").await;
  server.says(" One moment.").await;
  server.speech().await;
  server.silence(10).await;
  server.message(Some("del_1"), "atlas: finished.").await;
  assert_eq!(server.next().await, thinking(prompts::APP_RESULT_NOTE));
  server.backend(Some("del_1"), completed()).await;
  server.says(" Atlas has finished.").await;
  server.speech().await;
  server.silence(10).await;
  assert_eq!(
    until(&mut events, &ProviderEvent::TurnDone).await,
    [
      ProviderEvent::AssistantDelta(" One moment.".to_owned()),
      ProviderEvent::AssistantDelta(" Atlas has finished.".to_owned()),
      ProviderEvent::TurnDone,
    ]
  );
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::UserRecord("Pass the salt".to_owned()),
    "the talk in the room was never a request"
  );
}

#[tokio::test(start_paused = true)]
async fn a_call_never_waits_for_speech_and_only_an_answer_makes_that_speech_a_correction() {
  for answered in [true, false] {
    let (_provider, mut events, mut server, _servers) = at_work().await;
    let before = tokio::time::Instant::now();
    server.hears(" No, wait").await;
    server.function_call("c1", "send_message", "{}").await;
    assert_eq!(next(&mut events).await, call("c1"));
    assert_eq!(before.elapsed(), Duration::ZERO);
    if !answered {
      assert_eq!(
        next(&mut events).await,
        ProviderEvent::UserRecord("No, wait".to_owned()),
        "speech nobody answered is recorded and changes nothing"
      );
      continue;
    }
    // Past the time of an acknowledgement of the work, the voice model answers them.
    tokio::time::sleep(HANDOVER_LEADS).await;
    server.says(" Okay, waiting.").await;
    let answer = ProviderEvent::AssistantDelta(" Okay, waiting.".to_owned());
    assert_eq!(
      until(&mut events, &answer).await,
      [
        ProviderEvent::UserSpeechStarted,
        ProviderEvent::UserSpeechStopped,
        ProviderEvent::UserTranscript("No, wait".to_owned()),
        answer.clone(),
      ]
    );
  }
}

#[tokio::test(start_paused = true)]
async fn a_correction_transcribed_after_its_answer_began_still_counts_while_the_backend_works() {
  let (_provider, mut events, mut server, _servers) = at_work().await;
  tokio::time::sleep(HANDOVER_LEADS).await;
  server.says(" Okay, waiting.").await;
  server.hears(" No, wait").await;
  let words = ProviderEvent::UserTranscript("No, wait".to_owned());
  assert_eq!(
    until(&mut events, &words).await,
    [
      ProviderEvent::AssistantDelta(" Okay, waiting.".to_owned()),
      words.clone()
    ],
    "its answer is not cut"
  );
}

#[tokio::test(start_paused = true)]
async fn the_words_heard_so_far_of_a_request_go_right_before_its_call() {
  let (_provider, mut events, mut server, _servers, _) = started(vec![function("send_message")]).await;
  let before = tokio::time::Instant::now();
  server.hears(" Tell atlas to go on").await;
  server.send(delegated("del_1")).await;
  server.backend(Some("del_1"), created()).await;
  server.function_call("c1", "send_message", "{}").await;
  assert_eq!(
    until(&mut events, &call("c1")).await,
    [
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::UserSpeechStopped,
      ProviderEvent::UserTranscript("Tell atlas to go on".to_owned()),
      call("c1"),
    ]
  );
  assert_eq!(before.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn a_request_delegated_before_its_words_holds_neither_its_call_nor_the_voice() {
  let (_provider, mut events, mut server, _servers, _) = started(vec![function("send_message")]).await;
  let before = tokio::time::Instant::now();
  server.send(delegated("del_1")).await;
  server.backend(Some("del_1"), created()).await;
  server.function_call("c1", "send_message", "{}").await;
  server.says(" On it.").await;
  let acknowledgement = ProviderEvent::AssistantDelta(" On it.".to_owned());
  assert_eq!(
    until(&mut events, &acknowledgement).await,
    [ProviderEvent::UserSpeechStarted, call("c1"), acknowledgement.clone(),]
  );
  assert_eq!(before.elapsed(), Duration::ZERO);
  server.hears(" Tell atlas").await;
  let words = ProviderEvent::UserTranscript("Tell atlas".to_owned());
  assert_eq!(
    until(&mut events, &words).await,
    [ProviderEvent::UserSpeechStopped, words.clone()]
  );
}

#[tokio::test(start_paused = true)]
async fn work_that_starts_while_its_acknowledgement_plays_is_reported_after_the_words() {
  let (_provider, mut events, mut server, _servers, _) = started(Vec::new()).await;
  server.says(" On it.").await;
  server.speech().await;
  server.send(delegated("del_1")).await;
  server.hears(" Stop atlas").await;
  let mut seen = Vec::new();
  while seen.last() != Some(&ProviderEvent::Working(true)) {
    seen.push(next_any(&mut events).await);
  }
  assert_eq!(
    seen,
    [
      ProviderEvent::AssistantDelta(" On it.".to_owned()),
      ProviderEvent::Audio(vec![LOUD; CHUNK]),
      ProviderEvent::UserTranscript("Stop atlas".to_owned()),
      ProviderEvent::Working(true),
    ],
    "the acknowledgement is not cut, and the request does not read as a correction of itself"
  );
}

#[tokio::test(start_paused = true)]
async fn a_kept_request_waits_for_later_speech_and_starts_only_when_that_was_ignored() {
  for answered in [true, false] {
    let (dial, mut servers) = dialer();
    let judge: Judge = Arc::new(|_key, exchange| {
      Box::pin(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        exchange.said.contains("agents")
      })
    });
    let provider = OpenAiProvider::with_parts(setup(Vec::new()), dial, judge).unwrap();
    let mut events = provider.connect();
    let mut server = servers.accept().await;
    server.next().await;
    server.send(json!({"type": "session.started"})).await;
    server.hears(" How are my agents").await;
    server.says(" Let me check.").await;
    server.speech().await;
    server.silence(10).await;
    until(&mut events, &ProviderEvent::TurnDone).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    server.hears(" Never mind").await;
    // The verdict comes while nobody knows yet whom these words were for.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    if answered {
      server.says(" Okay.").await;
      server.speech().await;
      server.silence(10).await;
      until(&mut events, &ProviderEvent::TurnDone).await;
      tokio::time::sleep(ANSWER_WAIT * 2).await;
      provider.send_follow_up("probe".to_owned());
      assert_eq!(
        server.next().await,
        thinking(prompts::APP_WORK_NOTE),
        "the request was taken back"
      );
    } else {
      let recovered = server.next().await.to_string();
      assert!(
        recovered.contains("How are my agents") && !recovered.contains("Never mind"),
        "{recovered}"
      );
    }
  }
}

#[tokio::test(start_paused = true)]
async fn speech_nobody_answered_is_recorded_before_its_connection_closes() {
  let (provider, mut events, mut server, mut servers, _) = started(Vec::new()).await;
  server.hears(" Pass the salt").await;
  tokio::time::sleep(Duration::from_millis(10)).await;
  provider.disconnect();
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::UserRecord("Pass the salt".to_owned())
  );
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::Closed(Some("disconnected".to_owned()))
  );
  let mut events = provider.connect();
  let mut server = servers.accept().await;
  server.next().await;
  server.send(json!({"type": "session.started"})).await;
  assert_eq!(next(&mut events).await, ProviderEvent::Ready);
  server.says(" I'm back.").await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::AssistantDelta(" I'm back.".to_owned())
  );
}

#[tokio::test(start_paused = true)]
async fn the_rest_of_a_sentence_after_its_call_is_no_correction_of_it() {
  let (_provider, mut events, mut server, _servers, _) = started(vec![function("send_message")]).await;
  server.hears(" Tell atlas to go on").await;
  server.says(" On it.").await;
  server.send(delegated("del_1")).await;
  server.backend(Some("del_1"), created()).await;
  server.function_call("c1", "send_message", "{}").await;
  assert_eq!(
    until(&mut events, &call("c1")).await,
    [
      ProviderEvent::UserSpeechStarted,
      ProviderEvent::AssistantDelta(" On it.".to_owned()),
      ProviderEvent::UserSpeechStopped,
      ProviderEvent::UserTranscript("Tell atlas to go on".to_owned()),
      call("c1"),
    ]
  );
  server.hears(" please").await;
  assert_eq!(
    next(&mut events).await,
    ProviderEvent::UserRecord("please".to_owned()),
    "a second transcript would turn down the request's own calls"
  );
}
