//! The MCP transports: Streamable HTTP behind the bearer token, and stdio.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::Request;
use axum::middleware::from_fn_with_state;
use axum::routing::{any, get};
use noberro_agents::SESSION_HEADER;
use rmcp::ServiceExt;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::auth::require_token;
use crate::mcp::McpServer;
use crate::token::TokenFile;

/// The HTTP routes: `/health` in the open, and the MCP endpoint at `/mcp` and `/mcp/{token}` behind the token.
///
/// The MCP endpoint is stateless and answers in plain JSON: a client needs no session id. Host checks are off
/// because a bound LAN address must work and the token, not the Host header, guards every MCP route.
pub fn router(server: McpServer, token: TokenFile) -> Router {
  let direct = server.direct_only();
  routes(token, move |hosted| {
    Ok(if hosted { direct.clone() } else { server.clone() })
  })
}

#[expect(
  clippy::literal_string_with_formatting_args,
  reason = "`{token}` is axum's path parameter syntax"
)]
fn routes(token: TokenFile, server: impl Fn(bool) -> io::Result<McpServer> + Clone + Send + Sync + 'static) -> Router {
  let config = StreamableHttpServerConfig::default()
    .with_legacy_session_mode(false)
    .with_json_response(true)
    .with_sse_keep_alive(None)
    .disable_allowed_hosts();
  let service = |hosted| {
    let server = server.clone();
    StreamableHttpService::new(
      move || server(hosted),
      Arc::new(NeverSessionManager::default()),
      config.clone(),
    )
  };
  let direct = service(true);
  let shared = service(false);
  // Provider-hosted connectors discover tools remotely. Strip only the conversation at every step,
  // including tools/call, even if the provider cached a tool list from another connection.
  let mcp = any(move |request: Request| async move {
    let service = if request.headers().contains_key(SESSION_HEADER) {
      direct
    } else {
      shared
    };
    service.handle(request).await
  });
  let protected = Router::new()
    .route("/mcp", mcp.clone())
    .route("/mcp/{token}", mcp)
    .layer(from_fn_with_state(Arc::new(token), require_token));
  Router::new().route("/health", get(|| async { "ok" })).merge(protected)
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
  token: TokenFile,
  bind: SocketAddr,
  mut updates: watch::Receiver<Option<(SocketAddr, McpServer)>>,
) -> io::Result<()> {
  let current = updates.clone();
  let app = routes(token, move |hosted| {
    // A closed watch still retains its last value. Don't serve it while connections drain.
    current.has_changed().map_err(io::Error::other)?;
    let server = current
      .borrow()
      .as_ref()
      .filter(|(address, _)| *address == bind)
      .map(|(_, server)| server.clone())
      .ok_or_else(|| io::Error::other("MCP endpoint stopped"))?;
    Ok(if hosted { server.direct_only() } else { server })
  });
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
