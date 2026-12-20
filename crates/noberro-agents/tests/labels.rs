//! How an agent's program is named in what the tools say, through `fake-hc` with a scenario.
#![allow(
  clippy::unwrap_used,
  reason = "test helpers outside #[test] functions may unwrap too"
)]

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Window};
use serde_json::json;

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc");

/// A Claude Code agent as hc reports it: started as `claude <task>`, a status without `app`, and its version number
/// as the foreground process name.
#[tokio::test]
async fn an_agent_without_a_status_app_is_named_by_its_command_not_its_foreground_name() {
  let dir = tempfile::tempdir().unwrap();
  let scenario = dir.path().join("scenario.json");
  let terminal = json!({
    "address": "t1", "argv": ["claude", "task"], "cwd": "/tmp", "created_ms": 1_000, "state": "live",
    "status": {"state": "working"}, "status_ms": 2_000, "title": "", "labels": {},
    "foreground": {"name": "2.1.337", "cwd": "/tmp", "argv": ["2.1.337"]},
  });
  std::fs::write(&scenario, json!({"terminals": [terminal]}).to_string()).unwrap();
  let mut config = HcConfig::new(FAKE);
  config.args = vec!["connect".into(), "--scenario".into(), scenario.into()];
  let agents = Agents::new(HcClient::new(config), Window::new("/nonexistent/herdr-app", None), true);

  let mention = agents.resolve("t1").await.unwrap();
  assert_eq!(mention.label, "the claude agent in tmp");
  let listed = agents.call("list_agents", json!({})).await;
  assert!(listed.text.contains("claude in /tmp"), "{}", listed.text);
  assert!(!listed.text.contains("2.1.337"), "{}", listed.text);
}
