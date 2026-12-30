//! Reads MCP servers from standard MCP JSON: `{"mcpServers": {name: {...}}}` or one server object.
//!
//! HTTP servers (`url`, optional `type`/`transport` of `http` or `streamable-http`, optional `headers`) and local
//! commands (`command`, `args`, `env`) become [`McpServerConfig`] entries; header values are returned apart so they
//! go to the secret store, never the config file. Valid entries are kept even when others are skipped.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::config::{McpKind, McpServerConfig};
use crate::secrets::{Secrets, SecretsError, keys};

/// Headers the MCP transport sets on every request itself.
const RESERVED_HEADERS: &[&str] = &["accept", "mcp-session-id", "last-event-id", "content-type"];

/// One server read from the JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedServer {
  /// The connector starts off with no tools selected. Its `headers` lists the header names.
  pub config: McpServerConfig,
  /// The header values, by name, for the secret store.
  pub header_values: BTreeMap<String, String>,
}

impl ImportedServer {
  /// Stores the header values under [`keys::mcp_header`].
  pub fn store_headers(&self, secrets: &dyn Secrets) -> Result<(), SecretsError> {
    for (name, value) in &self.header_values {
      secrets.set(&keys::mcp_header(&self.config.id, name), Some(value))?;
    }
    Ok(())
  }
}

/// An entry that could not be read, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
  /// Its name.
  pub name: String,
  /// Why it was skipped.
  pub reason: String,
}

/// What the JSON held.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Imported {
  /// The servers read.
  pub servers: Vec<ImportedServer>,
  /// The entries skipped.
  pub skipped: Vec<Skipped>,
}

/// Nothing could be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ImportError(String);

/// Reads `text`; fails only when nothing can be read.
pub fn parse(text: &str) -> Result<Imported, ImportError> {
  let fail = |message: &str| ImportError(message.to_owned());
  let value: Value = serde_json::from_str(text).map_err(|_| fail("That isn't valid JSON."))?;
  let Value::Object(root) = value else {
    return Err(fail("Paste one MCP server or {\"mcpServers\": {...}}."));
  };
  let entries: Vec<(String, Value)> = match root.get("mcpServers") {
    Some(Value::Object(servers)) if servers.is_empty() => return Err(fail("mcpServers lists no servers.")),
    Some(Value::Object(servers)) => servers
      .iter()
      .map(|(name, value)| (name.clone(), value.clone()))
      .collect(),
    Some(_) => return Err(fail("mcpServers must map server names to servers.")),
    None => {
      let name = root.get("name").and_then(Value::as_str).unwrap_or("server").to_owned();
      vec![(name, Value::Object(root))]
    }
  };
  let mut imported = Imported::default();
  let mut entries = entries;
  entries.sort_by(|a, b| a.0.cmp(&b.0));
  for (name, value) in entries {
    match server(&name, &value) {
      Ok(server) => imported.servers.push(server),
      Err(reason) => imported.skipped.push(Skipped { name, reason }),
    }
  }
  Ok(imported)
}

fn server(name: &str, value: &Value) -> Result<ImportedServer, String> {
  let Value::Object(entry) = value else {
    return Err("isn't a server object".to_owned());
  };
  let declared = entry.get("type").or_else(|| entry.get("transport"));
  let declared = match declared {
    Some(Value::String(kind)) => Some(kind.to_lowercase()),
    Some(_) => return Err("its type must be text".to_owned()),
    None => None,
  };
  let is_command = entry.contains_key("command");
  match declared.as_deref() {
    None => {}
    Some("stdio") if is_command => {}
    Some("stdio") => return Err("uses stdio but has no command".to_owned()),
    Some("sse") => return Err("uses SSE; use its streamable HTTP address".to_owned()),
    Some("http" | "streamable-http" | "streamable_http" | "streamablehttp") if !is_command => {}
    Some(kind) if is_command => return Err(format!("runs a command but says it uses the {kind} transport")),
    Some(kind) => return Err(format!("uses the {kind} transport, which Noberro can't reach")),
  }
  let config = McpServerConfig {
    label: name.to_owned(),
    ..McpServerConfig::new()
  };
  if is_command {
    return command_server(config, entry);
  }
  let url = entry.get("url").and_then(Value::as_str).map_or("", str::trim);
  if url.is_empty() {
    return Err("has no url".to_owned());
  }
  if !is_http_url(url) {
    return Err("its url isn't an http:// or https:// address".to_owned());
  }
  let header_values = headers(entry.get("headers"))?;
  Ok(ImportedServer {
    config: McpServerConfig {
      kind: McpKind::Http,
      url: Some(url.to_owned()),
      headers: header_values.keys().cloned().collect(),
      ..config
    },
    header_values,
  })
}

