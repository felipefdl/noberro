//! `check_agents`, `ignore_agents`, `unignore_agents`, and `watch_agents` end to end through the in-process API,
//! `fake-hc` with a scenario file the tests change between calls.
#![allow(
  clippy::unwrap_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap, panic, and index too"
)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::memory::MemoryFile;
use noberro_agents::{Agents, ExternalTools, Mention, Pace, Window};
use serde_json::{Value, json};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc");

struct Client {
  agents: Agents,
}

impl Client {
  async fn call(&self, tool: &str, arguments: Value) -> (bool, String) {
    let outcome = self.agents.call(tool, arguments).await;
    (outcome.is_error, outcome.text)
  }

  /// `watch_agents`: the text, the updates, and the cursor.
  async fn watch(&self, arguments: Value) -> (String, Vec<String>, String) {
    let outcome = self.agents.call("watch_agents", arguments).await;
    assert!(!outcome.is_error, "{}", outcome.text);
    let structured = outcome.structured.unwrap();
    let updates = structured["updates"]
      .as_array()
      .unwrap()
      .iter()
      .map(|update| update.as_str().unwrap().into())
      .collect();
    (outcome.text, updates, structured["cursor"].as_str().unwrap().to_owned())
  }

  fn tools(&self) -> Vec<String> {
    let mut names: Vec<String> = self
      .agents
      .tool_defs()
      .iter()
      .map(|tool| tool.name.to_owned())
      .collect();
    names.sort();
    names
  }
}

struct Fixture {
  dir: tempfile::TempDir,
  scenario: PathBuf,
}

impl Fixture {
  fn new(scenario: &Value) -> Self {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scenario.json");
    std::fs::write(&path, scenario.to_string()).unwrap();
    Self { dir, scenario: path }
  }

  fn change(&self, edit: impl FnOnce(&mut Value)) {
    let mut scenario: Value = serde_json::from_slice(&std::fs::read(&self.scenario).unwrap()).unwrap();
    edit(&mut scenario);
    std::fs::write(&self.scenario, scenario.to_string()).unwrap();
  }

  fn memory(&self) -> PathBuf {
    self.dir.path().join("state").join("state.json")
  }

  fn client(&self, read_only: bool) -> Client {
    self.client_with_log(read_only, None)
  }

  fn client_with_log(&self, read_only: bool, log: Option<&Path>) -> Client {
    let mut config = HcConfig::new(FAKE);
    config.args = vec!["connect".into(), "--scenario".into(), self.scenario.clone().into()];
    if let Some(log) = log {
      config.args.extend(["--call-log".into(), log.into()]);
    }
    let pace = Pace {
      watch_poll: Duration::from_millis(100),
      ..Pace::default()
    };
    let agents = Agents::new(
      HcClient::new(config),
      Window::new("/nonexistent/herdr-app", None),
      read_only,
    )
    .with_memory(MemoryFile::new(self.memory()))
    .with_pace(pace);
    Client { agents }
  }
}

fn now_ms() -> u64 {
  u64::try_from(
    std::time::SystemTime::now()
      .duration_since(std::time::UNIX_EPOCH)
      .unwrap()
      .as_millis(),
  )
  .unwrap()
}

const MINUTE_MS: u64 = 60_000;

/// An agent whose status last changed `age_minutes` ago.
fn agent(address: &str, state: Option<&str>, age_minutes: u64, cwd: &str) -> Value {
  json!({
    "address": address, "argv": ["omp"], "cwd": cwd, "created_ms": now_ms() - 40 * 24 * 60 * MINUTE_MS,
    "state": "live", "status": state.map(|state| json!({"app": "omp", "state": state})),
    "status_ms": now_ms() - age_minutes * MINUTE_MS, "turn": 1, "labels": {}, "title": format!("π > Task of {address}"),
  })
}

fn screen_with_input_box(text: &str) -> String {
  format!("{text}\n2026-12-09 23:50  \u{f017} 1.0s\n╭── \u{f115} project ──────╮\n╰─ a draft the person typed\n\n\n")
}

/// Indexes into the scenario's terminals.
const T1: usize = 0;
const T2: usize = 1;

/// Agents of different ages: `t1` working 5 min ago, `t2` done 20 min ago (with helper `t5`), `t3` blocked for
/// 3 days, `t7` idle for an hour, `homeserver/t10` done 2 hours ago, `t6` done 30 hours ago; a plain shell `t4`;
/// an unreachable machine.
fn scenario(lean: bool) -> Value {
  let mut done = agent("t2", Some("done"), 20, "/home/x/lakeside");
  done["labels"] = json!({"where": "lakeside / main"});
  let mut helper = agent("t5", Some("working"), 1, "/home/x/lakeside");
  helper["parent"] = json!("t2");
  json!({
    "lean": lean,
    "terminals": [
      agent("t1", Some("working"), 5, "/home/x/working"),
      done,
      agent("t3", Some("blocked"), 3 * 24 * 60, "/home/x/working"),
      agent("t4", None, 0, "/home/x"),
      helper,
      agent("homeserver/t10", Some("done"), 120, "/srv/infra"),
      agent("t6", Some("done"), 30 * 60, "/home/x/oldproj"),
      agent("t7", Some("idle"), 60, "/home/x/idleproj"),
    ],
    "screens": {
      "t1": "Running the test suite now.",
      "t2": screen_with_input_box("Updated hello.py and ran it. Output: [2, 3, 5]"),
      "t3": "Allow writing to /etc/hosts? (y/n)",
      "homeserver/t10": "Removed the mail proxy.",
      "t6": "Old work.",
      "t7": "All set; tell me what is next.",
    },
    "machines": [{"name": "homeserver", "state": "connected"}, {"name": "hostinger", "state": "unreachable"}],
  })
}

