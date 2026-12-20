//! The herdr-core client against `fake-hc`, a stand-in for `hc connect`.
#![allow(
  clippy::unwrap_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap, panic, and index too"
)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use noberro_agents::hc::{HcClient, HcConfig, HcError};
use serde_json::{Value, json};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc");

struct Fixture {
  _dir: tempfile::TempDir,
  spawn_log: PathBuf,
}

impl Fixture {
  fn new() -> Self {
    let dir = tempfile::tempdir().unwrap();
    let spawn_log = dir.path().join("spawns");
    Self { _dir: dir, spawn_log }
  }

  fn config(&self) -> HcConfig {
    let mut config = HcConfig::new(FAKE);
    config.args = vec!["connect".into(), "--spawn-log".into(), self.spawn_log.clone().into()];
    config.backoff_base = Duration::from_millis(200);
    config
  }

  fn client(&self) -> HcClient {
    HcClient::new(self.config())
  }

  fn spawns(&self) -> usize {
    spawns(&self.spawn_log)
  }
}

fn spawns(path: &Path) -> usize {
  std::fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

async fn pid(client: &HcClient) -> u64 {
  let value: Value = client
    .call("fake.pid", &json!({}), Duration::from_secs(5))
    .await
    .unwrap();
  value["pid"].as_u64().unwrap()
}

#[tokio::test]
async fn typed_calls_decode_answers() {
  let fixture = Fixture::new();
  let client = fixture.client();
  assert_eq!(client.server_status().await.unwrap().version, "0.0.0-fake");
  let live = client.list(false).await.unwrap();
  assert_eq!(
    live.iter().map(|t| t.address.as_str()).collect::<Vec<_>>(),
    ["t1", "t2"]
  );
  assert_eq!(live[0].status.as_ref().unwrap().state, "working");
  assert_eq!(client.list(true).await.unwrap().len(), 3);
  assert_eq!(client.templates().await.unwrap()[0].name, "reviewer");
  assert_eq!(client.get("t1").await.unwrap().name.as_deref(), Some("name-t1"));
  assert_eq!(client.read("t1", 40).await.unwrap().text, "screen of t1\n> ok");
  assert_eq!(client.interrupt("t1").await.unwrap().outcome, "stopped");
  assert_eq!(client.kill("t1").await.unwrap().state, "finished");
  let waited = client.wait("t1", Duration::ZERO).await.unwrap();
  assert!(!waited.ended);
  assert_eq!(waited.reason, "timeout");
  let sent = client.send("t1", "hello", Some(Duration::from_secs(5))).await.unwrap();
  assert_eq!(sent.wait.unwrap().status.as_deref(), Some("done"));
  assert!(client.send("t1", "hello", None).await.unwrap().wait.is_none());
}

#[tokio::test]
async fn hc_errors_keep_their_kind_and_read_plainly() {
  let fixture = Fixture::new();
  let client = fixture.client();
  let missing = client.read("missing", 0).await.unwrap_err();
  assert_eq!(missing.kind(), Some("not_found"));
  assert_eq!(
    missing.to_string(),
    "no terminal \"missing\": list the agents to see their addresses"
  );
  assert_eq!(
    client.send("blocked", "x", None).await.unwrap_err().kind(),
    Some("blocked")
  );
  let unknown = client
    .call::<_, Value>("no.such", &json!({}), Duration::from_secs(5))
    .await
    .unwrap_err();
  assert_eq!(unknown.kind(), Some("unknown_method"));
  // An error answer leaves the child healthy and reusable.
  assert_eq!(fixture.spawns(), 1);
}

#[tokio::test]
async fn sequential_calls_share_one_child() {
  let fixture = Fixture::new();
  let client = fixture.client();
  let first = pid(&client).await;
  for _ in 0..5 {
    client.list(false).await.unwrap();
  }
  assert_eq!(pid(&client).await, first);
  assert_eq!(fixture.spawns(), 1);
}

#[tokio::test]
async fn a_slow_call_does_not_hold_up_a_quick_one() {
  let fixture = Fixture::new();
  let client = fixture.client();
  let slow_client = client.clone();
  let slow = tokio::spawn(async move { slow_client.wait("t1", Duration::from_secs(2)).await });
  tokio::time::sleep(Duration::from_millis(200)).await;
  let started = Instant::now();
  client.templates().await.unwrap();
  assert!(
    started.elapsed() < Duration::from_secs(1),
    "the quick call waited {:?}",
    started.elapsed()
  );
  assert_eq!(slow.await.unwrap().unwrap().reason, "timeout");
  assert_eq!(fixture.spawns(), 2);
}

#[tokio::test]
async fn answers_are_matched_by_id_past_unrelated_lines() {
  let fixture = Fixture::new();
  let client = fixture.client();
  let value: Value = client
    .call("fake.noise", &json!({}), Duration::from_secs(5))
    .await
    .unwrap();
  assert!(value["pid"].is_u64());
  assert!(client.list(false).await.is_ok());
  assert_eq!(fixture.spawns(), 1);
}

#[tokio::test]
async fn an_exited_child_is_reported_then_replaced_after_the_backoff() {
  let fixture = Fixture::new();
  let client = fixture.client();
  let before = pid(&client).await;

  let lost = client
    .call::<_, Value>("fake.exit", &json!({}), Duration::from_secs(5))
    .await
    .unwrap_err();
  assert!(
    matches!(&lost, HcError::Disconnected { reason } if reason == "fake hc exits on request"),
    "{lost:?}"
  );

  let early = client.list(false).await.unwrap_err();
  assert!(matches!(early, HcError::Unavailable { .. }), "{early:?}");

  tokio::time::sleep(Duration::from_millis(250)).await;
  assert_ne!(pid(&client).await, before);
  assert_eq!(fixture.spawns(), 2);
}

#[tokio::test]
async fn a_missing_program_fails_fast_with_a_growing_backoff() {
  let mut config = HcConfig::new("/no/such/noberro-test-binary");
  config.backoff_base = Duration::from_millis(50);
  let client = HcClient::new(config);

  let first = client.list(false).await.unwrap_err();
  let HcError::Unavailable { reason, retry_in } = &first else {
    panic!("{first:?}")
  };
  assert!(
    reason.starts_with("cannot start `/no/such/noberro-test-binary connect`"),
    "{reason}"
  );
  assert_eq!(*retry_in, Duration::from_millis(50));

  let started = Instant::now();
  let again = client.list(false).await.unwrap_err();
  assert!(started.elapsed() < Duration::from_millis(50));
  assert!(matches!(again, HcError::Unavailable { retry_in, .. } if retry_in <= Duration::from_millis(50)));

  tokio::time::sleep(Duration::from_millis(60)).await;
  let doubled = client.list(false).await.unwrap_err();
  assert!(matches!(doubled, HcError::Unavailable { retry_in, .. } if retry_in == Duration::from_millis(100)));
}

#[tokio::test]
async fn a_child_that_exits_at_start_reports_what_it_said() {
  let fixture = Fixture::new();
  let mut config = fixture.config();
  config.args.push("--fail".into());
  let error = HcClient::new(config).list(false).await.unwrap_err();
  assert!(error.to_string().contains("the core is not running"), "{error}");
}

#[tokio::test]
async fn a_late_answer_times_out_and_the_next_call_uses_a_new_child() {
  let fixture = Fixture::new();
  let client = fixture.client();
  let late = client
    .call::<_, Value>(
      "terminal.wait",
      &json!({"terminal": "t1", "timeout": 3}),
      Duration::from_millis(200),
    )
    .await
    .unwrap_err();
  assert!(
    matches!(&late, HcError::Timeout { method, .. } if method == "terminal.wait"),
    "{late:?}"
  );
  // A timeout is not a failure of hc connect: no backoff, and the next call starts at once.
  assert_eq!(client.list(false).await.unwrap().len(), 2);
  assert_eq!(fixture.spawns(), 2);
}
