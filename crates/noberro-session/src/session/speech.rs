//! How much of an answer has been heard, so the panel shows its words as they are spoken.
//!
//! The provider sends an answer's whole transcript within a second or two, while its audio plays for much longer.
//! The text a listener has heard is the share of the answer's audio the output device has taken (a stream position,
//! not a clock), mapped onto the transcript by characters. While audio is still arriving the answer's length is
//! estimated from its text at a usual speaking rate.

/// Samples one character of speech takes on average at 24 kHz and normal speed (about 15 characters a second).
const SAMPLES_PER_CHAR: u64 = 1_600;

/// One answer being spoken.
#[derive(Debug, Clone, Default)]
pub struct Speech {
  /// The transcript line it belongs to, once its text started.
  pub line: Option<u64>,
  /// Its transcript so far.
  pub text: String,
  /// Stream position of its first sample.
  start: Option<u64>,
  /// Samples of speech received.
  received: u64,
  /// The pauses played inside it, each as the stream position of its first sample and its length.
  gaps: Vec<(u64, u64)>,
  /// All its audio has arrived.
  complete: bool,
  /// Samples heard when playback was cut (barge-in, stop).
  cut: Option<u64>,
  /// The character count last reported.
  pub shown: Option<usize>,
  /// The speaking speed in hundredths (0 means normal), which paces text whose audio is still arriving.
  speed: u16,
}

impl Speech {
  /// A new answer spoken at `speed`.
  pub fn paced(speed: crate::config::Speed) -> Self {
    Self {
      speed: speed.hundredths(),
      ..Self::default()
    }
  }

  /// Samples one character takes at this answer's speed.
  fn samples_per_char(&self) -> u64 {
    match self.speed {
      0 | 100 => SAMPLES_PER_CHAR,
      speed => SAMPLES_PER_CHAR * 100 / u64::from(speed),
    }
  }

  /// `samples` more audio, queued at stream position `queued` (where the first of them goes).
  pub fn audio(&mut self, queued: u64, samples: u64) {
    self.start.get_or_insert(queued);
    self.received += samples;
  }

  /// `samples` of a pause, queued at stream position `queued`: played, and no part of what is said.
  pub fn gap(&mut self, queued: u64, samples: u64) {
    if self.start.is_none() {
      return;
    }
    match self.gaps.last_mut() {
      Some((start, length)) if *start + *length == queued => *length += samples,
      _ => self.gaps.push((queued, samples)),
    }
  }

  /// All audio of the answer has arrived.
  pub const fn complete(&mut self) {
    self.complete = true;
  }

  /// Playback stopped at stream position `played`: the text stays where the audio stopped.
  pub fn cut(&mut self, played: u64) {
    if self.cut.is_none() {
      self.cut = Some(self.heard(played));
    }
  }

  /// The answer may have been cut before its transcript arrived. Map the frozen position once
  /// the words are known, not the device position after the queue was discarded.
  pub(super) fn cut_chars(&self) -> Option<usize> {
    self.cut.map(|position| self.revealed(position))
  }

  /// The answer is over: complete or cut. Audio or text after this belongs to the next answer.
  pub const fn over(&self) -> bool {
    self.complete || self.cut.is_some()
  }

  /// Whether it has audio at all.
  pub const fn has_audio(&self) -> bool {
    self.start.is_some()
  }

  /// Samples of it heard with the output at stream position `played`.
  pub fn heard(&self, played: u64) -> u64 {
    if let Some(cut) = self.cut {
      return cut;
    }
    let paused: u64 = self
      .gaps
      .iter()
      .map(|(start, length)| played.saturating_sub(*start).min(*length))
      .sum();
    self.start.map_or(0, |start| {
      played.saturating_sub(start).saturating_sub(paused).min(self.received)
    })
  }

  /// Whether nothing more will be revealed: cut, or complete and heard to the end.
  pub fn finished(&self, played: u64) -> bool {
    self.cut.is_some() || (self.complete && self.heard(played) >= self.received)
  }

  /// How many characters of the text have been heard with the output at stream position `played`, rounded up to the
  /// end of the word being spoken.
  pub fn revealed(&self, played: u64) -> usize {
    let chars = self.text.chars().count();
    let heard = self.heard(played);
    if self.cut.is_none() && self.complete && heard >= self.received {
      return chars;
    }
    let total = if self.complete {
      self.received
    } else {
      self.received.max(widen(chars).saturating_mul(self.samples_per_char()))
    };
    if total == 0 {
      return 0;
    }
    let at = narrow(u128::from(widen(chars)) * u128::from(heard) / u128::from(total)).min(chars);
    word_end(&self.text, at)
  }

  /// How long its audio is so far and how much was heard, in ms, for logs.
  pub fn timing_ms(&self, played: u64) -> (u64, u64) {
    (self.heard(played) / 24, self.received / 24)
  }
}

/// `at` moved forward to the end of the word it falls in.
fn word_end(text: &str, at: usize) -> usize {
  if at == 0 {
    return 0;
  }
  let rest = text.chars().skip(at).take_while(|c| !c.is_whitespace()).count();
  at + rest
}