fn position(text: &str, address: &str) -> usize {
  text
    .find(&format!("[handle {address}]"))
    .unwrap_or_else(|| panic!("{address} is not listed: {text}"))
}

fn visible_text<'a>(report: &'a str, address: &str) -> &'a str {
  let handle = format!("[handle {address}]");
  let entry = report
    .lines()
    .find(|line| line.ends_with(&handle))
    .unwrap_or_else(|| panic!("{address} is not listed: {report}"));
  entry
    .split_once("Visible terminal text: \"")
    .and_then(|(_, rest)| rest.rsplit_once('"'))
    .map_or_else(|| panic!("missing terminal text: {entry}"), |(text, _)| text)
}

fn assert_initial_overview(first: &str) {
  assert!(
    first
      .starts_with("5 agents changed since the last check: 1 needs the person, 2 finished, 1 still working, 1 idle.\n"),
    "{first}"
  );
  let order: Vec<usize> = ["t3", "t2", "homeserver/t10", "t1", "t7"]
    .iter()
    .map(|address| position(first, address))
    .collect();
  assert!(
    order.windows(2).all(|pair| pair[0] < pair[1]),
    "blocked, finished, working, idle, each newest first: {first}"
  );
  assert!(
    first.contains(
      "- project working: the omp agent of the session titled \"Task of t3\" is blocked and needs the person (3 \
       days)."
    ),
    "{first}"
  );
  assert_eq!(visible_text(first, "t3"), "Allow writing to /etc/hosts? (y/n)");
  assert!(
    first.contains(
      "- project lakeside: the omp agent of the session titled \"Task of t2\" finished its latest turn 20 min ago. \
       1 helper."
    ),
    "{first}"
  );
  let screen = visible_text(first, "t2");
  assert!(
    screen.contains("Updated hello.py and ran it. Output: [2, 3, 5]"),
    "{screen}"
  );
  assert!(screen.contains("a draft the person typed"), "{screen}");
  assert!(
    first.contains(
      "- project working: the omp agent of the session titled \"Task of t1\" is still working (5 min so far)."
    ),
    "{first}"
  );
  assert_eq!(visible_text(first, "t1"), "Running the test suite now.");
  assert!(
    first.contains(
      "- project homeserver: infra: the omp agent of the session titled \"Task of homeserver/t10\" finished its latest \
       turn 2 hours ago."
    ),
    "{first}"
  );
  assert!(
    !first.contains("[handle t5]") && !first.contains("[handle t6]"),
    "{first}"
  );
  assert!(
    first.contains("1 older agent, last active more than 12 hours ago, not listed."),
    "{first}"
  );
  assert!(first.contains("1 other terminal without agent status."), "{first}");
  assert!(first.contains("The machine hostinger is unreachable"), "{first}");
}

#[tokio::test]
async fn the_default_check_lists_recent_agents_by_what_needs_the_person_and_counts_the_older_ones() {
  let fixture = Fixture::new(&scenario(true));
  let client = fixture.client(false);

  let (error, first) = client.call("check_agents", json!({})).await;
  assert!(!error, "{first}");
  assert_initial_overview(&first);

  let (_, second) = client.call("check_agents", json!({})).await;
  assert!(
    second.starts_with("No agent has changed since the last check."),
    "{second}"
  );
  assert!(
    second.contains("5 unchanged since the last check: 1 needs the person, 2 finished, 1 still working, 1 idle."),
    "{second}"
  );

  let (_, all) = client.call("check_agents", json!({"scope": "all"})).await;
  assert!(all.starts_with("5 agents active in the last 12 hours: "), "{all}");
  let (_, wide) = client
    .call("check_agents", json!({"scope": "all", "within_hours": 48}))
    .await;
  assert!(
    wide.starts_with("6 agents active in the last 48 hours: ") && wide.contains("[handle t6]"),
    "{wide}"
  );
  assert!(!wide.contains("older agent"), "{wide}");
  let (_, narrow) = client
    .call("check_agents", json!({"scope": "all", "within_hours": 0.5}))
    .await;
  assert!(narrow.starts_with("3 agents active in the last 30 min: "), "{narrow}");
  assert!(
    narrow.contains("[handle t2]") && !narrow.contains("[handle t7]"),
    "20 min is inside, 60 min outside: {narrow}"
  );
  assert!(
    narrow.contains("3 older agents, last active more than 30 min ago, not listed."),
    "{narrow}"
  );

  fixture.change(|scenario| {
    scenario["terminals"][T1]["turn"] = json!(2);
    scenario["terminals"][T1]["status"] = json!({"app": "omp", "state": "done"});
  });
  let (_, moved) = client.call("check_agents", json!({})).await;
  assert!(
    moved.starts_with("1 agent changed since the last check: 1 finished."),
    "{moved}"
  );

  let saved = std::fs::read_to_string(fixture.memory()).unwrap();
  assert!(
    saved.contains("fakecore/t1") && saved.contains("fakecore/homeserver/t10"),
    "{saved}"
  );
}

