//! `start_agent` through the Herdr window (`fake-herdr-app`) over `fake-hc`: where the agent is placed, what it runs,
//! the window opened first or not at all, and the default program; also the programs list for the settings picker.
#![allow(
  clippy::unwrap_used,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap and index too"
)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Pace, Window};
use serde_json::{Value, json};

const FAKE_HC: &str = env!("CARGO_BIN_EXE_fake-hc");
const FAKE_APP: &str = env!("CARGO_BIN_EXE_fake-herdr-app");

/// One test's fakes, all in a temp folder: hc's call log, the window's home (state and calls), a `bin` folder as the
/// search path, and hc's templates.
struct Rig {
  dir: tempfile::TempDir,
}

impl Rig {
  /// A rig whose window starts with `state`, and a `reviewer` template whose command is `claude`.
  fn new(state: &Value) -> Self {
    let rig = Self {
      dir: tempfile::tempdir().unwrap(),
    };
    for folder in ["app", "bin", "templates", "projects/api"] {
      std::fs::create_dir_all(rig.dir.path().join(folder)).unwrap();
    }
    std::fs::write(
      rig.dir.path().join("templates").join("reviewer.md"),
      "---\nname: reviewer\ndescription: Reviews code\ncommand: claude\n---\nReview carefully.\n",
    )
    .unwrap();
    rig.set_window(state);
    rig
  }

  fn path(&self, relative: &str) -> PathBuf {
    self.dir.path().join(relative)
  }

  fn set_window(&self, state: &Value) {
    std::fs::write(self.path("app/state.json"), state.to_string()).unwrap();
  }

  /// The window's state as `fake-herdr-app` keeps it.
  fn window_state(&self) -> Value {
    serde_json::from_str(&std::fs::read_to_string(self.path("app/state.json")).unwrap()).unwrap()
  }

  /// The tools with `default_program`, `extra` arguments for `fake-hc`, and `window`.
  fn agents_with(&self, default_program: Option<&str>, extra: &[&str], window: Window) -> Agents {
    let mut config = HcConfig::new(FAKE_HC);
    config.args = vec!["connect".into()];
    config.args.extend(extra.iter().map(Into::into));
    config.args.extend(["--call-log".into(), self.path("hc.jsonl").into()]);
    let pace = Pace {
      launch: Duration::from_secs(1),
      ..Pace::default()
    };
    Agents::new(HcClient::new(config), window, false)
      .with_pace(pace)
      .with_default_program(default_program.map(str::to_owned))
      .with_search_path(self.path("bin"))
      .with_templates(self.path("templates"))
  }

  fn agents(&self, default_program: Option<&str>) -> Agents {
    self.agents_with(default_program, &[], Window::new(FAKE_APP, Some(self.path("app"))))
  }

  /// The tools over a `fake-hc` that lists `terminals` and the started `t9`, and the window.
  fn agents_seeing(&self, terminals: &[Value]) -> Agents {
    let mut listed = terminals.to_vec();
    listed.push(json!({"address": "t9", "argv": ["omp"], "cwd": "/started", "state": "live"}));
    let scenario = self.path("scenario.json");
    std::fs::write(&scenario, json!({"terminals": listed}).to_string()).unwrap();
    let window = Window::new(FAKE_APP, Some(self.path("app")));
    self.agents_with(None, &["--scenario", scenario.to_str().unwrap()], window)
  }

  /// `relative` made as a folder, by its real path.
  fn folder(&self, relative: &str) -> PathBuf {
    std::fs::create_dir_all(self.path(relative)).unwrap();
    std::fs::canonicalize(self.path(relative)).unwrap()
  }

  /// A project with a `.git` directory, by its real path.
  fn repo(&self, relative: &str) -> PathBuf {
    let folder = self.folder(relative);
    std::fs::create_dir(folder.join(".git")).unwrap();
    folder
  }

