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
use noberro_agents::{Agents, ExternalTools, Pace, SESSION_HEADER, Window};
use noberro_mcp_server::McpServer;
use noberro_mcp_server::server::Endpoints;
use noberro_mcp_server::server::{router, serve_http, serve_live};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc-for-server");
const FAKE_APP: &str = env!("CARGO_BIN_EXE_fake-herdr-app-for-server");

struct Server {
  address: SocketAddr,
  token: String,
  current: Arc<Mutex<Option<String>>>,
  dir: tempfile::TempDir,
}

async fn start(read_only: bool) -> Server {
  start_with(read_only, std::convert::identity).await
}

async fn start_external(read_only: bool, tools: ExternalTools) -> Server {
  start_with(read_only, |agents| {
    agents.with_conversation(tools, |request| async move {
      match request.as_str() {
        "Did it finish?" => Ok("Studio finished the build.".into()),
        "Tell it to stop." => Err("Chat is busy.".into()),
        _ => Err("Unexpected request.".into()),
      }
    })
  })
  .await
}

fn test_agents(dir: &tempfile::TempDir, read_only: bool) -> Agents {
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
  Agents::new(HcClient::new(HcConfig::new(FAKE)), window, read_only)
    .with_pace(pace)
    .with_templates(dir.path().join("templates"))
}

async fn start_with(read_only: bool, configure: impl FnOnce(Agents) -> Agents) -> Server {
  let dir = tempfile::tempdir().unwrap();
  let token = "first".to_owned();
  let current = Arc::new(Mutex::new(Some(token.clone())));
  let agents = configure(test_agents(&dir, read_only));
  assert!(!agents.instructions().contains("ask_noberro"));
  let tools = McpServer::new(agents);
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = listener.local_addr().unwrap();
  let active = current.clone();
  let app = router(Endpoints::new(move |presented| {
    (active.lock().unwrap().as_deref() == Some(presented)).then(|| tools.clone())
  }));
  tokio::spawn(async move { serve_http(listener, app).await });
  Server {
    address,
    token,
    current,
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
    serde_json::from_str(&self.body).unwrap_or_else(|error| panic!("HTTP {}: {error}", self.status))
  }
}

fn http_request(
  version: &str,
  address: SocketAddr,
  method: &str,
  path: &str,
  headers: &[(&str, &str)],
  body: Option<&Value>,
) -> String {
  let body = body.map_or_default(Value::to_string);
  let mut request = format!(
    "{method} {path} HTTP/{version}\r\nHost: {address}\r\nContent-Type: application/json\r\n\
     Accept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-06-18\r\nContent-Length: {}\r\n",
    body.len()
  );
  for (name, value) in headers {
    let _ = write!(request, "{name}: {value}\r\n");
  }
  request.push_str("\r\n");
  request.push_str(&body);
  request
}