fn widen(count: usize) -> u64 {
  u64::try_from(count).unwrap_or(u64::MAX)
}

fn narrow(value: u128) -> usize {
  usize::try_from(value).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
  use super::*;

  /// An answer of `text` whose `seconds` of audio all arrived, queued from stream position 1000.
  fn answer(text: &str, seconds: u64) -> Speech {
    let mut speech = Speech {
      text: text.to_owned(),
      ..Speech::default()
    };
    speech.audio(1_000, seconds * 24_000);
    speech.complete();
    speech
  }

  const TEXT: &str = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen";

  #[test]
  fn half_the_audio_heard_shows_about_half_the_text_and_all_of_it_at_the_end() {
    let speech = answer(TEXT, 10);
    assert_eq!(speech.revealed(1_000), 0, "nothing heard yet");
    let half = speech.revealed(1_000 + 5 * 24_000);
    let chars = TEXT.chars().count();
    assert!(half >= chars / 2 && half <= chars / 2 + 8, "{half} of {chars}");
    assert!(TEXT.chars().nth(half).is_none_or(char::is_whitespace), "ends at a word");
    assert_eq!(speech.revealed(1_000 + 10 * 24_000), chars);
    assert!(speech.finished(1_000 + 10 * 24_000));
    assert!(!speech.finished(1_000 + 9 * 24_000));
  }

  #[test]
  fn a_pause_played_inside_an_answer_holds_the_text_where_the_speech_stopped() {
    let mut speech = Speech {
      text: TEXT.to_owned(),
      ..Speech::default()
    };
    // Two seconds of speech, a second of pause, then two more seconds of speech.
    speech.audio(1_000, 2 * 24_000);
    speech.gap(1_000 + 2 * 24_000, 12_000);
    speech.gap(1_000 + 2 * 24_000 + 12_000, 12_000);
    speech.audio(1_000 + 3 * 24_000, 2 * 24_000);
    speech.complete();
    let at_pause = speech.revealed(1_000 + 2 * 24_000);
    assert_eq!(
      speech.revealed(1_000 + 3 * 24_000),
      at_pause,
      "the pause reveals nothing"
    );
    assert!(speech.revealed(1_000 + 4 * 24_000) > at_pause);
    assert!(!speech.finished(1_000 + 4 * 24_000));
    assert!(speech.finished(1_000 + 5 * 24_000));
  }

  #[test]
  fn a_cut_freezes_the_text_where_the_audio_stopped() {
    let mut speech = answer(TEXT, 10);
    let before = speech.revealed(1_000 + 3 * 24_000);
    // After a flush the device position jumps past the dropped audio.
    speech.cut(1_000 + 3 * 24_000);
    assert_eq!(speech.revealed(1_000 + 10 * 24_000), before);
    assert!(speech.finished(0) && speech.over());
  }

  #[test]
  fn a_late_transcript_delta_does_not_jump_to_the_end() {
    let mut speech = Speech {
      text: "First sentence of a long answer.".to_owned(),
      ..Speech::default()
    };
    speech.audio(0, 2 * 24_000);
    let early = speech.revealed(24_000);
    speech
      .text
      .push_str(" And then a much longer second part that arrives a moment later than the first part.");
    speech.audio(2 * 24_000, 4 * 24_000);
    let later = speech.revealed(24_000);
    let chars = speech.text.chars().count();
    assert!(later < chars / 2, "one second of six heard: {later} of {chars}");
    assert!(later + 10 >= early, "never far back: {early} then {later}");
  }

  #[test]
  fn the_pace_of_unfinished_answers_follows_the_speaking_speed() {
    let text = TEXT.repeat(4);
    let shown = |speed: f64| {
      let mut speech = Speech {
        text: text.clone(),
        ..Speech::paced(crate::config::Speed::new(speed))
      };
      speech.audio(0, 24_000);
      speech.revealed(24_000)
    };
    let (slow, normal, fast) = (shown(0.75), shown(1.0), shown(1.5));
    assert!(slow < normal && normal < fast, "{slow} {normal} {fast}");
    assert!(
      (18..=32).contains(&fast),
      "about 22 characters a second at 1.5x: {fast}"
    );
  }

  #[test]
  fn a_finished_answer_follows_its_audio_at_any_speed() {
    let mut speech = Speech {
      text: TEXT.to_owned(),
      ..Speech::paced(crate::config::Speed::new(1.5))
    };
    speech.audio(0, 4 * 24_000);
    speech.complete();
    let chars = TEXT.chars().count();
    let half = speech.revealed(2 * 24_000);
    assert!(half >= chars / 2 && half <= chars / 2 + 8, "{half} of {chars}");
  }

  #[test]
  fn text_that_outruns_its_audio_is_paced_at_a_speaking_rate() {
    let mut speech = Speech {
      text: TEXT.repeat(4),
      ..Speech::default()
    };
    speech.audio(0, 24_000);
    let shown = speech.revealed(24_000);
    assert!(
      shown < 40,
      "one second of an unfinished answer shows about 15 characters: {shown}"
    );
    assert!(!speech.finished(24_000));
  }
}
