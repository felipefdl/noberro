//! What the person says before the first connection is ready.

use super::*;

/// Like the real provider, the fake takes audio only once its connection is ready.
fn ready(provider: &FakeProvider) {
  provider.connected.store(true, Ordering::SeqCst);
  provider.emit(ProviderEvent::Ready);
}

#[tokio::test(start_paused = true)]
async fn words_spoken_while_connecting_wait_for_ready_and_go_before_live_audio() {
  let (device, mic) = audio();
  let h = harness(Options {
    audio: Some((device, mic.clone())),
    list_delay: Duration::from_secs(1),
    ..Options::default()
  });
  let mut events = h.session.events();
  h.providers.mode.store(SILENT, Ordering::SeqCst);
  h.session.talk(Surface::Computer).await;
  settle().await;
  assert!(h.providers.opened().is_empty(), "the tools are still being listed");
  mic_chunk(&mic, 1).await;
  tokio::time::sleep(Duration::from_secs(2)).await;

  let provider = h.providers.last();
  mic_chunk(&mic, 2).await;
  mic_chunk(&mic, 3).await;
  settle().await;
  assert!(provider.audio().is_empty(), "nothing before the connection is ready");
  assert_eq!(
    phases_and_notices(&mut events),
    [SessionEvent::Phase(Phase::Connecting)]
  );

  ready(&provider);
  mic_chunk(&mic, 100).await;
  settle().await;
  mic_chunk(&mic, 101).await;
  settle().await;
  assert_eq!(
    provider.audio(),
    [(true, 1), (true, 2), (true, 3), (true, 100), (true, 101)],
    "each chunk once, in the order it was said"
  );
  assert_eq!(phases_and_notices(&mut events), [SessionEvent::Phase(Phase::Listening)]);
}

