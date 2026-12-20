//! The MCP transports: Streamable HTTP behind the bearer token, and stdio.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::middleware::from_fn_with_state;
use axum::routing::get;
use rmcp::ServiceExt;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio::net::TcpListener;

use crate::auth::require_token;
use crate::mcp::McpServer;
use crate::token::TokenFile;

/// The HTTP routes: `/health` in the open, and the MCP endpoint at `/mcp` and `/mcp/{token}` behind the token.
///
/// The MCP endpoint is stateless and answers in plain JSON: a client needs no session id. Host checks are off
/// because a bound LAN address must work and the token, not the Host header, guards every MCP route.
#[expect(
  clippy::literal_string_with_formatting_args,
  reason = "`{token}` is axum's path parameter syntax"
)]
pub fn router(server: McpServer, token: TokenFile) -> Router {
  let config = StreamableHttpServerConfig::default()
    .with_legacy_session_mode(false)
    .with_json_response(true)
    .with_sse_keep_alive(None)
    .disable_allowed_hosts();
  let mcp = StreamableHttpService::new(
    move || Ok(server.clone()),
    Arc::new(NeverSessionManager::default()),
    config,
  );
  let protected = Router::new()
    .route_service("/mcp", mcp.clone())
    .route_service("/mcp/{token}", mcp)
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

/// Binds `address` and serves `router` on it until Ctrl+C.
pub async fn bind_and_serve(address: SocketAddr, router: Router) -> io::Result<()> {
  let listener = TcpListener::bind(address).await?;
  tracing::info!("listening on http://{}/mcp", listener.local_addr()?);
  serve_http(listener, router).await
}

/// Serves `server` on stdin and stdout until the client closes them.
pub async fn serve_stdio(server: McpServer) -> io::Result<()> {
  let running = server.serve(rmcp::transport::stdio()).await.map_err(io::Error::other)?;
  running.waiting().await.map_err(io::Error::other)?;
  Ok(())
}
