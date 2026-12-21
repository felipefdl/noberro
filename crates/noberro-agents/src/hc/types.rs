//! Typed params and results for the herdr-core methods Noberro uses. Results keep only the fields it reads;
//! herdr-core may add fields at any time and they are ignored.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub(super) struct TerminalParams<'a> {
  pub terminal: &'a str,
}

#[derive(Serialize)]
pub(super) struct KeysParams<'a> {
  pub terminal: &'a str,
  pub keys: &'a [&'a str],
}

/// A key press is acknowledged before its effect on the turn is known.
#[derive(Deserialize)]
pub(super) struct KeysResult {}

#[derive(Serialize)]
pub(super) struct ListParams {
  pub all: bool,
}

#[derive(Serialize)]
pub(super) struct ReadParams<'a> {
  pub terminal: &'a str,
  pub lines: u32,
}

#[derive(Serialize)]
pub(super) struct PutParams<'a> {
  pub terminal: &'a str,
  pub name: &'a str,
  pub data: String,
}

/// Where a file put beside a terminal landed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PutResult {
  /// The file, as the terminal's machine sees it.
  pub path: String,
  /// Its size.
  pub bytes: u64,
}

#[derive(Serialize)]
pub(super) struct SendParams<'a> {
  pub terminal: &'a str,
  pub text: &'a str,
  pub wait: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub timeout: Option<f64>,
}

#[derive(Serialize)]
pub(super) struct WaitParams<'a> {
  pub terminal: &'a str,
  pub timeout: f64,
}

#[derive(Serialize)]
pub(super) struct NoParams {}

/// One terminal, live or finished.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Terminal {
  /// Address such as `t7`, or `machine/t7` on another machine.
  pub address: String,
  /// Name, when it was given one.
  #[serde(default)]
  pub name: Option<String>,
  /// The program and arguments it was started with.
  #[serde(default)]
  pub argv: Vec<String>,
  /// The folder it was started in.
  #[serde(default)]
  pub cwd: String,
  /// `live` or `finished`.
  pub state: String,
  /// Screen width in columns, or zero when the terminal listing omitted it.
  #[serde(default)]
  pub cols: u16,
  /// Screen height in rows, or zero when the terminal listing omitted it.
  #[serde(default)]
  pub rows: u16,
  /// The status its program last reported; absent for programs that report none.
  #[serde(default)]
  pub status: Option<StatusReport>,
  /// When the status last changed, in milliseconds since the Unix epoch.
  #[serde(default)]
  pub status_ms: Option<u64>,
  /// The title its program set.
  #[serde(default)]
  pub title: String,
  /// When it started, in milliseconds since the Unix epoch.
  #[serde(default)]
  pub created_ms: u64,
  /// The agent turn, which advances with each turn its program reports.
  #[serde(default)]
  pub turn: u64,
  /// Free-form labels; `where` is a human label for its place, such as `Projects / tiny-kiln`.
  #[serde(default)]
  pub labels: BTreeMap<String, String>,
  /// The terminal that started it, when one did.
  #[serde(default)]
  pub parent: Option<String>,
  /// When it finished, in milliseconds since the Unix epoch.
  #[serde(default)]
  pub finished_ms: Option<u64>,
  /// Exit code once finished, when it exited with one.
  #[serde(default)]
  pub exit_code: Option<i32>,
  /// The program in the foreground now.
  #[serde(default)]
  pub foreground: Option<Foreground>,
  /// The template it was started from.
  #[serde(default)]
  pub template: Option<String>,
}

/// The status a program reports about itself. herdr-core sends `{app, state}`, or only the state word in a lean
/// listing; both are accepted.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "StatusWire")]
pub struct StatusReport {
  /// `idle`, `working`, `done`, `blocked`, or `error`.
  pub state: String,
  /// The program that reported it, such as `claude`.
  pub app: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StatusWire {
  Word(String),
  Report {
    state: String,
    #[serde(default)]
    app: Option<String>,
  },
}

impl From<StatusWire> for StatusReport {
  fn from(wire: StatusWire) -> Self {
    match wire {
      StatusWire::Word(state) => Self { state, app: None },
      StatusWire::Report { state, app } => Self { state, app },
    }
  }
}

/// The program in a terminal's foreground.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Foreground {
  /// Its process name.
  pub name: String,
  /// Its current folder.
  pub cwd: String,
  /// Its arguments.
  #[serde(default)]
  pub argv: Vec<String>,
}

