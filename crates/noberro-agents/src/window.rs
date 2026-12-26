//! The Herdr app window, driven through its `herdr-app` command: the one wrapper of that command, used here to start
//! agents in the window and by the voice session to peek at them.
//!
//! Every agent `start_agent` starts gets a place in the window: a new tab, created with focus so the window shows it,
//! in the space of its project (see [`Window::start`]), else in a new space. The window starts the program in the
//! person's login shell, with their `PATH`. When no window is open, [`Window::start`] opens one (`herdr-app` with no
//! arguments) and waits for it to answer.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;
use tokio::time::Instant;

/// How often a start looks again while it waits for the window to open or for the new tab's terminal.
const POLL: Duration = Duration::from_millis(200);

/// The `herdr-app` command of one Herdr app home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
  program: String,
  home: Option<PathBuf>,
}

impl Default for Window {
  /// `herdr-app` from the `PATH`, with the app's own home.
  fn default() -> Self {
    Self::new("herdr-app", None)
  }
}

/// Where and what [`Window::start`] starts.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
  /// The folder it works in, absolute.
  pub folder: &'a str,
  /// The terminals herdr-core lists on this computer, with the folders they work in: they tie spaces to the
  /// folders their agents work in.
  pub workers: &'a [Worker],
  /// The new tab's name.
  pub tab: &'a str,
  /// The program and its arguments.
  pub argv: &'a [String],
  /// Its first message.
  pub task: Option<&'a str>,
}

/// A terminal herdr-core lists on this computer, for finding the space whose agents work in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worker {
  /// Its herdr-core address, such as `t7`.
  pub terminal: String,
  /// The folder its program works in.
  pub folder: String,
  /// When it was last active (its status changed or it started), in milliseconds since the Unix epoch.
  pub active_ms: u64,
}

/// What [`Window::start`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
  /// The terminal's herdr-core address, such as `t7`.
  pub terminal: String,
  /// The name of the space it is in.
  pub space: String,
}

/// Why [`Window::start`] has no agent to show, as a clause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
  /// Nothing was started.
  NotStarted(String),
  /// The window was asked to start it, and whether it did is unknown.
  Unknown(String),
}

/// Why a `herdr-app` call failed.
struct Failure {
  /// What went wrong, as a sentence.
  text: String,
  /// The command never ran, or the window answered with an error: it did nothing.
  refused: bool,
  /// There is no window to ask: the command is not installed, or it found no window open.
  absent: bool,
}

/// A space the window lists on this computer.
struct Space {
  id: String,
  name: String,
  folder: String,
  /// The herdr-core addresses of the terminals in its tabs.
  terminals: Vec<String>,
}

impl Window {
  /// `program` (the `herdr-app` command) with `home` as the app's home (`HERDR_APP_HOME`), or the app's own.
  pub fn new(program: impl Into<String>, home: Option<PathBuf>) -> Self {
    Self {
      program: program.into(),
      home,
    }
  }

  /// The `herdr-app` command.
  pub fn program(&self) -> &str {
    &self.program
  }

  /// The app's home, when one was given.
  pub fn home(&self) -> Option<&Path> {
    self.home.as_deref()
  }

  /// Runs app command `command` with `args`, waiting up to `timeout`; the error is what the window answered.
  pub async fn act(&self, command: &str, args: &Value, timeout: Duration) -> Result<Value, String> {
    self.run(&["do", command, &args.to_string()], timeout).await
  }

  /// Runs `herdr-app args…`, waiting up to `timeout`: its JSON output (null when it printed none). The error is a
  /// sentence: the command is missing, took too long, failed, or answered with an `error`.
  pub async fn run(&self, args: &[&str], timeout: Duration) -> Result<Value, String> {
    self.request(args, timeout).await.map_err(|failure| failure.text)
  }

  /// The current window status. A missing app or closed window is `Ok(None)`, not a read timeout.
  pub async fn status(&self, timeout: Duration) -> Result<Option<Value>, String> {
    match self.request(&["status"], timeout).await {
      Ok(status) => Ok(Some(status)),
      Err(failure) if failure.absent => {
        tracing::debug!(program = %self.program, error = %failure.text, "herdr-app call failed");
        Ok(None)
      }
      Err(failure) => Err(failure.text),
    }
  }

