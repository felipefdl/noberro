//! A stand-in for the Herdr app's `herdr-app` command for tests: no window, a state file instead.
//!
//! Everything lives in `$HERDR_APP_HOME`: `state.json` is read and written by every call, and each call is appended
//! to `calls.jsonl` as `{"args": [...]}` (with `do`, also `"do"` and its JSON `"with"`), so tests can check what was
//! asked and in what order. State fields, all optional:
//!
//! - `open` (false): a window answers `status`, `ls`, and `do`. Closed, they fail as the real command does.
//! - `can_open` (true): `herdr-app` with no arguments opens the window; false: it fails.
//! - `spaces` ([]): what `ls` lists, `{id, name, folder, machine, tabs: [{id, name, terminals: [{terminal}]}]}`.
//! - `shown`: the id of the space the window shows, where `tab.new` without `space` goes.
//! - `terminal` ("t9"): the address the next started terminal gets; null: the tab gets none.
//! - `reply_terminal` (true): `tab.new` and `space.new` name the terminal in their reply; false: only `ls` has it.
//! - `do_breaks` (false): `do` fails without an answer, so the caller cannot know what it did.

#![allow(
  clippy::indexing_slicing,
  reason = "test support: JSON objects built and read here always have the keys asked for"
)]

use std::io::{self, Write};
use std::path::PathBuf;

use serde_json::{Value, json};

fn main() -> io::Result<()> {
  let Some(home) = std::env::var_os("HERDR_APP_HOME").map(PathBuf::from) else {
    writeln!(io::stderr(), "fake herdr-app needs HERDR_APP_HOME")?;
    std::process::exit(2);
  };
  let args: Vec<String> = std::env::args().skip(1).collect();
  let state_path = home.join("state.json");
  let mut state: Value = std::fs::read(&state_path)
    .ok()
    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    .unwrap_or_else(|| json!({}));
  let mut call = json!({ "args": args });
  if args.first().map(String::as_str) == Some("do") {
    call["do"] = json!(args.get(1));
    call["with"] = args
      .get(2)
      .and_then(|text| serde_json::from_str(text).ok())
      .unwrap_or(Value::Null);
  }
  let mut log = std::fs::OpenOptions::new()
    .create(true)
    .append(true)
    .open(home.join("calls.jsonl"))?;
  log.write_all(format!("{call}\n").as_bytes())?;
  let open = state.get("open").and_then(Value::as_bool).unwrap_or(false);
  let reply = match args.first().map(String::as_str) {
    None => {
      if state.get("can_open").and_then(Value::as_bool) == Some(false) {
        writeln!(io::stderr(), "cannot open a window here")?;
        std::process::exit(1);
      }
      state["open"] = json!(true);
      std::fs::write(&state_path, state.to_string())?;
      return Ok(());
    }
    Some(_) if !open => json!({"error": "no Herdr window is open"}),
    Some("status") => json!({"space": state.get("shown"), "overlays": []}),
    Some("ls") => json!({"spaces": state.get("spaces").cloned().unwrap_or_else(|| json!([]))}),
    Some("do") if state.get("do_breaks").and_then(Value::as_bool) == Some(true) => {
      writeln!(io::stderr(), "lost the window")?;
      std::process::exit(1);
    }
    Some("do") => {
      let with = call["with"].clone();
      match args.get(1).map(String::as_str) {
        Some("tab.new") => tab_new(&mut state, &with),
        Some("space.new") => space_new(&mut state, &with),
        _ => json!({"ok": true}),
      }
    }
    Some(other) => json!({"error": format!("unknown command {other}")}),
  };
  std::fs::write(&state_path, state.to_string())?;
  writeln!(io::stdout(), "{reply}")?;
  if reply.get("error").is_some() {
    std::process::exit(1);
  }
  Ok(())
}

/// A new tab in `with.space` (else the shown space) holding the next terminal.
fn tab_new(state: &mut Value, with: &Value) -> Value {
  let space_id = with
    .get("space")
    .and_then(Value::as_str)
    .map(str::to_owned)
    .or_else(|| state.get("shown").and_then(Value::as_str).map(str::to_owned));
  let tab = new_tab(state, with.get("name"));
  let Some(space) = state
    .get_mut("spaces")
    .and_then(Value::as_array_mut)
    .and_then(|spaces| {
      spaces
        .iter_mut()
        .find(|space| space.get("id").and_then(Value::as_str) == space_id.as_deref())
    })
  else {
    return json!({"error": "no such space"});
  };
  if let Some(tabs) = space.get_mut("tabs").and_then(Value::as_array_mut) {
    tabs.push(tab.clone());
  }
  reply(state, space_id.as_deref(), &tab)
}

/// A new space for `with.folder` with its first tab holding the next terminal.
fn space_new(state: &mut Value, with: &Value) -> Value {
  let id = format!("s{}", next(state));
  let tab = new_tab(state, with.get("tab"));
  let space = json!({
    "id": id, "name": with.get("name").cloned().unwrap_or_else(|| json!("new")),
    "folder": with.get("folder").cloned().unwrap_or(Value::Null), "machine": null, "tabs": [tab],
  });
  if !state.get("spaces").is_some_and(Value::is_array) {
    state["spaces"] = json!([]);
  }
  if let Some(spaces) = state.get_mut("spaces").and_then(Value::as_array_mut) {
    spaces.push(space);
  }
  state["shown"] = json!(id);
  reply(state, Some(&id), &tab)
}

fn new_tab(state: &mut Value, name: Option<&Value>) -> Value {
  let id = format!("b{}", next(state));
  let terminal = state.get("terminal").cloned().unwrap_or_else(|| json!("t9"));
  let terminals = if terminal.is_null() {
    json!([])
  } else {
    json!([{"terminal": terminal}])
  };
  json!({"id": id, "name": name.cloned().unwrap_or(Value::Null), "terminals": terminals})
}

fn reply(state: &Value, space: Option<&str>, tab: &Value) -> Value {
  let mut reply = json!({"space": space, "tab": tab["id"]});
  if state.get("reply_terminal").and_then(Value::as_bool) != Some(false)
    && let Some(terminal) = tab["terminals"].get(0).and_then(|first| first.get("terminal"))
  {
    reply["terminal"] = terminal.clone();
  }
  reply
}

fn next(state: &mut Value) -> u64 {
  let next = state.get("next").and_then(Value::as_u64).unwrap_or(0) + 1;
  state["next"] = json!(next);
  next
}
