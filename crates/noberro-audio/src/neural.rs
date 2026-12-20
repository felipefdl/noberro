//! Neural noise suppression for the WebRTC engine: `RNNoise` (the `nnnoiseless` port), a small recurrent network that
//! predicts per-band gains on 10 ms frames at 48 kHz. Measured on this project's room recordings it removed 2-5 dB
//! more noise than WebRTC's suppressor at high strength, with less damage to speech, for 4 ms more delay.

use nnnoiseless::DenoiseState;

use crate::processing::FRAME;

/// `RNNoise` works on 16-bit-scaled floats.
const SCALE: f32 = 32_768.0;

/// One stream's denoiser.
pub struct NeuralDenoiser {
  state: Box<DenoiseState<'static>>,
  input: Vec<f32>,
  output: Vec<f32>,
}

impl NeuralDenoiser {
  /// A fresh denoiser.
  pub fn new() -> Self {
    Self {
      state: DenoiseState::new(),
      input: vec![0.0; FRAME],
      output: vec![0.0; FRAME],
    }
  }

  /// Denoises one 10 ms frame at 48 kHz in place.
  pub fn process(&mut self, frame: &mut [f32]) {
    self.analyze(frame);
    for (sample, &denoised) in frame.iter_mut().zip(&self.output) {
      *sample = denoised / SCALE;
    }
  }

  /// Runs the network on one 10 ms frame at 48 kHz without changing it; returns the probability that it holds
  /// speech. The speech gate runs its own instance on the microphone before any processing: on processed audio
  /// (denoised, gain-lifted) the network takes keystrokes for speech far more often (42% of typing frames against
  /// 4% on the plain microphone, measured with recorded mechanical typing).
  pub fn analyze(&mut self, frame: &[f32]) -> f32 {
    for (scaled, &sample) in self.input.iter_mut().zip(frame.iter()) {
      *scaled = sample * SCALE;
    }
    self.state.process_frame(&mut self.output, &self.input)
  }
}

/// Speech detection for 24 kHz audio the denoiser does not process (system voice processing): resamples to 48 kHz and
/// runs the network in analysis only, one probability per 10 ms.
pub struct SpeechDetector {
  up: crate::resample::PushResampler,
  frame: Vec<f32>,
  network: NeuralDenoiser,
}

impl SpeechDetector {
  /// A detector for 24 kHz input.
  pub fn new() -> Result<Self, crate::AudioError> {
    Ok(Self {
      up: crate::resample::PushResampler::new(crate::SAMPLE_RATE, crate::processing::APM_RATE, FRAME / 2, false)?,
      frame: Vec::with_capacity(FRAME),
      network: NeuralDenoiser::new(),
    })
  }

  /// Feeds 24 kHz samples, calling `speech` with the probability of each completed 10 ms frame.
  pub fn feed(&mut self, samples: &[f32], mut speech: impl FnMut(f32)) {
    let frame = &mut self.frame;
    let network = &mut self.network;
    self.up.push(samples, |block| {
      for &sample in block {
        frame.push(sample);
        if frame.len() == FRAME {
          speech(network.analyze(frame));
          frame.clear();
        }
      }
    });
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::level::{dbfs, rms};

  /// Fan-like noise: white noise through a one-pole low-pass, at about -30 dBFS.
  fn fan_noise(frames: usize) -> Vec<f32> {
    let mut seed = 0x9e37_79b9_u32;
    let mut state = 0.0f32;
    (0..frames * FRAME)
      .map(|_| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let white = crate::convert::count_f32(usize::try_from(seed % 2_000).unwrap()) / 1_000.0 - 1.0;
        state = 0.95f32.mul_add(state, 0.05 * white);
        state * 0.5
      })
      .collect()
  }

  #[test]
  fn steady_noise_is_suppressed() {
    let mut denoiser = NeuralDenoiser::new();
    let input = fan_noise(300);
    let mut out = input.clone();
    for frame in out.chunks_mut(FRAME) {
      denoiser.process(frame);
    }
    let reduction = dbfs(rms(&input[FRAME * 100..])) - dbfs(rms(&out[FRAME * 100..]));
    assert!(reduction > 20.0, "reduced {reduction} dB");
  }
}