  async fn request(&self, args: &[&str], timeout: Duration) -> Result<Value, Failure> {
    let failure = |refused: bool, text: String| Failure {
      text,
      refused,
      absent: false,
    };
    let mut command = self.command();
    command.args(args).stdout(Stdio::piped()).kill_on_drop(true);
    let what = args.get(..2).unwrap_or(args).join(" ");
    let output = match tokio::time::timeout(timeout, command.output()).await {
      Ok(Ok(output)) => output,
      Ok(Err(error)) => {
        return Err(Failure {
          text: format!("{} is not available: {error}", self.program),
          refused: true,
          absent: error.kind() == ErrorKind::NotFound,
        });
      }
      Err(_) => {
        return Err(failure(
          false,
          format!("the Herdr window took too long to answer `{what}`"),
        ));
      }
    };
    let reply: Option<Value> = serde_json::from_slice(&output.stdout).ok();
    if let Some(error) = reply.as_ref().and_then(|reply| reply.get("error")) {
      let error = error.as_str().map_or_else(|| error.to_string(), str::to_owned);
      return Err(failure(true, format!("the Herdr window refused `{what}`: {error}")));
    }
    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr);
      return Err(Failure {
        text: format!("`{what}` failed: {}", stderr.trim()),
        refused: false,
        absent: no_window(&stderr),
      });
    }
    Ok(reply.unwrap_or(Value::Null))
  }

  /// The spaces the open window has on this computer, as `(name, folder)`; empty when no window answers within
  /// `timeout`. Never opens a window.
  pub async fn space_folders(&self, timeout: Duration) -> Vec<(String, String)> {
    let Ok(listing) = self.run(&["ls"], timeout).await else {
      return Vec::new();
    };
    spaces(&listing)
      .into_iter()
      .filter(|space| !space.folder.is_empty())
      .map(|space| (space.name, space.folder))
      .collect()
  }

  /// Starts `place.argv` in a new tab of the window and shows it, opening the window first when none is open. Each
  /// wait (the window opening, each call, the terminal appearing) is bounded by `bound`. The error tells a start that
  /// did not happen from one that may have.
  pub async fn start(&self, place: &Place<'_>, bound: Duration) -> Result<Placed, StartError> {
    self.open(bound).await.map_err(StartError::NotStarted)?;
    let spaces = spaces(&self.run(&["ls"], bound).await.map_err(StartError::NotStarted)?);
    let folder = place.folder;
    let (command, place_args, space) = space_for(&spaces, place.workers, folder).await.map_or_else(
      || {
        (
          "space.new",
          json!({ "name": base_name(folder), "folder": folder, "tab": place.tab }),
          base_name(folder).to_owned(),
        )
      },
      |space| {
        (
          "tab.new",
          json!({ "space": space.id, "name": place.tab, "folder": folder }),
          space.name.clone(),
        )
      },
    );
    let mut args = json!({ "argv": place.argv, "task": place.task, "focus": true });
    if let (Some(args), Value::Object(place_args)) = (args.as_object_mut(), place_args) {
      args.extend(place_args);
    }
    let reply = self
      .request(&["do", command, &args.to_string()], bound)
      .await
      .map_err(|failure| {
        if failure.refused {
          StartError::NotStarted(failure.text)
        } else {
          StartError::Unknown(failure.text)
        }
      })?;
    let text = |key: &str| reply.get(key).and_then(Value::as_str).map(str::to_owned);
    let tab = text("tab");
    let mut terminal = text("terminal");
    if terminal.is_none() {
      let deadline = Instant::now() + bound;
      loop {
        if let Ok(listing) = self.run(&["ls"], bound).await {
          terminal = tab.as_deref().and_then(|tab| tab_terminal(&listing, tab));
        }
        if terminal.is_some() || Instant::now() >= deadline {
          break;
        }
        tokio::time::sleep(POLL).await;
      }
    }
    let terminal = terminal.ok_or_else(|| {
      StartError::Unknown(format!(
        "the Herdr window made a tab for it, but no terminal appeared in that tab within {}s",
        bound.as_secs_f64()
      ))
    })?;
    Ok(Placed { terminal, space })
  }

  /// Opens the window when none answers, and waits up to `bound` for it to answer.
  async fn open(&self, bound: Duration) -> Result<(), String> {
    if self.run(&["status"], bound).await.is_ok() {
      return Ok(());
    }
    // Not killed on drop: the window is the person's and outlives this call and this process.
    let mut child = self
      .command()
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .spawn()
      .map_err(|error| format!("{} is not available: {error}", self.program))?;
    let deadline = Instant::now() + bound;
    loop {
      tokio::time::sleep(POLL).await;
      if self.run(&["status"], bound).await.is_ok() {
        return Ok(());
      }
      if let Ok(Some(status)) = child.try_wait()
        && !status.success()
      {
        return Err(format!("{} could not open the Herdr window ({status})", self.program));
      }
      if Instant::now() >= deadline {
        return Err(format!("the Herdr window did not open within {}s", bound.as_secs_f64()));
      }
    }
  }

  /// `herdr-app` with the home set and no input.
  fn command(&self) -> Command {
    let mut command = Command::new(&self.program);
    command.stdin(Stdio::null()).stderr(Stdio::piped());
    if let Some(home) = &self.home {
      command.env("HERDR_APP_HOME", home);
    }
    command
  }
}