  /// The one `do` call, which must be a `tab.new`: the space it went to.
  fn tab_space(&self) -> Value {
    let actions = self.window_actions();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0].0, "tab.new", "{actions:?}");
    actions[0].1["space"].clone()
  }

  /// Every `herdr-app` call, in order.
  fn window_calls(&self) -> Vec<Value> {
    read_lines(&self.path("app/calls.jsonl"))
  }

  /// The `do` calls: `(command, its JSON arguments)`.
  fn window_actions(&self) -> Vec<(String, Value)> {
    self
      .window_calls()
      .into_iter()
      .filter(|call| call.get("do").is_some())
      .map(|call| (call["do"].as_str().unwrap().to_owned(), call["with"].clone()))
      .collect()
  }

  /// The hc methods asked, in order.
  fn hc_methods(&self) -> Vec<String> {
    read_lines(&self.path("hc.jsonl"))
      .into_iter()
      .map(|call| call["method"].as_str().unwrap().to_owned())
      .collect()
  }
}

fn read_lines(path: &Path) -> Vec<Value> {
  std::fs::read_to_string(path)
    .unwrap_or_default()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect()
}

/// Where an agent with no project starts, and the name of the space made for it: `/tmp` on Unix, the system's temp
/// folder elsewhere.
fn scratch() -> (String, String) {
  #[cfg(unix)]
  let folder = "/tmp".to_owned();
  #[cfg(not(unix))]
  let folder = std::env::temp_dir().to_string_lossy().into_owned();
  let name = Path::new(&folder).file_name().unwrap().to_string_lossy().into_owned();
  (name, folder)
}

/// An open window showing space `s1` ("api", on `folder`), with one tab.
fn open_window(folder: &str) -> Value {
  json!({"open": true, "shown": "s1", "spaces": [
    {"id": "s1", "name": "api", "folder": folder, "machine": null,
      "tabs": [{"id": "b0", "name": "shell", "terminals": [{"terminal": "t1"}]}]},
  ]})
}

#[tokio::test]
async fn a_folder_an_open_space_has_gets_a_named_focused_tab_there() {
  let rig = Rig::new(&json!({}));
  let api = std::fs::canonicalize(rig.path("projects/api")).unwrap();
  rig.set_window(&open_window(api.to_str().unwrap()));
  // The folder as given may differ from the space's real path (macOS /var and /private/var): it still matches.
  let given = rig.path("projects/api/../api");
  let outcome = rig
    .agents(None)
    .call(
      "start_agent",
      json!({"program": "codex --no-daemon", "task": "fix the tests", "cwd": given, "name": "fixer"}),
    )
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(
    rig.window_actions(),
    [(
      "tab.new".to_owned(),
      json!({"space": "s1", "name": "fixer", "folder": given, "argv": ["codex", "--no-daemon"],
        "task": "fix the tests", "focus": true})
    )]
  );
  assert!(
    outcome.text.starts_with(
      "Started codex in /work, in the api space of the Herdr window. [handle t9] The task went to it as its first \
       message."
    ),
    "{}",
    outcome.text
  );
  assert!(outcome.text.contains("Check on it only when"), "{}", outcome.text);
  let about: Vec<&str> = outcome.about.iter().map(|agent| agent.address.as_str()).collect();
  assert_eq!(about, ["t9"], "the result is about the agent it started");
  assert!(!rig.hc_methods().iter().any(|method| method == "terminal.run"));
}

