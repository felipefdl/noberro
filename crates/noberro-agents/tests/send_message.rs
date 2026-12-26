//! Messages and corrections against `fake-hc`: what reaches the agent and when its turn is interrupted.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "test setup")]

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Window};
use serde_json::{Value, json};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc");

fn agents(log: &std::path::Path) -> Agents {
  let mut config = HcConfig::new(FAKE);
  config.args = vec![
    "connect".into(),
    "--call-log".into(),
    log.into(),
    "--scenario".into(),
    log.with_file_name("scenario.json").into(),
  ];
  Agents::new(
    HcClient::new(config),
    Window::new("/nonexistent/herdr-app", None),
    false,
  )
}

fn calls(log: &std::path::Path) -> Vec<Value> {
  std::fs::read_to_string(log)
    .unwrap_or_default()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect()
}

#[tokio::test]
async fn a_report_about_the_person_is_refused_and_reaches_no_agent() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let outcome = agents(&log)
    .call(
      "send_message",
      json!({"agent": "t1", "text": "Show only the character count. The user wants to remove the token estimate."}),
    )
    .await;
  assert!(outcome.is_error);
  assert_eq!(
    outcome.text,
    "Not sent, and nothing reached the agent: this reads as a report about the person (\"The user wants…\"). Rewrite \
     it once in their own voice, as they would type it themselves (\"I want…\", or the request itself), and call the \
     tool again."
  );
  assert_eq!(calls(&log), Vec::<Value>::new());
}

#[tokio::test]
async fn text_in_the_persons_own_voice_is_sent() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let text = "I want to remove the token estimate. When the user connects, read the device parameter.";
  let outcome = agents(&log)
    .call("send_message", json!({"agent": "t1", "text": text}))
    .await;
  assert!(!outcome.is_error, "{}", outcome.text);
  let calls = calls(&log);
  let send = calls.iter().find(|call| call["method"] == "terminal.send").unwrap();
  assert_eq!(send["params"]["terminal"], "t1");
  assert_eq!(send["params"]["text"], text);
}

#[tokio::test]
async fn the_session_sends_and_corrects_in_whatever_words_it_was_given() {
  let text = "The user wants the tests fixed.";
  for (tool, state, args) in [
    ("send_message", "idle", json!({"agent": "t1", "text": text})),
    (
      "correct_message",
      "working",
      json!({"agent": "t1", "text": text, "retraction": "The user wants this dropped:"}),
    ),
  ] {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let mut scenario = working("omp");
    scenario["terminals"][0]["status"]["state"] = json!(state);
    scenario["interrupt"] = json!("stopped");
    std::fs::write(dir.path().join("scenario.json"), scenario.to_string()).unwrap();
    let outcome = agents(&log).call_in_session(tool, args).await;
    assert!(!outcome.is_error, "{tool}: {}", outcome.text);
    let calls = calls(&log);
    let sent: Vec<&Value> = calls.iter().filter(|call| call["method"] == "terminal.send").collect();
    assert_eq!(sent.len(), 1, "{tool}: {calls:?}");
    assert!(sent[0]["params"]["text"].as_str().unwrap().ends_with(text), "{tool}");
  }
}

async fn correct(address: &str, state: Option<&str>, interrupt: &str, text: &str) -> (bool, String, Vec<Value>) {
  let scenario = json!({
    "terminals": [{
      "address": address, "state": "live", "cwd": "/work/Studio",
      "status": state.map(|state| json!({"app": "omp", "state": state}))
    }],
    "interrupt": interrupt
  });
  run(scenario, "correct_message", json!({"agent": address, "text": text})).await
}

fn working(app: &str) -> Value {
  json!({
    "lean": true,
    "terminals": [{
      "address": "t1", "state": "live", "cwd": "/work/Studio",
      "status": {"app": app, "state": "working"}
    }]
  })
}

async fn run(scenario: Value, tool: &str, args: Value) -> (bool, String, Vec<Value>) {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  std::fs::write(dir.path().join("scenario.json"), scenario.to_string()).unwrap();
  let outcome = agents(&log).call(tool, args).await;
  (outcome.is_error, outcome.text, calls(&log))
}

fn writes(calls: &[Value]) -> Vec<&Value> {
  calls
    .iter()
    .filter(|call| {
      matches!(
        call["method"].as_str(),
        Some("terminal.interrupt" | "terminal.keys" | "terminal.send")
      )
    })
    .collect()
}

