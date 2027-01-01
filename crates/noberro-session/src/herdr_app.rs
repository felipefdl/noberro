//! Showing in the Herdr app window what the assistant talks about.
//!
//! The Herdr app, a separate program, shows the person's agents in a window; its `herdr-app` command changes what
//! that window shows. While the assistant answers about one agent, the window peeks at that agent's terminal. While it
//! answers about several, a small overlay (the [`MOD_NAME`] mod, installed into the app's home) lists them and marks
//! the one being spoken. With `auto_focus`, the window focuses each agent as the voice reaches it instead: the agent a
//! word of its session title names, or for a named project its first agent the window goes to ([`Names`]). The person
//! can also ask to see an agent ([`show`]): the window focuses it, after giving it a tab when it has no place there.
//!
//! The window is optional. When it is closed, `herdr-app` is missing, or a call fails or takes longer than
//! [`CALL_TIMEOUT`], nothing happens and nothing is reported beyond a debug line. Calls run in order on their own task,
//! never on a turn's path; [`HerdrApp::in_front`] reads the agent in front there too, after the calls queued before
//! it. A focus the task made (`auto_focus`) is reported once the window shows that agent in front, before any later
//! read is answered: a call the window accepted without moving, as for an agent with no tab, is no focus. The two
//! exceptions run where they are asked for: [`agent_in_front`], read once as a conversation opens, and
//! [`show`], whose failure is the tool's answer. Only `status` and `ls` are used to find the window: they never open
//! one. Peeks and overlays the person opened are left alone: a peek is closed only when it is the one this module
//! opened, and nothing is opened over an overlay already on screen.

use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use noberro_agents::Window;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::config::HerdrAppSettings;
use crate::tools::Mention;

/// The overlay mod that lists the agents of a brief.
pub const MOD_NAME: &str = "noberro-brief";
/// Its files, written into `<app home>/mods/noberro-brief/`.
const MOD_FILES: [(&str, &str); 2] = [
  ("mod.json", include_str!("../herdr-app-mod/mod.json")),
  ("main.js", include_str!("../herdr-app-mod/main.js")),
];
/// The brief the mod shows, beside its files. Hidden, so writing it does not reload the mod.
const STATE_FILE: &str = ".state.json";
/// The longest a `herdr-app` call may take.
pub const CALL_TIMEOUT: Duration = Duration::from_millis(400);

/// The Herdr window, as far as a voice session shows things in it. Cheap to clone; the calls run on a task that
/// finishes the queued calls, closes what it opened, and ends when the last clone is dropped.
#[derive(Clone)]
pub struct HerdrApp {
  ops: mpsc::UnboundedSender<Op>,
  settings: HerdrAppSettings,
}

enum Op {
  Answer(Mention),
  Brief(Vec<Mention>),
  Reached(Reach),
  End,
  Shown,
  Front(oneshot::Sender<Option<String>>),
}

impl HerdrApp {
  /// Starts the window calls of `settings`, and installs (or updates) the brief mod in the app's home when that home
  /// exists. `focused` gets the handle of every agent the window focused for this module, once `agent.focus`
  /// succeeded. Needs a tokio runtime.
  pub fn start(settings: HerdrAppSettings, focused: impl Fn(String) + Send + Sync + 'static) -> Self {
    let (ops, mut rx) = mpsc::unbounded_channel();
    let mut worker = Worker::new(&settings, Box::new(focused));
    // Detached: dropping the handle lets it finish what is queued rather than cutting a close short.
    drop(tokio::spawn(async move {
      worker.install();
      while let Some(op) = rx.recv().await {
        worker.handle(op).await;
      }
      worker.end().await;
    }));
    Self { ops, settings }
  }

  /// The settings it runs with.
  pub const fn settings(&self) -> &HerdrAppSettings {
    &self.settings
  }

  /// An answer about `agent` starts: peek at it (focus it with `auto_focus`). Ends whatever was shown before.
  pub fn answer(&self, agent: Mention) {
    let _ = self.ops.send(Op::Answer(agent));
  }

  /// An answer about several `agents` starts: list them in the overlay (with `auto_focus`, wait for
  /// [`HerdrApp::reached`]). Ends whatever was shown before.
  pub fn brief(&self, agents: Vec<Mention>) {
    let _ = self.ops.send(Op::Brief(agents));
  }

