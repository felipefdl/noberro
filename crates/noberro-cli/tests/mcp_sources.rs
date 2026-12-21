//! The voice session's MCP tool source against the real Noberro MCP server, over stdio (this crate's binary as a
//! child process) and over Streamable HTTP behind the bearer token. No hc is reachable, so tool calls fail cleanly.
#![allow(clippy::unwrap_used, reason = "test setup")]

use std::collections::BTreeMap;
use std::time::Duration;

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Window};
use noberro_mcp_server::token::TokenFile;
use noberro_mcp_server::{McpServer, server};
use noberro_session::config::{McpKind, McpServerConfig};
use noberro_session::tools::ToolSource;
use noberro_session::tools::mcp::McpSource;
use serde_json::json;

const MISSING_HC: &str = "/nonexistent/noberro-test-hc";

fn names(source_tools: &[noberro_session::tools::SourceTool]) -> Vec<&str> {
  source_tools.iter().map(|tool| tool.name.as_str()).collect()
}

fn stdio_server() -> McpServerConfig {
  McpServerConfig {
    label: "herdr".to_owned(),
    enabled: true,
    kind: McpKind::Stdio,
    command: Some(env!("CARGO_BIN_EXE_noberro").to_owned()),
    args: ["stdio", "--hc", MISSING_HC].map(str::to_owned).to_vec(),
    watch_tool: Some("watch_agents".to_owned()),
    ..McpServerConfig::default()
  }
}

#[tokio::test]
async fn an_enabled_stdio_server_offers_nothing_until_tools_are_selected() {
  let mut config = stdio_server();
  config.args.push("--read-only".to_owned());
  let empty = McpSource::new(config.clone(), BTreeMap::new());
  assert_eq!(empty.list().await.unwrap().tools, []);
  empty.close().await;

  config.enabled_tools = vec!["list_agents".to_owned(), "watch_agents".to_owned()];
  let source = McpSource::new(config, BTreeMap::new());
  let listing = source.list().await.unwrap();
  assert_eq!(names(&listing.tools), ["list_agents"]);
  assert!(source.watches(), "the session owns the watch tool");
  assert!(listing.instructions.is_some_and(|text| !text.is_empty()));
  let result = source.call("list_agents".to_owned(), json!({})).await;
  assert!(result.is_error, "no hc: {}", result.text);
  assert!(source.watch(None, Duration::from_secs(1)).await.is_err());
  source.close().await;
}

#[tokio::test]
async fn newly_available_stdio_tools_require_an_explicit_opt_in() {
  let mut config = stdio_server();
  config.enabled_tools = vec!["list_agents".to_owned()];
  let mut read_only = config.clone();
  read_only.args.push("--read-only".to_owned());
  for server in [read_only, config.clone()] {
    let source = McpSource::new(server, BTreeMap::new());
    assert_eq!(names(&source.list().await.unwrap().tools), ["list_agents"]);
    source.close().await;
  }

  config.all_tools = true;
  let source = McpSource::new(config, BTreeMap::new());
  let listing = source.list().await.unwrap();
  let tools = names(&listing.tools);
  assert!(
    tools.contains(&"send_message"),
    "newly available on the writable server"
  );
  assert!(!tools.contains(&"watch_agents"));
  source.close().await;
}

#[tokio::test]
async fn an_http_server_gets_the_stored_headers() {
  let dir = tempfile::tempdir().unwrap();
  let token_file = TokenFile::new(dir.path().join("token"));
  let token = token_file.load_or_create().unwrap();
  let agents = Agents::new(
    HcClient::new(HcConfig::new(MISSING_HC)),
    Window::new("/nonexistent/herdr-app", None),
    true,
  );
  let router = server::router(McpServer::new(agents), token_file);
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("http://{}/mcp", listener.local_addr().unwrap());
  tokio::spawn(server::serve_http(listener, router));

  let server = |authorization: String| {
    McpSource::new(
      McpServerConfig {
        label: "herdr".to_owned(),
        enabled: true,
        enabled_tools: vec!["check_agents".to_owned()],
        url: Some(url.clone()),
        headers: vec!["Authorization".to_owned()],
        ..McpServerConfig::default()
      },
      BTreeMap::from([("Authorization".to_owned(), authorization)]),
    )
  };
  let listing = server(format!("Bearer {token}")).list().await.unwrap();
  assert!(names(&listing.tools).contains(&"check_agents"));
  assert!(server("Bearer wrong".to_owned()).list().await.is_err());
}
