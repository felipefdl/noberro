//! A paired device for the tests: an HTTP/2 client over rustls that verifies the listener against the CA alone for
//! the name `noberro`, pairs with a key made here, and speaks `/v1/talk` frames.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use http::{Method, Request, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt as _, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::client::conn::http2::SendRequest;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rcgen::{KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;

pub type Body = BoxBody<Bytes, Infallible>;

/// A device's identity after pairing.
pub struct Paired {
  pub id: String,
  pub cert: Vec<u8>,
  pub key: Vec<u8>,
}

/// An HTTP/2 connection to the listener on 127.0.0.1.
pub async fn connect(port: u16, ca: &[u8], identity: Option<&Paired>) -> Result<SendRequest<Body>, String> {
  let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
  let mut roots = RootCertStore::empty();
  roots
    .add(CertificateDer::from(ca.to_vec()))
    .map_err(|error| error.to_string())?;
  let builder = rustls::ClientConfig::builder_with_provider(provider)
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|error| error.to_string())?
    .with_root_certificates(roots);
  let mut config = match identity {
    Some(paired) => builder
      .with_client_auth_cert(
        vec![CertificateDer::from(paired.cert.clone())],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(paired.key.clone())),
      )
      .map_err(|error| error.to_string())?,
    None => builder.with_no_client_auth(),
  };
  config.alpn_protocols = vec![b"h2".to_vec()];
  let tcp = TcpStream::connect(("127.0.0.1", port))
    .await
    .map_err(|error| error.to_string())?;
  let name = ServerName::try_from("noberro").map_err(|error| error.to_string())?;
  let tls = TlsConnector::from(Arc::new(config))
    .connect(name, tcp)
    .await
    .map_err(|error| error.to_string())?;
  let (send, connection) = hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
    .await
    .map_err(|error| error.to_string())?;
  tokio::spawn(connection);
  Ok(send)
}

/// Sends a JSON request (or none) and returns the status and the JSON answer (`Null` for an empty body).
pub async fn call(
  send: &mut SendRequest<Body>,
  method: Method,
  path: &str,
  body: Option<Value>,
) -> (StatusCode, Value) {
  let bytes = body.map_or_default(|body| Bytes::from(body.to_string()));
  call_raw(send, method, path, bytes).await
}

/// Sends `body` as it is and returns the status and the JSON answer (`Null` for an empty body).
pub async fn call_raw(send: &mut SendRequest<Body>, method: Method, path: &str, body: Bytes) -> (StatusCode, Value) {
  let request = Request::builder()
    .method(method)
    .uri(format!("https://noberro{path}"))
    .body(Full::new(body).boxed())
    .unwrap();
  let response = send.send_request(request).await.unwrap();
  let status = response.status();
  let bytes = response.into_body().collect().await.unwrap().to_bytes();
  let value = if bytes.is_empty() {
    Value::Null
  } else {
    serde_json::from_slice(&bytes).unwrap()
  };
  (status, value)
}

/// Pairs a new device with `token`; panics unless it succeeds.
pub async fn pair(port: u16, ca: &[u8], token: &str, name: &str) -> Paired {
  let (status, answer, paired) = try_pair(port, ca, token, name).await;
  assert_eq!(status, StatusCode::OK, "{answer}");
  paired.unwrap()
}

/// Tries to pair; the identity comes back when it worked.
pub async fn try_pair(port: u16, ca: &[u8], token: &str, name: &str) -> (StatusCode, Value, Option<Paired>) {
  let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
  let mut send = connect(port, ca, None).await.unwrap();
  let request = json!({
    "token": token,
    "name": name,
    "platform": "ios",
    "public_key": STANDARD.encode(key.public_key_raw()),
  });
  let (status, answer) = call(&mut send, Method::POST, "/v1/pair", Some(request)).await;
  if status != StatusCode::OK {
    return (status, answer, None);
  }
  let paired = Paired {
    id: answer["device_id"].as_str().unwrap().to_owned(),
    cert: STANDARD.decode(answer["certificate"].as_str().unwrap()).unwrap(),
    key: key.serialize_der(),
  };
  (status, answer, Some(paired))
}

/// The token of an offer URI.
pub fn token(uri: &str) -> String {
  uri
    .split('&')
    .find_map(|field| field.strip_prefix("t="))
    .unwrap()
    .to_owned()
}

/// A frame from the computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Got {
  /// Audio, by sample count.
  Audio(usize),
  Message(Value),
}

impl Got {
  pub fn kind(&self) -> Option<&str> {
    match self {
      Self::Message(message) => message["type"].as_str(),
      Self::Audio(_) => None,
    }
  }
}

