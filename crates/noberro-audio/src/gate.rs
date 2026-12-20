//! The speech gate: passes the processed microphone only while someone speaks, so keystrokes, clicks, and other
//! sounds the denoiser lets through never reach the voice model.
//!
//! It is driven by a voice-activity probability per 10 ms frame (the neural denoiser's). Frames wait in a short
//! look-ahead; when speech is detected, the frames already waiting open too, so the start of a word (which the
//! detector recognizes only a few frames in) is kept. A hangover keeps the gate open through word tails and short
//! pauses. Closed, it sends digital silence. Gain changes are ramped, so opening and closing never click.

use std::collections::VecDeque;

use crate::convert::count_f32;

/// One gate frame: 10 ms at 24 kHz.
pub const GATE_FRAME: usize = 240;
/// Frames held back so a detected word opens from before its first detected frame: 100 ms. Voiced word starts reach a
/// confident speech probability within 10-50 ms; fricative and breathy starts (an f, an h, a hum) take 100-200 ms,
/// so 100 ms keeps all but those whole.
pub const LOOKAHEAD: usize = 10;
/// Speech probability that counts as speech when opening. On recordings of real mechanical keyboards the denoiser's
/// probability stays under 0.6 (99.9% of frames under 0.5), while speech frames sit near 1.
const OPEN_PROBABILITY: f32 = 0.7;
/// Frames among the last [`OPEN_WINDOW`] that must reach [`OPEN_PROBABILITY`] to open; one stray frame (a keystroke
/// the detector half-believes) does not.
const OPEN_FRAMES: u32 = 2;
const OPEN_WINDOW: u32 = 3;
/// Speech probability that keeps an open gate open. Not too low: typing right after a sentence must not keep
/// refreshing the hangover.
const KEEP_PROBABILITY: f32 = 0.5;
/// Frames the gate stays open after the last speech frame: 450 ms, so a pause of about 400 ms after a soft word tail
/// does not close it.
const HANGOVER: u32 = 45;
/// Gain ramps, in samples at 24 kHz: 5 ms opening, 20 ms closing.
const ATTACK: usize = 120;
const RELEASE: usize = 480;

/// A frame waiting in the look-ahead and whether it will pass.
#[derive(Debug, Clone)]
struct Pending {
  samples: [f32; GATE_FRAME],
  open: bool,
}

/// The gate's state for one stream.
#[derive(Debug)]
pub struct SpeechGate {
  queue: VecDeque<Pending>,
  /// The last [`OPEN_WINDOW`] frames' "speech" bits, newest lowest.
  recent: u32,
  hang: u32,
  gain: f32,
  out: [f32; GATE_FRAME],
}

impl Default for SpeechGate {
  fn default() -> Self {
    Self {
      queue: VecDeque::with_capacity(LOOKAHEAD + 1),
      recent: 0,
      hang: 0,
      gain: 0.0,
      out: [0.0; GATE_FRAME],
    }
  }
}

impl SpeechGate {
  /// Takes one frame with its speech probability; emits the frame leaving the look-ahead, gated.
  pub fn push(&mut self, frame: &[f32; GATE_FRAME], speech: f32, mut emit: impl FnMut(&[f32])) {
    self.recent = ((self.recent << 1) | u32::from(speech >= OPEN_PROBABILITY)) & ((1 << OPEN_WINDOW) - 1);
    let open = if self.hang > 0 && speech >= KEEP_PROBABILITY || self.recent.count_ones() >= OPEN_FRAMES {
      if self.hang == 0 {
        // Opening: the waiting frames hold the word's start.
        for pending in &mut self.queue {
          pending.open = true;
        }
      }
      self.hang = HANGOVER;
      true
    } else {
      self.hang = self.hang.saturating_sub(1);
      self.hang > 0
    };
    self.queue.push_back(Pending { samples: *frame, open });
    if self.queue.len() <= LOOKAHEAD {
      return;
    }
    let Some(leaving) = self.queue.pop_front() else { return };
    let target = if leaving.open { 1.0 } else { 0.0 };
    let step = if leaving.open {
      1.0 / count_f32(ATTACK)
    } else {
      1.0 / count_f32(RELEASE)
    };
    for (out, &sample) in self.out.iter_mut().zip(&leaving.samples) {
      self.gain = if self.gain < target {
        (self.gain + step).min(target)
      } else {
        (self.gain - step).max(target)
      };
      *out = sample * self.gain;
    }
    emit(&self.out);
  }

  /// Drops everything waiting and closes, as after a mute.
  pub fn reset(&mut self) {
    self.queue.clear();
    self.recent = 0;
    self.hang = 0;
    self.gain = 0.0;
  }
}

/// Speech probabilities waiting for their audio, at most this many frames: 1 s.
const SPEECH_QUEUE: usize = 100;