fn command_server(config: McpServerConfig, entry: &Map<String, Value>) -> Result<ImportedServer, String> {
  let command = entry.get("command").and_then(Value::as_str).map_or("", str::trim);
  if command.is_empty() {
    return Err("its command must be text".to_owned());
  }
  let args = match entry.get("args") {
    None => Vec::new(),
    Some(Value::Array(args)) => args
      .iter()
      .map(|arg| arg.as_str().map(str::to_owned))
      .collect::<Option<Vec<_>>>()
      .ok_or("each of its args must be text")?,
    Some(_) => return Err("its args must be a list".to_owned()),
  };
  let env = match entry.get("env") {
    None => BTreeMap::new(),
    Some(Value::Object(env)) => env
      .iter()
      .map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_owned())))
      .collect::<Option<BTreeMap<_, _>>>()
      .ok_or("each env value must be text")?,
    Some(_) => return Err("its env must map names to text".to_owned()),
  };
  Ok(ImportedServer {
    config: McpServerConfig {
      kind: McpKind::Stdio,
      command: Some(command.to_owned()),
      args,
      env,
      ..config
    },
    header_values: BTreeMap::new(),
  })
}

fn is_http_url(url: &str) -> bool {
  let lower = url.to_ascii_lowercase();
  let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
  rest.is_some_and(|rest| {
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !host.is_empty() && !host.starts_with(':')
  })
}

fn headers(raw: Option<&Value>) -> Result<BTreeMap<String, String>, String> {
  let Some(raw) = raw else {
    return Ok(BTreeMap::new());
  };
  let Value::Object(map) = raw else {
    return Err("headers must map names to text".to_owned());
  };
  let mut pairs = Vec::with_capacity(map.len());
  for (name, value) in map {
    let Value::String(value) = value else {
      return Err(format!("header {name} must be text"));
    };
    pairs.push((name.trim().to_owned(), value.trim().to_owned()));
  }
  if let Some(problem) = header_problem(&pairs) {
    return Err(problem);
  }
  Ok(pairs.into_iter().collect())
}

/// The first problem with `headers`, or `None` when every one can be sent.
pub fn header_problem(headers: &[(String, String)]) -> Option<String> {
  let mut seen: Vec<String> = Vec::new();
  for (name, value) in headers {
    let lower = name.to_ascii_lowercase();
    if name.is_empty() {
      return Some("Each header needs a name.".to_owned());
    }
    if !name.chars().all(is_token_char) {
      return Some(format!("“{name}” is not a valid header name."));
    }
    if RESERVED_HEADERS.contains(&lower.as_str()) {
      return Some(format!("{name} is set by Noberro on every request."));
    }
    if !value.chars().all(|c| c == '\t' || (' '..='~').contains(&c)) {
      return Some(format!("{name} can only hold plain ASCII text."));
    }
    if seen.contains(&lower) {
      return Some(format!("{name} is listed twice."));
    }
    seen.push(lower);
  }
  None
}