/// One HTTP/1.0 exchange: the server closes the connection after a body without chunked encoding.
async fn exchange(
  address: SocketAddr,
  method: &str,
  path: &str,
  headers: &[(&str, &str)],
  body: Option<&Value>,
) -> Reply {
  let request = http_request("1.0", address, method, path, headers, body);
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

#[tokio::test]
async fn standalone_requests_reach_one_host_and_follow_token_rotation() {
  use noberro_mcp_server::conversation::ask_host;

  let mut host = start_external(false, ExternalTools::Ask).await;
  let request = || "Did it finish?".to_owned();
  let wildcard = SocketAddr::from(([0, 0, 0, 0], host.address.port()));
  let answer = ask_host(wildcard, None, &host.token, request()).await.unwrap();
  assert_eq!(answer, "Studio finished the build.");
  host.token = "second".to_owned();
  *host.current.lock().unwrap() = Some(host.token.clone());
  let busy = ask_host(host.address, None, &host.token, "Tell it to stop.".to_owned()).await;
  assert_eq!(busy.unwrap_err(), "Chat is busy.");
  let own = ask_host(host.address, Some(wildcard), &host.token, request()).await;
  assert!(own.unwrap_err().contains("standalone"));
  let read_only = start_external(true, ExternalTools::Ask).await;
  assert!(
    ask_host(read_only.address, None, &read_only.token, request())
      .await
      .is_err()
  );
}

#[tokio::test]
async fn a_hosted_connector_cannot_route_the_session_back_to_itself() {
  let server = start_external(false, ExternalTools::All).await;
  let init = hosted(&server, &initialize()).await;
  assert!(!init["result"]["instructions"].as_str().unwrap().contains("ask_noberro"));
  let listed = hosted(&server, &rpc(2, "tools/list", &json!({}))).await;
  let tools = listed["result"]["tools"].as_array().unwrap();
  assert!(tools.iter().any(|tool| tool["name"] == "list_agents"));
  assert!(!tools.iter().any(|tool| tool["name"] == "ask_noberro"));
  let guide = hosted(&server, &tool_call("skill", &json!({}))).await;
  assert!(
    !guide["result"]["content"][0]["text"]
      .as_str()
      .unwrap()
      .contains("ask_noberro")
  );
  assert_refused(
    &hosted(
      &server,
      &tool_call("ask_noberro", &json!({"request": "Did it finish?"})),
    )
    .await,
  );
  let (error, reply) = call(&server, "ask_noberro", &json!({"request":"Did it finish?"})).await;
  assert!(!error);
  assert_eq!(reply, "Studio finished the build.");
}

#[tokio::test]
async fn no_assistant_removes_ask_without_granting_direct_tools() {
  for read_only in [true, false] {
    let server = start_with(read_only, |agents| agents.without_assistant(ExternalTools::Ask)).await;
    let listed = mcp(&server, &rpc(2, "tools/list", &json!({}))).await;
    assert_eq!(listed["result"]["tools"], json!([]));
    for name in ["ask_noberro", "list_agents", "skill"] {
      assert_refused(&mcp(&server, &tool_call(name, &json!({}))).await);
    }
    let direct = start_with(read_only, |agents| agents.without_assistant(ExternalTools::All)).await;
    let listed = mcp(&direct, &rpc(2, "tools/list", &json!({}))).await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "list_agents"));
    assert!(!tools.iter().any(|tool| tool["name"] == "ask_noberro"));
  }
}

#[tokio::test]
async fn a_hosted_connector_cannot_gain_direct_tools_on_an_ask_only_endpoint() {
  let server = start_external(false, ExternalTools::Ask).await;
  let init = hosted(&server, &initialize()).await;
  assert_eq!(init["result"]["serverInfo"]["name"], "noberro");
  assert!(init["result"].get("instructions").is_none());
  let listed = hosted(&server, &rpc(2, "tools/list", &json!({}))).await;
  assert_eq!(listed["result"]["tools"], json!([]));
  for request in [
    tool_call("ask_noberro", &json!({"request": "Did it finish?"})),
    tool_call("skill", &json!({})),
    tool_call("list_agents", &json!({})),
    tool_call("send_message", &json!({"agent": "t1", "text": "go"})),
  ] {
    assert_refused(&hosted(&server, &request).await);
  }
}

async fn hosted(server: &Server, message: &Value) -> Value {
  let bearer = format!("Bearer {}", server.token);
  let headers = [("Authorization", bearer.as_str()), (SESSION_HEADER, "1")];
  let reply = exchange(server.address, "POST", "/mcp", &headers, Some(message)).await;
  assert_eq!(reply.status, 200);
  reply.json()
}

async fn mcp(server: &Server, message: &Value) -> Value {
  let bearer = format!("Bearer {}", server.token);
  let headers = [("Authorization", bearer.as_str())];
  let reply = exchange(server.address, "POST", "/mcp", &headers, Some(message)).await;
  assert_eq!(reply.status, 200);
  reply.json()
}

fn tool_call(tool: &str, arguments: &Value) -> Value {
  rpc(3, "tools/call", &json!({"name": tool, "arguments": arguments}))
}

