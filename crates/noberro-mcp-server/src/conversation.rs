//! Standalone MCP transports join the conversation on this computer. Only the app or `talk` owns its history.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use noberro_agents::ASK_NOBERRO;
use rmcp::ServiceExt as _;
use rmcp::model::{CallToolRequestParams, ContentBlock};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Map, Value};

use crate::mcp::IMPLEMENTATION_NAME;
use crate::token::TokenFile;

const UNAVAILABLE: &str = "Can't reach the shared conversation. Open Noberro or run noberro talk with sharing on.";

/// Submit a turn to the running host with the current token. Never replay a request after losing its reply.
pub async fn ask_host(
  mut address: SocketAddr,
  listening: Option<SocketAddr>,
  token: &TokenFile,
  request: String,
) -> Result<String, String> {
  if address.ip().is_unspecified() {
    address.set_ip(if address.is_ipv4() {
      IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
      IpAddr::V6(Ipv6Addr::LOCALHOST)
    });
  }
  if listening
    .is_some_and(|own| own.port() == address.port() && (own.ip().is_unspecified() || own.ip() == address.ip()))
  {
    return Err("Use Noberro's own MCP endpoint for chat. This port is serving standalone tools.".to_owned());
  }
  let token = token.load().map_err(|_| UNAVAILABLE)?;
  // The configured address is a bind address on this machine. Never send the token via a proxy, redirect or
  // nonlocal interface, even if the configuration names an address the computer no longer owns.
  let http = reqwest::Client::builder()
    .no_proxy()
    .redirect(reqwest::redirect::Policy::none())
    .local_address(address.ip())
    .connect_timeout(Duration::from_secs(5))
    .retry(reqwest::retry::never())
    .build()
    .map_err(|_| UNAVAILABLE)?;
  let config = StreamableHttpClientTransportConfig::with_uri(format!("http://{address}/mcp"))
    .auth_header(token)
    .reinit_on_expired_session(false);
  let transport = StreamableHttpClientTransport::with_client(http, config);
  let client = tokio::time::timeout(Duration::from_secs(8), ().serve(transport))
    .await
    .map_err(|_| UNAVAILABLE)?
    .map_err(|_| UNAVAILABLE)?;
  let peer = client.peer_info();
  let server = peer.as_ref().and_then(|info| info.server_info.as_ref());
  if server.is_none_or(|server| server.name != IMPLEMENTATION_NAME) {
    return Err(UNAVAILABLE.to_owned());
  }
  let args = Map::from_iter([("request".to_owned(), Value::String(request))]);
  let params = CallToolRequestParams::new(ASK_NOBERRO).with_arguments(args);
  // Allow the host's three-minute chat deadline to report its own error first.
  let reply = tokio::time::timeout(Duration::from_secs(190), client.call_tool(params))
    .await
    .map_err(|_| "Noberro did not return an answer in time. Check the conversation before trying again.")?
    .map_err(|_| "Couldn't get a reply. Check the shared conversation and access settings before trying again.")?;
  drop(client);
  let Some(ContentBlock::Text(text)) = reply.content.into_iter().next() else {
    return Err("Noberro returned no text. Check the conversation before trying again.".to_owned());
  };
  if reply.is_error == Some(true) {
    Err(text.text)
  } else {
    Ok(text.text)
  }
}
