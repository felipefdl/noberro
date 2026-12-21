//! Conversation memory: the transcript of the running session, ended transcripts a text model has not compacted yet,
//! and its summary. Recent turns stay in the prompt across voice and chat, even after compaction.

use std::collections::VecDeque;

use jiff::ZonedDateTime;

use crate::prompts::{self, shorten};

/// Most characters of the compacted memory.
pub const MEMORY_CHARS: usize = 1_500;
/// Maximum bytes of recent turns carried into a fresh provider connection.
const TAIL_BYTES: usize = 12_000;
/// Most characters of a spoken line or a tool's arguments in a transcript.
const LINE_CHARS: usize = 600;
/// Most characters of a tool result in a transcript.
const RESULT_CHARS: usize = 240;
/// Most characters of the running transcript a later connection carries word for word: what the transcript keeps
/// when its oldest lines leave it.
pub const HISTORY_CHARS: usize = 20_000;
/// Characters of the running transcript past which its oldest lines leave it ([`Memory::roll`]).
const LOG_CHARS: usize = 24_000;
/// Most characters of transcripts in one compaction request; the oldest go first.
const COMPACT_INPUT_CHARS: usize = 48_000;

/// One session's transcript.
#[derive(Debug, Clone)]
pub struct Log {
  started: ZonedDateTime,
  ended: Option<ZonedDateTime>,
  lines: VecDeque<Line>,
  chars: usize,
  /// The oldest lines of a conversation that went on, taken out of its running transcript.
  part: bool,
}

/// One line of a transcript.
#[derive(Debug, Clone)]
struct Line {
  text: String,
  /// Where a tool call's result starts in `text`.
  result: Option<usize>,
}

impl Log {
  fn new() -> Self {
    Self {
      started: ZonedDateTime::now(),
      ended: None,
      lines: VecDeque::new(),
      chars: 0,
      part: false,
    }
  }

  /// Something the person said or typed.
  pub fn user(&mut self, text: &str) {
    self.push(format!("User: {}", shorten(text, LINE_CHARS)), None);
  }

  /// Something the assistant said.
  pub fn assistant(&mut self, text: &str) {
    self.push(format!("Assistant: {}", shorten(text, LINE_CHARS)), None);
  }

  /// A tool call with its compact arguments and its result, shortened.
  pub fn tool(&mut self, name: &str, arguments: Option<&str>, result: &str, is_error: bool) {
    let arguments = arguments.map_or_else(String::new, |arguments| format!(" {}", shorten(arguments, LINE_CHARS)));
    let outcome = if is_error { "failed: " } else { "" };
    let head = format!("Tool {name}{arguments} -> ");
    let result_at = head.len();
    self.push(
      format!("{head}{outcome}{}", shorten(result, RESULT_CHARS)),
      Some(result_at),
    );
  }

  /// Something the app did in the conversation, such as an announced update.
  pub fn app(&mut self, text: &str) {
    self.push(format!("App: {}", shorten(text, LINE_CHARS)), None);
  }

  fn push(&mut self, text: String, result: Option<usize>) {
    self.chars += text.len() + 1;
    self.lines.push_back(Line { text, result });
  }

  /// Takes the oldest lines out, down to [`HISTORY_CHARS`], as a part that ends now; the rest starts now.
  fn split(&mut self) -> Self {
    let now = ZonedDateTime::now();
    let mut part = Self {
      started: std::mem::replace(&mut self.started, now.clone()),
      ended: Some(now),
      lines: VecDeque::new(),
      chars: 0,
      part: true,
    };
    while self.chars > HISTORY_CHARS {
      let Some(line) = self.lines.pop_front() else {
        break;
      };
      let chars = line.text.len() + 1;
      self.chars = self.chars.saturating_sub(chars);
      part.chars += chars;
      part.lines.push_back(line);
    }
    part
  }

  /// The lines as text, one a line.
  fn text(&self) -> String {
    self
      .lines
      .iter()
      .map(|line| line.text.as_str())
      .collect::<Vec<_>>()
      .join("\n")
  }

  /// The lines as Markdown for a person to read: each a paragraph, a tool's result in a fenced block of its own.
  fn markdown(&self) -> String {
    let mut text = String::new();
    for line in &self.lines {
      if !text.is_empty() {
        text.push_str("\n\n");
      }
      match line
        .result
        .and_then(|at| Some((line.text.get(..at)?, line.text.get(at..)?)))
      {
        Some((head, result)) => {
          text.push_str(&escape(head.trim_end_matches(" -> ")));
          text.push_str(":\n\n");
          text.push_str(&fenced(result));
        }
        None => text.push_str(&escape(&line.text)),
      }
    }
    text
  }

