//! The Muse Voice socket, `/v1/voice/realtime`: every event is JSON in an envelope, and audio is base64 inside it.
//!
//! It takes the key in the first frame, not in a header. Nothing the server writes in prose goes into an error or a
//! log, since it can quote what was sent: errors carry only its codes and field names.
//!
//! Sources: <https://dev.meta.ai/docs/muse-realtime-voice> and <https://dev.meta.ai/docs/api-reference/voice/realtime>.

#[cfg(test)]
mod tests;

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::time::{Instant, Interval, MissedTickBehavior};
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::audio::Pcm;

pub(super) const VOICE_URL: &str = "wss://api.meta.ai/v1/voice/realtime";
/// Largest message accepted from the socket.
const MAX_MESSAGE: usize = 16 << 20;
/// The whole opening: TCP, TLS, the upgrade, the first frame, and the server's answer to it.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// A server that sent nothing for this long is pinged, and is gone after as long again without a frame. It may have
/// no events for minutes, so only a missing pong tells a dead connection from a quiet one.
const QUIET: Duration = Duration::from_secs(20);
/// How long a connection being let go has to say goodbye.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

const UNAUTHORIZED: &str = "Muse 401 Unauthorized";
const RATE_LIMITED: &str = "Muse 429 Too Many Requests";
const CLOSED: &str = "the Muse connection is closed";

/// A native voice session.
pub(super) struct Voice {
  socket: Socket,
  events: u64,
}

pub(super) enum VoiceEvent {
  Message(Value),
  Rejected(String),
}

impl Voice {
  /// Opens a session and returns once the server reports it created; that report is not returned by [`Self::recv`].
  ///
  /// The server replaces an unknown voice with its default, which is an error here.
  pub(super) async fn connect(key: &str, model: &str, session: Value) -> Result<Self, String> {
    Self::connect_at(VOICE_URL, key, model, session).await
  }

  pub(super) async fn connect_at(url: &str, key: &str, model: &str, session: Value) -> Result<Self, String> {
    let wanted = voice_of(&session).map(str::to_owned);
    let hello = Value::from_iter([
      ("model", Value::from(model)),
      ("authorization", json!({ "access_token": key })),
      ("session", session),
    ]);
    let (voice, created) = within(async {
      let mut voice = Self {
        socket: Socket::open(url, &hello).await?,
        events: 0,
      };
      loop {
        let message = voice.recv().await?;
        if kind(&message) == "session.created" {
          return Ok((voice, message));
        }
      }
    })
    .await?;
    if let (Some(wanted), Some(given)) = (wanted, created.get("session").and_then(voice_of))
      && wanted != given
    {
      return Err(format!("Muse has no voice named {wanted}"));
    }
    Ok(voice)
  }

  /// Sends the event `kind` with `fields`, a JSON object.
  pub(super) async fn send(&mut self, kind: &str, fields: Value) -> Result<(), String> {
    let Value::Object(mut message) = fields else {
      return Err(format!("the fields of {kind} are not an object"));
    };
    message.insert("type".to_owned(), Value::from(kind));
    self.events += 1;
    let event = Value::from_iter([
      ("event_id", Value::from(format!("evt_{}", self.events))),
      ("type", Value::from(kind)),
      ("message", Value::Object(message)),
    ]);
    self.socket.write(Message::text(event.to_string())).await
  }

  /// Sends microphone audio.
  pub(super) async fn audio(&mut self, pcm: &[i16]) -> Result<(), String> {
    if pcm.is_empty() {
      return Ok(());
    }
    let audio = STANDARD.encode(bytes_from_pcm(pcm));
    let fields = Value::from_iter([("audio", audio)]);
    self.send("input_audio_buffer.append", fields).await
  }

  /// The next event, out of its envelope. Safe to cancel: no event is lost.
  ///
  /// An event the server rejected is an `Err` too, and leaves the session open.
  pub(super) async fn recv(&mut self) -> Result<Value, String> {
    match self.event().await? {
      VoiceEvent::Message(message) => Ok(message),
      VoiceEvent::Rejected(error) => Err(error),
    }
  }

