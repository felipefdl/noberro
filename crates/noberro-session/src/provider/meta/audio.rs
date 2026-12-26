//! The microphone's way to Muse, which reads it at playback speed.

use std::collections::VecDeque;
use std::time::Duration;

use crate::audio::Pcm;

pub(super) const FRAME: usize = 960;
pub(super) const PERIOD: Duration = Duration::from_millis(40);
/// More waiting audio than the microphone's own jitter explains.
const BEHIND: usize = 4 * FRAME;

/// Words said while a connection opened arrive in one burst of up to thirty seconds. Muse transcribed six seconds
/// of speech sent at four times playback speed, so the queue empties at twice that speed and adds no lasting delay.
#[derive(Default)]
pub(super) struct Microphone(VecDeque<i16>);

impl Microphone {
  pub(super) fn push(&mut self, pcm: Pcm) -> Result<(), String> {
    if self.0.len() + pcm.len() > 32 * 24_000 {
      return Err("Muse could not keep up with the microphone.".to_owned());
    }
    self.0.extend(pcm);
    Ok(())
  }

  /// How many frames to send in this [`PERIOD`].
  pub(super) fn due(&self) -> usize {
    1 + usize::from(self.0.len() > BEHIND)
  }

  /// The next frame, or silence: the stream never pauses.
  pub(super) fn frame(&mut self) -> [i16; FRAME] {
    // Skip digital silence, but keep 600 ms of it for the server's turn detector.
    if self.0.len() > 16 * FRAME {
      let silent = self.0.iter().take_while(|&&sample| sample == 0).count();
      self.0.drain(..silent.saturating_sub(15 * FRAME));
    }
    let mut frame = [0; FRAME];
    let taken = FRAME.min(self.0.len());
    for (dst, sample) in frame.iter_mut().zip(self.0.drain(..taken)) {
      *dst = sample;
    }
    frame
  }
}
