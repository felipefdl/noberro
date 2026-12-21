//! Only take back a prompt we typed and can still identify in the live program's queue.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::Agents;
use crate::harness::live_app;
use crate::hc::{HcError, SendResult, Terminal};

struct Prompt {
  created_ms: u64,
  text: Arc<String>,
}

#[derive(Default)]
pub(super) struct Prompts(Mutex<HashMap<String, Prompt>>);

impl Prompts {
  fn last(&self, terminal: &Terminal) -> Option<Arc<String>> {
    let prompts = self.0.lock().ok()?;
    let text = prompts
      .get(&terminal.address)
      .filter(|prompt| prompt.created_ms == terminal.created_ms)
      .map(|prompt| Arc::clone(&prompt.text));
    drop(prompts);
    text
  }
}

impl Agents {
  pub(super) async fn send_prompt(
    &self,
    address: &str,
    created_ms: u64,
    text: String,
    wait: Option<Duration>,
  ) -> Result<SendResult, HcError> {
    let sent = self.hc.send(address, &text, wait).await?;
    if let Ok(mut prompts) = self.prompts.0.lock() {
      prompts.insert(
        address.to_owned(),
        Prompt {
          created_ms,
          text: Arc::new(text),
        },
      );
    }
    Ok(sent)
  }

  pub(super) async fn claude_input_empty(&self, address: &str) -> bool {
    self
      .hc
      .read(address, 0)
      .await
      .is_ok_and(|screen| Queue::Claude.input(&screen.text) == Input::Empty)
  }

  /// Check the queue and input together, before either taking back a prompt or stopping the turn.
  pub(super) async fn remove_queued(
    &self,
    terminal: &Terminal,
    who: &str,
    not_sent: &str,
  ) -> Result<Option<Arc<String>>, String> {
    let Some(queue) = live_app(terminal).and_then(Queue::for_app) else {
      return Ok(None);
    };
    let address = terminal.address.as_str();
    let before = self.hc.read(address, 0).await.map_err(|error| {
      if matches!(queue, Queue::Claude) {
        Input::Unreadable.refusal(who, not_sent)
      } else {
        format!("Could not check the queue. {not_sent} {}", super::failed(&error))
      }
    })?;
    let screen = crate::shape::clean_screen(&before.text);
    let text = self.prompts.last(terminal).filter(|text| queue.matches(&screen, text));
    if text.is_some() || matches!(queue, Queue::Claude) {
      let input = queue.input(&before.text);
      if input != Input::Empty {
        return Err(input.refusal(who, not_sent));
      }
    }
    let Some(text) = text else {
      if queue.visible(&screen) {
        return Err(format!(
          "{not_sent} {who} has messages waiting in its queue other than the prompt being corrected. \
           Stopping now could run those messages or mix them with the correction."
        ));
      }
      return Ok(None);
    };
    match self.take_back(address, queue, &text).await {
      Ok(true) => {
        // A newer send may have replaced this prompt while the queue was being checked.
        if let Ok(mut prompts) = self.prompts.0.lock()
          && prompts
            .get(address)
            .is_some_and(|prompt| Arc::ptr_eq(&prompt.text, &text))
        {
          prompts.remove(address);
        }
        Ok(Some(text))
      }
      _ => Err("Could not confirm that the queued prompt was removed. The correction was not sent.".to_owned()),
    }
  }