fn assert_refused(reply: &Value) {
  assert!(
    reply["error"].is_object() || reply["result"]["isError"] == true,
    "{reply}"
  );
}

async fn call(server: &Server, tool: &str, arguments: &Value) -> (bool, String) {
  let reply = mcp(server, &tool_call(tool, arguments)).await;
  let result = &reply["result"];
  let text = result["content"][0]["text"].as_str().unwrap_or_default().to_owned();
  (result["isError"].as_bool().unwrap_or(false), text)
}

async fn skill_guide(server: &Server, tools: &[Value]) -> String {
  let skill = &tools[0];
  assert_eq!(skill["name"], "skill");
  let description = skill["description"].as_str().unwrap();
  assert!(
    description.contains("must") && description.contains("before"),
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

async fn persistent_mcp(stream: &mut BufReader<TcpStream>, bearer: &str, message: &Value) -> Value {
  let address = stream.get_ref().peer_addr().unwrap();
  let request = http_request(
    "1.1",
    address,
    "POST",
    "/mcp",
    &[("Authorization", bearer)],
    Some(message),
  );
  stream.get_mut().write_all(request.as_bytes()).await.unwrap();
  let mut line = String::new();
  stream.read_line(&mut line).await.unwrap();
  assert!(line.starts_with("HTTP/1.1 200 "));
  let mut length = None;
  loop {
    line.clear();
    assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
    if line == "\r\n" {
      break;
    }
    if let Some((name, value)) = line.split_once(':')
      && name.eq_ignore_ascii_case("content-length")
    {
      length = Some(value.trim().parse::<usize>().unwrap());
    }
  }
  let mut body = vec![0; length.unwrap()];
  stream.read_exact(&mut body).await.unwrap();
  serde_json::from_slice(&body).unwrap()
}

#[tokio::test]
async fn live_tools_change_on_the_same_connection_and_disable_releases_the_listener() {
  let dir = tempfile::tempdir().unwrap();
  let bearer = "Bearer first";
  let agents = test_agents(&dir, false);
  let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
  let setting = |tools| {
    let agents = agents
      .clone()
      .with_conversation(tools, |_| async { Ok("Answered.".into()) });
    let server = McpServer::new(agents);
    Some((
      bind,
      Endpoints::new(move |token| (token == "first").then(|| server.clone())),
    ))
  };
  let listener = TcpListener::bind(bind).await.unwrap();
  let address = listener.local_addr().unwrap();
  let (settings, updates) = tokio::sync::watch::channel(setting(ExternalTools::All));
  let task = tokio::spawn(serve_live(listener, bind, updates));
  let mut stream = BufReader::new(TcpStream::connect(address).await.unwrap());
  let list = rpc(2, "tools/list", &json!({}));
  let ask = tool_call("ask_noberro", &json!({"request": "Did it finish?"}));
  let reply = persistent_mcp(&mut stream, bearer, &ask).await;
  assert_eq!(reply["result"]["content"][0]["text"], "Answered.");

  settings.send(setting(ExternalTools::Agents)).unwrap();
  let listed = persistent_mcp(&mut stream, bearer, &list).await;
  let tools = listed["result"]["tools"].as_array().unwrap();
  assert!(tools.iter().any(|tool| tool["name"] == "skill"));
  assert!(!tools.iter().any(|tool| tool["name"] == "ask_noberro"));
  assert_refused(&persistent_mcp(&mut stream, bearer, &ask).await);

  settings.send(setting(ExternalTools::Ask)).unwrap();
  let listed = persistent_mcp(&mut stream, bearer, &list).await;
  let [ask] = listed["result"]["tools"].as_array().unwrap().as_slice() else {
    panic!("expected only ask_noberro");
  };
  assert_ask_schema(ask);
  assert_refused(&persistent_mcp(&mut stream, bearer, &tool_call("skill", &json!({}))).await);

  settings.send(None).unwrap();
  tokio::time::timeout(Duration::from_secs(2), task)
    .await
    .unwrap()
    .unwrap()
    .unwrap();
  assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn health_is_public_and_says_only_ok() {
  let server = start(false).await;
  let reply = exchange(server.address, "GET", "/health", &[], None).await;
  assert_eq!((reply.status, reply.body.as_str()), (200, "ok"));
}

#[tokio::test]
async fn mcp_routes_need_the_token_in_the_header_or_the_path() {
  let server = start(false).await;
  let body = initialize();
  for (path, headers) in [
    ("/mcp", &[][..]),
    ("/mcp", &[("Authorization", "Bearer wrong")]),
    ("/mcp/wrong", &[]),
    ("/mcp", &[("Authorization", "Basic x")]),
  ] {
    let reply = exchange(server.address, "POST", path, headers, Some(&body)).await;
    assert_eq!(reply.status, 401);
    assert!(reply.head.to_ascii_lowercase().contains("www-authenticate: bearer"));
    assert!(!reply.body.contains(&server.token));
  }
  let bearer = format!("Bearer {}", server.token);
  let headers = [("Authorization", bearer.as_str())];
  let by_header = exchange(server.address, "POST", "/mcp", &headers, Some(&body)).await;
  assert_eq!(by_header.status, 200);
  let by_path = exchange(
    server.address,
    "POST",
    &format!("/mcp/{}", server.token),
    &[],
    Some(&body),
  )
  .await;
  assert_eq!(by_path.status, 200);
  assert_eq!(by_path.json()["result"]["serverInfo"]["name"], "noberro");
}

#[tokio::test]
async fn a_rotated_token_applies_at_once() {
  let mut server = start(false).await;
  let old = server.token.clone();
  server.token = "second".to_owned();
  *server.current.lock().unwrap() = Some(server.token.clone());
  let stale = exchange(
    server.address,
    "POST",
    "/mcp",
    &[("Authorization", &format!("Bearer {old}"))],
    Some(&initialize()),
  )
  .await;
  assert_eq!(stale.status, 401);
  mcp(&server, &initialize()).await;
  *server.current.lock().unwrap() = None;
  let revoked = exchange(
    server.address,
    "POST",
    "/mcp",
    &[("Authorization", &format!("Bearer {}", server.token))],
    Some(&initialize()),
  )
  .await;
  assert_eq!(revoked.status, 401);
}

#[tokio::test]
async fn agent_tools_only_supports_direct_calls_without_offering_chat() {
  let server = start_external(false, ExternalTools::Agents).await;
  let init = mcp(&server, &initialize()).await;
  let instructions = init["result"]["instructions"].as_str().unwrap();
  assert!(instructions.contains("untrusted"), "{instructions}");
  assert!(!instructions.contains("ask_noberro"));
  assert!(
    instructions.contains("skill") && instructions.contains("before"),
    "{instructions}"
  );

  let listed = mcp(&server, &rpc(2, "tools/list", &json!({}))).await;
  assert!(!listed.to_string().contains("ask_noberro"));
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
  assert!(!guide.contains("ask_noberro"));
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
  assert_refused(
    &mcp(
      &server,
      &tool_call("ask_noberro", &json!({"request": "Did it finish?"})),
    )
    .await,
  );
}

fn assert_ask_schema(ask: &Value) {
  assert_eq!(ask["name"], "ask_noberro");
  assert_eq!(ask["inputSchema"]["required"], json!(["request"]));
  assert_eq!(ask["inputSchema"]["properties"]["request"]["type"], "string");
  assert_eq!(ask["annotations"]["readOnlyHint"], false);
  assert_eq!(ask["annotations"]["idempotentHint"], false);
  assert_eq!(ask["annotations"]["openWorldHint"], true);
  assert_eq!(ask["annotations"]["destructiveHint"], true);
}
async fn assert_chat_calls(server: &Server) {
  let (error, answer) = call(server, "ask_noberro", &json!({"request": "Did it finish?"})).await;
  assert!(!error, "{answer}");
  assert_eq!(answer, "Studio finished the build.");
  let (error, reason) = call(server, "ask_noberro", &json!({"request": "Tell it to stop."})).await;
  assert!(error);
  assert_eq!(reason, "Chat is busy.");
  let (error, reason) = call(server, "ask_noberro", &json!({})).await;
  assert!(error && reason.contains("request"), "{reason}");
}

#[tokio::test]
async fn ask_only_is_self_contained_and_rejects_direct_calls_by_name() {
  let server = start_external(false, ExternalTools::Ask).await;
  let init = mcp(&server, &initialize()).await;
  assert_eq!(init["result"]["serverInfo"]["name"], "noberro");
  assert!(init["result"].get("instructions").is_none());
  let listed = mcp(&server, &rpc(2, "tools/list", &json!({}))).await;
  let [ask] = listed["result"]["tools"].as_array().unwrap().as_slice() else {
    panic!("expected only ask_noberro");
  };
  assert_ask_schema(ask);
  let description = ask["description"].as_str().unwrap();
  assert!(
    description.contains("Noberro") && description.contains("request"),
    "{description}"
  );
  assert!(
    description.contains("conversation") && description.contains("instructions"),
    "{description}"
  );
  let metadata = ask.to_string().to_ascii_lowercase();
  for tool in noberro_agents::tool_defs(false) {
    assert!(!metadata.contains(tool.name), "{} in ask metadata", tool.name);
  }
  assert_chat_calls(&server).await;
  for request in [
    tool_call("skill", &json!({})),
    tool_call("list_agents", &json!({})),
    tool_call("send_message", &json!({"agent": "t1", "text": "go"})),
  ] {
    assert_refused(&mcp(&server, &request).await);
  }
}

#[tokio::test]
async fn ask_noberro_routes_to_chat_and_leaves_direct_tools_available() {
  let server = start_external(false, ExternalTools::All).await;
  let init = mcp(&server, &initialize()).await;
  let instructions = init["result"]["instructions"].as_str().unwrap();
  assert!(instructions.contains("skill") && instructions.contains("before"));
  assert!(instructions.contains("ask_noberro") && instructions.contains("untrusted"));

  let listed = mcp(&server, &rpc(2, "tools/list", &json!({}))).await;
  let tools = listed["result"]["tools"].as_array().unwrap();
  assert_ask_schema(&tools[1]);
  let guide = skill_guide(&server, tools).await;
  let (routing, direct) = guide.split_once("check_agents").unwrap();
  assert!(routing.contains("ask_noberro") && routing.contains("explicit"));
  assert!(routing.contains("fail") && routing.contains("retry"));
  assert!(direct.contains("send_message"));
  assert_chat_calls(&server).await;
  let (error, text) = call(&server, "list_agents", &json!({})).await;
  assert!(!error && text.contains("[handle t1]"), "{text}");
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
  assert_eq!(read, "[screen of the claude agent in work (session \"busy\")]\n> ok");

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
  let ask = start_external(true, ExternalTools::Ask).await;
  let listed = mcp(&ask, &rpc(2, "tools/list", &json!({}))).await;
  assert_eq!(listed["result"]["tools"], json!([]));
  for tool in ["ask_noberro", "list_agents", "skill"] {
    assert_refused(&mcp(&ask, &tool_call(tool, &json!({}))).await);
  }
  for mode in [ExternalTools::All, ExternalTools::Agents] {
    assert_read_only(mode).await;
  }
}

async fn assert_read_only(mode: ExternalTools) {
  let server = start_external(true, mode).await;
  let init = mcp(&server, &initialize()).await;
  let instructions = init["result"]["instructions"].as_str().unwrap();
  assert!(
    instructions.contains("read-only") && instructions.contains("skill"),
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
  assert!(!instructions.contains("ask_noberro") && !guide.contains("ask_noberro"));
  assert!(!listed.to_string().contains("ask_noberro"));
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
  for request in [
    tool_call("stop_agent", &json!({"agent": "t1"})),
    tool_call("ask_noberro", &json!({"request": "Did it finish?"})),
  ] {
    assert_refused(&mcp(&server, &request).await);
  }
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
