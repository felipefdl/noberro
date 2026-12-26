//! What was heard and has no reply yet, and the items a Muse session is given.

use std::collections::VecDeque;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::super::Record;
use crate::prompts;
use crate::session::Role;

// Meta publishes token limits, not a Voice tokenizer. UTF-8 bytes are a conservative upper bound.
const SEED_BYTES: usize = 8_192;
// Reserve space for the read-back instruction and JSON quoting in each 1,024-token item.
const ITEM_BYTES: usize = 880;

/// Retain whole turns whenever possible. Don't confer developer authority on tool output or speech.
///
/// Each run of lines from one side is one item. With two assistant items in a row Meta opens the
/// session, then refuses its first reply, and the log splits a reply around background work.
pub(super) fn history(record: &Record) -> Vec<Value> {
  let mut remaining = SEED_BYTES;
  let mut turns: Vec<(Role, String)> = Vec::new();
  for (role, text) in record.said.iter().rev() {
    let text = text.trim();
    if text.is_empty() {
      continue;
    }
    let joined = turns.last_mut().filter(|(last, _)| last == role);
    let room = remaining.saturating_sub(usize::from(joined.is_some()));
    let start = text.ceil_char_boundary(text.len().saturating_sub(room));
    let tail = text.split_at(start).1;
    if tail.is_empty() {
      break;
    }
    if let Some((_, words)) = joined {
      *words = format!("{tail}\n{words}");
      remaining = room - tail.len();
    } else {
      turns.push((*role, tail.to_owned()));
      remaining -= tail.len();
    }
    if start > 0 {
      break;
    }
  }
  turns
    .into_iter()
    .rev()
    .map(|(role, text)| json!({"role":role,"text":text}))
    .collect()
}

/// The backend appends the request itself. An acknowledgement can already follow it in
/// the actor's snapshot. Keep that answer and every tool result, removing only this request.
pub(super) fn remove_request(record: &mut Record, request: &str) {
  let Some(index) = record
    .said
    .iter()
    .rposition(|(role, words)| *role == Role::User && words == request)
  else {
    return;
  };
  record.said.remove(index);
  let label = "User: ";
  for (start, _) in record.text.rmatch_indices(label) {
    let (before, line) = record.text.split_at(start);
    if !before.is_empty() && !before.ends_with('\n') {
      continue;
    }
    if let Some(after) = line.split_at(label.len()).1.strip_prefix(request) {
      let end = record.text.len() - after.len();
      if after.is_empty() {
        record.text.truncate(start.saturating_sub(1));
        break;
      }
      if after.starts_with('\n') {
        record.text.replace_range(start..=end, "");
        break;
      }
    }
  }
}

/// Speech since the last reply that began for it.
///
/// Muse transcribes everything it hears and answers each utterance by itself. The reply and the words arrive
/// together, in either order. The reply is what accepts the utterance; the words only name the request.
#[derive(Default)]
pub(super) struct Heard {
  pub(super) speaking: bool,
  /// When the last utterance ended, while no reply to it has begun.
  pub(super) ended: Option<Instant>,
  /// Words no reply has begun for.
  words: String,
  /// A reply began before its words came.
  pub(super) unnamed: bool,
  /// That reply handed over the request before its words came.
  pub(super) delegation: Option<String>,
}

impl Heard {
  /// Someone is speaking, or was and Muse has not reacted yet.
  pub(super) const fn listening(&self) -> bool {
    self.speaking || self.ended.is_some()
  }

  pub(super) fn add(&mut self, words: &str) {
    if !self.words.is_empty() {
      self.words.push(' ');
    }
    self.words.push_str(words.trim());
  }

  pub(super) fn take_words(&mut self) -> Option<String> {
    Some(std::mem::take(&mut self.words)).filter(|words| !words.is_empty())
  }
}

/// The first part of a delegated result has its own role. For typed requests and announcements
/// there is no delegation ID. Only a reviewed backend answer goes to the speaker, never the request,
/// a raw tool result, or the app's prompt. The speaker has no permission to call tools from a report.
pub(super) fn spoken_items(mut text: &str, mut handoff: Option<String>) -> VecDeque<Value> {
  let mut items = VecDeque::new();
  while !text.is_empty() {
    let mut limit = text.floor_char_boundary(ITEM_BYTES.min(text.len()));
    while text
      .get(..limit)
      .is_some_and(|s| json!(s).to_string().len() > ITEM_BYTES)
    {
      limit = text.floor_char_boundary(limit / 2);
    }
    if limit < text.len()
      && let Some((index, c)) = text.get(..limit).and_then(|s| {
        s.char_indices()
          .rev()
          .find(|(i, c)| *i > limit / 2 && c.is_whitespace())
      })
    {
      limit = index + c.len_utf8();
    }
    let (part, rest) = text.split_at(limit);
    text = rest;
    let item = handoff.take().map_or_else(|| read_back(part), |id| {
      json!({"type":"commentary","role":"delegation_output","delegation_id":id,"content":[{"type":"input_text","text":part}]})
    });
    items.push_back(item);
  }
  items
}

pub(super) fn read_back(part: &str) -> Value {
  json!({"type":"instruction","role":"developer","content":[{"type":"input_text","text":prompts::muse_report(part)}]})
}