  async fn take_back(&self, address: &str, queue: Queue, text: &str) -> Result<bool, HcError> {
    match queue {
      Queue::Claude => {
        // Up restores the whole queue. Only the raw screen retains the input box rules.
        self.hc.keys(address, &["up"]).await?;
        let restored = self.hc.read(address, 0).await?;
        let Some(rows) = claude_input(&restored.text, text) else {
          self.hc.keys(address, &["enter"]).await?;
          return Ok(false);
        };
        // Ctrl+U clears at most one visual line and can stop at the start of a line.
        self.hc.keys(address, &vec!["ctrl+u"; 2 * rows]).await?;
      }
      Queue::Omp | Queue::Pi => self.hc.keys(address, &["alt+up", "ctrl+c"]).await?,
      Queue::Grok => {
        self.hc.keys(address, &["up"]).await?;
        let selected = self.visible_screen(address).await?;
        if !selected.iter().any(|line| line.contains(GROK_SELECTED)) {
          return Ok(false);
        }
        self.hc.keys(address, &["x"]).await?;
        // With rows left, the list keeps the keyboard and the next message would be read as its commands.
        let deleted = self.visible_screen(address).await?;
        if deleted.iter().any(|line| line.contains(GROK_SELECTED)) {
          self.hc.keys(address, &["esc"]).await?;
        }
      }
    }
    let after = self.hc.read(address, 0).await?;
    Ok(queue.removed(&after.text, text))
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Input {
  Empty,
  Draft,
  Unreadable,
}

impl Input {
  fn refusal(self, who: &str, not_sent: &str) -> String {
    let reason = if self == Self::Draft {
      "holds unsent text"
    } else {
      "could not be checked"
    };
    format!("Nothing was pressed because the input box of {who} {reason}. {not_sent}")
  }

  const fn from_empty(empty: bool) -> Self {
    if empty { Self::Empty } else { Self::Draft }
  }
}

#[derive(Clone, Copy)]
enum Queue {
  Claude,
  Omp,
  Pi,
  Grok,
}

const CLAUDE_QUEUED: &str = "⎿  Queued · ctrl+enter to send now";
const GROK_SELECTED: &str = "x:delete row";
const CLAUDE_EDIT: &str = "Press up to edit queued messages";
const PI_EDIT: &str = "to edit all queued messages";

impl Queue {
  fn for_app(app: &str) -> Option<Self> {
    match app {
      "claude" | "claude-code" => Some(Self::Claude),
      "omp" => Some(Self::Omp),
      "pi" => Some(Self::Pi),
      "grok" => Some(Self::Grok),
      _ => None,
    }
  }

  fn input(self, raw: &str) -> Input {
    let lines: Vec<_> = raw.lines().map(str::trim).collect();
    self.read_input(&lines).unwrap_or(Input::Unreadable)
  }

  fn read_input(self, lines: &[&str]) -> Option<Input> {
    match self {
      Self::Claude => {
        let (first, rest) = ruled_rows(lines, false)?.split_first()?;
        let prompt = first.strip_prefix('❯')?.trim();
        Some(Input::from_empty(rest.is_empty() && matches!(prompt, "" | CLAUDE_EDIT)))
      }
      Self::Pi => Some(Input::from_empty(
        ruled_rows(lines, true)?.iter().all(|line| line.is_empty()),
      )),
      Self::Omp => {
        let mut blocks = lines.rsplit(|line| rule(line));
        let (first, rest) = blocks.next()?.split_first()?;
        blocks.next()?;
        let prompt = first.strip_prefix('❯')?.trim();
        let status = rest.iter().rposition(|line| {
          line.starts_with(
            |ch| matches!(ch, '\u{2800}'..='\u{28ff}' | '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}'),
          )
        })?;
        Some(Input::from_empty(
          prompt.is_empty() && rest.get(..status)?.iter().all(|line| line.is_empty()),
        ))
      }
      Self::Grok => {
        let mut rows = lines.rsplit(|line| line.starts_with("╰─") && line.ends_with('╯'));
        rows.next()?;
        let mut rows = rows
          .next()?
          .rsplit(|line| line.starts_with("╭─") && line.ends_with('╮'));
        let (first, rest) = rows.next()?.split_first()?;
        rows.next()?;
        let prompt = first
          .strip_prefix('│')?
          .strip_suffix('│')?
          .trim()
          .strip_prefix('❯')?
          .trim();
        Some(Input::from_empty(
          rest.is_empty() && matches!(prompt, "" | "Build anything"),
        ))
      }
    }
  }

  fn visible(self, screen: &[&str]) -> bool {
    let mut lines = screen.iter().map(|line| line.trim());
    match self {
      Self::Claude => lines.any(|line| line == CLAUDE_QUEUED),
      Self::Omp => lines.any(|line| steering_count(line).is_some_and(|count| count > 0)),
      Self::Pi => lines.any(|line| line.ends_with(PI_EDIT) || pi_row(line).is_some()),
      Self::Grok => grok_last(screen).is_some(),
    }
  }

  fn matches(self, screen: &[&str], text: &str) -> bool {
    let mut lines = screen.iter().map(|line| line.trim());
    match self {
      Self::Claude => {
        !text.contains(['\n', '\r'])
          && lines.clone().any(|line| line.ends_with(CLAUDE_EDIT))
          && claude_last(screen).is_some_and(|prompt| same_prompt(&prompt, text))
      }
      Self::Omp => {
        let Some(count) = lines.find_map(steering_count) else {
          return false;
        };
        let mut last: Option<(usize, &str)> = None;
        for line in lines {
          if line.ends_with("↑ to edit") {
            return last.is_some_and(|(number, prompt)| number == count && same_prompt(prompt, text));
          }
          if let Some(row) = omp_row(line) {
            last = Some(row);
          }
        }
        false
      }
      Self::Pi => {
        let mut queued = lines.clone().filter_map(pi_row);
        lines.any(|line| line.ends_with(PI_EDIT))
          && queued.next().is_some_and(|prompt| same_prompt(prompt, text))
          && queued.next().is_none()
      }
      Self::Grok => grok_last(screen).is_some_and(|prompt| same_prompt(prompt, text)),
    }
  }

  fn removed(self, raw: &str, text: &str) -> bool {
    if matches!(self, Self::Claude) && claude_input(raw, "") != Some(1) {
      return false;
    }
    let screen = crate::shape::clean_screen(raw);
    // A missing edit hint alone does not prove removal. Check the rows independently, including other positions.
    !screen.is_empty()
      && !screen.iter().map(|line| line.trim()).any(|line| match self {
        Self::Claude => {
          line == CLAUDE_QUEUED
            || line.ends_with(CLAUDE_EDIT)
            || line.strip_prefix('❯').is_some_and(|prompt| same_prompt(prompt, text))
        }
        Self::Omp => omp_row(line).is_some_and(|(_, prompt)| same_prompt(prompt, text)),
        Self::Pi => pi_row(line).is_some() || line.ends_with(PI_EDIT),
        Self::Grok => line.contains(GROK_SELECTED) || grok_row(line).is_some_and(|prompt| same_prompt(prompt, text)),
      })
  }
}

fn claude_last(screen: &[&str]) -> Option<String> {
  let mut blocks = screen.split(|line| line.trim() == CLAUDE_QUEUED);
  let before = blocks.next()?;
  blocks.next()?;
  if blocks.next().is_some() {
    return None;
  }
  let start = before.iter().rposition(|line| !line.starts_with("  "))?;
  let (first, rest) = before.get(start..)?.split_first()?;
  let mut prompt = first.trim_start().strip_prefix('❯')?.to_owned();
  for line in rest {
    prompt.push_str(line);
  }
  Some(prompt)
}

fn rule(line: &str) -> bool {
  line.starts_with("────") && line.chars().all(|ch| ch == '─')
}

fn ruled_rows<'a>(lines: &'a [&'a str], pi: bool) -> Option<&'a [&'a str]> {
  let mut blocks = lines.rsplit(|line| rule(line.trim()));
  blocks.next()?;
  let before = blocks.next()?;
  if pi
    && let Some(start) = before
      .iter()
      .rposition(|line| line.starts_with("── ") && line.ends_with("────") && line.contains(" Working "))
  {
    return before.get(start + 1..);
  }
  blocks.next()?;
  Some(before)
}

/// The entire restored draft must match, not just a prefix or the last queued message.
fn claude_input(raw: &str, text: &str) -> Option<usize> {
  let lines: Vec<_> = raw.lines().collect();
  let rows = ruled_rows(&lines, false)?;
  let (first, rest) = rows.split_first()?;
  let prompt = first.trim_start().strip_prefix('❯')?;
  if !rest.iter().all(|line| line.starts_with("  ")) {
    return None;
  }
  prompt
    .split_whitespace()
    .chain(rest.iter().flat_map(|line| line.split_whitespace()))
    .eq(text.split_whitespace())
    .then_some(rows.len())
}

fn steering_count(line: &str) -> Option<usize> {
  line.strip_prefix("Steering · ")?.parse().ok()
}

fn omp_row(line: &str) -> Option<(usize, &str)> {
  let (number, prompt) = line.split_once(". ")?;
  Some((number.parse().ok()?, prompt))
}

fn pi_row(line: &str) -> Option<&str> {
  line
    .strip_prefix("Steering: ")
    .or_else(|| line.strip_prefix("Follow-up: "))
}

fn grok_last<'a>(screen: &[&'a str]) -> Option<&'a str> {
  let mut lines = screen
    .iter()
    .rev()
    .map(|line| line.trim())
    .filter(|line| !line.is_empty());
  lines.find(|line| line.ends_with("[stop]"))?;
  grok_row(lines.next()?)
}