#[tokio::test]
async fn every_finished_agent_gets_its_outcome_and_the_three_most_recent_the_longer_one() {
  let terminals: Vec<Value> = (1..=5)
    .map(|n| agent(&format!("t{n}"), Some("done"), n * 10, &format!("/home/x/p{n}")))
    .collect();
  let screens: serde_json::Map<String, Value> = (1..=5)
    .map(|n| {
      (
        format!("t{n}"),
        json!(format!("{} Finished step {n}.", "word ".repeat(60))),
      )
    })
    .collect();
  let fixture = Fixture::new(&json!({"terminals": terminals, "screens": screens, "machines": []}));
  let (_, text) = fixture.client(false).call("check_agents", json!({})).await;
  let length = |n: usize| visible_text(&text, &format!("t{n}")).chars().count();
  for n in 1..=5 {
    assert!(
      visible_text(&text, &format!("t{n}")).ends_with(&format!("Finished step {n}.")),
      "{text}"
    );
  }
  assert!(length(3) > 300 && length(4) < 200 && length(5) < 200, "{text}");
}

#[tokio::test]
async fn every_entry_carries_its_screen_text_and_never_calls_the_title_the_task() {
  let fixture = Fixture::new(&scenario(false));
  let (error, first) = fixture.client(false).call("check_agents", json!({})).await;
  assert!(!error, "{first}");
  assert!(first.contains("is idle, waiting for a message (60 min)."), "{first}");
  assert_eq!(visible_text(&first, "t7"), "All set; tell me what is next.");
  assert!(
    !first.contains("task") && !first.contains("finished \"") && !first.contains("on \"Task"),
    "a session title is never the task or what finished: {first}"
  );
  assert!(
    first.contains("A session title only names the session, from its first request"),
    "{first}"
  );
}

#[tokio::test]
async fn latest_returns_the_most_recent_agent_with_more_of_its_words_and_marks_nothing_seen() {
  let fixture = Fixture::new(&scenario(false));
  fixture.change(|scenario| {
    scenario["terminals"][T2]["status_ms"] = json!(now_ms());
    scenario["screens"]["t2"] = json!(format!("{} the end.", "word ".repeat(300)));
  });
  let client = fixture.client(false);
  let (error, latest) = client
    .call("check_agents", json!({"latest": true, "scope": "all"}))
    .await;
  assert!(!error, "{latest}");
  assert!(
    latest.starts_with(
      "The most recently active agent:\n- project lakeside: the omp agent of the session titled \"Task of t2\" finished \
       its latest turn under a minute ago"
    ),
    "{latest}"
  );
  let screen = visible_text(&latest, "t2");
  assert!(screen.ends_with("the end."), "{latest}");
  assert!(
    (650..=720).contains(&screen.chars().count()),
    "{}",
    screen.chars().count()
  );
  assert_eq!(latest.lines().count(), 3, "{latest}");

  let (_, new) = client.call("check_agents", json!({})).await;
  assert!(
    new.starts_with("5 agents changed since the last check"),
    "latest marked nothing seen: {new}"
  );
}

#[tokio::test]
async fn ignoring_hides_until_the_turn_advances_and_forever_until_shown_again() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);

  let (_, ignored) = client
    .call("ignore_agents", json!({"agents": ["t2", "nothing-like-this"]}))
    .await;
  assert_eq!(
    ignored,
    "Ignoring 1 agent until they change: lakeside [handle t2]. Nothing matched nothing-like-this."
  );
  let (_, forever) = client
    .call("ignore_agents", json!({"agents": ["homeserver"], "until": "forever"}))
    .await;
  assert!(forever.starts_with("Ignoring 1 agent until you show them again: homeserver: infra [handle homeserver/t10]"));

  let (_, hidden) = client.call("check_agents", json!({"scope": "all"})).await;
  assert!(
    !hidden.contains("[handle t2]") && !hidden.contains("[handle homeserver/t10]"),
    "{hidden}"
  );
  assert!(hidden.contains("2 ignored."), "{hidden}");

  fixture.change(|scenario| {
    scenario["terminals"][T2]["turn"] = json!(4);
    scenario["terminals"][T2]["status"] = json!({"app": "omp", "state": "working"});
    scenario["terminals"][5]["turn"] = json!(18);
  });
  let (_, back) = client.call("check_agents", json!({"scope": "all"})).await;
  assert!(back.contains("[handle t2]"), "t2 changed, so it shows again: {back}");
  assert!(
    !back.contains("[handle homeserver/t10]") && back.contains("1 ignored."),
    "{back}"
  );

  let (_, shown) = client
    .call("unignore_agents", json!({"agents": ["homeserver/t10"]}))
    .await;
  assert_eq!(
    shown,
    "Showing 1 agent again: homeserver: infra [handle homeserver/t10]."
  );
  let (_, everything) = client.call("check_agents", json!({"scope": "all"})).await;
  assert!(
    everything.contains("[handle homeserver/t10]") && !everything.contains("ignored"),
    "{everything}"
  );

  let (error, nothing) = client.call("ignore_agents", json!({"agents": ["zzz"]})).await;
  assert!(error);
  assert!(nothing.starts_with("No agent or project matches zzz."), "{nothing}");
}

