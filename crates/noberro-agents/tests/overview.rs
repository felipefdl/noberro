//! `check_agents`, `ignore_agents`, `unignore_agents`, and `watch_agents` end to end through the in-process API,
//! `fake-hc` with a scenario file the tests change between calls.
#![allow(
  clippy::unwrap_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap, panic, and index too"
)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::memory::MemoryFile;
use noberro_agents::{Agents, ExternalTools, Pace, Window};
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
    let mut config = HcConfig::new(FAKE);
    config.args = vec!["connect".into(), "--scenario".into(), self.scenario.clone().into()];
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

fn screen_with_input_box(said: &str) -> String {
  format!("{said}\n2026-12-09 23:50  \u{f017} 1.0s\n╭── \u{f115} project ──────╮\n╰─ a draft the person typed\n\n\n")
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

#[tokio::test]
async fn the_default_check_lists_recent_agents_by_what_needs_the_person_and_counts_the_older_ones() {
  let fixture = Fixture::new(&scenario(true));
  let client = fixture.client(false);

  let (error, first) = client.call("check_agents", json!({})).await;
  assert!(!error, "{first}");
  assert!(
    first
      .starts_with("5 agents changed since the last check: 1 needs the person, 2 finished, 1 still working, 1 idle.\n"),
    "{first}"
  );
  let order: Vec<usize> = ["t3", "t2", "homeserver/t10", "t1", "t7"]
    .iter()
    .map(|address| position(&first, address))
    .collect();
  assert!(
    order.windows(2).all(|pair| pair[0] < pair[1]),
    "blocked, finished, working, idle, each newest first: {first}"
  );
  assert!(
    first.contains(
      "- project working: the omp agent of the session titled \"Task of t3\" is blocked and needs the person (3 \
       days). Last said: \"Allow writing"
    ),
    "{first}"
  );
  assert!(first.contains("- project lakeside: the omp agent of the session titled \"Task of t2\" finished its latest turn 20 min ago. 1 helper. Last said: \"Updated hello.py and ran it. Output: [2, 3, 5]\" [handle t2]"), "{first}");
  assert!(
    first.contains(
      "- project working: the omp agent of the session titled \"Task of t1\" is still working (5 min so far). On its \
       screen now: \"Running the test suite now.\" [handle t1]"
    ),
    "{first}"
  );
  assert!(
    first.contains(
      "- project homeserver: infra: the omp agent of the session titled \"Task of homeserver/t10\" finished its latest \
       turn 2 hours ago."
    ),
    "{first}"
  );
  assert!(
    !first.contains("a draft the person typed") && !first.contains("[handle t5]") && !first.contains("[handle t6]"),
    "{first}"
  );
  assert!(
    first.contains("1 older agent, last active more than 12 hours ago, not listed."),
    "{first}"
  );
  assert!(first.contains("1 other terminal without agent status."), "{first}");
  assert!(first.contains("The machine hostinger is unreachable"), "{first}");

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
  let said = |n: usize| {
    let line = text
      .lines()
      .find(|line| line.ends_with(&format!("[handle t{n}]")))
      .unwrap();
    line.split("Last said: \"").nth(1).unwrap().chars().count()
  };
  for n in 1..=5 {
    assert!(text.contains(&format!("Finished step {n}.\" [handle t{n}]")), "{text}");
  }
  assert!(said(3) > 300 && said(4) < 200 && said(5) < 200, "{text}");
}

#[tokio::test]
async fn every_entry_carries_its_screen_text_and_never_calls_the_title_the_task() {
  let fixture = Fixture::new(&scenario(false));
  let (error, first) = fixture.client(false).call("check_agents", json!({})).await;
  assert!(!error, "{first}");
  assert!(
    first
      .contains("is idle, waiting for a message (60 min). Last said: \"All set; tell me what is next.\" [handle t7]"),
    "{first}"
  );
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
  assert!(latest.contains("the end.\" [handle t2]\n"), "{latest}");
  let said = latest
    .split("Last said: \"")
    .nth(1)
    .unwrap()
    .split("\" [handle")
    .next()
    .unwrap();
  assert!((650..=720).contains(&said.chars().count()), "{}", said.chars().count());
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
  assert_eq!(all.matches("Last said").count(), 8, "{all}");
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

  fixture.change(|scenario| set_state(scenario, T1, "done"));
  let started = Instant::now();
  let (text, updates, next) = client.watch(json!({"cursor": cursor, "wait_seconds": 10})).await;
  assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
  assert_eq!(
    updates,
    [
      "working: the omp agent of the session titled \"Task of t1\" finished its latest turn. Last said: \"Running the test suite now.\" [handle t1]"
    ]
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
  fixture.change(|scenario| {
    set_state(scenario, T7, "blocked");
    set_state(scenario, T1, "error");
    set_state(scenario, T2, "working");
    scenario["terminals"][T2]["turn"] = json!(2);
  });
  let (_, mut updates, cursor) = client.watch(json!({"cursor": cursor, "wait_seconds": 0})).await;
  updates.sort();
  assert_eq!(
    updates,
    [
      "idleproj: the omp agent of the session titled \"Task of t7\" is blocked and waiting on you. Last said: \"All set; tell me what is next.\" [handle t7]",
      "working: the omp agent of the session titled \"Task of t1\" stopped on an error in its latest turn. Last said: \"Running the test suite now.\" [handle t1]"
    ]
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
  assert_eq!(
    next.updates,
    [
      "working: the omp agent of the session titled \"Task of t1\" finished its latest turn. Last said: \"Running the test suite now.\" [handle t1]"
    ]
  );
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
  let agents = fixture.client(false).agents;
  let known = agents
    .known_names(std::future::ready(Some("t1".to_owned())))
    .await
    .unwrap();
  let (_, paragraph) = known.split_once("\n\n").expect("a paragraph about the agent in front");
  assert!(
    paragraph.starts_with(
      "The agent in front in the person's Herdr window is the omp agent in working (session \"Task of t1\") \
       [handle t1]. On its screen now: \"Running the test suite now.\" A request that names"
    ),
    "{paragraph}"
  );
  assert!(
    paragraph.contains("what this agent is doing (from what it last said, never from its session title)")
      && paragraph.contains("read_agent")
      && paragraph.contains("Its handle is for tool calls only."),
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
    paragraph.contains("(session \"Task of t1\") [handle t1]. A request that names"),
    "{paragraph}"
  );

  for not_an_agent in ["t4", "t99"] {
    let known = agents
      .known_names(std::future::ready(Some(not_an_agent.to_owned())))
      .await
      .unwrap();
    assert!(
      known.starts_with("Projects with agents now") && !known.contains("in front"),
      "{not_an_agent} is no agent: {known}"
    );
  }
}

#[tokio::test]
async fn read_agent_leaves_out_an_agents_input_box_and_says_so_but_never_a_shells() {
  let fixture = Fixture::new(&scenario(false));
  fixture.change(|scenario| {
    scenario["screens"]["t1"] = json!(include_str!("fixtures/screens/omp_idle_suggestion.txt"));
    scenario["screens"]["t4"] = json!(include_str!("fixtures/screens/shell_box_table.txt"));
  });
  let client = fixture.client(false);
  let (error, agent) = client.call("read_agent", json!({"agent": "t1"})).await;
  assert!(!error, "{agent}");
  assert!(
    agent.ends_with("that blocks on the main thread.\n[The agent's input box is left out.]"),
    "{agent}"
  );
  assert!(!agent.contains("fix the slow save path"), "{agent}");
  let (error, shell) = client.call("read_agent", json!({"agent": "t4"})).await;
  assert!(!error, "{shell}");
  assert!(
    shell.ends_with(" beta  │  5") && !shell.contains("input box"),
    "{shell}"
  );
}

#[tokio::test]
async fn suggestions_can_change_but_a_different_footer_must_be_calibrated_again() {
  let fixture = Fixture::new(&scenario(true));
  let client = fixture.client(false);
  let agents = &client.agents;
  let set_screen = |text: &str| fixture.change(|s| s["screens"]["t2"] = json!(text));
  let original = "Saved the report.\n❯ Write a message\nmode: standard · 34% context";
  set_screen(original);
  let first = agents.digest_screen("t2").await.unwrap();
  assert_eq!(first.calibration(), Some(original));
  let simultaneous = agents.digest_screen("t2").await.unwrap();
  assert!(simultaneous.calibration().is_none());
  assert_eq!(simultaneous.material(None).as_deref(), Some(original));
  assert_eq!(first.material(Some(2)).as_deref(), Some("Saved the report."));

  for suggestion in ["", " Ask about the result", " Continue"] {
    set_screen(&format!("New answer.\n❯{suggestion}\nmode: standard · 34% context"));
    let screen = agents.digest_screen("t2").await.unwrap();
    assert!(screen.calibration().is_none());
    assert_eq!(screen.material(None).as_deref(), Some("New answer."));
    let (_, read) = client.call("read_agent", json!({"agent":"t2"})).await;
    assert_eq!(read, "New answer.\n[The agent's input box is left out.]");
  }

  set_screen("New answer.\n❯ A long suggestion\n  wrapped here\nmode: standard · 34% context");
  let (_, wrapped) = client.call("read_agent", json!({"agent":"t2"})).await;
  assert!(
    wrapped.contains("wrapped here") && !wrapped.contains("input box"),
    "{wrapped}"
  );
  set_screen(original);
  let delayed = agents.digest_screen("t2").await.unwrap();
  assert_eq!(delayed.calibration(), Some(original));
  set_screen("New answer.\n❯ Continue\nImportant: one test failed.");
  let (_, changed) = client.call("read_agent", json!({"agent":"t2"})).await;
  assert!(changed.contains("one test failed"), "{changed}");
  assert_eq!(delayed.material(Some(2)).as_deref(), Some(original));
  set_screen(original);
  let (_, restored) = client.call("read_agent", json!({"agent":"t2"})).await;
  assert_eq!(restored, original);
}

#[tokio::test]
async fn a_cached_footer_is_local_to_one_live_terminal_and_never_hides_a_decision() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let text = "Waiting.\n❯ Allow the change?\nmode: standard · 34% context";
  fixture.change(|s| {
    s["screens"]["t2"] = json!("Waiting.\n❯ Write a message\nmode: standard · 34% context");
    s["screens"]["t7"] = json!(text);
  });
  let screen = client.agents.digest_screen("t2").await.unwrap();
  assert_eq!(screen.material(Some(2)).as_deref(), Some("Waiting."));
  let (_, other) = client.call("read_agent", json!({"agent":"t7"})).await;
  assert_eq!(other, text);
  let (_, _, cursor) = client.watch(json!({})).await;
  fixture.change(|s| {
    s["terminals"][T2]["status"] = json!({"app":"omp","state":"blocked","kind":"permission"});
    s["screens"]["t2"] = json!(text);
  });
  let (_, updates, _) = client.watch(json!({"cursor":cursor,"wait_seconds":0})).await;
  assert!(
    updates.iter().any(|update| update.contains("Allow the change?")),
    "{updates:?}"
  );
  let screen = client.agents.digest_screen("t2").await.unwrap();
  assert!(screen.calibration().is_none());
  assert_eq!(screen.material(Some(2)).as_deref(), Some(text));
  let (_, read) = client.call("read_agent", json!({"agent":"t2"})).await;
  assert_eq!(read, text);
}

#[tokio::test]
async fn resizing_swapping_programs_or_removing_the_prompt_revokes_calibration() {
  let fixture = Fixture::new(&scenario(false));
  let client = fixture.client(false);
  let text = "Ready.\n❯ Write a message\nmode: standard · 34% context";
  fixture.change(|s| s["screens"]["t2"] = json!(text));
  for change in ["cols", "rows", "created_ms", "app", "shell", "missing"] {
    let screen = client.agents.digest_screen("t2").await.unwrap();
    assert_eq!(screen.calibration(), Some(text), "{change}");
    assert_eq!(screen.material(Some(2)).as_deref(), Some("Ready."));
    fixture.change(|s| match change {
      "app" => s["terminals"][T2]["status"]["app"] = json!("codex"),
      "shell" => s["terminals"][T2]["status"] = Value::Null,
      "missing" => s["screens"]["t2"] = json!("Ready.\nOne more result."),
      field => s["terminals"][T2][field] = json!(120),
    });
    let (_, read) = client.call("read_agent", json!({"agent":"t2"})).await;
    assert!(
      !read.contains("input box") && read.lines().count() >= 2,
      "{change}: {read}"
    );
    fixture.change(|s| {
      s["terminals"][T2]["status"] = json!({"app":"omp","state":"done"});
      s["screens"]["t2"] = json!(text);
    });
  }
}
