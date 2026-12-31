//! A stand-in for `hc connect` for tests: line-delimited JSON-RPC 2.0 on stdin and stdout, canned answers.
//!
//! `fake-hc connect [--spawn-log <file>] [--call-log <file>] [--fail]`. `--spawn-log` appends one line per start, so
//! tests can count children; `--call-log` appends each request as `{"method", "params"}` (a `data` field shortened to
//! its length), so tests can check what was asked and in what order; `--fail` writes an hc-style error to stderr and
//! exits at once. Test-only methods: `fake.pid` answers
//! this process's id, `fake.exit` exits without answering, and `fake.noise` writes unrelated lines before its answer.
//!
//! Terminals `quiet`, `settling`, and `busy` report no status and draw a padded full-screen program: `quiet` never
//! changes, `settling` changes for its first three reads in this process and then stays, `busy` changes on every
//! read.

use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

/// Screen reads of the terminals whose screens change, in this process.
static READS: AtomicU32 = AtomicU32::new(0);

fn main() -> io::Result<()> {
  let args: Vec<String> = std::env::args().skip(1).collect();
  if args.first().map(String::as_str) != Some("connect") {
    std::process::exit(2);
  }
  let option = |flag: &str| args.iter().position(|arg| arg == flag).and_then(|at| args.get(at + 1));
  if let Some(path) = option("--spawn-log") {
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(log, "{}", std::process::id())?;
  }
  if args.iter().any(|arg| arg == "--fail") {
    writeln!(
      io::stderr(),
      r#"{{"error":{{"kind":"unavailable","message":"the core is not running","hint":""}}}}"#
    )?;
    std::process::exit(1);
  }
  let scenario_path = option("--scenario");
  let call_log = option("--call-log");
  let stdin = io::stdin();
  let mut stdout = io::stdout().lock();
  let mut keys_sent = 0;
  for line in stdin.lock().lines() {
    let request: Value = serde_json::from_str(&line?).unwrap_or(Value::Null);
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    if let Some(path) = call_log {
      let mut logged = params.clone();
      if let Some(data) = logged.get_mut("data") {
        *data = json!(data.as_str().map_or(0, str::len));
      }
      let mut log = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
      // One write per line: children started side by side append to the same log.
      log.write_all(format!("{}\n", json!({"method": method, "params": logged})).as_bytes())?;
    }
    if method == "fake.exit" {
      writeln!(io::stderr(), "fake hc exits on request")?;
      std::process::exit(3);
    }
    if method == "fake.noise" {
      writeln!(stdout, r#"{{"jsonrpc":"2.0","method":"event","params":{{}}}}"#)?;
      writeln!(stdout, r#"{{"jsonrpc":"2.0","id":999999,"result":{{}}}}"#)?;
      writeln!(stdout, "not json")?;
    }
    let scenario: Option<Value> = scenario_path
      .and_then(|path| std::fs::read(path).ok())
      .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    if method == "terminal.send"
      && scenario
        .as_ref()
        .is_some_and(|scenario| scenario.get("send_exits").is_some())
    {
      writeln!(io::stderr(), "fake hc exits on send")?;
      std::process::exit(3);
    }
    let answered = match &scenario {
      Some(scenario) if method == "terminal.interrupt" && scenario.get("interrupt").is_some() => {
        Ok(json!({"key": "esc", "outcome": scenario.get("interrupt")}))
      }
      Some(scenario) if method == "terminal.wait" && scenario.get("wait").is_some() => {
        Ok(scenario.get("wait").cloned().unwrap_or_default())
      }
      Some(scenario) if method == "terminal.keys" && scenario.get("keys_error").is_some() => {
        Err((-32000, "unavailable", "could not press keys".to_owned()))
      }
      Some(scenario) if method == "terminal.send" && scenario.get("send").is_some() => {
        Ok(scenario.get("send").cloned().unwrap_or_default())
      }
      Some(scenario) if method == "terminal.kill" && scenario.get("kill").is_some() => {
        Ok(scenario.get("kill").cloned().unwrap_or_default())
      }
      Some(_) if method == "terminal.keys" => {
        keys_sent += 1;
        answer(method, &params)
      }
      Some(scenario) if matches!(method, "terminal.list" | "terminal.get" | "terminal.read") => {
        scenario_answer(scenario, method, &params, keys_sent)
      }
      _ => answer(method, &params),
    };
    if let (Some(path), Ok(result)) = (call_log, &answered)
      && result.get("how").and_then(Value::as_str) == Some("stitched")
    {
      // What a test checks for: a read that moved the person's window.
      let mut log = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
      log.write_all(format!("{}\n", json!({"method": "fake.scrolled", "params": params})).as_bytes())?;
    }
    let reply = match answered {
      Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
      Err((code, kind, message)) => {
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message, "data": {"kind": kind}}})
      }
    };
    writeln!(stdout, "{reply}")?;
    stdout.flush()?;
  }
  Ok(())
}

