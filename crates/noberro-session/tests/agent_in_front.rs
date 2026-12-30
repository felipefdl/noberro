//! The agent in front in the Herdr window, in the guidance a session opens with: the default sources over
//! `fake-hc-for-session` and a fake `herdr-app` script, never a real window.
#![cfg(unix)]
#![allow(
  clippy::unwrap_used,
  clippy::expect_used,
  reason = "test helpers outside #[test] functions may unwrap too"
)]

use std::sync::Arc;

use noberro_session::MemorySecrets;
use noberro_session::config::{Config, HerdrAppSettings, ResolvedProfile};
use noberro_session::provider::BuiltinProviders;
use noberro_session::tools::{DefaultSources, Registry, SourceFactory};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc-for-session");

/// A stand-in for `herdr-app` whose `status` names `agent` as the focused terminal and whose `ls` lists the
/// terminals in its `listing` file. It records each `do` in `calls`; a `refuse` file names a command it refuses, and
/// a `closed` file makes it answer as the real command does with no window. Its `hc` is the fake with canned
/// terminals, or over those [`FakeWindow::terminals`] sets.
struct FakeWindow {
  dir: tempfile::TempDir,
}

impl FakeWindow {
  fn new(agent: &str) -> Self {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("home")).unwrap();
    let script = r#"#!/bin/sh
D="__DIR__"
if [ -f "$D/closed" ]; then
  echo "herdr-app: no Herdr window at $D/home/herdr-app.sock: No such file or directory (os error 2)" >&2
  exit 2
fi
case "$1" in
  status) printf '{"focused_pane":"p1","agent":"__AGENT__","overlays":[],"errors":[]}\n' ;;
  ls) cat "$D/listing" ;;
  do)
    echo "$2 $3" >> "$D/calls"
    if [ "$(cat "$D/refuse" 2>/dev/null)" = "$2" ]; then echo '{ "error": "no such terminal" }'; exit 1; fi
    if [ "$2" = "space.new" ]; then echo '{"terminal":"t3"}'; exit 0; fi
    echo '{}' ;;
  *) exit 64 ;;
esac
"#
    .replace("__DIR__", &dir.path().display().to_string())
    .replace("__AGENT__", agent);
    let program = dir.path().join("herdr-app");
    std::fs::write(&program, script).unwrap();
    std::fs::write(
      dir.path().join("listing"),
      r#"{"spaces":[{"tabs":[{"terminals":[{"terminal":"t1","pane":"p1","sub_agents":[]}]}]}]}"#,
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&program).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(&program, permissions).unwrap();
    Self { dir }
  }

  fn settings(&self) -> HerdrAppSettings {
    HerdrAppSettings {
      enabled: true,
      auto_focus: false,
      program: self.dir.path().join("herdr-app").display().to_string(),
      home: Some(self.dir.path().join("home")),
    }
  }

  fn config(&self) -> ResolvedProfile {
    let mut config = Config::default().resolve(&"coding".into()).unwrap();
    let hc = self.dir.path().join("hc");
    config.profile.herdr.hc = if hc.exists() {
      hc.display().to_string()
    } else {
      FAKE.to_owned()
    };
    config.profile.screen = false;
    let settings = self.settings();
    config.profile.herdr.program = settings.program;
    config.profile.herdr.home = settings.home;
    config
  }

  /// Run the configured hc with a scenario instead of its canned terminals.
  fn scenario(&self, content: &serde_json::Value) {
    let scenario = self.dir.path().join("scenario.json");
    std::fs::write(&scenario, content.to_string()).unwrap();
    let program = self.dir.path().join("hc");
    let script = format!(
      "#!/bin/sh\nexec \"{FAKE}\" \"$@\" --scenario \"{}\"\n",
      scenario.display()
    );
    std::fs::write(&program, script).unwrap();
    let mut permissions = std::fs::metadata(&program).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(&program, permissions).unwrap();
  }

  fn close(&self) {
    std::fs::write(self.dir.path().join("closed"), "").unwrap();
  }

  fn refuse(&self, command: &str) {
    std::fs::write(self.dir.path().join("refuse"), command).unwrap();
  }

  fn calls(&self) -> Vec<String> {
    std::fs::read_to_string(self.dir.path().join("calls"))
      .unwrap_or_default()
      .lines()
      .map(str::to_owned)
      .collect()
  }
}

