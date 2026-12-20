//! Band-limited resampling between device rates and the pipeline's rates (rubato's windowed-sinc resampler).
//!
//! Both wrappers own every buffer they need, so processing never allocates and is safe on an audio thread.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
  Adjustable as _, Async, FixedAsync, Resampler as _, SincInterpolationParameters, SincInterpolationType,
  WindowFunction,
};

use crate::AudioError;

/// Taps of the sinc filter. 128 keeps aliasing near -100 dB with about 1.3 ms of delay at 48 kHz.
const SINC_LEN: usize = 128;

/// Largest relative ratio change an adjustable resampler accepts (drift correction needs well under 1%).
const MAX_RELATIVE: f64 = 1.05;

fn sinc(from: u32, to: u32, chunk: usize, fixed: FixedAsync) -> Result<Async<f32>, AudioError> {
  let parameters = SincInterpolationParameters::new(SINC_LEN, WindowFunction::BlackmanHarris2)
    .oversampling_factor(256)
    .interpolation(SincInterpolationType::Cubic);
  let ratio = f64::from(to) / f64::from(from);
  Async::new_sinc(ratio, MAX_RELATIVE, &parameters, chunk, 1, fixed)
    .map_err(|e| AudioError::Device(format!("resampler {from} Hz -> {to} Hz: {e}")))
}

/// Resamples a stream that arrives in pieces of any size; output goes to a sink as it is ready.
pub struct PushResampler {
  inner: Option<Async<f32>>,
  input: Vec<f32>,
  filled: usize,
  output: Vec<f32>,
}

impl PushResampler {
  /// Resamples from `from` Hz to `to` Hz in chunks of `chunk` input frames. Equal rates pass through untouched
  /// unless `adjustable`, which keeps a resampler so [`Self::set_relative_ratio`] can steer the rate.
  pub fn new(from: u32, to: u32, chunk: usize, adjustable: bool) -> Result<Self, AudioError> {
    if from == to && !adjustable {
      return Ok(Self {
        inner: None,
        input: Vec::new(),
        filled: 0,
        output: Vec::new(),
      });
    }
    let inner = sinc(from, to, chunk, FixedAsync::Input)?;
    let input = vec![0.0; inner.input_frames_max()];
    let output = vec![0.0; inner.output_frames_max()];
    Ok(Self {
      inner: Some(inner),
      input,
      filled: 0,
      output,
    })
  }

  /// Adds `samples`, calling `sink` with each block of output.
  pub fn push(&mut self, mut samples: &[f32], mut sink: impl FnMut(&[f32])) {
    let Some(inner) = self.inner.as_mut() else {
      if !samples.is_empty() {
        sink(samples);
      }
      return;
    };
    while !samples.is_empty() {
      let need = inner.input_frames_next();
      let space = self.input.get_mut(self.filled..need).unwrap_or_default();
      let take = space.len().min(samples.len());
      let (head, rest) = samples.split_at(take);
      if let Some(target) = space.get_mut(..take) {
        target.copy_from_slice(head);
      }
      samples = rest;
      self.filled += take;
      if self.filled < need {
        break;
      }
      self.filled = 0;
      let produced = process(inner, &self.input, need, &mut self.output);
      if let Some(block) = self.output.get(..produced) {
        sink(block);
      }
    }
  }

  /// Scales the conversion ratio by `relative` (1.0 is nominal), ramping smoothly over the next chunk.
  pub fn set_relative_ratio(&mut self, relative: f64) {
    if let Some(inner) = self.inner.as_mut() {
      // Out-of-range values are refused and the ratio stays; the caller clamps far inside the range.
      let _ = inner.set_resample_ratio_relative(relative, true);
    }
  }

  /// Input samples held until the next chunk fills.
  pub const fn pending(&self) -> usize {
    self.filled
  }
}

/// Resamples a stream pulled at the output side: the caller asks for any number of output samples and a source
/// supplies input as needed.
pub struct PullResampler {
  inner: Async<f32>,
  input: Vec<f32>,
  output: Vec<f32>,
  start: usize,
  end: usize,
}

impl PullResampler {
  /// Resamples from `from` Hz to `to` Hz, producing `chunk` output frames per step.
  pub fn new(from: u32, to: u32, chunk: usize) -> Result<Self, AudioError> {
    let inner = sinc(from, to, chunk, FixedAsync::Output)?;
    let input = vec![0.0; inner.input_frames_max()];
    let output = vec![0.0; inner.output_frames_max()];
    Ok(Self {
      inner,
      input,
      output,
      start: 0,
      end: 0,
    })
  }

  /// Fills `out`, calling `source` to fill input buffers whenever the staged output runs out.
  pub fn pull(&mut self, out: &mut [f32], mut source: impl FnMut(&mut [f32])) {
    let mut written = 0;
    while written < out.len() {
      if self.start == self.end {
        let need = self.inner.input_frames_next();
        let Some(input) = self.input.get_mut(..need) else { break };
        source(input);
        self.end = process(&mut self.inner, &self.input, need, &mut self.output);
        self.start = 0;
        if self.end == 0 {
          break;
        }
      }
      let staged = self.output.get(self.start..self.end).unwrap_or_default();
      let target = out.get_mut(written..).unwrap_or_default();
      let take = staged.len().min(target.len());
      if let (Some(to), Some(from)) = (target.get_mut(..take), staged.get(..take)) {
        to.copy_from_slice(from);
      }
      self.start += take;
      written += take;
    }
    if let Some(rest) = out.get_mut(written..) {
      rest.fill(0.0);
    }
  }
}

