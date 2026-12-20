//! The listener: TLS 1.3, ALPN `h2` only, a client certificate optional in the handshake, and the routes of the
//! contract. A device is recognized by its certificate's SHA-256, looked up among the paired devices on every
//! request.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use http::{Method, Request, Response, StatusCode, header};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Incoming;
use hyper::server::conn::http2;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use noberro_session::config::Speed;
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use serde::{Deserialize, Serialize};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use crate::conversation::Conversation;
use crate::offer::{Offer, OfferTarget, computer_name, offer_hosts};
use crate::speed::{SpeedError, SpeedSetting};
use crate::store::{Platform, Store};
use crate::switch::AudioSwitch;
use crate::talk::{self, Hub};
use crate::{RemoteError, pki};

/// How long a dropped stream's conversation waits for `resume`.
pub const RESUME_WINDOW: Duration = Duration::from_secs(20);
/// How long a connection may take for its TLS handshake.
const HANDSHAKE_WAIT: Duration = Duration::from_secs(10);
/// HTTP/2 pings find a connection that went away without closing (a phone that left the network).
const KEEP_ALIVE: Duration = Duration::from_secs(5);
const KEEP_ALIVE_TIMEOUT: Duration = Duration::from_secs(10);
/// The largest pairing request.
const PAIR_BODY: usize = 16 * 1024;
/// The largest speed request.
const SPEED_BODY: usize = 1024;

const POST: &[Method] = &[Method::POST];
const DELETE: &[Method] = &[Method::DELETE];
const GET_PUT: &[Method] = &[Method::GET, Method::PUT];

/// A response body.
pub type Body = BoxBody<Bytes, Infallible>;

/// How to run the listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenerOptions {
  /// Address and port to listen on; port 0 picks a free one.
  pub bind: SocketAddr,
  /// The computer's name devices show.
  pub name: String,
  /// Addresses or names offers list before the ones found on this computer (`[remote] hosts`).
  pub hosts: Vec<String>,
  /// How long a dropped stream's conversation waits for `resume`: [`RESUME_WINDOW`], by the contract.
  pub resume_window: Duration,
}

impl ListenerOptions {
  /// Listens on `bind` under this computer's name, with no extra hosts.
  pub fn new(bind: SocketAddr) -> Self {
    Self {
      bind,
      name: computer_name(),
      hosts: Vec::new(),
      resume_window: RESUME_WINDOW,
    }
  }
}

/// What every connection shares.
pub struct Shared {
  pub store: Store,
  pub name: String,
  pub port: u16,
  /// The address bound: offers name only addresses the listener answers on.
  pub bind: std::net::IpAddr,
  pub hosts: Vec<String>,
  pub resume_window: Duration,
  pub conversation: Arc<dyn Conversation>,
  pub speed: Arc<dyn SpeedSetting>,
  pub switch: AudioSwitch,
  pub hub: Mutex<Hub>,
  streams: AtomicU64,
}

impl Shared {
  /// A pairing offer for this listener, naming `extra` hosts first.
  pub fn offer(&self, extra: &[String]) -> Result<Offer, RemoteError> {
    let wanted: Vec<String> = extra.iter().chain(&self.hosts).cloned().collect();
    self.store.create_offer(&OfferTarget {
      name: self.name.clone(),
      port: self.port,
      hosts: offer_hosts(self.bind, &wanted),
    })
  }

  pub fn next_stream(&self) -> u64 {
    self.streams.fetch_add(1, Ordering::Relaxed) + 1
  }
}

/// The listener paired devices talk to. Cheap to clone: a clone serves while another makes offers.
#[derive(Clone)]
pub struct Listener {
  tcp: Arc<TcpListener>,
  acceptor: TlsAcceptor,
  shared: Arc<Shared>,
}

impl Listener {
  /// Prepares the store's identity (the CA and the listener's certificate, made or renewed as needed) and binds.
  /// The conversation is driven through `conversation`, whose audio must come from `switch`'s opener; devices read
  /// and change the speaking speed through `speed`.
  pub async fn bind(
    store: Store,
    options: ListenerOptions,
    conversation: Arc<dyn Conversation>,
    speed: Arc<dyn SpeedSetting>,
    switch: AudioSwitch,
  ) -> Result<Self, RemoteError> {
    let acceptor = tls(&store)?;
    let listen = |source| RemoteError::Listen {
      address: options.bind,
      source,
    };
    let tcp = TcpListener::bind(options.bind).await.map_err(listen)?;
    let local = tcp.local_addr().map_err(listen)?;
    let port = local.port();
    Ok(Self {
      tcp: Arc::new(tcp),
      acceptor,
      shared: Arc::new(Shared {
        store,
        name: options.name,
        port,
        bind: local.ip(),
        hosts: options.hosts,
        resume_window: options.resume_window,
        conversation,
        speed,
        switch,
        hub: Mutex::new(Hub::default()),
        streams: AtomicU64::new(0),
      }),
    })
  }

