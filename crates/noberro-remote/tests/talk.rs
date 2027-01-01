//! `/v1/talk` against a real listener over TLS, driving the scripted conversation through the seam.
#![allow(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap, panic, and index too"
)]

#[allow(dead_code, reason = "each test file uses part of the support")]
mod support;

use std::time::Duration;

use http::{Method, StatusCode};
use hyper::client::conn::http2::SendRequest;
use noberro_remote::{Conversation as _, Route};
use noberro_session::{RouteInfo, Surface};
use serde_json::{Value, json};
use support::device::{Body, Got, Talk, call, connect};
use support::rig::{Rig, WINDOW, rig};

fn ready() -> Value {
  json!({ "type": "ready", "protocol": 5, "server": "Studio", "profile": {"id": "coding", "name": "Coding"}, "buttons": [{"id":"summary","name":"Summary"}] })
}

fn home() -> RouteInfo {
  RouteInfo {
    profile: "home".into(),
    name: "Home".into(),
    buttons: Vec::new(),
    generation: 2,
  }
}

/// A paired device's open stream after `hello` with `start`, and its connection.
async fn open(rig: &Rig, name: &str, start: &str) -> (Talk, SendRequest<Body>) {
  let paired = rig.device(name).await;
  let mut send = rig.connect(&paired).await;
  let talk = Talk::open(&mut send).await.unwrap();
  talk.hello(start);
  (talk, send)
}

async fn until_phase(talk: &mut Talk, phase: &str) {
  loop {
    let message = talk.until("phase").await;
    if message["phase"] == phase {
      return;
    }
  }
}

/// Messages (as JSON) and audio until phase `phase`, which ends the list.
async fn through_phase(talk: &mut Talk, phase: &str) -> Vec<Got> {
  let mut got = Vec::new();
  loop {
    let frame = talk.next().await.expect("the stream is open");
    let done = matches!(&frame, Got::Message(message) if message["type"] == "phase" && message["phase"] == phase);
    got.push(frame);
    if done {
      return got;
    }
  }
}

/// Frames of a spoken answer, until its second of audio and its final line have both come: audio goes to the device
/// as it is played, while the session's events follow on their own path, so the two interleave.
async fn answer(talk: &mut Talk) -> Vec<Got> {
  let mut got = Vec::new();
  let finished = |got: &[Got]| {
    audio(got) >= 24_000
      && messages(got)
        .iter()
        .any(|message| message["role"] == "assistant" && message["final"] == true)
  };
  while !finished(&got) {
    got.push(talk.next().await.expect("the stream is open"));
  }
  got
}

fn messages(got: &[Got]) -> Vec<Value> {
  got
    .iter()
    .filter_map(|frame| match frame {
      Got::Message(message) => Some(message.clone()),
      Got::Audio(_) => None,
    })
    .collect()
}

fn audio(got: &[Got]) -> usize {
  got
    .iter()
    .map(|frame| match frame {
      Got::Audio(samples) => *samples,
      Got::Message(_) => 0,
    })
    .sum()
}

fn phase(phase: &str) -> Value {
  json!({ "type": "phase", "phase": phase })
}

