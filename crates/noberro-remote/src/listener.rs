//! The listener: TLS 1.3, ALPN `h2` only, a client certificate optional in the handshake, and the routes of the
//! contract. A device is recognized by its certificate's SHA-256, looked up among the paired devices on every
//! request.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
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
use noberro_session::{ButtonInfo, ProfileId, RouteInfo};
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use serde::{Deserialize, Serialize};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;

use crate::conversation::Conversation;
use crate::frame::{EndReason, Profile};
use crate::offer::{Offer, OfferTarget, computer_name, offer_hosts};
use crate::profiles::{ProfileChoice, ProfileError, ProfileState};
use crate::speed::{SpeedError, SpeedSetting};
use crate::store::{Platform, Store, TailcatGrant};
use crate::switch::AudioSwitch;
use crate::tailcat::{Rejection, Tailcat, TailcatStatus};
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
/// The largest profile or speed request.
const SETTING_BODY: usize = 1024;

const POST: &[Method] = &[Method::POST];
const HEAD_POST: &[Method] = &[Method::HEAD, Method::POST];
const PUT: &[Method] = &[Method::PUT];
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
  /// Also accept paired phones through the adjacent Tailcat helper. Off by default.
  pub tailcat: bool,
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
      tailcat: false,
      resume_window: RESUME_WINDOW,
    }
  }
}

/// Switch profiles without rebinding the listener or forgetting pairings.
#[derive(Clone)]
pub struct ActiveConversation(watch::Sender<Option<Route>>);

/// An assistant configured on the computer, with its live session when available.
pub struct Route(Result<Arc<Binding>, RouteInfo>);

/// Voice commands, the microphone and a pending resume belong to one generation of one profile.
pub struct Binding {
  pub info: watch::Sender<RouteInfo>,
  pub conversation: Arc<dyn Conversation>,
  pub switch: AudioSwitch,
  pub hub: Mutex<Hub>,
  // A late voice start must finish before retirement stops the session.
  pub starting: tokio::sync::Mutex<()>,
}

impl Route {
  /// The switch must be the one used by this conversation's audio opener.
  pub fn new(info: RouteInfo, conversation: Arc<dyn Conversation>, switch: AudioSwitch) -> Self {
    Self(Ok(Arc::new(Binding {
      info: watch::channel(info).0,
      conversation,
      switch,
      hub: Mutex::new(Hub::default()),
      starting: tokio::sync::Mutex::new(()),
    })))
  }

  /// The selected assistant has no usable session.
  pub const fn unavailable(info: RouteInfo) -> Self {
    Self(Err(info))
  }
}

impl ActiveConversation {
  /// `None` keeps the listener available for pairing without an assistant.
  pub fn new(route: Option<Route>) -> Self {
    Self(watch::channel(route).0)
  }

  /// Reusing the profile id and generation updates its name and buttons in place.
  /// A new generation retires the old session and its resume lease before another voice start.
  pub async fn select(&self, route: Option<Route>) {
    let previous = self.binding().ok();
    if let Some(old) = previous {
      if let Some(Route(Ok(next))) = &route {
        let info = next.info.borrow();
        let same = {
          let current = old.info.borrow();
          current.profile == info.profile && current.generation == info.generation
        };
        if same {
          old.info.send_if_modified(|current| {
            if current.name == info.name && current.buttons == info.buttons {
              return false;
            }
            current.clone_from(&info);
            true
          });
          return;
        }
      }
      crate::switch::lock(&old.hub).retire();
      let _start = old.starting.lock().await;
      if old.conversation.phase().is_active() {
        old.conversation.stop().await;
      }
      old.switch.detach();
    }
    self.0.send_replace(route);
  }

  pub(super) fn subscribe(&self) -> watch::Receiver<Option<Route>> {
    self.0.subscribe()
  }

  pub(super) fn binding(&self) -> Result<Arc<Binding>, EndReason> {
    let active = self.0.borrow();
    let route = active.as_ref().ok_or(EndReason::NoAssistant)?;
    let binding = route.0.as_ref().map_err(|_| EndReason::Unavailable)?.clone();
    drop(active);
    if crate::switch::lock(&binding.hub).retired {
      return Err(EndReason::ProfileChanged);
    }
    Ok(binding)
  }

  fn metadata(&self) -> Response<Body> {
    #[derive(Serialize)]
    struct Metadata<'a> {
      state: &'static str,
      profile: Option<Profile<'a>>,
      buttons: &'a [ButtonInfo],
    }

