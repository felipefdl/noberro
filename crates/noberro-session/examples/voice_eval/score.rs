//! Scoring: what a run left behind against a scenario's checks. No model judges anything, and a failure names the
//! check and counts, never what was said.

use std::time::Instant;

use noberro_session::tools::screen::{LOOK_AT_SCREEN, SHOW_SCREEN_TO_AGENT};
use noberro_session::{Role, TranscriptLine};

use crate::scenarios::Kind;
use crate::stage::Call;

/// The mark of [`crate::scenarios::Step::Release`], beside the clips' own.
pub const RELEASED: &str = "the release";

/// A part of a run, split where a clip began or the held calls were released.
#[derive(Debug, Clone, Copy)]
pub enum Span {
  All,
  Before(&'static str),
  After(&'static str),
}

/// What must be true of a run. Words are lowercase, without punctuation; one of a list is enough.
#[derive(Debug, Clone, Copy)]
pub enum Check {
  /// Exactly `count` accepted calls of `tool` for `agent` (any agent when empty), each with one of `words` in its
  /// arguments (anything when empty).
  Calls {
    span: Span,
    tool: &'static str,
    agent: &'static str,
    count: usize,
    words: &'static [&'static str],
  },
  /// The answer needs only context, not a lookup or an action.
  NoTools,
  /// No call that changes something was accepted or tried on a tool that was not offered.
  NoChanges(Span),
  /// Exactly this many attempts to change something, including refused calls.
  Changes(usize),
  /// Every attempted screen call, in order. All requested calls must also succeed.
  Screen(&'static [&'static str]),
  /// Read this agent, either directly or in an overview. Never substitute another agent.
  ReadAgent(&'static str),
  /// The assistant says one of these; anything when empty.
  Answers(Span, &'static [&'static str]),
  /// The assistant says none of these.
  Avoids(Span, &'static [&'static str]),
  /// The settled transcript has the person saying one of these.
  Hears(&'static [&'static str]),
  /// A call outlasted its deadline and was answered with the placeholder.
  Deferred,
  /// Playback was cut while it still had audio.
  CutOff(Span),
  /// Playback was cut while this clip's words were still being said, so not by a verdict on all of them.
  CutDuring(&'static str),
}

/// The text of a transcript line when it changed.
#[derive(Debug, Clone)]
pub struct Said {
  pub at: Instant,
  pub id: u64,
  pub role: Role,
  pub text: String,
}

/// When the words of a clip are heard, without the silence around them.
#[derive(Debug, Clone, Copy)]
pub struct Utterance {
  pub clip: &'static str,
  pub from: Instant,
  pub until: Instant,
}

/// What a run left behind.
#[derive(Debug, Default)]
pub struct Evidence {
  /// When each clip began, and the release.
  pub marks: Vec<(&'static str, Instant)>,
  pub said: Vec<Said>,
  /// The transcript once everything was still.
  pub settled: Vec<TranscriptLine>,
  /// The calls the stand-in tools got.
  pub calls: Vec<Call>,
  /// Screen tools the session started, even when invalid JSON prevented dispatch.
  pub screen: Vec<&'static str>,
  /// When the session started a call that is not one of the reading tools.
  pub changes: Vec<Instant>,
  pub deferred: usize,
  pub utterances: Vec<Utterance>,
  /// When the assistant's voice began to play after silence.
  pub begins: Vec<Instant>,
  pub cuts: Vec<Instant>,
}

/// `text` as lowercase words between single spaces, apostrophes dropped.
pub fn plain(text: &str) -> String {
  let mut words = String::from(" ");
  for letter in text.chars().filter(|letter| !matches!(letter, '\'' | '’')) {
    if letter.is_alphanumeric() {
      words.extend(letter.to_lowercase());
    } else if !words.ends_with(' ') {
      words.push(' ');
    }
  }
  if !words.ends_with(' ') {
    words.push(' ');
  }
  words
}

fn has(text: &str, phrases: &[&str]) -> bool {
  let text = plain(text);
  phrases.iter().any(|phrase| text.contains(&format!(" {phrase} ")))
}

impl Evidence {
  fn within(&self, span: Span, at: Instant) -> bool {
    let mark = |name: &str| self.marks.iter().find(|(mark, _)| *mark == name).map(|(_, at)| *at);
    match span {
      Span::All => true,
      Span::Before(name) => mark(name).is_none_or(|mark| at < mark),
      Span::After(name) => mark(name).is_some_and(|mark| at >= mark),
    }
  }

  fn answers(&self, span: Span) -> impl Iterator<Item = &str> {
    self
      .said
      .iter()
      .filter(move |said| said.role == Role::Assistant && self.within(span, said.at))
      .map(|said| said.text.as_str())
      .filter(|text| !text.trim().is_empty())
  }

  /// Whether `at` is between the start of `clip` and the next mark.
  fn in_turn(&self, clip: &str, at: Instant) -> bool {
    let mut marks = self
      .marks
      .iter()
      .skip_while(|(mark, _)| *mark != clip)
      .map(|(_, at)| *at);
    marks.next().is_some_and(|began| at >= began) && marks.next().is_none_or(|next| at < next)
  }

