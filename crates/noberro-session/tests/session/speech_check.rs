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

// MARK: Playback during a check

/// First samples that tell chunks apart: the answer being played, the start of a new answer sent ahead of the verdict,
/// and the rest of it.
const OLD: i16 = 1;
const PREVIEW: i16 = 2;
const REST: i16 = 3;

/// One second of audio starting with `first`.
fn second(first: i16) -> Vec<i16> {
  vec![first; 24_000]
}

/// The assistant answers the first question with four seconds of audio, `heard` samples of them played. With `done`
/// its response has ended, as it does well before the audio has played.
async fn answering(done: bool, heard: u64) -> (Harness, Arc<FakeAudio>, Arc<FakeProvider>) {
  let (device, mic) = audio();
  device.hear(0);
  let mut h = harness(Options {
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  let voice = h.talk().await;
  accepted(&voice, "How is web?");
  voice.emit(ProviderEvent::AssistantDelta(ANSWER.to_owned()));
  voice.emit(ProviderEvent::Audio(vec![OLD; 96_000]));
  if done {
    voice.emit(ProviderEvent::TurnDone);
  }
  settle().await;
  device.hear(heard);
  warnings(&mut h);
  (h, device, voice)
}

fn lines(h: &Harness) -> Vec<String> {
  h.session
    .chat_state()
    .borrow()
    .lines
    .iter()
    .map(|line| line.text.clone())
    .collect()
}

/// What the next connection is told was said, once everything played has been heard.
async fn told_after_a_drop(h: &mut Harness, device: &FakeAudio, voice: &FakeProvider) -> Record {
  device.hear_all();
  voice.emit(ProviderEvent::Closed(None));
  reconnected(h).await;
  latest_record(voice)
}

/// Entry `at` of the record is `text`, marked as interrupted after `chars` characters: what had been heard of it.
fn assert_cut_at(record: &Record, at: usize, text: &str, chars: usize) {
  let (role, answer) = said(record)[at];
  assert_eq!(role, Role::Assistant);
  let (heard, _) = answer
    .split_once(" [interrupted here")
    .unwrap_or_else(|| panic!("no interruption: {answer}"));
  assert!(chars > 0 && chars < text.chars().count());
  assert_eq!(heard, text.chars().take(chars).collect::<String>().trim_end());
}

/// The last `Spoken` count of `line` within 300 ms, in which no other line is reported.
async fn spoken_on(h: &mut Harness, line: u64) -> usize {
  let deadline = Instant::now() + Duration::from_millis(300);
  let mut last = None;
  while let Ok(Ok(event)) = tokio::time::timeout_at(deadline, h.events.recv()).await {
    if let SessionEvent::Spoken { line: on, chars } = event {
      assert_eq!(on, line, "only the new answer advances");
      last = Some(chars);
    }
  }
  last.expect("the new answer advances")
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_replaces_an_open_one_is_followed_and_marked_on_its_own_line() {
  const NEXT: &str = "The api agent merged its change this morning and now waits for a review before it is released.";
  // The first answer never gets its turn end, and the provider sends no onset, check or preview.
  let (mut h, device, voice) = answering(false, 24_000).await;
  let first = *spoken(&mut h, Duration::from_millis(300)).await.last().unwrap();
  voice.emit(ProviderEvent::UserSpeechStarted);
  voice.emit(ProviderEvent::UserSpeechStopped);
  voice.emit(ProviderEvent::UserTranscript("And the api?".to_owned()));
  voice.emit(ProviderEvent::AssistantDelta(NEXT.to_owned()));
  let started = h
    .until(
      Duration::from_secs(1),
      |event| matches!(event, SessionEvent::Transcript(line) if line.text == NEXT),
    )
    .await;
  let SessionEvent::Transcript(line) = started else {
    panic!("matched above");
  };
  voice.emit(ProviderEvent::Audio(vec![REST; 96_000]));
  settle().await;

  // The first answer's 96 000 samples count as passed: the next one starts there.
  device.hear(96_000 + 24_000);
  let early = spoken_on(&mut h, line.id).await;
  device.hear(96_000 + 48_000);
  let later = spoken_on(&mut h, line.id).await;
  assert!(0 < early && early < later, "{early}, then {later}");

  user_asks(&voice, "Stop there.");
  settle().await;
  assert_eq!(device.kept(), Vec::<i16>::new());
  let record = told_after_a_drop(&mut h, &device, &voice).await;
  assert_eq!(said(&record).len(), 5);
  assert_cut_at(&record, 1, ANSWER, first);
  assert_cut_at(&record, 3, NEXT, later);
}

#[tokio::test(start_paused = true)]
async fn interrupting_a_preview_before_its_words_arrive_keeps_only_the_heard_part_in_memory() {
  let (mut h, device, voice) = answering(true, 96_000).await;
  voice.emit(ProviderEvent::SpeechOnset);
  check(&voice, SpeechCheck::Pending);
  voice.emit(ProviderEvent::PreviewAudio(vec![PREVIEW; 96_000]));
  settle().await;
  device.hear(96_000 + 24_000);
  voice.emit(ProviderEvent::SpeechOnset);
  accepted(&voice, "And the api?");
  voice.emit(ProviderEvent::AssistantDelta(ANSWER.to_owned()));
  voice.emit(ProviderEvent::TurnDone);
  voice.emit(ProviderEvent::SpeechIgnored);
  settle().await;
  assert_eq!(device.kept(), Vec::<i16>::new());
  let record = told_after_a_drop(&mut h, &device, &voice).await;
  let (_, answer) = said(&record)[3];
  let (heard, _) = answer.split_once(" [interrupted here").unwrap();
  assert!(!heard.is_empty() && heard.len() < ANSWER.len() / 2, "{answer}");
  assert!(ANSWER.starts_with(heard));
}

#[tokio::test(start_paused = true)]
async fn an_onset_cuts_the_answer_before_any_check_and_a_rejected_one_brings_nothing_back() {
  for (done, verdict) in [
    (false, SpeechCheck::Room),
    (true, SpeechCheck::Room),
    (false, SpeechCheck::Unclear),
    (true, SpeechCheck::Unclear),
  ] {
    let (mut h, device, voice) = answering(done, 24_000).await;
    let heard = *spoken(&mut h, Duration::from_millis(300)).await.last().unwrap();
    let flushes = *device.flushes.lock().unwrap();
    voice.emit(ProviderEvent::SpeechOnset);
    settle().await;
    assert_eq!(*device.flushes.lock().unwrap(), flushes + 1, "done: {done}");
    assert!(device.kept().is_empty(), "done: {done}");
    assert_ne!(device.muted(), Some(true), "the person is still heard");

    check(&voice, SpeechCheck::Pending);
    settle().await;
    assert_eq!(h.session.phase(), Phase::Thinking);
    voice.emit(ProviderEvent::PreviewAudio(second(PREVIEW)));
    settle().await;
    assert_eq!(device.kept(), [PREVIEW], "played before the verdict");

    check(&voice, verdict);
    if !done {
      voice.emit(ProviderEvent::TurnDone);
    }
    settle().await;
    assert!(device.kept().is_empty(), "{verdict:?}, done: {done}");
    assert_ne!(h.session.phase(), Phase::Thinking, "{verdict:?}, done: {done}");
    assert_eq!(warnings(&mut h), usize::from(verdict == SpeechCheck::Unclear));
    assert_eq!(lines(&h), ["How is web?", ANSWER]);

    let record = told_after_a_drop(&mut h, &device, &voice).await;
    assert_eq!(said(&record).len(), 2, "no rejected turn");
    assert_cut_at(&record, 1, ANSWER, heard);
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn a_request_over_an_answer_cuts_it_once_and_keeps_the_audio_sent_ahead() {
  for done in [false, true] {
    let (mut h, device, voice) = answering(done, 24_000).await;
    let heard = *spoken(&mut h, Duration::from_millis(300)).await.last().unwrap();
    let flushes = *device.flushes.lock().unwrap();
    voice.emit(ProviderEvent::SpeechOnset);
    check(&voice, SpeechCheck::Pending);
    call(&voice, "held", LIGHTS, &json!({}));
    voice.emit(ProviderEvent::PreviewAudio(second(PREVIEW)));
    settle().await;
    assert_eq!(device.kept(), [PREVIEW]);
    assert!(!answered(&voice, "held"));
    assert_eq!(lines(&h), ["How is web?", ANSWER], "no words before the verdict");

    accepted(&voice, "And the api?");
    voice.emit(ProviderEvent::AssistantDelta("The api is fine.".to_owned()));
    voice.emit(ProviderEvent::Audio(second(REST)));
    voice.emit(ProviderEvent::TurnDone);
    settle().await;
    assert_eq!(device.kept(), [PREVIEW, REST], "done: {done}");
    assert_eq!(
      *device.flushes.lock().unwrap(),
      flushes + 1,
      "cut at the onset, not again"
    );
    assert!(refused(&voice, "held"));
    assert_eq!(lines(&h), ["How is web?", ANSWER, "And the api?", "The api is fine."]);

    let record = told_after_a_drop(&mut h, &device, &voice).await;
    assert_cut_at(&record, 1, ANSWER, heard);
    assert_eq!(
      said(&record)[2..],
      [(Role::User, "And the api?"), (Role::Assistant, "The api is fine.")]
    );
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn an_answer_sent_ahead_after_silence_plays_at_once_and_stops_unless_it_was_asked_for() {
  for verdict in [SpeechCheck::Directed, SpeechCheck::Room, SpeechCheck::Unclear] {
    let (mut h, device, voice) = answering(true, 96_000).await;
    voice.emit(ProviderEvent::SpeechOnset);
    check(&voice, SpeechCheck::Pending);
    settle().await;
    assert_eq!(h.session.phase(), Phase::Thinking);
    let flushes = *device.flushes.lock().unwrap();
    voice.emit(ProviderEvent::PreviewAudio(second(PREVIEW)));
    settle().await;
    assert_eq!(device.kept().last(), Some(&PREVIEW), "played before the verdict");

    if verdict == SpeechCheck::Directed {
      accepted(&voice, "And the api?");
      voice.emit(ProviderEvent::AssistantDelta("The api is fine.".to_owned()));
      voice.emit(ProviderEvent::Audio(second(REST)));
      voice.emit(ProviderEvent::TurnDone);
      settle().await;
      assert!(device.kept().ends_with(&[PREVIEW, REST]));
      assert_eq!(
        *device.flushes.lock().unwrap(),
        flushes,
        "the accepted answer is not cut"
      );
      device.hear_all();
      assert_eq!(
        spoken(&mut h, Duration::from_millis(300)).await.last(),
        Some(&"The api is fine.".len()),
        "its text follows its audio to the end"
      );
    } else {
      check(&voice, verdict);
      settle().await;
      assert!(device.kept().is_empty(), "{verdict:?}");
      assert_ne!(h.session.phase(), Phase::Thinking, "{verdict:?}");
      assert_eq!(lines(&h), ["How is web?", ANSWER], "{verdict:?}");
      let record = told_after_a_drop(&mut h, &device, &voice).await;
      assert_eq!(
        said(&record),
        [(Role::User, "How is web?"), (Role::Assistant, ANSWER)],
        "{verdict:?}: the earlier answer was heard to its end"
      );
    }
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn a_check_without_an_onset_leaves_the_answer_playing_until_a_request_is_accepted() {
  let (_h, device, voice) = answering(true, 24_000).await;
  let flushes = *device.flushes.lock().unwrap();
  check(&voice, SpeechCheck::Pending);
  settle().await;
  assert_eq!(device.kept(), [OLD]);
  assert_eq!(*device.flushes.lock().unwrap(), flushes);
  accepted(&voice, "And the api?");
  settle().await;
  assert_eq!(device.kept(), Vec::<i16>::new());
}

#[tokio::test(start_paused = true)]
async fn withdrawn_audio_stops_at_once_while_the_changes_still_wait_for_the_verdict() {
  let (h, device, voice) = answering(true, 24_000).await;
  voice.emit(ProviderEvent::SpeechOnset);
  check(&voice, SpeechCheck::Pending);
  call(&voice, "held", LIGHTS, &json!({}));
  voice.emit(ProviderEvent::PreviewAudio(second(PREVIEW)));
  settle().await;
  assert_eq!(device.kept(), [PREVIEW]);
  voice.emit(ProviderEvent::DiscardPreview);
  settle().await;
  assert_eq!(device.kept(), Vec::<i16>::new());
  assert!(!answered(&voice, "held"), "withdrawn audio is no verdict");
  check(&voice, SpeechCheck::Room);
  settle().await;
  assert!(output(&voice, "held").starts_with("on"));
  assert_eq!(lines(&h), ["How is web?", ANSWER]);
}

#[tokio::test(start_paused = true)]
async fn ignored_speech_brings_no_audio_back_and_decides_nothing() {
  let (h, device, voice) = answering(true, 24_000).await;
  voice.emit(ProviderEvent::SpeechOnset);
  voice.emit(ProviderEvent::SpeechIgnored);
  settle().await;
  assert!(device.kept().is_empty(), "the answer stays cut");
  assert_ne!(h.session.phase(), Phase::Thinking, "nothing is under way");

  check(&voice, SpeechCheck::Pending);
  call(&voice, "held", LIGHTS, &json!({}));
  voice.emit(ProviderEvent::SpeechOnset);
  voice.emit(ProviderEvent::SpeechIgnored);
  settle().await;
  assert_eq!(h.session.phase(), Phase::Thinking, "the check goes on");
  assert!(!answered(&voice, "held"));
  assert_eq!(lines(&h), ["How is web?", ANSWER]);
}

#[tokio::test(start_paused = true)]
async fn speech_that_never_gets_a_verdict_permits_nothing_and_leaves_the_next_answer_audible() {
  for pending in [false, true] {
    let (h, device, voice) = answering(true, 24_000).await;
    voice.emit(ProviderEvent::SpeechOnset);
    if pending {
      check(&voice, SpeechCheck::Pending);
      call(&voice, "held", LIGHTS, &json!({}));
    }
    tokio::time::sleep(Duration::from_secs(35)).await;
    assert!(device.kept().is_empty(), "the old answer stays cut; pending: {pending}");
    h.session.send_text("And the api?".to_owned()).await;
    settle().await;
    voice.emit(ProviderEvent::Audio(second(REST)));
    settle().await;
    assert_eq!(device.kept(), [REST], "pending: {pending}");
    assert!(
      !voice
        .sent()
        .iter()
        .any(|sent| matches!(sent, Sent::Output { output, .. } if output.starts_with("on"))),
      "no verdict is no permission"
    );
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn a_drop_or_typed_text_during_a_check_leaves_only_the_next_answer_audible() {
  for typed in [false, true] {
    let (mut h, device, voice) = answering(true, 24_000).await;
    voice.emit(ProviderEvent::SpeechOnset);
    check(&voice, SpeechCheck::Pending);
    voice.emit(ProviderEvent::PreviewAudio(second(PREVIEW)));
    settle().await;
    if typed {
      h.session.send_text("And the api?".to_owned()).await;
    } else {
      voice.emit(ProviderEvent::Closed(None));
      reconnected(&mut h).await;
    }
    voice.emit(ProviderEvent::Audio(second(REST)));
    settle().await;
    assert_eq!(device.kept(), [REST], "typed: {typed}");
    h.session.shutdown().await;
  }
}