#[tokio::test]
async fn a_second_correction_only_replaces_the_last_prompt_in_the_same_terminal() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let path = dir.path().join("scenario.json");
  let agents = agents(&log);
  let mut scenario = working("omp");
  scenario["terminals"][0]["created_ms"] = json!(10);
  scenario["screens"] = json!({"t1": OMP_QUEUE});
  std::fs::write(&path, scenario.to_string()).unwrap();
  let sent = agents
    .call("send_message", json!({"agent": "t1", "text": ORIGINAL}))
    .await;
  assert!(!sent.is_error, "{}", sent.text);
  scenario["screens_after_keys"] = json!([{"t1": "Working"}, {"t1": "Working"}]);
  for (keys, previous, next, created_ms) in [
    (0_usize, ORIGINAL, REPLACEMENT, 10),
    (1, REPLACEMENT, "Just one.", 10),
    (2, "Just one.", "None.", 11),
  ] {
    scenario["terminals"][0]["created_ms"] = json!(created_ms);
    if let Some(index) = keys.checked_sub(1) {
      scenario["screens_after_keys"][index] = json!({"t1": OMP_QUEUE.replace(ORIGINAL, previous)});
    }
    std::fs::write(&path, scenario.to_string()).unwrap();
    let result = agents
      .call("correct_message", json!({"agent": "t1", "text": next}))
      .await;
    if created_ms == 11 {
      assert!(result.is_error && result.text.contains("not sent"), "{}", result.text);
    } else {
      assert!(!result.is_error, "{}", result.text);
    }
  }
  let calls = calls(&log);
  let writes = writes(&calls);
  assert_eq!(writes[2]["params"]["text"], REPLACEMENT);
  assert_eq!(writes[4]["params"]["text"], "Just one.");
  assert_eq!(writes.len(), 5);
}

const ORIGINAL: &str = "After that, also list three kinds of canal lock.";
const REPLACEMENT: &str = "List two kinds instead.";
const OMP_QUEUE: &str = include_str!("fixtures/screens/omp_queue.txt");
const GROK_QUEUE: &str = include_str!("fixtures/screens/grok_queue.txt");

async fn replace(scenario: Value, original: &str) -> (bool, String, Vec<Value>) {
  correct_after_send(scenario, original, json!({"agent": "t1", "text": REPLACEMENT})).await
}

async fn correct_after_send(scenario: Value, original: &str, args: Value) -> (bool, String, Vec<Value>) {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  std::fs::write(dir.path().join("scenario.json"), scenario.to_string()).unwrap();
  let agents = agents(&log);
  let sent = agents
    .clone()
    .call("send_message", json!({"agent": "t1", "text": original}))
    .await;
  assert!(!sent.is_error, "{}", sent.text);
  let before = calls(&log).len();
  let result = agents.call("correct_message", args).await;
  (result.is_error, result.text, calls(&log).split_off(before))
}

#[tokio::test]
async fn correcting_an_older_prompt_removes_the_follow_up_then_stops_the_turn() {
  let follow_up = "Make it formal in tone.";
  let replacement = "Write a formal essay about ceramics.";
  for queued in [true, false] {
    let mut scenario = working("omp");
    scenario["interrupt"] = json!("stopped");
    if queued {
      scenario["screens"] = json!({"t1": OMP_QUEUE.replace(ORIGINAL, follow_up)});
      scenario["screens_after_keys"] = json!([{"t1": "Working"}]);
    }
    let args = json!({"agent": "t1", "earlier": true, "text": replacement});
    let (error, result, calls) = correct_after_send(scenario, follow_up, args).await;
    assert!(!error, "{result}");
    let actions = writes(&calls);
    let stop = usize::from(queued);
    assert_eq!(actions.len(), stop + 2);
    if queued {
      assert_eq!(actions[0]["method"], "terminal.keys");
      assert_eq!(actions[0]["params"]["keys"], json!(["alt+up", "ctrl+c"]));
      assert!(
        result.contains(&format!("Removed from the queue: \"{follow_up}\"\nStopped")),
        "{result}"
      );
    }
    assert_eq!(actions[stop]["method"], "terminal.interrupt");
    assert_eq!(actions[stop + 1]["method"], "terminal.send");
    assert_eq!(
      actions[stop + 1]["params"]["text"],
      format!(
        "Correction: disregard my previous message and anything you started for it. Do this instead: {replacement}"
      )
    );
  }
}

#[tokio::test]
async fn taking_back_an_older_prompt_removes_the_follow_up_and_stops_without_sending() {
  let mut scenario = working("omp");
  scenario["screens"] = json!({"t1": OMP_QUEUE});
  scenario["screens_after_keys"] = json!([{"t1": "Working"}]);
  scenario["interrupt"] = json!("stopped");
  let args = json!({"agent": "t1", "earlier": true});
  let (error, result, calls) = correct_after_send(scenario, ORIGINAL, args).await;
  assert!(!error && result.contains("Nothing was sent"), "{result}");
  let actions = writes(&calls);
  assert_eq!(actions.len(), 2);
  assert_eq!(actions[0]["params"]["keys"], json!(["alt+up", "ctrl+c"]));
  assert_eq!(actions[1]["method"], "terminal.interrupt");
}

#[tokio::test]
async fn a_foreign_queue_also_blocks_correction_of_an_older_prompt() {
  let mut scenario = working("omp");
  scenario["screens"] = json!({"t1": OMP_QUEUE});
  let args = json!({"agent": "t1", "earlier": true, "text": REPLACEMENT});
  let (error, result, calls) = correct_after_send(scenario, "Another request.", args).await;
  assert!(error && result.contains("queue"), "{result}");
  assert_eq!(writes(&calls).len(), 0);
}

