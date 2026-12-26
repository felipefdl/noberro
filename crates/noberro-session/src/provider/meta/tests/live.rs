//! Conversations through the running client, judged by what reaches the sockets, the backend, and the session.

use serde_json::{Value, json};

use super::super::Command;
use super::rig::{LATE, Rig, Seen, call, cut, delta, done, exchanges, message, request};
use crate::provider::{FunctionSpec, ProviderEvent, ProviderTool, ToolUpdate};

/// A typed request whose backend called `read_agent` and is waiting for the result.
async fn working(rig: &mut Rig, words: &str, id: &str) -> usize {
  rig.typed(words);
  let post = rig.post(words).await;
  rig.answer(post, &json!([call(id)]));
  rig.called(id).await;
  post
}

fn is_closed(seen: &Seen) -> bool {
  matches!(seen, Seen::Event(ProviderEvent::Closed(_)))
}

#[tokio::test]
async fn delegated_work_reports_to_the_response_that_asked_for_it() {
  let mut rig = Rig::open().await;
  let speaker = rig.speaks("Which tests failed?").await;
  // The acknowledgement is in the session's record before the request reaches the backend.
  rig.say(speaker, delta("Let me check."));
  rig.say(
    speaker,
    json!({"type": "conversation.delegation.created", "delegation_id": "d1"}),
  );
  let first = rig.post("Which tests failed?").await;
  rig.say(speaker, done("completed"));
  rig.answer(first, &json!([call("c1")]));
  rig.called("c1").await;
  rig.output("c1", "parser: 3 failures");
  let second = rig.post("Which tests failed?").await;
  let results: Vec<&Value> = rig.body(second)["input"]
    .as_array()
    .unwrap()
    .iter()
    .filter(|item| item["type"] == "function_call_output")
    .collect();
  assert_eq!(
    results,
    [&json!({"type": "function_call_output", "call_id": "c1", "output": "parser: 3 failures"})]
  );
  rig.answer(second, &json!([message("Three parser tests failed.")]));

  let report = rig.reading("Three parser tests failed.").await;
  assert_eq!(rig.connection(report), speaker);
  assert_eq!(rig.item(report)["delegation_id"], "d1");
  rig.say(speaker, done("completed"));
  rig.turn_done(report).await;
  assert_eq!((rig.posts(), rig.calls()), (2, 1));
}

#[tokio::test]
async fn a_correction_over_a_report_takes_along_what_was_heard_and_what_was_done() {
  let mut rig = Rig::open().await;
  working(&mut rig, "Check the tests.", "c1").await;
  rig.output("c1", "parser: 3 failures");
  let post = rig.post("Check the tests.").await;
  rig.answer(
    post,
    &json!([message("Three parser tests failed. I can rerun them all.")]),
  );
  let report = rig.reading("Three parser tests failed.").await;
  let speaker = rig.connection(report);
  rig.say(speaker, delta("Three parser tests failed. I can"));
  rig
    .event(ProviderEvent::AssistantDelta(
      "Three parser tests failed. I can".to_owned(),
    ))
    .await;
  rig.will_have_heard("Three parser [interrupted here]");

  // Muse cancels its reply before it reports the speech.
  rig.say(speaker, cut());
  rig.say(speaker, delta(LATE));
  assert_eq!(rig.speaks("Only rerun the first.").await, speaker);
  rig.say(
    speaker,
    json!({"type": "conversation.delegation.created", "delegation_id": "d1"}),
  );
  let correction = rig.post("Only rerun the first.").await;
  rig.say(speaker, done("completed"));
  let body = rig.body(correction);
  let heard = ("assistant", "Three parser [interrupted here]");
  assert!(exchanges(body).contains(&heard), "{body:#}");
  assert!(!body.to_string().contains("I can"), "{body:#}");
  assert!(body.to_string().contains("parser: 3 failures"), "{body:#}");

  rig.answer(correction, &json!([message("The first one passes now.")]));
  let report = rig.reading("The first one passes now.").await;
  assert_eq!(
    (rig.connection(report), &rig.item(report)["delegation_id"]),
    (speaker, &json!("d1"))
  );
  rig.say(rig.connection(report), done("completed"));
  rig.turn_done(report).await;
  let late = ProviderEvent::AssistantDelta(LATE.to_owned());
  assert_eq!(rig.count(|seen| matches!(seen, Seen::Event(e) if *e == late)), 0);
  assert_eq!((rig.posts(), rig.calls()), (3, 1));
}