  /// The voice reached an agent of that answer: mark it (focus it with `auto_focus`).
  pub fn reached(&self, reach: Reach) {
    let _ = self.ops.send(Op::Reached(reach));
  }

  /// The answer or brief ended: close what was opened for it.
  pub fn end(&self) {
    let _ = self.ops.send(Op::End);
  }

  /// [`show`] put an agent in front: close the peek this module opened, which would cover it.
  pub fn shown(&self) {
    let _ = self.ops.send(Op::Shown);
  }

  /// What is in front, read through `status` after the calls queued before it (so a peek this module opened is
  /// closed by then when an `end` was queued): `None` when the window has no terminal in front. The sender is dropped
  /// when no window answers, which says nothing about what is in front.
  pub fn in_front(&self) -> oneshot::Receiver<Option<String>> {
    let (tx, rx) = oneshot::channel();
    let _ = self.ops.send(Op::Front(tx));
    rx
  }
}

/// The handle of the terminal in front in the Herdr window of `settings`, read through `status`; `None` when
/// `[herdr_app]` is off or no window answers.
pub async fn agent_in_front(settings: &HerdrAppSettings) -> Option<String> {
  if !settings.enabled {
    return None;
  }
  front_agent(&Cli::of(settings).status().await?)
}

/// The `agent` a window's `status` names as in front.
fn front_agent(status: &Value) -> Option<String> {
  status
    .get("agent")?
    .as_str()
    .filter(|handle| !handle.trim().is_empty())
    .map(str::to_owned)
}

/// Shows the terminal `address` in the Herdr window of `settings`.
///
/// It gives the terminal a tab when the window has no place for it (an agent started outside the window has none),
/// then focuses it. `Ok(true)` when it got a tab. The error says what the window answered.
pub async fn show(settings: &HerdrAppSettings, address: &str) -> Result<bool, String> {
  let cli = Cli::of(settings);
  let listing = cli.run(&["ls"]).await?;
  let terminal = json!({ "terminal": address });
  let placed = !names(&listing, address);
  if placed {
    cli.try_act("terminal.keep", &terminal).await?;
  }
  cli.try_act("agent.focus", &terminal).await?;
  Ok(placed)
}

/// Whether `listing` (the window's `ls`) names `address` anywhere: as a terminal with a pane or as a sub-agent.
fn names(listing: &Value, address: &str) -> bool {
  match listing {
    Value::String(text) => text == address,
    Value::Array(items) => items.iter().any(|item| names(item, address)),
    Value::Object(fields) => fields.values().any(|field| names(field, address)),
    _ => false,
  }
}

/// Where the voice is in an answer about several agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reach {
  /// The agent it is on, by its place among the answer's agents.
  pub agent: usize,
  /// The voice named the agent's project, not the agent: another agent of that project can stand for it.
  pub project: bool,
}

/// The state of an agent in the middle of a turn.
const WORKING: &str = "working";
/// The shortest word of a session title that names its agent.
const TITLE_WORD_CHARS: usize = 4;

/// How the agents of an answer are recognized in what the voice says.
///
/// A project, by its whole name or a part of a `machine: folder` name, names its first working agent here, else its
/// first. Agents that share a project are told apart by a word of their session title that no other title here and
/// no project name has. A title said in other words, such as a translation, names nobody.
pub struct Names {
  needles: Vec<Needle>,
}

struct Needle {
  /// Lowercased.
  word: Vec<char>,
  reach: Reach,
  /// A whole project name or a title word, which beats a part of another project's name said in the same place.
  whole: bool,
}

