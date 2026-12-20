//! A soft output limiter: a peak follower pulls the gain down when the signal would pass -1 dBFS, and a soft knee
//! catches what gets past it, so loud assistant audio never clips hard.

use crate::convert::count_f32;

/// Peak level the gain stage holds the signal under: -1 dBFS.
const THRESHOLD: f32 = 0.891;

/// Where the soft clipper starts bending.
const KNEE: f32 = 0.9;

/// Gain attack time, in seconds.
const ATTACK_SECS: f32 = 0.001;

/// Gain release time, in seconds.
const RELEASE_SECS: f32 = 0.08;

/// The limiter's state for one mono stream.
#[derive(Debug, Clone)]
pub struct Limiter {
  envelope: f32,
  gain: f32,
  envelope_release: f32,
  attack: f32,
  release: f32,
}

impl Limiter {
  /// A limiter for a stream at `sample_rate` Hz.
  pub fn new(sample_rate: u32) -> Self {
    let rate = count_f32(usize::try_from(sample_rate).unwrap_or(48_000)).max(1.0);
    let coefficient = |secs: f32| (-1.0 / (secs * rate)).exp();
    Self {
      envelope: 0.0,
      gain: 1.0,
      envelope_release: coefficient(RELEASE_SECS),
      attack: coefficient(ATTACK_SECS),
      release: coefficient(RELEASE_SECS),
    }
  }

  /// Limits `block` in place.
  pub fn process(&mut self, block: &mut [f32]) {
    for sample in block {
      let peak = sample.abs();
      self.envelope = peak.max(self.envelope * self.envelope_release);
      let target = if self.envelope > THRESHOLD {
        THRESHOLD / self.envelope
      } else {
        1.0
      };
      let coefficient = if target < self.gain { self.attack } else { self.release };
      self.gain = (self.gain - target).mul_add(coefficient, target);
      *sample = soft_clip(*sample * self.gain);
    }
  }
}

/// Passes samples under the knee unchanged and bends the rest smoothly toward, never past, full scale.
fn soft_clip(x: f32) -> f32 {
  let magnitude = x.abs();
  if magnitude <= KNEE {
    return x;
  }
  let headroom = 1.0 - KNEE;
  headroom
    .mul_add(((magnitude - KNEE) / headroom).tanh(), KNEE)
    .copysign(x)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn sine(amplitude: f32, len: usize) -> Vec<f32> {
    (0..len)
      .map(|i| amplitude * (count_f32(i) * 2.0 * std::f32::consts::PI * 440.0 / 48_000.0).sin())
      .collect()
  }

  #[test]
  fn quiet_audio_passes_unchanged() {
    let mut limiter = Limiter::new(48_000);
    let input = sine(0.5, 4_800);
    let mut output = input.clone();
    limiter.process(&mut output);
    for (a, b) in input.iter().zip(&output) {
      assert!((a - b).abs() < 1e-6);
    }
  }

  #[test]
  fn loud_audio_never_passes_full_scale() {
    let mut limiter = Limiter::new(48_000);
    let mut output = sine(4.0, 48_000);
    limiter.process(&mut output);
    let peak = output.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak <= 1.0, "peak {peak}");
    // Once the gain settles the signal sits at the threshold, not crushed far below it.
    let settled = output.get(24_000..).unwrap().iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(settled > 0.85, "settled peak {settled}");
  }

  #[test]
  fn gain_recovers_after_a_burst() {
    let mut limiter = Limiter::new(48_000);
    let mut burst = sine(3.0, 4_800);
    limiter.process(&mut burst);
    let mut quiet = sine(0.3, 48_000);
    limiter.process(&mut quiet);
    let tail = quiet.get(40_000..).unwrap().iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!((tail - 0.3).abs() < 0.01, "tail peak {tail}");
  }
}
