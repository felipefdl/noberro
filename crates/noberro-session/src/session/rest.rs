//! Hold the first words through voice startup and a resting connection's wake. Release the bounded
//! pre-roll and everything from the first word on, in order, once the provider accepts audio.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::audio::{Pcm, SAMPLE_RATE};
use crate::provider::VoiceProvider;

/// Samples in a second of microphone audio.
const SECOND: usize = 24_000;
const _: () = assert!(SAMPLE_RATE == 24_000);
/// Audio held before the first word while resting, in samples: half a second.
const PRE_ROLL: usize = SECOND / 2;
/// Most audio held from the first word on, in samples (thirty seconds); the oldest goes first.
const HOLD_MAX: usize = SECOND * 30;
/// How often hearing the person is reported while they speak.
const HEARD_EVERY: Duration = Duration::from_secs(1);

/// Where the microphone goes: the provider in use, and whether its audio is held for the next connection.
#[derive(Clone, Default)]
pub(super) struct Feed {
  pub provider: Option<Arc<dyn VoiceProvider>>,
  pub hold: bool,
  /// A kept-open device can miss the intermediate idle state when two watch updates coalesce.
  session: u64,
}

impl Feed {
  pub(super) fn detach(&mut self) {
    self.session += 1;
    self.provider = None;
    self.hold = false;
  }
}

/// Feeds microphone chunks to the provider, or holds them while `feed` says so. `heard` is called when a chunk has a
/// non-zero sample (the audio crate's speech gate sends digital silence between words), at most once a second.
pub(super) async fn feed_microphone(
  mut mic: mpsc::Receiver<Pcm>,
  mut feed: watch::Receiver<Feed>,
  heard: impl Fn() + Send + 'static,
) {
  let mut held = Held::default();
  let mut session = feed.borrow().session;
  let mut reported: Option<Instant> = None;
  loop {
    let chunk = tokio::select! {
      changed = feed.changed() => {
        if changed.is_err() {
          return;
        }
        None
      }
      chunk = mic.recv() => match chunk {
        Some(chunk) => Some(chunk),
        None => return,
      }
    };
    let now = feed.borrow_and_update().clone();
    if session != now.session {
      held.release(None);
      session = now.session;
      reported = None;
    }
    // A live chunk can win the select just as Ready arrives. The held audio still goes first.
    if !now.hold {
      held.release(now.provider.as_deref());
    }
    let Some(chunk) = chunk else { continue };
    let speech = chunk.iter().any(|sample| *sample != 0);
    if speech && reported.is_none_or(|at| at.elapsed() >= HEARD_EVERY) {
      reported = Some(Instant::now());
      heard();
    }
    if now.hold {
      held.push(chunk, speech);
    } else if let Some(provider) = now.provider {
      provider.send_audio(chunk);
    }
  }
}

/// Audio held until the provider is ready.
#[derive(Default)]
struct Held {
  chunks: VecDeque<Pcm>,
  samples: usize,
  /// A word has been heard: everything from it on is kept, up to [`HOLD_MAX`].
  speech: bool,
}

impl Held {
  fn push(&mut self, chunk: Pcm, speech: bool) {
    self.speech |= speech;
    let limit = if self.speech { HOLD_MAX } else { PRE_ROLL };
    self.samples += chunk.len();
    self.chunks.push_back(chunk);
    while self.samples > limit {
      let Some(oldest) = self.chunks.pop_front() else {
        break;
      };
      self.samples -= oldest.len();
    }
  }

  /// Sends everything held to `provider` in order (or drops it without one) and starts over.
  fn release(&mut self, provider: Option<&dyn VoiceProvider>) {
    if self.chunks.is_empty() {
      return;
    }
    tracing::debug!(
      ms = self.samples * 1000 / SECOND,
      sent = provider.is_some(),
      "held microphone audio released"
    );
    for chunk in self.chunks.drain(..) {
      if let Some(provider) = provider {
        provider.send_audio(chunk);
      }
    }
    self.samples = 0;
    self.speech = false;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn chunk(value: i16) -> Pcm {
    vec![value; 480]
  }

  #[test]
  fn silence_keeps_half_a_second_and_speech_keeps_thirty_seconds() {
    let mut held = Held::default();
    for _ in 0..100 {
      held.push(chunk(0), false);
    }
    assert_eq!(held.samples, PRE_ROLL, "the last half second of silence");
    held.push(chunk(1), true);
    for _ in 0..2_000 {
      held.push(chunk(0), false);
    }
    assert_eq!(
      held.samples, HOLD_MAX,
      "thirty seconds from the word on, the oldest dropped"
    );
    assert!(held.speech);
  }
}