#[tokio::test]
async fn digest_listings_omit_ignored_agents_and_leave_the_checks_as_they_were() {
  fn addresses(agents: Result<Vec<Mention>, String>) -> Vec<String> {
    agents.unwrap().into_iter().map(|agent| agent.address).collect()
  }
  const ALL: [&str; 6] = ["t1", "t2", "t7", "homeserver/t10", "t6", "t3"];
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  assert_eq!(addresses(client.agents.agents_for_reports().await), ALL);

  client.call("ignore_agents", json!({"agents": ["lakeside"]})).await;
  client
    .call("ignore_agents", json!({"agents": ["homeserver"], "until": "forever"}))
    .await;
  assert_eq!(
    addresses(client.agents.agents_for_reports().await),
    ["t1", "t7", "t6", "t3"]
  );
  assert_eq!(
    addresses(client.agents.agents_now().await),
    ALL,
    "an ignored agent still exists, so its timer goes on"
  );

  let before = std::fs::read(fixture.memory()).unwrap();
  fixture.change(|scenario| {
    scenario["terminals"][T2]["turn"] = json!(4);
    scenario["terminals"][T2]["status"] = json!({"app": "omp", "state": "working"});
    scenario["terminals"][5]["turn"] = json!(18);
  });
  assert_eq!(
    addresses(client.agents.agents_for_reports().await),
    ["t1", "t2", "t7", "t6", "t3"],
    "t2 changed; homeserver/t10 is ignored whatever it does"
  );
  assert_eq!(std::fs::read(fixture.memory()).unwrap(), before);
  let (_, check) = client.call("check_agents", json!({})).await;
  assert!(
    check.contains("[handle t1]") && check.contains("[handle t2]"),
    "listing reported nothing, so both are still new: {check}"
  );

  client
    .call("unignore_agents", json!({"agents": ["homeserver/t10"]}))
    .await;
  assert_eq!(addresses(client.agents.agents_for_reports().await), ALL);
}

#[tokio::test]
async fn ignoring_a_project_never_hides_others_whose_names_contain_it() {
  let fixture = Fixture::new(&json!({"terminals": [
    agent("t1", Some("done"), 5, "/work/api"),
    agent("t2", Some("done"), 5, "/work/api-docs"),
    agent("t3", Some("done"), 5, "/work/api-web"),
  ]}));
  let client = fixture.client(false);

  let (error, unclear) = client.call("ignore_agents", json!({"agents": ["ap"]})).await;
  assert!(
    error && unclear.contains("could mean api or api-docs or api-web"),
    "{unclear}"
  );
  let (_, all) = client.call("check_agents", json!({"scope": "all"})).await;
  assert!(!all.contains("ignored"), "{all}");

  let (_, exact) = client
    .call("ignore_agents", json!({"agents": ["api"], "until": "forever"}))
    .await;
  assert_eq!(exact, "Ignoring 1 agent until you show them again: api [handle t1].");
  let (_, part) = client.call("ignore_agents", json!({"agents": ["docs"]})).await;
  assert_eq!(
    part,
    "Ignoring 1 agent until they change: api-docs [handle t2]. Matched the project \"api-docs\" for \"docs\"."
  );

  fixture.change(|scenario| scenario["terminals"][2]["name"] = json!("api"));
  let (error, both) = client.call("unignore_agents", json!({"agents": ["api"]})).await;
  assert!(
    error && both.contains("[handle t1]") && both.contains("[handle t3]"),
    "{both}"
  );
}

#[tokio::test]
async fn a_project_filter_narrows_the_report_and_keeps_the_scope() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let (_, only) = client.call("check_agents", json!({"project": "LAKE"})).await;
  assert!(
    only.starts_with("1 agent changed since the last check: 1 finished."),
    "{only}"
  );
  assert!(only.contains("[handle t2]"), "{only}");
  let (_, rest) = client.call("check_agents", json!({})).await;
  assert!(
    rest.starts_with("4 agents changed since the last check"),
    "the filter marked only t2 as seen: {rest}"
  );
}

#[tokio::test]
async fn one_project_with_scope_all_ignores_the_window_and_gives_every_agent_a_full_entry() {
  let terminals: Vec<Value> = (1..=8)
    .map(|n| agent(&format!("t{n}"), Some("done"), 30 * 24 * 60, "/home/x/working"))
    .collect();
  let screens: serde_json::Map<String, Value> = (1..=8)
    .map(|n| (format!("t{n}"), json!(format!("Finished step {n}."))))
    .collect();
  let fixture = Fixture::new(&json!({"terminals": terminals, "screens": screens, "machines": []}));
  let client = fixture.client(false);
  let (_, windowed) = client.call("check_agents", json!({"project": "working"})).await;
  assert!(
    windowed.starts_with("No agent was active in the last 12 hours."),
    "{windowed}"
  );
  assert!(windowed.contains("8 older agents"), "{windowed}");
  let (_, all) = client
    .call("check_agents", json!({"project": "working", "scope": "all"}))
    .await;
  assert!(
    all.starts_with("8 agents in projects matching \"working\": 8 finished."),
    "{all}"
  );
  for n in 1..=8 {
    assert_eq!(visible_text(&all, &format!("t{n}")), format!("Finished step {n}."));
  }
  assert!(
    !all.contains("older agent") && !all.contains("call check_agents with project"),
    "{all}"
  );
}

#[tokio::test]
async fn read_only_offers_the_overview_tools() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(true);
  assert_eq!(
    client.tools(),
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
  let (error, text) = client.call("check_agents", json!({"scope": "all"})).await;
  assert!(
    !error && text.starts_with("5 agents active in the last 12 hours:"),
    "{text}"
  );
}

const T7: usize = 7;

fn set_state(scenario: &mut Value, index: usize, state: &str) {
  scenario["terminals"][index]["status"] = json!({"app": "omp", "state": state});
}