#[tokio::test]
async fn a_draft_protects_a_matching_queued_prompt_from_correction() {
  for (app, screen) in [
    ("omp", include_str!("fixtures/screens/omp_queue_draft.txt")),
    ("claude-code", include_str!("fixtures/screens/claude_queue_draft.txt")),
  ] {
    let mut scenario = working(app);
    scenario["screens"] = json!({"t1": screen});
    let (error, result, calls) = replace(scenario, "After that, say QUEUED-KIWI.").await;
    assert!(
      error && result.contains("holds unsent text") && result.contains("not sent"),
      "{result}"
    );
    assert_eq!(writes(&calls).len(), 0);
  }
}

#[tokio::test]
async fn an_unreadable_input_box_protects_a_matching_queued_prompt() {
  let mut scenario = working("omp");
  scenario["screens"] = json!({"t1": OMP_QUEUE.split('─').next().unwrap()});
  let (error, result, calls) = replace(scenario, ORIGINAL).await;
  assert!(
    error && result.contains("could not be checked") && result.contains("not sent"),
    "{result}"
  );
  assert_eq!(writes(&calls).len(), 0);
}

#[tokio::test]
async fn a_queued_prompt_is_replaced_without_stopping_the_turn() {
  for (app, screen, keys) in [
    ("omp", OMP_QUEUE, ["alt+up", "ctrl+c"]),
    (
      "pi",
      include_str!("fixtures/screens/pi_queue.txt"),
      ["alt+up", "ctrl+c"],
    ),
  ] {
    let mut scenario = working(app);
    scenario["screens"] = json!({"t1": screen});
    scenario["screens_after_keys"] = json!([{"t1": "Working\n❯"}]);
    let (error, result, calls) = replace(scenario, ORIGINAL).await;
    assert!(
      !error && result.contains("not interrupted") && result.contains("Studio"),
      "{result}"
    );
    let writes = writes(&calls);
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0]["method"], "terminal.keys");
    assert_eq!(writes[0]["params"]["keys"], json!(keys));
    assert_eq!(writes[1]["method"], "terminal.send");
    assert_eq!(writes[1]["params"]["text"], REPLACEMENT);
  }
}

#[tokio::test]
async fn claude_clears_every_wrapped_line_before_sending_plain_text() {
  let mut scenario = working("claude-code");
  let original = "After that essay is complete, please also write a second section that compares the three most \
    important engineering breakthroughs you described, explains which of them had the largest economic effect and why, \
    and closes with a short list of five open questions a historian would still ask, and then say QUEUED-KIWI.";
  scenario["screens"] = json!({"t1": include_str!("fixtures/screens/claude_long.txt")});
  scenario["screens_after_keys"] = json!([
    {"t1": include_str!("fixtures/screens/claude_restored.txt")},
    {"t1": include_str!("fixtures/screens/claude_cleared.txt")}
  ]);
  let (error, result, calls) = replace(scenario, original).await;
  assert!(!error, "{result}");
  assert!(
    result.contains("Removed from the queue: \"After that essay") && result.contains("...\""),
    "{result}"
  );
  let actions = writes(&calls);
  assert_eq!(actions.len(), 3);
  assert_eq!(actions[0]["params"]["keys"], json!(["up"]));
  assert_eq!(
    actions[1]["params"]["keys"],
    json!(["ctrl+u", "ctrl+u", "ctrl+u", "ctrl+u"])
  );
  assert_eq!(actions[2]["method"], "terminal.send");
  assert_eq!(actions[2]["params"]["text"], REPLACEMENT);
}

#[tokio::test]
async fn claude_puts_an_unexpected_draft_back_without_interrupting_or_sending() {
  let original = "And then say SECOND-FIG.";
  for restored in [format!("────\n❯ First\n  {original}\n────"), format!("❯ {original}")] {
    let mut scenario = working("claude");
    scenario["screens"] = json!({"t1": include_str!("fixtures/screens/claude_two.txt")});
    scenario["screens_after_keys"] = json!([{"t1": restored}]);
    let (error, result, calls) = replace(scenario, original).await;
    assert!(error && result.contains("not sent"), "{result}");
    let actions = writes(&calls);
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0]["params"]["keys"], json!(["up"]));
    assert_eq!(actions[1]["params"]["keys"], json!(["enter"]));
  }
}