/// RFC 9110 token characters.
fn is_token_char(c: char) -> bool {
  c.is_ascii_alphanumeric() || "!#$%&'*+.^_`|~-".contains(c)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::secrets::MemorySecrets;

  fn skipped(text: &str) -> Vec<(String, String)> {
    parse(text)
      .unwrap()
      .skipped
      .into_iter()
      .map(|skip| (skip.name, skip.reason))
      .collect()
  }

  #[test]
  fn reads_http_and_command_servers_with_headers_apart() {
    let imported = parse(
      r#"{"mcpServers": {
        "home": {"type": "http", "url": "http://10.0.0.2:8123/mcp", "headers": {"Authorization": " Bearer t "}},
        "files": {"command": "files-mcp", "args": ["--root", "/tmp"], "env": {"LEVEL": "2"},
                  "enabled": true, "all_tools": true, "enabled_tools": ["read"]},
        "docs": {"transport": "streamable-http", "url": "https://docs.example.com/mcp",
                 "route": "provider", "enabled_tools": ["read"], "hosted_approved": ["read"]}
      }}"#,
    )
    .unwrap();
    assert_eq!(imported.skipped, []);
    let names: Vec<_> = imported
      .servers
      .iter()
      .map(|server| server.config.label.as_str())
      .collect();
    assert_eq!(names, ["docs", "files", "home"]);
    for server in &imported.servers {
      assert_ne!(server.config.id, "");
      assert!(!server.config.all_tools);
      assert_eq!(server.config.enabled_tools, Vec::<String>::new());
      assert_eq!(server.config.hosted_approved, Vec::<String>::new());
    }
    let home = &imported.servers[2];
    assert_eq!(home.config.headers, ["Authorization"]);
    assert_eq!(home.header_values["Authorization"], "Bearer t");
    let files = &imported.servers[1].config;
    assert_eq!(files.kind, McpKind::Stdio);
    assert_eq!(files.command.as_deref(), Some("files-mcp"));
    assert_eq!(files.args, ["--root", "/tmp"]);
    assert_eq!(files.env["LEVEL"], "2");
    let secrets = MemorySecrets::new();
    home.store_headers(&secrets).unwrap();
    assert_eq!(
      secrets
        .get(&keys::mcp_header(&home.config.id, "Authorization"))
        .as_deref(),
      Some("Bearer t")
    );
  }

  #[test]
  fn one_server_object_uses_its_name() {
    let imported = parse(r#"{"name": "solo", "url": "https://solo.example.com/mcp"}"#).unwrap();
    assert_eq!(imported.servers[0].config.label, "solo");
    let unnamed = parse(r#"{"url": "https://solo.example.com/mcp"}"#).unwrap();
    assert_eq!(unnamed.servers[0].config.label, "server");
  }

  #[test]
  fn skips_entries_it_cannot_use_with_a_reason() {
    let skips = skipped(
      r#"{"mcpServers": {
        "a": 3,
        "b": {"type": "sse", "url": "https://x.example.com/sse"},
        "c": {"type": "websocket", "url": "wss://x.example.com"},
        "d": {"type": "http"},
        "e": {"url": "ftp://x.example.com"},
        "f": {"url": "https://x.example.com", "headers": {"Accept": "x"}},
        "g": {"url": "https://x.example.com", "headers": {"X-A": "é"}},
        "h": {"url": "https://x.example.com", "headers": {"Bad Name": "v"}},
        "i": {"type": 2, "url": "https://x.example.com"},
        "j": {"url": "https://x.example.com", "headers": {"X-A": 1}},
        "k": {"command": "x", "args": [1]},
        "l": {"type": "stdio", "url": "https://x.example.com"},
        "m": {"url": "https://x.example.com", "headers": {"X-A": "1", "x-a": "2"}}
      }}"#,
    );
    let reason = |name: &str| skips.iter().find(|(n, _)| n == name).map(|(_, r)| r.clone()).unwrap();
    assert_eq!(reason("a"), "isn't a server object");
    assert_eq!(reason("b"), "uses SSE; use its streamable HTTP address");
    assert_eq!(reason("c"), "uses the websocket transport, which Noberro can't reach");
    assert_eq!(reason("d"), "has no url");
    assert_eq!(reason("e"), "its url isn't an http:// or https:// address");
    assert_eq!(reason("f"), "Accept is set by Noberro on every request.");
    assert_eq!(reason("g"), "X-A can only hold plain ASCII text.");
    assert_eq!(reason("h"), "“Bad Name” is not a valid header name.");
    assert_eq!(reason("i"), "its type must be text");
    assert_eq!(reason("j"), "header X-A must be text");
    assert_eq!(reason("k"), "each of its args must be text");
    assert_eq!(reason("l"), "uses stdio but has no command");
    assert_eq!(reason("m"), "x-a is listed twice.");
  }

  #[test]
  fn fails_only_when_nothing_can_be_read() {
    assert_eq!(parse("nope").unwrap_err().to_string(), "That isn't valid JSON.");
    assert!(parse("[1]").is_err());
    assert_eq!(
      parse(r#"{"mcpServers": {}}"#).unwrap_err().to_string(),
      "mcpServers lists no servers."
    );
    assert!(parse(r#"{"mcpServers": []}"#).is_err());
  }
}
