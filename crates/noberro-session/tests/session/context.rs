use super::*;

/// What the person asked of web in [`send_to_web`].
const REQUEST: &str = "Fix the login.";
/// The visible answer of web: longer than the quote an update carries, with what matters at its end.
const RESULT: &str = "Fixed the login form.\n\
  The refreshed token was dropped after the redirect, so every second request was sent without one and failed.\n\
  The session now keeps the token before it redirects, and the logout path clears it again.\n\
  All 12 login tests passed, and the 3 new ones cover the redirect.\n\
  Should I also remove the old password form?";
const QUESTION: &str = "Should I also remove the old password form?";
const REPORT: &str =
  "web: Ada finished its latest turn. Visible terminal text: \"Fixed the login form.\" [handle t-web]";

/// Long enough for one background reading, too short for two.
async fn sweep() {
  tokio::time::sleep(Duration::from_secs(130)).await;
}

/// Nothing was said to the model or in the shared chat.
fn assert_quiet(h: &Harness, provider: &FakeProvider) {
  assert_eq!(follow_ups(provider), Vec::<String>::new());
  assert_eq!(texts(provider), Vec::<String>::new());
  assert_eq!(h.session.chat_state().borrow().lines.len(), 0);
}

/// Everything `provider` was given to know, apart from follow-ups and tool updates.
fn given(provider: &FakeProvider) -> String {
  let mut all = provider.setup.instructions.clone();
  for sent in provider.sent() {
    if let Sent::Context(text) | Sent::Instructions(text) | Sent::History(Record { text, .. }, _) = sent {
      all.push('\n');
      all.push_str(&text);
    }
  }
  all
}

/// Waits for a tool update whose prompt holds `text`.
async fn prompted(provider: &FakeProvider, text: &str) {
  while !provider.next_tool_update().await.instructions.contains(text) {}
}

/// The follow-ups after the first `told`, waiting out the pause an update needs.
async fn told_after(provider: &FakeProvider, told: usize) -> Vec<String> {
  tokio::time::sleep(Duration::from_secs(10)).await;
  follow_ups(provider).split_off(told)
}

/// `told` is one follow-up with `report`, and nothing of any agent's screen or request.
fn assert_brief(told: &[String], report: &str) {
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains(report), "{told:?}");
  for detail in [REQUEST, QUESTION, "Screen of "] {
    assert!(!told[0].contains(detail), "{detail}: {told:?}");
  }
}

/// `told` is one follow-up with web's result and what the person asked it for.
fn assert_explained(told: &[String]) {
  assert_eq!(told.len(), 1, "{told:?}");
  for detail in ["web: Ada finished", REQUEST, "All 12 login tests passed", QUESTION] {
    assert!(told[0].contains(detail), "{detail}: {told:?}");
  }
}

/// Spoken Watch over web, another agent of the web project whose address starts like web's, and api.
async fn crew(provider: &str) -> Harness {
  let mut config = speech_config();
  provider.clone_into(&mut config.provider);
  let cache = Mention {
    address: "t-web-Cache".to_owned(),
    title: "Cache".to_owned(),
    ..agent("web", "working")
  };
  let tool = |name, output| FakeTool {
    name,
    delay: Duration::ZERO,
    output,
  };
  let mut h = harness(Options {
    config,
    agents: vec![agent("web", "working"), cache, agent("api", "working")],
    tools: vec![tool("send_message", "Sent."), tool("read_agent", "Read.")],
    ..Options::default()
  });
  h.session.set_watch(true).await;
  h.phase(Phase::Watching).await;
  settle().await;
  h
}

// MARK: Background digests

#[tokio::test(start_paused = true)]
async fn a_new_task_refreshes_the_context_without_waiting_for_a_sweep_or_announcing_it() {
  let h = crew("xai").await;
  let previous = h.providers.digests().len();
  h.show("t-web", "Investigating the login redirect.");
  h.agents.lock().unwrap().started.push(agent("web", "working"));
  h.updates.send(Vec::new()).unwrap();
  settle().await;
  let inputs = h.providers.digests();
  assert_eq!(inputs.len(), previous + 1);
  assert!(inputs.last().unwrap().contains("Investigating the login redirect."));
  assert!(h.providers.opened().is_empty());
  assert_eq!(h.session.chat_state().borrow().lines.len(), 0);
  sweep().await;
  assert_eq!(h.providers.digests().len(), inputs.len());
}