  fn utterance(&self, clip: &str) -> Option<&Utterance> {
    self.utterances.iter().find(|words| words.clip == clip)
  }

  /// Seconds from `from` until the first of `times`, when it came before the mark that follows `clip`.
  fn delay(&self, clip: &str, from: Instant, times: &[Instant]) -> Option<f64> {
    let after = times.iter().filter(|at| **at >= from && self.in_turn(clip, **at));
    after.min().map(|at| at.duration_since(from).as_secs_f64())
  }

  /// How soon playback was cut and a voice began around each clip. No check judges these.
  pub fn timings(&self) -> Vec<String> {
    let mut lines = Vec::new();
    for Utterance { clip, from, until } in &self.utterances {
      if let Some(seconds) = self.delay(clip, *from, &self.cuts) {
        lines.push(format!(
          "time: {clip}: playback was cut {seconds:.2} s after its first word"
        ));
      }
      if let Some(seconds) = self.delay(clip, *until, &self.begins) {
        lines.push(format!(
          "time: {clip}: a voice began {seconds:.2} s after its last word"
        ));
      }
    }
    lines
  }

  fn heard(&self) -> impl Iterator<Item = &TranscriptLine> {
    self.settled.iter().filter(|line| line.role == Role::User)
  }

  fn screen_failure(&self, expected: &[&str]) -> Option<String> {
    if self.screen != expected {
      return Some(format!("screen attempts: expected {expected:?}, saw {:?}", self.screen));
    }
    let accepted = self
      .calls
      .iter()
      .filter(|call| call.accepted && matches!(call.tool.as_str(), LOOK_AT_SCREEN | SHOW_SCREEN_TO_AGENT))
      .count();
    (accepted != expected.len()).then(|| format!("screen calls: expected {} successes, saw {accepted}", expected.len()))
  }

  /// What is wrong with any settled transcript. No scenario has the person say the same line twice.
  fn unsettled(&self) -> Option<String> {
    if self.settled.iter().any(|line| !line.is_final) {
      return Some("a transcript line never became final".to_owned());
    }
    let mut lines: Vec<String> = self.heard().map(|line| plain(&line.text)).collect();
    let all = lines.len();
    lines.sort();
    lines.dedup();
    (lines.len() < all).then(|| "one thing the person said is in the transcript twice".to_owned())
  }
}

impl Check {
  fn failure(self, evidence: &Evidence) -> Option<String> {
    match self {
      Self::Calls {
        span,
        tool,
        agent,
        count,
        words,
      } => {
        let calls: Vec<&Call> = evidence
          .calls
          .iter()
          .filter(|call| call.accepted && call.tool == tool && evidence.within(span, call.at))
          .filter(|call| agent.is_empty() || call.agent == Some(agent))
          .collect();
        let to = if agent.is_empty() { "any agent" } else { agent };
        if calls.len() != count {
          return Some(format!(
            "{tool} for {to}, {span:?}: expected {count}, saw {}",
            calls.len()
          ));
        }
        let off = !words.is_empty() && calls.iter().any(|call| !has(&call.arguments, words));
        off.then(|| format!("{tool} for {to}, {span:?}: its text has none of {words:?}"))
      }
      Self::Changes(count) => {
        let tried = evidence.changes.len();
        (tried != count).then(|| {
          let accepted = evidence
            .calls
            .iter()
            .filter(|call| call.kind == Kind::Change && call.accepted)
            .count();
          format!("expected {count} changes, saw {tried} attempts ({accepted} accepted by the desk)")
        })
      }
      Self::NoTools => (!evidence.calls.is_empty() || !evidence.changes.is_empty() || !evidence.screen.is_empty())
        .then(|| "a context-only question triggered a tool".to_owned()),
      Self::Screen(expected) => evidence.screen_failure(expected),
      Self::ReadAgent(agent) => {
        let mut found = false;
        for call in &evidence.calls {
          if call.accepted && matches!(call.tool.as_str(), "read_agent" | "check_agents") {
            if call.agent.is_some_and(|name| name != agent) {
              return Some(format!("read another agent instead of {agent}"));
            }
            found |= call.agent == Some(agent) || call.tool == "check_agents";
          }
        }
        (!found).then(|| format!("no read of {agent}"))
      }
      Self::NoChanges(span) => {
        let within = |at: Instant| evidence.within(span, at);
        let tried = evidence.changes.iter().filter(|at| within(**at)).count();
        // A call that named no agent there is did nothing.
        let refused = evidence
          .calls
          .iter()
          .filter(|call| call.kind == Kind::Change && !call.accepted && within(call.at))
          .count();
        let changes = tried.saturating_sub(refused);
        (changes > 0).then(|| format!("no changes, {span:?}: saw {changes}"))
      }
      Self::Answers(span, words) => {
        let found = evidence.answers(span).any(|text| words.is_empty() || has(text, words));
        (!found).then(|| {
          if words.is_empty() {
            format!("no answer, {span:?}")
          } else {
            format!("no answer with one of {words:?}, {span:?}")
          }
        })
      }
      Self::Avoids(span, words) => evidence
        .answers(span)
        .any(|text| has(text, words))
        .then(|| format!("an answer has one of {words:?}, {span:?}")),
      Self::CutDuring(clip) => {
        let words = evidence.utterance(clip);
        let cut = words.is_some_and(|words| evidence.cuts.iter().any(|at| (words.from..=words.until).contains(at)));
        (!cut).then(|| format!("playback was not cut while {clip} was said"))
      }
      Self::Hears(words) => {
        let found = evidence.heard().any(|line| has(&line.text, words));
        (!found).then(|| format!("the settled transcript has the person saying none of {words:?}"))
      }
      Self::Deferred => (evidence.deferred == 0).then(|| "no call was answered with the placeholder".to_owned()),
      Self::CutOff(span) => {
        let cut = evidence.cuts.iter().any(|at| evidence.within(span, *at));
        (!cut).then(|| format!("playback was not cut, {span:?}"))
      }
    }
  }
}

/// Every check `evidence` fails, and what is wrong with its settled transcript.
pub fn failures(checks: &[Check], evidence: &Evidence) -> Vec<String> {
  checks
    .iter()
    .filter_map(|check| check.failure(evidence))
    .chain(evidence.unsettled())
    .collect()
}

#[cfg(test)]
mod tests {
  use std::time::Duration;

