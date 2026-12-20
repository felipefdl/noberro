//! `send_message` against `fake-hc`: text written as a report about the person reaches no agent; text in the person's
//! own voice is sent.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "test setup")]

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Window};
use serde_json::{Value, json};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc");

fn agents(log: &std::path::Path) -> Agents {
  let mut config = HcConfig::new(FAKE);
  config.args = vec!["connect".into(), "--call-log".into(), log.into()];
  Agents::new(
    HcClient::new(config),
    Window::new("/nonexistent/herdr-app", None),
    false,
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
async fn a_report_about_the_person_is_refused_and_reaches_no_agent() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let outcome = agents(&log)
    .call(
      "send_message",
      json!({"agent": "t1", "text": "Show only the character count. The user wants to remove the token estimate."}),
    )
    .await;
  assert!(outcome.is_error);
  assert_eq!(
    outcome.text,
    "Not sent: this reads as a report about the person (\"The user wants…\"). Write it in their own voice, as they \
     would type it themselves (\"I want…\", or the request itself), and send it again."
  );
  assert_eq!(calls(&log), Vec::<Value>::new());
}

#[tokio::test]
async fn text_in_the_persons_own_voice_is_sent() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let text = "I want to remove the token estimate. When the user connects, read the device parameter.";
  let outcome = agents(&log)
    .call("send_message", json!({"agent": "t1", "text": text}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  let calls = calls(&log);
  let send = calls.iter().find(|call| call["method"] == "terminal.send").unwrap();
  assert_eq!(send["params"]["terminal"], "t1");
  assert_eq!(send["params"]["text"], text);
}
