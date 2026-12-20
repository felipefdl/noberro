//! Level metering: block RMS mapped to 0..=1 on a -50..0 dBFS scale, with instant attack and a steady release so a
//! meter polled every 50 ms neither flickers nor misses peaks.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::convert::count_f32;

/// Bottom of the meter scale, in dBFS.
const FLOOR_DB: f32 = -50.0;

/// How fast the meter falls, in dB per second.
const RELEASE_DB_PER_SEC: f32 = 30.0;

/// An `f32` shared lock-free between an audio thread and readers.
#[derive(Debug, Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
  /// Stores `value`.
  pub fn store(&self, value: f32) {
    self.0.store(value.to_bits(), Ordering::Relaxed);
  }

  /// The last stored value.
  pub fn load(&self) -> f32 {
    f32::from_bits(self.0.load(Ordering::Relaxed))
  }
}

/// Root mean square of `block`; 0 for an empty block.
pub fn rms(block: &[f32]) -> f32 {
  if block.is_empty() {
    return 0.0;
  }
  let sum: f32 = block.iter().map(|s| s * s).sum();
  (sum / count_f32(block.len())).sqrt()
}

/// `rms` in dBFS, floored at -120.
pub fn dbfs(rms: f32) -> f32 {
  20.0 * rms.max(1e-6).log10()
}

/// An RMS value on the meter scale.
pub fn meter_scale(rms: f32) -> f32 {
  ((dbfs(rms) - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

/// A level meter: instant attack, linear release on the dB scale.
#[derive(Debug, Clone, Default)]
pub struct LevelMeter {
  level: f32,
}

impl LevelMeter {
  /// Feeds one block at `sample_rate` and returns the meter level.
  pub fn update(&mut self, block: &[f32], sample_rate: u32) -> f32 {
    if block.is_empty() || sample_rate == 0 {
      return self.level;
    }
    let seconds = count_f32(block.len()) / count_f32(usize::try_from(sample_rate).unwrap_or(usize::MAX));
    let fallen = (RELEASE_DB_PER_SEC / -FLOOR_DB).mul_add(-seconds, self.level);
    self.level = meter_scale(rms(block)).max(fallen).max(0.0);
    self.level
  }

  /// Drops the meter to silence.
  pub const fn reset(&mut self) {
    self.level = 0.0;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn sine(amplitude: f32, len: usize) -> Vec<f32> {
    (0..len).map(|i| amplitude * (count_f32(i) * 0.13).sin()).collect()
  }

  #[test]
  fn scale_maps_dbfs_to_unit_range() {
    assert!(meter_scale(0.0).abs() < f32::EPSILON);
    assert!((meter_scale(1.0) - 1.0).abs() < 1e-6);
    // -25 dBFS sits halfway.
    assert!((meter_scale(10f32.powf(-25.0 / 20.0)) - 0.5).abs() < 1e-4);
  }

  #[test]
  fn meter_attacks_at_once_and_releases_steadily() {
    let mut meter = LevelMeter::default();
    let loud = meter.update(&sine(0.5, 480), 24_000);
    assert!(loud > 0.8, "loud block reads {loud}");
    // 20 ms of silence falls 30 dB/s * 0.02 s = 0.6 dB, 0.012 of the 50 dB scale.
    let after = meter.update(&[0.0; 480], 24_000);
    assert!((loud - after - 0.012).abs() < 1e-4, "fell {}", loud - after);
    for _ in 0..200 {
      meter.update(&[0.0; 480], 24_000);
    }
    assert!(meter.update(&[0.0; 480], 24_000) < f32::EPSILON);
  }

  #[test]
  fn atomic_f32_round_trips() {
    let value = AtomicF32::default();
    value.store(0.25);
    assert!((value.load() - 0.25).abs() < f32::EPSILON);
  }
}