#[tokio::test]
async fn a_folder_no_space_has_gets_a_new_space_named_after_it() {
  let rig = Rig::new(&open_window("/elsewhere"));
  let api = rig.path("projects/api");
  let outcome = rig
    .agents(None)
    .call("start_agent", json!({"program": "omp", "cwd": api}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(
    rig.window_actions(),
    [(
      "space.new".to_owned(),
      json!({"name": "api", "folder": api, "tab": "omp", "argv": ["omp"], "task": null, "focus": true})
    )]
  );
  assert!(
    outcome
      .text
      .contains("in the api space of the Herdr window. [handle t9]"),
    "{}",
    outcome.text
  );
}

#[tokio::test]
async fn no_project_reuses_the_tmp_space_found_through_ls_when_the_reply_has_no_terminal() {
  // The window lists the scratch folder by its real path (/private/tmp on macOS); real paths are compared.
  let (_, scratch) = scratch();
  let tmp = std::fs::canonicalize(&scratch).unwrap();
  let mut state = open_window("/elsewhere");
  state["spaces"]
    .as_array_mut()
    .unwrap()
    .push(json!({"id": "s2", "name": "scratch", "folder": tmp, "machine": null, "tabs": []}));
  state["reply_terminal"] = json!(false);
  let rig = Rig::new(&state);
  let outcome = rig
    .agents(None)
    .call("start_agent", json!({"program": "/opt/bin/claude --verbose"}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(
    rig.window_actions(),
    [(
      "tab.new".to_owned(),
      json!({"space": "s2", "name": "claude", "folder": scratch, "argv": ["/opt/bin/claude", "--verbose"],
        "task": null, "focus": true})
    )]
  );
  assert!(
    outcome
      .text
      .contains("in the scratch space of the Herdr window. [handle t9]"),
    "{}",
    outcome.text
  );
}

#[tokio::test]
async fn no_project_and_no_tmp_space_makes_one_and_never_uses_the_shown_space() {
  let (name, folder) = scratch();
  let rig = Rig::new(&open_window("/elsewhere"));
  let outcome = rig
    .agents(None)
    .call("start_agent", json!({"program": "omp", "task": "search for flights"}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(
    rig.window_actions(),
    [(
      "space.new".to_owned(),
      json!({"name": name, "folder": folder, "tab": "omp", "argv": ["omp"], "task": "search for flights",
        "focus": true})
    )]
  );
}

#[tokio::test]
async fn a_project_name_reaches_its_space_or_the_folder_its_agents_work_in() {
  let rig = Rig::new(&json!({}));
  let server3 = std::fs::canonicalize(rig.path("projects/api")).unwrap();
  let mut state = open_window("/elsewhere");
  state["spaces"]
    .as_array_mut()
    .unwrap()
    .push(json!({"id": "s3", "name": "server3", "folder": server3, "machine": null, "tabs": []}));
  rig.set_window(&state);
  let outcome = rig
    .agents(None)
    .call(
      "start_agent",
      json!({"program": "omp", "task": "fix the bugs", "cwd": "server3"}),
    )
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  let (command, args) = &rig.window_actions()[0];
  assert_eq!(command, "tab.new");
  assert_eq!(args["space"], "s3", "{args}");
  assert_eq!(args["folder"], json!(server3));

  // No space for it, but an agent works in a project of that name: a new space on that agent's folder.
  let scenario = rig.path("scenario.json");
  let agent = json!({"address": "t5", "argv": ["omp"], "cwd": "/srv/code/billing", "state": "live",
    "status": {"app": "omp", "state": "idle"}});
  // The window's next terminal is t9 again; the first start's t9 sits in server3's space and works there.
  let started = json!({"address": "t9", "argv": ["omp"], "cwd": server3, "state": "live"});
  std::fs::write(&scenario, json!({"terminals": [agent, started]}).to_string()).unwrap();
  let window = Window::new(FAKE_APP, Some(rig.path("app")));
  let outcome = rig
    .agents_with(None, &["--scenario", scenario.to_str().unwrap()], window)
    .call("start_agent", json!({"program": "omp", "cwd": "biling"}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert!(
    outcome
      .text
      .starts_with("Matched the project billing (/srv/code/billing) for \"biling\"."),
    "{}",
    outcome.text
  );
  let (command, args) = rig.window_actions().pop().unwrap();
  assert_eq!(command, "space.new");
  assert_eq!(args["name"], "billing");
  assert_eq!(args["folder"], "/srv/code/billing");
}

#[tokio::test]
async fn a_project_name_that_matches_nothing_asks_which_folder_and_starts_nothing() {
  let rig = Rig::new(&open_window("/elsewhere"));
  let outcome = rig
    .agents(None)
    .call("start_agent", json!({"program": "omp", "cwd": "atlantis"}))
    .await;
  assert!(outcome.is_error);
  assert!(
    outcome
      .text
      .starts_with("No project or folder named \"atlantis\" is known")
      && outcome.text.contains("Ask the person which folder"),
    "{}",
    outcome.text
  );
  assert_eq!(rig.window_actions(), Vec::<(String, Value)>::new());
}

#[tokio::test]
async fn an_exact_unopened_project_beats_a_close_open_one_without_listing_folders_in_the_prompt() {
  let rig = Rig::new(&json!({}));
  let open = rig.folder("projects/billing");
  let project = rig.folder("projects/studio/biling");
  let gitdir = rig.folder("main/.git/worktrees/biling");
  std::fs::write(project.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
  rig.set_window(&json!({"open": true, "spaces": [space("s1", "billing", &open, &["t1"])]}));
  let agents = rig
    .agents_seeing(&[worker("t1", &open, &open, 1)])
    .with_project_folders(vec![
      rig.path("missing").display().to_string(),
      rig.folder("projects").display().to_string(),
      rig.folder("projects/studio").display().to_string(),
    ]);
  let known = agents.known_names(std::future::ready(None)).await.unwrap();
  assert!(known.contains("billing") && !known.contains("biling"), "{known}");
  let outcome = agents
    .call("start_agent", json!({"program": "omp", "cwd": "biling"}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  let (command, args) = &rig.window_actions()[0];
  assert_eq!(command, "space.new");
  assert_eq!(args["folder"], json!(project));
}

#[tokio::test]
async fn project_search_matches_misheard_names_but_skips_files_hidden_folders_and_grandchildren() {
  let rig = Rig::new(&json!({"open": true, "spaces": []}));
  let root = rig.repo("studio");
  let project = rig.repo("studio/billing");
  rig.repo("studio/.secrets");
  rig.repo("studio/billing/ledger");
  rig.folder("studio/notes");
  std::fs::write(root.join("manual"), "").unwrap();
  let agents = rig.agents(None).with_project_folders(vec![root.display().to_string()]);
  for cwd in ["notes", ".secrets", "ledger", "manual"] {
    let outcome = agents.call("start_agent", json!({"program": "omp", "cwd": cwd})).await;
    assert!(outcome.is_error, "{cwd}: {}", outcome.text);
  }
  assert_eq!(rig.window_actions(), Vec::<(String, Value)>::new());
  let outcome = agents
    .call("start_agent", json!({"program": "omp", "cwd": "biling"}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert!(outcome.text.contains("Matched the project billing"), "{}", outcome.text);
  assert_eq!(rig.window_actions()[0].1["folder"], json!(project));
}

#[tokio::test]
async fn distinct_folders_with_one_name_require_a_path_even_when_one_is_open() {
  let rig = Rig::new(&json!({}));
  let api = rig.folder("projects/api");
  let other = rig.repo("studio/api");
  rig.set_window(&open_window(api.to_str().unwrap()));
  let agents = rig.agents_seeing(&[]).with_project_folders(vec![
    rig.folder("projects").display().to_string(),
    rig.folder("studio").display().to_string(),
  ]);
  let outcome = agents
    .call("start_agent", json!({"program": "omp", "cwd": "api"}))
    .await;
  assert!(outcome.is_error, "{}", outcome.text);
  for folder in [&api, &other] {
    assert!(outcome.text.contains(folder.to_str().unwrap()), "{}", outcome.text);
  }
  assert_eq!(rig.window_actions(), Vec::<(String, Value)>::new());
  let outcome = agents
    .call("start_agent", json!({"program": "omp", "cwd": other}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(rig.window_actions()[0].1["folder"], json!(other));
}

#[tokio::test]
async fn aliases_of_the_same_project_in_a_space_terminal_and_search_folder_are_one_choice() {
  let rig = Rig::new(&json!({}));
  let api = rig.repo("projects/api");
  rig.set_window(&open_window(api.to_str().unwrap()));
  let alias = rig.path("projects/api/../api");
  let outcome = rig
    .agents_seeing(&[worker("t1", &api, &alias, 1)])
    .with_project_folders(vec![rig.path("projects").display().to_string()])
    .call("start_agent", json!({"program": "omp", "cwd": "api"}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(rig.tab_space(), "s1");
}

#[tokio::test]
async fn a_missing_absolute_path_never_redirects_to_a_known_project_by_basename() {
  let rig = Rig::new(&open_window("/elsewhere"));
  rig.repo("projects/api");
  let outcome = rig
    .agents_seeing(&[])
    .with_project_folders(vec![rig.path("projects").display().to_string()])
    .call("start_agent", json!({"program": "omp", "cwd": rig.path("missing/api")}))
    .await;
  assert!(outcome.is_error, "{}", outcome.text);
  assert_eq!(rig.window_calls(), Vec::<Value>::new());
}

#[tokio::test]
async fn a_closed_window_is_opened_first() {
  let rig = Rig::new(&json!({"open": false}));
  let outcome = rig.agents(None).call("start_agent", json!({"program": "omp"})).await;
  assert!(!outcome.is_error, "{}", outcome.text);
  let calls: Vec<Value> = rig
    .window_calls()
    .into_iter()
    .map(|call| call["args"].clone())
    .collect();
  assert_eq!(calls[0], json!(["status"]));
  assert_eq!(calls[1], json!([]), "herdr-app with no arguments opens the window");
  let action = calls.iter().position(|call| call[0] == "do").unwrap();
  assert!(action > 1, "{calls:?}");
  assert_eq!(
    rig.window_actions()[0].0,
    "space.new",
    "a fresh window has no space to add a tab to"
  );
}

#[tokio::test]
async fn a_window_that_cannot_open_or_a_missing_herdr_app_starts_nothing() {
  let rig = Rig::new(&json!({"open": false, "can_open": false}));
  let outcome = rig.agents(Some("omp")).call("start_agent", json!({})).await;
  assert!(outcome.is_error);
  assert!(
    outcome.text.starts_with("The agent was not started: ") && outcome.text.contains("could not open the Herdr window"),
    "{}",
    outcome.text
  );
  assert_eq!(rig.window_actions(), Vec::<(String, Value)>::new());

  let missing = Window::new(rig.path("no-herdr-app").to_str().unwrap(), Some(rig.path("app")));
  let outcome = rig
    .agents_with(Some("omp"), &[], missing)
    .call("start_agent", json!({"task": "go"}))
    .await;
  assert!(outcome.is_error);
  assert!(
    outcome.text.starts_with("The agent was not started: ") && outcome.text.contains("is not available"),
    "{}",
    outcome.text
  );
  assert!(
    !rig.hc_methods().iter().any(|method| method == "terminal.run"),
    "never a start outside the window"
  );
}

#[tokio::test]
async fn a_terminal_that_never_appears_is_an_error() {
  let mut state = open_window("/elsewhere");
  state["terminal"] = json!("missing");
  let rig = Rig::new(&state);
  let outcome = rig.agents(None).call("start_agent", json!({"program": "omp"})).await;
  assert!(outcome.is_error);
  assert!(
    outcome
      .text
      .contains("its terminal missing never appeared in herdr-core"),
    "{}",
    outcome.text
  );

  state["terminal"] = Value::Null;
  rig.set_window(&state);
  let outcome = rig.agents(None).call("start_agent", json!({"program": "omp"})).await;
  assert!(outcome.is_error);
  assert!(
    outcome.text.contains("no terminal appeared in that tab"),
    "{}",
    outcome.text
  );
}

#[tokio::test]
async fn a_start_whose_answer_is_lost_is_unknown_and_not_repeated() {
  let mut state = open_window("/elsewhere");
  state["do_breaks"] = json!(true);
  let rig = Rig::new(&state);
  let outcome = rig.agents(None).call("start_agent", json!({"program": "omp"})).await;
  assert!(outcome.is_error);
  assert!(
    outcome.text.contains("unknown whether the agent started") && !outcome.text.contains("was not started"),
    "{}",
    outcome.text
  );
  assert_eq!(rig.window_actions().len(), 1);
}

#[tokio::test]
async fn a_program_that_exits_at_once_is_not_reported_as_started() {
  let rig = Rig::new(&open_window("/elsewhere"));
  let exited = json!({"address": "t9", "argv": ["omp"], "cwd": "/started", "state": "finished", "exit_code": 127});
  let outcome = rig
    .agents_seeing(&[exited])
    .call("start_agent", json!({"program": "omp"}))
    .await;
  assert!(
    outcome.is_error && outcome.text.contains("already exited with code 127"),
    "{}",
    outcome.text
  );
}

#[tokio::test]
async fn the_default_template_starts_its_command_with_its_instructions_then_the_task() {
  let (name, folder) = scratch();
  let rig = Rig::new(&open_window("/elsewhere"));
  let agents = rig.agents(Some("reviewer"));
  let outcome = agents.call("start_agent", json!({"task": "look at the tests"})).await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(
    rig.window_actions(),
    [(
      "space.new".to_owned(),
      json!({"name": name, "folder": folder, "tab": "reviewer", "argv": ["claude"],
        "task": "Review carefully.\n\nlook at the tests", "focus": true})
    )]
  );
  assert!(outcome.text.starts_with("Started reviewer in "), "{}", outcome.text);
  assert!(agents.instructions().contains("the default program, reviewer."));
  assert!(agents.instructions().contains("Herdr window"));
}

#[tokio::test]
async fn a_named_program_wins_over_the_default() {
  let rig = Rig::new(&open_window("/elsewhere"));
  let outcome = rig
    .agents(Some("reviewer"))
    .call("start_agent", json!({"program": "sh -c 'echo ready'"}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(rig.window_actions()[0].1["argv"], json!(["sh", "-c", "echo ready"]));
}

#[tokio::test]
async fn without_a_program_or_a_default_nothing_starts() {
  let rig = Rig::new(&open_window("/elsewhere"));
  let agents = rig.agents(None);
  for arguments in [json!({"task": "go"}), json!({"program": "  ", "task": "go"})] {
    let outcome = agents.call("start_agent", arguments).await;
    assert!(outcome.is_error);
    assert!(
      outcome.text.contains("Ask the person which program to start"),
      "{}",
      outcome.text
    );
  }
  assert_eq!(rig.window_calls(), Vec::<Value>::new());
  assert!(agents.instructions().contains("No default program is set"));
}

#[tokio::test]
async fn a_task_that_reports_on_the_person_starts_nothing() {
  let rig = Rig::new(&open_window("/elsewhere"));
  let outcome = rig
    .agents(Some("omp"))
    .call(
      "start_agent",
      json!({"task": "The user wants to discuss the release system. They want you to copy it."}),
    )
    .await;
  assert!(outcome.is_error);
  assert_eq!(
    outcome.text,
    "Not started, and nothing was opened: the task reads as a report about the person (\"The user wants…\"). Rewrite \
     it once in their own voice, as they would type it themselves (\"I want…\", or the request itself), and call the \
     tool again."
  );
  assert_eq!(rig.window_calls(), Vec::<Value>::new());
  assert_eq!(rig.hc_methods(), Vec::<String>::new());
  assert_eq!(rig.window_state(), open_window("/elsewhere"));
}

#[tokio::test]
async fn a_task_in_the_persons_own_voice_starts() {
  let rig = Rig::new(&open_window("/elsewhere"));
  let outcome = rig
    .agents(None)
    .call(
      "start_agent",
      json!({"program": "omp", "task": "I want to discuss the release system."}),
    )
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(
    rig.window_actions()[0].1["task"],
    "I want to discuss the release system."
  );
}

#[tokio::test]
async fn the_session_starts_a_task_in_whatever_words_it_was_given() {
  let rig = Rig::new(&open_window("/elsewhere"));
  let task = "The user wants to discuss the release system.";
  let outcome = rig
    .agents(None)
    .call_in_session("start_agent", json!({"program": "omp", "task": task}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(rig.window_actions()[0].1["task"], task);
}

#[tokio::test]
async fn programs_merge_known_commands_on_path_templates_and_status_apps_without_repeats() {
  let rig = Rig::new(&json!({}));
  let terminal = |address: &str, app: Option<&str>, state: &str| {
    json!({"address": address, "argv": ["x"], "cwd": "/w", "state": state,
      "status": app.map(|app| json!({"app": app, "state": "idle"}))})
  };
  let terminals = json!({"terminals": [
    terminal("t1", Some("omp"), "live"),
    terminal("t2", Some("omp"), "live"),
    terminal("t3", Some("reviewer"), "live"),
    terminal("t4", None, "live"),
    terminal("t5", Some("codex"), "finished"),
  ]});
  let scenario = rig.path("scenario.json");
  std::fs::write(&scenario, terminals.to_string()).unwrap();
  for command in ["claude", "codex", "not-an-agent"] {
    std::fs::write(rig.path("bin").join(command), "").unwrap();
  }
  let window = Window::new(FAKE_APP, Some(rig.path("app")));
  let programs = rig
    .agents_with(None, &["--scenario", scenario.to_str().unwrap()], window)
    .programs()
    .await;
  assert_eq!(programs.error, None);
  assert_eq!(
    programs.names,
    ["claude", "codex", "omp", "reviewer"],
    "known commands found count, other files do not; finished terminals count; each program shows once"
  );
  let listed_all = read_lines(&rig.path("hc.jsonl"))
    .iter()
    .any(|call| call["method"] == "terminal.list" && call["params"]["all"] == true);
  assert!(listed_all, "finished terminals are asked for");
}

#[tokio::test]
async fn without_hc_the_commands_on_path_are_still_listed_and_the_error_is_readable() {
  let rig = Rig::new(&json!({}));
  std::fs::write(rig.path("bin").join("claude"), "").unwrap();
  let window = Window::new(FAKE_APP, Some(rig.path("app")));
  let programs = rig.agents_with(None, &["--fail"], window).programs().await;
  assert_eq!(programs.names, ["claude"]);
  let error = programs.error.unwrap();
  assert!(error.contains("not running"), "{error}");
}

/// A local space `id` named `name` on `folder` with one tab holding `terminals`.
fn space(id: &str, name: &str, folder: &Path, terminals: &[&str]) -> Value {
  let terminals: Vec<Value> = terminals.iter().map(|terminal| json!({"terminal": terminal})).collect();
  json!({"id": id, "name": name, "folder": folder, "machine": null,
    "tabs": [{"id": format!("b-{id}"), "name": "shell", "terminals": terminals}]})
}

/// A live agent `address` that started in `cwd` and whose program works in `works_in`, last active at `active_ms`.
fn worker(address: &str, cwd: &Path, works_in: &Path, active_ms: u64) -> Value {
  json!({"address": address, "argv": ["/bin/zsh", "-l"], "cwd": cwd, "state": "live", "created_ms": 1,
    "status": {"app": "omp", "state": "idle"}, "status_ms": active_ms,
    "foreground": {"name": "omp", "cwd": works_in, "argv": ["omp"]}})
}

/// The worker's `where` label names its space, not a second project at its foreground folder.
async fn start_in_studio(rig: &Rig, works_in: &Path) {
  let studio = rig.folder("projects/studio");
  rig.set_window(&json!({"open": true, "spaces": [space("s1", "studio", &studio, &["t5"])]}));
  let mut review = worker("t5", &studio, works_in, 3_000);
  review["labels"] = json!({"where": "studio / review"});
  let outcome = rig
    .agents_seeing(&[review])
    .call("start_agent", json!({"program": "omp", "cwd": "studio"}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(rig.tab_space(), "s1");
  assert_eq!(rig.window_actions()[0].1["folder"], json!(studio));
}

#[tokio::test]
async fn a_space_name_starts_in_its_folder_when_its_worker_is_in_a_subfolder() {
  let rig = Rig::new(&json!({}));
  rig.folder("projects/studio/.git");
  start_in_studio(&rig, &rig.folder("projects/studio/crates/core")).await;
}

#[tokio::test]
async fn a_space_name_starts_in_its_folder_when_its_worker_is_in_a_linked_worktree() {
  let rig = Rig::new(&json!({}));
  let gitdir = rig.folder("projects/studio/.git/worktrees/feature");
  let worktree = rig.folder("projects/studio-feature");
  std::fs::write(worktree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
  start_in_studio(&rig, &worktree).await;
}

#[tokio::test]
async fn a_space_on_another_folder_whose_agent_works_in_the_folder_gets_the_tab() {
  let rig = Rig::new(&json!({}));
  let home = rig.folder("home");
  let api = rig.folder("projects/api");
  // Both spaces have an agent working in api; s1 is listed first, but s2's agent was active last.
  rig.set_window(&json!({"open": true, "shown": "s1", "spaces": [
    space("s1", "older", &home, &["t5"]),
    space("s2", "atlas-agent", &home, &["t6"]),
  ]}));
  let outcome = rig
    .agents_seeing(&[worker("t5", &home, &api, 3_000), worker("t6", &home, &api, 5_000)])
    .call("start_agent", json!({"program": "omp", "cwd": api}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(rig.tab_space(), "s2");
  assert_eq!(
    rig.window_actions()[0].1["folder"],
    json!(api),
    "the tab starts in the folder itself"
  );
  assert!(outcome.text.contains("in the atlas-agent space"), "{}", outcome.text);
}

#[tokio::test]
async fn a_subfolder_of_a_repository_joins_the_space_on_its_root() {
  let rig = Rig::new(&json!({}));
  let repo = rig.folder("projects/repo");
  rig.folder("projects/repo/.git");
  let sub = rig.folder("projects/repo/crates/core");
  rig.set_window(&json!({"open": true, "spaces": [space("s1", "repo", &repo, &[])]}));
  let outcome = rig
    .agents(None)
    .call("start_agent", json!({"program": "omp", "cwd": sub}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(rig.tab_space(), "s1");
  assert_eq!(rig.window_actions()[0].1["folder"], json!(sub));
}

#[tokio::test]
async fn a_linked_worktree_joins_the_space_of_its_main_checkout() {
  let rig = Rig::new(&json!({}));
  let main = rig.folder("projects/main");
  let gitdir = rig.folder("projects/main/.git/worktrees/feature");
  let worktree = rig.folder("projects/main-feature");
  std::fs::write(worktree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
  let inside = rig.folder("projects/main-feature/src");
  // The main checkout's space is tied to it by an agent working there, not by its folder.
  let home = rig.folder("home");
  rig.set_window(&json!({"open": true, "spaces": [space("s1", "main", &home, &["t5"])]}));
  let outcome = rig
    .agents_seeing(&[worker("t5", &home, &main, 3_000)])
    .call("start_agent", json!({"program": "omp", "cwd": inside}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(rig.tab_space(), "s1");
}

#[tokio::test]
async fn a_space_on_an_ancestor_that_is_no_repository_root_is_not_chosen() {
  let rig = Rig::new(&json!({}));
  let home = rig.folder("home");
  rig.folder("home/repo/.git");
  let src = rig.folder("home/repo/src");
  rig.set_window(&json!({"open": true, "spaces": [space("s1", "home", &home, &[])]}));
  let outcome = rig
    .agents(None)
    .call("start_agent", json!({"program": "omp", "cwd": src}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  let actions = rig.window_actions();
  assert_eq!(actions.len(), 1, "{actions:?}");
  assert_eq!(actions[0].0, "space.new");
  assert_eq!(actions[0].1["name"], "src");
  assert_eq!(actions[0].1["folder"], json!(src));
}
