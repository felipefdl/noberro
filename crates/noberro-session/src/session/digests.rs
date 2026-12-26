//! Background summaries belong to agents. The few visible answers kept for follow-up questions
//! belong to the conversation instead. Neither cache goes into shared transcript storage.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher as _};
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use crate::prompts::{self, DigestEntry, WorkDetail};
use crate::tools::Mention;

const DIGEST_CHARS: usize = 250;
const SECTION_CHARS: usize = 4_000;
const RECENT_TOPICS: usize = 3;
/// As much terminal text as one automatic screen read, shared across the recent topics.
pub(super) const DETAIL_CHARS: usize = 6_000;

/// The work and answer as of one report. A later assignment must not change a queued announcement.
#[derive(Clone, Default)]
pub(super) struct Evidence {
  pub(super) request: Option<Arc<str>>,
  pub(super) terminal: Option<Arc<str>>,
}

impl Evidence {
  pub(super) fn detail<'a>(&'a self, agent: &'a Mention) -> WorkDetail<'a> {
    WorkDetail {
      agent,
      request: self.request.as_deref(),
      terminal: self.terminal.as_deref(),
    }
  }
}

/// Frames of the progress marks agents animate: Braille dots, and the stars Claude Code cycles through.
const fn spinner(c: char) -> bool {
  matches!(c, '\u{2800}'..='\u{28ff}' | '*' | '·' | '✢' | '✳' | '✶' | '✻' | '✽')
}

/// Whether a line shows a running timer after its text, as in `… (9s` or `… (2m 14s`. An ellipsis alone can be cut text.
fn timed(line: &str) -> bool {
  line
    .split_once("… (")
    .and_then(|(_, status)| status.split_whitespace().next())
    .and_then(|word| word.trim_end_matches(')').strip_suffix(['s', 'm', 'h']))
    .is_some_and(|number| number.parse::<u32>().is_ok())
}

/// Raw material stays local to the read and, for current work only, the bounded follow-up cache.
/// Compare the content, not the position of wraps or frames of a spinner. Keep meaningful numbers.
pub(super) fn fingerprint(screen: &str) -> u64 {
  let mut hash = DefaultHasher::new();
  for line in screen.lines() {
    let starred = line.trim_start().starts_with(spinner) && line.contains('…');
    let animated = line.contains(|c| matches!(c, '\u{2800}'..='\u{28ff}'))
      || line.contains("esc to interrupt")
      || line.contains("tok/s")
      || starred && timed(line);
    for word in line.split_whitespace() {
      // The star also moves before the timer appears.
      if starred && word.chars().all(spinner) {
        continue;
      }
      if animated {
        let part = word.trim_start_matches(['(', '⇣', '⇡', '↓', '↑']);
        let number = part.trim_end_matches([')', 's', 'm', 'h', 'k', '%']);
        if word.chars().all(|c| spinner(c) || matches!(c, '↓' | '↑'))
          || (number != word || line.ends_with("tok/s")) && number.parse::<f64>().is_ok()
        {
          continue;
        }
      }
      word.hash(&mut hash);
    }
  }
  hash.finish()
}

/// Keep the newest part, even when a source other than the built-in one supplies a larger screen.
pub(super) fn tail(text: &str, limit: usize) -> &str {
  if text.len() <= limit {
    return text;
  }
  text
    .char_indices()
    .rev()
    .nth(limit)
    .map_or(text, |(at, c)| text.split_at(at + c.len_utf8()).1)
}

pub(super) struct Sample {
  pub(super) captured: Instant,
  pub(super) fingerprint: Option<u64>,
}

struct Digest {
  agent: Mention,
  /// Empty when the model found nothing to summarize. The same screen is then not sent again.
  text: String,
  sample: Sample,
}

#[derive(Default)]
pub(super) struct Digests {
  kept: HashMap<String, Digest>,
  /// The latest attempt to read each agent, failed ones included. It rotates a busy workspace through the bounded
  /// batch, even when an agent's visible output never changes or can't be read.
  checked: HashMap<String, u64>,
  /// Most recently discussed first. A notification, an overview or a change of window is not a discussion.
  topics: Vec<(Mention, Evidence)>,
  last_conversation: Option<Instant>,
  /// The context differs from what a prompt last stated. Every change here sets it, whichever job made it.
  changed: bool,
}