fn grok_row(line: &str) -> Option<&str> {
  let (number, prompt) = line.strip_prefix('#')?.split_once(' ')?;
  number.parse::<usize>().ok()?;
  Some(prompt)
}

/// Require a complete match for short prompts, or at least 32 matching characters before a wrap or cutoff.
fn same_prompt(row: &str, text: &str) -> bool {
  fn normalized(s: &str) -> impl Iterator<Item = char> {
    s.split_whitespace()
      .flat_map(|word| std::iter::once(' ').chain(word.chars()))
      .skip(1)
  }
  let mut expected = normalized(text);
  let mut matched = 0;
  let row = row.trim_end();
  let prefix = row.strip_suffix("...").or_else(|| row.strip_suffix('…')).unwrap_or(row);
  for ch in normalized(prefix) {
    if expected.next() != Some(ch) {
      return false;
    }
    matched += 1;
  }
  if matched >= 32 {
    return true;
  }
  if prefix != row {
    return normalized(row).eq(normalized(text));
  }
  matched > 0 && expected.next().is_none()
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::shape::clean_screen;

  const PROMPT: &str = "After that, also list three kinds of canal lock.";
  const CLAUDE: &str = include_str!("../../tests/fixtures/screens/claude_queue.txt");
  const OMP: &str = include_str!("../../tests/fixtures/screens/omp_queue.txt");
  const PI: &str = include_str!("../../tests/fixtures/screens/pi_queue.txt");
  const GROK: &str = include_str!("../../tests/fixtures/screens/grok_queue.txt");
  const LONG: &str = "After that essay is complete, please also write a second section that compares the three most \
    important engineering breakthroughs you described, explains which of them had the largest economic effect and why, \
    and closes with a short list of five open questions a historian would still ask, and then say QUEUED-KIWI.";
  const SECOND: &str = "And then say SECOND-FIG.";

  fn screen(raw: &str) -> Vec<&str> {
    clean_screen(raw)
  }

  #[test]
  fn input_boxes_distinguish_drafts_from_empty_prompts_and_missing_borders() {
    for (queue, draft, empty) in [
      (
        Queue::Claude,
        include_str!("../../tests/fixtures/screens/claude_queue_draft.txt"),
        include_str!("../../tests/fixtures/screens/claude_queue_nodraft.txt"),
      ),
      (
        Queue::Omp,
        include_str!("../../tests/fixtures/screens/omp_queue_draft.txt"),
        include_str!("../../tests/fixtures/screens/omp_queue_nodraft.txt"),
      ),
      (
        Queue::Pi,
        include_str!("../../tests/fixtures/screens/pi_queue_draft.txt"),
        include_str!("../../tests/fixtures/screens/pi_queue_nodraft.txt"),
      ),
      (
        Queue::Grok,
        include_str!("../../tests/fixtures/screens/grok_queue_draft.txt"),
        include_str!("../../tests/fixtures/screens/grok_queue_nodraft.txt"),
      ),
    ] {
      assert_eq!(queue.input(draft), Input::Draft, "{draft}");
      assert_eq!(queue.input(empty), Input::Empty, "{empty}");
      assert_eq!(queue.input("Working\n❯"), Input::Unreadable);
    }
    assert_eq!(
      Queue::Claude.input(include_str!("../../tests/fixtures/screens/claude_cleared.txt")),
      Input::Empty
    );
    assert_eq!(Queue::Grok.input("╭────╮\n│ ❯ Build anything │\n╰────╯"), Input::Empty);
    assert_eq!(Queue::Omp.input("────\n❯\n  my note\n ⠋ 1s"), Input::Draft);
    assert_eq!(Queue::Claude.input("────\n❯\n  my note\n────"), Input::Draft);
  }

  #[test]
  fn queue_markers_and_the_prompt_must_agree() {
    for (queue, raw) in [
      (Queue::Claude, CLAUDE),
      (Queue::Omp, OMP),
      (Queue::Pi, PI),
      (Queue::Grok, GROK),
    ] {
      let queued = screen(raw);
      assert!(queue.matches(&queued, PROMPT), "{raw}");
      assert!(queue.visible(&queued));
      assert!(!queue.visible(&screen("Finished\n❯")));
      assert!(!queue.removed(raw, PROMPT));
      assert!(!queue.matches(&queued, "After that, also list three kinds of boat."));
      assert!(!queue.matches(&screen(&format!("❯ {PROMPT}\nWorking")), PROMPT));
      assert!(!queue.matches(&screen("Finished\n❯"), PROMPT));
    }
    assert!(Queue::for_app("codex").is_none());
  }

  #[test]
  fn only_the_last_omp_or_grok_row_can_be_taken_back_alone() {
    for (queue, two, one) in [
      (
        Queue::Omp,
        include_str!("../../tests/fixtures/screens/omp_two.txt"),
        include_str!("../../tests/fixtures/screens/omp_long.txt"),
      ),
      (
        Queue::Grok,
        include_str!("../../tests/fixtures/screens/grok_two.txt"),
        include_str!("../../tests/fixtures/screens/grok_long.txt"),
      ),
    ] {
      assert!(queue.matches(&screen(two), SECOND));
      assert!(!queue.matches(&screen(two), LONG));
      assert!(!queue.removed(two, SECOND));
      assert!(queue.removed(one, SECOND));
      assert!(!queue.removed(one, LONG));
    }
    assert!(!Queue::Grok.removed(&format!("{GROK}\nx:delete row"), SECOND));
    assert!(!Queue::Grok.visible(&screen("#1 Example\nWorking")));
    assert!(!Queue::Omp.matches(&screen(&OMP.replace("Steering · 1", "Steering · 2")), PROMPT));
  }

  #[test]
  fn claude_checks_the_whole_restored_input_before_clearing() {
    let wrapped = screen(include_str!("../../tests/fixtures/screens/claude_long.txt"));
    assert!(Queue::Claude.matches(&wrapped, LONG));
    assert!(!Queue::Claude.matches(&wrapped, &LONG.replace("historian", "reader")));
    assert!(!Queue::Claude.matches(&wrapped, &LONG.replace("effect and", "effect\nand")));
    let two = screen(include_str!("../../tests/fixtures/screens/claude_two.txt"));
    assert!(Queue::Claude.matches(&two, SECOND));
    assert!(!Queue::Claude.matches(&two, LONG));
    let restored = include_str!("../../tests/fixtures/screens/claude_restored.txt");
    assert_eq!(claude_input(restored, LONG), Some(2));
    assert_eq!(claude_input(restored, &format!("{LONG} More.")), None);
    assert_eq!(claude_input("────\n❯ First\n  Second\n────", "Second"), None);
    assert_eq!(claude_input("❯ First\n────", "First"), None);
    assert!(!Queue::Claude.removed(restored, LONG));
    assert!(Queue::Claude.removed(include_str!("../../tests/fixtures/screens/claude_cleared.txt"), LONG));
    let claude = format!("❯ First\n  {CLAUDE_QUEUED}\n{CLAUDE}");
    assert!(!Queue::Claude.matches(&screen(&claude), PROMPT));
  }

  #[test]
  fn pi_accepts_a_cut_row_but_never_two_rows() {
    let one = screen(include_str!("../../tests/fixtures/screens/pi_long.txt"));
    assert!(Queue::Pi.matches(&one, LONG));
    let two = screen(include_str!("../../tests/fixtures/screens/pi_two.txt"));
    assert!(!Queue::Pi.matches(&two, LONG));
    assert!(!Queue::Pi.matches(&two, SECOND));
    assert!(Queue::Pi.visible(&screen("Steering: First")));
    assert!(Queue::Pi.visible(&screen(PI_EDIT)));
  }

  #[test]
  fn a_wrapped_row_needs_at_least_32_normalized_characters() {
    let text = "List   all\n12345678901234567890123 canal locks.";
    assert!(same_prompt("List all 12345678901234567890123", text));
    assert!(!same_prompt("List all 1234567890123456789012", text));
    assert!(same_prompt("List all 12345678901234567890123...", text));
    assert!(!same_prompt("List all 1234567890123456789012...", text));
    assert!(same_prompt("Go...", "Go..."));
    assert!(!same_prompt("Go...", "Go"));
    assert!(same_prompt("Go now", "Go  now"));
    assert!(!same_prompt("Go now", "Go"));
    assert!(!same_prompt("", ""));
  }
}
