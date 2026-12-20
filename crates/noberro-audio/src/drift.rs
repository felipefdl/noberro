//! Clock drift between the output and input devices, for the WebRTC engine.
//!
//! The echo canceller wants one 10 ms render frame per 10 ms capture frame. Two devices (or one device's two
//! directions on some drivers) run on clocks that differ by up to a few hundred ppm, so over minutes the played
//! reference would pile up or run short. The render path runs through an adjustable resampler; this controller
//! watches how far the render frame count drifts from the capture frame count and steers that resampler's ratio so the
//! gap holds still, adding no buffering of its own.

/// Proportional gain: relative ratio change per second of drift (a 5 s time constant).
const KP: f64 = 0.2;
/// Integral gain, which settles on the clocks' true ratio.
const KI: f64 = 0.02;
/// Smoothing of the measured gap per update, to ride over callback bursts.
const SMOOTHING: f64 = 0.05;
/// Largest correction applied: 0.5%, far beyond real clock drift.
const MAX_CORRECTION: f64 = 0.005;
/// Measurements before the baseline is taken, letting both streams settle: 1 s of 10 ms frames.
const SETTLE_UPDATES: u32 = 100;
/// A gap this far from the baseline is a glitch (a dropped callback, a stalled device), not drift: start over.
const RESET_SECONDS: f64 = 0.1;

/// Steers the render resampler's relative ratio.
#[derive(Debug, Clone, Default)]
pub struct DriftController {
  updates: u32,
  baseline: Option<f64>,
  smoothed: f64,
  integral: f64,
  ratio: f64,
}

impl DriftController {
  /// Takes the current gap, in seconds of render minus capture audio, after `dt` seconds; returns the relative ratio
  /// to give the render resampler (above 1 makes more render audio).
  pub fn update(&mut self, gap: f64, dt: f64) -> f64 {
    self.updates = self.updates.saturating_add(1);
    if self.updates < SETTLE_UPDATES {
      self.smoothed = gap;
      self.ratio = 1.0;
      return self.ratio;
    }
    let Some(baseline) = self.baseline else {
      self.baseline = Some(self.smoothed);
      self.ratio = 1.0;
      return self.ratio;
    };
    if (gap - baseline).abs() > RESET_SECONDS {
      *self = Self::default();
      return 1.0;
    }
    self.smoothed = SMOOTHING.mul_add(gap - self.smoothed, self.smoothed);
    let error = self.smoothed - baseline;
    self.integral = error
      .mul_add(dt, self.integral)
      .clamp(-MAX_CORRECTION / KI, MAX_CORRECTION / KI);
    let correction = KI
      .mul_add(self.integral, KP * error)
      .clamp(-MAX_CORRECTION, MAX_CORRECTION);
    self.ratio = 1.0 - correction;
    self.ratio
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Simulates an output device whose clock runs `ppm` fast, delivering in `burst`-sample callbacks, against a
  /// capture side that takes 480 samples (10 ms at 48 kHz) per step. Returns the gaps seen and the mean ratio over the
  /// last 10 s.
  fn simulate(ppm: f64, burst: f64, seconds: u32) -> (Vec<f64>, f64) {
    let mut controller = DriftController::default();
    let rate = 48_000.0;
    let mut render = 0.0;
    let mut capture = 0.0;
    let mut pending = 0.0;
    let mut ratio = 1.0;
    let mut gaps = Vec::new();
    let mut ratios = Vec::new();
    for _ in 0..(seconds * 100) {
      pending = 480.0f64.mul_add(ppm.mul_add(1e-6, 1.0), pending);
      let callbacks = (pending / burst).floor();
      pending = callbacks.mul_add(-burst, pending);
      render = (callbacks * burst).mul_add(ratio, render);
      capture += 480.0;
      let gap = (render - capture) / rate;
      ratio = controller.update(gap, 0.01);
      gaps.push(gap);
      ratios.push(ratio);
    }
    let tail = &ratios[ratios.len() - 1_000..];
    (gaps, tail.iter().sum::<f64>() / 1_000.0)
  }

  #[test]
  fn holds_the_gap_against_a_fast_output_clock() {
    let (gaps, ratio) = simulate(300.0, 512.0, 240);
    let start = gaps[150];
    let tail = &gaps[gaps.len() - 1_000..];
    let worst = tail.iter().map(|g| (g - start).abs()).fold(0.0, f64::max);
    // Uncorrected, 300 ppm drifts 72 ms over 240 s; corrected it stays within a callback's worth.
    assert!(worst < 0.015, "gap moved {worst} s");
    assert!((ratio - (1.0 - 300e-6)).abs() < 50e-6, "ratio {ratio}");
  }

  #[test]
  fn holds_the_gap_against_a_slow_output_clock() {
    let (gaps, ratio) = simulate(-150.0, 441.0, 240);
    let start = gaps[150];
    let worst = gaps[gaps.len() - 1_000..]
      .iter()
      .map(|g| (g - start).abs())
      .fold(0.0, f64::max);
    assert!(worst < 0.015, "gap moved {worst} s");
    assert!((ratio - (1.0 + 150e-6)).abs() < 50e-6, "ratio {ratio}");
  }

  #[test]
  fn a_glitch_resets_instead_of_chasing() {
    let mut controller = DriftController::default();
    for _ in 0..200 {
      controller.update(0.01, 0.01);
    }
    assert!((controller.update(0.5, 0.01) - 1.0).abs() < f64::EPSILON);
    assert!(controller.baseline.is_none());
  }
}
