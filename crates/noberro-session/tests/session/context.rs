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

/// Everything `provider` holds besides follow-ups: [`given`] and the prompt of every tool update so far.
async fn known_to(provider: &FakeProvider) -> String {
  let mut all = given(provider);
  let mut updates = provider.updates.lock().await;
  while let Ok(update) = updates.try_recv() {
    all.push('\n');
    all.push_str(&update.instructions);
  }
  all
}

/// `told` is one follow-up that relays web's account with none of its terminal text or request, and `provider`
/// already holds both as context for follow-up questions.
/// Returns what the provider holds, since reading its tool updates takes them.
async fn assert_relayed(provider: &FakeProvider, told: &[String]) -> String {
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains("- web: Ada finished."), "{told:?}");
  let known = known_to(provider).await;
  for detail in [REQUEST, "All 12 login tests passed", QUESTION] {
    assert!(!told[0].contains(detail), "{detail}: {told:?}");
    assert!(known.contains(detail), "{detail}: {known}");
  }
  known
}

/// Spoken Watch over web, another agent of the web project whose address starts like web's, and api.
async fn crew(provider: &str) -> Harness {
  let mut config = speech_config();
  provider.clone_into(&mut config.profile.provider);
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

// MARK: Report context

#[tokio::test(start_paused = true)]
async fn starting_new_work_forgets_the_last_report_without_reading_the_new_task() {
  let mut h = harness(Options {
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  review_reports(&mut h, vec![REPORT.to_owned()]).await;
  h.agents.lock().unwrap().started.push(agent("web", "working"));
  h.updates.send(Vec::new()).unwrap();
  tokio::time::sleep(Duration::from_secs(130)).await;
  let voice = h.talk().await;
  assert!(digest_section(&voice.setup.instructions).is_none());
  assert_eq!(h.providers.digests().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_typed_turn_starts_from_the_latest_digest() {
  let mut h = harness(Options {
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  review_reports(&mut h, vec![REPORT.to_owned()]).await;
  h.session
    .chat("How is web?".to_owned(), Surface::Computer)
    .await
    .unwrap();
  settle().await;
  let known = given(&h.providers.chat());
  assert!(known.contains("Login work on web."), "{known}");
  assert!(h.providers.opened().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_closed_agent_loses_its_report_context_before_the_next_conversation() {
  let mut h = harness(Options {
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  review_reports(&mut h, vec![REPORT.to_owned()]).await;
  h.agents.lock().unwrap().listed = vec![agent("api", "working")];
  let provider = h.talk().await;
  assert!(digest_section(&provider.setup.instructions).is_none());
}

#[tokio::test(start_paused = true)]
async fn a_new_assignment_takes_the_old_answer_out_of_an_open_conversation() {
  let mut h = crew("openai").await;
  let voice = h.talk().await;
  send_to_web(&voice).await;
  h.show("t-web", RESULT);
  h.updates.send(vec![REPORT.to_owned()]).unwrap();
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
async fn unrelated_reports_do_not_delay_the_review_of_requested_work() {
  let mut h = with_send_message(base_config());
  let voice = h.talk().await;
  send_to_web(&voice).await;
  let delay = Duration::from_secs(20);
  h.providers
    .answer_updates(TextMode::Slow(delay, update_answer(false, LOGIN_SUMMARY)));
  h.updates
    .send((0..4).map(|n| format!("job{n}: Finished.")).collect())
    .unwrap();
  settle().await;
  h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(35)).await;
  let told = follow_ups(&voice);
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains(&format!("- {LOGIN_SUMMARY}")), "{told:?}");
}

#[tokio::test(start_paused = true)]
async fn an_unrelated_report_is_silent_until_watch_is_on() {
  let mut h = harness(Options {
    config: speech_config(),
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  h.providers
    .answer_updates(TextMode::Answer(update_answer(true, DECISION_SUMMARY)));
  settle().await;
  let provider = h.talk().await;
  h.show("t-web", RESULT);
  h.updates.send(vec![REPORT.to_owned()]).unwrap();
  assert_eq!(
    told_after(&provider, 0).await,
    Vec::<String>::new(),
    "silent with Watch off"
  );
  h.session.set_watch(true).await;
  settle().await;
  h.updates.send(vec!["web: Ada finished again.".to_owned()]).unwrap();
  assert_brief(&told_after(&provider, 0).await, &format!("- {DECISION_SUMMARY}"));
}

// MARK: Watch follow-ups

#[tokio::test(start_paused = true)]
async fn a_followed_agents_news_is_relayed_after_its_work_context_in_and_out_of_a_conversation() {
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
    h.show("t-web", RESULT);
    let (told, heard) = if open {
      h.updates.send(vec![REPORT.to_owned()]).unwrap();
      let told = told_after(&voice, 0).await;
      let sent = voice.sent();
      let news = sent.iter().position(|sent| matches!(sent, Sent::FollowUp(_))).unwrap();
      assert!(
        sent[..news].contains(&Sent::Tools),
        "{id}: the context is published before the news"
      );
      (told, voice.clone())
    } else {
      h.session.stop().await;
      let voice = announce(&mut h, REPORT).await;
      (told_after(&voice, 0).await, voice)
    };
    assert_relayed(&heard, &told).await;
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
async fn an_agent_that_was_read_keeps_its_context_without_inventing_a_request() {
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
  assert!(
    !told[0].contains(QUESTION),
    "the news carries no terminal text: {told:?}"
  );
  let known = known_to(&voice).await;
  assert!(known.contains(QUESTION), "{known}");
  assert!(!known.contains(REQUEST), "{known}");
  assert!(reviews(&h)[0]["request"].is_null());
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
  let known = assert_relayed(&voice, &told).await;
  assert!(
    !known.contains("Rebuilt the cache layer."),
    "only the agent the conversation worked with has context"
  );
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
    assert!(!told[0].contains(REQUEST), "{told:?}");
    let known = known_to(&voice).await;
    assert!(known.contains(REQUEST), "the request is still known: {known}");
  }
}

#[tokio::test(start_paused = true)]
async fn the_review_reads_the_whole_answer_and_the_conversation_keeps_its_newest_part() {
  let mut h = crew("xai").await;
  let voice = h.talk().await;
  send_to_web(&voice).await;
  let screen = format!("{}{RESULT}", "An older line.\n".repeat(20_000));
  h.show("t-web", &screen);
  h.updates.send(vec![REPORT.to_owned()]).unwrap();
  let told = told_after(&voice, 0).await;
  let known = assert_relayed(&voice, &told).await;
  assert_eq!(
    reviews(&h)[0]["terminal"],
    screen,
    "the review reads all the source returned"
  );
  let older = known.matches("An older line.").count();
  assert!((1..2_000).contains(&older), "the context keeps to its budget: {older}");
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
    assert!(!known.contains(QUESTION), "reading: {reading}: {known}");

    h.agents.lock().unwrap().read_delay = Duration::ZERO;
    h.updates.send(vec!["web: Ada finished again.".to_owned()]).unwrap();
    assert_brief(&told_after(&fresh, 0).await, "- web: Ada finished again.");
  }
}

#[tokio::test(start_paused = true)]
async fn a_new_conversation_starts_from_the_work_the_last_one_asked_for() {
  let mut h = harness(Options {
    agents: vec![agent("web", "working")],
    tools: vec![FakeTool {
      name: "send_message",
      delay: Duration::ZERO,
      output: "Sent.",
    }],
    ..Options::default()
  });
  let voice = h.talk().await;
  send_to_web(&voice).await;
  h.session.stop().await;
  h.show("t-web", RESULT);
  h.updates.send(vec![REPORT.to_owned()]).unwrap();
  settle().await;
  assert_eq!(
    notified(&mut h),
    ["web: Ada finished."],
    "the news itself went out as a notification"
  );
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

#[tokio::test(start_paused = true)]
async fn a_check_during_a_review_still_refreshes_the_terminal_context_and_tells_nothing() {
  let mut h = crew("xai").await;
  let voice = h.talk().await;
  send_to_web(&voice).await;
  h.show("t-web", RESULT);
  h.agents.lock().unwrap().read_delay = Duration::from_millis(1_500);
  h.updates.send(vec![REPORT.to_owned()]).unwrap();
  settle().await;
  // The model answers from a check of its own before the report's screen was read.
  user_asks(&voice, "How is web?");
  call(&voice, "check", "check_agents", &json!({"about": ["web"]}));
  tokio::time::sleep(Duration::from_secs(3)).await;
  assistant_says(&voice, "Web fixed the login form.");
  assert_eq!(told_after(&voice, 0).await, Vec::<String>::new());
  assert_eq!(
    h.providers.digests(),
    Vec::<String>::new(),
    "no review of a report the model already answered from"
  );
  let known = h.session.context().await;
  assert!(known.contains(QUESTION), "the read still reached the context: {known}");
}
