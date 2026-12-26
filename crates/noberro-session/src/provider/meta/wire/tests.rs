//! The client against a scripted server on a local port.

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

use super::{Voice, decode_audio};

type Peer = WebSocketStream<TcpStream>;

/// Runs `script` as the server of one connection. Await the handle to see its assertions.
async fn serve<F>(script: impl FnOnce(Peer) -> F + Send + 'static) -> (String, JoinHandle<()>)
where
  F: Future<Output = ()> + Send + 'static,
{
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("ws://{}", listener.local_addr().unwrap());
  let server = tokio::spawn(async move {
    let (stream, _) = listener.accept().await.unwrap();
    script(tokio_tungstenite::accept_async(stream).await.unwrap()).await;
  });
  (url, server)
}

async fn get(peer: &mut Peer) -> Value {
  let frame = peer.next().await.unwrap().unwrap();
  serde_json::from_str(frame.to_text().unwrap()).unwrap()
}

async fn put(peer: &mut Peer, value: &Value) {
  peer.send(Message::text(value.to_string())).await.unwrap();
}

async fn close(peer: &mut Peer, code: u16, reason: &'static str) {
  let frame = CloseFrame {
    code: code.into(),
    reason: reason.into(),
  };
  peer.send(Message::Close(Some(frame))).await.unwrap();
  while let Some(Ok(_)) = peer.next().await {}
}

fn event(message: &Value) -> Value {
  json!({"event_id": "evt-1", "type": message["type"], "message": message})
}

fn created(voice: &str) -> Value {
  event(&json!({"type": "session.created", "session": {"audio": {"output": {"voice": voice}}}}))
}

fn session(voice: &str) -> Value {
  json!({"instructions": "Be brief.", "audio": {"output": {"voice": voice}}})
}

async fn voice(url: &str) -> Result<Voice, String> {
  Voice::connect_at(url, "secret-key", "muse-realtime-voice-1.0", session("jade")).await
}

/// Takes the first frame and accepts the voice session.
async fn accept_voice(peer: &mut Peer) {
  get(peer).await;
  put(peer, &created("jade")).await;
}

#[tokio::test]
async fn voice_events_travel_in_envelopes() {
  let (url, server) = serve(|mut peer| async move {
    assert_eq!(
      get(&mut peer).await,
      json!({
        "model": "muse-realtime-voice-1.0",
        "authorization": {"access_token": "secret-key"},
        "session": session("jade"),
      })
    );
    put(&mut peer, &created("jade")).await;
    let item = get(&mut peer).await;
    assert_eq!(item["type"], "conversation.item.create");
    assert_eq!(
      item["message"],
      json!({"type": "conversation.item.create", "item": {"id": "a"}})
    );
    let audio = get(&mut peer).await;
    assert_eq!(audio["message"]["type"], "input_audio_buffer.append");
    assert_ne!(item["event_id"], audio["event_id"]);
    let delta = &audio["message"]["audio"];
    put(
      &mut peer,
      &event(&json!({"type": "response.output_audio.delta", "delta": delta})),
    )
    .await;
  })
  .await;
  let mut voice = voice(&url).await.ok().unwrap();
  let item = json!({"item": {"id": "a"}});
  voice.send("conversation.item.create", item).await.unwrap();
  voice.audio(&[1, -2, i16::MIN]).await.unwrap();
  let delta = voice.recv().await.unwrap();
  assert_eq!(delta["type"], "response.output_audio.delta");
  assert_eq!(decode_audio(&delta).unwrap(), [1, -2, i16::MIN]);
  server.await.unwrap();
}

#[tokio::test]
async fn a_replaced_voice_fails_the_connection() {
  let (url, _server) = serve(|mut peer| async move {
    get(&mut peer).await;
    put(&mut peer, &created("jade")).await;
  })
  .await;
  let opened = Voice::connect_at(&url, "k", "m", session("nobody")).await;
  assert_eq!(opened.err().unwrap(), "Muse has no voice named nobody");
}

#[tokio::test]
async fn a_rejected_key_is_unauthorized_and_never_quoted() {
  let (url, _server) = serve(|mut peer| async move {
    get(&mut peer).await;
    let error = json!({
      "type": "invalid_request_error",
      "param": "authorization.access_token",
      "message": "bad key secret-key",
    });
    put(&mut peer, &event(&json!({"type": "error", "error": error}))).await;
    close(&mut peer, 1008, "").await;
  })
  .await;
  assert_eq!(voice(&url).await.err().unwrap(), "Muse 401 Unauthorized");
}

#[tokio::test]
async fn a_rejected_event_leaves_the_session_open() {
  let (url, _server) = serve(|mut peer| async move {
    accept_voice(&mut peer).await;
    let error = json!({"type": "invalid_request_error", "param": "item.content", "message": "too long: my words"});
    put(&mut peer, &event(&json!({"type": "error", "error": error}))).await;
    put(&mut peer, &event(&json!({"type": "response.created"}))).await;
    while let Some(Ok(_)) = peer.next().await {}
  })
  .await;
  let mut voice = voice(&url).await.ok().unwrap();
  let error = voice.recv().await.unwrap_err();
  assert_eq!(error, "Muse reported an error (invalid_request_error, item.content)");
  assert_eq!(voice.recv().await.unwrap()["type"], "response.created");
}

#[tokio::test]
async fn cancelled_reads_lose_nothing() {
  let (url, _server) = serve(|mut peer| async move {
    accept_voice(&mut peer).await;
    for n in 0..50 {
      put(&mut peer, &event(&json!({"type": "n", "n": n}))).await;
      tokio::task::yield_now().await;
    }
    while let Some(Ok(_)) = peer.next().await {}
  })
  .await;
  let mut voice = voice(&url).await.ok().unwrap();
  let mut seen = Vec::new();
  while seen.len() < 50 {
    if let Ok(message) = tokio::time::timeout(std::time::Duration::ZERO, voice.recv()).await {
      seen.push(message.unwrap()["n"].as_u64().unwrap());
    }
  }
  assert_eq!(seen, (0..50).collect::<Vec<_>>());
}

#[tokio::test]
async fn dropping_a_session_closes_it() {
  let (url, server) = serve(|mut peer| async move {
    accept_voice(&mut peer).await;
    assert!(matches!(peer.next().await, Some(Ok(Message::Close(_)))));
  })
  .await;
  drop(voice(&url).await.ok().unwrap());
  server.await.unwrap();
}

#[tokio::test]
async fn a_silent_peer_is_given_up() {
  let (url, _server) = serve(|mut peer| async move {
    accept_voice(&mut peer).await;
    // Holds the socket without reading it, so no ping is answered.
    std::future::pending::<()>().await;
  })
  .await;
  let mut voice = voice(&url).await.ok().unwrap();
  tokio::time::pause();
  assert_eq!(voice.recv().await.unwrap_err(), "Muse stopped answering");
  assert!(voice.audio(&[0]).await.is_err());
}

#[tokio::test]
async fn other_closes_are_errors() {
  for (code, reason, expected) in [
    (1000, "private words", "Muse ended the session"),
    (1008, "private words", "Muse closed the connection (1008)"),
    (1008, "Invalid API key: secret-key", "Muse 401 Unauthorized"),
    (1011, "private words", "Muse had a server error (1011)"),
    (1013, "private words", "Muse 429 Too Many Requests"),
  ] {
    let (url, _server) = serve(move |mut peer| async move {
      accept_voice(&mut peer).await;
      close(&mut peer, code, reason).await;
    })
    .await;
    let mut voice = voice(&url).await.ok().unwrap();
    assert_eq!(voice.recv().await.unwrap_err(), expected);
  }
}

#[test]
fn damaged_audio_is_an_error() {
  for message in [json!({}), json!({"delta": "not base64!"}), json!({"delta": "AAAA"})] {
    assert!(decode_audio(&message).is_err(), "{message}");
  }
  assert_eq!(decode_audio(&json!({"delta": ""})).unwrap(), Vec::<i16>::new());
}
