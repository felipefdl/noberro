//! An MCP server as a tool source, through the official `rmcp` client: Streamable HTTP with per-server headers, or a
//! local command over stdio.
//!
//! The client connects on first use and again after a transport failure: a call that fails on the transport
//! reconnects and retries once, and a failed watch drops the connection so the next one reconnects.

use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use http::{HeaderName, HeaderValue};
use rmcp::ServiceExt as _;
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock};
use rmcp::service::{RoleClient, RunningService, ServiceError};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use serde_json::{Map, Value, json};
use tokio::sync::Mutex;

use super::{CallResult, Listing, SourceTool, ToolSource, WatchReply};
use crate::config::{McpKind, McpServerConfig};
use crate::util::BoxFuture;

type Client = RunningService<RoleClient, ()>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const CALL_TIMEOUT: Duration = Duration::from_secs(90);
/// How much longer than its own wait a watch call may take.
const WATCH_GRACE: Duration = Duration::from_secs(15);
/// Most characters of one tool result.
const MAX_OUTPUT: usize = 16_000;

/// One MCP server.
pub struct McpSource {
  config: McpServerConfig,
  headers: BTreeMap<String, String>,
  key: String,
  client: Mutex<Option<Arc<Client>>>,
  /// Whether the connected server actually listed its configured watch tool.
  watch_listed: AtomicBool,
}

impl McpSource {
  /// The server `config`, sending `headers` (name to value) with every HTTP request.
  pub fn new(config: McpServerConfig, headers: BTreeMap<String, String>) -> Self {
    let mut hasher = DefaultHasher::new();
    headers.hash(&mut hasher);
    let definition = serde_json::to_string(&config).unwrap_or_default();
    let key = format!("mcp:{definition}:{:x}", hasher.finish());
    Self {
      config,
      headers,
      key,
      client: Mutex::new(None),
      watch_listed: AtomicBool::new(false),
    }
  }

  /// The live client, connecting when there is none.
  async fn client(&self) -> Result<Arc<Client>, String> {
    let mut slot = self.client.lock().await;
    if let Some(client) = slot.as_ref() {
      return Ok(client.clone());
    }
    let client = Arc::new(self.open().await?);
    *slot = Some(client.clone());
    drop(slot);
    Ok(client)
  }

  /// Forgets `client` if it is still the live one; dropping the last handle closes it.
  async fn drop_client(&self, client: &Arc<Client>) {
    let mut slot = self.client.lock().await;
    if slot.as_ref().is_some_and(|live| Arc::ptr_eq(live, client)) {
      *slot = None;
    }
  }

  async fn open(&self) -> Result<Client, String> {
    let label = &self.config.label;
    let opening = async {
      match self.config.kind {
        McpKind::Http => {
          let url = self
            .config
            .url
            .as_deref()
            .filter(|url| !url.is_empty())
            .ok_or("it has no url")?;
          let config = StreamableHttpClientTransportConfig::with_uri(url).custom_headers(header_map(&self.headers)?);
          let transport = StreamableHttpClientTransport::with_client(reqwest::Client::new(), config);
          ().serve(transport).await.map_err(|error| error.to_string())
        }
        McpKind::Stdio => {
          let program = self
            .config
            .command
            .as_deref()
            .filter(|c| !c.is_empty())
            .ok_or("it has no command")?;
          let mut command = tokio::process::Command::new(program);
          command.args(&self.config.args).envs(&self.config.env);
          let (transport, _) = TokioChildProcess::builder(command)
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("could not start {program}: {error}"))?;
          ().serve(transport).await.map_err(|error| error.to_string())
        }
      }
    };
    match tokio::time::timeout(CONNECT_TIMEOUT, opening).await {
      Ok(Ok(client)) => {
        tracing::info!(server = %label, "MCP server connected");
        Ok(client)
      }
      Ok(Err(error)) => Err(error),
      Err(_) => Err(format!("no answer within {} s", CONNECT_TIMEOUT.as_secs())),
    }
  }

  async fn list_once(&self) -> Result<Listing, (Option<Arc<Client>>, String)> {
    let client = self.client().await.map_err(|error| (None, error))?;
    let tools = match tokio::time::timeout(CONNECT_TIMEOUT, client.list_all_tools()).await {
      Ok(Ok(tools)) => tools,
      Ok(Err(error)) => return Err((Some(client), error.to_string())),
      Err(_) => return Err((Some(client), "listing tools timed out".to_owned())),
    };
    // Noberro's handshake and skill are for external clients, not for the session behind this connector.
    let allowed = |name: &str| !external_only(&client, name);
    self.watch_listed.store(
      self
        .config
        .watch_tool
        .as_deref()
        .filter(|watch| allowed(watch))
        .is_some_and(|watch| tools.iter().any(|tool| tool.name == watch)),
      Ordering::Relaxed,
    );
    let tools = tools
      .into_iter()
      .filter(|tool| self.config.offers_local_tool(&tool.name) && allowed(&tool.name))
      .map(|tool| SourceTool {
        description: tool
          .description
          .as_deref()
          .map(str::to_owned)
          .or_else(|| tool.title.clone())
          .unwrap_or_else(|| tool.name.to_string()),
        name: tool.name.into_owned(),
        parameters: Value::Object((*tool.input_schema).clone()),
      })
      .collect();
    let instructions = if is_noberro(&client) {
      None
    } else {
      client.peer_info().and_then(|info| info.instructions.clone())
    };
    Ok(Listing { tools, instructions })
  }

  /// Calls `tool` once on the live client.
  async fn call_once(
    &self,
    client: &Client,
    tool: &str,
    arguments: Map<String, Value>,
    limit: Duration,
  ) -> Result<CallToolResult, CallFailure> {
    if external_only(client, tool) {
      return Err(CallFailure::Tool(
        "This tool is only available to external clients.".to_owned(),
      ));
    }
    let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments);
    match tokio::time::timeout(limit, client.call_tool(params)).await {
      Ok(Ok(result)) => Ok(result),
      Ok(Err(ServiceError::McpError(error))) => Err(CallFailure::Tool(error.message.into_owned())),
      Ok(Err(error)) => Err(CallFailure::Transport(error.to_string())),
      Err(_) => Err(CallFailure::Transport(format!("timed out after {} s", limit.as_secs()))),
    }
  }
}