impl Digests {
  pub(super) fn is_empty(&self) -> bool {
    self.kept.is_empty() && self.topics.is_empty()
  }

  pub(super) fn agent(&self, address: &str) -> Option<&Mention> {
    self.kept.get(address).map(|digest| &digest.agent)
  }

  pub(super) fn last_check(&self, agent: &Mention) -> u64 {
    self.checked.get(&agent.address).copied().unwrap_or_default()
  }

  pub(super) fn checking(&mut self, address: &str, token: u64) {
    self.checked.insert(address.to_owned(), token);
  }

  pub(super) const fn changed(&self) -> bool {
    self.changed
  }

  pub(super) const fn published(&mut self) {
    self.changed = false;
  }

  /// The same evidence can remain on screen across many polls.
  pub(super) fn unchanged(&mut self, agent: &Mention, fingerprint: Option<u64>) -> bool {
    let Some(digest) = self.kept.get_mut(&agent.address) else {
      return false;
    };
    if fingerprint.is_none() || digest.sample.fingerprint != fingerprint {
      return false;
    }
    digest.agent.clone_from(agent);
    true
  }

  pub(super) fn invalidate(&mut self, address: &str) {
    self.changed |= self.kept.remove(address).is_some();
  }

  /// A new request supersedes the previous answer even if the same terminal handles both.
  pub(super) fn discuss(&mut self, agent: &Mention, request: Option<&str>, replaced: bool) {
    let known = self.topics.iter().position(|(known, _)| known.address == agent.address);
    self.changed |= known != Some(0) || replaced;
    let mut evidence = known.map_or_else(Evidence::default, |index| self.topics.remove(index).1);
    if replaced {
      evidence = Evidence::default();
      self.invalidate(&agent.address);
    }
    if let Some(request) = request
      && evidence.request.as_deref() != Some(request)
    {
      evidence.request = Some(Arc::from(request));
      self.changed = true;
    }
    self.topics.insert(0, (agent.clone(), evidence));
    self.topics.truncate(RECENT_TOPICS);
  }

  pub(super) fn current(&self, address: &str) -> bool {
    self.topics.first().is_some_and(|(agent, _)| agent.address == address)
  }

  pub(super) fn discussing(&self, address: &str) -> bool {
    self.topics.iter().any(|(agent, _)| agent.address == address)
  }

  pub(super) fn needs_answer(&self, address: &str) -> bool {
    self
      .topics
      .iter()
      .any(|(agent, evidence)| agent.address == address && evidence.terminal.is_none())
  }

  pub(super) fn answer(&mut self, agent: &Mention, screen: Option<Arc<str>>) {
    if let Some((known, evidence)) = self.topics.iter_mut().find(|(known, _)| known.address == agent.address) {
      known.clone_from(agent);
      self.changed |= evidence.terminal != screen;
      evidence.terminal = screen;
    }
  }

  pub(super) fn end_conversation(&mut self) {
    self.last_conversation = Some(Instant::now());
  }

  pub(super) fn forget_conversation(&mut self) {
    self.changed |= !self.topics.is_empty();
    self.topics.clear();
    self.last_conversation = None;
  }

  /// Prune by stable address, not title. Updating activity must never redate an old answer.
  pub(super) fn retain(&mut self, live: &[Mention]) {
    let before = self.kept.len() + self.topics.len();
    self.kept.retain(|address, digest| {
      let Some(agent) = live.iter().find(|agent| agent.address == *address) else {
        return false;
      };
      digest.agent.active_ms = agent.active_ms.or(digest.agent.active_ms);
      true
    });
    self
      .topics
      .retain(|(known, _)| live.iter().any(|agent| agent.address == known.address));
    self
      .checked
      .retain(|address, _| live.iter().any(|agent| agent.address == *address));
    self.changed |= before != self.kept.len() + self.topics.len();
  }

  pub(super) fn keep(&mut self, agent: Mention, text: &str, sample: Sample) -> usize {
    let text = prompts::shorten(text.trim(), DIGEST_CHARS);
    let chars = text.chars().count();
    self.changed = true;
    self.kept.insert(agent.address.clone(), Digest { agent, text, sample });
    chars
  }