/// Whether `stderr` is what `herdr-app` prints when no window is open: `no Herdr window at <socket>: <I/O error>`, with
/// no such socket or nobody listening on it. Any other I/O error leaves open whether a window is there.
fn no_window(stderr: &str) -> bool {
  stderr
    .lines()
    .filter_map(|line| line.split_once("no Herdr window at "))
    .filter_map(|(_, detail)| {
      let (_, code) = detail.trim_end().strip_suffix(')')?.rsplit_once("(os error ")?;
      code.parse().ok()
    })
    .any(|code| {
      matches!(
        io::Error::from_raw_os_error(code).kind(),
        ErrorKind::NotFound | ErrorKind::ConnectionRefused
      )
    })
}

/// The spaces of `listing` (the window's `ls`) on this computer.
fn spaces(listing: &Value) -> Vec<Space> {
  listing
    .get("spaces")
    .and_then(Value::as_array)
    .into_iter()
    .flatten()
    .filter(|space| space.get("machine").is_none_or(Value::is_null))
    .filter_map(|space| {
      let text = |key: &str| space.get(key).and_then(Value::as_str).map(str::to_owned);
      Some(Space {
        id: text("id")?,
        name: text("name").unwrap_or_default(),
        folder: text("folder").unwrap_or_default(),
        terminals: space
          .get("tabs")
          .and_then(Value::as_array)
          .into_iter()
          .flatten()
          .filter_map(|tab| tab.get("terminals")?.as_array())
          .flatten()
          .filter_map(|terminal| terminal.get("terminal")?.as_str().map(str::to_owned))
          .collect(),
      })
    })
    .collect()
}

/// The space a new agent in `folder` joins, comparing real paths; `None`: a new space. In order, the first that
/// matches: the space on `folder`; a space where one of `workers` works in `folder`; the same two for the root of
/// `folder`'s repository and then, for a linked worktree, for its main checkout's root. A space on any other ancestor
/// of `folder` never matches. Several spaces whose workers match: the one with the worker active last, the first
/// listed on a tie.
async fn space_for<'a>(spaces: &'a [Space], workers: &[Worker], folder: &str) -> Option<&'a Space> {
  let wanted = real_path(folder).await;
  let mut space_folders = Vec::with_capacity(spaces.len());
  for space in spaces {
    space_folders.push(if space.folder.is_empty() {
      None
    } else {
      Some(real_path(&space.folder).await)
    });
  }
  let mut worker_folders = Vec::with_capacity(workers.len());
  for worker in workers {
    worker_folders.push(real_path(&worker.folder).await);
  }
  let mut roots = repository_roots(&wanted).await;
  roots.retain(|root| *root != wanted);
  roots.insert(0, wanted);
  for root in &roots {
    if let Some(at) = space_folders.iter().position(|folder| folder.as_ref() == Some(root)) {
      return spaces.get(at);
    }
    let mut best: Option<(&Space, u64)> = None;
    for space in spaces {
      let active = workers
        .iter()
        .zip(&worker_folders)
        .filter(|(worker, folder)| *folder == root && space.terminals.contains(&worker.terminal))
        .map(|(worker, _)| worker.active_ms)
        .max();
      if let Some(active) = active
        && best.is_none_or(|(_, best)| active > best)
      {
        best = Some((space, active));
      }
    }
    if let Some((space, _)) = best {
      return Some(space);
    }
  }
  None
}