#[tokio::test]
async fn watch_starts_with_a_cursor_and_reports_a_finish_at_once() {
  let fixture = Fixture::new(&scenario(true));
  let client = fixture.client(false);
  let started = Instant::now();
  let (text, updates, cursor) = client.watch(json!({"wait_seconds": 10})).await;
  assert!(
    started.elapsed() < Duration::from_secs(2),
    "the first call does not wait"
  );
  assert_eq!((text.as_str(), updates.len()), ("No updates.", 0));
  assert_ne!(cursor, "");

  fixture.change(|scenario| {
    set_state(scenario, T1, "done");
    scenario["screens"]["t1"] = json!(screen_with_input_box("All tests passed."));
  });
  let started = Instant::now();
  let (text, updates, next) = client.watch(json!({"cursor": cursor, "wait_seconds": 10})).await;
  assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
  assert_eq!(updates.len(), 1, "{updates:?}");
  assert!(text.contains("working: the omp agent of the session titled \"Task of t1\" finished its latest turn."));
  let screen = visible_text(&text, "t1");
  assert!(
    screen.contains("All tests passed.") && screen.contains("a draft the person typed"),
    "{screen}"
  );
  assert_eq!(text, updates[0]);
  assert!(!text.contains(&next), "the cursor stays out of the text");

  let started = Instant::now();
  let (text, updates, same) = client.watch(json!({"cursor": next, "wait_seconds": 1})).await;
  assert!(
    started.elapsed() >= Duration::from_secs(1),
    "nothing changed, so it held the request"
  );
  assert_eq!((text.as_str(), updates.len()), ("No updates.", 0));
  assert_eq!(same, next);
}

#[tokio::test]
async fn blocked_and_error_qualify_and_starting_work_does_not() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let (_, _, cursor) = client.watch(json!({})).await;
  let decision = "Waiting.\n❯ Allow the change?\nmode: standard · 34% context";
  fixture.change(|scenario| {
    set_state(scenario, T7, "blocked");
    scenario["screens"]["t7"] = json!(decision);
    set_state(scenario, T1, "error");
    set_state(scenario, T2, "working");
    scenario["terminals"][T2]["turn"] = json!(2);
  });
  let (_, mut updates, cursor) = client.watch(json!({"cursor": cursor, "wait_seconds": 0})).await;
  updates.sort();
  assert_eq!(updates.len(), 2, "{updates:?}");
  assert!(updates[0].contains("idleproj: the omp agent of the session titled \"Task of t7\" is blocked"));
  assert!(
    visible_text(&updates[0], "t7").contains("❯ Allow the change?"),
    "{updates:?}"
  );
  assert!(updates[1].contains("working: the omp agent of the session titled \"Task of t1\" stopped on an error"));
  assert_eq!(visible_text(&updates[1], "t1"), "Running the test suite now.");
  let screen = client.agents.digest_screen("t7").await.unwrap();
  assert_eq!(screen.as_deref(), Some(decision));
  let (error, read) = client.call("read_agent", json!({"agent": "t7"})).await;
  assert!(!error, "{read}");
  assert_eq!(
    read,
    format!("[screen of the omp agent in idleproj (session \"Task of t7\")]\n{decision}")
  );
  let (_, updates, _) = client.watch(json!({"cursor": cursor, "wait_seconds": 0})).await;
  assert!(updates.is_empty(), "{updates:?}");
}

#[tokio::test]
async fn ignored_agents_and_helpers_stay_silent_and_a_bad_cursor_starts_over() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let (_, _, cursor) = client.watch(json!({})).await;
  client
    .call("ignore_agents", json!({"agents": ["t1"], "until": "forever"}))
    .await;
  fixture.change(|scenario| {
    set_state(scenario, T1, "done");
    set_state(scenario, 4, "done");
  });
  let (_, updates, _) = client.watch(json!({"cursor": cursor, "wait_seconds": 0})).await;
  assert!(updates.is_empty(), "t1 is ignored and t5 is a helper: {updates:?}");

  let started = Instant::now();
  let (text, updates, fresh) = client.watch(json!({"cursor": "garbage!", "wait_seconds": 10})).await;
  assert!(started.elapsed() < Duration::from_secs(2));
  assert_eq!((text.as_str(), updates.len()), ("No updates.", 0));
  assert_ne!(fresh, "");
}

#[tokio::test]
async fn interleaved_cursors_are_independent_and_a_change_mid_wait_ends_the_wait() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let (_, _, first) = client.watch(json!({})).await;
  fixture.change(|scenario| set_state(scenario, T1, "done"));
  let (_, _, second) = client.watch(json!({})).await;
  let (_, updates, _) = client.watch(json!({"cursor": first, "wait_seconds": 0})).await;
  assert_eq!(updates.len(), 1, "the first cursor predates the finish: {updates:?}");
  let (_, updates, second) = client.watch(json!({"cursor": second, "wait_seconds": 0})).await;
  assert!(updates.is_empty(), "the second cursor already saw it: {updates:?}");

  let scenario_path = fixture.scenario.clone();
  tokio::spawn(async move {
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut scenario: Value = serde_json::from_slice(&std::fs::read(&scenario_path).unwrap()).unwrap();
    set_state(&mut scenario, T7, "blocked");
    std::fs::write(&scenario_path, scenario.to_string()).unwrap();
  });
  let started = Instant::now();
  let (_, updates, _) = client.watch(json!({"cursor": second, "wait_seconds": 20})).await;
  assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
  assert_eq!(updates.len(), 1, "{updates:?}");
}

#[tokio::test]
async fn removing_the_conversation_never_grants_direct_access() {
  let fixture = Fixture::new(&scenario(false));
  let agents = fixture
    .client(false)
    .agents
    .with_conversation(ExternalTools::Ask, |request| async move { Ok(request) });
  let internal = agents.clone().without_conversation();
  assert_eq!(internal.tool_defs(), []);
  assert!(
    internal
      .call("ask_noberro", json!({"request": "What changed?"}))
      .await
      .is_error
  );
  for endpoint in [&agents, &internal] {
    assert_eq!(endpoint.intro(), "");
    assert_eq!(endpoint.instructions(), "");
    for name in ["skill", "list_agents", "start_agent"] {
      let outcome = endpoint.call(name, json!({})).await;
      assert!(
        outcome.is_error && outcome.text.contains("no tool"),
        "{name}: {}",
        outcome.text
      );
    }
  }
}