impl Names {
  /// The names of `agents`, in the order the answer got them.
  pub fn of(agents: &[Mention]) -> Self {
    let same = |agent: &Mention, other: &Mention| agent.project.trim() == other.project.trim();
    let mut needles = Vec::new();
    let mut project_words = HashSet::new();
    for (index, agent) in agents.iter().enumerate() {
      if agents.iter().take(index).any(|earlier| same(agent, earlier)) {
        continue;
      }
      let lead = agents
        .iter()
        .position(|other| same(agent, other) && other.state == WORKING)
        .unwrap_or(index);
      let reach = Reach {
        agent: lead,
        project: true,
      };
      let project = agent.project.trim();
      needles.extend(project_parts(project).map(|part| Needle {
        word: part.chars().flat_map(char::to_lowercase).collect(),
        reach,
        whole: part == project,
      }));
      project_words.extend(words(project));
    }
    let titles: Vec<HashSet<String>> = agents.iter().map(|agent| words(&agent.title).collect()).collect();
    for (index, (agent, title)) in agents.iter().zip(&titles).enumerate() {
      // An agent alone in its project goes by the project: its title's words also describe other agents' work.
      if agents.iter().filter(|other| same(agent, other)).count() < 2 {
        continue;
      }
      let reach = Reach {
        agent: index,
        project: false,
      };
      needles.extend(
        title
          .iter()
          .filter(|word| {
            word.chars().count() >= TITLE_WORD_CHARS
              && !project_words.contains(*word)
              && titles.iter().filter(|other| other.contains(*word)).count() == 1
          })
          .map(|word| Needle {
            word: word.chars().collect(),
            reach,
            whole: true,
          }),
      );
    }
    Self { needles }
  }

  /// Where the voice is after `heard` characters of `text`: at the name it said last. `None` before the first.
  pub fn reached(&self, text: &str, heard: usize) -> Option<Reach> {
    let lower: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    self
      .needles
      .iter()
      .filter_map(|needle| {
        last_word(&lower, &needle.word, heard).map(|at| (at, needle.word.len(), needle.whole, needle))
      })
      .max_by_key(|(at, len, whole, _)| (*at, *len, *whole))
      .map(|(_, _, _, needle)| needle.reach)
  }
}

/// The words of `text`, lowercased.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
  text
    .split(|c: char| !c.is_alphanumeric())
    .filter(|word| !word.is_empty())
    .map(str::to_lowercase)
}

/// The ways an answer names `project`: the whole name, then each part of a `machine: folder` name.
fn project_parts(project: &str) -> impl Iterator<Item = &str> {
  std::iter::once(project)
    .chain(
      project
        .split([':', '/'])
        .map(str::trim)
        .filter(move |part| part.chars().count() >= 3 && *part != project),
    )
    .filter(|part| !part.is_empty())
}

/// Where `needle` last starts in `text` before `before`, as a whole word.
fn last_word(text: &[char], needle: &[char], before: usize) -> Option<usize> {
  let mut last = None;
  let mut from = 0;
  while let Some(at) = find_word(text, needle, from).filter(|at| *at < before) {
    last = Some(at);
    from = at + 1;
  }
  last
}

/// Where `needle` starts in `text` at or after `from`, as a whole word.
fn find_word(text: &[char], needle: &[char], from: usize) -> Option<usize> {
  if needle.is_empty() || needle.len() > text.len() {
    return None;
  }
  let last = text.len() - needle.len();
  (from..=last).find(|&at| {
    text.get(at..at + needle.len()) == Some(needle)
      && (at == 0 || text.get(at - 1).is_none_or(|c| !c.is_alphanumeric()))
      && text.get(at + needle.len()).is_none_or(|c| !c.is_alphanumeric())
  })
}

// MARK: Worker

struct Worker {
  cli: Cli,
  auto_focus: bool,
  /// Told each agent the window focused for this module.
  focused: Box<dyn Fn(String) + Send + Sync>,
  /// The app's home, when it exists.
  home: Option<PathBuf>,
  peek: Option<Peek>,
  brief: Option<Brief>,
}

/// A peek this module opened.
struct Peek {
  address: String,
  /// Its overlay id as `status` reports it.
  overlay: Option<String>,
}

/// An answer about several agents being shown.
struct Brief {
  agents: Vec<Mention>,
  current: Option<usize>,
  /// The agent the window went to for it (`auto_focus`).
  front: Option<usize>,
  /// The overlay this module opened for it.
  overlay: Option<String>,
}

impl Brief {
  /// The agents that can stand for `reach`, best first: the agent itself, then, when only its project was named, the
  /// others of that project here, working ones first.
  fn candidates(&self, reach: Reach) -> Vec<usize> {
    let Some(agent) = self.agents.get(reach.agent) else {
      return Vec::new();
    };
    let mut order = vec![reach.agent];
    if reach.project {
      for working in [true, false] {
        order.extend(
          self
            .agents
            .iter()
            .enumerate()
            .filter(|(index, other)| {
              *index != reach.agent && other.project == agent.project && (other.state == WORKING) == working
            })
            .map(|(index, _)| index),
        );
      }
    }
    order
  }
}

