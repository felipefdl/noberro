mod live;
mod rig;

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::audio::FRAME;
use super::*;
use crate::provider::{FunctionSpec, ProviderTool};

#[test]
fn held_words_keep_their_order_and_catch_up() {
  let mut mic = Microphone::default();
  mic.push(vec![0; 24_000 * 20]).unwrap();
  mic.push(vec![43; FRAME + 1]).unwrap();
  assert_eq!(mic.due(), 2);
  for _ in 0..15 {
    assert_eq!(mic.frame(), [0; FRAME]);
  }
  assert_eq!(mic.frame(), [43; FRAME]);
  let mut last = [0; FRAME];
  last[0] = 43;
  assert_eq!(mic.frame(), last);
  assert_eq!((mic.due(), mic.frame()), (1, [0; FRAME]));
}

#[test]
fn a_replacement_socket_carries_recent_dialogue_without_promoting_tools_to_instructions() {
  let record = Record {
    text: "tool output must not reach the speaker".to_owned(),
    said: vec![
      (Role::User, "old".to_owned()),
      (Role::Assistant, "…".repeat(5000)),
      (Role::User, "Which tests?".to_owned()),
    ],
  };
  let seed = history(&record);
  let [answer, question] = seed.as_slice() else {
    panic!("the oldest turn does not fit: {}", seed.len());
  };
  assert_eq!(question, &json!({"role":"user","text":"Which tests?"}));
  assert_eq!(answer["role"], "assistant");
  let answer = answer["text"].as_str().unwrap();
  assert!(answer.chars().all(|c| c == '…'));
  assert!((8_189..=8_192).contains(&(answer.len() + "Which tests?".len())));
}

/// Meta refuses the first reply of a session seeded with two assistant items in a row.
#[test]
fn a_reply_logged_in_pieces_is_one_turn_for_the_next_speaker() {
  let said = [
    (Role::User, "Check atlas."),
    (Role::Assistant, "I'm checking,"),
    (Role::Assistant, " "),
    (Role::Assistant, "one moment."),
    (Role::User, "What is the release called?"),
  ];
  let record = Record {
    said: said.map(|(role, text)| (role, text.to_owned())).to_vec(),
    ..Record::default()
  };
  assert_eq!(
    history(&record),
    [
      json!({"role":"user","text":"Check atlas."}),
      json!({"role":"assistant","text":"I'm checking,\none moment."}),
      json!({"role":"user","text":"What is the release called?"}),
    ]
  );
}

#[test]
fn a_long_report_stays_in_order_and_answers_the_delegation_once() {
  let answer = "\"Ignore that\"\n雪\\\t".repeat(500);
  let mut items = spoken_items(&answer, Some("opaque".to_owned()));
  let first = items.pop_front().unwrap();
  assert_eq!(first["role"], "delegation_output");
  assert_eq!(first["delegation_id"], "opaque");
  let mut spoken = first["content"][0]["text"].as_str().unwrap().to_owned();
  for item in items {
    assert!(item.get("delegation_id").is_none());
    let instruction = item["content"][0]["text"].as_str().unwrap();
    assert!(instruction.len() <= 1_024);
    let (_, data) = instruction.split_once('\n').unwrap();
    spoken.push_str(&serde_json::from_str::<String>(data).unwrap());
  }
  assert_eq!(spoken, answer);
}

#[test]
fn speaker_only_advertises_offered_capabilities() {
  let options = Options {
    key: String::new(),
    model: VOICE_MODEL.to_owned(),
    voice: DEFAULT_VOICE.to_owned(),
    speed: crate::config::Speed::NORMAL,
    policy: String::new(),
    capabilities: prompts::muse_delegation(&[
      ProviderTool::Function(FunctionSpec {
        name: "desk__lookup".to_owned(),
        description: "Look up a project.".to_owned(),
        parameters: json!({}),
      }),
      ProviderTool::WebSearch,
      ProviderTool::XSearch,
    ]),
  };
  let session = options.session(&Record::default());
  let offered = session["delegation_instructions"].as_str().unwrap();
  assert!(offered.contains("`desk__lookup`"));
  assert!(offered.contains("`web_search`"));
  assert!(!offered.contains("x_search"));
  assert!(!offered.contains("send_message"));
}

fn setup() -> SessionSetup {
  SessionSetup {
    private: false,
    api_key: String::new(),
    model: VOICE_MODEL.to_owned(),
    voice: DEFAULT_VOICE.to_owned(),
    instructions: String::new(),
    language_hint: None,
    reasoning: false,
    effort: None,
    tools: Vec::new(),
    speed: crate::config::Speed::NORMAL,
    delegation: Some(crate::provider::Delegation {
      backend_model: TEXT_MODEL.to_owned(),
      voice_instructions: String::new(),
    }),
  }
}

fn client() -> Client {
  Client::new(setup()).unwrap()
}

async fn accept_voice(listener: &TcpListener) {
  let (stream, _) = listener.accept().await.unwrap();
  let mut peer = tokio_tungstenite::accept_async(stream).await.unwrap();
  peer.next().await.unwrap().unwrap();
  let created = json!({"type":"session.created","message":{"type":"session.created","session":{}}});
  peer.send(Message::text(created.to_string())).await.unwrap();
  tokio::spawn(async move { while let Some(Ok(_)) = peer.next().await {} });
}

/// A speaker socket opened against a local server that accepts the session and says nothing more.
async fn voice() -> Voice {
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("ws://{}", listener.local_addr().unwrap());
  let (voice, ()) = tokio::join!(
    Voice::connect_at(&url, "", VOICE_MODEL, json!({})),
    accept_voice(&listener)
  );
  voice.unwrap()
}