  /// A rejected item need not end an established session. A failed handshake, a quota
  /// failure or a lost transport cannot be recovered on this socket.
  pub(super) async fn event(&mut self) -> Result<VoiceEvent, String> {
    loop {
      let Some(message) = open_envelope(self.socket.read().await?) else {
        continue;
      };
      if kind(&message) != "error" {
        return Ok(VoiceEvent::Message(message));
      }
      let field = |name| {
        message
          .get("error")
          .and_then(|error| text(error, name))
          .unwrap_or_default()
      };
      let error = refusal(field("type"), field("code"), field("param"));
      return match error.as_str() {
        UNAUTHORIZED | RATE_LIMITED => Err(error),
        _ => Ok(VoiceEvent::Rejected(error)),
      };
    }
  }
}

/// The samples of a `response.output_audio.delta` message.
pub(super) fn decode_audio(message: &Value) -> Result<Pcm, String> {
  let delta = text(message, "delta").ok_or("Muse sent an audio event without audio")?;
  let bytes = STANDARD
    .decode(delta)
    .map_err(|_| "Muse sent audio that is not base64")?;
  let (samples, rest) = bytes.as_chunks::<2>();
  if !rest.is_empty() {
    return Err("Muse sent audio that ends inside a sample".to_owned());
  }
  Ok(samples.iter().map(|sample| i16::from_le_bytes(*sample)).collect())
}

/// One WebSocket that carries JSON text frames from the server.
struct Socket {
  /// `None` once the connection has ended.
  stream: Option<WebSocketStream<MaybeTlsStream<TcpStream>>>,
  check: Interval,
  /// Nothing came since the last check.
  quiet: bool,
}

impl Socket {
  /// Connects and sends the first frame.
  async fn open(url: &str, hello: &Value) -> Result<Self, String> {
    let config = WebSocketConfig::default()
      .max_message_size(Some(MAX_MESSAGE))
      .max_frame_size(Some(MAX_MESSAGE));
    let (stream, _) = tokio_tungstenite::connect_async_with_config(url, Some(config), false)
      .await
      .map_err(|error| crate::provider::connect_error("Muse", &error))?;
    let mut check = tokio::time::interval_at(Instant::now() + QUIET, QUIET);
    check.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut socket = Self {
      stream: Some(stream),
      check,
      quiet: false,
    };
    socket.write(Message::text(hello.to_string())).await?;
    Ok(socket)
  }

  async fn write(&mut self, message: Message) -> Result<(), String> {
    let Some(stream) = self.stream.as_mut() else {
      return Err(CLOSED.to_owned());
    };
    let failure = match tokio::time::timeout(SEND_TIMEOUT, stream.send(message)).await {
      Ok(Ok(())) => return Ok(()),
      Ok(Err(error)) => lost(&error),
      Err(_) => "Muse stopped taking data".to_owned(),
    };
    self.shut();
    Err(failure)
  }

  /// The next JSON object. Nothing is awaited between taking a frame and returning it, so a cancelled read loses
  /// none.
  async fn read(&mut self) -> Result<Value, String> {
    loop {
      let Some(stream) = self.stream.as_mut() else {
        return Err(CLOSED.to_owned());
      };
      // Frames first: after a pause in reading, what already arrived counts before the check does.
      let frame = tokio::select! {
        biased;
        frame = stream.next() => frame,
        _ = self.check.tick() => {
          self.check_peer().await?;
          continue;
        }
      };
      if let Some(event) = self.take(frame)? {
        return Ok(event);
      }
    }
  }