impl Worker {
  fn new(settings: &HerdrAppSettings, focused: Box<dyn Fn(String) + Send + Sync>) -> Self {
    Self {
      cli: Cli::of(settings),
      auto_focus: settings.auto_focus,
      focused,
      home: app_home(settings).filter(|home| home.is_dir()),
      peek: None,
      brief: None,
    }
  }

  /// Installs the brief mod and clears any brief a previous run left.
  fn install(&self) {
    let Some(home) = &self.home else {
      tracing::debug!("no Herdr app home; the brief overlay is not installed");
      return;
    };
    if let Err(error) = install_mod(home) {
      tracing::debug!(%error, "cannot install the brief overlay");
    }
  }

  async fn handle(&mut self, op: Op) {
    match op {
      Op::Answer(agent) => {
        self.end().await;
        if self.auto_focus {
          self.focus(&agent).await;
        } else {
          self.open_peek(agent).await;
        }
      }
      Op::Brief(agents) => {
        self.end().await;
        self.open_brief(agents).await;
      }
      Op::Reached(reach) => self.reach(reach).await,
      Op::End => self.end().await,
      Op::Shown => self.close_peek().await,
      Op::Front(reply) => {
        if let Some(status) = self.cli.status().await {
          let _ = reply.send(front_agent(&status));
        }
      }
    }
  }

  /// Focuses `agent` and reports it once the window shows it in front; whether it does. The window can accept the
  /// call without moving, as for an agent with no tab there: that is no focus, and nothing is reported.
  async fn focus(&self, agent: &Mention) -> bool {
    if self.cli.status().await.is_none()
      || self
        .cli
        .act("agent.focus", &json!({ "terminal": agent.address }))
        .await
        .is_none()
    {
      return false;
    }
    let moved = self
      .cli
      .status()
      .await
      .as_ref()
      .and_then(front_agent)
      .is_some_and(|front| front == agent.address);
    if moved {
      (self.focused)(agent.address.clone());
    }
    moved
  }

  async fn open_peek(&mut self, agent: Mention) {
    let Some(before) = self.cli.status().await else {
      return;
    };
    let before = overlays(&before);
    if !before.is_empty() {
      tracing::debug!("the Herdr window shows an overlay; no peek over it");
      return;
    }
    if self
      .cli
      .act("terminal.peek", &json!({ "terminal": agent.address }))
      .await
      .is_none()
    {
      return;
    }
    let overlay = self
      .cli
      .status()
      .await
      .and_then(|after| overlays(&after).into_iter().find_map(|entry| entry.id));
    self.peek = Some(Peek {
      address: agent.address,
      overlay,
    });
  }

  /// Closes the peek this module opened, when it is still on screen.
  async fn close_peek(&mut self) {
    let Some(peek) = self.peek.take() else {
      return;
    };
    let Some(status) = self.cli.status().await else {
      return;
    };
    let shown = overlays(&status);
    // Without ids, only a lone overlay showing the same terminal is taken as this module's peek.
    let ours = peek.overlay.as_ref().map_or_else(
      || shown.len() == 1 && shown.iter().any(|entry| entry.text.contains(&peek.address)),
      |id| shown.iter().any(|entry| entry.id.as_ref() == Some(id)),
    );
    if !ours {
      return;
    }
    let args = peek
      .overlay
      .as_ref()
      .map_or_else(|| json!({}), |id| json!({ "id": id }));
    self.cli.act("overlay.close", &args).await;
  }