/// Web works, and a message to it takes a second to send.
fn slow_send() -> Harness {
  harness(Options {
    agents: vec![agent("web", "working")],
    tools: vec![FakeTool {
      name: "send_message",
      delay: Duration::from_secs(1),
      output: "Sent.",
    }],
    ..Options::default()
  })
}

#[tokio::test(start_paused = true)]
async fn a_start_seen_before_the_send_returns_still_refreshes_the_new_task() {
  // The first summary has finished, its read still runs, or a report about the previous task is being read.
  for (read_delay, reported) in [(0, false), (500, false), (500, true)] {
    let mut h = slow_send();
    settle().await;
    let voice = h.talk().await;
    user_asks(&voice, "Ask web to fix the login.");
    call(
      &voice,
      "s1",
      "send_message",
      &json!({"agent": "web", "text": REQUEST, "about": ["web"]}),
    );
    tokio::time::sleep(Duration::from_millis(700)).await;
    h.agents.lock().unwrap().read_delay = Duration::from_millis(read_delay);
    if reported {
      h.updates.send(vec![REPORT.to_owned()]).unwrap();
      settle().await;
    }
    h.show("t-web", "Starting.");
    h.agents.lock().unwrap().started.push(agent("web", "working"));
    h.updates.send(Vec::new()).unwrap();
    settle().await;
    assert!(!output_sent(&voice), "the send still runs");
    let summarized = h.providers.digests().last().unwrap().contains("Starting.");
    assert_eq!(summarized, read_delay == 0, "{read_delay} {reported}");
    h.show("t-web", "Investigating the login redirect.");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(output_sent(&voice));
    let asked = h.providers.digests();
    assert!(
      asked.last().unwrap().contains("Investigating the login redirect."),
      "{read_delay} {reported}: {asked:?}"
    );
    assistant_says(&voice, "Sent to web.");
    prompted(&voice, &format!("Digest {}.", asked.len())).await;
  }
}

#[tokio::test(start_paused = true)]
async fn a_start_from_before_the_send_does_not_bring_back_the_previous_answer() {
  for read_delay in [0, 1_500] {
    let mut h = slow_send();
    settle().await;
    let voice = h.talk().await;
    h.show("t-web", RESULT);
    {
      let mut agents = h.agents.lock().unwrap();
      agents.read_delay = Duration::from_millis(read_delay);
      agents.started.push(agent("web", "working"));
    }
    h.updates.send(Vec::new()).unwrap();
    settle().await;
    let asked = h.providers.digests().len();
    send_to_web(&voice).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(h.providers.digests().len(), asked, "{read_delay}");
  }
}

fn output_sent(provider: &FakeProvider) -> bool {
  provider
    .sent()
    .iter()
    .any(|sent| matches!(sent, Sent::Output { call_id, .. } if call_id == "s1"))
}

#[tokio::test(start_paused = true)]
async fn the_last_worker_is_not_starved_by_a_full_batch() {
  let h = harness(Options {
    agents: (0..13).map(|n| agent(&format!("job{n}"), "working")).collect(),
    ..Options::default()
  });
  settle().await;
  sweep().await;
  let asked = h.providers.digests();
  assert_eq!(asked.len(), 13);
  assert!(asked.iter().any(|input| input.contains("Screen of t-job12.")));
}

