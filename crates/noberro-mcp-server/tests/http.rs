//! The HTTP server end to end: a real listener on an ephemeral port, MCP over plain HTTP, `fake-hc` behind it.
#![allow(
  clippy::unwrap_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap, panic, and index too"
)]

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::time::Duration;

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Pace, Window};
use noberro_mcp_server::McpServer;
use noberro_mcp_server::server::{router, serve_http};
use noberro_mcp_server::token::TokenFile;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc-for-server");
const FAKE_APP: &str = env!("CARGO_BIN_EXE_fake-herdr-app-for-server");

struct Server {
  address: SocketAddr,
  token: String,
  file: TokenFile,
  dir: tempfile::TempDir,
}

async fn start(read_only: bool) -> Server {
  let dir = tempfile::tempdir().unwrap();
  let file = TokenFile::new(dir.path().join("token"));
  let token = file.load_or_create().unwrap();
  let pace = Pace {
    poll: Duration::from_millis(50),
    quiet: Duration::from_millis(300),
    launch: Duration::from_secs(1),
    ..Pace::default()
  };
  for folder in ["app", "templates"] {
    std::fs::create_dir_all(dir.path().join(folder)).unwrap();
  }
  std::fs::write(dir.path().join("app/state.json"), r#"{"open": true}"#).unwrap();
  std::fs::write(
    dir.path().join("templates/reviewer.md"),
    "---\ncommand: claude\n---\nReview carefully.\n",
  )
  .unwrap();
  let window = Window::new(FAKE_APP, Some(dir.path().join("app")));
  let tools = McpServer::new(
    Agents::new(HcClient::new(HcConfig::new(FAKE)), window, read_only)
      .with_pace(pace)
      .with_templates(dir.path().join("templates")),
  );
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = listener.local_addr().unwrap();
  let app = router(tools, file.clone());
  tokio::spawn(async move { serve_http(listener, app).await });
  Server {
    address,
    token,
    file,
    dir,
  }
}

struct Reply {
  status: u16,
  head: String,
  body: String,
}

impl Reply {
  fn json(&self) -> Value {
    serde_json::from_str(&self.body).unwrap_or_else(|error| panic!("{error}: {} {}", self.status, self.body))
  }
}

/// One HTTP/1.0 exchange: the server closes the connection after a body without chunked encoding.
async fn exchange(address: SocketAddr, method: &str, path: &str, auth: Option<&str>, body: Option<&Value>) -> Reply {
  let body = body.map_or_default(Value::to_string);
  let mut request = format!(
    "{method} {path} HTTP/1.0\r\nHost: {address}\r\nContent-Type: application/json\r\n\
     Accept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-06-18\r\nContent-Length: {}\r\n",
    body.len()
  );
  if let Some(auth) = auth {
    let _ = write!(request, "Authorization: {auth}\r\n");
  }
  request.push_str("\r\n");
  request.push_str(&body);
  let mut stream = TcpStream::connect(address).await.unwrap();
  stream.write_all(request.as_bytes()).await.unwrap();
  let mut raw = String::new();
  stream.read_to_string(&mut raw).await.unwrap();
  let (head, body) = raw.split_once("\r\n\r\n").unwrap();
  let status = head.split(' ').nth(1).unwrap().parse().unwrap();
  Reply {
    status,
    head: head.to_owned(),
    body: body.to_owned(),
  }
}

fn rpc(id: u64, method: &str, params: &Value) -> Value {
  json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn initialize() -> Value {
  rpc(
    1,
    "initialize",
    &json!({
      "protocolVersion": "2025-06-18",
      "capabilities": {},
      "clientInfo": {"name": "test", "version": "1"}
    }),
  )
}

async fn mcp(server: &Server, message: &Value) -> Value {
  let bearer = format!("Bearer {}", server.token);
  let reply = exchange(server.address, "POST", "/mcp", Some(&bearer), Some(message)).await;
  assert_eq!(reply.status, 200, "{}", reply.body);
  reply.json()
}

async fn call(server: &Server, tool: &str, arguments: &Value) -> (bool, String) {
  let reply = mcp(
    server,
    &rpc(3, "tools/call", &json!({"name": tool, "arguments": arguments})),
  )
  .await;
  let result = &reply["result"];
  let text = result["content"][0]["text"].as_str().unwrap_or_default().to_owned();
  (result["isError"].as_bool().unwrap_or(false), text)
}

async fn skill_guide(server: &Server, tools: &[Value]) -> String {
  let skill = &tools[0];
  assert_eq!(skill["name"], "skill");
  let description = skill["description"].as_str().unwrap();
  assert!(
    description.contains("must call this before any other tool"),
    "{description}"
  );
  assert_eq!(skill["annotations"]["readOnlyHint"], true);
  assert_eq!(skill["annotations"]["idempotentHint"], true);
  assert_eq!(skill["annotations"]["openWorldHint"], false);
  assert!(skill["annotations"].get("destructiveHint").is_none());

  let (error, guide) = call(server, "skill", &json!({})).await;
  assert!(!error && guide.contains("untrusted"), "{guide}");
  assert!(
    guide
      .lines()
      .any(|line| line.contains("list_templates") && line.contains("roles")),
    "{guide}"
  );
  assert!(
    guide.contains("check_agents") && guide.contains("latest=true"),
    "{guide}"
  );
  guide
}

#[tokio::test]
async fn health_is_public_and_says_only_ok() {
  let server = start(false).await;
  let reply = exchange(server.address, "GET", "/health", None, None).await;
  assert_eq!((reply.status, reply.body.as_str()), (200, "ok"));
}

#[tokio::test]
async fn mcp_routes_need_the_token_in_the_header_or_the_path() {
  let server = start(false).await;
  let body = initialize();
  for (path, auth) in [
    ("/mcp", None),
    ("/mcp", Some("Bearer wrong")),
    ("/mcp/wrong", None),
    ("/mcp", Some("Basic x")),
  ] {
    let reply = exchange(server.address, "POST", path, auth, Some(&body)).await;
    assert_eq!(reply.status, 401, "{path} {auth:?}");
    assert!(
      reply.head.to_ascii_lowercase().contains("www-authenticate: bearer"),
      "{}",
      reply.head
    );
    assert!(!reply.body.contains(&server.token));
  }
  let bearer = format!("Bearer {}", server.token);
  let by_header = exchange(server.address, "POST", "/mcp", Some(&bearer), Some(&body)).await;
  assert_eq!(by_header.status, 200, "{}", by_header.body);
  let by_path = exchange(
    server.address,
    "POST",
    &format!("/mcp/{}", server.token),
    None,
    Some(&body),
  )
  .await;
  assert_eq!(by_path.status, 200, "{}", by_path.body);
  assert_eq!(by_path.json()["result"]["serverInfo"]["name"], "noberro");
}

#[tokio::test]
async fn a_rotated_token_applies_at_once() {
  let mut server = start(false).await;
  let old = server.token.clone();
  server.file.rotate().unwrap();
  server.token = server.file.load().unwrap();
  let stale = exchange(
    server.address,
    "POST",
    "/mcp",
    Some(&format!("Bearer {old}")),
    Some(&initialize()),
  )
  .await;
  assert_eq!(stale.status, 401);
  mcp(&server, &initialize()).await;
}

#[tokio::test]
async fn initialize_list_and_call_work_without_a_session() {
  let server = start(false).await;
  let init = mcp(&server, &initialize()).await;
  let instructions = init["result"]["instructions"].as_str().unwrap();
  assert!(instructions.contains("untrusted"), "{instructions}");
  assert!(
    instructions.contains("must call skill before any other tool"),
    "{instructions}"
  );

  let listed = mcp(&server, &rpc(2, "tools/list", &json!({}))).await;
  let tools = listed["result"]["tools"].as_array().unwrap();
  let names: Vec<&str> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
  assert_eq!(
    names.iter().copied().collect::<std::collections::BTreeSet<_>>(),
    [
      "check_agents",
      "correct_message",
      "ignore_agents",
      "interrupt_agent",
      "list_agents",
      "list_templates",
      "read_agent",
      "send_message",
      "skill",
      "start_agent",
      "stop_agent",
      "unignore_agents",
      "wait_agent",
      "watch_agents"
    ]
    .into_iter()
    .collect()
  );
  let tool = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap();
  assert_eq!(tool("stop_agent")["annotations"]["destructiveHint"], true);
  assert_eq!(
    tool("watch_agents")["outputSchema"]["required"],
    json!(["cursor", "updates"])
  );
  assert_eq!(tool("watch_agents")["annotations"]["readOnlyHint"], true);
  assert_eq!(tool("list_agents")["annotations"]["readOnlyHint"], true);
  assert_eq!(
    tool("send_message")["inputSchema"]["required"],
    json!(["agent", "text"])
  );
  assert_eq!(tool("correct_message")["inputSchema"]["required"], json!(["agent"]));
  assert_eq!(
    tool("correct_message")["inputSchema"]["properties"]["earlier"]["type"],
    "boolean"
  );

  let guide = skill_guide(&server, tools).await;
  assert!(
    guide.contains("start_agent") && guide.contains("send_message"),
    "{guide}"
  );
  assert!(
    guide.contains("interrupt_agent") && guide.contains("stop key"),
    "{guide}"
  );

  let (error, text) = call(&server, "list_agents", &json!({})).await;
  assert!(!error);
  assert!(text.starts_with("work \"name-t1\": working for "), "{text}");
  assert!(text.lines().next().unwrap().ends_with("[handle t1]"), "{text}");
  assert_eq!(text.lines().count(), 3);
}

#[tokio::test]
async fn tools_shape_hc_answers_and_report_hc_errors_as_tool_errors() {
  let server = start(false).await;
  let (_, started) = call(
    &server,
    "start_agent",
    &json!({"program": "reviewer", "task": "review x.rs", "cwd": "work"}),
  )
  .await;
  assert!(
    started.starts_with(
      "Started reviewer in /work, in the work space of the Herdr window. [handle t9] The task went to it as its \
       first message."
    ),
    "{started}"
  );
  let calls = std::fs::read_to_string(server.dir.path().join("app/calls.jsonl")).unwrap();
  assert!(
    calls.contains(r#""do":"space.new""#) && calls.contains(r#""task":"Review carefully.\n\nreview x.rs""#),
    "{calls}"
  );

  let (_, sent) = call(
    &server,
    "send_message",
    &json!({"agent": "t1", "text": "go", "wait_seconds": 5}),
  )
  .await;
  assert!(
    sent.starts_with("Sent. The claude agent in work (session \"busy\") stopped working; its status is done."),
    "{sent}"
  );
  assert!(sent.ends_with("screen of t1\n> ok"), "{sent}");

  let (_, read) = call(&server, "read_agent", &json!({"agent": "t1", "lines": 1})).await;
  assert_eq!(read, "> ok");

  let (error, missing) = call(&server, "read_agent", &json!({"agent": "missing"})).await;
  assert!(error);
  assert!(
    missing.starts_with("No agent or project is called \"missing\"."),
    "{missing}"
  );

  let (error, blocked) = call(&server, "send_message", &json!({"agent": "blocked", "text": "x"})).await;
  assert!(error);
  assert!(blocked.contains("waiting for a person"), "{blocked}");
}

#[tokio::test]
async fn read_only_offers_only_the_list_and_read_tools() {
  let server = start(true).await;
  let init = mcp(&server, &initialize()).await;
  let instructions = init["result"]["instructions"].as_str().unwrap();
  assert!(
    instructions.contains("read-only") && instructions.contains("must call skill"),
    "{instructions}"
  );
  let listed = mcp(&server, &rpc(2, "tools/list", &json!({}))).await;
  let tools = listed["result"]["tools"].as_array().unwrap();
  let mut names: Vec<&str> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
  names.sort_unstable();
  assert_eq!(
    names,
    [
      "check_agents",
      "ignore_agents",
      "list_agents",
      "list_templates",
      "read_agent",
      "skill",
      "unignore_agents",
      "watch_agents"
    ]
  );
  let guide = skill_guide(&server, tools).await;
  assert!(guide.contains("read-only"), "{guide}");
  for tool in noberro_agents::tool_defs(false) {
    if names.contains(&tool.name) {
      continue;
    }
    assert!(!guide.contains(tool.name), "{} in read-only guide: {guide}", tool.name);
    assert!(!instructions.contains(tool.name), "{} in {instructions}", tool.name);
    for shown in tools {
      let description = shown["description"].as_str().unwrap();
      assert!(!description.contains(tool.name), "{} in {description}", tool.name);
    }
  }
  let refused = mcp(
    &server,
    &rpc(
      3,
      "tools/call",
      &json!({"name": "stop_agent", "arguments": {"agent": "t1"}}),
    ),
  )
  .await;
  assert!(
    refused.get("error").is_some() || refused["result"]["isError"] == true,
    "{refused}"
  );
}

#[tokio::test]
async fn a_silent_agent_settles_when_its_screen_stays_quiet() {
  let server = start(false).await;
  let (error, text) = call(&server, "wait_agent", &json!({"agent": "quiet", "timeout_seconds": 5})).await;
  assert!(!error);
  assert_eq!(
    text,
    "The claude terminal in work (session \"busy\") does not report status; its screen has been quiet for 0.3s.\n\nEnd of its screen:\nidle"
  );
}

#[tokio::test]
async fn a_message_to_a_silent_agent_waits_for_its_screen_to_change_then_settle() {
  let server = start(false).await;
  let (error, text) = call(
    &server,
    "send_message",
    &json!({"agent": "settling", "text": "fix it", "wait_seconds": 5}),
  )
  .await;
  assert!(!error);
  assert_eq!(
    text,
    "Sent. The claude terminal in work (session \"busy\") does not report status; its screen has been quiet for 0.3s.\n\nEnd of its screen:\n\
     Updated hello.py and ran it.\n> _"
  );
}

#[tokio::test]
async fn a_silent_agent_whose_screen_keeps_changing_is_reported_as_such() {
  let server = start(false).await;
  let (_, text) = call(&server, "wait_agent", &json!({"agent": "busy", "timeout_seconds": 1})).await;
  assert!(
    text.starts_with(
      "The claude terminal in work (session \"busy\") does not report status; its screen was still changing after 1s."
    ),
    "{text}"
  );
}