  /// The event in a frame, or `None` for a frame that carries none.
  fn take(&mut self, frame: Option<Result<Message, tungstenite::Error>>) -> Result<Option<Value>, String> {
    self.quiet = false;
    let failure = match frame {
      Some(Ok(Message::Text(json))) => {
        return Ok(match serde_json::from_str::<Value>(&json) {
          Ok(event) if event.is_object() => Some(event),
          _ => {
            tracing::warn!(bytes = json.len(), "Muse sent a frame that is not a JSON object");
            None
          }
        });
      }
      // The library answers pings itself, and the server sends no binary frames.
      Some(Ok(Message::Binary(_) | Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {
        return Ok(None);
      }
      Some(Ok(Message::Close(close))) => close_reason(close.as_ref()),
      Some(Err(error)) => lost(&error),
      None => "Muse dropped the connection".to_owned(),
    };
    self.shut();
    Err(failure)
  }

  async fn check_peer(&mut self) -> Result<(), String> {
    if self.quiet {
      self.shut();
      return Err("Muse stopped answering".to_owned());
    }
    self.quiet = true;
    self.write(Message::Ping(tungstenite::Bytes::new())).await
  }

  /// Lets the connection go. The close frame goes out in the background, since a session is billed until it ends.
  fn shut(&mut self) {
    let Some(mut stream) = self.stream.take() else {
      return;
    };
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
      return;
    };
    runtime.spawn(async move {
      let goodbye = async {
        if stream.close(None).await.is_ok() {
          // Closing with unread data resets the connection, which can overtake the close frame.
          while let Some(Ok(_)) = stream.next().await {}
        }
      };
      let _ = tokio::time::timeout(CLOSE_TIMEOUT, goodbye).await;
    });
  }
}

impl Drop for Socket {
  fn drop(&mut self) {
    self.shut();
  }
}

async fn within<T: Send>(open: impl Future<Output = Result<T, String>> + Send) -> Result<T, String> {
  tokio::time::timeout(CONNECT_TIMEOUT, open)
    .await
    .unwrap_or_else(|_| Err("Muse did not answer in time".to_owned()))
}

/// The event inside the envelope, always with its type; `None` for an envelope that names none.
fn open_envelope(mut event: Value) -> Option<Value> {
  let mut message = match event.get_mut("message").map(Value::take) {
    Some(Value::Object(message)) => message,
    _ => serde_json::Map::new(),
  };
  if !message.get("type").is_some_and(Value::is_string) {
    message.insert("type".to_owned(), Value::from(text(&event, "type")?));
  }
  Some(Value::Object(message))
}

fn text<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
  value.get(name).and_then(Value::as_str)
}

fn kind(message: &Value) -> &str {
  text(message, "type").unwrap_or_default()
}

fn voice_of(session: &Value) -> Option<&str> {
  session.pointer("/audio/output/voice").and_then(Value::as_str)
}

fn bytes_from_pcm(pcm: &[i16]) -> Vec<u8> {
  pcm.iter().flat_map(|sample| sample.to_le_bytes()).collect()
}

/// An `error` event in words that quote nothing but the server's own identifiers.
fn refusal(kind: &str, code: &str, param: &str) -> String {
  if kind == "authentication_error" || code == "invalid_api_key" || param.starts_with("authorization") {
    return UNAUTHORIZED.to_owned();
  }
  if kind == "rate_limit_error" || code == "rate_limit_exceeded" {
    return RATE_LIMITED.to_owned();
  }
  let named: Vec<&str> = [kind, code, param]
    .into_iter()
    .filter(|name| is_identifier(name))
    .collect();
  if named.is_empty() {
    return "Muse reported an error".to_owned();
  }
  format!("Muse reported an error ({})", named.join(", "))
}

fn is_identifier(name: &str) -> bool {
  (1..=64).contains(&name.len())
    && name
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || b"_.-[]".contains(&byte))
}

/// Whether prose from the server is about the key: a close may carry no code for it.
fn is_about_the_key(prose: &str) -> bool {
  let prose = prose.to_lowercase();
  ["api key", "access token", "accesstoken", "unauthorized", "authenticat"]
    .iter()
    .any(|words| prose.contains(words))
}

fn close_reason(close: Option<&CloseFrame>) -> String {
  let Some(close) = close else {
    return "Muse closed the connection".to_owned();
  };
  if is_about_the_key(&close.reason) {
    return UNAUTHORIZED.to_owned();
  }
  match u16::from(close.code) {
    1000 => "Muse ended the session".to_owned(),
    1011 => "Muse had a server error (1011)".to_owned(),
    1013 => RATE_LIMITED.to_owned(),
    code => format!("Muse closed the connection ({code})"),
  }
}

fn lost(error: &tungstenite::Error) -> String {
  format!("the Muse connection was lost: {error}")
}
