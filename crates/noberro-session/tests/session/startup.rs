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
  h.session.talk().await;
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
    h.session.talk().await;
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
