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
use noberro_session::config::{Config, HerdrAppSettings};
use noberro_session::provider::BuiltinProviders;
use noberro_session::tools::{DefaultSources, Registry, SourceFactory};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc-for-session");

/// A stand-in for `herdr-app` whose `status` names `agent` as the focused terminal and whose `ls` lists the
/// terminals in its `listing` file. It records each `do` in `calls`; a `refuse` file names a command it refuses, and
/// a `closed` file makes it answer as the real command does with no window.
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

  fn config(&self) -> Config {
    let mut config = Config::default();
    FAKE.clone_into(&mut config.agents.hc);
    config.screen.enabled = false;
    config.herdr_app = self.settings();
    config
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
    config.agents.project_folders = vec![root.display().to_string()];
    registry.sync(factory.build(&config, &secrets)).await;
    let result = registry.call("start_agent", request).await;
    assert!(!result.is_error, "{}", result.text);
    let calls = window.calls();
    let args = calls.last().unwrap().strip_prefix("space.new ").unwrap();
    let args: serde_json::Value = serde_json::from_str(args).unwrap();
    assert_eq!(args["folder"], project.to_str().unwrap());
  }
  config.agents.project_folders.clear();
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
async fn without_a_window_or_with_no_agent_in_front_the_session_gets_only_the_known_names() {
  let unknown = FakeWindow::new("t99");
  let closed = FakeWindow::new("t1");
  closed.close();
  for window in [unknown, closed] {
    let guidance = guidance(&window).await;
    assert!(guidance.contains("Projects with agents now"), "{guidance}");
    assert!(!guidance.contains("in front"), "{guidance}");
  }
}
