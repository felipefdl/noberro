//! Microphone audio that another device already processed (a paired phone's echo canceller and noise suppressor):
//! what the capture thread does after its own processing, on audio that arrives as 24 kHz PCM. The speech gate (with
//! the detector on the audio as it came, as with system voice processing, where only processed audio exists), the
//! meters, and 20 ms chunks.

use crate::chunker::Chunker;
use crate::convert::sample_from_i16;
use crate::gate::Gating;
use crate::level::{LevelMeter, meter_scale, rms};
use crate::{AudioError, CHUNK_SAMPLES, Pcm, SAMPLE_RATE};

/// Turns microphone audio processed elsewhere into the chunks [`crate::AudioIo`] sends: [`CHUNK_SAMPLES`] long,
/// silent between words with the speech gate on.
pub struct MicrophoneFilter {
  #[cfg(feature = "neural-denoise")]
  detector: Option<crate::neural::SpeechDetector>,
  gating: Option<Gating>,
  chunker: Chunker,
  meter: LevelMeter,
  ungated_meter: LevelMeter,
  staged: Vec<f32>,
  input: f32,
  input_ungated: f32,
}

impl MicrophoneFilter {
  /// A filter with the speech gate on or off. The gate needs the `neural-denoise` feature (its speech detector) and
  /// is left off without it, as [`crate::AudioConfig::speech_gate`] is.
  pub fn new(speech_gate: bool) -> Result<Self, AudioError> {
    let gate = speech_gate && cfg!(feature = "neural-denoise");
    Ok(Self {
      #[cfg(feature = "neural-denoise")]
      detector: if gate {
        Some(crate::neural::SpeechDetector::new()?)
      } else {
        None
      },
      gating: gate.then(Gating::default),
      chunker: Chunker::default(),
      meter: LevelMeter::default(),
      ungated_meter: LevelMeter::default(),
      staged: Vec::with_capacity(CHUNK_SAMPLES),
      input: 0.0,
      input_ungated: 0.0,
    })
  }

  /// Takes microphone samples at [`SAMPLE_RATE`]; `emit` gets every full chunk. With the gate on, the audio leaves
  /// 100 ms later (the look-ahead that keeps word onsets).
  pub fn push(&mut self, samples: &[i16], mut emit: impl FnMut(Pcm)) {
    self.staged.clear();
    self
      .staged
      .extend(samples.iter().map(|&sample| sample_from_i16(sample)));
    self.input_ungated = self.ungated_meter.update(&self.staged, SAMPLE_RATE);
    #[cfg(feature = "neural-denoise")]
    if let (Some(detector), Some(gating)) = (self.detector.as_mut(), self.gating.as_mut()) {
      detector.feed(&self.staged, |probability| gating.speech(probability));
    }
    let Self {
      gating,
      chunker,
      meter,
      staged,
      input,
      ..
    } = self;
    let mut send = |block: &[f32]| {
      *input = meter.update(block, SAMPLE_RATE);
      chunker.push(block, &mut emit);
    };
    match gating.as_mut() {
      Some(gating) => gating.push(staged, send),
      None => send(staged),
    }
  }

  /// Drops audio in flight and the meters, as after a mute: what came before never joins what comes after.
  pub fn reset(&mut self) {
    self.chunker.clear();
    self.meter.reset();
    self.ungated_meter.reset();
    if let Some(gating) = self.gating.as_mut() {
      gating.reset();
    }
    self.input = 0.0;
    self.input_ungated = 0.0;
  }

  /// The level of the audio sent, on the [`crate::Levels`] scale.
  pub const fn input_level(&self) -> f32 {
    self.input
  }

  /// The level of the audio before the gate, on the [`crate::Levels`] scale.
  pub const fn input_ungated_level(&self) -> f32 {
    self.input_ungated
  }
}

/// The level of a block of samples on the [`crate::Levels`] scale, with no release: for audio metered somewhere
/// other than at an output device.
pub fn pcm_level(samples: &[i16]) -> f32 {
  let block: Vec<f32> = samples.iter().map(|&sample| sample_from_i16(sample)).collect();
  meter_scale(rms(&block))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::convert::{count_f32, sample_to_i16};

  fn tone(samples: usize) -> Vec<i16> {
    (0..samples)
      .map(|i| sample_to_i16(0.3 * (count_f32(i) * 0.05).sin()))
      .collect()
  }

  #[test]
  fn without_the_gate_audio_is_rechunked_unchanged() {
    let mut filter = MicrophoneFilter::new(false).unwrap();
    let input = tone(1_000);
    let mut out = Vec::new();
    for piece in input.chunks(333) {
      filter.push(piece, |chunk| out.push(chunk));
    }
    assert_eq!(out.len(), 2);
    assert!(out.iter().all(|chunk| chunk.len() == CHUNK_SAMPLES));
    assert_eq!(out.concat(), input[..960]);
    assert!(filter.input_level() > 0.5);
  }

  /// Fan-like noise: white noise through a one-pole low-pass, loud and nothing like speech. (Loud white noise is not
  /// a fair input: the network takes it for speech.)
  #[cfg(feature = "neural-denoise")]
  fn fan(samples: usize) -> Vec<i16> {
    let mut seed = 0x9e37_79b9_u32;
    let mut state = 0.0f32;
    (0..samples)
      .map(|_| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let white = count_f32(usize::try_from(seed % 2_000).unwrap()) / 1_000.0 - 1.0;
        state = 0.95f32.mul_add(state, 0.05 * white);
        sample_to_i16(0.5 * state)
      })
      .collect()
  }

  #[cfg(feature = "neural-denoise")]
  #[test]
  fn with_the_gate_noise_without_speech_becomes_digital_silence() {
    let mut filter = MicrophoneFilter::new(true).unwrap();
    let mut out = Vec::new();
    for piece in fan(24_000).chunks(480) {
      filter.push(piece, |chunk| out.push(chunk));
    }
    assert!(out.len() >= 40, "audio keeps flowing: {} chunks", out.len());
    assert!(out.iter().all(|chunk| chunk.len() == CHUNK_SAMPLES));
    assert!(
      out.iter().flatten().all(|&sample| sample == 0),
      "a closed gate sends digital silence"
    );
    assert!(filter.input_ungated_level() > 0.3, "the meter before the gate hears it");
    filter.reset();
    assert!(filter.input_ungated_level() < f32::EPSILON);
  }

  #[test]
  fn a_full_scale_block_meters_one_and_silence_zero() {
    assert!(pcm_level(&[i16::MAX; 480]) > 0.99);
    assert!(pcm_level(&[0; 480]) < f32::EPSILON);
  }
}