#[tokio::test(start_paused = true)]
async fn a_screen_is_digested_again_only_when_its_text_changes_with_watch_on_or_off() {
  for watch in [false, true] {
    let web = active("web", "working", 5);
    let mut h = harness(Options {
      config: speech_config(),
      agents: vec![web.clone()],
      ..Options::default()
    });
    h.session.set_watch(watch).await;
    settle().await;
    let phase = h.session.phase();
    assert_eq!(h.providers.digests().len(), 1);
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(h.providers.digests().len(), 1, "nothing changed");

    h.agents.lock().unwrap().listed[0].active_ms = web.active_ms.map(|at| at + 60_000);
    sweep().await;
    assert_eq!(h.providers.digests().len(), 1, "active again, with the same screen");

    h.show("t-web", "Running the migrations.");
    sweep().await;
    let asked = h.providers.digests();
    assert_eq!(asked.len(), 2, "a new screen at the same activity time");
    assert!(asked[1].contains("Running the migrations."), "{asked:?}");
    sweep().await;
    assert_eq!(h.providers.digests().len(), 2);

    assert_eq!(h.session.phase(), phase);
    assert!(h.providers.opened().is_empty() && h.providers.chats.lock().unwrap().is_empty());
    assert_eq!(h.session.chat_state().borrow().lines.len(), 0);
    assert_no_notices(&mut h);
  }
}

#[tokio::test(start_paused = true)]
async fn the_start_digests_working_agents_first_within_twelve() {
  let mut agents: Vec<Mention> = (0..12).map(|n| active(&format!("p{n}"), "done", n)).collect();
  agents.extend((0..2).map(|n| active(&format!("q{n}"), "working", 120 + n)));
  let h = harness(Options {
    agents,
    ..Options::default()
  });
  settle().await;
  let asked = h.providers.digests();
  assert_eq!(asked.len(), 12);
  let digested = |project: &str| {
    let screen = format!("Screen of t-{project}.");
    asked.iter().any(|input| input.contains(&screen))
  };
  assert!(digested("q0") && digested("q1"), "{asked:?}");
  for n in 0..12 {
    assert_eq!(digested(&format!("p{n}")), n < 10, "p{n}: {asked:?}");
  }
}

#[tokio::test(start_paused = true)]
async fn an_open_conversation_learns_of_new_work_silently_and_reuses_it_when_it_reconnects() {
  for id in ["xai", "openai", "meta"] {
    let mut config = base_config();
    id.clone_into(&mut config.provider);
    let mut h = harness(Options {
      config,
      agents: vec![agent("web", "working")],
      ..Options::default()
    });
    settle().await;
    let provider = h.talk().await;
    let section = digest_section(&provider.setup.instructions).expect("a digest section");
    assert!(section.contains("Digest 1."), "{id}: {section}");
    settle().await;
    assert_eq!(h.providers.digests().len(), 1, "{id}: it opened on the cached digest");

    h.show("t-web", "Running the migrations.");
    sweep().await;
    assert_eq!(h.providers.digests().len(), 2, "{id}");
    assert_quiet(&h, &provider);
    assert_eq!(h.session.phase(), Phase::Listening, "{id}");
    assert_eq!(h.providers.opened().len(), 1, "{id}");
    assert_eq!(provider.connect_times().len(), 1, "{id}: no connection was made for it");

    if rested(&provider) {
      h.session.send_text("How is web?".to_owned()).await;
    } else {
      provider.emit(ProviderEvent::Closed(None));
      reconnected(&mut h).await;
    }
    prompted(&provider, "Digest 2.").await;
    assert_eq!(h.providers.digests().len(), 2, "{id}: reconnecting reads nothing again");
  }
}