fn is_noberro(client: &Client) -> bool {
  client
    .peer_info()
    .is_some_and(|info| info.server_info.as_ref().is_some_and(|server| server.name == "noberro"))
}

fn external_only(client: &Client, tool: &str) -> bool {
  super::asks_noberro(tool) || (tool == super::agents::SKILL_TOOL && is_noberro(client))
}

enum CallFailure {
  /// The server answered with an error.
  Tool(String),
  /// The connection failed or timed out; it is dropped.
  Transport(String),
}

fn header_map(headers: &BTreeMap<String, String>) -> Result<HashMap<HeaderName, HeaderValue>, String> {
  headers
    .iter()
    .map(|(name, value)| {
      let header =
        HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| format!("{name} is not a header name"))?;
      let value = HeaderValue::from_str(value.trim()).map_err(|_| format!("{name} can only hold plain ASCII text"))?;
      Ok((header, value))
    })
    .collect()
}

/// The content of a result as text for the model.
fn flatten(content: &[ContentBlock]) -> String {
  let parts: Vec<String> = content
    .iter()
    .map(|block| match block {
      ContentBlock::Text(text) => text.text.clone(),
      ContentBlock::Image(image) => format!("[image: {}]", image.mime_type),
      ContentBlock::Audio(audio) => format!("[audio: {}]", audio.mime_type),
      ContentBlock::Resource(resource) => serde_json::to_value(&resource.resource)
        .ok()
        .and_then(|value| value.get("text").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| "[resource]".to_owned()),
      ContentBlock::ResourceLink(link) => format!("[link: {} {}]", link.name, link.uri),
      _ => "[content]".to_owned(),
    })
    .collect();
  let joined = parts.join("\n");
  if joined.is_empty() {
    "(no output)".to_owned()
  } else {
    cap(joined)
  }
}

fn cap(text: String) -> String {
  if text.chars().count() <= MAX_OUTPUT {
    return text;
  }
  let head: String = text.chars().take(MAX_OUTPUT).collect();
  format!("{head}\n…[truncated]")
}

impl ToolSource for McpSource {
  fn key(&self) -> &str {
    &self.key
  }

  fn label(&self) -> &str {
    &self.config.label
  }

  fn prefixed(&self) -> bool {
    true
  }

