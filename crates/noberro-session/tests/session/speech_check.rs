use noberro_session::provider::SpeechCheck;

use super::*;

const LIGHTS: &str = "home__lights";

fn check(provider: &FakeProvider, check: SpeechCheck) {
  provider.emit(ProviderEvent::SpeechCheck(check));
}

/// An accepted utterance, as a provider that checks speech reports it.
fn accepted(provider: &FakeProvider, words: &str) {
  check(provider, SpeechCheck::Directed);
  user_asks(provider, words);
}

fn answered(provider: &FakeProvider, id: &str) -> bool {
  provider
    .sent()
    .iter()
    .any(|sent| matches!(sent, Sent::Output { call_id, .. } if call_id == id))
}

fn refused(provider: &FakeProvider, id: &str) -> bool {
  output(provider, id).starts_with("Not run")
}

/// How often the person was told that a check failed since the last look.
fn warnings(h: &mut Harness) -> usize {
  std::iter::from_fn(|| h.events.try_recv().ok())
    .filter(|event| matches!(event, SessionEvent::Notice(text) if text.contains("speech check failed")))
    .count()
}

/// A change that first has to find its agent.
fn set_timer(provider: &FakeProvider, id: &str) {
  call(
    provider,
    id,
    "set_timer",
    &json!({"agent": "web", "minutes": 5, "reason": "Check the build."}),
  );
}

#[tokio::test(start_paused = true)]
async fn a_check_holds_only_changes_and_room_speech_releases_them_without_an_interruption() {
  let (device, mic) = audio();
  let mut h = harness(Options {
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  let voice = h.talk().await;
  accepted(&voice, "Turn on the lights.");
  settle().await;
  let flushes = *device.flushes.lock().unwrap();
  warnings(&mut h);

  check(&voice, SpeechCheck::Pending);
  call(&voice, "change", LIGHTS, &json!({}));
  call(&voice, "read", "recent_updates", &json!({}));
  voice.emit(ProviderEvent::Audio(vec![0; 480]));
  voice.emit(ProviderEvent::TurnDone);
  settle().await;
  assert!(answered(&voice, "read") && !answered(&voice, "change"));
  assert_eq!(*device.played.lock().unwrap(), 480, "playback goes on");

  check(&voice, SpeechCheck::Room);
  settle().await;
  assert!(output(&voice, "change").starts_with("on"));
  assert_eq!(*device.flushes.lock().unwrap(), flushes);
  assert_eq!(h.session.chat_state().borrow().lines.len(), 1);
  assert_eq!(warnings(&mut h), 0);
}

#[tokio::test(start_paused = true)]
async fn an_accepted_request_replaces_held_changes_and_pending_lookups() {
  let mut h = harness(Options::default());
  let voice = h.talk().await;
  accepted(&voice, "Turn on the lights and check web in five minutes.");
  settle().await;
  // Queued together: the new request arrives while the timer still looks for its agent.
  set_timer(&voice, "lookup");
  check(&voice, SpeechCheck::Pending);
  call(&voice, "held", LIGHTS, &json!({}));
  accepted(&voice, "Only the lights in the kitchen.");
  call(&voice, "fresh", LIGHTS, &json!({}));
  settle().await;
  assert!(refused(&voice, "lookup") && refused(&voice, "held"));
  assert!(output(&voice, "fresh").starts_with("on"));
  assert_eq!(warnings(&mut h), 0);
}

#[tokio::test(start_paused = true)]
async fn a_failed_check_refuses_changes_through_a_reconnect_until_the_person_speaks_or_types() {
  for typed in [false, true] {
    let mut h = harness(Options::default());
    let voice = h.talk().await;
    accepted(&voice, "Check web in five minutes.");
    settle().await;
    set_timer(&voice, "lookup");
    check(&voice, SpeechCheck::Pending);
    settle().await;
    assert!(!answered(&voice, "lookup"), "the finished lookup waits for the check");
    warnings(&mut h);
    check(&voice, SpeechCheck::Unclear);
    call(&voice, "sibling", LIGHTS, &json!({}));
    call(&voice, "read", "recent_updates", &json!({}));
    settle().await;
    assert!(refused(&voice, "lookup") && refused(&voice, "sibling"));
    assert!(!refused(&voice, "read"));
    assert_eq!(warnings(&mut h), 1);

    // Room speech and work nobody asked for lift nothing.
    check(&voice, SpeechCheck::Pending);
    call(&voice, "room", LIGHTS, &json!({}));
    check(&voice, SpeechCheck::Room);
    voice.emit(ProviderEvent::Working(true));
    voice.emit(ProviderEvent::Working(false));
    voice.emit(ProviderEvent::Closed(Some("dropped".to_owned())));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(voice.connect_times().len(), 2);
    call(&voice, "reconnected", LIGHTS, &json!({}));
    settle().await;
    assert!(refused(&voice, "room") && refused(&voice, "reconnected"));

    if typed {
      h.session.send_text("Turn on the lights.".to_owned()).await;
    } else {
      accepted(&voice, "Turn on the lights.");
    }
    call(&voice, "asked", LIGHTS, &json!({}));
    settle().await;
    assert!(output(&voice, "asked").starts_with("on"), "typed: {typed}");
    assert_eq!(warnings(&mut h), 0);
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_ends_during_a_check_leaves_its_changes_refused() {
  let mut h = harness(Options::default());
  let voice = h.talk().await;
  accepted(&voice, "Turn on the lights.");
  check(&voice, SpeechCheck::Pending);
  call(&voice, "held", LIGHTS, &json!({}));
  voice.emit(ProviderEvent::Closed(None));
  tokio::time::sleep(Duration::from_secs(5)).await;
  call(&voice, "later", LIGHTS, &json!({}));
  settle().await;
  assert!(refused(&voice, "held") && refused(&voice, "later"));
  assert_eq!(warnings(&mut h), 1);
}

#[tokio::test(start_paused = true)]
async fn a_directed_utterance_without_an_answer_refuses_older_changes_and_says_nothing() {
  let mut h = harness(Options::default());
  let voice = h.talk().await;
  accepted(&voice, "Turn on the lights.");
  settle().await;
  check(&voice, SpeechCheck::Pending);
  call(&voice, "held", LIGHTS, &json!({}));
  check(&voice, SpeechCheck::Directed);
  call(&voice, "continued", LIGHTS, &json!({}));
  settle().await;
  assert!(refused(&voice, "held") && refused(&voice, "continued"));
  assert_eq!(h.session.chat_state().borrow().lines.len(), 1);
  assert_eq!(warnings(&mut h), 0);
}

#[tokio::test(start_paused = true)]
async fn a_typed_request_replaces_changes_held_for_an_undecided_check() {
  let mut h = harness(Options::default());
  let voice = h.talk().await;
  accepted(&voice, "Turn on the lights.");
  check(&voice, SpeechCheck::Pending);
  call(&voice, "held", LIGHTS, &json!({}));
  settle().await;
  h.session.send_text("Leave them off.".to_owned()).await;
  check(&voice, SpeechCheck::Room);
  settle().await;
  assert!(refused(&voice, "held"));
}