/// The root of the repository `folder` (a real path) is in, the nearest folder up to it with a `.git` entry, and for
/// a linked worktree also its main checkout's root. Empty outside a repository; the home folder and the folders
/// above it are never a root, so a repository on the home folder does not hold every project.
async fn repository_roots(folder: &Path) -> Vec<PathBuf> {
  let home = match std::env::home_dir() {
    Some(home) => Some(real_path(home).await),
    None => None,
  };
  for dir in folder.ancestors() {
    if home.as_deref() == Some(dir) {
      break;
    }
    let dot_git = dir.join(".git");
    let Ok(metadata) = tokio::fs::metadata(&dot_git).await else {
      continue;
    };
    let mut roots = vec![dir.to_path_buf()];
    if metadata.is_file()
      && let Ok(text) = tokio::fs::read_to_string(&dot_git).await
      && let Some(main) = main_checkout(dir, &text).await
    {
      roots.push(main);
    }
    return roots;
  }
  Vec::new()
}

/// The main checkout's root of the linked worktree at `dir`, whose `.git` file `dot_git` says
/// `gitdir: <main>/.git/worktrees/<name>`; `None` for any other `.git` file (a submodule's).
async fn main_checkout(dir: &Path, dot_git: &str) -> Option<PathBuf> {
  let gitdir = dot_git.lines().find_map(|line| line.strip_prefix("gitdir:"))?.trim();
  let gitdir = real_path(dir.join(gitdir)).await;
  let worktrees = gitdir.parent()?;
  let main_git = worktrees.parent()?;
  if worktrees.file_name()? != "worktrees" || main_git.file_name()? != ".git" {
    return None;
  }
  main_git.parent().map(Path::to_path_buf)
}

/// `path` with links and `..` resolved, or as given when it cannot be.
async fn real_path(path: impl AsRef<Path>) -> PathBuf {
  let path = path.as_ref();
  tokio::fs::canonicalize(path)
    .await
    .unwrap_or_else(|_| path.to_path_buf())
}

/// The first terminal of tab `tab` in `listing`.
fn tab_terminal(listing: &Value, tab: &str) -> Option<String> {
  listing
    .get("spaces")?
    .as_array()?
    .iter()
    .filter_map(|space| space.get("tabs")?.as_array())
    .flatten()
    .find(|candidate| candidate.get("id").and_then(Value::as_str) == Some(tab))?
    .get("terminals")?
    .as_array()?
    .first()?
    .get("terminal")?
    .as_str()
    .map(str::to_owned)
}

/// The last part of `folder`, for a new space's name.
fn base_name(folder: &str) -> &str {
  let trimmed = folder.trim_end_matches(['/', '\\']);
  trimmed
    .rsplit(['/', '\\'])
    .next()
    .filter(|name| !name.is_empty())
    .unwrap_or(trimmed)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn listings_give_local_spaces_names_and_tab_terminals() {
    let listing = json!({"spaces": [
      {"id": "s1", "name": "api", "folder": "/src/api", "machine": null,
        "tabs": [{"id": "b1", "terminals": [{"terminal": "t7"}]}, {"id": "b2", "terminals": []}]},
      {"id": "s2", "name": "vps", "folder": "/srv", "machine": "vps", "tabs": []},
    ]});
    let local: Vec<String> = spaces(&listing).into_iter().map(|space| space.id).collect();
    assert_eq!(
      local,
      ["s1"],
      "spaces on other machines are never a local folder's place"
    );
    assert_eq!(tab_terminal(&listing, "b1").as_deref(), Some("t7"));
    assert_eq!(tab_terminal(&listing, "b2"), None);
  }

  #[test]
  fn a_new_space_is_named_after_the_folders_last_part() {
    assert_eq!(base_name("/home/x/projects/api/"), "api");
    assert_eq!(base_name("/"), "");
    assert_eq!(base_name("api"), "api");
  }
}