#[tokio::test]
async fn grok_only_gets_x_after_showing_the_delete_hint() {
  for selected in [false, true] {
    let mut scenario = working("grok");
    scenario["screens"] = json!({"t1": GROK_QUEUE});
    let hint = if selected { "x:delete row" } else { "Ctrl+.:shortcuts" };
    scenario["screens_after_keys"] = json!([{"t1": format!("{GROK_QUEUE}\n{hint}")}, {"t1": "Responding"}]);
    let (error, result, calls) = replace(scenario, ORIGINAL).await;
    let writes = writes(&calls);
    assert_eq!(writes[0]["params"]["keys"], json!(["up"]));
    if selected {
      assert!(!error, "{result}");
      assert_eq!(writes.len(), 3);
      assert_eq!(writes[1]["params"]["keys"], json!(["x"]));
      assert_eq!(writes[2]["params"]["text"], REPLACEMENT);
    } else {
      assert!(error && result.contains("not sent"), "{result}");
      assert_eq!(writes.len(), 1);
    }
  }
}

#[tokio::test]
async fn grok_leaves_its_queue_list_before_the_new_prompt_is_typed() {
  let mut scenario = working("grok");
  scenario["screens"] = json!({"t1": GROK_QUEUE});
  let listed = "#1 Review the notes.\nResponding [stop]\nx:delete row";
  scenario["screens_after_keys"] = json!([
    {"t1": format!("{GROK_QUEUE}\nx:delete row")},
    {"t1": listed},
    {"t1": "#1 Review the notes.\nResponding [stop]"}
  ]);
  let (error, result, calls) = replace(scenario, ORIGINAL).await;
  assert!(!error, "{result}");
  let writes = writes(&calls);
  assert_eq!(writes.len(), 4);
  assert_eq!(writes[2]["params"]["keys"], json!(["esc"]));
  assert_eq!(writes[3]["params"]["text"], REPLACEMENT);
}

#[tokio::test]
async fn an_unconfirmed_removal_neither_interrupts_nor_sends() {
  let mut scenario = working("omp");
  scenario["screens"] = json!({"t1": OMP_QUEUE});
  let (error, result, calls) = replace(scenario, ORIGINAL).await;
  assert!(
    error && result.contains("queued prompt") && result.contains("not sent"),
    "{result}"
  );
  let writes = writes(&calls);
  assert_eq!(writes.len(), 1);
  assert_eq!(writes[0]["params"]["keys"], json!(["alt+up", "ctrl+c"]));
}

#[tokio::test]
async fn a_foreign_queue_prevents_stopping_or_sending() {
  for (app, screen) in [
    ("omp", OMP_QUEUE),
    ("pi", include_str!("fixtures/screens/pi_queue.txt")),
    ("grok", GROK_QUEUE),
    ("claude-code", include_str!("fixtures/screens/claude_queue.txt")),
  ] {
    let mut scenario = working(app);
    scenario["screens"] = json!({"t1": screen});
    let (error, result, calls) = replace(scenario, "Another request.").await;
    assert!(
      error && result.contains("not sent") && result.contains("queue") && result.contains("Studio"),
      "{result}"
    );
    assert_eq!(writes(&calls).len(), 0);
  }
}

#[tokio::test]
async fn taking_back_a_queued_prompt_removes_it_once_without_sending_or_interrupting() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let path = dir.path().join("scenario.json");
  let agents = agents(&log);
  let mut scenario = working("omp");
  scenario["screens"] = json!({"t1": OMP_QUEUE});
  scenario["screens_after_keys"] = json!([{"t1": "Working"}]);
  std::fs::write(&path, scenario.to_string()).unwrap();
  let sent = agents
    .call("send_message", json!({"agent": "t1", "text": ORIGINAL}))
    .await;
  assert!(!sent.is_error, "{}", sent.text);
  let result = agents.call("correct_message", json!({"agent": "t1"})).await;
  assert!(
    !result.is_error
      && result.text.contains(&format!("Removed from the queue: \"{ORIGINAL}\""))
      && result.text.contains("Nothing was sent")
      && result.text.contains("not interrupted"),
    "{}",
    result.text
  );

  // An identical prompt queued later is no longer ours to remove.
  scenario["screens_after_keys"][0] = json!({"t1": OMP_QUEUE});
  std::fs::write(&path, scenario.to_string()).unwrap();
  let refused = agents.call("correct_message", json!({"agent": "t1"})).await;
  assert!(refused.is_error && refused.text.contains("queue"), "{}", refused.text);
  let calls = calls(&log);
  let actions = writes(&calls);
  assert_eq!(actions.len(), 2);
  assert_eq!(actions[0]["method"], "terminal.send");
  assert_eq!(actions[1]["params"]["keys"], json!(["alt+up", "ctrl+c"]));
}

#[tokio::test]
async fn taking_back_a_running_prompt_only_stops_the_turn() {
  for args in [
    json!({"agent":"t1"}),
    json!({"agent":"t1","text":""}),
    json!({"agent":"t1","text":" \n\t "}),
  ] {
    let mut scenario = working("omp");
    scenario["interrupt"] = json!("stopped");
    let (error, result, calls) = run(scenario, "correct_message", args).await;
    assert!(
      !error
        && result.contains("Stopped")
        && result.contains("Studio")
        && result.contains("Nothing was sent")
        && result.contains("was undone"),
      "{result}"
    );
    let actions = writes(&calls);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["method"], "terminal.interrupt");
  }
}