  /// The transcript under a line that says when it happened.
  fn render(&self) -> String {
    let end = self.ended.as_ref().map_or_else(|| "now".to_owned(), clock);
    let kind = if self.part {
      "Part of a long conversation,"
    } else {
      "Conversation on"
    };
    let mut text = format!("{kind} {} to {end}:", day_and_clock(&self.started));
    for line in &self.lines {
      text.push('\n');
      text.push_str(&line.text);
    }
    text
  }
}

/// `text` with every line that Markdown would read as a heading, list, quote, or fence made plain.
fn escape(text: &str) -> String {
  text
    .lines()
    .map(|line| {
      if line.starts_with(['#', '>', '-', '*', '+', '`', '~', '|']) {
        format!("\\{line}")
      } else {
        line.to_owned()
      }
    })
    .collect::<Vec<_>>()
    .join("\n")
}

/// `text` in a fenced block whose fence is longer than any run of backticks inside it.
fn fenced(text: &str) -> String {
  let mut longest = 0;
  let mut run = 0;
  for character in text.chars() {
    if character == '`' {
      run += 1;
      longest = longest.max(run);
    } else {
      run = 0;
    }
  }
  let fence = "`".repeat(longest.max(2) + 1);
  format!("{fence}\n{text}\n{fence}")
}

/// The compacted memory and when it was written.
#[derive(Debug, Clone)]
struct Compacted {
  text: String,
  written: ZonedDateTime,
}

/// What the session remembers of earlier conversations.
#[derive(Debug, Default)]
pub struct Memory {
  compacted: Option<Compacted>,
  /// Independent of the compaction queue: switching from a spoken request to a typed follow-up must keep
  /// the original exchange even if the summary left out the detail the person is referring to.
  recent: String,
  /// Ended transcripts not yet in the compacted memory, oldest first.
  pending: Vec<Log>,
  current: Option<Log>,
  /// When the running conversation opened.
  opened: Option<ZonedDateTime>,
}

impl Memory {
  /// Starts the transcript of a new session.
  pub fn begin(&mut self) {
    self.current = Some(Log::new());
    self.opened = Some(ZonedDateTime::now());
  }

  /// The running session's transcript.
  pub const fn log(&mut self) -> Option<&mut Log> {
    self.current.as_mut()
  }

  /// The running conversation for a later connection: the most recent [`HISTORY_CHARS`] bytes of its transcript in
  /// whole lines; `None` with nothing recorded yet.
  pub fn running_history(&self) -> Option<String> {
    let log = self.current.as_ref().filter(|log| !log.lines.is_empty())?;
    Some(tail(&log.text(), HISTORY_CHARS).to_owned())
  }

  /// Whether the memory was rewritten since the running conversation opened: it then holds lines that left the
  /// running transcript, and the memory section the conversation opened with is out of date.
  pub fn rewritten(&self) -> bool {
    self.current.is_some()
      && self
        .compacted
        .as_ref()
        .zip(self.opened.as_ref())
        .is_some_and(|(memory, opened)| memory.written >= *opened)
  }

  /// Restore the visible conversation without inventing timestamps or submitting past work as a new request.
  pub fn restore(&mut self, lines: &[super::TranscriptLine]) {
    let mut log = Log::new();
    for line in lines {
      match line.role {
        super::Role::User => log.user(&line.text),
        super::Role::Assistant => log.assistant(&line.text),
      }
    }
    tail(&log.text(), TAIL_BYTES).clone_into(&mut self.recent);
  }

  /// Whether the running transcript is past its cap: its oldest lines are due to leave it ([`Self::roll`]).
  pub fn overflowing(&self) -> bool {
    self.current.as_ref().is_some_and(|log| log.chars > LOG_CHARS)
  }

  /// Takes the oldest lines out of an overflowing running transcript, down to [`HISTORY_CHARS`]. With `queue` they
  /// wait for a compaction as a part of the conversation; without, they are dropped. Returns whether a compaction
  /// has something to do.
  pub fn roll(&mut self, queue: bool) -> bool {
    let Some(log) = self.current.as_mut().filter(|log| log.chars > LOG_CHARS) else {
      return false;
    };
    let part = log.split();
    if queue {
      self.pending.push(part);
    }
    queue
  }

  /// Whether transcripts wait for a compaction.
  pub const fn queued(&self) -> bool {
    !self.pending.is_empty()
  }

  /// The running session's transcript in full as Markdown ([`Log`] keeps the most recent part), and its size in
  /// bytes as text; `None` with nothing recorded yet.
  pub fn running_markdown(&self) -> Option<(String, usize)> {
    let log = self.current.as_ref().filter(|log| !log.lines.is_empty())?;
    Some((log.markdown(), log.chars))
  }