/// `--scenario <file>`: terminals, screens, and machines from a JSON file read for every request, so a test can
/// change them between calls. With `"lean": true`, `terminal.list` leaves out what a lean core leaves out (labels,
/// title, `status_ms`, turn) and gives status as a bare word; `terminal.get` always has everything. A terminal listed
/// in `"unreadable"` answers `terminal.read` with an error. `"interrupt"` sets the outcome of `terminal.interrupt`.
/// `"wait"` supplies the `terminal.wait` result. `"keys_error"` makes `terminal.keys` fail.
/// `"screens_after_keys"` lists replacement screen maps, one for each successful `terminal.keys` call. `"send"` and
/// `"kill"` supply those results; `"send_exits"` ends this process on `terminal.send` without an answer.
/// `"history"` maps an address to the text above its screen, which a `terminal.read` with `lines` returns from
/// scrollback (`how: "history"`). An address also listed in `"full_screen"` is a full-screen program: while its
/// status is `working`, `blocked` or `error` such a read gets the screen alone, and otherwise it is scrolled
/// (`how: "stitched"`), which the call log records as `fake.scrolled`.
fn scenario_answer(scenario: &Value, method: &str, params: &Value, keys_sent: usize) -> Answer {
  let terminals = scenario
    .get("terminals")
    .and_then(Value::as_array)
    .cloned()
    .unwrap_or_default();
  let wanted = params.get("terminal").and_then(Value::as_str).unwrap_or_default();
  let find = || {
    terminals
      .iter()
      .find(|terminal| terminal.get("address").and_then(Value::as_str) == Some(wanted))
      .cloned()
      .ok_or_else(|| (-32000, "not_found", format!("no terminal \"{wanted}\"")))
  };
  match method {
    "terminal.get" => find(),
    "terminal.read" => {
      find()?;
      if scenario
        .get("unreadable")
        .and_then(Value::as_array)
        .is_some_and(|unreadable| unreadable.iter().any(|address| address.as_str() == Some(wanted)))
      {
        return Err((-32000, "unavailable", format!("cannot read \"{wanted}\"")));
      }
      let text = scenario
        .get("screens_after_keys")
        .and_then(|screens| screens.get(keys_sent.checked_sub(1)?))
        .or_else(|| scenario.get("screens"))
        .and_then(|screens| screens.get(wanted))
        .cloned()
        .unwrap_or_else(|| json!(""));
      let listed = |key: &str| {
        scenario
          .get(key)
          .and_then(Value::as_array)
          .is_some_and(|addresses| addresses.iter().any(|address| address.as_str() == Some(wanted)))
      };
      let above = scenario
        .get("history")
        .and_then(|history| history.get(wanted))
        .and_then(Value::as_str)
        .filter(|_| params.get("lines").and_then(Value::as_u64).unwrap_or(0) > 0);
      let busy = matches!(
        find()?.pointer("/status/state").and_then(Value::as_str),
        Some("working" | "blocked" | "error")
      );
      let whole = |above: &str| format!("{above}\n{}", text.as_str().unwrap_or_default());
      Ok(match above {
        Some(_) if listed("full_screen") && busy => {
          json!({"text": text, "complete": false, "why": "working", "how": "screen"})
        }
        Some(above) if listed("full_screen") => json!({"text": whole(above), "complete": true, "how": "stitched"}),
        Some(above) => json!({"text": whole(above), "complete": true, "how": "history"}),
        None => json!({"text": text, "complete": true, "how": "screen"}),
      })
    }
    _ => {
      let lean = scenario.get("lean").and_then(Value::as_bool).unwrap_or(false);
      let all = params.get("all").and_then(Value::as_bool).unwrap_or(false);
      let listed: Vec<Value> = terminals
        .into_iter()
        .filter(|terminal| all || terminal["state"] != "finished")
        .map(|mut terminal| {
          if lean && let Some(fields) = terminal.as_object_mut() {
            for field in ["labels", "title", "status_ms", "turn"] {
              fields.remove(field);
            }
            let word = fields
              .get("status")
              .and_then(|status| status.get("state"))
              .cloned()
              .unwrap_or(Value::Null);
            fields.insert("status".into(), word);
          }
          terminal
        })
        .collect();
      let machines = scenario.get("machines").cloned().unwrap_or_else(|| json!([]));
      Ok(json!({"terminals": listed, "machines": machines, "hidden_finished": 0}))
    }
  }
}