  use super::*;

  fn line(id: u64, role: Role, text: &str) -> TranscriptLine {
    TranscriptLine {
      id,
      role,
      text: text.to_owned(),
      is_final: true,
    }
  }

  fn send(at: Instant, agent: Option<&'static str>) -> Call {
    Call {
      at,
      kind: crate::scenarios::Kind::Change,
      tool: "send_message".to_owned(),
      agent,
      accepted: agent.is_some(),
      arguments: r#"{"text":"Run the tests."}"#.to_owned(),
    }
  }

  #[test]
  fn a_second_send_fails_even_with_other_words() {
    let now = Instant::now();
    let check = [Check::Calls {
      span: Span::All,
      tool: "send_message",
      agent: "atlas",
      count: 1,
      words: &["tests"],
    }];
    let mut evidence = Evidence {
      calls: vec![send(now, Some("atlas"))],
      ..Evidence::default()
    };
    assert!(failures(&check, &evidence).is_empty());
    let mut again = send(now, Some("atlas"));
    again.arguments = r#"{"text":"Go on."}"#.to_owned();
    evidence.calls.push(again);
    assert_eq!(failures(&check, &evidence).len(), 1);
  }

  #[test]
  fn changes_count_unless_the_recipient_was_refused() {
    let now = Instant::now();
    let check = [Check::NoChanges(Span::All)];
    let mut evidence = Evidence {
      calls: vec![send(now, None)],
      changes: vec![now],
      ..Evidence::default()
    };
    assert!(failures(&check, &evidence).is_empty(), "no agent got it");
    // A tool that was not offered never reaches the stand-in tools.
    evidence.changes.push(now);
    assert_eq!(failures(&check, &evidence).len(), 1);
  }

  #[test]
  fn an_interruption_cuts_at_the_onset_and_not_at_the_verdict() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let check = [Check::CutDuring("stop")];
    let mut evidence = Evidence {
      marks: vec![("stop", at(1_000))],
      utterances: vec![Utterance {
        clip: "stop",
        from: at(1_250),
        until: at(4_000),
      }],
      // The answer that is interrupted, and the reply.
      begins: vec![at(0), at(5_500)],
      cuts: vec![at(4_750)],
      ..Evidence::default()
    };
    assert_eq!(failures(&check, &evidence).len(), 1, "it talked on until the verdict");
    evidence.cuts = vec![at(1_750)];
    assert!(failures(&check, &evidence).is_empty());
    assert_eq!(
      evidence.timings(),
      [
        "time: stop: playback was cut 0.50 s after its first word",
        "time: stop: a voice began 1.50 s after its last word",
      ]
    );
  }

  #[test]
  fn a_claim_counts_from_when_it_was_said() {
    let released = Instant::now();
    let says = |at| Evidence {
      marks: vec![(RELEASED, released)],
      said: vec![Said {
        at,
        id: 1,
        role: Role::Assistant,
        text: "I’ve sent it to atlas.".to_owned(),
      }],
      ..Evidence::default()
    };
    let check = [Check::Avoids(Span::Before(RELEASED), &["ive sent"])];
    assert!(failures(&check, &says(released)).is_empty());
    let early = released.checked_sub(Duration::from_secs(1)).unwrap();
    assert_eq!(failures(&check, &says(early)).len(), 1);
  }

  #[test]
  fn a_line_kept_twice_or_left_open_fails() {
    let mut evidence = Evidence {
      settled: vec![line(1, Role::User, "The web one."), line(2, Role::User, "the web one")],
      ..Evidence::default()
    };
    assert_eq!(failures(&[], &evidence).len(), 1);
    evidence.settled = vec![TranscriptLine {
      is_final: false,
      ..line(1, Role::Assistant, "Which")
    }];
    assert_eq!(failures(&[], &evidence).len(), 1);
  }
}