#[tokio::test]
async fn a_question_asked_before_the_work_began_does_not_cancel_it() {
  let mut rig = Rig::open().await;
  let speaker = rig.speaks("Tell atlas to run the tests.").await;
  rig.say(
    speaker,
    json!({"type": "conversation.delegation.created", "delegation_id": "d1"}),
  );
  let first = rig.post("Tell atlas to run the tests.").await;
  rig.say(speaker, cut());
  rig.speaks("Which branch is web on?").await;
  rig.say(
    speaker,
    json!({"type": "conversation.delegation.created", "delegation_id": "d2"}),
  );
  let second = rig.post("Which branch is web on?").await;
  assert!(rig.abandoned(first));
  let asked = request(rig.body(second));
  assert!(
    asked.contains(r#""unfinished":["Tell atlas to run the tests."]"#),
    "{asked}"
  );
  assert!(asked.contains(r#""called":[]"#), "{asked}");
  rig.say(speaker, done("completed"));
  rig.answer(second, &json!([message("Tests are running. Web is on marigold.")]));
  let report = rig.reading("Web is on marigold.").await;
  rig.say(speaker, done("completed"));
  rig.turn_done(report).await;

  // It was dealt with once.
  rig.typed("Thanks.");
  let next = rig.post("Thanks.").await;
  assert_eq!(request(rig.body(next)), "Thanks.");
}

#[tokio::test]
async fn a_remark_the_speaker_answers_itself_only_delays_the_work() {
  let mut rig = Rig::open().await;
  working(&mut rig, "Ask atlas for a report.", "c1").await;
  let speaker = rig.speaks("Nice weather today.").await;
  rig.say(speaker, delta("It is."));
  rig.say(speaker, done("completed"));
  let resumed = rig.post("Ask atlas for a report.").await;
  let asked = request(rig.body(resumed));
  // The call is out already, and only its result is missing.
  assert!(asked.contains(r#""called":[["read_agent","{}"]]"#), "{asked}");
  assert!(asked.contains(r#""voice_model":"It is.""#), "{asked}");
  rig.answer(resumed, &json!([message("Atlas has your question.")]));
  let report = rig.reading("Atlas has your question.").await;
  rig.say(speaker, done("completed"));
  rig.turn_done(report).await;
  assert_eq!((rig.posts(), rig.calls()), (2, 1));
}

#[tokio::test]
async fn a_promise_the_speaker_kept_to_itself_reaches_the_backend_once() {
  let mut rig = Rig::open().await;
  let speaker = rig.speaks("Restart the parser agent.").await;
  rig.say(speaker, delta("On it."));
  rig.say(speaker, done("completed"));
  let judged = rig.promise(true).await;
  let post = rig.post("Restart the parser agent.").await;
  assert!(post > judged);
  rig.answer(post, &json!([message("It is running again.")]));
  let report = rig.reading("It is running again.").await;
  rig.say(rig.connection(report), done("completed"));
  rig.turn_done(report).await;
  assert_eq!(rig.posts(), 1);
}

/// The person asks something else while a promise is being checked, and the speaker hands that over. The answer to it
/// is read out before or after the verdict. Returns when that turn's last reply ended.
async fn asks_during_a_check(rig: &mut Rig, spoken: Value, broken: bool, verdict_first: bool) -> usize {
  let speaker = rig.speaks("Restart the parser agent.").await;
  rig.say(speaker, delta("On it, I will"));
  rig.say(speaker, spoken);
  let check = rig.checking().await;
  rig.speaks("Which branch is web on?").await;
  rig.say(
    speaker,
    json!({"type": "conversation.delegation.created", "delegation_id": "d1"}),
  );
  rig.say(speaker, done("completed"));
  // It does not wait for the verdict, which says nothing about it.
  let post = rig.post("Which branch is web on?").await;
  assert_eq!(request(rig.body(post)), "Which branch is web on?");
  let verdict = json!({"needed": broken});
  if verdict_first {
    rig.verdict(check, &verdict);
    rig.quiet().await;
  }
  rig.answer(post, &json!([message("Web is on marigold.")]));
  let report = rig.reading("Web is on marigold.").await;
  rig.say(speaker, done("completed"));
  rig.quiet().await;
  assert_eq!(rig.posts(), 1 + usize::from(verdict_first && broken));
  if !verdict_first {
    rig.verdict(check, &verdict);
  }
  report
}

#[tokio::test]
async fn a_promise_outlives_a_question_asked_while_it_is_checked() {
  for (spoken, verdict_first) in [
    (done("completed"), true),
    (done("completed"), false),
    (cut(), true),
    (cut(), false),
  ] {
    let mut rig = Rig::open().await;
    asks_during_a_check(&mut rig, spoken, true, verdict_first).await;
    let post = rig.post("Restart the parser agent.").await;
    let asked = request(rig.body(post));
    assert!(
      asked.contains(r#""unfinished":["Restart the parser agent."]"#),
      "{asked}"
    );
    assert!(asked.contains(r#""voice_model":"Web is on marigold.""#), "{asked}");
  }
}

#[tokio::test]
async fn a_request_the_speaker_had_answered_is_not_brought_up_again() {
  for verdict_first in [true, false] {
    let mut rig = Rig::open().await;
    let report = asks_during_a_check(&mut rig, done("completed"), false, verdict_first).await;
    rig.turn_done(report).await;
    rig.quiet().await;
    assert_eq!(rig.posts(), 1);
  }
}

#[tokio::test]
async fn new_speech_does_not_hold_back_a_request() {
  let mut rig = Rig::open().await;
  let speaker = rig.speaks("Tell atlas to run the tests.").await;
  rig.say(
    speaker,
    json!({"type": "conversation.delegation.created", "delegation_id": "d1"}),
  );
  rig.say(speaker, json!({"type": "input_audio_buffer.speech_started"}));
  rig.post("Tell atlas to run the tests.").await;

  let mut rig = Rig::open().await;
  let speaker = rig.connection(0);
  rig.say(speaker, json!({"type": "input_audio_buffer.speech_started"}));
  rig.event(ProviderEvent::SpeechOnset).await;
  rig.typed("Which branch is web on?");
  rig.post("Which branch is web on?").await;
}

/// The person makes a remark while `c1` is out, and the speaker answers it. Returns the request that goes on.
async fn goes_on_after_a_remark(rig: &mut Rig, unfinished: &str) -> usize {
  let speaker = rig.speaks("Nice weather today.").await;
  rig.say(speaker, delta("It is."));
  rig.say(speaker, done("completed"));
  let resumed = rig.post(unfinished).await;
  let asked = request(rig.body(resumed));
  assert!(asked.contains(r#""called":[["read_agent","{}"]]"#), "{asked}");
  resumed
}

#[tokio::test]
async fn a_recovery_cut_short_keeps_its_request_and_its_calls() {
  let mut rig = Rig::open().await;
  let speaker = rig.speaks("Restart the parser agent.").await;
  rig.say(speaker, delta("On it."));
  rig.say(speaker, done("completed"));
  rig.promise(true).await;
  let recovery = rig.post("Restart the parser agent.").await;
  rig.answer(recovery, &json!([call("c1")]));
  rig.called("c1").await;
  goes_on_after_a_remark(&mut rig, r#""unfinished":["Restart the parser agent."]"#).await;
}

#[tokio::test]
async fn a_call_answered_with_the_placeholder_is_still_out() {
  let mut rig = Rig::open().await;
  working(&mut rig, "Ask atlas for a report.", "c1").await;
  rig.command(Command::Output(
    "c1".to_owned(),
    crate::prompts::DEFERRED_OUTPUT.to_owned(),
  ));
  rig.post("Ask atlas for a report.").await;
  let resumed = goes_on_after_a_remark(&mut rig, r#""unfinished":["Ask atlas for a report."]"#).await;

  // Once a turn has dealt with it, it is not brought up again.
  rig.answer(resumed, &json!([message("Atlas has your question.")]));
  rig.reading("Atlas has your question.").await;
  rig.typed("Thanks.");
  let next = rig.post("Thanks.").await;
  assert_eq!(request(rig.body(next)), "Thanks.");
}

#[tokio::test]
async fn an_announcement_does_not_settle_the_work_a_remark_stopped() {
  let mut rig = Rig::open().await;
  working(&mut rig, "Ask atlas for a report.", "c1").await;
  rig.command(Command::FollowUp("[Automatic] The build finished.".to_owned()));
  let speaker = rig.speaks("Nice weather today.").await;
  rig.say(speaker, delta("It is."));
  rig.say(speaker, done("completed"));
  let news = rig.post("The build finished.").await;
  rig.answer(news, &json!([message("Your build is done.")]));
  rig.reading("Your build is done.").await;
  rig.say(speaker, done("completed"));
  rig.post(r#""unfinished":["Ask atlas for a report."]"#).await;
}

#[tokio::test]
async fn a_request_waits_for_a_speaker_that_can_report_it() {
  let mut rig = Rig::open().await;
  rig.refuse();
  rig.typed("Rename the branch.");
  rig.lost().await;
  assert_eq!(rig.posts(), 0);

  rig.connect().await;
  let first = rig.post("Rename the branch.").await;
  rig.answer(first, &json!([call("c1")]));
  rig.called("c1").await;
  rig.output("c1", "renamed");
  let second = rig.post("Rename the branch.").await;
  rig.answer(second, &json!([message("The branch has its new name.")]));
  let report = rig.reading("The branch has its new name.").await;
  rig.say(rig.connection(report), done("completed"));
  rig.turn_done(report).await;
  assert_eq!((rig.posts(), rig.calls()), (2, 1));
}

#[tokio::test]
async fn a_lost_connection_goes_on_from_the_tool_result_without_repeating_the_request() {
  let mut rig = Rig::open().await;
  let post = working(&mut rig, "Rename the branch.", "c1").await;
  let speaker = rig.connection(rig.opened_before(post));
  rig.hang_up(speaker);
  rig.lost().await;

  rig.connect().await;
  rig.output("c1", "renamed to parser-fix");
  let resumed = rig.post("renamed to parser-fix").await;
  assert!(request(rig.body(resumed)).contains("read_agent"));
  rig.answer(resumed, &json!([message("The branch has its new name.")]));
  let report = rig.reading("The branch has its new name.").await;
  rig.say(rig.connection(report), done("completed"));
  rig.turn_done(report).await;
  assert_eq!((rig.posts(), rig.calls()), (2, 1));
}

#[tokio::test]
async fn a_typed_correction_abandons_the_request_it_replaces() {
  let mut rig = Rig::open().await;
  rig.typed("Deploy to production.");
  let first = rig.post("Deploy to production.").await;
  rig.typed("Deploy to staging instead.");
  let second = rig.post("Deploy to staging instead.").await;
  assert!(rig.abandoned(first));
  let earlier = ("user", "Deploy to production.");
  assert!(exchanges(rig.body(second)).contains(&earlier));
  assert!(rig.opened_before(second) > first);

  rig.answer(second, &json!([message("Staging is up.")]));
  let report = rig.reading("Staging is up.").await;
  rig.say(rig.connection(report), done("completed"));
  rig.turn_done(report).await;
  assert_eq!(rig.posts(), 2);
}

#[tokio::test]
async fn a_tool_that_ends_the_turn_leaves_room_for_the_next_request() {
  let mut rig = Rig::open().await;
  let post = working(&mut rig, "Go to sleep.", "c1").await;
  rig.command(Command::End("c1".to_owned(), "done".to_owned()));
  rig.turn_done(post).await;
  rig.command(Command::FollowUp("[Automatic] The build finished.".to_owned()));
  let next = rig.post("The build finished.").await;
  rig.answer(next, &json!([message("Your build is done.")]));
  rig.reading("Your build is done.").await;
  assert_eq!((rig.posts(), rig.calls()), (2, 1));
}

#[tokio::test]
async fn new_capabilities_reach_the_backend_and_the_speaker_together() {
  let tool = |name: &str| {
    ProviderTool::Function(FunctionSpec {
      name: name.to_owned(),
      description: "Look at it.".to_owned(),
      parameters: json!({}),
    })
  };
  let update = |name: &str, policy: &str| {
    Command::Update(ToolUpdate {
      tools: vec![tool(name)],
      instructions: policy.to_owned(),
      voice_instructions: Some(policy.to_owned()),
    })
  };
  let mut rig = Rig::open().await;
  rig.command(update("old_tool", "Old policy."));
  rig.command(update("new_tool", "New policy."));
  // The change alone replaces the speaker: nobody has asked for anything yet.
  let opened = rig.offered("`new_tool`").await;
  let session = rig.session(opened).to_string();
  assert!(session.contains("New policy."), "{session}");
  assert!(
    !session.contains("old_tool") && !session.contains("Old policy."),
    "{session}"
  );

  rig.command(Command::FollowUp("[Automatic] The build finished.".to_owned()));
  let post = rig.post("The build finished.").await;
  assert_eq!(rig.opened_before(post), opened);
  let body = rig.body(post);
  assert_eq!(body["tools"].as_array().unwrap().len(), 1);
  assert_eq!(body["tools"][0]["name"], "new_tool");
  assert!(body["instructions"].as_str().unwrap().starts_with("New policy."));
}

#[tokio::test]
async fn a_rejected_event_is_reported_without_its_prose_and_ends_nothing() {
  let mut rig = Rig::open().await;
  let opened = rig.offered("").await;
  let speaker = rig.connection(opened);
  rig.say(
    speaker,
    json!({"type": "error", "error": {
      "type": "invalid_request_error",
      "param": "item.content",
      "message": "Cannot read: the private words",
    }}),
  );
  let error = rig.error("item.content").await;
  assert!(!error.contains("private"), "{error}");

  rig.quiet().await;
  rig.speaks("How is the build?").await;
  assert_eq!(rig.count(is_closed), 0);
}
