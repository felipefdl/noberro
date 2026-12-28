use super::*;

const LIGHTS: &str = "home__lights";

/// A change that first has to find its agent.
fn set_timer(provider: &FakeProvider, id: &str, agent: &str) {
  call(
    provider,
    id,
    "set_timer",
    &json!({"agent": agent, "minutes": 5, "reason": "Check the build."}),
  );
}

// MARK: Calls

#[tokio::test(start_paused = true)]
async fn calls_made_before_during_and_after_a_new_request_all_run_once() {
  const FIRST: &str = "Check web in five minutes and have it run the tests.";
  const SECOND: &str = "Have api run them too, and turn on the lights.";
  for (delegated, typed) in [(false, false), (false, true), (true, false), (true, true)] {
    let case = format!("delegated: {delegated}, typed: {typed}");
    let mut h = with_send_message(base_config());
    let voice = h.talk().await;
    // The timer is still looking for its agent when the next request comes.
    h.agents.lock().unwrap().lookup_delay = Duration::from_secs(1);
    user_asks(&voice, FIRST);
    if delegated {
      voice.emit(ProviderEvent::Working(true));
    }
    set_timer(&voice, "timer", "web");
    call(
      &voice,
      "web",
      "send_message",
      &json!({"agent": "web", "text": "Run the tests."}),
    );
    settle().await;
    if typed {
      h.session.send_text(SECOND.to_owned()).await;
    } else {
      voice.emit(ProviderEvent::UserSpeechStarted);
    }
    call(&voice, "during", LIGHTS, &json!({}));
    if !typed {
      voice.emit(ProviderEvent::UserSpeechStopped);
      voice.emit(ProviderEvent::UserTranscript(SECOND.to_owned()));
    }
    call(&voice, "after", LIGHTS, &json!({}));
    call(
      &voice,
      "api",
      "send_message",
      &json!({"agent": "api", "text": "Run the tests."}),
    );
    tokio::time::sleep(Duration::from_secs(3)).await;

    for (id, done) in [
      ("timer", "Timer set for the omp agent in web "),
      ("web", "Sent."),
      ("during", "on"),
      ("after", "on"),
      ("api", "Sent."),
    ] {
      let result = output(&voice, id);
      assert!(result.starts_with(done), "{case}: {id}: {result}");
    }
    let answered = voice
      .sent()
      .iter()
      .filter(|sent| matches!(sent, Sent::Output { .. }))
      .count();
    assert_eq!(answered, 5, "{case}: each call is answered once");
    assert_eq!(lines(&h), [FIRST, SECOND], "{case}");
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn unanswered_speech_stays_in_the_chat_and_every_call_around_it_runs() {
  for delegated in [false, true] {
    let mut h = harness(Options::default());
    let voice = h.talk().await;
    user_asks(&voice, "Check web in five minutes and turn on the lights.");
    if delegated {
      voice.emit(ProviderEvent::Working(true));
    }
    set_timer(&voice, "lookup", "web");
    voice.emit(ProviderEvent::SpeechOnset);
    call(&voice, "during", LIGHTS, &json!({}));
    settle().await;
    assert!(
      output(&voice, "during").starts_with("on"),
      "it runs before the speech ends"
    );
    voice.emit(ProviderEvent::UserRecord("Pass the salt.".to_owned()));
    voice.emit(ProviderEvent::SpeechIgnored);
    call(&voice, "after", LIGHTS, &json!({}));
    settle().await;
    assert!(
      output(&voice, "lookup").starts_with("Timer set for "),
      "delegated: {delegated}"
    );
    assert!(output(&voice, "after").starts_with("on"), "delegated: {delegated}");
    if delegated {
      assert_eq!(h.session.phase(), Phase::Thinking, "the work goes on");
    }
    assert_eq!(
      lines(&h),
      ["Check web in five minutes and turn on the lights.", "Pass the salt."]
    );
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn a_connection_lost_during_speech_leaves_the_next_request_free_to_act() {
  let mut h = harness(Options::default());
  let voice = h.talk().await;
  user_asks(&voice, "Check web in five minutes.");
  set_timer(&voice, "lookup", "t-stuck");
  voice.emit(ProviderEvent::SpeechOnset);
  voice.emit(ProviderEvent::Closed(None));
  reconnected(&mut h).await;
  user_asks(&voice, "Turn on the lights.");
  call(&voice, "fresh", LIGHTS, &json!({}));
  settle().await;
  assert!(output(&voice, "fresh").starts_with("on"));
}

// MARK: Updates

#[tokio::test(start_paused = true)]
async fn an_update_waits_from_the_onset_to_a_pause_after_the_speech_and_is_told_once() {
  let ignored: &[ProviderEvent] = &[ProviderEvent::SpeechIgnored];
  let accepted: &[ProviderEvent] = &[ProviderEvent::UserSpeechStarted, ProviderEvent::UserSpeechStopped];
  // With `overlap`, an earlier utterance is accepted while newer speech goes on.
  for (overlap, end) in [(false, ignored), (false, accepted), (true, ignored), (true, accepted)] {
    let case = format!("overlap: {overlap}, end: {end:?}");
    let mut h = watching(base_config()).await;
    let voice = h.talk().await;
    voice.emit(ProviderEvent::SpeechOnset);
    tokio::time::sleep(Duration::from_secs(1)).await;
    h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
    tokio::time::sleep(Duration::from_secs(10)).await;
    if overlap {
      voice.emit(ProviderEvent::SpeechOnset);
      voice.emit(ProviderEvent::UserSpeechStarted);
      call(&voice, "during", LIGHTS, &json!({}));
      settle().await;
      assert!(output(&voice, "during").starts_with("on"), "calls do not wait; {case}");
      tokio::time::sleep(Duration::from_secs(10)).await;
    }
    assert_eq!(follow_ups(&voice), Vec::<String>::new(), "still speaking; {case}");

    for event in end {
      voice.emit(event.clone());
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(follow_ups(&voice), Vec::<String>::new(), "no pause yet; {case}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let told = follow_ups(&voice);
    assert_eq!(told.len(), 1, "{case}");
    assert!(told[0].contains("- web: Ada finished."), "{case}");
    tokio::time::sleep(Duration::from_secs(15)).await;
    assert_eq!(follow_ups(&voice).len(), 1, "told once; {case}");
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn an_update_waits_for_a_pause_after_a_connection_lost_during_unaccepted_speech() {
  let mut h = watching(base_config()).await;
  let voice = h.talk().await;
  voice.emit(ProviderEvent::SpeechOnset);
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
  let lost = Instant::now();
  voice.emit(ProviderEvent::Closed(None));
  reconnected(&mut h).await;
  tokio::time::sleep_until(lost + Duration::from_secs(5)).await;
  assert_eq!(follow_ups(&voice), Vec::<String>::new());
  tokio::time::sleep_until(lost + Duration::from_secs(7)).await;
  assert_eq!(follow_ups(&voice).len(), 1, "the lost speech holds nothing back");
}

#[tokio::test(start_paused = true)]
async fn a_deferred_result_has_its_own_answer_before_watch_in_either_arrival_order() {
  for update_at in [6500, 7500] {
    let mut h = harness(Options {
      tools: vec![FakeTool {
        name: "build_status",
        delay: Duration::from_secs(7),
        output: "The build passed.",
      }],
      ..Options::default()
    });
    h.session.set_watch(true).await;
    h.phase(Phase::Watching).await;
    let voice = h.talk().await;
    user_asks(&voice, "Did the build pass?");
    call(&voice, "build", "build_status", &json!({}));
    voice.emit(ProviderEvent::TurnDone);
    settle().await;
    // The deferred acknowledgement is waiting for a reply as the result and news arrive.
    voice.waiting_for_reply.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(update_at)).await;
    assert_eq!(output(&voice, "build"), DEFERRED_OUTPUT);
    h.updates.send(vec!["api: Deployment paused.".to_owned()]).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let sent = follow_ups(&voice);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("The build passed."));
    assert!(!sent[0].contains("Deployment paused."));

    assistant_says(&voice, "Your build passed.");
    settle().await;
    voice.waiting_for_reply.store(false, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(follow_ups(&voice), sent);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let told = follow_ups(&voice);
    assert_eq!(told.len(), 2);
    assert!(told[1].contains("Deployment paused."));
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn an_update_waits_for_the_tool_confirmation_and_six_seconds_after_playback() {
  let (device, mic) = audio();
  device.hear(0);
  let mut h = harness(Options {
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  h.session.set_watch(true).await;
  h.phase(Phase::Watching).await;
  let voice = h.talk().await;
  user_asks(&voice, "Turn on the lights.");
  call(&voice, "lights", LIGHTS, &json!({}));
  voice.emit(ProviderEvent::TurnDone);
  settle().await;
  assert!(output(&voice, "lights").starts_with("on"));
  voice.waiting_for_reply.store(true, Ordering::SeqCst);
  h.updates.send(vec!["web: Build finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(8)).await;
  assert!(follow_ups(&voice).is_empty(), "the confirmation has not started");

  voice.emit(ProviderEvent::AssistantDelta("The lights are on.".to_owned()));
  voice.emit(ProviderEvent::Audio(second(START)));
  voice.emit(ProviderEvent::TurnDone);
  settle().await;
  voice.waiting_for_reply.store(false, Ordering::SeqCst);
  tokio::time::sleep(Duration::from_secs(7)).await;
  assert!(follow_ups(&voice).is_empty(), "audio is still queued");
  device.hear_all();
  tokio::time::sleep(Duration::from_secs(5)).await;
  assert!(
    follow_ups(&voice).is_empty(),
    "the pause starts at the last audible word"
  );
  tokio::time::sleep(Duration::from_secs(2)).await;
  let told = follow_ups(&voice);
  assert_eq!(told.len(), 1);
  assert!(told[0].contains("Build finished."));
}

#[tokio::test(start_paused = true)]
async fn unmuting_before_rest_does_not_revive_an_unfinished_utterance() {
  let mut h = watching(base_config()).await;
  let voice = h.talk().await;
  voice.emit(ProviderEvent::SpeechOnset);
  settle().await;
  h.session.set_muted(true).await;
  tokio::time::sleep(Duration::from_secs(1)).await;
  h.session.set_muted(false).await;
  h.updates.send(vec!["web: Build finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(4)).await;
  assert_eq!(follow_ups(&voice), Vec::<String>::new());
  tokio::time::sleep(Duration::from_secs(2)).await;
  assert_eq!(follow_ups(&voice).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn speech_cut_off_by_a_mute_holds_back_neither_updates_nor_the_rest() {
  let mut h = watching(base_config()).await;
  let voice = h.talk().await;
  voice.emit(ProviderEvent::SpeechOnset);
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
  h.session.set_muted(true).await;
  tokio::time::sleep(Duration::from_secs(5)).await;
  assert_eq!(follow_ups(&voice), Vec::<String>::new());
  tokio::time::sleep(Duration::from_secs(2)).await;
  assert_eq!(follow_ups(&voice).len(), 1);
  assistant_says(&voice, "Ada finished.");
  tokio::time::sleep(Duration::from_secs(30)).await;
  assert!(rested(&voice));

  // The speech went with that connection: open again, the microphone does not bring it back.
  h.session.set_muted(false).await;
  h.session.send_text("How is api?".to_owned()).await;
  settle().await;
  assistant_says(&voice, "It is fine.");
  h.updates.send(vec!["api: Ben is blocked.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
  assert_eq!(follow_ups(&voice).len(), 2);
}

// MARK: Playback

/// First samples that tell chunks apart: the answer being played, the start of a new answer, and the rest of it.
const OLD: i16 = 1;
const START: i16 = 2;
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
  user_asks(&voice, "How is web?");
  voice.emit(ProviderEvent::AssistantDelta(ANSWER.to_owned()));
  voice.emit(ProviderEvent::Audio(vec![OLD; 96_000]));
  if done {
    voice.emit(ProviderEvent::TurnDone);
  }
  settle().await;
  device.hear(heard);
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
  // The first answer never gets its turn end, and the provider sends no onset.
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
async fn interrupting_an_answer_before_its_words_arrive_keeps_only_the_heard_part_in_memory() {
  let (mut h, device, voice) = answering(true, 96_000).await;
  voice.emit(ProviderEvent::SpeechOnset);
  voice.emit(ProviderEvent::UserSpeechStarted);
  voice.emit(ProviderEvent::UserSpeechStopped);
  voice.emit(ProviderEvent::Audio(vec![START; 96_000]));
  settle().await;
  device.hear(96_000 + 24_000);
  voice.emit(ProviderEvent::SpeechOnset);
  voice.emit(ProviderEvent::UserTranscript("And the api?".to_owned()));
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
async fn an_onset_cuts_the_answer_at_once_and_ignored_speech_brings_nothing_back() {
  for done in [false, true] {
    let (mut h, device, voice) = answering(done, 24_000).await;
    let heard = *spoken(&mut h, Duration::from_millis(300)).await.last().unwrap();
    let flushes = *device.flushes.lock().unwrap();
    voice.emit(ProviderEvent::SpeechOnset);
    settle().await;
    assert_eq!(*device.flushes.lock().unwrap(), flushes + 1, "done: {done}");
    assert!(device.kept().is_empty(), "done: {done}");
    assert_ne!(device.muted(), Some(true), "the person is still heard");

    voice.emit(ProviderEvent::SpeechIgnored);
    if !done {
      voice.emit(ProviderEvent::TurnDone);
    }
    settle().await;
    assert!(device.kept().is_empty(), "the answer stays cut; done: {done}");
    assert_eq!(h.session.phase(), Phase::Listening, "done: {done}");
    assert_eq!(lines(&h), ["How is web?", ANSWER]);

    let record = told_after_a_drop(&mut h, &device, &voice).await;
    assert_eq!(said(&record).len(), 2, "no turn for ignored speech");
    assert_cut_at(&record, 1, ANSWER, heard);
    h.session.shutdown().await;
  }
}

/// When the words of a request arrive, against the answer to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Words {
  First,
  During,
  AfterTheEnd,
}

#[tokio::test(start_paused = true)]
async fn a_request_over_an_answer_is_answered_at_once_and_comes_before_its_answer_however_late_its_words_are() {
  const REPLY: &str = "The api is fine.";
  for (done, arrive) in [false, true]
    .into_iter()
    .flat_map(|done| [Words::First, Words::During, Words::AfterTheEnd].map(|arrive| (done, arrive)))
  {
    let case = format!("done: {done}, words: {arrive:?}");
    let (mut h, device, voice) = answering(done, 24_000).await;
    let heard = *spoken(&mut h, Duration::from_millis(300)).await.last().unwrap();
    let flushes = *device.flushes.lock().unwrap();
    let words_at = |now: Words| {
      if arrive == now {
        voice.emit(ProviderEvent::UserTranscript("And the api?".to_owned()));
      }
    };
    voice.emit(ProviderEvent::SpeechOnset);
    voice.emit(ProviderEvent::UserSpeechStarted);
    voice.emit(ProviderEvent::UserSpeechStopped);
    words_at(Words::First);
    voice.emit(ProviderEvent::Audio(second(START)));
    settle().await;
    assert_eq!(device.kept(), [START], "played at once; {case}");
    assert_eq!(h.session.phase(), Phase::Speaking, "{case}");
    voice.emit(ProviderEvent::AssistantDelta(REPLY.to_owned()));
    settle().await;
    assert!(lines(&h).iter().any(|line| line == REPLY), "captioned at once; {case}");
    words_at(Words::During);
    voice.emit(ProviderEvent::Audio(second(REST)));
    voice.emit(ProviderEvent::TurnDone);
    settle().await;
    words_at(Words::AfterTheEnd);
    settle().await;
    assert_eq!(device.kept(), [START, REST], "{case}");
    assert_eq!(
      *device.flushes.lock().unwrap(),
      flushes + 1,
      "cut at the onset, not again; {case}"
    );
    device.hear_all();
    assert_eq!(
      spoken(&mut h, Duration::from_millis(300)).await.last(),
      Some(&REPLY.len()),
      "its text follows its audio to the end; {case}"
    );
    assert_eq!(lines(&h), ["How is web?", ANSWER, "And the api?", REPLY], "{case}");

    let record = told_after_a_drop(&mut h, &device, &voice).await;
    assert_cut_at(&record, 1, ANSWER, heard);
    assert_eq!(
      said(&record)[2..],
      [(Role::User, "And the api?"), (Role::Assistant, REPLY)],
      "{case}"
    );
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn speech_that_never_ends_leaves_only_the_next_answer_audible() {
  for typed in [false, true] {
    let (mut h, device, voice) = answering(true, 24_000).await;
    voice.emit(ProviderEvent::SpeechOnset);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(
      device.kept(),
      Vec::<i16>::new(),
      "the old answer stays cut; typed: {typed}"
    );
    if typed {
      h.session.send_text("And the api?".to_owned()).await;
    } else {
      voice.emit(ProviderEvent::Closed(None));
      reconnected(&mut h).await;
    }
    settle().await;
    voice.emit(ProviderEvent::Audio(second(REST)));
    settle().await;
    assert_eq!(device.kept(), [REST], "typed: {typed}");
    h.session.shutdown().await;
  }
}