#[tokio::test(start_paused = true)]
async fn words_held_for_a_session_that_never_connected_do_not_reach_the_next_one() {
  for stopped in [true, false] {
    let mut config = base_config();
    // The same microphone stays open from one session to the next.
    config.audio.keep_ready = true;
    let (mut h, _device, mic) = with_microphone(config);
    h.providers
      .mode
      .store(if stopped { SILENT } else { REFUSE }, Ordering::SeqCst);
    h.session.talk(Surface::Computer).await;
    settle().await;
    for word in 1..=3 {
      mic_chunk(&mic, word).await;
    }
    settle().await;
    let failed = h.providers.last();
    if stopped {
      h.session.stop().await;
    } else {
      h.until(Duration::from_secs(120), |event| {
        matches!(event, SessionEvent::Phase(Phase::Error(_)))
      })
      .await;
    }
    mic_chunk(&mic, 50).await;
    settle().await;
    assert!(failed.audio().is_empty(), "stopped: {stopped}");

    h.providers.mode.store(READY, Ordering::SeqCst);
    let provider = h.talk().await;
    mic_chunk(&mic, 100).await;
    settle().await;
    assert_eq!(provider.audio(), [(true, 100)], "stopped: {stopped}");
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn a_silent_first_connection_is_replaced_and_the_held_words_follow() {
  let (device, mic) = audio();
  let h = harness(Options {
    audio: Some((device, mic.clone())),
    list_delay: Duration::from_secs(1),
    ..Options::default()
  });
  h.providers.mode.store(SILENT, Ordering::SeqCst);
  h.session.talk(Surface::Computer).await;
  settle().await;
  mic_chunk(&mic, 1).await;
  tokio::time::sleep(Duration::from_secs(2)).await;
  let provider = h.providers.last();
  let connecting = provider.connect_times()[0];
  mic_chunk(&mic, 2).await;
  // This connection never reports `Closed` on its own, not even when it is dropped.
  let (unheard, _) = mpsc::unbounded_channel();
  let late = std::mem::replace(&mut provider.connects.lock().unwrap()[0].1, unheard);
  h.providers.mode.store(READY, Ordering::SeqCst);

  // The second spent listing the tools does not count.
  tokio::time::sleep_until(connecting + Duration::from_millis(9_900)).await;
  assert_eq!(h.session.phase(), Phase::Connecting);
  assert!(!provider.sent().contains(&Sent::Disconnect));
  tokio::time::sleep_until(connecting + Duration::from_millis(10_100)).await;
  assert_eq!(h.session.phase(), Phase::Reconnecting);
  assert!(provider.sent().contains(&Sent::Disconnect));

  let _ = late.send(ProviderEvent::Ready);
  mic_chunk(&mic, 3).await;
  settle().await;
  assert_eq!(h.session.phase(), Phase::Reconnecting, "too late to count");
  assert_eq!(provider.audio(), [], "a late Ready released the held words");
  assert_eq!(provider.connect_times().len(), 1, "the backoff comes first");

  tokio::time::sleep_until(connecting + Duration::from_millis(11_100)).await;
  assert_eq!(h.session.phase(), Phase::Listening);
  let _ = late.send(ProviderEvent::Closed(None));
  mic_chunk(&mic, 100).await;
  // Past the deadline of the second connection too.
  tokio::time::sleep(Duration::from_secs(11)).await;
  assert_eq!(h.session.phase(), Phase::Listening);
  assert_eq!(provider.connect_times().len(), 2);
  assert_eq!(h.providers.opened().len(), 1, "the same conversation goes on");
  assert_eq!(
    provider.audio(),
    [(true, 1), (true, 2), (true, 3), (true, 100)],
    "each chunk once, in the order it was said"
  );
}

#[tokio::test(start_paused = true)]
async fn text_typed_while_connecting_does_not_lift_the_deadline() {
  let h = harness(Options::default());
  h.providers.mode.store(SILENT, Ordering::SeqCst);
  h.session.talk(Surface::Computer).await;
  settle().await;
  let provider = h.providers.last();
  let connecting = provider.connect_times()[0];
  h.session.send_text("How is web?".to_owned()).await;
  tokio::time::sleep_until(connecting + Duration::from_millis(9_900)).await;
  assert_eq!(h.session.phase(), Phase::Thinking);
  tokio::time::sleep_until(connecting + Duration::from_millis(10_100)).await;
  assert_eq!(h.session.phase(), Phase::Reconnecting);
  h.providers.mode.store(READY, Ordering::SeqCst);
  tokio::time::sleep_until(connecting + Duration::from_millis(11_100)).await;
  assert_eq!(provider.connect_times().len(), 2);
  assert_eq!(
    texts(&provider),
    ["How is web?"],
    "the provider keeps the request for the next connection"
  );
}

#[tokio::test(start_paused = true)]
async fn a_first_connection_ready_before_the_deadline_stays_open_past_it() {
  let h = harness(Options::default());
  h.providers.mode.store(SILENT, Ordering::SeqCst);
  h.session.talk(Surface::Computer).await;
  settle().await;
  let provider = h.providers.last();
  tokio::time::sleep(Duration::from_secs(9)).await;
  ready(&provider);
  tokio::time::sleep(Duration::from_secs(3)).await;
  assert_eq!(h.session.phase(), Phase::Listening);
  assert!(!provider.sent().contains(&Sent::Disconnect));
  assert_eq!(provider.connect_times().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_typed_chat_waits_past_the_voice_deadline() {
  let h = harness(Options::default());
  let state = h.session.chat_state();
  h.providers.mode.store(SILENT, Ordering::SeqCst);
  h.session
    .chat("Which one is blocked?".to_owned(), Surface::Computer)
    .await
    .unwrap();
  settle().await;
  let chat = h.providers.chat();
  tokio::time::sleep(Duration::from_secs(15)).await;
  assert!(state.borrow().busy);
  assert_eq!(h.session.phase(), Phase::Idle);
  assert!(!chat.sent().contains(&Sent::Disconnect));
  ready(&chat);
  settle().await;
  assert_eq!(texts(&chat), ["Which one is blocked?"]);
  assert_eq!(chat.connect_times().len(), 1);
}