  /// Where it listens.
  pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
    self.tcp.local_addr()
  }

  /// A pairing offer pointing at this listener: its port and name, `extra` hosts, then `[remote] hosts`, then the
  /// address it is bound to, or, bound to every interface, the addresses found on this computer.
  pub fn offer(&self, extra: &[String]) -> Result<Offer, RemoteError> {
    self.shared.offer(extra)
  }

  /// Serves until the task is dropped; it never returns.
  pub async fn serve(self) {
    tracing::info!(port = self.shared.port, "listening for paired devices");
    loop {
      match self.tcp.accept().await {
        Ok((stream, peer)) => {
          let shared = self.shared.clone();
          let acceptor = self.acceptor.clone();
          tokio::spawn(async move {
            connection(shared, acceptor, stream, peer).await;
          });
        }
        Err(error) => {
          // Out of file descriptors and the like: wait a moment rather than spin.
          tracing::warn!(%error, "accepting a connection failed");
          tokio::time::sleep(Duration::from_millis(100)).await;
        }
      }
    }
  }
}

/// The TLS setup: this listener's certificate (with the CA, which a pairing device looks for in the chain), TLS 1.3
/// only, ALPN `h2` only, and the CA as the only root for client certificates, which are optional.
fn tls(store: &Store) -> Result<TlsAcceptor, RemoteError> {
  let identity = store.identity()?;
  let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
  let mut roots = RootCertStore::empty();
  roots.add(CertificateDer::from(identity.ca_cert.clone()))?;
  let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
    .allow_unauthenticated()
    .build()
    .map_err(|error| RemoteError::Crypto(error.to_string()))?;
  let (cert, key) = pki::rustls_identity(&identity.cert, &identity.key);
  let mut config = rustls::ServerConfig::builder_with_provider(provider)
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_client_cert_verifier(verifier)
    .with_single_cert(
      vec![cert, CertificateDer::from(identity.ca_cert)],
      PrivateKeyDer::Pkcs8(key),
    )?;
  config.alpn_protocols = vec![b"h2".to_vec()];
  Ok(TlsAcceptor::from(Arc::new(config)))
}