/// Live terminals and the other machines this core reaches.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Listing {
  /// The terminals, this machine's and connected machines'.
  pub terminals: Vec<Terminal>,
  /// The other machines.
  #[serde(default)]
  pub machines: Vec<MachineView>,
}

/// Another machine as this core sees it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MachineView {
  /// Its name here, the prefix of its terminals' addresses.
  pub name: String,
  /// `connected`, `unreachable`, `needs_login`, and so on.
  pub state: String,
}

/// A template: a ready-made agent role.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TemplateInfo {
  /// Name to pass as the program.
  pub name: String,
  /// What it is for.
  pub description: String,
  /// The command it starts.
  pub command: String,
  /// Set when the template file cannot be used.
  #[serde(default)]
  pub error: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct TemplatesResult {
  pub templates: Vec<TemplateInfo>,
}

/// A terminal's screen and history as text.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReadResult {
  /// The text.
  pub text: String,
  /// False when history was asked for but only the screen came back.
  pub complete: bool,
  /// Why it is incomplete, such as the program's status.
  #[serde(default)]
  pub why: Option<String>,
}

/// What a send did.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SendResult {
  /// The turn number when it was typed.
  pub turn: u64,
  /// Whether the program started working on it, when that was observed.
  #[serde(default)]
  pub started: Option<bool>,
  /// The status word after typing.
  #[serde(default)]
  pub status: Option<String>,
  /// The wait that followed, when one was asked for.
  #[serde(default)]
  pub wait: Option<WaitResult>,
}

/// How a wait ended.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WaitResult {
  /// The terminal waited on.
  pub terminal: String,
  /// True when it stopped working or exited; false on a timeout or a message to the caller.
  pub ended: bool,
  /// Why the wait returned, such as `status`, `exit`, `timeout`, or `message`.
  pub reason: String,
  /// The status word when it returned.
  #[serde(default)]
  pub status: Option<String>,
  /// Exit code, when it exited with one.
  #[serde(default)]
  pub exit_code: Option<i32>,
}

/// What an interrupt observed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InterruptResult {
  /// The key pressed: `esc` or `ctrl+c`.
  pub key: String,
  /// What followed, such as `stopped`, `exited`, or `no_effect`.
  pub outcome: String,
}

/// herdr-core's identity and counts.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServerStatus {
  /// herdr-core's version.
  pub version: String,
  /// Live terminals.
  pub live: u64,
  /// This core's identity.
  pub core: CoreInfo,
}

/// A core's identity.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CoreInfo {
  /// Permanent random id, reset only when its state is wiped.
  pub id: String,
  /// Display name, the hostname by default.
  pub name: String,
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn terminal_parses_a_real_listing_and_ignores_unknown_fields() {
    let terminal: Terminal = serde_json::from_value(serde_json::json!({
      "address": "t17k", "argv": ["/bin/zsh", "-l"], "cols": 200, "created_ms": 1, "cwd": "/a",
      "foreground": {"argv": ["omp"], "cwd": "/b", "name": "omp", "pid": 20773},
      "labels": {"where": "x"}, "name": null, "rows": 120, "screen": "exact", "state": "live",
      "status": {"app": "omp", "state": "done"}, "status_ms": 5, "title": "π > work", "turn": 5
    }))
    .unwrap();
    assert_eq!(terminal.status.unwrap().state, "done");
    assert_eq!(terminal.foreground.unwrap().cwd, "/b");
    assert_eq!(terminal.status_ms, Some(5));
    assert_eq!(terminal.name, None);
  }
}
