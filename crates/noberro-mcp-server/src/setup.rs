//! The commands that add this server to agent harnesses.

use serde_json::json;

/// The MCP server name every setup registers.
pub const SERVER_NAME: &str = "herdr";

/// The endpoint `setup` uses unless told otherwise.
pub const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:3040/mcp";

/// A harness Noberro can be added to, in the order `setup` lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness {
  /// Claude Code.
  ClaudeCode,
  /// Codex.
  Codex,
  /// Grok.
  Grok,
  /// Pi.
  Pi,
  /// omp.
  Omp,
  /// Hermes.
  Hermes,
  /// `OpenClaw`.
  OpenClaw,
  /// Antigravity.
  Antigravity,
  /// Any client that reads a standard `mcpServers` JSON object.
  Json,
}

impl Harness {
  /// Every harness, in listing order.
  pub const ALL: [Self; 9] = [
    Self::ClaudeCode,
    Self::Codex,
    Self::Grok,
    Self::Pi,
    Self::Omp,
    Self::Hermes,
    Self::OpenClaw,
    Self::Antigravity,
    Self::Json,
  ];

  /// The name `setup` takes on the command line.
  pub const fn id(self) -> &'static str {
    match self {
      Self::ClaudeCode => "claude-code",
      Self::Codex => "codex",
      Self::Grok => "grok",
      Self::Pi => "pi",
      Self::Omp => "omp",
      Self::Hermes => "hermes",
      Self::OpenClaw => "openclaw",
      Self::Antigravity => "antigravity",
      Self::Json => "json",
    }
  }

  /// The harness as people write it.
  pub const fn label(self) -> &'static str {
    match self {
      Self::ClaudeCode => "Claude Code",
      Self::Codex => "Codex",
      Self::Grok => "Grok",
      Self::Pi => "Pi",
      Self::Omp => "omp",
      Self::Hermes => "Hermes",
      Self::OpenClaw => "OpenClaw",
      Self::Antigravity => "Antigravity",
      Self::Json => "JSON",
    }
  }

  /// What to do with the setup.
  pub const fn note(self) -> &'static str {
    match self {
      Self::ClaudeCode | Self::Codex | Self::Grok | Self::Pi | Self::OpenClaw | Self::Antigravity => {
        "Run it in a terminal. It adds the server for every project."
      }
      Self::Hermes => {
        "Run it in a terminal. When Hermes asks for the token, copy it from this profile's External apps tab."
      }
      Self::Omp => "Type it in omp. It adds the server for every project.",
      Self::Json => "Merge it into the client's MCP configuration file.",
    }
  }

  /// The command (or, for [`Harness::Json`], the configuration) that adds the server at `endpoint` with `token`.
  pub fn setup(self, endpoint: &str, token: &str) -> String {
    let name = SERVER_NAME;
    let endpoint = endpoint.trim_end_matches('/');
    match self {
      Self::ClaudeCode => {
        format!(
          "claude mcp add --scope user --transport http {name} {endpoint} --header \"Authorization: Bearer {token}\""
        )
      }
      // Neither `codex mcp add` nor `agy mcp add` takes a header: the token goes in the address.
      Self::Codex => format!("codex mcp add {name} --url {endpoint}/{token}"),
      Self::Grok => {
        format!(
          "grok mcp add --scope user --transport http {name} {endpoint} --header \"Authorization: Bearer {token}\""
        )
      }
      Self::Pi => format!("pi mcp add {name} --url {endpoint} --header \"Authorization=Bearer {token}\""),
      Self::Omp => format!("/mcp add {name} --scope user --url {endpoint} --transport http --token {token}"),
      Self::Hermes => format!("hermes mcp add {name} --url {endpoint} --auth header"),
      Self::OpenClaw => format!(
        "openclaw mcp set {name} '{{\"url\":\"{endpoint}\",\"transport\":\"streamable-http\",\"headers\":{{\"Authorization\":\"Bearer {token}\"}}}}'"
      ),
      Self::Antigravity => format!("agy mcp add {name} {endpoint}/{token}"),
      Self::Json => {
        let config = json!({
          "mcpServers": {
            name: {"type": "http", "url": endpoint, "headers": {"Authorization": format!("Bearer {token}")}}
          }
        });
        serde_json::to_string_pretty(&config).unwrap_or_else(|_| config.to_string())
      }
    }
  }

  /// The harness `id` names.
  pub fn from_id(id: &str) -> Option<Self> {
    Self::ALL.into_iter().find(|harness| harness.id() == id)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const ENDPOINT: &str = "http://127.0.0.1:3040/mcp";
  const TOKEN: &str = "tok_EN-1";

  #[test]
  fn every_harness_gets_its_exact_command() {
    let expected = [
      (
        Harness::ClaudeCode,
        "claude mcp add --scope user --transport http herdr http://127.0.0.1:3040/mcp --header \"Authorization: Bearer tok_EN-1\"",
      ),
      (
        Harness::Codex,
        "codex mcp add herdr --url http://127.0.0.1:3040/mcp/tok_EN-1",
      ),
      (
        Harness::Grok,
        "grok mcp add --scope user --transport http herdr http://127.0.0.1:3040/mcp --header \"Authorization: Bearer tok_EN-1\"",
      ),
      (
        Harness::Pi,
        "pi mcp add herdr --url http://127.0.0.1:3040/mcp --header \"Authorization=Bearer tok_EN-1\"",
      ),
      (
        Harness::Omp,
        "/mcp add herdr --scope user --url http://127.0.0.1:3040/mcp --transport http --token tok_EN-1",
      ),
      (
        Harness::Hermes,
        "hermes mcp add herdr --url http://127.0.0.1:3040/mcp --auth header",
      ),
      (
        Harness::OpenClaw,
        "openclaw mcp set herdr '{\"url\":\"http://127.0.0.1:3040/mcp\",\"transport\":\"streamable-http\",\"headers\":{\"Authorization\":\"Bearer tok_EN-1\"}}'",
      ),
      (
        Harness::Antigravity,
        "agy mcp add herdr http://127.0.0.1:3040/mcp/tok_EN-1",
      ),
    ];
    for (harness, command) in expected {
      assert_eq!(harness.setup(ENDPOINT, TOKEN), command, "{}", harness.label());
    }
  }

  #[test]
  fn openclaw_config_is_valid_json() {
    let command = Harness::OpenClaw.setup(ENDPOINT, TOKEN);
    let quoted = command.split('\'').nth(1).unwrap();
    let value: serde_json::Value = serde_json::from_str(quoted).unwrap();
    assert_eq!(value["headers"]["Authorization"], "Bearer tok_EN-1");
  }

  #[test]
  fn json_is_a_standard_mcp_servers_object() {
    let value: serde_json::Value = serde_json::from_str(&Harness::Json.setup(ENDPOINT, TOKEN)).unwrap();
    assert_eq!(
      value,
      json!({"mcpServers": {"herdr": {"type": "http", "url": ENDPOINT, "headers": {"Authorization": "Bearer tok_EN-1"}}}})
    );
  }

  #[test]
  fn ids_round_trip_and_are_unique() {
    for harness in Harness::ALL {
      assert_eq!(Harness::from_id(harness.id()), Some(harness));
    }
    assert_eq!(Harness::from_id("vim"), None);
  }
}