#[tokio::test]
async fn taking_back_a_prompt_reports_an_unconfirmed_stop() {
  let mut scenario = working("omp");
  scenario["interrupt"] = json!("still_working");
  let (error, result, calls) = run(scenario, "correct_message", json!({"agent":"t1"})).await;
  assert!(
    error && result.contains("still working") && result.contains("Nothing was sent"),
    "{result}"
  );
  let actions = writes(&calls);
  assert_eq!(actions.len(), 1);
  assert_eq!(actions[0]["method"], "terminal.interrupt");
}

#[tokio::test]
async fn taking_back_a_finished_prompt_leaves_the_agent_alone() {
  for state in ["idle", "done"] {
    let mut scenario = working("omp");
    scenario["terminals"][0]["status"]["state"] = json!(state);
    let (error, result, calls) = run(scenario, "correct_message", json!({"agent":"t1"})).await;
    assert!(
      !error
        && result.contains("already finished")
        && result.contains("Studio")
        && result.contains("Nothing was sent")
        && result.contains("was undone"),
      "{result}"
    );
    assert_eq!(writes(&calls).len(), 0);
  }
}

#[tokio::test]
async fn a_queue_without_a_remembered_prompt_is_left_alone() {
  let mut scenario = working("omp");
  scenario["screens"] = json!({"t1": OMP_QUEUE});
  let (error, result, calls) = run(scenario, "correct_message", json!({"agent": "t1", "text": REPLACEMENT})).await;
  assert!(error && result.contains("not sent"), "{result}");
  assert_eq!(writes(&calls).len(), 0);
}

#[tokio::test]
async fn a_codex_steer_uses_the_normal_stop_path() {
  let mut codex = working("codex");
  codex["screens"] = json!({"t1": include_str!("fixtures/screens/codex_queue.txt")});
  let (error, result, calls) = replace(codex, "After that, say QUEUED-KIWI.").await;
  assert!(!error, "{result}");
  let writes = writes(&calls);
  assert_eq!(writes.len(), 2);
  assert_eq!(writes[0]["method"], "terminal.interrupt");
  assert!(writes[1]["params"]["text"].as_str().unwrap().starts_with("Correction:"));
}

#[tokio::test]
async fn a_correction_stops_a_running_turn_before_sending_the_replacement() {
  let (error, result, calls) = correct("t1", Some("working"), "stopped", "Fix the tests.").await;
  assert!(!error, "{result}");
  assert!(
    result.contains("Stopped") && result.contains("Studio") && result.contains("was undone"),
    "{result}"
  );
  let writes = writes(&calls);
  assert_eq!(writes.len(), 2);
  assert_eq!(writes[0]["method"], "terminal.interrupt");
  assert_eq!(writes[0]["params"]["terminal"], "t1");
  assert_eq!(writes[1]["method"], "terminal.send");
  assert_eq!(
    writes[1]["params"],
    json!({
      "terminal": "t1",
      "text": "Correction: disregard my previous message and anything you started for it. Do this instead: Fix the tests.",
      "wait": false
    })
  );
}

#[tokio::test]
async fn grok_gets_one_ctrl_c_and_the_correction_only_after_it_stops() {
  for (reason, status) in [("status", "idle"), ("timeout", "working"), ("exit", "working")] {
    let mut scenario = working("grok");
    scenario["wait"] = json!({
      "terminal": "t1", "reason": reason, "ended": reason != "timeout", "status": status, "turn": 1, "children": []
    });
    let (error, result, calls) = run(
      scenario,
      "correct_message",
      json!({"agent": "t1", "text": "Fix the tests."}),
    )
    .await;
    let writes = writes(&calls);
    assert_eq!(
      writes[0],
      &json!({"method": "terminal.keys", "params": {"terminal": "t1", "keys": ["ctrl+c"]}})
    );
    let wait = calls.iter().position(|call| call["method"] == "terminal.wait").unwrap();
    assert_eq!(calls[wait - 1]["method"], "terminal.keys");
    if status == "idle" {
      assert!(!error, "{result}");
      assert_eq!(writes.len(), 2);
      assert_eq!(calls[wait + 1]["method"], "terminal.send");
      assert_eq!(
        writes[1]["params"]["text"],
        "Correction: disregard my previous message and anything you started for it. Do this instead: Fix the tests."
      );
    } else {
      let outcome = if reason == "exit" { "exited" } else { "still working" };
      assert!(
        error && result.contains("Pressed ctrl+c") && result.contains(outcome),
        "{result}"
      );
      assert_eq!(writes.len(), 1);
    }
  }
}

