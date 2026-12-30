//! The MCP transports: Streamable HTTP behind the bearer token, and stdio.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::response::IntoResponse as _;
use axum::routing::{any, get};
use noberro_agents::SESSION_HEADER;
use rmcp::ServiceExt;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::auth::request_token;
use crate::mcp::McpServer;

type Resolve = dyn Fn(&str) -> Option<McpServer> + Send + Sync;

/// The host's enabled profiles. Resolve credentials anew for every request, including on persistent connections.
#[derive(Clone)]
pub struct Endpoints(Arc<Resolve>);

impl Endpoints {
  /// The resolver runs on a blocking worker. Return no server for an unknown, revoked or disabled token.
  pub fn new(resolve: impl Fn(&str) -> Option<McpServer> + Send + Sync + 'static) -> Self {
    Self(Arc::new(resolve))
  }
}

/// Public health check and stateless, bearer-authenticated MCP routes. Host checks are off for LAN binds.
pub fn router(endpoints: Endpoints) -> Router {
  let config = StreamableHttpServerConfig::default()
    .with_legacy_session_mode(false)
    .with_json_response(true)
    .with_sse_keep_alive(None)
    .disable_allowed_hosts();
  let mcp = any(move |mut request: Request| async move {
    let Some(token) = request_token(&request).map(str::to_owned) else {
      return unauthorized();
    };
    let resolved = tokio::task::spawn_blocking(move || (endpoints.0)(&token)).await;
    let mut server = match resolved {
      Ok(Some(server)) => server,
      Ok(None) => return unauthorized(),
      Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    // Never forward a credential to the MCP handler, even in request metadata.
    request.headers_mut().remove(AUTHORIZATION);
    *request.uri_mut() = axum::http::Uri::from_static("/mcp");
    request.extensions_mut().clear();
    if request.headers().contains_key(SESSION_HEADER) {
      server = server.direct_only();
    }
    let service = StreamableHttpService::new(
      move || Ok(server.clone()),
      Arc::new(NeverSessionManager::default()),
      config,
    );
    service.handle(request).await.into_response()
  });
  Router::new()
    .route("/health", get(|| async { "ok" }))
    .route("/mcp", mcp.clone())
    .route("/mcp/{token}", mcp)
}

fn unauthorized() -> axum::response::Response {
  (
    StatusCode::UNAUTHORIZED,
    [(WWW_AUTHENTICATE, "Bearer")],
    "missing or invalid bearer token",
  )
    .into_response()
}

/// Serves `router` on `listener` until Ctrl+C.
pub async fn serve_http(listener: TcpListener, router: Router) -> io::Result<()> {
  axum::serve(listener, router)
    .with_graceful_shutdown(async {
      let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

/// Serves the latest tools on every request until the endpoint moves, turns off, or its owner exits.
/// `bind` is the requested address, before the OS assigns a port for a port-zero bind.
pub async fn serve_live(
  listener: TcpListener,
  bind: SocketAddr,
  mut updates: watch::Receiver<Option<(SocketAddr, Endpoints)>>,
) -> io::Result<()> {
  let current = updates.clone();
  let app = router(Endpoints::new(move |token| {
    // A closed watch retains its last value. Retire it even while accepted connections drain.
    current.has_changed().ok()?;
    let endpoints = current
      .borrow()
      .as_ref()
      .filter(|(address, _)| *address == bind)?
      .1
      .clone();
    let server = (endpoints.0)(token)?;
    current.has_changed().ok()?;
    current
      .borrow()
      .as_ref()
      .is_some_and(|(address, active)| *address == bind && Arc::ptr_eq(&active.0, &endpoints.0))
      .then_some(server)
  }));
  axum::serve(listener, app)
    .with_graceful_shutdown(async move {
      let _ = updates
        .wait_for(|state| state.as_ref().is_none_or(|(address, _)| *address != bind))
        .await;
    })
    .await
}

/// Serves `server` on stdin and stdout until the client closes them.
pub async fn serve_stdio(server: McpServer) -> io::Result<()> {
  server
    .serve(rmcp::transport::stdio())
    .await
    .map_err(io::Error::other)?
    .waiting()
    .await
    .map(|_| ())
    .map_err(io::Error::other)
}