  async fn open_brief(&mut self, agents: Vec<Mention>) {
    if self.auto_focus {
      self.brief = Some(Brief {
        agents,
        current: None,
        front: None,
        overlay: None,
      });
      return;
    }
    let Some(home) = self.home.clone() else {
      return;
    };
    let Some(status) = self.cli.status().await else {
      return;
    };
    let mut brief = Brief {
      agents,
      current: None,
      front: None,
      overlay: None,
    };
    if write_state(&home, Some(&brief)).is_err() {
      return;
    }
    let shown = overlays(&status);
    if let Some(open) = shown.iter().find(|entry| entry.text.contains(MOD_NAME)) {
      brief.overlay.clone_from(&open.id);
    } else if shown.is_empty() {
      if self.cli.act("mod.open", &json!({ "name": MOD_NAME })).await.is_none() {
        let _ = write_state(&home, None);
        return;
      }
      brief.overlay = self
        .cli
        .status()
        .await
        .and_then(|after| overlays(&after).into_iter().find(|entry| entry.text.contains(MOD_NAME)))
        .and_then(|entry| entry.id);
    } else {
      tracing::debug!("the Herdr window shows an overlay; no brief over it");
      let _ = write_state(&home, None);
      return;
    }
    self.brief = Some(brief);
  }

  async fn reach(&mut self, reach: Reach) {
    let Some(brief) = self.brief.as_mut() else {
      return;
    };
    if !self.auto_focus {
      if brief.current != Some(reach.agent) && reach.agent < brief.agents.len() {
        brief.current = Some(reach.agent);
        if let Some(home) = &self.home {
          let _ = write_state(home, self.brief.as_ref());
        }
      }
      return;
    }
    let front = brief.front;
    let candidates: Vec<(usize, Mention)> = brief
      .candidates(reach)
      .into_iter()
      .filter_map(|index| Some((index, brief.agents.get(index)?.clone())))
      .collect();
    for (index, agent) in candidates {
      // The window is there already, or goes there now. An agent without a tab is passed over.
      if front == Some(index) || self.focus(&agent).await {
        if let Some(brief) = self.brief.as_mut() {
          brief.front = Some(index);
        }
        return;
      }
    }
  }

  async fn end(&mut self) {
    self.close_peek().await;
    let Some(brief) = self.brief.take() else {
      return;
    };
    if self.auto_focus {
      return;
    }
    if let Some(home) = &self.home {
      // The overlay closes itself when it reads this.
      let _ = write_state(home, None);
    }
    let Some(id) = brief.overlay else {
      return;
    };
    let Some(status) = self.cli.status().await else {
      return;
    };
    if overlays(&status).iter().any(|entry| entry.id.as_ref() == Some(&id)) {
      self.cli.act("overlay.close", &json!({ "id": id })).await;
    }
  }
}

/// An overlay as `status` lists it: its id, when it has one, and its JSON text to look into.
struct Overlay {
  id: Option<String>,
  text: String,
}

fn overlays(status: &Value) -> Vec<Overlay> {
  status
    .get("overlays")
    .and_then(Value::as_array)
    .map_or_else(Vec::new, |list| {
      list
        .iter()
        .map(|entry| Overlay {
          id: entry
            .as_str()
            .or_else(|| entry.get("id").and_then(Value::as_str))
            .map(str::to_owned),
          text: entry.to_string(),
        })
        .collect()
    })
}

// MARK: The command

/// The window's `herdr-app` ([`Window`], the one wrapper of that command) with [`CALL_TIMEOUT`] on every call.
struct Cli {
  window: Window,
}

impl Cli {
  /// The `herdr-app` of `settings`.
  fn of(settings: &HerdrAppSettings) -> Self {
    Self {
      window: settings.window(),
    }
  }

  /// The window's status, or `None` when no window answers.
  async fn status(&self) -> Option<Value> {
    self.quiet(self.run(&["status"]).await)
  }

  /// Runs app command `command` with `args`; `None` when it failed.
  async fn act(&self, command: &str, args: &Value) -> Option<Value> {
    self.quiet(self.try_act(command, args).await)
  }

  /// Runs app command `command` with `args`; the error is what the window answered.
  async fn try_act(&self, command: &str, args: &Value) -> Result<Value, String> {
    self.window.act(command, args, CALL_TIMEOUT).await
  }

  /// A failure as a debug line only.
  fn quiet(&self, result: Result<Value, String>) -> Option<Value> {
    result.inspect_err(|error| self.log_failure(error)).ok()
  }

  fn log_failure(&self, error: &str) {
    tracing::debug!(program = %self.window.program(), %error, "herdr-app call failed");
  }