async fn connection(shared: Arc<Shared>, acceptor: TlsAcceptor, stream: TcpStream, peer: SocketAddr) {
  let tls = match tokio::time::timeout(HANDSHAKE_WAIT, acceptor.accept(stream)).await {
    Ok(Ok(tls)) => tls,
    Ok(Err(error)) => {
      tracing::debug!(%peer, %error, "TLS handshake failed");
      return;
    }
    Err(_) => {
      tracing::debug!(%peer, "TLS handshake timed out");
      return;
    }
  };
  let fingerprint = tls
    .get_ref()
    .1
    .peer_certificates()
    .and_then(<[CertificateDer<'_>]>::first)
    .map(|cert| pki::fingerprint(cert));
  let service = service_fn(move |request| {
    let shared = shared.clone();
    async move { Ok::<_, Infallible>(route(shared, fingerprint, request).await) }
  });
  let mut builder = http2::Builder::new(TokioExecutor::new());
  builder
    .timer(TokioTimer::new())
    .keep_alive_interval(KEEP_ALIVE)
    .keep_alive_timeout(KEEP_ALIVE_TIMEOUT);
  if let Err(error) = builder.serve_connection(TokioIo::new(tls), service).await {
    tracing::debug!(%peer, %error, "connection ended");
  }
}

async fn route(shared: Arc<Shared>, fingerprint: Option<[u8; 32]>, request: Request<Incoming>) -> Response<Body> {
  let method = request.method().clone();
  let path = request.uri().path().to_owned();
  let allowed = match path.as_str() {
    "/v1/pair" | "/v1/pairings" | "/v1/talk" => POST,
    "/v1/device" => DELETE,
    "/v1/speed" => GET_PUT,
    _ => return error(StatusCode::NOT_FOUND, "There is nothing here."),
  };
  if !allowed.contains(&method) {
    let methods: Vec<&str> = allowed.iter().map(Method::as_str).collect();
    return error(
      StatusCode::METHOD_NOT_ALLOWED,
      &format!("Use {} here.", methods.join(" or ")),
    );
  }
  if path == "/v1/pair" {
    return pair(&shared, request.into_body()).await;
  }
  let device = match fingerprint.map(|fingerprint| shared.store.device_by_fingerprint(&fingerprint)) {
    Some(Ok(Some(device))) => device,
    Some(Err(failure)) => return store_failure(&failure),
    Some(Ok(None)) | None => {
      return error(
        StatusCode::UNAUTHORIZED,
        "This device is not paired with this computer.",
      );
    }
  };
  match path.as_str() {
    "/v1/pairings" => match shared.offer(&[]) {
      Ok(offer) => json(StatusCode::OK, &OfferResponse { uri: offer.uri }),
      Err(failure) => store_failure(&failure),
    },
    "/v1/device" => match shared.store.remove_device(&device.id) {
      Ok(_) => empty(StatusCode::NO_CONTENT),
      Err(failure) => store_failure(&failure),
    },
    "/v1/speed" if method == Method::GET => speed_answer(shared.speed.speed().await, "read"),
    "/v1/speed" => set_speed(&shared, request.into_body()).await,
    _ => talk::open(shared, device, request.into_body()),
  }
}

/// `PUT /v1/speed`: the body is an object with a numeric `speed`, clamped to the computer's range.
async fn set_speed(shared: &Shared, body: Incoming) -> Response<Body> {
  let speed = Limited::new(body, SPEED_BODY)
    .collect()
    .await
    .ok()
    .and_then(|body| serde_json::from_slice::<serde_json::Value>(&body.to_bytes()).ok())
    .and_then(|request| request.as_object()?.get("speed")?.as_f64());
  let Some(speed) = speed else {
    return error(
      StatusCode::BAD_REQUEST,
      "A speed request is an object with a numeric speed, such as {\"speed\": 1.25}.",
    );
  };
  speed_answer(shared.speed.set_speed(Speed::new(speed)).await, "save")
}

/// The answer to `/v1/speed`: the speed in effect, or why it could not be had (`doing` is "read" or "save").
fn speed_answer(result: Result<crate::speed::SpeedState, SpeedError>, doing: &str) -> Response<Body> {
  match result {
    Ok(state) => json(
      StatusCode::OK,
      &SpeedResponse {
        speed: state.speed,
        presets: Speed::PRESETS,
        adjustable: state.adjustable,
      },
    ),
    Err(SpeedError::NotAdjustable) => error(
      StatusCode::CONFLICT,
      "The voice this computer uses cannot change its speed.",
    ),
    Err(SpeedError::Failed(failure)) => {
      tracing::warn!(error = %failure, "a paired device's speaking speed request failed on this computer");
      error(
        StatusCode::INTERNAL_SERVER_ERROR,
        &format!("The computer could not {doing} its speaking speed."),
      )
    }
  }
}

#[derive(Serialize)]
struct SpeedResponse {
  speed: Speed,
  presets: [Speed; 4],
  adjustable: bool,
}

#[derive(Deserialize)]
struct PairRequest {
  token: String,
  name: String,
  platform: Platform,
  public_key: String,
}

#[derive(Serialize)]
struct PairResponse {
  device_id: String,
  certificate: String,
  ca: String,
  server: String,
}

#[derive(Serialize)]
struct OfferResponse {
  uri: String,
}

#[derive(Serialize)]
struct ErrorResponse<'a> {
  error: &'a str,
}

async fn pair(shared: &Shared, body: Incoming) -> Response<Body> {
  let Ok(body) = Limited::new(body, PAIR_BODY).collect().await else {
    return error(
      StatusCode::BAD_REQUEST,
      "The pairing request is too large or was cut off.",
    );
  };
  let request: PairRequest = match serde_json::from_slice(&body.to_bytes()) {
    Ok(request) => request,
    Err(_) => {
      return error(
        StatusCode::BAD_REQUEST,
        "A pairing request has token, name, platform (ios or watchos), and public_key.",
      );
    }
  };
  let Ok(point) = STANDARD.decode(request.public_key.trim()) else {
    return error(StatusCode::BAD_REQUEST, "public_key must be standard base64.");
  };
  match shared
    .store
    .pair(&request.token, &request.name, request.platform, &point)
  {
    Ok(pairing) => json(
      StatusCode::OK,
      &PairResponse {
        device_id: pairing.device.id.clone(),
        certificate: STANDARD.encode(&pairing.certificate),
        ca: STANDARD.encode(&pairing.ca),
        server: shared.name.clone(),
      },
    ),
    Err(RemoteError::Forbidden(message)) => error(StatusCode::FORBIDDEN, &message),
    Err(RemoteError::Malformed(message)) => error(StatusCode::BAD_REQUEST, &message),
    Err(failure) => store_failure(&failure),
  }
}

/// A failure of this computer: logged here, told to the device without local detail.
fn store_failure(failure: &RemoteError) -> Response<Body> {
  tracing::warn!(error = %failure, "a paired-device request failed on this computer");
  error(
    StatusCode::INTERNAL_SERVER_ERROR,
    "The computer could not read or write its pairing data.",
  )
}

pub fn json(status: StatusCode, body: &impl Serialize) -> Response<Body> {
  let bytes = serde_json::to_vec(body).unwrap_or_default();
  let mut response = Response::new(Full::new(Bytes::from(bytes)).boxed());
  *response.status_mut() = status;
  response
    .headers_mut()
    .insert(header::CONTENT_TYPE, http::HeaderValue::from_static("application/json"));
  response
}

fn error(status: StatusCode, message: &str) -> Response<Body> {
  json(status, &ErrorResponse { error: message })
}

fn empty(status: StatusCode) -> Response<Body> {
  let mut response = Response::new(Full::new(Bytes::new()).boxed());
  *response.status_mut() = status;
  response
}