/// An open `/v1/talk` stream.
pub struct Talk {
  frames: Option<mpsc::UnboundedSender<Bytes>>,
  body: Incoming,
  buffer: Vec<u8>,
  /// The microphone's encoder and the voice's decoder: one each per stream, as the contract says.
  encoder: opus::Encoder,
  decoder: opus::Decoder,
  /// Every sample of the voice decoded so far.
  pub heard: Vec<i16>,
}

impl Talk {
  /// Opens the stream; the status when it is refused.
  pub async fn open(send: &mut SendRequest<Body>) -> Result<Self, StatusCode> {
    let (frames, receiver) = mpsc::unbounded_channel::<Bytes>();
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
      let bytes = receiver.recv().await?;
      Some((Ok::<_, Infallible>(Frame::data(bytes)), receiver))
    });
    let request = Request::builder()
      .method(Method::POST)
      .uri("https://noberro/v1/talk")
      .body(StreamBody::new(stream).boxed())
      .unwrap();
    let response = send.send_request(request).await.unwrap();
    if response.status() != StatusCode::OK {
      return Err(response.status());
    }
    Ok(Self {
      frames: Some(frames),
      body: response.into_body(),
      buffer: Vec::new(),
      encoder: opus::Encoder::new(24_000, opus::Channels::Mono, opus::Application::Voip).unwrap(),
      decoder: opus::Decoder::new(24_000, opus::Channels::Mono).unwrap(),
      heard: Vec::new(),
    })
  }

  fn frame(&self, kind: u8, payload: &[u8]) {
    let mut frame = vec![kind];
    frame.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(payload);
    self.raw(&frame);
  }

  /// Sends bytes as they are.
  pub fn raw(&self, bytes: &[u8]) {
    if let Some(frames) = &self.frames {
      let _ = frames.send(Bytes::copy_from_slice(bytes));
    }
  }

  pub fn send(&self, message: &Value) {
    self.frame(2, message.to_string().as_bytes());
  }

  pub fn hello(&self, start: &str) {
    let mut message =
      json!({ "type": "hello", "protocol": noberro_remote::PROTOCOL, "start": start, "surface": "iphone" });
    if start == "button" {
      message["button"] = json!("summary");
    }
    self.send(&message);
  }

  /// `samples` of microphone audio, in 20 ms frames.
  pub fn microphone(&mut self, samples: usize, value: i16) {
    let pcm = [value; 480];
    for _ in 0..samples / 480 {
      let packet = self.encoder.encode_vec(&pcm, 1_500).unwrap();
      self.frame(1, &packet);
    }
  }

  /// One audio frame carrying `packet` as it is, decodable or not.
  pub fn packet(&self, packet: &[u8]) {
    self.frame(1, packet);
  }

  /// Ends the request body without `end`: the stream drops.
  pub fn drop_stream(&mut self) {
    self.frames = None;
  }

  /// The next frame other than `ping`, within 5 s; `None` when the stream ended.
  pub async fn next(&mut self) -> Option<Got> {
    loop {
      if let Some(got) = self.parse() {
        if got.kind() == Some("ping") {
          continue;
        }
        return Some(got);
      }
      let frame = tokio::time::timeout(Duration::from_secs(5), self.body.frame())
        .await
        .expect("a frame within 5 s");
      match frame {
        Some(Ok(frame)) => {
          if let Ok(data) = frame.into_data() {
            self.buffer.extend_from_slice(&data);
          }
        }
        Some(Err(_)) | None => return None,
      }
    }
  }

  /// Frames until one of type `kind`, which it returns.
  pub async fn until(&mut self, kind: &str) -> Value {
    loop {
      match self.next().await {
        Some(Got::Message(message)) if message["type"] == kind => return message,
        Some(_) => {}
        None => panic!("the stream ended before {kind}"),
      }
    }
  }

  /// Every frame until the stream ends.
  pub async fn rest(&mut self) -> Vec<Got> {
    let mut got = Vec::new();
    while let Some(frame) = self.next().await {
      got.push(frame);
    }
    got
  }

  fn parse(&mut self) -> Option<Got> {
    let header = self.buffer.get(..5)?;
    let length = usize::try_from(u32::from_be_bytes([header[1], header[2], header[3], header[4]])).unwrap();
    let kind = header[0];
    if self.buffer.len() < 5 + length {
      return None;
    }
    let payload: Vec<u8> = self.buffer.drain(..5 + length).skip(5).collect();
    Some(if kind == 1 {
      let mut pcm = [0_i16; 5_760];
      let count = self.decoder.decode(&payload, &mut pcm, false).unwrap();
      self.heard.extend_from_slice(&pcm[..count]);
      Got::Audio(count)
    } else {
      Got::Message(serde_json::from_slice(&payload).unwrap())
    })
  }
}