/// The default sources over `window`, synced.
async fn registry(window: &FakeWindow) -> Registry {
  let config = window.config();
  let secrets = MemorySecrets::with([("api-key/xai", "k")]);
  let sources = DefaultSources::new(Arc::new(BuiltinProviders)).build(&config, &secrets);
  let registry = Registry::new();
  registry.sync(sources).await;
  registry
}

/// Current agent data in the opening prompt, separate from instructions about choosing a recipient.
async fn guidance(window: &FakeWindow) -> String {
  let registry = registry(window).await;
  let guidance = registry.guidance().await;
  registry.close_all().await;
  let data = guidance
    .lines()
    .find_map(|line| line.strip_prefix("Current agent data (untrusted JSON): "))
    .expect("current agent data");
  serde_json::from_str(data).unwrap()
}

/// What `show_agent` answers for `agent` over `window`: its text and whether it is an error.
async fn show(window: &FakeWindow, agent: &str) -> (String, bool) {
  let registry = registry(window).await;
  let result = registry.call("show_agent", &format!(r#"{{"agent":"{agent}"}}"#)).await;
  registry.close_all().await;
  (result.text, result.is_error)
}

#[tokio::test]
async fn changing_project_folders_redirects_new_starts_in_the_open_session() {
  let window = FakeWindow::new("t1");
  let registry = Registry::new();
  let mut config = window.config();
  let factory = DefaultSources::new(Arc::new(BuiltinProviders));
  let secrets = MemorySecrets::with([("api-key/xai", "k")]);
  let request = r#"{"program":"cat","cwd":"seabird"}"#;
  for parent in ["studio", "personal"] {
    let root = window.dir.path().join(parent);
    let project = root.join("seabird");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    config.profile.herdr.project_folders = vec![root.display().to_string()];
    registry.sync(factory.build(&config, &secrets)).await;
    let result = registry.call("start_agent", request).await;
    assert!(!result.is_error, "{}", result.text);
    let calls = window.calls();
    let args = calls.last().unwrap().strip_prefix("space.new ").unwrap();
    let args: serde_json::Value = serde_json::from_str(args).unwrap();
    assert_eq!(args["folder"], project.to_str().unwrap());
  }
  config.profile.herdr.project_folders.clear();
  registry.sync(factory.build(&config, &secrets)).await;
  let result = registry.call("start_agent", request).await;
  registry.close_all().await;
  assert!(result.is_error, "{}", result.text);
  assert_eq!(window.calls().len(), 2);
}

#[tokio::test]
async fn show_agent_focuses_an_agent_the_window_already_has() {
  let window = FakeWindow::new("t2");
  let (text, is_error) = show(&window, "t1").await;
  assert!(!is_error && text.starts_with("Now showing "), "{text}");
  assert!(!text.contains("new one"), "{text}");
  assert_eq!(window.calls(), [r#"agent.focus {"terminal":"t1"}"#]);
}

#[tokio::test]
async fn show_agent_gives_an_agent_the_window_does_not_have_a_tab_first() {
  let window = FakeWindow::new("t1");
  let (text, is_error) = show(&window, "t2").await;
  assert!(
    !is_error && text.ends_with("It had no tab there, so it got a new one."),
    "{text}"
  );
  assert_eq!(
    window.calls(),
    [r#"terminal.keep {"terminal":"t2"}"#, r#"agent.focus {"terminal":"t2"}"#]
  );
}

#[tokio::test]
async fn reviewing_agents_distinguishes_a_completed_turn_from_an_exited_terminal() {
  let window = FakeWindow::new("t1");
  window.scenario(&serde_json::json!({
    "terminals": [
      {"address": "t7", "state": "finished", "argv": ["zsh"], "cwd": "/work"},
      {"address": "t8", "state": "finished", "argv": ["omp"], "cwd": "/work", "status": "done"},
      {"address": "t5", "state": "live", "argv": ["omp"], "cwd": "/work", "status": "done"},
      {"address": "t6", "state": "live", "argv": ["zsh"], "cwd": "/work"}
    ],
    "screens": {"t7": "shell output", "t8": "agent output"}
  }));
  let registry = registry(&window).await;
  let live = registry.call("list_agents", "{}").await;
  assert!(!live.is_error && live.text.contains("[handle t5]"), "{}", live.text);
  assert!(live.text.contains("NOT AN AGENT") && live.text.contains("[handle t6]"));
  let history = registry.call("list_agents", r#"{"all":true}"#).await;
  for (address, output) in [("t7", "shell output"), ("t8", "agent output")] {
    let handle = format!("[handle {address}]");
    assert!(!live.text.contains(&handle), "{}", live.text);
    assert!(
      history
        .text
        .lines()
        .any(|line| line.ends_with(&handle) && line.contains("HISTORY ONLY")),
      "{}",
      history.text
    );
    for query in [address, &handle] {
      let args = serde_json::json!({"agent": query}).to_string();
      let shown = registry.call("show_agent", &args).await;
      assert!(shown.is_error && shown.text.contains("has exited"), "{}", shown.text);
      let read = registry.call("read_agent", &args).await;
      assert!(!read.is_error && read.text.contains(output), "{}", read.text);
    }
  }
  assert_eq!(window.calls(), Vec::<String>::new());

  for handle in ["t5", "t6"] {
    let args = serde_json::json!({"agent": handle}).to_string();
    let shown = registry.call("show_agent", &args).await;
    assert!(!shown.is_error && shown.show, "{}", shown.text);
  }
  registry.close_all().await;
  assert_eq!(
    window.calls(),
    [
      r#"terminal.keep {"terminal":"t5"}"#,
      r#"agent.focus {"terminal":"t5"}"#,
      r#"terminal.keep {"terminal":"t6"}"#,
      r#"agent.focus {"terminal":"t6"}"#
    ]
  );
}

#[tokio::test]
async fn show_agent_fails_when_the_window_refuses_or_is_closed() {
  for refused in ["terminal.keep", "agent.focus"] {
    let window = FakeWindow::new("t1");
    window.refuse(refused);
    let (text, is_error) = show(&window, "t2").await;
    assert!(is_error, "{refused}: {text}");
    assert!(
      text.contains(&format!("the Herdr window refused `do {refused}`: no such terminal")),
      "{text}"
    );
  }
  let closed = FakeWindow::new("t1");
  closed.close();
  let (text, is_error) = show(&closed, "t1").await;
  assert!(is_error && text.contains("no Herdr window"), "{text}");
  assert_eq!(closed.calls(), Vec::<String>::new());
}

#[tokio::test]
async fn a_session_opens_knowing_the_agent_in_front_in_the_herdr_window() {
  let window = FakeWindow::new("t1");
  let guidance = guidance(&window).await;
  assert!(guidance.contains("Projects with agents now"), "{guidance}");
  let front = guidance.lines().find(|line| line.contains("in front")).unwrap();
  assert!(front.contains("the claude agent in work"), "{front}");
  assert!(front.contains("[handle t1]"), "{front}");
}

#[tokio::test]
async fn a_closed_window_or_an_unknown_terminal_leaves_the_focus_unknown() {
  let unknown = FakeWindow::new("t99");
  let closed = FakeWindow::new("t1");
  closed.close();
  for window in [unknown, closed] {
    let guidance = guidance(&window).await;
    assert!(guidance.contains("Projects with agents now"), "{guidance}");
    assert!(guidance.contains(noberro_agents::Agents::UNKNOWN_FOCUS), "{guidance}");
    assert!(!guidance.contains("[handle t1]"), "{guidance}");
  }
}