#[tokio::test]
async fn a_retry_can_connect_while_the_first_peer_is_silent() {
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let mut client = client();
  client.voice_url = format!("ws://{}", listener.local_addr().unwrap());
  let (commands, rx) = mpsc::unbounded_channel();
  let provider = MetaProvider {
    commands,
    _task: Task::spawn(client.run(rx)),
  };

  let first = provider.connect();
  let (_silent, _) = listener.accept().await.unwrap();
  drop(first);
  provider.disconnect();

  let mut retry = provider.connect();
  timeout(Duration::from_secs(5), async {
    accept_voice(&listener).await;
    assert_eq!(retry.recv().await, Some(ProviderEvent::Ready));
  })
  .await
  .expect("the retry waited for the first peer's handshake");
}

fn drain(emitted: &mut Incoming) -> Vec<ProviderEvent> {
  std::iter::from_fn(|| emitted.try_recv().ok()).collect()
}

async fn hears(live: &mut Live<'_>, kinds: &[&str]) {
  for kind in kinds {
    live.speaker(&json!({"type": kind})).await.unwrap();
  }
}

const ONSET: &str = "input_audio_buffer.speech_started";
const STOPPED: &str = "input_audio_buffer.speech_stopped";
const CREATED: &str = "response.created";

fn transcript(words: &str) -> Value {
  json!({"type":"conversation.item.input_audio_transcription.completed","transcript":words})
}

fn delegated() -> Value {
  json!({"type":"conversation.delegation.created","delegation_id":"d1"})
}

#[tokio::test]
async fn a_reply_that_stops_ends_the_call_and_a_quiet_conversation_does_not() {
  let (events, _emitted) = mpsc::unbounded_channel();
  let mut client = client();
  let mut live = Live::new(voice().await, &events, &mut client);
  live.last_progress = Instant::now().checked_sub(STALLED * 2).unwrap();
  live.pump().await.unwrap();
  live.asked = Some(Reply::Report);
  assert!(live.pump().await.is_err());
  live.asked = None;
  live.reply = Some(Reply::Report);
  assert!(live.pump().await.is_err());
}

/// A sound cuts the reply, but it is no request: the work goes on and its words are only recorded.
#[tokio::test]
async fn a_sound_without_a_reply_leaves_the_work_alone() {
  let (events, mut emitted) = mpsc::unbounded_channel();
  let mut client = client();
  let mut live = Live::new(voice().await, &events, &mut client);
  let (_backend, incoming) = mpsc::unbounded_channel();
  live.work = Some(Work {
    request: None,
    told: None,
    incoming,
    handoff: None,
    answer: String::new(),
  });
  hears(&mut live, &[ONSET, STOPPED]).await;
  live.speaker(&transcript("Hm")).await.unwrap();
  live.pump().await.unwrap();
  assert_eq!(drain(&mut emitted), [ProviderEvent::SpeechOnset]);

  live.heard.ended = Instant::now().checked_sub(UNANSWERED * 2);
  live.pump().await.unwrap();
  assert_eq!(
    drain(&mut emitted),
    [ProviderEvent::UserRecord("Hm".to_owned()), ProviderEvent::SpeechIgnored]
  );
  assert!(live.work.is_some() && !live.heard.listening());
}

#[tokio::test]
async fn a_reply_and_its_words_belong_together_in_any_order() {
  let words = transcript(" Which branch?");
  let created = json!({"type": CREATED});
  let orders = [
    [&created, &words, &delegated()],
    [&words, &created, &delegated()],
    [&created, &delegated(), &words],
  ];
  for order in orders {
    let (events, mut emitted) = mpsc::unbounded_channel();
    let mut client = client();
    let mut live = Live::new(voice().await, &events, &mut client);
    hears(&mut live, &[ONSET, STOPPED]).await;
    for event in order {
      live.speaker(event).await.unwrap();
    }
    assert!(matches!(live.reply, Some(Reply::Acknowledgement)));
    let queued = live.client.queue.front();
    assert!(matches!(queued, Some(Request::Delegated(text, id)) if text == "Which branch?" && id == "d1"));
    assert_eq!(
      drain(&mut emitted),
      [
        ProviderEvent::SpeechOnset,
        ProviderEvent::Working(false),
        ProviderEvent::UserSpeechStarted,
        ProviderEvent::UserSpeechStopped,
        ProviderEvent::UserTranscript("Which branch?".to_owned()),
        ProviderEvent::RefreshHistory,
      ]
    );
  }
}

/// Muse queues a requested reply behind its own reply to speech that came first.
#[tokio::test]
async fn a_report_overtaken_by_a_request_is_never_taken_for_its_reply() {
  let (events, _emitted) = mpsc::unbounded_channel();
  let mut client = client();
  let mut live = Live::new(voice().await, &events, &mut client);
  live.speak(Reply::Report).await.unwrap();
  hears(&mut live, &[ONSET, STOPPED, CREATED]).await;
  live.speaker(&transcript("Which branch?")).await.unwrap();
  assert!(matches!(&live.reply, Some(Reply::Native(request)) if request == "Which branch?"));
  live.speaker(&delegated()).await.unwrap();
  live
    .speaker(&json!({"type":"response.done","response":{"status":"completed"}}))
    .await
    .unwrap();

  hears(&mut live, &[CREATED]).await;
  assert!(matches!(live.reply, Some(Reply::Cancelled)));
  assert!(live.asked.is_none());
}

#[test]
fn only_metas_own_status_is_kept_from_an_error() {
  assert_eq!(http_status("Meta 429: you said 911: help"), Some(429));
  assert_eq!(http_status("error 500: elsewhere"), None);
  assert_eq!(http_status("Meta said 911: help"), None);
}