/// One resampler step over `frames` input samples; returns the output samples written. A failure (which the sizes
/// here rule out) yields silence rather than stale data.
fn process(inner: &mut Async<f32>, input: &[f32], frames: usize, output: &mut [f32]) -> usize {
  let out_frames = output.len();
  let (Ok(source), Ok(mut target)) = (
    InterleavedSlice::new(input, 1, frames),
    InterleavedSlice::new_mut(output, 1, out_frames),
  ) else {
    return 0;
  };
  inner
    .process_into_buffer(&source, &mut target, None)
    .map_or(0, |(_, written)| written)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::convert::{count_f32, count_f64, widen};
  use crate::level::rms;

  /// The nominal number of output samples for `input` samples from `from` Hz to `to` Hz.
  fn expected_len(input: usize, from: u32, to: u32) -> f64 {
    count_f64(widen(input)) * f64::from(to) / f64::from(from)
  }

  fn ratio(resampler: &PushResampler) -> f64 {
    resampler.inner.as_ref().map_or(1.0, rubato::Resampler::resample_ratio)
  }

  fn tone(freq: f32, rate: u32, len: usize) -> Vec<f32> {
    let rate = count_f32(usize::try_from(rate).unwrap());
    (0..len)
      .map(|i| 0.5 * (2.0 * std::f32::consts::PI * freq * count_f32(i) / rate).sin())
      .collect()
  }

  fn push_all(resampler: &mut PushResampler, input: &[f32], piece: usize) -> Vec<f32> {
    let mut out = Vec::new();
    for part in input.chunks(piece) {
      resampler.push(part, |block| out.extend_from_slice(block));
    }
    out
  }

  #[test]
  fn downsampling_keeps_level_and_length() {
    let mut resampler = PushResampler::new(48_000, 24_000, 480, false).unwrap();
    let input = tone(1_000.0, 48_000, 48_000);
    let out = push_all(&mut resampler, &input, 333);
    assert!((count_f64(widen(out.len())) - expected_len(48_000, 48_000, 24_000)).abs() <= 240.0);
    let steady = out.get(1_000..out.len() - 1_000).unwrap();
    assert!((rms(steady) - 0.5 / 2f32.sqrt()).abs() < 0.005, "rms {}", rms(steady));
  }

  #[test]
  fn downsampling_removes_tones_above_the_new_nyquist() {
    let mut resampler = PushResampler::new(48_000, 24_000, 480, false).unwrap();
    let input = tone(15_000.0, 48_000, 48_000);
    let out = push_all(&mut resampler, &input, 480);
    let steady = out.get(1_000..out.len() - 1_000).unwrap();
    // A 15 kHz tone would alias to 9 kHz; it must come out at least 60 dB down.
    assert!(rms(steady) < 0.5 * 1e-3, "alias rms {}", rms(steady));
  }

  #[test]
  fn equal_rates_pass_through() {
    let mut resampler = PushResampler::new(48_000, 48_000, 480, false).unwrap();
    let input = tone(440.0, 48_000, 1_000);
    assert_eq!(push_all(&mut resampler, &input, 77), input);
  }

  #[test]
  fn pull_resampler_is_continuous_across_calls() {
    let mut resampler = PullResampler::new(24_000, 44_100, 220).unwrap();
    let source = tone(500.0, 24_000, 24_000);
    let mut position = 0;
    let mut out = Vec::new();
    for size in [64usize, 512, 13, 441, 1_024].iter().cycle().take(60) {
      let mut block = vec![0.0; *size];
      resampler.pull(&mut block, |input| {
        for sample in input.iter_mut() {
          *sample = source.get(position).copied().unwrap_or(0.0);
          position += 1;
        }
      });
      out.extend_from_slice(&block);
    }
    // A 500 Hz tone at amplitude 0.5 moves at most 2*pi*500*0.5/44100 per sample; a click would jump far more.
    let max_step = out
      .windows(2)
      .skip(500)
      .map(|w| (w[1] - w[0]).abs())
      .fold(0.0f32, f32::max);
    assert!(max_step < 0.04, "largest step {max_step}");
  }

  #[test]
  fn adjustable_ratio_changes_the_output_rate() {
    let mut resampler = PushResampler::new(48_000, 48_000, 96, true).unwrap();
    resampler.set_relative_ratio(1.01);
    let input = tone(300.0, 48_000, 96_000);
    let out = push_all(&mut resampler, &input, 96);
    assert!((ratio(&resampler) - 1.01).abs() < 1e-9);
    let produced = count_f64(widen(out.len()));
    assert!((produced - 96_960.0).abs() < 200.0, "produced {produced}");
  }
}
