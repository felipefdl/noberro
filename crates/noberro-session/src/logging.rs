//! What the log holds.
//!
//! INFO includes voice admission decisions and their reasons, accepted exchanges and shortened tool calls.
//! DEBUG adds timing, full tool results, prompts, and wire events. Providers strip provisional transcripts before
//! wire logging. Audio is logged as sizes, never samples. `[app] debug_logs` turns DEBUG on for the workspace's
//! crates ([`directives`]).
//!
//! Credentials are never logged at any level: API keys and the MCP bearer token are never formatted, and the wire
//! events that carry MCP header values go through [`redacted`] first.

use serde_json::Value;

/// A spawned task does not inherit the caller's tracing dispatcher. Silence the writer's
/// actor and each provider loop independently, including wire events and tool arguments.
pub(crate) async fn session_task(private: bool, task: impl Future<Output = ()>) {
  use tracing::instrument::WithSubscriber as _;

  if private {
    task.with_subscriber(tracing::Dispatch::none()).await;
  } else {
    task.await;
  }
}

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

/// Automatic work notes include terminal text and the corresponding request. Do not copy either
/// into the detailed log, including when a provider has quoted the note in another JSON string.
pub(crate) fn model_text(text: &str) -> &str {
  if text.contains(r#"{"work":[{"#) || text.contains(r#"{\"work\":[{"#) {
    "[agent work omitted]"
  } else {
    text
  }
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
    Value::String(text) => Value::String(model_text(text).to_owned()),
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
  fn automatic_work_stays_out_of_wire_logs_even_when_nested_in_a_prompt() {
    let work = json!({"work": [{"terminal": "private output"}]}).to_string();
    let event = json!({"instructions": format!("Work follows.\n{work}"), "quoted": json!({"text": work}).to_string()});
    assert!(!redacted(&event).to_string().contains("private output"));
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