#[tokio::test(start_paused = true)]
async fn a_typed_turn_starts_from_the_latest_digest() {
  let h = harness(Options {
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  settle().await;
  h.show("t-web", "Running the migrations.");
  sweep().await;
  h.session.chat("How is web?".to_owned()).await.unwrap();
  settle().await;
  let known = given(&h.providers.chat());
  assert!(known.contains("Digest 2.") && !known.contains("Digest 1."), "{known}");
  assert_eq!(h.providers.digests().len(), 2);
  assert!(h.providers.opened().is_empty());
}

#[tokio::test(start_paused = true)]
async fn agents_that_appear_or_close_change_what_the_next_conversation_knows() {
  let mut h = harness(Options {
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  settle().await;
  h.agents.lock().unwrap().listed = vec![agent("api", "working")];
  sweep().await;
  let provider = h.talk().await;
  let section = digest_section(&provider.setup.instructions).expect("a digest section");
  assert!(section.contains("[handle t-api]"), "{section}");
  assert!(!section.contains("t-web"), "{section}");
}

#[tokio::test(start_paused = true)]
async fn a_failed_digest_is_asked_for_again_but_an_empty_one_only_for_a_new_screen() {
  for (first, asked_again) in [(TextMode::Fail, true), (TextMode::Answer(String::new()), false)] {
    let mut h = harness(Options {
      agents: vec![agent("web", "idle")],
      ..Options::default()
    });
    *h.providers.digest_answer.lock().unwrap() = Some(first);
    settle().await;
    assert_eq!(h.providers.digests().len(), 1);
    *h.providers.digest_answer.lock().unwrap() = None;
    tokio::time::sleep(Duration::from_secs(600)).await;
    let asked = 1 + usize::from(asked_again);
    assert_eq!(h.providers.digests().len(), asked, "the same screen");
    let provider = h.talk().await;
    assert_eq!(digest_section(&provider.setup.instructions).is_some(), asked_again);

    h.show("t-web", "Running the migrations.");
    h.agents.lock().unwrap().listed = vec![agent("web", "working")];
    sweep().await;
    assert_eq!(h.providers.digests().len(), asked + 1, "a new screen");
  }
}

#[tokio::test(start_paused = true)]
async fn agents_with_nothing_on_screen_do_not_crowd_out_the_others() {
  let mut agents: Vec<Mention> = (0..12).map(|n| agent(&format!("blank{n}"), "working")).collect();
  agents.push(agent("web", "working"));
  let h = harness(Options {
    agents,
    ..Options::default()
  });
  let blank = (0..12).map(|n| (format!("t-blank{n}"), None));
  h.agents.lock().unwrap().screens.extend(blank);
  settle().await;
  assert_eq!(h.providers.digests(), Vec::<String>::new());
  sweep().await;
  let asked = h.providers.digests();
  assert_eq!(asked.len(), 1, "{asked:?}");
  assert!(asked[0].contains("Screen of t-web."), "{asked:?}");
}

#[tokio::test(start_paused = true)]
async fn an_open_conversation_is_told_silently_what_a_held_report_found() {
  for id in ["xai", "openai", "meta"] {
    let mut config = base_config();
    id.clone_into(&mut config.provider);
    let mut h = harness(Options {
      config,
      agents: vec![agent("web", "working")],
      ..Options::default()
    });
    settle().await;
    let provider = h.talk().await;
    settle().await;
    h.show("t-web", RESULT);
    h.agents.lock().unwrap().listed = vec![agent("web", "done")];
    h.updates.send(vec![REPORT.to_owned()]).unwrap();
    prompted(&provider, "Digest 2.").await;
    assert_quiet(&h, &provider);
    assert_eq!(provider.connect_times().len(), 1, "{id}");
  }
}

#[tokio::test(start_paused = true)]
async fn a_new_assignment_takes_the_old_answer_out_of_an_open_conversation() {
  let mut h = crew("openai").await;
  let voice = h.talk().await;
  send_to_web(&voice).await;
  h.show("t-web", RESULT);
  sweep().await;
  prompted(&voice, QUESTION).await;
  user_asks(&voice, "Ask web to fix the logout.");
  call(
    &voice,
    "again",
    "send_message",
    &json!({"agent": "web", "text": "Fix the logout.", "about": ["web"]}),
  );
  settle().await;
  assistant_says(&voice, "Sent to web.");
  let known = loop {
    let known = voice.next_tool_update().await.instructions;
    if known.contains("Fix the logout.") {
      break known;
    }
  };
  assert!(!known.contains(QUESTION) && !known.contains(REQUEST), "{known}");
}

#[tokio::test(start_paused = true)]
async fn a_finished_agent_that_was_checked_has_its_answer_ready_for_the_next_conversation() {
  let mut h = harness(Options {
    agents: vec![agent("web", "done")],
    ..Options::default()
  });
  h.show("t-web", RESULT);
  settle().await;
  let voice = h.talk().await;
  assert!(!given(&voice).contains(QUESTION));
  user_asks(&voice, "How is web?");
  call(&voice, "one", "check_agents", &json!({"about": ["web"]}));
  tokio::time::sleep(Duration::from_secs(2)).await;
  assistant_says(&voice, "Web is done.");
  settle().await;
  h.session.stop().await;
  sweep().await;
  let next = h.talk().await;
  let known = given(&next);
  assert!(known.contains(QUESTION), "{known}");
  assert_eq!(h.providers.digests().len(), 1, "the screen did not change");
}

#[tokio::test(start_paused = true)]
async fn a_report_does_not_wait_behind_a_slow_sweep_of_the_workspace() {
  let mut agents: Vec<Mention> = (0..11).map(|n| agent(&format!("job{n}"), "working")).collect();
  agents.push(agent("web", "working"));
  let mut h = harness(Options {
    agents,
    tools: vec![FakeTool {
      name: "send_message",
      delay: Duration::ZERO,
      output: "Sent.",
    }],
    ..Options::default()
  });
  *h.providers.digest_answer.lock().unwrap() = Some(TextMode::Slow(Duration::from_secs(45), "Busy.".to_owned()));
  h.providers
    .answer_updates(TextMode::Answer(update_answer("completed", LOGIN_SUMMARY)));
  let provider = h.talk().await;
  send_to_web(&provider).await;
  h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
  let told = told_after(&provider, 0).await;
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains("web: Ada finished"), "{told:?}");
}

#[tokio::test(start_paused = true)]
async fn silent_reports_cannot_time_out_the_review_of_requested_work() {
  let mut h = with_send_message(base_config());
  let voice = h.talk().await;
  send_to_web(&voice).await;
  let delay = Duration::from_secs(20);
  *h.providers.digest_answer.lock().unwrap() = Some(TextMode::Slow(delay, "Done.".to_owned()));
  h.providers
    .answer_updates(TextMode::Slow(delay, update_answer("completed", LOGIN_SUMMARY)));
  h.updates
    .send((0..4).map(|n| format!("job{n}: Finished.")).collect())
    .unwrap();
  settle().await;
  h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(35)).await;
  let told = follow_ups(&voice);
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains(LOGIN_REPORT), "{told:?}");
}

#[tokio::test(start_paused = true)]
async fn background_digests_stop_while_the_agent_tools_are_off() {
  let mut config = base_config();
  let h = harness(Options {
    config: config.clone(),
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  settle().await;
  assert_eq!(h.providers.digests().len(), 1);
  config.agents.enabled = false;
  h.session.reload(config.clone()).await;
  h.show("t-web", "Running the migrations.");
  sweep().await;
  sweep().await;
  assert_eq!(h.providers.digests().len(), 1);
  config.agents.enabled = true;
  h.session.reload(config).await;
  sweep().await;
  let asked = h.providers.digests();
  assert!(
    asked.len() > 1 && asked[1].contains("Running the migrations."),
    "{asked:?}"
  );
}

#[tokio::test(start_paused = true)]
async fn without_a_key_or_a_text_model_nothing_is_digested_in_the_background() {
  for (key, text) in [(false, true), (true, false)] {
    let mut h = harness(Options {
      agents: vec![agent("web", "working")],
      key,
      text,
      ..Options::default()
    });
    settle().await;
    h.show("t-web", "Running the migrations.");
    sweep().await;
    assert_eq!(h.providers.digests(), Vec::<String>::new());
    assert_eq!(h.session.phase(), Phase::Idle);
    assert_no_notices(&mut h);
  }
}

#[tokio::test(start_paused = true)]
async fn background_digests_do_not_count_as_working_with_an_agent() {
  let mut h = harness(Options {
    config: speech_config(),
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  h.providers
    .answer_updates(TextMode::Answer(update_answer("decision", DECISION_SUMMARY)));
  settle().await;
  let provider = h.talk().await;
  h.show("t-web", RESULT);
  sweep().await;
  assert_eq!(h.providers.digests().len(), 2);
  h.updates.send(vec![REPORT.to_owned()]).unwrap();
  assert_eq!(
    told_after(&provider, 0).await,
    Vec::<String>::new(),
    "held with Watch off"
  );
  h.session.set_watch(true).await;
  settle().await;
  h.updates.send(vec!["web: Ada finished again.".to_owned()]).unwrap();
  assert_brief(&told_after(&provider, 0).await, "- web: Ada finished again.");
}

#[tokio::test(start_paused = true)]
async fn a_background_digest_does_not_replace_a_report_under_review() {
  let start = Instant::now();
  let mut h = harness(Options {
    agents: vec![agent("web", "working")],
    tools: vec![FakeTool {
      name: "send_message",
      delay: Duration::ZERO,
      output: "Sent.",
    }],
    ..Options::default()
  });
  let provider = h.talk().await;
  send_to_web(&provider).await;
  h.providers.answer_updates(TextMode::Slow(
    Duration::from_secs(40),
    update_answer("completed", LOGIN_SUMMARY),
  ));
  // The review spans the background reading at two minutes, which finds yet another screen.
  tokio::time::sleep_until(start + Duration::from_secs(100)).await;
  h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
  settle().await;
  h.show("t-web", "Running the migrations.");
  tokio::time::sleep(Duration::from_secs(60)).await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains("web: Ada finished"), "{told:?}");
}

// MARK: Watch follow-ups

#[tokio::test(start_paused = true)]
async fn a_watch_follow_up_explains_the_result_of_requested_work_in_and_out_of_a_conversation() {
  for (id, open) in [
    ("xai", true),
    ("xai", false),
    ("openai", true),
    ("openai", false),
    ("meta", true),
    ("meta", false),
  ] {
    let mut h = crew(id).await;
    let voice = h.talk().await;
    send_to_web(&voice).await;
    h.show("t-web", "Reading the login form.");
    sweep().await;
    h.show("t-web", RESULT);
    let told = if open {
      h.updates.send(vec![REPORT.to_owned()]).unwrap();
      told_after(&voice, 0).await
    } else {
      h.session.stop().await;
      let voice = announce(&mut h, REPORT).await;
      told_after(&voice, 0).await
    };
    assert_explained(&told);
    assert!(
      !told[0].contains("Reading the login form."),
      "{id}: the screen as of the report, not the cached one: {told:?}"
    );
    assert!(
      !told[0].contains("Screen of "),
      "{id}: no other agent's screen: {told:?}"
    );
    let lines = h.session.chat_state().borrow().lines.clone();
    assert!(
      !lines.iter().any(|line| line.text.contains(QUESTION)),
      "{id}: {lines:?}"
    );
  }
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_was_read_is_explained_without_inventing_a_request() {
  let mut h = crew("xai").await;
  let voice = h.talk().await;
  user_asks(&voice, "What is web doing?");
  call(&voice, "read", "read_agent", &json!({"agent": "web", "about": ["web"]}));
  settle().await;
  assistant_says(&voice, "It is fixing the login form.");
  h.show("t-web", RESULT);
  h.updates.send(vec![REPORT.to_owned()]).unwrap();
  let told = told_after(&voice, 0).await;
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains(QUESTION), "{told:?}");
  assert!(!told[0].contains(REQUEST), "{told:?}");
}

#[tokio::test(start_paused = true)]
async fn news_of_an_agent_nobody_worked_with_stays_brief_however_often_it_is_told() {
  let mut h = crew("xai").await;
  let voice = h.talk().await;
  send_to_web(&voice).await;
  h.show("t-web", RESULT);
  for (told, update) in ["api: Ben finished.", "api: Ben finished again."]
    .into_iter()
    .enumerate()
  {
    h.updates.send(vec![update.to_owned()]).unwrap();
    assert_brief(&told_after(&voice, told).await, &format!("- {update}"));
    assistant_says(&voice, "Ben finished in api.");
    settle().await;
  }
}

#[tokio::test(start_paused = true)]
async fn an_overview_does_not_make_later_news_long() {
  let mut h = crew("xai").await;
  let voice = h.talk().await;
  user_asks(&voice, "How is everyone?");
  call(&voice, "all", "check_agents", &json!({"about": ["web", "api"]}));
  tokio::time::sleep(Duration::from_secs(2)).await;
  assistant_says(&voice, "Web and api are working.");
  h.show("t-web", RESULT);
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  assert_brief(&told_after(&voice, 0).await, "- web: Ada finished.");
}

#[tokio::test(start_paused = true)]
async fn only_the_exact_agent_worked_with_is_explained() {
  let mut h = crew("xai").await;
  let voice = h.talk().await;
  send_to_web(&voice).await;
  h.show("t-web", RESULT);
  h.show("t-web-Cache", "Rebuilt the cache layer.");
  let other = "web: Ben {Cache} finished.";
  h.updates.send(vec![other.to_owned()]).unwrap();
  let told = told_after(&voice, 0).await;
  assert_brief(&told, "- web: Ben");
  assert!(!told[0].contains("Rebuilt the cache layer."), "{told:?}");
  assistant_says(&voice, "Ben finished in web.");
  settle().await;

  h.updates.send(vec![other.to_owned(), REPORT.to_owned()]).unwrap();
  let told = told_after(&voice, 1).await;
  assert_explained(&told);
  assert!(told[0].contains("- web: Ben"), "{told:?}");
  assert!(!told[0].contains("Rebuilt the cache layer."), "{told:?}");
}

#[tokio::test(start_paused = true)]
async fn a_screen_that_is_empty_or_never_read_does_not_hold_the_news() {
  for hangs in [false, true] {
    let mut h = crew("xai").await;
    let voice = h.talk().await;
    send_to_web(&voice).await;
    {
      let mut agents = h.agents.lock().unwrap();
      if hangs {
        agents.read_delay = Duration::from_secs(3_600);
      } else {
        agents.screens.insert("t-web".to_owned(), None);
      }
    }
    h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    let told = follow_ups(&voice);
    assert_eq!(told.len(), 1, "hangs: {hangs}: {told:?}");
    assert!(told[0].contains("- web: Ada finished."), "{told:?}");
    assert!(told[0].contains(REQUEST), "the request is still known: {told:?}");
  }
}

#[tokio::test(start_paused = true)]
async fn a_huge_screen_is_cut_to_its_end() {
  let mut h = crew("xai").await;
  let voice = h.talk().await;
  send_to_web(&voice).await;
  h.show("t-web", &format!("{}{RESULT}", "An older line.\n".repeat(20_000)));
  h.updates.send(vec![REPORT.to_owned()]).unwrap();
  let told = told_after(&voice, 0).await;
  assert_explained(&told);
  let length = told[0].chars().count();
  assert!(length < 20_000, "{length}");
}

#[tokio::test(start_paused = true)]
async fn a_reset_forgets_the_request_and_the_work_even_while_its_screen_is_read() {
  for reading in [false, true] {
    let mut h = crew("xai").await;
    let voice = h.talk().await;
    send_to_web(&voice).await;
    h.show("t-web", RESULT);
    if reading {
      h.agents.lock().unwrap().read_delay = Duration::from_secs(20);
      h.updates.send(vec![REPORT.to_owned()]).unwrap();
      settle().await;
    }
    h.session.reset_context().await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    let fresh = h.providers.last();
    assert_eq!(h.providers.opened().len(), 2, "reading: {reading}");
    assert_quiet(&h, &fresh);
    let known = given(&fresh);
    assert!(!known.contains(REQUEST), "reading: {reading}: {known}");
    assert!(
      digest_section(&fresh.setup.instructions).is_some(),
      "what the agents do is not personal: {known}"
    );

    h.agents.lock().unwrap().read_delay = Duration::ZERO;
    h.updates.send(vec!["web: Ada finished again.".to_owned()]).unwrap();
    assert_brief(&told_after(&fresh, 0).await, "- web: Ada finished again.");
  }
}

#[tokio::test(start_paused = true)]
async fn a_new_conversation_starts_from_the_work_the_last_one_asked_for() {
  let mut h = crew("xai").await;
  let voice = h.talk().await;
  send_to_web(&voice).await;
  h.session.stop().await;
  h.show("t-web", RESULT);
  sweep().await;
  let digests = h.providers.digests().len();
  let next = h.talk().await;
  settle().await;
  let known = given(&next);
  for detail in [REQUEST, QUESTION] {
    assert!(known.contains(detail), "{detail}: {known}");
  }
  assert_eq!(h.providers.digests().len(), digests, "from what was already read");
  assert_eq!(follow_ups(&next), Vec::<String>::new());
  assert_eq!(texts(&next), Vec::<String>::new());
}