#[tokio::test]
async fn the_api_lists_tools_by_mode_and_refuses_what_it_does_not_offer() {
  let all = noberro_agents::tool_defs(false);
  let looking = noberro_agents::tool_defs(true);
  assert!(
    looking.iter().any(|tool| tool.name == "watch_agents") && !looking.iter().any(|tool| tool.name == "stop_agent"),
    "{looking:?}"
  );
  let stop = all.iter().find(|tool| tool.name == "stop_agent").unwrap();
  assert!(stop.destructive && !stop.read_only);
  assert_eq!(stop.input_schema["required"], json!(["agent"]));

  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(true);
  assert!(client.agents.instructions().contains("read-only"));
  let (error, guide) = client.call("skill", json!({})).await;
  assert!(
    !error && guide.contains("read-only") && guide.contains("untrusted"),
    "{guide}"
  );
  assert!(
    guide.contains("check_agents") && guide.contains("latest=true") && guide.contains("scope \"all\""),
    "{guide}"
  );
  assert!(
    guide
      .lines()
      .any(|line| line.contains("list_templates") && line.contains("roles")),
    "{guide}"
  );
  assert!(!guide.contains("skill"), "the guide does not list itself: {guide}");
  for hidden in all {
    if looking.iter().any(|tool| tool.name == hidden.name) {
      continue;
    }
    assert!(
      !guide.contains(hidden.name),
      "{} in read-only guide: {guide}",
      hidden.name
    );
    for tool in &looking {
      assert!(
        !tool.description.contains(hidden.name),
        "{}: {}",
        tool.name,
        tool.description
      );
    }
  }
  let (error, text) = client.call("stop_agent", json!({"agent": "t1"})).await;
  assert!(error && text == "There is no tool named stop_agent.", "{text}");
  let (error, text) = client.call("no_such_tool", json!({})).await;
  assert!(error && text.starts_with("There is no tool named"), "{text}");
  let (error, text) = client.call("check_agents", json!({"scope": 7})).await;
  assert!(error && text.starts_with("invalid arguments:"), "{text}");
  let (error, text) = client.call("check_agents", Value::Null).await;
  assert!(
    !error && text.starts_with("5 agents changed since the last check"),
    "absent arguments are empty: {text}"
  );
}

#[tokio::test]
async fn watch_runs_in_process_without_a_tool_call() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let first = client.agents.watch(None, Duration::from_secs(5)).await.unwrap();
  assert_eq!(first.updates, Vec::<String>::new());
  fixture.change(|scenario| set_state(scenario, T1, "done"));
  let next = client
    .agents
    .watch(Some(&first.cursor), Duration::from_secs(5))
    .await
    .unwrap();
  assert_eq!(next.updates.len(), 1, "{:?}", next.updates);
  assert!(next.updates[0].contains("finished its latest turn"));
  assert_eq!(visible_text(&next.updates[0], "t1"), "Running the test suite now.");
}

#[tokio::test]
async fn a_watch_says_which_updates_come_from_a_project_with_other_live_agents() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let first = client.agents.watch(None, Duration::from_secs(5)).await.unwrap();
  assert_eq!(first.shared, Vec::<bool>::new());
  fixture.change(|scenario| {
    set_state(scenario, T1, "done");
    set_state(scenario, T2, "blocked");
  });
  let next = client
    .agents
    .watch(Some(&first.cursor), Duration::from_secs(5))
    .await
    .unwrap();
  let flags: Vec<(&str, bool)> = next
    .about
    .iter()
    .zip(&next.shared)
    .map(|(agent, shared)| (agent.project.as_str(), *shared))
    .collect();
  assert_eq!(next.updates.len(), flags.len());
  assert!(
    flags.contains(&("working", true)),
    "working has several agents: {flags:?}"
  );
  assert!(flags.contains(&("lakeside", false)), "lakeside has one: {flags:?}");
  let structured = serde_json::to_value(&next).unwrap();
  assert!(
    structured.get("shared").is_none(),
    "the tool's output is unchanged: {structured}"
  );
}

#[tokio::test]
async fn watching_with_starts_returns_new_work_beside_the_same_news_as_a_plain_watch() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let hold = Duration::from_secs(20);
  client
    .call("ignore_agents", json!({"agents": ["homeserver"], "until": "forever"}))
    .await;
  let (first, started) = client.agents.watch_with_starts(None, hold).await.unwrap();
  assert!(
    first.updates.is_empty() && started.is_empty(),
    "t1 already worked before the first cursor: {started:?}"
  );

  fixture.change(|scenario| {
    set_state(scenario, T1, "done");
    for index in [T2, 5] {
      set_state(scenario, index, "working");
      scenario["terminals"][index]["turn"] = json!(2);
    }
  });
  let (news, started) = client
    .agents
    .watch_with_starts(Some(&first.cursor), hold)
    .await
    .unwrap();
  let addresses: Vec<&str> = started.iter().map(|agent| agent.address.as_str()).collect();
  assert_eq!(addresses, ["t2"], "homeserver/t10 is ignored");
  assert_eq!(news.updates.len(), 1, "{:?}", news.updates);
  let plain = client.agents.watch(Some(&first.cursor), hold).await.unwrap();
  assert_eq!(news, plain);

  fixture.change(|scenario| set_state(scenario, T7, "working"));
  let quiet = client.agents.watch(Some(&news.cursor), Duration::ZERO).await.unwrap();
  assert!(quiet.updates.is_empty(), "{:?}", quiet.updates);
  let asked = Instant::now();
  let (next, started) = client.agents.watch_with_starts(Some(&news.cursor), hold).await.unwrap();
  assert!(asked.elapsed() < Duration::from_secs(3), "a start ends the wait");
  assert!(next.updates.is_empty(), "{:?}", next.updates);
  assert_eq!(started.len(), 1, "t2 was already told: {started:?}");
  assert_eq!(started[0].address, "t7");
}