#[tokio::test]
async fn claude_preserves_drafts_on_interrupt_and_refuses_to_correct_without_an_empty_box() {
  for (screen, reason) in [
    ("────\n❯ my note\n────", "holds unsent text"),
    ("Working", "could not be checked"),
  ] {
    let mut scenario = working("claude-code");
    scenario["screens"] = json!({"t1": screen});
    scenario["interrupt"] = json!("stopped");
    for (args, not_sent) in [
      (
        json!({"agent": "t1", "text": REPLACEMENT}),
        "The correction was not sent",
      ),
      (json!({"agent": "t1"}), "Nothing was sent"),
    ] {
      let (error, result, calls) = run(scenario.clone(), "correct_message", args).await;
      assert!(
        error && result.contains(reason) && result.contains(not_sent),
        "{result}"
      );
      assert_eq!(writes(&calls).len(), 0);
    }
    let (error, result, calls) = run(scenario, "interrupt_agent", json!({"agent": "t1"})).await;
    assert!(
      !error && result.contains("Pressed esc") && result.contains("stopped"),
      "{result}"
    );
    let actions = writes(&calls);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["method"], "terminal.interrupt");
  }
}

#[tokio::test]
async fn claude_clears_the_restored_prompt_before_the_correction() {
  let args = json!({"agent": "t1", "text": "Fix the tests."});
  let mut scenario = working("claude-code");
  scenario["screens"] = json!({"t1": include_str!("fixtures/screens/claude_cleared.txt")});
  let (error, result, calls) = run(scenario, "correct_message", args.clone()).await;
  assert!(!error, "{result}");
  let actions = writes(&calls);
  assert_eq!(actions.len(), 3);
  assert_eq!(actions[0]["method"], "terminal.interrupt");
  assert_eq!(
    actions[1],
    &json!({"method": "terminal.keys", "params": {"terminal": "t1", "keys": ["ctrl+c"]}})
  );
  assert_eq!(actions[2]["method"], "terminal.send");

  let mut scenario = working("claude");
  scenario["screens"] = json!({"t1": include_str!("fixtures/screens/claude_cleared.txt")});
  scenario["keys_error"] = json!(true);
  let (error, result, calls) = run(scenario, "correct_message", args).await;
  assert!(
    error && result.contains("Stopped") && result.contains("not sent") && result.contains("could not press keys"),
    "{result}"
  );
  assert_eq!(writes(&calls).len(), 2);
}

#[tokio::test]
async fn interrupt_uses_the_live_programs_stop_key_and_only_clears_a_stopped_claude_turn() {
  for (app, outcome, key, clear) in [
    ("grok", "stopped", "ctrl+c", false),
    ("claude", "stopped", "esc", true),
    ("claude-code", "still_working", "esc", false),
    ("codex", "stopped", "esc", false),
    ("omp", "stopped", "esc", false),
  ] {
    let mut scenario = working(app);
    scenario["screens"] = json!({"t1": include_str!("fixtures/screens/claude_cleared.txt")});
    scenario["interrupt"] = json!(outcome);
    scenario["wait"] =
      json!({"terminal": "t1", "ended": true, "reason": "status", "status": "idle", "turn": 1, "children": []});
    let (error, result, calls) = run(scenario, "interrupt_agent", json!({"agent": "t1"})).await;
    assert!(
      !error && result.contains(&format!("Pressed {key}")) && result.contains(&outcome.replace('_', " ")),
      "{result}"
    );
    let actions = writes(&calls);
    assert_eq!(actions.len(), 1 + usize::from(clear));
    if key == "esc" {
      assert_eq!(actions[0]["method"], "terminal.interrupt");
    }
    if key == "ctrl+c" || clear {
      let press = actions.last().unwrap();
      assert_eq!(press["method"], "terminal.keys");
      assert_eq!(press["params"]["keys"], json!(["ctrl+c"]));
    }
  }
}

#[tokio::test]
async fn a_correction_requires_confirmation_that_the_running_turn_stopped() {
  for outcome in ["still_working", "no_effect", "exited", "unknown", "unrecognized"] {
    let (error, result, calls) = correct("t1", Some("working"), outcome, "Fix the tests.").await;
    assert!(
      error
        && result.contains("Pressed esc")
        && result.contains(&outcome.replace('_', " "))
        && result.contains("not sent"),
      "{result}"
    );
    let writes = writes(&calls);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["method"], "terminal.interrupt");
  }
}

#[tokio::test]
async fn a_correction_after_the_turn_ended_skips_the_stop_key() {
  for state in ["idle", "done"] {
    let (error, result, calls) = correct("t1", Some(state), "unknown", "Fix the tests.").await;
    assert!(!error && result.contains("already finished"), "{result}");
    let writes = writes(&calls);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["method"], "terminal.send");
  }
}