  /// Forgets everything: the running transcript, the ended ones not compacted yet, and the compacted memory.
  pub fn forget(&mut self) {
    *self = Self::default();
  }

  /// About how many bytes [`Self::running_history`] gives, without building it.
  pub fn running_len(&self) -> usize {
    self.current.as_ref().map_or(0, |log| log.chars.min(HISTORY_CHARS))
  }

  /// Ends the running session's transcript and queues it for compaction when it has anything. Returns whether a
  /// compaction has something to do.
  pub fn end(&mut self) -> bool {
    if let Some(mut log) = self.current.take()
      && !log.lines.is_empty()
    {
      log.ended = Some(ZonedDateTime::now());
      if !self.recent.is_empty() {
        self.recent.push('\n');
      }
      self.recent.push_str(&log.text());
      if self.recent.len() > TAIL_BYTES {
        self.recent = tail(&self.recent, TAIL_BYTES).to_owned();
      }
      self.pending.push(log);
    }
    !self.pending.is_empty()
  }

  /// The compaction request's input, and how many queued transcripts it covers.
  pub fn compaction_input(&self) -> (String, usize) {
    let transcripts = self.pending.iter().map(Log::render).collect::<Vec<_>>().join("\n\n");
    let transcripts = tail(&transcripts, COMPACT_INPUT_CHARS);
    let memory = self.compacted.as_ref().map(|compacted| compacted.text.as_str());
    (
      prompts::compact_input(&day_and_clock(&ZonedDateTime::now()), memory, transcripts),
      self.pending.len(),
    )
  }

  /// Takes a compaction's answer: it becomes the memory (capped) and replaces the `covered` oldest queued transcripts.
  pub fn compacted(&mut self, text: &str, covered: usize) {
    self.compacted = Some(Compacted {
      text: cap(text),
      written: ZonedDateTime::now(),
    });
    self.pending.drain(..covered.min(self.pending.len()));
  }

  /// Characters of the summary and recent turns the next prompt carries, for logs.
  pub fn sizes(&self) -> (usize, usize) {
    let memory = self
      .compacted
      .as_ref()
      .map_or(0, |compacted| compacted.text.chars().count());
    (memory, self.recent.chars().count())
  }

