//! A 4th-order Butterworth high-pass for the microphone ahead of the WebRTC module.
//!
//! The module's own high-pass is gentle and leaves room rumble (HVAC, fans, mains hum, desk thumps around 50-90 Hz)
//! nearly untouched, and its noise suppressor treats strong rumble as signal. A 100 Hz cutoff at 24 dB per octave
//! takes 60 Hz down about 18 dB while costing a low voice's fundamental at most 3 dB; speech above 150 Hz is untouched.

/// Cutoff frequency, in Hz.
pub const CUTOFF_HZ: f64 = 100.0;

/// One biquad section in transposed direct form II, in double precision (a low cutoff at 48 kHz needs it).
#[derive(Debug, Clone, Copy)]
struct Biquad {
  b0: f64,
  b1: f64,
  b2: f64,
  a1: f64,
  a2: f64,
  s1: f64,
  s2: f64,
}

impl Biquad {
  fn high_pass(rate: f64, cutoff: f64, q: f64) -> Self {
    let w0 = std::f64::consts::TAU * cutoff / rate;
    let (sin, cos) = w0.sin_cos();
    let alpha = sin / (2.0 * q);
    let a0 = 1.0 + alpha;
    Self {
      b0: f64::midpoint(1.0, cos) / a0,
      b1: -(1.0 + cos) / a0,
      b2: f64::midpoint(1.0, cos) / a0,
      a1: -2.0 * cos / a0,
      a2: (1.0 - alpha) / a0,
      s1: 0.0,
      s2: 0.0,
    }
  }

  fn step(&mut self, x: f64) -> f64 {
    let y = self.b0.mul_add(x, self.s1);
    self.s1 = self.b1.mul_add(x, (-self.a1).mul_add(y, self.s2));
    self.s2 = self.b2.mul_add(x, -self.a2 * y);
    y
  }
}

/// The filter's state for one mono stream.
#[derive(Debug, Clone)]
pub struct HighPass {
  sections: [Biquad; 2],
}

impl HighPass {
  /// A filter for a stream at `rate` Hz.
  pub fn new(rate: u32) -> Self {
    let rate = f64::from(rate);
    // The two Butterworth pole pairs of a 4th-order filter.
    Self {
      sections: [
        Biquad::high_pass(rate, CUTOFF_HZ, 0.541_196_1),
        Biquad::high_pass(rate, CUTOFF_HZ, 1.306_563),
      ],
    }
  }

  /// Filters `block` in place.
  pub fn process(&mut self, block: &mut [f32]) {
    for sample in block {
      let mut x = f64::from(*sample);
      for section in &mut self.sections {
        x = section.step(x);
      }
      *sample = narrow(x);
    }
  }
}

#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "audio samples fit f32"
)]
const fn narrow(x: f64) -> f32 {
  x as f32
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::convert::count_f32;
  use crate::level::{dbfs, rms};

  fn gain_db(freq: f32) -> f32 {
    let mut filter = HighPass::new(48_000);
    let mut tone: Vec<f32> = (0..96_000)
      .map(|i| 0.5 * (std::f32::consts::TAU * freq * count_f32(i) / 48_000.0).sin())
      .collect();
    let input_level = dbfs(rms(&tone));
    filter.process(&mut tone);
    dbfs(rms(tone.get(48_000..).unwrap())) - input_level
  }

  #[test]
  fn rumble_is_cut_and_speech_passes() {
    assert!(gain_db(50.0) < -22.0, "50 Hz {}", gain_db(50.0));
    assert!(gain_db(60.0) < -16.0, "60 Hz {}", gain_db(60.0));
    assert!((gain_db(100.0) + 3.0).abs() < 0.3, "100 Hz {}", gain_db(100.0));
    assert!(gain_db(300.0).abs() < 0.05, "300 Hz {}", gain_db(300.0));
    assert!(gain_db(1_000.0).abs() < 0.01, "1 kHz {}", gain_db(1_000.0));
  }
}