type Answer = Result<Value, (i64, &'static str, String)>;

fn answer(method: &str, params: &Value) -> Answer {
  let terminal = params.get("terminal").and_then(Value::as_str).unwrap_or_default();
  if terminal == "missing" {
    return Err((-32000, "not_found", "no terminal \"missing\"".to_owned()));
  }
  match method {
    "fake.pid" | "fake.noise" => Ok(json!({"pid": std::process::id()})),
    "server.status" => Ok(json!({"version": "0.0.0-fake", "live": 2, "finished": 1, "pid": 1,
      "core": {"id": "fakecore", "name": "fake"}})),
    "terminal.list" => Ok(list(params)),
    "templates.list" => Ok(json!({"templates": [
      {"name": "reviewer", "description": "Reviews code", "command": "claude"}
    ]})),
    "terminal.get" | "terminal.kill" => Ok(terminal_json(terminal, method == "terminal.kill")),
    "terminal.send" => send(terminal, params),
    "terminal.read" => Ok(json!({"text": screen(terminal), "complete": true, "how": "history"})),
    "terminal.wait" => {
      let seconds = params
        .get("timeout")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 30.0);
      std::thread::sleep(Duration::from_secs_f64(seconds));
      Ok(
        json!({"terminal": terminal, "ended": false, "reason": "timeout", "status": "working", "turn": 1,
        "children": []}),
      )
    }
    "terminal.interrupt" => Ok(json!({"key": "esc", "outcome": "stopped"})),
    "terminal.keys" => Ok(json!({"turn": 1})),
    "terminal.put" => {
      let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
      let data = params.get("data").and_then(Value::as_str).unwrap_or_default();
      Ok(json!({"path": format!("/tmp/hc-put/{terminal}/{name}"), "bytes": data.len() / 4 * 3}))
    }
    _ => Err((-32601, "unknown_method", format!("unknown method \"{method}\""))),
  }
}

/// A terminal's screen as hc returns it: 200 columns wide, padded with blank rows for the silent ones.
fn screen(terminal: &str) -> String {
  let body = match terminal {
    "quiet" => "│ idle │".to_owned(),
    "settling" => match READS.fetch_add(1, Ordering::Relaxed) {
      read @ 0..3 => format!("│ working {read} │"),
      _ => "│ Updated hello.py and ran it. │\n│ > _ │".to_owned(),
    },
    "busy" => format!("│ tick {} │", READS.fetch_add(1, Ordering::Relaxed)),
    _ => return format!("screen of {terminal}\n> ok"),
  };
  let rule = format!("╭{}╮", "─".repeat(40));
  let mut lines = vec![rule];
  lines.extend(body.lines().map(str::to_owned));
  lines.extend(std::iter::repeat_n(String::new(), 30));
  lines
    .iter()
    .map(|line| format!("{line:<200}"))
    .collect::<Vec<_>>()
    .join("\n")
}

fn list(params: &Value) -> Value {
  let terminals = if params.get("all").and_then(Value::as_bool).unwrap_or(false) {
    vec![
      terminal_json("t1", false),
      terminal_json("t2", false),
      terminal_json("t3", true),
    ]
  } else {
    vec![terminal_json("t1", false), terminal_json("t2", false)]
  };
  json!({"terminals": terminals, "machines": [], "hidden_finished": 0})
}

fn terminal_json(address: &str, finished: bool) -> Value {
  let silent = matches!(address, "quiet" | "settling" | "busy");
  json!({
    "address": address, "argv": ["claude"], "cwd": "/work", "created_ms": 1_000, "cols": 200, "rows": 120,
    "labels": {}, "screen": "exact", "name": format!("name-{address}"),
    "state": if finished { "finished" } else { "live" },
    "status": if silent { Value::Null } else { json!({"app": "claude", "state": "working"}) },
    "status_ms": 2_000, "title": "busy",
  })
}

fn send(terminal: &str, params: &Value) -> Answer {
  if terminal == "blocked" {
    return Err((-32000, "blocked", format!("{terminal} is blocked")));
  }
  let wait = params.get("wait").and_then(Value::as_bool).unwrap_or(false).then(
    || json!({"terminal": terminal, "ended": true, "reason": "status", "status": "done", "turn": 2, "children": []}),
  );
  Ok(json!({"turn": 1, "started": true, "status": "working", "wait": wait}))
}