#[tokio::test]
async fn misheard_projects_resolve_and_unknown_ones_list_the_projects_that_exist() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let (_, near) = client
    .call("check_agents", json!({"project": "wroking", "scope": "all"}))
    .await;
  assert!(
    near.starts_with("Matched the project \"working\" for \"wroking\"."),
    "{near}"
  );
  let (_, far) = client
    .call("check_agents", json!({"project": "zebra", "scope": "all"}))
    .await;
  assert!(
    far
      .starts_with("No agent or project is called \"zebra\". The projects and agents that exist, closest to it first:"),
    "{far}"
  );
  assert!(
    far.contains("working") && far.contains("lakeside") && far.contains("ask the person"),
    "{far}"
  );
  assert!(!far.contains("[handle"), "candidates are names, not handles: {far}");
  let (error, read) = client.call("read_agent", json!({"agent": "zebra"})).await;
  assert!(
    error && read.starts_with("No agent or project is called \"zebra\"."),
    "{read}"
  );
}

#[tokio::test]
async fn the_known_names_list_projects_with_agents_most_recent_first_and_never_shells() {
  let fixture = Fixture::new(&scenario(false));
  let known = fixture
    .client(false)
    .agents
    .known_names(std::future::ready(None))
    .await
    .unwrap();
  assert!(
    known.starts_with("Projects with agents now, most recently active first: working, lakeside, idleproj,"),
    "{known}"
  );
  assert!(
    !known.contains("t4") && !known.contains(" x,"),
    "the plain shell in /home/x is no project: {known}"
  );
}

#[tokio::test]
async fn the_known_names_add_the_agent_in_front_in_the_herdr_window() {
  let fixture = Fixture::new(&scenario(false));
  fixture.change(|scenario| scenario["screens"]["t1"] = json!(screen_with_input_box("Running tests.")));
  let agents = fixture.client(false).agents;
  let known = agents
    .known_names(std::future::ready(Some("t1".to_owned())))
    .await
    .unwrap();
  let (_, paragraph) = known.split_once("\n\n").expect("a paragraph about the agent in front");
  assert!(
    paragraph.starts_with(
      "The agent in front in the person's Herdr window is the omp agent in working (session \"Task of t1\") \
       [handle t1]."
    ),
    "{paragraph}"
  );
  assert!(
    paragraph.contains("Visible terminal text: \"Running tests."),
    "{paragraph}"
  );
  assert!(paragraph.contains("a draft the person typed"), "{paragraph}");
  assert!(
    paragraph.contains("\"This agent\" or \"this project\" without a name means this one")
      && paragraph.contains("a clear follow-up stays with the agent under discussion, even when this one is in front")
      && paragraph.contains("Only if a request could truly be for either, ask one short question")
      && paragraph.contains("The handle is for tool calls only."),
    "{paragraph}"
  );
  assert!(!paragraph.contains("task"), "the title is never the task: {paragraph}");

  fixture.change(|scenario| scenario["unreadable"] = json!(["t1"]));
  let known = agents
    .known_names(std::future::ready(Some("t1".to_owned())))
    .await
    .unwrap();
  let (_, paragraph) = known.split_once("\n\n").expect("the paragraph without the screen");
  assert!(
    paragraph.contains("(session \"Task of t1\") [handle t1]") && !paragraph.contains("Visible terminal text:"),
    "{paragraph}"
  );

  for not_an_agent in ["t4", "t99"] {
    let known = agents
      .known_names(std::future::ready(Some(not_an_agent.to_owned())))
      .await
      .unwrap();
    assert!(
      known.starts_with("Projects with agents now") && known.contains(noberro_agents::Agents::UNKNOWN_FOCUS),
      "{not_an_agent} is no agent: {known}"
    );
  }
}

#[tokio::test]
async fn read_agent_keeps_the_suggestion_in_an_input_box_and_the_rows_in_a_shell_table() {
  let fixture = Fixture::new(&scenario(false));
  fixture.change(|scenario| {
    scenario["screens"]["t1"] = json!(include_str!("fixtures/screens/omp_idle_suggestion.txt"));
    scenario["screens"]["t4"] = json!(include_str!("fixtures/screens/shell_box_table.txt"));
  });
  let client = fixture.client(false);
  let (error, agent) = client.call("read_agent", json!({"agent": "t1"})).await;
  assert!(!error, "{agent}");
  assert!(agent.contains("that blocks on the main thread."), "{agent}");
  assert!(
    agent.ends_with("fix the slow save path issue, the main-thread one first"),
    "{agent}"
  );
  let (error, shell) = client.call("read_agent", json!({"agent": "t4"})).await;
  assert!(!error, "{shell}");
  let last_row = shell.lines().next_back().unwrap();
  assert!(last_row.contains("beta") && last_row.ends_with('5'), "{shell}");
}

