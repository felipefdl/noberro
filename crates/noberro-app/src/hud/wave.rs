//! The panel's voice: the shape of its bars for each kind of sound, and the easing that moves levels and sizes at
//! display rate. Pure, so the tests pin the shapes and the easing.

use std::f32::consts::TAU;

/// How many bars the voice has.
pub const BARS: usize = 27;

/// What the bars show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
  /// The person: a mirrored bloom from the center that ripples with their level.
  Person,
  /// The assistant: a wave that flows across the bars with its level.
  Assistant,
  /// Thinking or a tool running: a soft light sweeping left to right over resting bars.
  Thinking,
  /// Connecting: every bar breathing together.
  Waiting,
  /// Muted, watching, or an error: a still line.
  Still,
}

/// A level at or under this is silence.
pub const SILENCE: f32 = crate::state::SILENCE;

/// Whether the bars change between frames on their own, so the panel needs every frame: the ambient voices always,
/// the person's and the assistant's while there is sound. Nothing moves on its own under Reduce Motion.
pub fn moving(voice: Voice, level: f32, still: bool) -> bool {
  !still
    && match voice {
      Voice::Thinking | Voice::Waiting => true,
      Voice::Person | Voice::Assistant => level > SILENCE,
      Voice::Still => false,
    }
}

/// One bar: its height and its strength, each 0..=1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
  pub height: f32,
  pub strength: f32,
}

/// The bars for `voice` at `level` (0..=1, eased) and time `t` in seconds. With `still`, nothing moves on its own:
/// the heights follow the level only.
pub fn bars(voice: Voice, level: f32, t: f32, still: bool) -> [Bar; BARS] {
  let t = if still { 0.0 } else { t };
  let mut out = [Bar {
    height: 0.0,
    strength: 1.0,
  }; BARS];
  for (index, bar) in out.iter_mut().enumerate() {
    let i = position(index);
    // -1 at the left end, 0 in the middle, 1 at the right end.
    let centered = i.mul_add(2.0, -1.0);
    *bar = match voice {
      Voice::Person => {
        let envelope = (-(centered * centered) / 0.22).exp();
        let ripple = if still {
          1.0
        } else {
          let n = index_f(index);
          (n.mul_add(1.7, t * 9.0).sin() * n.mul_add(0.6, -t * 5.3).sin()).mul_add(0.35, 0.65)
        };
        Bar {
          height: level * envelope * ripple,
          strength: 1.0,
        }
      }
      Voice::Assistant => {
        let envelope = (-(centered * centered) / 0.5).exp();
        let flow = if still {
          1.0
        } else {
          index_f(index).mul_add(0.5, -t * 7.0).sin().mul_add(0.5, 0.5)
        };
        Bar {
          height: level * envelope * flow.mul_add(0.7, 0.3),
          strength: 1.0,
        }
      }
      Voice::Thinking => {
        if still {
          Bar {
            height: 0.12,
            strength: 0.6,
          }
        } else {
          // One sweep every 1.6 s, entering and leaving beyond the ends.
          let sweep = (t / 1.6).fract().mul_add(1.4, -0.2);
          let glow = (-((i - sweep) * (i - sweep)) / 0.012).exp();
          Bar {
            height: glow * 0.28,
            strength: glow.mul_add(0.7, 0.3),
          }
        }
      }
      Voice::Waiting => {
        let breath = if still {
          0.5
        } else {
          (t * TAU / 1.8).sin().mul_add(0.5, 0.5)
        };
        Bar {
          height: breath * 0.1,
          strength: breath.mul_add(0.5, 0.35),
        }
      }
      Voice::Still => Bar {
        height: 0.0,
        strength: 0.55,
      },
    };
  }
  out
}

/// `index` as a fraction of the row, 0 at the first bar and 1 at the last.
fn position(index: usize) -> f32 {
  index_f(index) / index_f(BARS - 1)
}

/// A bar index as a float; the bar count is small, so every index is exact.
fn index_f(index: usize) -> f32 {
  u16::try_from(index).map_or(f32::MAX, f32::from)
}

/// A value easing toward its target: quickly up, slower down, so speech reads as lively and calm settles smoothly.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Eased {
  pub value: f32,
}

impl Eased {
  /// Moves toward `target` over `dt` seconds with time constant `rise` when going up and `fall` when going down.
  pub fn step(&mut self, target: f32, dt: f32, rise: f32, fall: f32) {
    let tau = if target > self.value { rise } else { fall };
    self.value = (target - self.value).mul_add(1.0 - (-dt / tau).exp(), self.value);
  }

  /// Close enough to `target` that further frames change nothing visible.
  pub fn settled(self, target: f32, epsilon: f32) -> bool {
    (self.value - target).abs() < epsilon
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn silence_is_still_and_sound_blooms_from_the_middle() {
    for voice in [Voice::Person, Voice::Assistant] {
      assert!(
        bars(voice, 0.0, 3.0, false).iter().all(|bar| bar.height == 0.0),
        "{voice:?}"
      );
    }
    let loud = bars(Voice::Person, 1.0, 0.0, true);
    let middle = loud.get(BARS / 2).map_or(0.0, |bar| bar.height);
    let end = loud.first().map_or(0.0, |bar| bar.height);
    assert!(middle > 0.9 && end < 0.05, "middle {middle}, end {end}");
  }

  #[test]
  fn thinking_sweeps_left_to_right_and_reduce_motion_holds_it() {
    let peak = |t: f32| {
      let row = bars(Voice::Thinking, 0.0, t, false);
      (0..BARS)
        .max_by(|a, b| {
          let height = |index: &usize| row.get(*index).map_or(0.0, |bar| bar.height);
          height(a).total_cmp(&height(b))
        })
        .unwrap_or_default()
    };
    assert!(peak(0.4) < peak(0.8) && peak(0.8) < peak(1.2));
    assert_eq!(
      bars(Voice::Thinking, 0.0, 0.4, true),
      bars(Voice::Thinking, 0.0, 1.2, true)
    );
  }

  #[test]
  fn sound_keeps_the_bars_moving_between_level_samples() {
    // A steady level eases to rest, yet the bars still move with time: the frames must not stop with the easing.
    for voice in [Voice::Person, Voice::Assistant] {
      assert_ne!(
        bars(voice, 0.5, 1.0, false),
        bars(voice, 0.5, 1.0 + 1.0 / 60.0, false),
        "{voice:?}"
      );
      assert!(moving(voice, 0.5, false), "{voice:?}");
      assert!(!moving(voice, 0.0, false), "{voice:?} at rest");
      assert!(!moving(voice, 0.5, true), "{voice:?} under Reduce Motion");
    }
    assert!(moving(Voice::Thinking, 0.0, false) && moving(Voice::Waiting, 0.0, false));
    assert!(!moving(Voice::Still, 1.0, false));
  }

  #[test]
  fn easing_rises_faster_than_it_falls_and_settles() {
    let mut level = Eased::default();
    level.step(1.0, 0.05, 0.05, 0.2);
    let risen = level.value;
    let mut falling = Eased { value: 1.0 };
    falling.step(0.0, 0.05, 0.05, 0.2);
    assert!(
      risen > 1.0 - falling.value,
      "rise {risen}, fall {}",
      1.0 - falling.value
    );
    for _ in 0..200 {
      level.step(0.3, 1.0 / 60.0, 0.05, 0.2);
    }
    assert!(level.settled(0.3, 0.001));
  }
}
