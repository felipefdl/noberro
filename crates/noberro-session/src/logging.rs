//! What the log holds.
//!
//! Every crate of the workspace logs what happened at INFO, with long arguments and results shortened. The detail
//! that explains a conversation is logged at DEBUG: transcripts and tool calls in full, the prompts and tools a
//! session opens with, every event on the provider's wire (audio as sizes only), and each thing the session or a
//! provider derives from them, with the reason. `[app] debug_logs` turns DEBUG on for the workspace's crates
//! ([`directives`]); nothing else checks the setting.
//!
//! Credentials are never logged at any level: API keys and the MCP bearer token are never formatted, and the wire
//! events that carry MCP header values go through [`redacted`] first.

use serde_json::Value;

/// The crates whose DEBUG lines `[app] debug_logs` turns on.
const CRATES: [&str; 7] = [
  "noberro_agents",
  "noberro_app",
  "noberro_audio",
  "noberro_cli",
  "noberro_mcp_server",
  "noberro_remote",
  "noberro_session",
];

/// The log filter, in `tracing` directive syntax: `base` for everything, and DEBUG for this workspace's crates when
/// `debug_logs` is on.
pub fn directives(base: &str, debug_logs: bool) -> String {
  if !debug_logs {
    return base.to_owned();
  }
  CRATES.iter().fold(base.to_owned(), |mut filter, name| {
    filter.push(',');
    filter.push_str(name);
    filter.push_str("=debug");
    filter
  })
}

/// `event` with every credential it can carry replaced: the `authorization` and the values of the `headers` of an
/// MCP tool definition, at any depth.
pub fn redacted(event: &Value) -> Value {
  match event {
    Value::Object(fields) => Value::Object(
      fields
        .iter()
        .map(|(key, value)| {
          let value = if key.eq_ignore_ascii_case("authorization") {
            Value::String("[redacted]".to_owned())
          } else if key.eq_ignore_ascii_case("headers") {
            match value {
              Value::Object(headers) => Value::Object(
                headers
                  .keys()
                  .map(|name| (name.clone(), Value::String("[redacted]".to_owned())))
                  .collect(),
              ),
              _ => Value::String("[redacted]".to_owned()),
            }
          } else {
            redacted(value)
          };
          (key.clone(), value)
        })
        .collect(),
    ),
    Value::Array(items) => Value::Array(items.iter().map(redacted).collect()),
    other => other.clone(),
  }
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  #[test]
  fn debug_logs_raise_only_this_workspaces_crates() {
    assert_eq!(directives("info", false), "info");
    let on = directives("info", true);
    assert!(on.starts_with("info,"));
    assert!(on.contains("noberro_session=debug") && on.contains("noberro_agents=debug"));
    assert!(!on.contains("rmcp"), "other crates stay at the base level: {on}");
  }

  #[test]
  fn credentials_of_mcp_tools_are_replaced_at_any_depth() {
    let event = json!({
      "type": "session.start",
      "session": {"delegation": {"responses": {"tools": [
        {"type": "mcp", "server_label": "docs", "authorization": "secret-token",
         "headers": {"X-Key": "secret-value"}},
        {"type": "function", "name": "check_agents"},
      ]}}},
    });
    let text = redacted(&event).to_string();
    assert!(!text.contains("secret"), "{text}");
    assert!(text.contains("\"X-Key\":\"[redacted]\"") && text.contains("\"authorization\":\"[redacted]\""));
    assert!(
      text.contains("check_agents") && text.contains("docs"),
      "everything else is kept: {text}"
    );
  }
}
