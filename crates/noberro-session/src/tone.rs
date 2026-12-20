//! The start tone: a short chirp played the moment a person opens a conversation, so they know it is listening
//! before the voice model has connected.
//!
//! Every tone is one or more bursts of a pure tone with silence between them, synthesized at the session's sample
//! rate, so there is no audio file and nothing to fetch.

use noberro_audio::{Pcm, SAMPLE_RATE};
use serde::{Deserialize, Serialize};

/// Which tone opens a conversation (`[audio] start_tone`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartTone {
  /// No tone.
  Off,
  /// One very short note: the briefest, so it does not wear.
  #[default]
  Blip,
  /// The same very short note, a little higher.
  Pip,
  /// Two notes, low then high.
  Rise,
  /// Two notes, a small step up.
  Step,
  /// The high note twice.
  Double,
  /// Three quick notes up.
  Climb,
  /// A short note, then a longer higher one.
  Lift,
}

/// One piece of a tone: a note in hertz or a rest, each with its length in milliseconds.
#[derive(Clone, Copy)]
enum Part {
  Note(f32, u32),
  Rest(u32),
}

const LOW: f32 = 1760.0;
const MID: f32 = 2217.46;
const HIGH: f32 = 2637.02;
/// The note of [`StartTone::Blip`], between [`MID`] and [`HIGH`].
const BLIP: f32 = 2487.0;

/// The peak of a tone, of full scale: well under speech, since it is heard at every start.
const LEVEL: f32 = 0.10;

/// How many samples a note takes to start and to stop: a millisecond, short enough to sound cut off, long enough
/// not to click.
const EDGE: f32 = 24.0;

impl StartTone {
  /// Every choice, in the order a menu lists them.
  pub const ALL: [Self; 8] = [
    Self::Off,
    Self::Blip,
    Self::Pip,
    Self::Rise,
    Self::Step,
    Self::Double,
    Self::Climb,
    Self::Lift,
  ];

  /// The tone as audio at [`SAMPLE_RATE`]; `None` for [`StartTone::Off`].
  #[must_use]
  pub fn pcm(self) -> Option<Pcm> {
    let parts = self.parts();
    if parts.is_empty() {
      return None;
    }
    let mut pcm = Pcm::new();
    for part in parts {
      match *part {
        Part::Rest(ms) => pcm.resize(pcm.len() + samples(ms), 0),
        Part::Note(hertz, ms) => note(&mut pcm, hertz, samples(ms)),
      }
    }
    Some(pcm)
  }

  const fn parts(self) -> &'static [Part] {
    use Part::{Note, Rest};
    match self {
      Self::Off => &[],
      Self::Blip => &[Note(BLIP, 24)],
      Self::Pip => &[Note(HIGH, 24)],
      Self::Rise => &[Note(LOW, 40), Rest(45), Note(HIGH, 40)],
      Self::Step => &[Note(LOW, 40), Rest(40), Note(MID, 45)],
      Self::Double => &[Note(HIGH, 35), Rest(40), Note(HIGH, 35)],
      Self::Climb => &[Note(LOW, 32), Rest(30), Note(MID, 32), Rest(30), Note(HIGH, 40)],
      Self::Lift => &[Note(MID, 30), Rest(35), Note(HIGH, 75)],
    }
  }
}

/// How many samples `ms` milliseconds are.
#[allow(clippy::as_conversions, reason = "a few thousand samples fit any usize")]
const fn samples(ms: u32) -> usize {
  (SAMPLE_RATE * ms / 1000) as usize
}

/// Appends `len` samples of a pure tone at `hertz`, level throughout with brief edges.
#[allow(
  clippy::as_conversions,
  clippy::cast_precision_loss,
  clippy::cast_possible_truncation,
  reason = "sample counts are a few thousand, and the level keeps every sample far inside i16"
)]
fn note(pcm: &mut Pcm, hertz: f32, len: usize) {
  let step = std::f32::consts::TAU * hertz / SAMPLE_RATE as f32;
  pcm.extend((0..len).map(|index| {
    let fade = (index as f32 / EDGE).min((len - index) as f32 / EDGE).min(1.0);
    ((index as f32 * step).sin() * fade * LEVEL * f32::from(i16::MAX)) as i16
  }));
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn off_is_silent_and_every_other_tone_is_short_and_quiet() {
    assert_eq!(StartTone::Off.pcm(), None);
    for tone in StartTone::ALL.into_iter().filter(|tone| *tone != StartTone::Off) {
      let pcm = tone.pcm().expect("a tone has audio");
      assert!(pcm.len() < samples(250), "{tone:?} is over before the person speaks");
      let peak = pcm.iter().map(|sample| sample.unsigned_abs()).max().expect("audio");
      assert!((2500..=3300).contains(&peak), "{tone:?} peaks at {peak}");
      assert_eq!(
        (pcm[0], pcm[pcm.len() - 1].unsigned_abs() < 400),
        (0, true),
        "{tone:?} starts and ends without a click"
      );
    }
  }
}