/// The speech gate fed with blocks of any length, and the speech probabilities of the audio still to come: the
/// detector runs ahead of the audio it judges, so its probabilities wait here for their frames.
#[derive(Debug)]
pub struct Gating {
  gate: SpeechGate,
  frame: [f32; GATE_FRAME],
  filled: usize,
  /// Speech probabilities of the next frames, oldest first.
  speech: VecDeque<f32>,
  last: f32,
}

impl Default for Gating {
  fn default() -> Self {
    Self {
      gate: SpeechGate::default(),
      frame: [0.0; GATE_FRAME],
      filled: 0,
      speech: VecDeque::with_capacity(SPEECH_QUEUE),
      last: 0.0,
    }
  }
}

impl Gating {
  /// Records the speech probability of the next 10 ms of audio.
  #[cfg_attr(
    not(feature = "neural-denoise"),
    expect(dead_code, reason = "only the speech detector calls it")
  )]
  pub fn speech(&mut self, probability: f32) {
    if self.speech.len() == SPEECH_QUEUE {
      self.speech.pop_front();
    }
    self.speech.push_back(probability);
  }

  /// Takes a block of audio; `send` gets the gated audio leaving the look-ahead.
  pub fn push(&mut self, block: &[f32], mut send: impl FnMut(&[f32])) {
    for &sample in block {
      if let Some(slot) = self.frame.get_mut(self.filled) {
        *slot = sample;
      }
      self.filled += 1;
      if self.filled == GATE_FRAME {
        self.filled = 0;
        let probability = self.speech.pop_front().unwrap_or(self.last);
        self.last = probability;
        self.gate.push(&self.frame, probability, &mut send);
      }
    }
  }

  /// Drops everything waiting and closes, as after a mute.
  pub fn reset(&mut self) {
    self.gate.reset();
    self.filled = 0;
    self.speech.clear();
    self.last = 0.0;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Runs frames of constant `value` with the given speech probabilities; returns the output frames' peaks.
  fn run(probabilities: &[f32]) -> Vec<f32> {
    let mut gate = SpeechGate::default();
    let mut peaks = Vec::new();
    for (index, &p) in probabilities.iter().enumerate() {
      let value = count_f32(index + 1) / 1_000.0;
      gate.push(&[value; GATE_FRAME], p, |out| {
        peaks.push(out.iter().fold(0.0f32, |m, s| m.max(s.abs())));
      });
    }
    peaks
  }

  #[test]
  fn output_lags_by_the_lookahead() {
    let peaks = run(&[0.0; 20]);
    assert_eq!(peaks.len(), 20 - LOOKAHEAD);
  }

  #[test]
  fn noise_without_speech_stays_closed() {
    // Lone keystroke-like spikes of speech probability never open it.
    let mut probabilities = vec![0.0; 200];
    for i in (5..200).step_by(7) {
      probabilities[i] = 0.9;
    }
    assert!(run(&probabilities).iter().all(|&p| p == 0.0));
  }

  #[test]
  fn a_word_opens_from_before_its_detection() {
    // Speech detected from frame 50 (two frames needed, so the decision lands on frame 51).
    let mut probabilities = vec![0.0; 120];
    for p in &mut probabilities[50..80] {
      *p = 0.95;
    }
    let peaks = run(&probabilities);
    // Output frame i carries input frame i. The look-ahead opens frames 51 - LOOKAHEAD.. at once, ramped.
    let first_open = peaks.iter().position(|&p| p > 0.0).unwrap();
    assert_eq!(first_open, 51 - LOOKAHEAD);
    assert!(
      peaks[first_open + 1] > 0.9 * count_f32(first_open + 2) / 1_000.0,
      "fully open after the 5 ms ramp"
    );
  }

  #[test]
  fn short_pauses_stay_open_and_long_silence_closes() {
    let mut probabilities = vec![0.0; 300];
    for p in &mut probabilities[20..40] {
      *p = 0.95;
    }
    // A 300 ms pause, then more speech.
    for p in &mut probabilities[70..90] {
      *p = 0.95;
    }
    let peaks = run(&probabilities);
    let first = peaks.iter().position(|&p| p > 0.0).unwrap();
    let after_last_speech = 90 + usize::try_from(HANGOVER).unwrap();
    assert!(
      peaks[first..after_last_speech - 2].iter().all(|&p| p > 0.0),
      "no gap inside the phrase"
    );
    assert!(
      peaks[after_last_speech + 2..].iter().all(|&p| p == 0.0),
      "closed after the hangover"
    );
  }

  #[test]
  fn closing_ramps_down_instead_of_cutting() {
    let mut probabilities = vec![0.0; 120];
    for p in &mut probabilities[10..30] {
      *p = 0.95;
    }
    let mut gate = SpeechGate::default();
    let mut samples = Vec::new();
    for &p in &probabilities {
      gate.push(&[0.5; GATE_FRAME], p, |out| samples.extend_from_slice(out));
    }
    let largest_step = samples.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
    assert!(
      largest_step <= 0.5 / count_f32(ATTACK) + 1e-6,
      "largest step {largest_step}"
    );
  }
}
