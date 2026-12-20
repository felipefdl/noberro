//! `Agents::send_with_file` against `fake-hc`: the file is put beside the terminal first, then the message carries its
//! path.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "test setup")]

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Window};
use serde_json::Value;

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc");

fn agents(log: &std::path::Path, read_only: bool) -> Agents {
  let mut config = HcConfig::new(FAKE);
  config.args = vec!["connect".into(), "--call-log".into(), log.into()];
  Agents::new(
    HcClient::new(config),
    Window::new("/nonexistent/herdr-app", None),
    read_only,
  )
}

fn calls(log: &std::path::Path) -> Vec<Value> {
  std::fs::read_to_string(log)
    .unwrap_or_default()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect()
}

#[tokio::test]
async fn the_file_lands_beside_the_terminal_before_the_message_names_it() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let outcome = agents(&log, false)
    .send_with_file(
      "t1",
      "screen.png",
      &[1, 2, 3, 4, 5, 6],
      "Move the button here.",
      "The ring marks the spot.",
    )
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert!(
    outcome
      .text
      .starts_with("Sent to the claude agent in work (session \"busy\")."),
    "the agent in words, never its handle: {}",
    outcome.text
  );
  let calls = calls(&log);
  let put = calls.iter().position(|call| call["method"] == "terminal.put").unwrap();
  let send = calls.iter().position(|call| call["method"] == "terminal.send").unwrap();
  assert!(put < send);
  assert_eq!(calls[put]["params"]["terminal"], "t1");
  assert_eq!(calls[put]["params"]["name"], "screen.png");
  assert_eq!(calls[put]["params"]["data"], 8, "six bytes as base64");
  assert_eq!(
    calls[send]["params"]["text"],
    "Move the button here. File: /tmp/hc-put/t1/screen.png (The ring marks the spot.)"
  );
}

#[tokio::test]
async fn read_only_tools_send_nothing_and_a_missing_agent_fails_before_the_message() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let refused = agents(&log, true)
    .send_with_file("t1", "a.png", &[1], "Look.", "")
    .await;
  assert!(refused.is_error);
  assert_eq!(calls(&log), Vec::<Value>::new());
  let missing = agents(&log, false)
    .send_with_file("missing", "a.png", &[1], "Look.", "")
    .await;
  assert!(missing.is_error, "{}", missing.text);
  assert!(!calls(&log).iter().any(|call| call["method"] == "terminal.send"));
}

#[tokio::test]
async fn a_misheard_project_with_two_agents_asks_which_one_before_sending() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let outcome = agents(&log, false)
    .send_with_file("wrok", "a.png", &[1], "Look.", "")
    .await;
  assert!(outcome.is_error);
  assert!(
    outcome.text.starts_with("Several agents match \"work\":")
      && outcome.text.contains("[handle t1]")
      && outcome.text.contains("[handle t2]"),
    "{}",
    outcome.text
  );
  assert!(
    !calls(&log)
      .iter()
      .any(|call| call["method"] == "terminal.put" || call["method"] == "terminal.send")
  );
}