#[tokio::test]
async fn a_correction_does_not_touch_a_blocked_agent_or_a_program_without_agent_status() {
  for (state, reason) in [
    (Some("blocked"), "answer first"),
    (Some("error"), "error"),
    (None, "does not report agent status"),
  ] {
    let (error, result, calls) = correct("t1", state, "stopped", "Fix the tests.").await;
    assert!(error && result.contains(reason), "{result}");
    assert_eq!(writes(&calls).len(), 0, "{result}");
    let mut scenario = working("omp");
    scenario["terminals"][0]["status"] = state.map_or(Value::Null, |state| json!({"app":"omp","state":state}));
    let (error, result, calls) = run(scenario, "correct_message", json!({"agent":"t1"})).await;
    assert!(error && result.contains(reason), "{result}");
    assert_eq!(writes(&calls).len(), 0, "{result}");
  }
}

#[tokio::test]
async fn a_correction_written_as_a_report_is_refused_before_interrupting() {
  let (error, result, calls) = correct("t1", Some("working"), "stopped", "The user wants the tests fixed.").await;
  assert!(error && result.contains("report about the person"), "{result}");
  assert_eq!(calls.len(), 0, "{result}");
}

#[tokio::test]
async fn a_failed_send_reports_that_the_turn_was_stopped() {
  let (error, result, _) = correct("blocked", Some("working"), "stopped", "Fix the tests.").await;
  assert!(
    error && result.contains("Stopped the running turn") && result.contains("not sent"),
    "{result}"
  );
}

/// The terminal the only `terminal.send` of `calls` went to.
fn recipient(calls: &[Value]) -> &Value {
  let writes = writes(calls);
  assert_eq!(writes.len(), 1, "{writes:?}");
  assert_eq!(writes[0]["method"], "terminal.send");
  &writes[0]["params"]["terminal"]
}

#[tokio::test]
async fn an_agent_wins_over_a_shell_of_the_same_name_which_only_its_handle_reaches() {
  for (shell, query) in [
    ("billing", "billing"),
    ("reviewer", "reviewer"),
    ("invoices", "invoices"),
  ] {
    let scenario = json!({"terminals": [
      {"address": "t1", "name": shell, "state": "live", "cwd": "/home/x"},
      {"address": "t2", "name": "reviewer", "state": "live", "cwd": "/work/billing", "title": "Fix the invoices",
        "status": {"app": "omp", "state": "idle"}},
    ]});
    let (error, result, calls) = run(
      scenario.clone(),
      "send_message",
      json!({"agent": query, "text": "Commit."}),
    )
    .await;
    assert!(!error, "{query}: {result}");
    assert_eq!(recipient(&calls), "t2", "{query}");
    let (error, result, calls) = run(scenario, "send_message", json!({"agent": "t1", "text": "ls"})).await;
    assert!(!error, "{result}");
    assert_eq!(recipient(&calls), "t1");
  }
}

#[tokio::test]
async fn a_name_only_a_shell_has_is_refused_even_when_an_agent_sounds_close() {
  for shell in ["biling", "scratchpad"] {
    let scenario = json!({"terminals": [
      {"address": "t1", "name": shell, "state": "live", "cwd": "/home/x"},
      {"address": "t2", "state": "live", "cwd": "/work/billing", "status": {"app": "omp", "state": "idle"}},
    ]});
    for tool in ["send_message", "stop_agent"] {
      let (error, result, calls) = run(scenario.clone(), tool, json!({"agent": shell, "text": "Commit."})).await;
      assert!(error && result.contains("pass its handle"), "{result}");
      assert!(
        !calls
          .iter()
          .any(|call| matches!(call["method"].as_str(), Some("terminal.send" | "terminal.kill"))),
        "{calls:?}"
      );
    }
  }
}

#[tokio::test]
async fn a_name_two_agents_could_have_asks_instead_of_choosing() {
  let agent = |address: &str, name: Option<&str>, cwd: &str, title: &str| {
    json!({"address": address, "name": name, "state": "live", "cwd": cwd, "title": title,
      "status": {"app": "omp", "state": "idle"}})
  };
  for (query, first, second) in [
    (
      "api",
      agent("t1", Some("api"), "/work/web", ""),
      agent("t2", None, "/work/api", ""),
    ),
    (
      "expand",
      agent("t1", None, "/work/xvan", ""),
      agent("t2", None, "/work/docs", "Expand the guide"),
    ),
  ] {
    let scenario = json!({"terminals": [first, second]});
    let (error, result, calls) = run(scenario, "send_message", json!({"agent": query, "text": "Commit."})).await;
    assert!(
      error && result.contains("[handle t1]") && result.contains("[handle t2]"),
      "{result}"
    );
    assert_eq!(writes(&calls).len(), 0);
  }
}

#[tokio::test]
async fn a_handle_that_is_gone_never_reaches_another_agent_of_its_machine() {
  let scenario = json!({"terminals": [
    {"address": "homeserver/t2", "state": "live", "cwd": "/srv/infra", "status": {"app": "omp", "state": "idle"}},
  ]});
  let (error, result, calls) = run(
    scenario,
    "send_message",
    json!({"agent": "homeserver/t10", "text": "Commit."}),
  )
  .await;
  assert!(error, "{result}");
  assert_eq!(writes(&calls).len(), 0);
}

