//! The voice session's MCP tool source against the real Noberro MCP server, over stdio (this crate's binary as a
//! child process) and over Streamable HTTP behind the bearer token. No hc is reachable, so tool calls fail cleanly.
#![allow(clippy::unwrap_used, reason = "test setup")]

use std::collections::BTreeMap;
use std::time::Duration;

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{ASK_NOBERRO, Agents, ExternalTools, Window};
use noberro_mcp_server::{McpServer, server};
use noberro_session::config::{McpKind, McpServerConfig};
use noberro_session::secrets::EndpointToken;
use noberro_session::tools::ToolSource;
use noberro_session::tools::agents::AgentsSource;
use noberro_session::tools::mcp::{McpSource, ToolEffect};
use noberro_session::{Config, MemorySecrets};
use serde_json::json;

const MISSING_HC: &str = "/nonexistent/noberro-test-hc";

fn names(source_tools: &[noberro_session::tools::SourceTool]) -> Vec<&str> {
  source_tools.iter().map(|tool| tool.name.as_str()).collect()
}

fn stdio_server(home: &std::path::Path) -> McpServerConfig {
  // Give the child an explicit Coding profile, independent of hc detection on the test machine.
  let mut config = Config::default();
  let profile = config.profiles.first_mut().unwrap();
  MISSING_HC.clone_into(&mut profile.herdr.hc);
  "/nonexistent/herdr-app".clone_into(&mut profile.herdr.program);
  let file = home.join("config.toml");
  config.save_to(&file).unwrap();
  McpServerConfig {
    label: "herdr".to_owned(),
    kind: McpKind::Stdio,
    command: Some(env!("CARGO_BIN_EXE_noberro").to_owned()),
    env: ["HOME", "XDG_CONFIG_HOME", "APPDATA", "USERPROFILE"]
      .into_iter()
      .map(|key| (key.to_owned(), home.display().to_string()))
      .chain([("NOBERRO_CONFIG".to_owned(), file.display().to_string())])
      .collect(),
    args: ["stdio", "--hc", MISSING_HC].map(str::to_owned).to_vec(),
    watch_tool: Some("watch_agents".to_owned()),
    ..McpServerConfig::default()
  }
}

#[tokio::test]
async fn an_enabled_stdio_server_offers_nothing_until_tools_are_selected() {
  let dir = tempfile::tempdir().unwrap();
  let mut config = stdio_server(dir.path());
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
  let dir = tempfile::tempdir().unwrap();
  let mut config = stdio_server(dir.path());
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
  let dir = tempfile::tempdir().unwrap();
  let mut config = stdio_server(dir.path());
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
  let dir = tempfile::tempdir().unwrap();
  let mut config = stdio_server(dir.path());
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
  let store = MemorySecrets::new();
  let mut config = Config::default();
  let profile = config.profiles.first_mut().unwrap();
  profile.endpoint.enabled = true;
  let token = EndpointToken::load_or_create(&store, &profile.id).unwrap();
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
  let tools = McpServer::new(agents);
  let router = server::router(server::Endpoints::new(move |presented| {
    config
      .endpoint_for(&store, |value| value == presented)
      .map(|_| tools.clone())
  }));
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("http://{}/mcp", listener.local_addr().unwrap());
  tokio::spawn(server::serve_http(listener, router));

  let server = |authorization: String, all_tools: bool, watch_tool: Option<String>| {
    McpSource::new(
      McpServerConfig {
        label: "herdr".to_owned(),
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
    let source = server(format!("Bearer {}", token.expose()), all, watch);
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

#[tokio::test]
async fn one_listener_routes_ask_and_direct_tools_by_current_token_not_active_profile() {
  use noberro_mcp_server::conversation::ask_host;
  use noberro_session::Preset;
  use std::sync::Arc;

  let file = tempfile::NamedTempFile::new().unwrap();
  let subscriber = tracing_subscriber::fmt()
    .with_env_filter(noberro_session::logging::directives("info", true))
    .with_writer(file.reopen().unwrap())
    .finish();
  let _guard = tracing::subscriber::set_default(subscriber);
  tracing::info!("testing profile authorization");
  let mut config = Config::default();
  let active = config.active().unwrap().id.clone();
  let other = config.add_profile(Preset::Home).unwrap();
  let disabled = config.add_profile(Preset::General).unwrap();
  for profile in &mut config.profiles {
    profile.endpoint.enabled = profile.id != disabled;
    profile.endpoint.tools = ExternalTools::All;
    MISSING_HC.clone_into(&mut profile.herdr.hc);
    "/nonexistent/herdr-app".clone_into(&mut profile.herdr.program);
  }
  let store = Arc::new(MemorySecrets::new());
  let issue = |id| EndpointToken::rotate(store.as_ref(), id).unwrap();
  let first = issue(&active);
  let second = issue(&other);
  let off = issue(&disabled);
  let secrets = store.clone();
  let router = server::router(server::Endpoints::new(move |presented| {
    let profile = config.endpoint_for(secrets.as_ref(), |expected| expected == presented)?;
    let name = profile.name.clone();
    Some(McpServer::new(
      profile.external_tools(move |_| std::future::ready(Ok(name.clone()))),
    ))
  }));
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = listener.local_addr().unwrap();
  let task = tokio::spawn(server::serve_http(listener, router));
  let ask = |token: &EndpointToken| {
    let value = token.expose().to_owned();
    async move { ask_host(address, None, &value, "Which assistant?".to_owned()).await }
  };
  assert_eq!(ask(&first).await.unwrap(), "Coding");
  assert_eq!(ask(&second).await.unwrap(), "Home");
  assert!(ask(&off).await.is_err());
  for (token, direct) in [(&first, true), (&second, false)] {
    let source = McpSource::new(
      McpServerConfig {
        enabled: true,
        label: "studio".to_owned(),
        url: Some(format!("http://{address}/mcp")),
        all_tools: true,
        ..McpServerConfig::new()
      },
      BTreeMap::from([("Authorization".into(), format!("Bearer {}", token.expose()))]),
    );
    let tools = source.list().await.unwrap().tools;
    assert_eq!(names(&tools).contains(&"list_agents"), direct);
    assert!(!names(&tools).contains(&ASK_NOBERRO));
    source.close().await;
    drop(source);
  }
  let rotated = issue(&other);
  assert!(ask(&second).await.is_err());
  assert_eq!(ask(&rotated).await.unwrap(), "Home");
  EndpointToken::revoke(store.as_ref(), &other).unwrap();
  assert!(ask(&rotated).await.is_err());
  assert_eq!(ask(&first).await.unwrap(), "Coding");
  task.abort();
  let log = std::fs::read_to_string(file.path()).unwrap();
  assert!(log.contains("testing profile authorization"));
  for token in [&first, &second, &rotated, &off] {
    assert!(!log.contains(token.expose()));
  }
}