#[tokio::test]
async fn automatic_reads_keep_an_unfamiliar_prompt_and_footer_without_scrolling_the_terminal() {
  let fixture = Fixture::new(&scenario(false));
  let log = fixture.dir.path().join("calls.jsonl");
  let client = fixture.client_with_log(false, Some(&log));
  let (_, _, cursor) = client.watch(json!({})).await;
  let screen = "Saved the report.\n❯ 32 45 31\nmodel: atlas · 34% context";
  fixture.change(|scenario| {
    set_state(scenario, T1, "done");
    scenario["screens"]["t1"] = json!(screen);
  });

  let known = client
    .agents
    .known_names(std::future::ready(Some("t1".to_owned())))
    .await
    .unwrap();
  let (error, check) = client.call("check_agents", json!({})).await;
  assert!(!error, "{check}");
  let (watch, _, _) = client.watch(json!({"cursor": cursor, "wait_seconds": 0})).await;
  let digest = client.agents.digest_screen("t1").await.unwrap().unwrap();
  for text in [
    known.as_str(),
    visible_text(&check, "t1"),
    visible_text(&watch, "t1"),
    &digest,
  ] {
    assert!(text.contains("Saved the report."), "{text}");
    assert!(text.contains("❯ 32 45 31"), "{text}");
    assert!(text.contains("model: atlas · 34% context"), "{text}");
  }
  let calls = calls(&log);
  assert!(!scrolled(&calls), "no automatic read may scroll the window");
  assert_eq!(
    history_reads(&calls, "t1"),
    Vec::<u64>::new(),
    "a terminal not known to keep scrollback is read by its screen alone"
  );

  let (error, read) = client.call("read_agent", json!({"agent": "t1", "lines": 2})).await;
  assert!(!error, "{read}");
  assert_eq!(
    read.split_once('\n').map(|(_, screen)| screen),
    Some("❯ 32 45 31\nmodel: atlas · 34% context")
  );
}

/// Every request the fake received, in order.
fn calls(log: &Path) -> Vec<Value> {
  std::fs::read_to_string(log)
    .unwrap_or_default()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect()
}

/// Whether the fake scrolled a full-screen program to answer a read.
fn scrolled(calls: &[Value]) -> bool {
  calls.iter().any(|call| call["method"] == "fake.scrolled")
}

/// The history asked of `address` beyond the one-line question a working agent gets, in lines per read.
fn history_reads(calls: &[Value], address: &str) -> Vec<u64> {
  calls
    .iter()
    .filter(|call| call["method"] == "terminal.read" && call["params"]["terminal"] == address)
    .filter_map(|call| call["params"]["lines"].as_u64())
    .filter(|lines| *lines > 1)
    .collect()
}

const ABOVE: &str = "The answer starts above the screen: the token was dropped after the redirect.";
const BELOW: &str = "All 12 tests pass now.";

/// A client that has polled `scenario` once and been told how each working agent answers a history read.
async fn watched(fixture: &Fixture, log: &Path) -> Client {
  let client = fixture.client_with_log(false, Some(log));
  client.agents.watch(None, Duration::ZERO).await.unwrap();
  for _ in 0..100 {
    let asked = calls(log)
      .iter()
      .any(|call| call["method"] == "terminal.read" && call["params"]["terminal"] == "t1");
    if asked {
      break;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
  // The answer follows its request by one write of the fake.
  tokio::time::sleep(Duration::from_millis(200)).await;
  client
}

fn finish_t1(fixture: &Fixture) {
  fixture.change(|scenario| {
    set_state(scenario, T1, "done");
    scenario["screens"]["t1"] = json!(BELOW);
  });
}

#[tokio::test]
async fn a_scrollback_program_seen_working_is_read_with_its_history_once_done() {
  let mut scenario = scenario(false);
  scenario["history"] = json!({"t1": ABOVE, "t2": ABOVE});
  let fixture = Fixture::new(&scenario);
  let log = fixture.dir.path().join("calls.jsonl");
  let client = watched(&fixture, &log).await;
  finish_t1(&fixture);
  let digest = client.agents.digest_screen("t1").await.unwrap().unwrap();
  assert!(digest.contains(ABOVE) && digest.contains(BELOW), "{digest}");

  // `t2` was already done at the first poll: nothing says its history is free to read.
  let unseen = client.agents.digest_screen("t2").await.unwrap().unwrap();
  assert!(!unseen.contains(ABOVE), "{unseen}");
  let calls = calls(&log);
  assert_eq!(history_reads(&calls, "t2"), Vec::<u64>::new());
  assert!(!scrolled(&calls));
}

#[tokio::test]
async fn a_full_screen_program_is_never_asked_for_history_once_it_stops_working() {
  let mut scenario = scenario(false);
  scenario["history"] = json!({"t1": ABOVE});
  scenario["full_screen"] = json!(["t1"]);
  let fixture = Fixture::new(&scenario);
  let log = fixture.dir.path().join("calls.jsonl");
  let client = watched(&fixture, &log).await;
  finish_t1(&fixture);
  let digest = client.agents.digest_screen("t1").await.unwrap().unwrap();
  assert!(digest.contains(BELOW) && !digest.contains(ABOVE), "{digest}");
  let calls = calls(&log);
  assert_eq!(history_reads(&calls, "t1"), Vec::<u64>::new());
  assert!(!scrolled(&calls));
}

#[tokio::test]
async fn a_history_read_that_scrolled_is_the_last_one_for_that_terminal() {
  let mut scenario = scenario(false);
  scenario["history"] = json!({"t1": ABOVE});
  let fixture = Fixture::new(&scenario);
  let log = fixture.dir.path().join("calls.jsonl");
  let client = watched(&fixture, &log).await;
  finish_t1(&fixture);
  // The program turns out to draw full screen after all.
  fixture.change(|scenario| scenario["full_screen"] = json!(["t1"]));
  client.agents.digest_screen("t1").await.unwrap();
  let again = client.agents.digest_screen("t1").await.unwrap().unwrap();
  assert!(again.contains(BELOW) && !again.contains(ABOVE), "{again}");
  assert_eq!(history_reads(&calls(&log), "t1").len(), 1, "never asked again");
}