    let answer = |state, info: Option<&RouteInfo>| {
      json(
        StatusCode::OK,
        &Metadata {
          state,
          profile: info.map(Profile::from),
          buttons: match (state, info) {
            ("available", Some(info)) => &info.buttons,
            _ => &[],
          },
        },
      )
    };
    match self.0.borrow().as_ref().map(|route| &route.0) {
      None => answer("no_assistant", None),
      Some(Err(info)) => answer("unavailable", Some(info)),
      Some(Ok(binding)) => answer("available", Some(&binding.info.borrow())),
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
  pub active: ActiveConversation,
  pub speed: Arc<dyn SpeedSetting>,
  pub profiles: Arc<dyn ProfileChoice>,
  pub(crate) tailcat: Option<Weak<Tailcat>>,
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
  pub(crate) acceptor: TlsAcceptor,
  pub(crate) shared: Arc<Shared>,
  tailcat: Option<Arc<Tailcat>>,
}

impl Listener {
  /// Prepares the store's identity (the CA and the listener's certificate, made or renewed as needed) and binds.
  /// Serve a single profile with the speaking speed supplied by the host.
  pub async fn bind(
    store: Store,
    options: ListenerOptions,
    route: Route,
    speed: Arc<dyn SpeedSetting>,
    profiles: Arc<dyn ProfileChoice>,
  ) -> Result<Self, RemoteError> {
    Self::bind_active(store, options, ActiveConversation::new(Some(route)), speed, profiles).await
  }