  /// Runs `herdr-app args…` with [`CALL_TIMEOUT`]; see [`Window::run`].
  async fn run(&self, args: &[&str]) -> Result<Value, String> {
    self.window.run(args, CALL_TIMEOUT).await
  }
}

// MARK: Files

/// The Herdr app's home: the configured one, else `HERDR_APP_HOME`, else `~/.config/herdr-app`.
fn app_home(settings: &HerdrAppSettings) -> Option<PathBuf> {
  settings
    .home
    .clone()
    .or_else(|| std::env::var_os("HERDR_APP_HOME").map(PathBuf::from))
    .or_else(|| dirs::home_dir().map(|home| home.join(".config").join("herdr-app")))
}

/// Writes the mod's files into `home` where their content differs, leaving everything else in the folder (the app's
/// own generated files) alone, and clears the brief.
pub fn install_mod(home: &Path) -> std::io::Result<()> {
  let folder = home.join("mods").join(MOD_NAME);
  std::fs::create_dir_all(&folder)?;
  for (name, content) in MOD_FILES {
    let path = folder.join(name);
    if std::fs::read_to_string(&path).is_ok_and(|current| current == content) {
      continue;
    }
    write_atomically(&folder, &path, content)?;
  }
  write_state(home, None)
}

/// Writes the brief the overlay shows, or an inactive one.
fn write_state(home: &Path, brief: Option<&Brief>) -> std::io::Result<()> {
  let state = brief.map_or_else(
    || json!({ "active": false, "agents": [], "current": null }),
    |brief| {
      json!({
        "active": true,
        "current": brief.current,
        "agents": brief
          .agents
          .iter()
          .map(|agent| json!({ "project": agent.project, "title": agent.title, "state": agent.state }))
          .collect::<Vec<_>>(),
      })
    },
  );
  let folder = home.join("mods").join(MOD_NAME);
  let path = folder.join(STATE_FILE);
  let text = state.to_string();
  if std::fs::read_to_string(&path).is_ok_and(|current| current == text) {
    return Ok(());
  }
  write_atomically(&folder, &path, &text)
}

fn write_atomically(folder: &Path, path: &Path, text: &str) -> std::io::Result<()> {
  // Hidden while written (".tmp…"), so the app never loads a half-written file.
  let mut file = tempfile::NamedTempFile::new_in(folder)?;
  file.write_all(text.as_bytes())?;
  file.persist(path).map_err(|error| error.error)?;
  Ok(())
}

