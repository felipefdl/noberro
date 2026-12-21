//! The orb's five bars at display rate, between audio samples.

use std::f32::consts::TAU;
use std::time::Instant;

use super::super::wave::{Eased, SILENCE};
use super::super::{LEVEL_FALL, LEVEL_RISE};

/// The app mark's 470-unit center bar is 19 points tall at rest.
pub(super) const SCALE: f32 = 19.0 / 470.0;

#[derive(Default)]
pub(super) struct Motion {
  last_frame: Option<Instant>,
  level: Eased,
  phase: f32,
}

impl Motion {
  /// Heights in points and whether to request another frame.
  pub(super) fn step(&mut self, level: f32, now: Instant) -> ([f32; 5], bool) {
    let rest = [190.0, 330.0, 470.0, 330.0, 190.0].map(|height| height * SCALE);
    let dt = self
      .last_frame
      .replace(now)
      .map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(1.0 / 30.0));
    let audible = level > SILENCE;
    self
      .level
      .step(if audible { level } else { 0.0 }, dt, LEVEL_RISE, LEVEL_FALL);
    if audible {
      self.phase = dt.mul_add(9.0, self.phase) % TAU;
    } else if self.level.settled(0.0, 0.005) {
      self.level.value = 0.0;
      return (rest, false);
    }

    // One cycle across the mark: some bars shorten as others grow. On release only the amplitude falls.
    let amplitude = self.level.value * 2.5;
    let mut phase = self.phase;
    let heights = rest.map(|height| {
      let bar = amplitude.mul_add(phase.sin(), height);
      phase -= TAU / 5.0;
      bar
    });
    (heights, true)
  }
}

#[cfg(test)]
mod tests {
  use std::time::Duration;

  use super::*;

  const FRAME: Duration = Duration::from_millis(16);

  #[test]
  fn waking_after_a_long_pause_starts_partway_into_the_attack() {
    let mut motion = Motion::default();
    let now = Instant::now();
    let (rest, _) = motion.step(0.0, now);
    let (wake, moving) = motion.step(1.0, now + Duration::from_secs(60));
    let travel = wake
      .into_iter()
      .zip(rest)
      .map(|(a, b)| (a - b).abs())
      .fold(0.0, f32::max);
    assert!(moving && travel > 0.0 && travel < 1.5);
  }

  #[test]
  fn the_ripple_moves_between_samples_without_jumping_at_a_new_sample() {
    let mut motion = Motion::default();
    let mut now = Instant::now();
    for _ in 0..60 {
      motion.step(0.8, now);
      now += FRAME;
    }
    let (before, moving) = motion.step(0.8, now);
    assert!(moving);
    let (after, _) = motion.step(0.8, now + FRAME);
    let mut delta = after.into_iter().zip(before).map(|(a, b)| a - b);
    assert!(delta.clone().any(|d| d > 0.0) && delta.any(|d| d < 0.0));
    assert_eq!(
      motion.step(0.2, now + FRAME).0.map(f32::to_bits),
      after.map(f32::to_bits)
    );
  }

  #[test]
  fn silence_releases_to_the_exact_resting_mark_and_stops() {
    let mut motion = Motion::default();
    let mut now = Instant::now();
    let (rest, moving) = motion.step(SILENCE, now);
    assert!(!moving);
    motion.step(1.0, now + FRAME);
    now += FRAME * 2;
    let (release, moving) = motion.step(0.0, now);
    assert!(moving && release.into_iter().zip(rest).any(|(a, b)| (a - b).abs() > 0.05));
    for _ in 0..80 {
      now += FRAME;
      motion.step(0.0, now);
    }
    assert_eq!(motion.step(0.0, now + FRAME), (rest, false));
  }
}
