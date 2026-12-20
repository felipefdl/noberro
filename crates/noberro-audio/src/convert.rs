//! Numeric conversions in one place. Each one rounds or saturates on purpose, which the workspace's `as` lints would
//! otherwise flag at every use.

/// A float sample in -1..=1 to 16-bit PCM, rounded and saturated.
#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "`as` saturates floats, which is wanted"
)]
pub fn sample_to_i16(x: f32) -> i16 {
  (x * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
}

/// 16-bit PCM to a float sample in -1..1.
pub fn sample_from_i16(x: i16) -> f32 {
  f32::from(x) / 32_768.0
}

/// A sample count as a float, for averages and gains; counts here stay far below 2^24.
#[expect(
  clippy::as_conversions,
  clippy::cast_precision_loss,
  reason = "small counts are exact as f32"
)]
pub const fn count_f32(n: usize) -> f32 {
  n as f32
}

/// A sample count as a double.
#[expect(
  clippy::as_conversions,
  clippy::cast_precision_loss,
  reason = "counts here stay far below 2^53"
)]
pub const fn count_f64(n: u64) -> f64 {
  n as f64
}

/// A float to `i32`, rounded and saturated.
#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "`as` saturates floats, which is wanted"
)]
pub const fn to_i32(x: f64) -> i32 {
  x.round() as i32
}

/// A `usize` to `u64`; lossless on every supported target.
pub fn widen(n: usize) -> u64 {
  u64::try_from(n).unwrap_or(u64::MAX)
}

/// Samples in `ms` milliseconds at `rate` Hz.
pub fn samples_for_ms(rate: u32, ms: u32) -> usize {
  usize::try_from(u64::from(rate) * u64::from(ms) / 1_000).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn i16_conversion_rounds_and_saturates() {
    assert_eq!(sample_to_i16(0.0), 0);
    assert_eq!(sample_to_i16(1.5), i16::MAX);
    assert_eq!(sample_to_i16(-1.5), i16::MIN);
    assert_eq!(sample_to_i16(sample_from_i16(1234)), 1234);
    assert_eq!(sample_to_i16(sample_from_i16(-32_768)), -32_768);
  }

  #[test]
  fn durations_become_sample_counts() {
    assert_eq!(samples_for_ms(24_000, 20), 480);
    assert_eq!(samples_for_ms(44_100, 10), 441);
  }
}