/// Every overlay id in `status`, for tests and logs.
pub fn overlay_ids(status: &Value) -> HashSet<String> {
  overlays(status).into_iter().filter_map(|entry| entry.id).collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn agent(project: &str) -> Mention {
    Mention {
      address: format!("t-{project}"),
      project: project.to_owned(),
      title: String::new(),
      state: "done".to_owned(),
      label: format!("the agent in {project}"),
      active_ms: None,
    }
  }

  const BRIEF: &str = "Você tem quatro agentes. No projeto homeserver, a automação terminou. No xvan, os testes \
                       passaram. Em tmp, nada mudou. E o noberro ainda está trabalhando.";

  fn titled(project: &str, title: &str, state: &str) -> Mention {
    Mention {
      address: format!("t-{title}"),
      title: title.to_owned(),
      state: state.to_owned(),
      ..agent(project)
    }
  }

  /// How many characters of `text` come before `word`.
  fn at(text: &str, word: &str) -> usize {
    text
      .find(word)
      .and_then(|bytes| text.get(..bytes))
      .unwrap()
      .chars()
      .count()
  }

  const fn by_project(agent: usize) -> Reach {
    Reach { agent, project: true }
  }

  const fn by_title(agent: usize) -> Reach {
    Reach { agent, project: false }
  }

  #[test]
  fn the_voice_reaches_each_agent_where_the_brief_names_its_project() {
    let names = Names::of(&[
      agent("homeserver: Projects"),
      agent("xvan"),
      agent("tmp"),
      agent("noberro"),
    ]);
    assert_eq!(names.reached(BRIEF, 10), None, "before the first project");
    assert_eq!(names.reached(BRIEF, at(BRIEF, "homeserver") + 1), Some(by_project(0)));
    assert_eq!(names.reached(BRIEF, at(BRIEF, "xvan") - 1), Some(by_project(0)));
    assert_eq!(names.reached(BRIEF, at(BRIEF, "xvan") + 2), Some(by_project(1)));
    assert_eq!(names.reached(BRIEF, at(BRIEF, "tmp") + 1), Some(by_project(2)));
    assert_eq!(names.reached(BRIEF, BRIEF.chars().count()), Some(by_project(3)));
  }

  #[test]
  fn the_name_said_last_counts_in_any_order_and_words_inside_others_do_not() {
    let end = BRIEF.chars().count();
    let names = Names::of(&[agent("xvan"), agent("van"), agent("tmp")]);
    assert_eq!(
      names.reached(BRIEF, end),
      Some(by_project(2)),
      "van is only inside xvan"
    );
    let later = Names::of(&[agent("tmp"), agent("xvan")]);
    assert_eq!(
      later.reached(BRIEF, at(BRIEF, "tmp") - 1),
      Some(by_project(1)),
      "xvan is said before tmp, whatever the order of the agents"
    );
    assert_eq!(later.reached(BRIEF, end), Some(by_project(0)));
  }

  #[test]
  fn agents_of_one_project_are_told_apart_by_a_word_only_their_title_has() {
    let names = Names::of(&[
      titled("homeserver: home", "Deploy home with Docker Compose", "done"),
      titled("home", "Assess migration", "done"),
      titled("home", "Implement automation dashboards on mobile", "working"),
      titled("home", "Reduce home font size and density", "working"),
      titled("home", "Build Luau scripting on mobile", "working"),
    ]);
    let text = "No home, três agentes trabalhando: o de dashboards no celular, o de reduzir fonte e densidade da \
                home, e o de scripting Luau. O deploy com Docker terminou, e o mobile segue.";
    assert_eq!(
      names.reached(text, at(text, "home") + 1),
      Some(by_project(2)),
      "a project stands for its first working agent, and its whole name beats a part of another's"
    );
    assert_eq!(names.reached(text, at(text, "dashboards") + 1), Some(by_title(2)));
    assert_eq!(
      names.reached(text, at(text, "scripting") - 1),
      Some(by_project(2)),
      "a translated title names nobody, and the project said again stands for the same agent"
    );
    assert_eq!(names.reached(text, at(text, "scripting") + 1), Some(by_title(4)));
    assert_eq!(
      names.reached(text, text.chars().count()),
      Some(by_title(4)),
      "an agent alone in its project goes by the project only, and a word two titles share names neither"
    );
  }

  #[test]
  fn overlays_are_read_by_id_whatever_their_shape() {
    let status = json!({ "overlays": ["o1", { "id": "o2", "mod": "peek" }, { "mod": "x" }] });
    assert_eq!(overlay_ids(&status), HashSet::from(["o1".to_owned(), "o2".to_owned()]));
    assert!(overlay_ids(&json!({})).is_empty());
  }

  #[test]
  fn installing_writes_only_its_own_files_and_rewrites_them_only_when_they_differ() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("mods").join(MOD_NAME);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("jsconfig.json"), "{}").unwrap();
    install_mod(home.path()).unwrap();
    let main = folder.join("main.js");
    let modified = std::fs::metadata(&main).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    install_mod(home.path()).unwrap();
    assert_eq!(
      std::fs::metadata(&main).unwrap().modified().unwrap(),
      modified,
      "unchanged files stay"
    );
    std::fs::write(&main, "old").unwrap();
    install_mod(home.path()).unwrap();
    assert_eq!(
      std::fs::read_to_string(&main).unwrap(),
      include_str!("../herdr-app-mod/main.js")
    );
    assert_eq!(
      std::fs::read_to_string(folder.join("jsconfig.json")).unwrap(),
      "{}",
      "the app's files stay"
    );
    let state: Value = serde_json::from_str(&std::fs::read_to_string(folder.join(STATE_FILE)).unwrap()).unwrap();
    assert_eq!(state["active"], false);
    let mut names: Vec<_> = std::fs::read_dir(&folder)
      .unwrap()
      .map(|entry| entry.unwrap().file_name().into_string().unwrap())
      .collect();
    names.sort();
    assert_eq!(names, [".state.json", "jsconfig.json", "main.js", "mod.json"]);
  }
}