  /// The summary and the recent exchanges before this connection opened.
  pub fn prompt_sections(&self) -> Option<String> {
    let now = ZonedDateTime::now();
    let mut sections = Vec::new();
    if let Some(compacted) = &self.compacted {
      let age = age(&compacted.written, &now);
      sections.push(prompts::memory_section(
        &day_and_clock(&now),
        &age,
        &compacted.text,
        self.rewritten(),
      ));
    }
    if !self.recent.is_empty() {
      sections.push(prompts::transcript_tail_section(&self.recent));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
  }
}

/// `text` cut to [`MEMORY_CHARS`]: whole lines from the start, the topics most worth keeping come first.
pub fn cap(text: &str) -> String {
  let mut kept = String::new();
  for line in text.trim().lines() {
    let extra = usize::from(!kept.is_empty());
    if kept.chars().count() + extra + line.chars().count() > MEMORY_CHARS {
      if kept.is_empty() {
        kept = shorten(line, MEMORY_CHARS - 1);
      }
      break;
    }
    if extra == 1 {
      kept.push('\n');
    }
    kept.push_str(line);
  }
  kept
}

/// The end of `text`, at most `limit` bytes, starting at a line.
fn tail(text: &str, limit: usize) -> &str {
  if text.len() <= limit {
    return text;
  }
  let start = text.len() - limit;
  let cut = text
    .char_indices()
    .map(|(index, _)| index)
    .find(|index| *index >= start)
    .unwrap_or(text.len());
  let rest = text.get(cut..).unwrap_or_default();
  rest.split_once('\n').map_or(rest, |(_, after)| after)
}

/// A day and time for the model: "Fri Dec 11, 14:05".
fn day_and_clock(at: &ZonedDateTime) -> String {
  at.strftime("%a %b %d, %H:%M").to_string()
}

fn clock(at: &ZonedDateTime) -> String {
  at.strftime("%H:%M").to_string()
}

/// How long ago `then` was, in words: "under a minute", "12 min", "5 hours", "3 days".
fn age(then: &ZonedDateTime, now: &ZonedDateTime) -> String {
  let seconds = u64::try_from(now.timestamp().as_second() - then.timestamp().as_second()).unwrap_or(0);
  let minutes = seconds / 60;
  let hours = minutes / 60;
  match (minutes, hours) {
    (0, _) => "under a minute".to_owned(),
    (1..=119, _) => format!("{minutes} min"),
    (_, 2..=47) => format!("{hours} hours"),
    _ => format!("{} days", hours / 24),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_cap_keeps_whole_lines_from_the_start() {
    let text = (0..200)
      .map(|n| format!("line {n} of the memory"))
      .collect::<Vec<_>>()
      .join("\n");
    let capped = cap(&text);
    assert!(capped.chars().count() <= MEMORY_CHARS);
    assert!(capped.starts_with("line 0 of the memory\nline 1"));
    assert!(capped.ends_with("of the memory"));
    assert!(cap(&"x".repeat(5_000)).chars().count() <= MEMORY_CHARS);
    assert_eq!(cap("  short\n"), "short");
  }

  #[test]
  fn ended_transcripts_queue_until_a_compaction_covers_them() {
    let mut memory = Memory::default();
    memory.begin();
    assert!(!memory.end(), "an empty session queues nothing");
    memory.begin();
    memory.log().unwrap().user("How is xvan?");
    memory.log().unwrap().tool(
      "check_agents",
      Some(r#"{"project":"xvan"}"#),
      "1 agent finished.",
      false,
    );
    assert!(memory.end());
    memory.begin();
    memory.log().unwrap().assistant("All good.");
    memory.end();
    let (input, covered) = memory.compaction_input();
    assert_eq!(covered, 2);
    assert!(input.contains("# Current memory\n(empty)"));
    assert!(input.contains("User: How is xvan?\nTool check_agents {\"project\":\"xvan\"} -> 1 agent finished."));
    assert!(input.contains("Assistant: All good."));
    let tail = memory.prompt_sections().unwrap();
    assert!(tail.starts_with("# The end of the last conversation"));
    memory.compacted("Behavior: be brief.", 1);
    let sections = memory.prompt_sections().unwrap();
    assert!(sections.starts_with("# Memory of earlier conversations"));
    assert!(sections.contains("Behavior: be brief."));
    assert!(sections.contains("Assistant: All good.") && sections.contains("How is xvan?"));
    memory.forget();
    assert!(memory.prompt_sections().is_none());
  }

  #[test]
  fn an_overflowing_transcript_rolls_its_oldest_lines_into_the_queue_or_drops_them() {
    let pad = "x".repeat(480);
    let mut memory = Memory::default();
    memory.begin();
    let mut said = 0;
    while !memory.overflowing() {
      assert!(!memory.roll(true), "nothing rolls under the cap");
      memory.log().unwrap().user(&format!("line {said}: {pad}"));
      said += 1;
    }
    assert!(memory.roll(true));
    assert!(!memory.overflowing() && memory.queued());
    let (input, covered) = memory.compaction_input();
    assert_eq!(covered, 1);
    assert!(input.contains("Part of a long conversation,") && input.contains("User: line 0: "));
    let history = memory.running_history().unwrap();
    let first_kept = history.lines().next().unwrap().to_owned();
    assert!(history.len() <= HISTORY_CHARS && !history.contains("User: line 0: "));
    assert!(
      !input.contains(first_kept.split('x').next().unwrap()),
      "no line is in both"
    );
    assert!(!memory.rewritten());
    assert_eq!(
      memory.prompt_sections(),
      None,
      "its own parts are not the end of the last conversation"
    );

    memory.compacted("Last conversation: forty lines.", covered);
    assert!(memory.rewritten());
    let sections = memory.prompt_sections().unwrap();
    assert!(
      sections.contains("Last conversation: forty lines.") && sections.contains("older part of this conversation")
    );
    let history = memory.running_history().unwrap();
    assert!(history.starts_with("User: line ") && history.ends_with(&format!("line {}: {pad}", said - 1)));

    while !memory.overflowing() {
      memory.log().unwrap().user(&format!("line {said}: {pad}"));
      said += 1;
    }
    assert!(!memory.roll(false), "without a text model the lines are dropped");
    assert!(!memory.overflowing() && !memory.queued());
    memory.end();
    assert!(
      !memory.rewritten(),
      "the next conversation opens with the memory as it is"
    );
    assert!(
      !memory
        .prompt_sections()
        .unwrap()
        .contains("older part of this conversation")
    );
  }

  #[test]
  fn tails_start_at_a_line_and_ages_read_in_words() {
    assert_eq!(tail("one\ntwo\nthree", 100), "one\ntwo\nthree");
    assert_eq!(tail("one\ntwo\nthree", 7), "three");
    let now = ZonedDateTime::now();
    assert_eq!(age(&now, &now), "under a minute");
    let earlier = now.checked_sub(jiff::SignedDuration::from_mins(90)).unwrap();
    assert_eq!(age(&earlier, &now), "90 min");
  }
}