  /// Bind once and follow profile changes through `active`.
  pub async fn bind_active(
    store: Store,
    options: ListenerOptions,
    active: ActiveConversation,
    speed: Arc<dyn SpeedSetting>,
    profiles: Arc<dyn ProfileChoice>,
  ) -> Result<Self, RemoteError> {
    let acceptor = tls(&store)?;
    let listen = |source| RemoteError::Listen {
      address: options.bind,
      source,
    };
    let tcp = TcpListener::bind(options.bind).await.map_err(listen)?;
    let local = tcp.local_addr().map_err(listen)?;
    let port = local.port();
    let tailcat = options.tailcat.then(|| Tailcat::start(store.clone(), local));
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
        active,
        speed,
        profiles,
        tailcat: tailcat.as_ref().map(Arc::downgrade),
        streams: AtomicU64::new(0),
      }),
      tailcat,
    })
  }

  /// Watches the optional connection separately from the direct listener.
  pub fn tailcat_status(&self) -> tokio::sync::watch::Receiver<TailcatStatus> {
    self.tailcat.as_ref().map_or_else(
      || tokio::sync::watch::channel(TailcatStatus::Off).1,
      |worker| worker.status.clone(),
    )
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
            connection(shared, acceptor, stream, peer, None).await;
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

/// Each connection through the temporary gateway may redeem only the offer that started it.
pub async fn pairing_connection(shared: Arc<Shared>, acceptor: TlsAcceptor, stream: TcpStream, offer_id: Arc<str>) {
  if let Ok(peer) = stream.peer_addr() {
    connection(shared, acceptor, stream, peer, Some(offer_id)).await;
  }
}

async fn connection(
  shared: Arc<Shared>,
  acceptor: TlsAcceptor,
  stream: TcpStream,
  peer: SocketAddr,
  offer_id: Option<Arc<str>>,
) {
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
    let offer_id = offer_id.clone();
    async move { Ok::<_, Infallible>(route(shared, fingerprint, request, offer_id.as_deref()).await) }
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

fn methods(path: &str, pairing_only: bool) -> Option<&'static [Method]> {
  if pairing_only {
    return (path == "/v1/pair").then_some(POST);
  }
  match path {
    "/v1/pair" => Some(HEAD_POST),
    "/v1/pairings" | "/v1/talk" => Some(POST),
    "/v1/device" => Some(DELETE),
    "/v1/tailcat" | "/v1/profile" => Some(PUT),
    "/v1/route" | "/v1/profiles" => Some(&[Method::GET]),
    "/v1/speed" => Some(GET_PUT),
    _ => None,
  }
}

async fn route(
  shared: Arc<Shared>,
  fingerprint: Option<[u8; 32]>,
  request: Request<Incoming>,
  offer_id: Option<&str>,
) -> Response<Body> {
  let method = request.method();
  let path = request.uri().path();
  let Some(allowed) = methods(path, offer_id.is_some()) else {
    return error(StatusCode::NOT_FOUND, "There is nothing here.");
  };
  if !allowed.contains(method) {
    let methods: Vec<&str> = allowed.iter().map(Method::as_str).collect();
    return error(
      StatusCode::METHOD_NOT_ALLOWED,
      &format!("Use {} here.", methods.join(" or ")),
    );
  }
  if path == "/v1/pair" {
    if method == Method::HEAD {
      return empty(StatusCode::NO_CONTENT);
    }
    return pair(&shared, request.into_body(), offer_id).await;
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
  match path {
    "/v1/pairings" => match shared.offer(&[]) {
      Ok(offer) => json(StatusCode::OK, &OfferResponse { uri: offer.uri }),
      Err(failure) => store_failure(&failure),
    },
    "/v1/tailcat" => enroll_tailcat(&shared, device.id, request.into_body()).await,
    "/v1/device" => match shared.store.unpair(&device.id) {
      Ok(()) => empty(StatusCode::NO_CONTENT),
      Err(failure) => store_failure(&failure),
    },
    "/v1/route" => shared.active.metadata(),
    "/v1/profiles" => profile_answer(shared.profiles.list().await),
    "/v1/profile" => choose_profile(&shared, request.into_body()).await,
    "/v1/speed" if method == Method::GET => {
      let result = match shared.active.binding() {
        Ok(route) => shared.speed.speed().await.and_then(|state| {
          if state.profile == route.info.borrow().profile {
            Ok(state)
          } else {
            Err(SpeedError::StaleRoute)
          }
        }),
        Err(reason) => Err(speed_failure(reason)),
      };
      speed_answer(result, "read")
    }
    "/v1/speed" => set_speed(&shared, request.into_body()).await,
    _ => talk::open(shared, device, request.into_body()),
  }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TailcatRequest {
  public_key: String,
}

#[derive(Serialize)]
struct TailcatResponse {
  address: String,
}

fn tailcat_key(encoded: &str) -> Option<[u8; 32]> {
  let mut key = [0; 32];
  let length = STANDARD.decode_slice(encoded, &mut key).ok()?;
  (length == key.len() && key != [0; 32]).then_some(key)
}

async fn enroll_tailcat(shared: &Shared, id: String, body: Incoming) -> Response<Body> {
  let key = Limited::new(body, 1024)
    .collect()
    .await
    .ok()
    .and_then(|body| serde_json::from_slice::<TailcatRequest>(&body.to_bytes()).ok())
    .and_then(|request| tailcat_key(&request.public_key));
  let Some(key) = key else {
    return error(
      StatusCode::BAD_REQUEST,
      "public_key must be a nonzero 32-byte key in standard base64.",
    );
  };
  let Some(worker) = &shared.tailcat else {
    return error(StatusCode::CONFLICT, "Tailcat is off on this computer.");
  };
  match Tailcat::enroll(worker, id, key).await {
    Ok(address) => json(StatusCode::OK, &TailcatResponse { address }),
    Err(Rejection::Conflict) => error(StatusCode::CONFLICT, "This device cannot use that Tailcat key."),
    Err(Rejection::Unpaired) => error(
      StatusCode::UNAUTHORIZED,
      "This device is not paired with this computer.",
    ),
    Err(Rejection::Unavailable) => error(
      StatusCode::SERVICE_UNAVAILABLE,
      "Tailcat is unavailable on this computer.",
    ),
  }
}

const fn speed_failure(reason: EndReason) -> SpeedError {
  match reason {
    EndReason::NoAssistant => SpeedError::NoAssistant,
    EndReason::ProfileChanged => SpeedError::StaleRoute,
    _ => SpeedError::Unavailable,
  }
}

async fn choose_profile(shared: &Shared, body: Incoming) -> Response<Body> {
  #[derive(Deserialize)]
  struct Choice {
    profile: ProfileId,
  }

  let Some(Choice { profile }) = setting_request::<Choice>(body)
    .await
    .filter(|choice| choice.profile.validate().is_ok())
  else {
    return error(StatusCode::BAD_REQUEST, "Send a valid profile id.");
  };
  profile_answer(shared.profiles.choose(profile).await)
}

fn profile_answer(result: Result<ProfileState, ProfileError>) -> Response<Body> {
  match result {
    Ok(state) => json(StatusCode::OK, &state),
    Err(reason @ ProfileError::UnknownProfile) => json(
      StatusCode::CONFLICT,
      &serde_json::json!({ "error": reason.to_string(), "code": "unknown_profile" }),
    ),
    Err(ProfileError::Failed(failure)) => {
      tracing::warn!(error = %failure, "a paired device's profile request failed on this computer");
      error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The computer could not access its assistant settings.",
      )
    }
  }
}

#[derive(Deserialize)]
struct SpeedRequest {
  profile: ProfileId,
  provider: String,
  speed: f64,
}

async fn setting_request<T: serde::de::DeserializeOwned>(body: Incoming) -> Option<T> {
  Limited::new(body, SETTING_BODY).collect().await.ok().and_then(|body| {
    let bytes = body.to_bytes();
    // Serde also accepts positional arrays for structs. This endpoint requires named fields.
    bytes
      .trim_ascii_start()
      .starts_with(b"{")
      .then(|| serde_json::from_slice(&bytes).ok())?
  })
}

async fn set_speed(shared: &Shared, body: Incoming) -> Response<Body> {
  let Some(request) = setting_request::<SpeedRequest>(body).await else {
    return error(StatusCode::BAD_REQUEST, "Send a profile, provider and numeric speed.");
  };
  match shared.active.binding() {
    Err(reason) => return speed_answer(Err(speed_failure(reason)), "save"),
    Ok(route) if route.info.borrow().profile != request.profile => {
      return speed_answer(Err(SpeedError::StaleRoute), "save");
    }
    Ok(_) => {}
  }
  let result = shared
    .speed
    .set_speed(request.profile, request.provider, Speed::new(request.speed))
    .await;
  speed_answer(result, "save")
}

/// The answer to `/v1/speed`: the speed in effect, or why it could not be had (`doing` is "read" or "save").
fn speed_answer(result: Result<crate::speed::SpeedState, SpeedError>, doing: &str) -> Response<Body> {
  match result {
    Ok(state) => json(
      StatusCode::OK,
      &SpeedResponse {
        profile: state.profile,
        provider: state.provider,
        speed: state.speed,
        presets: Speed::PRESETS,
        adjustable: state.adjustable,
      },
    ),
    Err(reason @ (SpeedError::StaleRoute | SpeedError::NoAssistant | SpeedError::Unavailable)) => {
      let code = match reason {
        SpeedError::StaleRoute => "stale_route",
        SpeedError::NoAssistant => "no_assistant",
        _ => "unavailable",
      };
      json(
        StatusCode::CONFLICT,
        &serde_json::json!({ "error": reason.to_string(), "code": code }),
      )
    }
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
  profile: ProfileId,
  provider: String,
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
  #[serde(default, deserialize_with = "provided_key")]
  tailcat_public_key: Option<String>,
}

// Only an absent key requests direct pairing. An explicit null must not silently spend an offer.
fn provided_key<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Option<String>, D::Error> {
  String::deserialize(value).map(Some)
}

#[derive(Serialize)]
struct PairResponse {
  device_id: String,
  certificate: String,
  ca: String,
  server: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  tailcat_address: Option<String>,
}

#[derive(Serialize)]
struct OfferResponse {
  uri: String,
}

#[derive(Serialize)]
struct ErrorResponse<'a> {
  error: &'a str,
}

async fn pair(shared: &Shared, body: Incoming, offer_id: Option<&str>) -> Response<Body> {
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
  let (grant, enrollment) = if let Some(encoded) = request.tailcat_public_key {
    let Some(key) = tailcat_key(&encoded) else {
      return error(
        StatusCode::BAD_REQUEST,
        "tailcat_public_key must be a nonzero 32-byte key in standard base64.",
      );
    };
    let Some(worker) = &shared.tailcat else {
      return error(StatusCode::CONFLICT, "Tailcat is off on this computer.");
    };
    let Some(address) = Tailcat::invitation(worker) else {
      return error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Tailcat is unavailable on this computer.",
      );
    };
    (Some(TailcatGrant { key, offer_id }), Some((worker, address)))
  } else if offer_id.is_some() {
    return error(
      StatusCode::BAD_REQUEST,
      "Pairing through Tailcat requires tailcat_public_key.",
    );
  } else {
    (None, None)
  };
  match shared
    .store
    .register(&request.token, &request.name, request.platform, &point, grant)
  {
    Ok(pairing) => {
      let tailcat_address = if let Some((worker, address)) = enrollment {
        Tailcat::refresh(worker).await;
        Some(address)
      } else {
        None
      };
      json(
        StatusCode::OK,
        &PairResponse {
          device_id: pairing.device.id,
          certificate: STANDARD.encode(&pairing.certificate),
          ca: STANDARD.encode(&pairing.ca),
          server: shared.name.clone(),
          tailcat_address,
        },
      )
    }
    Err(RemoteError::TailcatConflict) => error(StatusCode::CONFLICT, "This device cannot use that Tailcat key."),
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

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn bootstrap_allows_only_the_pairing_post_even_with_a_client_certificate() {
    assert_eq!(methods("/v1/pair", true), Some(POST));
    for path in [
      "/v1/pairings",
      "/v1/talk",
      "/v1/route",
      "/v1/profiles",
      "/v1/profile",
      "/v1/speed",
      "/v1/device",
      "/v1/tailcat",
    ] {
      assert!(methods(path, true).is_none());
    }
  }
}