  /// Recency orders the notes. Each note dates the evidence itself, not the terminal's last state change.
  fn section(&self) -> Option<String> {
    let mut digests: Vec<_> = self.kept.values().filter(|digest| !digest.text.is_empty()).collect();
    digests.sort_by_key(|digest| (std::cmp::Reverse(digest.agent.active_ms), &digest.agent.address));
    let entries: Vec<_> = digests
      .into_iter()
      .map(|digest| {
        let text = if self.last_conversation.is_some_and(|last| digest.sample.captured > last) {
          prompts::shorten(
            &format!("Updated since last conversation: {}", digest.text),
            DIGEST_CHARS,
          )
        } else {
          digest.text.clone()
        };
        DigestEntry {
          project: digest.agent.project.clone(),
          address: digest.agent.address.clone(),
          age: Some(age(digest.sample.captured.elapsed())),
          text,
        }
      })
      .collect();
    prompts::digests_section(&entries, SECTION_CHARS)
  }

  /// Silent background for both chat and voice. The most recent answer gets first use of the budget.
  pub(super) fn context(&self) -> Option<String> {
    let mut section = self.section().unwrap_or_default();
    let mut remaining = DETAIL_CHARS;
    let details: Vec<_> = self
      .topics
      .iter()
      .map(|(agent, evidence)| {
        let mut detail = evidence.detail(agent);
        detail.terminal = detail.terminal.filter(|_| remaining > 0).map(|screen| {
          let text = tail(screen, remaining);
          remaining -= text.chars().count();
          text
        });
        detail
      })
      .collect();
    if let Some(work) = prompts::work_context(&details) {
      if !section.is_empty() {
        section.push_str("\n\n");
      }
      section.push_str(&work);
    }
    (!section.is_empty()).then_some(section)
  }
}

fn age(elapsed: Duration) -> String {
  let minutes = elapsed.as_secs() / 60;
  match minutes {
    0 => "just now".to_owned(),
    1..60 => format!("{minutes} min ago"),
    60..1440 => format!("{} h ago", minutes / 60),
    _ => format!("{} days ago", minutes / 1440),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn agent(address: &str) -> Mention {
    Mention {
      address: address.to_owned(),
      project: "studio".to_owned(),
      title: String::new(),
      state: "done".to_owned(),
      label: format!("the agent at {address}"),
      active_ms: None,
    }
  }

  #[test]
  fn returning_to_an_earlier_topic_changes_the_context() {
    let (first, second) = (agent("t1"), agent("t2"));
    let mut digests = Digests::default();
    digests.discuss(&first, None, false);
    digests.discuss(&second, None, false);
    digests.published();

    digests.discuss(&second, None, false);
    assert!(!digests.changed(), "already the current topic");

    digests.discuss(&first, None, false);
    assert!(digests.changed());
    assert!(digests.current("t1"));
  }

  #[test]
  fn progress_animation_is_not_new_work_but_a_changed_result_is() {
    let before = "3 failed\n⠸ Thinking 12s ⇣2.88k [stop]\n• Running tests (1m 19s • esc to interrupt)";
    let later = "3 failed\n⠙ Thinking 13s ⇣2.89k [stop]\n• Running tests (2m 21s • esc to interrupt)";
    assert_eq!(fingerprint(before), fingerprint(later));
    assert_ne!(fingerprint(later), fingerprint(&later.replace("3 failed", "4 failed")));
  }

  #[test]
  fn a_status_line_that_only_animates_is_the_same_screen() {
    let before = "3 failed\n✻ Checking the build… (9s · ↑ 1.2k tokens)";
    let later = "3 failed\n✽ Checking the build… (2m 14s · ↓ 3.4k tokens)";
    assert_eq!(fingerprint(before), fingerprint(later));
    assert_ne!(
      fingerprint(later),
      fingerprint(&later.replace("Checking the build", "Running the tests"))
    );
    assert_ne!(
      fingerprint("* Took 9s"),
      fingerprint("* Took 14s"),
      "a result, not a status"
    );
    assert_eq!(
      fingerprint("✻ Checking the build…"),
      fingerprint("✽ Checking the build…"),
      "no timer yet"
    );
  }

  #[test]
  fn progress_in_a_truncated_bullet_is_a_result() {
    for (before, later) in [
      ("* Coverage 81% on the login mod…", "* Coverage 92% on the login mod…"),
      (
        "* Coverage of the login mod… (81% of lines)",
        "* Coverage of the login mod… (92% of lines)",
      ),
    ] {
      assert_ne!(fingerprint(before), fingerprint(later), "{later}");
    }
  }
}
