//! The voice session's MCP tool source against the real Noberro MCP server, over stdio (this crate's binary as a
//! child process) and over Streamable HTTP behind the bearer token. No hc is reachable, so tool calls fail cleanly.
#![allow(clippy::unwrap_used, reason = "test setup")]

use std::collections::BTreeMap;
use std::time::Duration;

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{ASK_NOBERRO, Agents, ExternalTools, Window};
use noberro_mcp_server::token::TokenFile;
use noberro_mcp_server::{McpServer, server};
use noberro_session::config::{McpKind, McpServerConfig};
use noberro_session::tools::ToolSource;
use noberro_session::tools::agents::AgentsSource;
use noberro_session::tools::mcp::{McpSource, ToolEffect};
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
  drop(empty);

  config.enabled_tools = vec!["list_agents".to_owned(), "watch_agents".to_owned()];
  let source = McpSource::new(config, BTreeMap::new());
  let listing = source.list().await.unwrap();
  assert_eq!(names(&listing.tools), ["list_agents"]);
  assert!(source.watches(), "the session owns the watch tool");
  assert!(
    listing.instructions.is_none(),
    "the MCP intro requires the unavailable skill"
  );
  let result = source.call("list_agents".to_owned(), json!({})).await;
  assert!(result.is_error, "no hc: {}", result.text);
  assert!(source.watch(None, Duration::from_secs(1)).await.is_err());
  source.close().await;
  drop(source);
}

#[tokio::test]
async fn newly_available_stdio_tools_require_an_explicit_opt_in() {
  let mut config = stdio_server();
  config.enabled_tools = vec!["list_agents".to_owned()];
  let mut read_only = config.clone();
  read_only.args.push("--read-only".to_owned());
  config.args.extend(["--tools", "all"].map(str::to_owned));
  for server in [read_only, config.clone()] {
    let source = McpSource::new(server, BTreeMap::new());
    assert_eq!(names(&source.list().await.unwrap().tools), ["list_agents"]);
    source.close().await;
    drop(source);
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
  assert!(!tools.contains(&ASK_NOBERRO));
  assert!(!tools.contains(&"skill"));
  assert!(!tools.contains(&"wait_agent"), "the session never waits on an agent");
  assert!(listing.instructions.is_none());
  source.close().await;
  drop(source);
}

#[tokio::test]
async fn a_partial_noberro_connector_only_mentions_what_it_offers() {
  let mut config = stdio_server();
  config.args.extend(["--tools", "all"].map(str::to_owned));
  config.watch_tool = None;
  let selected = ["ignore_agents", "read_agent", "send_message", "stop_agent"];
  config.enabled_tools = selected.map(str::to_owned).to_vec();
  config
    .enabled_tools
    .extend(["skill", "wait_agent", "watch_agents"].map(str::to_owned));
  let source = McpSource::new(config, BTreeMap::new());
  let listing = source.list().await.unwrap();
  let mut tools = names(&listing.tools);
  tools.sort_unstable();
  assert_eq!(tools, selected);
  for tool in &listing.tools {
    let text = format!("{} {}", tool.description, tool.parameters);
    for missing in [
      "check_agents",
      "correct_message",
      "interrupt_agent",
      "list_agents",
      "unignore_agents",
      "wait_agent",
      "wait_seconds",
    ] {
      assert!(!text.contains(missing), "{} mentions {missing}: {text}", tool.name);
    }
    assert!(tool.description.contains("untrusted"), "{}", tool.description);
  }
  assert!(source.changes("send_message") && !source.changes("read_agent"));
  assert!(source.call("watch_agents".to_owned(), json!({})).await.is_error);

  let found = source.discover().await.unwrap();
  let find = |name: &str| found.iter().find(|tool| tool.name == name);
  assert!(find("watch_agents").unwrap().watch_only, "only for the watch tool menu");
  assert_eq!(find("read_agent").unwrap().effect, ToolEffect::Reads);
  assert_eq!(find("stop_agent").unwrap().effect, ToolEffect::Destroys);
  assert!(find("correct_message").is_some(), "discovery ignores the selection");
  assert!(find("wait_agent").is_none() && find("skill").is_none() && find(ASK_NOBERRO).is_none());
  source.close().await;
  drop(source);
}

#[tokio::test]
async fn ask_only_exposes_no_tools_to_the_session_itself() {
  let mut config = stdio_server();
  config.args.extend(["--tools", "ask"].map(str::to_owned));
  config.all_tools = true;
  let source = McpSource::new(config, BTreeMap::new());
  let listing = source.list().await.unwrap();
  assert_eq!(listing.tools, []);
  assert!(listing.instructions.is_none());
  assert!(!source.watches());
  source.close().await;
  drop(source);
}

#[tokio::test]
async fn a_session_cannot_ask_itself_through_a_builtin_or_authenticated_http_source() {
  let dir = tempfile::tempdir().unwrap();
  let token_file = TokenFile::new(dir.path().join("token"));
  let token = token_file.load_or_create().unwrap();
  let agents = Agents::new(
    HcClient::new(HcConfig::new(MISSING_HC)),
    Window::new("/nonexistent/herdr-app", None),
    false,
  )
  .with_conversation(ExternalTools::All, |_| async { Ok("recursive call".to_owned()) });
  assert!(agents.tool_defs().iter().any(|tool| tool.name == ASK_NOBERRO));
  let builtin = AgentsSource::new(agents.clone());
  let listing = builtin.list().await.unwrap();
  assert!(!names(&listing.tools).contains(&ASK_NOBERRO));
  assert!(!listing.instructions.unwrap().contains(ASK_NOBERRO));
  let request = json!({"request": "Check the billing agent."});
  assert!(builtin.call(ASK_NOBERRO.to_owned(), request.clone()).await.is_error);
  let router = server::router(McpServer::new(agents), token_file);
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("http://{}/mcp", listener.local_addr().unwrap());
  tokio::spawn(server::serve_http(listener, router));

  let server = |authorization: String, all_tools: bool, watch_tool: Option<String>| {
    McpSource::new(
      McpServerConfig {
        label: "herdr".to_owned(),
        enabled: true,
        enabled_tools: ["check_agents", ASK_NOBERRO, "skill"].map(str::to_owned).to_vec(),
        all_tools,
        watch_tool,
        url: Some(url.clone()),
        headers: vec!["Authorization".to_owned()],
        ..McpServerConfig::default()
      },
      BTreeMap::from([("Authorization".to_owned(), authorization)]),
    )
  };
  for (all, watch) in [(true, None), (false, None), (false, Some(ASK_NOBERRO.to_owned()))] {
    let source = server(format!("Bearer {token}"), all, watch);
    let listing = source.list().await.unwrap();
    let tools = names(&listing.tools);
    assert!(tools.contains(&"check_agents"));
    assert!(!tools.contains(&ASK_NOBERRO));
    assert!(!tools.contains(&"skill"));
    assert!(listing.instructions.is_none());
    assert!(listing.tools.iter().all(|tool| !tool.description.contains(ASK_NOBERRO)));
    assert!(!source.watches());
    assert!(source.call(ASK_NOBERRO.to_owned(), request.clone()).await.is_error);
    assert!(source.call("skill".to_owned(), json!({})).await.is_error);
    source.close().await;
    drop(source);
  }
  assert!(server("Bearer wrong".to_owned(), true, None).list().await.is_err());
}