  fn list(&self) -> BoxFuture<'_, Result<Listing, String>> {
    Box::pin(async move {
      match self.list_once().await {
        Ok(listing) => Ok(listing),
        Err((None, error)) => Err(error),
        // A stale connection: reconnect once.
        Err((Some(client), _)) => {
          self.drop_client(&client).await;
          self.list_once().await.map_err(|(_, error)| error)
        }
      }
    })
  }

  fn call(&self, tool: String, arguments: Value) -> BoxFuture<'_, CallResult> {
    Box::pin(async move {
      let arguments = match arguments {
        Value::Object(object) => object,
        _ => Map::new(),
      };
      let mut retried = false;
      loop {
        let client = match self.client().await {
          Ok(client) => client,
          Err(error) => return CallResult::error(format!("could not reach the {} server: {error}", self.config.label)),
        };
        match self.call_once(&client, &tool, arguments.clone(), CALL_TIMEOUT).await {
          Ok(result) => {
            return CallResult {
              is_error: result.is_error == Some(true),
              structured: result.structured_content,
              ..CallResult::text(flatten(&result.content))
            };
          }
          Err(CallFailure::Tool(error)) => return CallResult::error(cap(error)),
          Err(CallFailure::Transport(error)) => {
            self.drop_client(&client).await;
            if retried {
              return CallResult::error(cap(error));
            }
            tracing::info!(server = %self.config.label, %error, "MCP call failed on the transport; reconnecting");
            retried = true;
          }
        }
      }
    })
  }

  fn watches(&self) -> bool {
    self.watch_listed.load(Ordering::Relaxed)
  }

  fn watch(&self, cursor: Option<String>, wait: Duration) -> BoxFuture<'_, Result<WatchReply, String>> {
    Box::pin(async move {
      let tool = self
        .config
        .watch_tool
        .as_deref()
        .ok_or("this server has no watch tool")?;
      let client = self.client().await?;
      let mut arguments = Map::new();
      arguments.insert("wait_seconds".to_owned(), json!(wait.as_secs()));
      if let Some(cursor) = cursor {
        arguments.insert("cursor".to_owned(), Value::String(cursor));
      }
      let result = match self.call_once(&client, tool, arguments, wait + WATCH_GRACE).await {
        Ok(result) => result,
        Err(CallFailure::Tool(error)) => return Err(error),
        Err(CallFailure::Transport(error)) => {
          self.drop_client(&client).await;
          return Err(error);
        }
      };
      if result.is_error == Some(true) {
        return Err(flatten(&result.content));
      }
      watch_reply(&result).ok_or_else(|| "the watch tool returned no cursor and updates".to_owned())
    })
  }

  fn close(&self) -> BoxFuture<'_, ()> {
    Box::pin(async move {
      if self.client.lock().await.take().is_some() {
        tracing::info!(server = %self.config.label, "MCP server disconnected");
      }
    })
  }
}

/// `{cursor, updates}` from the structured content, or from the text when the server only sends text.
fn watch_reply(result: &CallToolResult) -> Option<WatchReply> {
  if let Some(structured) = &result.structured_content {
    return serde_json::from_value(structured.clone()).ok();
  }
  result.content.iter().find_map(|block| match block {
    ContentBlock::Text(text) => serde_json::from_str(&text.text).ok(),
    _ => None,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn watch_replies_come_from_structured_content_or_text() {
    let mut result = CallToolResult::success(vec![ContentBlock::text("ignored")]);
    result.structured_content = Some(json!({"cursor": "c2", "updates": ["Done."]}));
    assert_eq!(
      watch_reply(&result),
      Some(WatchReply {
        about: Vec::new(),
        cursor: "c2".to_owned(),
        updates: vec!["Done.".to_owned()],
        plain: Vec::new(),
      })
    );
    let text = CallToolResult::success(vec![ContentBlock::text(r#"{"cursor":"c3","updates":[]}"#)]);
    assert_eq!(watch_reply(&text).map(|reply| reply.cursor).as_deref(), Some("c3"));
    assert_eq!(
      watch_reply(&CallToolResult::success(vec![ContentBlock::text("hi")])),
      None
    );
  }

  #[test]
  fn results_flatten_to_text_and_cap() {
    assert_eq!(flatten(&[]), "(no output)");
    assert_eq!(flatten(&[ContentBlock::text("a"), ContentBlock::text("b")]), "a\nb");
    let long = flatten(&[ContentBlock::text("x".repeat(MAX_OUTPUT + 5))]);
    assert!(long.ends_with("…[truncated]"));
  }

  #[test]
  fn bad_headers_are_refused() {
    assert!(header_map(&BTreeMap::from([("X Bad".to_owned(), "v".to_owned())])).is_err());
    assert!(header_map(&BTreeMap::from([("X-Ok".to_owned(), "naïve".to_owned())])).is_err());
    assert_eq!(
      header_map(&BTreeMap::from([("X-Ok".to_owned(), " v ".to_owned())]))
        .unwrap()
        .len(),
      1
    );
  }

  #[test]
  fn keys_change_with_the_definition_and_the_header_values() {
    let config = McpServerConfig {
      label: "home".to_owned(),
      url: Some("http://10.0.0.2/mcp".to_owned()),
      ..McpServerConfig::default()
    };
    let a = McpSource::new(config.clone(), BTreeMap::from([("A".to_owned(), "1".to_owned())]));
    let b = McpSource::new(config.clone(), BTreeMap::from([("A".to_owned(), "2".to_owned())]));
    let c = McpSource::new(config, BTreeMap::from([("A".to_owned(), "1".to_owned())]));
    assert_ne!(a.key(), b.key());
    assert_eq!(a.key(), c.key());
  }

  #[tokio::test]
  async fn a_server_without_an_address_is_unavailable() {
    let source = McpSource::new(
      McpServerConfig {
        label: "x".to_owned(),
        ..McpServerConfig::default()
      },
      BTreeMap::new(),
    );
    assert_eq!(source.list().await, Err("it has no url".to_owned()));
    let result = source.call("t".to_owned(), json!({})).await;
    assert!(result.is_error);
  }
}