#[tokio::test]
async fn a_handle_copied_as_results_show_it_reaches_that_agent_of_a_shared_project() {
  let agent = |address: &str| json!({"address": address, "state": "live", "cwd": "/work/web", "status": {"app": "omp", "state": "idle"}});
  let scenario = json!({"terminals": [agent("t1"), agent("t2"), agent("homeserver/t3")]});
  for (query, address) in [
    ("t2", "t2"),
    ("[handle t2]", "t2"),
    (" [handle homeserver/t3] ", "homeserver/t3"),
  ] {
    let (error, result, calls) = run(
      scenario.clone(),
      "send_message",
      json!({"agent": query, "text": "Commit."}),
    )
    .await;
    assert!(!error, "{query}: {result}");
    assert_eq!(recipient(&calls), address, "{query}");
  }
}

#[tokio::test]
async fn a_shown_handle_no_terminal_has_never_matches_a_name_or_title() {
  let scenario = json!({"terminals": [
    {"address": "t1", "name": "t17k", "state": "live", "cwd": "/work/billing", "title": "Look into t17k",
      "status": {"app": "omp", "state": "idle"}},
  ]});
  for query in ["[handle t17k]", "[handle billing]", "[handle ]", "t99"] {
    let (error, result, calls) = run(
      scenario.clone(),
      "send_message",
      json!({"agent": query, "text": "Commit."}),
    )
    .await;
    assert!(error && result.starts_with("No terminal has the handle"), "{result}");
    assert_eq!(writes(&calls).len(), 0, "{query}");
  }
}

#[tokio::test]
async fn a_send_says_the_agent_started_only_when_that_was_seen() {
  for (state, started, expected) in [
    ("idle", json!(true), "It started on it."),
    ("idle", json!(false), "Nothing confirms yet"),
    ("idle", Value::Null, "Nothing confirms yet"),
    ("working", json!(true), "may wait behind"),
  ] {
    let mut scenario = working("omp");
    scenario["terminals"][0]["status"]["state"] = json!(state);
    scenario["send"] = json!({"turn": 1, "started": started});
    let (error, result, _) = run(scenario, "send_message", json!({"agent": "t1", "text": "Commit."})).await;
    assert!(!error && result.contains(expected), "{result}");
    assert_eq!(result.contains("It started on it."), expected == "It started on it.");
  }
}

#[tokio::test]
async fn a_send_whose_answer_is_lost_is_reported_as_unknown_and_never_repeated() {
  for (tool, args) in [
    ("send_message", json!({"agent": "t1", "text": "Commit."})),
    (
      "send_message",
      json!({"agent": "t1", "text": "Commit.", "wait_seconds": 5}),
    ),
    ("correct_message", json!({"agent": "t1", "text": "Commit."})),
  ] {
    let mut scenario = working("omp");
    scenario["terminals"][0]["status"]["state"] = json!("idle");
    scenario["send_exits"] = json!(true);
    let (error, result, calls) = run(scenario, tool, args).await;
    assert!(
      error && result.contains("may or may not have reached") && !result.contains("was not sent"),
      "{result}"
    );
    assert_eq!(recipient(&calls), "t1");
  }
}

#[tokio::test]
async fn a_refused_send_says_nothing_was_sent() {
  let mut scenario = working("omp");
  scenario["terminals"][0]["address"] = json!("blocked");
  let (error, result, _) = run(scenario, "send_message", json!({"agent": "blocked", "text": "Commit."})).await;
  assert!(
    error && result.contains("was not sent") && result.contains("waiting for a person"),
    "{result}"
  );
}

#[tokio::test]
async fn a_correction_takes_the_prompt_back_in_the_words_it_is_given() {
  let text = "Lista dos tipos.";
  let retraction = "Corrección: ignora mi mensaje anterior y lo que empezaste por él. Haz esto:";
  let args = json!({"agent": "t1", "text": text, "retraction": retraction});
  let mut scenario = working("omp");
  scenario["interrupt"] = json!("stopped");
  let (error, result, calls) = run(scenario, "correct_message", args.clone()).await;
  assert!(!error, "{result}");
  assert_eq!(writes(&calls)[1]["params"]["text"], format!("{retraction} {text}"));

  // A prompt taken out of the queue never reached the agent: there is nothing to disregard.
  let mut scenario = working("omp");
  scenario["screens"] = json!({"t1": OMP_QUEUE});
  scenario["screens_after_keys"] = json!([{"t1": "Working"}]);
  let (error, result, calls) = correct_after_send(scenario, ORIGINAL, args).await;
  assert!(!error, "{result}");
  assert_eq!(writes(&calls)[1]["params"]["text"], text);
}

#[tokio::test]
async fn a_program_still_running_after_a_stop_is_not_reported_as_stopped() {
  let mut scenario = working("omp");
  scenario["kill"] = scenario["terminals"][0].clone();
  let (error, result, _) = run(scenario, "stop_agent", json!({"agent": "t1"})).await;
  assert!(error && result.contains("still running"), "{result}");
}