#[tokio::test(flavor = "multi_thread")]
async fn talk_opens_listens_and_answers_every_second_of_audio() {
  let rig = rig().await;
  let (mut talk, _talk_connection) = open(&rig, "Jordan's iPhone", "talk").await;
  let opening = through_phase(&mut talk, "listening").await;
  assert_eq!(
    messages(&opening),
    [ready(), json!({ "type": "muted", "muted": false }), phase("listening"),]
  );

  talk.microphone(24_000, 1_000);
  let turn = answer(&mut talk).await;
  let said = messages(&turn);
  assert_eq!(
    said[..5],
    [
      phase("thinking"),
      json!({ "type": "tool", "name": "Checking agents", "active": true }),
      json!({ "type": "tool", "name": "Checking agents", "active": false }),
      json!({ "type": "transcript", "id": 1, "role": "user", "text": "What are my agents doing?", "final": true }),
      phase("speaking"),
    ]
  );
  let lines = &said[5..];
  assert_eq!(lines.len(), 3, "{lines:?}");
  assert!(lines.iter().all(|line| line["id"] == 2 && line["role"] == "assistant"));
  assert_eq!(lines[2]["text"], "Two agents are working.");
  assert_eq!(audio(&turn), 24_000, "one second of the tone");

  // Not all played: still speaking.
  talk.send(&json!({ "type": "played", "position": 12_000 }));
  talk.send(&json!({ "type": "mute", "muted": true }));
  assert_eq!(
    talk.until("muted").await["muted"],
    true,
    "the answer to mute, before any phase change"
  );
  talk.send(&json!({ "type": "played", "position": 24_000 }));
  until_phase(&mut talk, "listening").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_response_headers_come_before_the_device_sends_anything() {
  let rig = rig().await;
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;
  // The request body stays open and empty: no hello, no bytes at all.
  let (_frames, idle) = tokio::sync::mpsc::unbounded_channel::<bytes::Bytes>();
  let body = futures_util::stream::unfold(idle, |mut idle| async move {
    let bytes = idle.recv().await?;
    Some((Ok::<_, std::convert::Infallible>(hyper::body::Frame::data(bytes)), idle))
  });
  let request = http::Request::builder()
    .method(http::Method::POST)
    .uri("https://noberro/v1/talk")
    .body(http_body_util::BodyExt::boxed(http_body_util::StreamBody::new(body)))
    .unwrap();
  let response = tokio::time::timeout(Duration::from_secs(2), send.send_request(request))
    .await
    .expect("the headers come at once, before hello")
    .unwrap();
  assert_eq!(response.status(), http::StatusCode::OK);
  assert_eq!(response.headers()["content-type"], "application/octet-stream");
}

#[tokio::test(flavor = "multi_thread")]
async fn voice_and_chat_use_the_surface_of_their_own_stream() {
  let rig = rig().await;
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;
  let mut chat = Talk::open(&mut send).await.unwrap();
  chat.hello("chat");
  chat.until("chat_state").await;

  let mut voice = Talk::open(&mut send).await.unwrap();
  voice.send(&json!({"type":"hello", "protocol":5, "start":"talk", "surface":"carplay"}));
  until_phase(&mut voice, "listening").await;
  assert_eq!(*rig.conversation.surface.borrow(), Some(Surface::CarPlay));

  chat.send(&json!({"type":"text", "text":"Check the agents."}));
  chat.until("accepted").await;
  assert_eq!(*rig.conversation.surface.borrow(), Some(Surface::Iphone));
}

#[tokio::test(flavor = "multi_thread")]
async fn button_speaks_at_once() {
  let rig = rig().await;
  let (mut talk, _talk_connection) = open(&rig, "Jordan's Watch", "button").await;
  let opening = answer(&mut talk).await;
  assert_eq!(
    messages(&opening)[..3],
    [ready(), json!({ "type": "muted", "muted": false }), phase("speaking"),]
  );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_button_cannot_take_over_a_call_even_when_other_buttons_exist() {
  let rig = rig().await;
  let (mut voice, mut connection) = open(&rig, "Jordan's iPhone", "talk").await;
  until_phase(&mut voice, "listening").await;
  let mut stale = Talk::open(&mut connection).await.unwrap();
  stale.send(&json!({ "type": "hello", "protocol": 5, "surface": "watch", "start": "button", "button": "missing" }));
  assert_eq!(stale.until("ended").await["reason"], "button_unavailable");
  voice.microphone(24_000, 1_000);
  assert!(audio(&answer(&mut voice).await) > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn unacceptable_hellos_end_with_a_reason() {
  let rig = rig().await;
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;

  let mut talk = Talk::open(&mut send).await.unwrap();
  talk.hello("resume");
  assert_eq!(
    talk.rest().await,
    [Got::Message(json!({ "type": "ended", "reason": "gone" }))]
  );

  for surface in [None, Some("computer")] {
    let mut talk = Talk::open(&mut send).await.unwrap();
    let mut hello = json!({ "type": "hello", "protocol": 5, "start": "talk" });
    if let Some(value) = surface {
      hello["surface"] = json!(value);
    }
    talk.send(&hello);
    assert_eq!(talk.until("ended").await["reason"], "error");
    assert!(!rig.switch.is_remote());
  }

  let mut talk = Talk::open(&mut send).await.unwrap();
  talk.send(&json!({ "type": "hello", "protocol": 4, "start": "talk" }));
  let ended = talk.until("ended").await;
  assert_eq!(ended["reason"], "error");
  assert!(
    ended["message"]
      .as_str()
      .unwrap()
      .contains("app on this device is out of date")
  );

  let mut talk = Talk::open(&mut send).await.unwrap();
  talk.send(&json!({ "type": "hello", "protocol": 6, "surface": "iphone", "start": "talk" }));
  let ended = talk.until("ended").await;
  assert_eq!(ended["reason"], "error");
  assert!(
    ended["message"]
      .as_str()
      .unwrap()
      .contains("Update Noberro on the computer")
  );

  let mut talk = Talk::open(&mut send).await.unwrap();
  talk.send(&json!({ "type": "mute", "muted": true }));
  assert_eq!(
    talk.until("ended").await["reason"],
    "error",
    "the first frame must be hello"
  );

  let mut talk = Talk::open(&mut send).await.unwrap();
  talk.raw(&[0x02, 0, 1, 0, 1]);
  assert_eq!(talk.until("ended").await["reason"], "error", "an oversized frame");
  assert!(!rig.conversation.phase().is_active(), "nothing opened");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_button_is_refused_before_taking_audio() {
  let rig = rig().await;
  rig
    .active
    .select(Some(Route::new(home(), rig.conversation.clone(), rig.switch.clone())))
    .await;
  let paired = rig.device("Jordan's Watch").await;
  let mut send = rig.connect(&paired).await;
  let (status, metadata) = support::device::call(&mut send, http::Method::GET, "/v1/route", None).await;
  assert_eq!(status, http::StatusCode::OK);
  assert_eq!(
    metadata,
    json!({ "state": "available", "profile": {"id": "home", "name": "Home"}, "buttons": [] })
  );
  let mut talk = Talk::open(&mut send).await.unwrap();
  talk.hello("button");
  assert_eq!(talk.until("ended").await["reason"], "button_unavailable");
  assert!(!rig.switch.is_remote() && !rig.conversation.phase().is_active());
}

#[tokio::test(flavor = "multi_thread")]
async fn choosing_an_assistant_retires_chat_only_when_the_profile_changes() {
  let rig = rig().await;
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;
  let (mut chat, _) = connect_chat(&mut send).await;
  let (status, mut expected) = call(&mut send, Method::GET, "/v1/profiles", None).await;
  assert_eq!(status, StatusCode::OK);
  assert_eq!(
    expected,
    json!({
      "active": "coding",
      "profiles": [{"id":"coding","name":"Coding"}, {"id":"home","name":"Home"}]
    })
  );
  let choose = |id: &str| Some(json!({"profile": id}));
  let (status, same) = call(&mut send, Method::PUT, "/v1/profile", choose("coding")).await;
  assert_eq!(status, StatusCode::OK);
  assert_eq!(same, expected);
  chat.send(&json!({"type":"text", "text":"Who is working?"}));
  chat.until("accepted").await;
  assert_eq!(final_line(&mut chat).await["text"], "Who is working?");

  for id in ["home", "coding"] {
    expected["active"] = json!(id);
    let (status, changed) = call(&mut send, Method::PUT, "/v1/profile", choose(id)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changed, expected);
    assert_eq!(chat.until("ended").await["reason"], "profile_changed");
    let (_, list) = call(&mut send, Method::GET, "/v1/profiles", None).await;
    assert_eq!(list, expected);
    chat = Talk::open(&mut send).await.unwrap();
    chat.hello("chat");
    assert_eq!(chat.until("ready").await["profile"]["id"], id);
    assert_eq!(chat.until("clear").await["profile"]["id"], id);
    if id == "home" {
      assert_eq!(chat.next().await.unwrap().kind(), Some("chat_state"));
    } else {
      assert_eq!(final_line(&mut chat).await["text"], "Who is working?");
    }
  }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_choice_requires_a_paired_device_and_a_known_valid_id() {
  let rig = rig().await;
  let mut anonymous = connect(rig.port, &rig.ca, None).await.unwrap();
  for (method, path) in [(Method::GET, "/v1/profiles"), (Method::PUT, "/v1/profile")] {
    let (status, _) = call(&mut anonymous, method, path, Some(json!({"profile":"home"}))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
  }
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;
  for body in [
    json!({}),
    json!(["home"]),
    json!({"profile": 1}),
    json!({"profile": ""}),
    json!({"profile": "a b"}),
  ] {
    let (status, _) = call(&mut send, Method::PUT, "/v1/profile", Some(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
  }
  let (status, body) = call(
    &mut send,
    Method::PUT,
    "/v1/profile",
    Some(json!({"profile":"missing"})),
  )
  .await;
  assert_eq!(status, StatusCode::CONFLICT);
  assert_eq!(body["code"], "unknown_profile");
  assert_ne!(body["error"].as_str().unwrap(), "");
  let (_, list) = call(&mut send, Method::GET, "/v1/profiles", None).await;
  assert_eq!(list["active"], "coding");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_absent_or_unavailable_assistant_keeps_the_pairing_but_serves_no_conversation() {
  let rig = rig().await;
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;
  let (mut chat, _) = connect_chat(&mut send).await;
  rig.active.select(None).await;
  assert_eq!(chat.until("ended").await["reason"], "profile_changed");
  for state in ["no_assistant", "unavailable"] {
    let (status, metadata) = support::device::call(&mut send, http::Method::GET, "/v1/route", None).await;
    assert_eq!(status, http::StatusCode::OK);
    assert_eq!(metadata["state"], state);
    assert_eq!(metadata["buttons"], json!([]));
    for start in ["chat", "talk", "button", "resume"] {
      let mut stream = Talk::open(&mut send).await.unwrap();
      stream.hello(start);
      assert_eq!(
        stream.until("ended").await["reason"],
        if start == "button" { "button_unavailable" } else { state }
      );
    }
    let (_, speed) = support::device::call(&mut send, http::Method::GET, "/v1/speed", None).await;
    assert_eq!(speed["code"], state);
    rig.active.select(Some(Route::unavailable(home()))).await;
  }
  rig
    .active
    .select(Some(Route::new(
      support::scripted::agents(),
      rig.conversation.clone(),
      rig.switch.clone(),
    )))
    .await;
  let (_, lines) = connect_chat(&mut send).await;
  assert_eq!(lines.len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tone_comes_through_opus_whole() {
  let rig = rig().await;
  let (mut talk, _connection) = open(&rig, "Jordan's iPhone", "button").await;
  answer(&mut talk).await;
  let heard = &talk.heard;
  assert_eq!(heard.len(), 24_000, "exactly one second, 50 packets of 480");
  // The steady middle of the tone: 440 Hz (880 zero crossings a second) at a third of full scale.
  let middle = &heard[4_800..19_200];
  let crossings = middle.windows(2).filter(|pair| (pair[0] < 0) != (pair[1] < 0)).count();
  let expected = 880 * middle.len() / 24_000;
  assert!(
    crossings.abs_diff(expected) <= expected / 50,
    "{crossings} crossings, about {expected} expected"
  );
  let rms = (middle.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>()
    / f64::from(u32::try_from(middle.len()).unwrap()))
  .sqrt();
  let sent = f64::from(i16::MAX) / 3.0 / std::f64::consts::SQRT_2;
  assert!((rms / sent - 1.0).abs() < 0.15, "level {rms:.0} against {sent:.0}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_packet_that_does_not_decode_is_dropped_and_the_stream_goes_on() {
  let rig = rig().await;
  let (mut talk, _connection) = open(&rig, "Jordan's iPhone", "talk").await;
  until_phase(&mut talk, "listening").await;
  talk.packet(&[]);
  talk.packet(&[0xff, 0xff, 0xff]);
  // One second of good audio still makes a whole turn: the bad packets counted for nothing and ended nothing.
  talk.microphone(24_000, 1_000);
  let turn = answer(&mut talk).await;
  assert_eq!(messages(&turn)[0], phase("thinking"));
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_frames_and_messages_are_skipped() {
  let rig = rig().await;
  let (mut talk, _talk_connection) = open(&rig, "Jordan's iPhone", "talk").await;
  until_phase(&mut talk, "listening").await;
  talk.raw(&[0x09, 0, 0, 0, 2, 1, 2]);
  talk.send(&json!({ "type": "wave", "hand": "left" }));
  talk.send(&json!({ "type": "mute", "muted": true }));
  assert_eq!(talk.until("muted").await["muted"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_device_replaces_the_holder() {
  let rig = rig().await;
  let (mut phone, _phone_connection) = open(&rig, "Jordan's iPhone", "talk").await;
  until_phase(&mut phone, "listening").await;
  let (mut watch, _watch_connection) = open(&rig, "Jordan's Watch", "talk").await;
  assert_eq!(
    phone.rest().await,
    [Got::Message(json!({ "type": "ended", "reason": "replaced" }))]
  );
  let opening = through_phase(&mut watch, "listening").await;
  assert_eq!(
    messages(&opening),
    [ready(), json!({ "type": "muted", "muted": false }), phase("listening"),],
    "the open conversation, as it is"
  );
  assert!(rig.conversation.phase().is_active());
  assert!(rig.switch.is_remote());
}

#[tokio::test(flavor = "multi_thread")]
async fn hanging_up_ends_the_conversation() {
  let rig = rig().await;
  let (mut talk, _talk_connection) = open(&rig, "Jordan's iPhone", "talk").await;
  until_phase(&mut talk, "listening").await;
  talk.send(&json!({ "type": "end" }));
  assert_eq!(
    talk.rest().await,
    [Got::Message(json!({ "type": "ended", "reason": "hangup" }))]
  );
  assert!(!rig.conversation.phase().is_active());
  assert!(!rig.switch.is_remote());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_stream_resumes_within_the_window() {
  let rig = rig().await;
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;
  let mut talk = Talk::open(&mut send).await.unwrap();
  talk.hello("talk");
  until_phase(&mut talk, "listening").await;
  talk.drop_stream();
  assert_eq!(talk.rest().await, [], "a dropped stream just closes");
  assert!(rig.conversation.phase().is_active(), "the conversation waits");
  assert!(rig.switch.is_remote(), "and keeps the device's audio");

  let mut again = Talk::open(&mut send).await.unwrap();
  again.send(&json!({"type":"hello", "protocol":5, "start":"resume", "surface":"carplay"}));
  let opening = through_phase(&mut again, "listening").await;
  assert_eq!(
    messages(&opening),
    [ready(), json!({ "type": "muted", "muted": false }), phase("listening"),]
  );
  tokio::time::sleep(WINDOW + Duration::from_millis(300)).await;
  assert!(
    rig.conversation.phase().is_active(),
    "a resumed stream holds the conversation past the window"
  );
  again.microphone(24_000, 500);
  answer(&mut again).await;
  assert_eq!(*rig.conversation.surface.borrow(), Some(Surface::CarPlay));
}

#[tokio::test(flavor = "multi_thread")]
async fn after_the_window_the_conversation_ends_and_resume_finds_nothing() {
  let rig = rig().await;
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;
  let mut talk = Talk::open(&mut send).await.unwrap();
  talk.hello("talk");
  until_phase(&mut talk, "listening").await;
  talk.drop_stream();
  talk.rest().await;
  tokio::time::sleep(WINDOW + Duration::from_millis(400)).await;
  assert!(!rig.conversation.phase().is_active());
  assert!(!rig.switch.is_remote());
  let mut again = Talk::open(&mut send).await.unwrap();
  again.hello("resume");
  assert_eq!(
    again.rest().await,
    [Got::Message(json!({ "type": "ended", "reason": "gone" }))]
  );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_at_the_computer_waits_for_the_audio_to_play() {
  let rig = rig().await;
  let (mut talk, _talk_connection) = open(&rig, "Jordan's iPhone", "button").await;
  answer(&mut talk).await;
  rig.conversation.goodbye().await;
  let early = tokio::time::timeout(Duration::from_millis(300), talk.next()).await;
  assert!(early.is_err(), "nothing ends while the audio plays: {early:?}");
  talk.send(&json!({ "type": "played", "position": 24_000 }));
  let mut rest = talk.rest().await;
  assert_eq!(
    rest.pop(),
    Some(Got::Message(json!({ "type": "ended", "reason": "ended" })))
  );
  // The session flushes as a conversation ends; with everything played, that drops nothing.
  assert!(rest.iter().all(|got| got.kind() == Some("flush")), "{rest:?}");
  assert!(!rig.switch.is_remote());
}

async fn snapshot(chat: &mut Talk) -> Vec<Value> {
  assert_eq!(
    chat.next().await,
    Some(Got::Message(
      json!({ "type": "clear", "profile": {"id": "coding", "name": "Coding"} })
    ))
  );
  let mut lines = Vec::new();
  loop {
    let Some(Got::Message(message)) = chat.next().await else {
      panic!("expected a transcript or chat_state");
    };
    if message["type"] == "chat_state" {
      assert_eq!(message, json!({ "type": "chat_state", "busy": false }));
      return lines;
    }
    assert_eq!(message["type"], "transcript");
    lines.push(message);
  }
}

async fn connect_chat(send: &mut SendRequest<Body>) -> (Talk, Vec<Value>) {
  let mut chat = Talk::open(send).await.unwrap();
  chat.hello("chat");
  assert_eq!(chat.next().await, Some(Got::Message(ready())));
  let lines = snapshot(&mut chat).await;
  (chat, lines)
}

/// Streaming updates may coalesce, but each final line must arrive once and in order.
async fn final_line(chat: &mut Talk) -> Value {
  let mut id = None;
  loop {
    let Some(Got::Message(message)) = chat.next().await else {
      panic!("chat ended or received audio");
    };
    if message["type"] == "chat_state" {
      continue;
    }
    assert_eq!(message["type"], "transcript");
    let current = message["id"].as_u64().unwrap();
    assert_eq!(*id.get_or_insert(current), current);
    if message["final"] == true {
      return message;
    }
  }
}

#[tokio::test(flavor = "multi_thread")]
async fn button_add_rename_reorder_and_remove_refresh_both_streams_without_hanging_up() {
  let rig = rig().await;
  let (mut voice, mut connection) = open(&rig, "Jordan's iPhone", "talk").await;
  until_phase(&mut voice, "listening").await;
  let (mut chat, _) = connect_chat(&mut connection).await;
  let mut info = support::scripted::agents();
  info.name = "Studio".into();
  let button = |id: &str, name: &str| noberro_session::ButtonInfo {
    id: id.into(),
    name: name.into(),
  };
  for buttons in [
    vec![button("summary", "Summary"), button("lights", "Lights")],
    vec![button("summary", "News"), button("lights", "Lights")],
    vec![button("lights", "Lights"), button("summary", "News")],
    vec![button("lights", "Lights")],
    vec![],
  ] {
    info.buttons = buttons;
    rig
      .active
      .select(Some(Route::new(
        info.clone(),
        rig.conversation.clone(),
        rig.switch.clone(),
      )))
      .await;
    for stream in [&mut voice, &mut chat] {
      let route = stream.until("route").await;
      assert_eq!(route["profile"], json!({ "id": "coding", "name": "Studio" }));
      assert_eq!(route["buttons"], json!(info.buttons));
    }
    let (_, metadata) = support::device::call(&mut connection, http::Method::GET, "/v1/route", None).await;
    assert_eq!(metadata["buttons"], json!(info.buttons));
  }
  let mut removed = Talk::open(&mut connection).await.unwrap();
  removed.hello("button");
  assert_eq!(removed.until("ended").await["reason"], "button_unavailable");
  assert!(rig.switch.is_remote() && rig.conversation.phase().is_active());
  voice.send(&json!({"type": "end"}));
  assert_eq!(voice.until("ended").await["reason"], "hangup");
}

#[tokio::test(flavor = "multi_thread")]
async fn profile_switch_retires_both_streams_and_only_a_fresh_hello_uses_the_new_conversation() {
  let rig = rig().await;
  let (mut phone, mut connection) = open(&rig, "Jordan's iPhone", "talk").await;
  until_phase(&mut phone, "listening").await;
  let (mut chat, _) = connect_chat(&mut connection).await;
  let switch = noberro_remote::AudioSwitch::new(std::sync::Arc::new(|_| Err("no local audio".into())));
  let next = support::scripted::Scripted::spawn(switch.opener());
  rig
    .active
    .select(Some(Route::new(home(), next.clone(), switch.clone())))
    .await;
  assert_eq!(phone.until("ended").await["reason"], "profile_changed");
  assert_eq!(chat.until("ended").await["reason"], "profile_changed");
  assert!(!rig.switch.is_remote() && !rig.conversation.phase().is_active());
  let mut resume = Talk::open(&mut connection).await.unwrap();
  resume.hello("resume");
  assert_eq!(resume.until("ended").await["reason"], "gone");
  let mut chat = Talk::open(&mut connection).await.unwrap();
  chat.hello("chat");
  assert_eq!(chat.until("ready").await["profile"]["name"], "Home");
  assert_eq!(chat.until("clear").await["profile"]["id"], "home");
  assert_eq!(chat.until("chat_state").await["busy"], false);
  chat.send(&json!({ "type": "text", "text": "Studio" }));
  assert_eq!(chat.until("accepted").await["type"], "accepted");
  assert_eq!(final_line(&mut chat).await["text"], "Studio");
  assert_eq!(next.chat_state().borrow().lines.first().unwrap().text, "Studio");
  assert_eq!(rig.conversation.chat_state().borrow().lines.len(), 0);
  let mut call = Talk::open(&mut connection).await.unwrap();
  call.hello("talk");
  until_phase(&mut call, "listening").await;
  assert!(next.phase().is_active() && switch.is_remote());
  call.send(&json!({ "type": "end" }));
  assert_eq!(call.until("ended").await["reason"], "hangup");
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnect_after_an_unread_acknowledgment_only_returns_the_existing_turn() {
  let rig = rig().await;
  let mut send = rig.connect(&rig.device("Studio").await).await;
  let (sender, _) = connect_chat(&mut send).await;
  let (mut observer, _) = connect_chat(&mut send).await;
  sender.send(&json!({"type": "text", "text": "Check once."}));
  let user = final_line(&mut observer).await;
  let reply = final_line(&mut observer).await;
  drop(sender);
  let (_, lines) = connect_chat(&mut send).await;
  assert_eq!(lines, [user, reply]);
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_observers_share_typed_turns_reconnect_and_start_over_together() {
  let rig = rig().await;
  let mut phone = rig.connect(&rig.device("Jordan's iPhone").await).await;
  let mut other = rig.connect(&rig.device("Studio").await).await;
  let (mut sender, initial) = connect_chat(&mut phone).await;
  let (mut observer, also_initial) = connect_chat(&mut other).await;
  assert!(initial.is_empty() && also_initial.is_empty());
  sender.send(&json!({ "type": "text", "text": "Check on the agents." }));
  assert_eq!(sender.next().await, Some(Got::Message(json!({ "type": "accepted" }))));
  let user = final_line(&mut sender).await;
  let reply = final_line(&mut sender).await;
  assert_eq!(user["role"], "user");
  assert_eq!(user["text"], "Check on the agents.");
  assert_eq!(reply["role"], "assistant");
  assert_eq!(reply["text"], "Two agents are working.");
  assert_ne!(user["id"], reply["id"]);
  assert_eq!(final_line(&mut observer).await, user);
  assert_eq!(final_line(&mut observer).await, reply);
  assert!(!rig.switch.is_remote() && !rig.conversation.phase().is_active());

  sender.drop_stream();
  assert_eq!(sender.next().await, None);
  let (mut again, lines) = connect_chat(&mut phone).await;
  assert_eq!(lines, [user, reply]);
  // A final busy change can follow the observer's last line. The reconnect has no pending updates.
  observer.send(&json!({ "type": "reset" }));
  assert_eq!(snapshot(&mut again).await.len(), 0);
  assert_eq!(
    observer.until("clear").await,
    json!({ "type": "clear", "profile": {"id": "coding", "name": "Coding"} })
  );
  assert_eq!(observer.until("chat_state").await["busy"], false);
  again.send(&json!({ "type": "reset" }));
  assert!(
    snapshot(&mut again).await.is_empty(),
    "reset also answers on an empty chat"
  );
  again.send(&json!({ "type": "text", "text": "Check again." }));
  assert_eq!(again.next().await, Some(Got::Message(json!({ "type": "accepted" }))));
  let fresh = final_line(&mut observer).await;
  assert_eq!(fresh["text"], "Check again.");
  assert!(fresh["id"].as_u64().unwrap() > lines[1]["id"].as_u64().unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_survives_a_voice_handoff_and_neither_hangup_clears_history() {
  let rig = rig().await;
  let (mut phone, mut connection) = open(&rig, "Jordan's iPhone", "talk").await;
  until_phase(&mut phone, "listening").await;
  let (mut chat, initial) = connect_chat(&mut connection).await;
  assert_eq!(initial.len(), 0);
  chat.send(&json!({ "type": "mute", "muted": true }));
  chat.send(&json!({ "type": "text", "text": "Check the agents." }));
  assert_eq!(chat.next().await, Some(Got::Message(json!({ "type": "accepted" }))));
  let typed = final_line(&mut chat).await;
  let written = final_line(&mut chat).await;
  assert_eq!(
    phone.next().await,
    Some(Got::Message(typed.clone())),
    "chat never took or muted voice"
  );
  let (mut watch, _watch_connection) = open(&rig, "Jordan's Watch", "talk").await;
  assert_eq!(phone.until("ended").await["reason"], "replaced");
  until_phase(&mut watch, "listening").await;
  watch.microphone(24_000, 500);
  answer(&mut watch).await;
  let spoken = final_line(&mut chat).await;
  let heard = final_line(&mut chat).await;
  assert_eq!(spoken["text"], "What are my agents doing?");
  assert_eq!(heard["text"], "Two agents are working.");
  chat.send(&json!({ "type": "end" }));
  assert_eq!(chat.until("ended").await["reason"], "hangup");
  assert!(rig.switch.is_remote() && rig.conversation.phase().is_active());
  watch.send(&json!({ "type": "end" }));
  assert_eq!(watch.until("ended").await["reason"], "hangup");
  let (_again, history) = connect_chat(&mut connection).await;
  assert_eq!(history, [typed, written, spoken, heard]);
  assert!(!rig.switch.is_remote());
}

#[tokio::test]
async fn chat_refusals_keep_the_stream_open_and_only_accepted_text_enters_history() {
  let rig = rig().await;
  let mut send = rig.connect(&rig.device("Jordan's iPhone").await).await;
  let (mut chat, _) = connect_chat(&mut send).await;
  for (text, reason) in [
    (" \n\t".to_owned(), "Enter a message"),
    ("é".repeat(4_097), "8192 bytes"),
  ] {
    chat.send(&json!({ "type": "text", "text": text }));
    let Some(Got::Message(rejected)) = chat.next().await else {
      panic!("expected a refusal");
    };
    assert_eq!(rejected["type"], "rejected");
    assert!(rejected["message"].as_str().unwrap().contains(reason));
  }
  let full = "\0".repeat(8_192);
  chat.send(&json!({ "type": "text", "text": full }));
  assert_eq!(chat.next().await, Some(Got::Message(json!({ "type": "accepted" }))));
  assert_eq!(final_line(&mut chat).await["text"], full);
  let (_again, lines) = connect_chat(&mut send).await;
  assert_eq!(lines.len(), 2);
  assert_eq!(lines[0]["text"], full);
}

#[tokio::test]
async fn removal_blocks_a_late_hello_and_commands_on_an_open_chat() {
  let rig = rig().await;
  let mut send = rig.connect(&rig.device("Jordan's iPhone").await).await;
  let (mut chat, _) = connect_chat(&mut send).await;
  let mut late = Talk::open(&mut send).await.unwrap();
  let (mut idle, _) = connect_chat(&mut send).await;
  rig.store.remove_device("Jordan's iPhone").unwrap();
  late.hello("chat");
  chat.send(&json!({ "type": "text", "text": "Check the agents." }));
  for stream in [&mut late, &mut chat, &mut idle] {
    assert_eq!(
      stream.rest().await,
      [Got::Message(json!({ "type": "ended", "reason": "removed" }))]
    );
  }
  assert_eq!(rig.conversation.chat_state().borrow().lines.len(), 0);
}

#[tokio::test]
async fn a_full_window_rolls_forward_without_resending_unchanged_lines() {
  let rig = rig().await;
  for index in 0..100 {
    rig
      .conversation
      .chat(format!("Check {index}"), Surface::Computer)
      .await
      .unwrap();
  }
  let mut send = rig.connect(&rig.device("Jordan's iPhone").await).await;
  let (mut chat, lines) = connect_chat(&mut send).await;
  assert_eq!(lines.len(), 200);
  assert_eq!(lines[0]["text"], "Check 0");
  rig
    .conversation
    .chat("Check 100".to_owned(), Surface::Computer)
    .await
    .unwrap();
  assert_eq!(final_line(&mut chat).await["text"], "Check 100");
  assert_eq!(final_line(&mut chat).await["text"], "Two agents are working.");
  let (_again, latest) = connect_chat(&mut send).await;
  assert_eq!(latest.len(), 200);
  assert_eq!(latest[0]["text"], "Check 1");
  assert_eq!(latest[198]["text"], "Check 100");
}
