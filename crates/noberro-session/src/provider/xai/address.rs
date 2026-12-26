//! Grok can answer a question intended for someone in the room. Check the addressee independently
//! before releasing even a speech onset. Socket I/O, microphone input and the app's work continue.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::time::{Instant, sleep, timeout};

use super::super::TextProvider;
use super::{Client, MAX_MESSAGE, ProviderEvent, Report, SpeechCheck, WORDS_WAIT, pcm_from_bytes};
use crate::prompts;
use crate::util::Task;

const REVIEW_WAIT: Duration = Duration::from_secs(5);
const CONTEXT_BYTES: usize = 1_200;
const SPEECH_BYTES: usize = 16_384;

pub(super) enum Frame {
  /// A replayed response can only answer results the server had when it started.
  Event(Map<String, Value>, u64),
  Audio(Vec<u8>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verdict {
  addressed: bool,
  excerpt: String,
}

pub(super) enum Decision {
  Direct(String),
  Mixed(String),
  Room,
  Unclear(&'static str),
}

fn decision(words: String, answer: &str) -> Decision {
  let Ok(Verdict { addressed, excerpt }) = serde_json::from_str(answer) else {
    return Decision::Unclear("invalid verdict");
  };
  match (addressed, excerpt.is_empty()) {
    (false, true) => Decision::Room,
    (true, true) => Decision::Direct(words),
    (true, false) if !excerpt.trim().is_empty() && words.contains(&excerpt) => Decision::Mixed(excerpt),
    _ => Decision::Unclear("invalid excerpt"),
  }
}

#[derive(Default)]
enum State {
  #[default]
  Open,
  Waiting {
    _timer: Task,
  },
  Checking {
    _task: Task,
  },
  Accepted(String),
  Blocked {
    reason: &'static str,
    excerpt: Option<String>,
    output: Vec<String>,
  },
}

impl State {
  const fn blocked(reason: &'static str, excerpt: Option<String>) -> Self {
    Self::Blocked {
      reason,
      excerpt,
      output: Vec::new(),
    }
  }
}

pub(super) struct Address {
  pub(super) reviewer: Arc<dyn TextProvider>,
  pub(super) token: u64,
  state: State,
  frames: VecDeque<(Frame, usize)>,
  bytes: usize,
  rejected_id: Option<String>,
  /// Keep the actor's hold across an aside and a newer utterance already on the wire.
  pub(super) awaiting_next: bool,
  request: String,
  answer: String,
  first_delta: bool,
}

fn trim_start(text: &mut String) {
  if text.len() > CONTEXT_BYTES {
    text.drain(..text.ceil_char_boundary(text.len() - CONTEXT_BYTES));
  }
}

impl Address {
  pub(super) fn new(reviewer: Arc<dyn TextProvider>) -> Self {
    Self {
      reviewer,
      token: 0,
      state: State::Open,
      frames: VecDeque::new(),
      bytes: 0,
      rejected_id: None,
      awaiting_next: false,
      request: String::new(),
      answer: String::new(),
      first_delta: true,
    }
  }

  pub(super) fn reset(&mut self) {
    self.state = State::Open;
    self.frames.clear();
    self.bytes = 0;
    self.rejected_id = None;
    self.awaiting_next = false;
  }

  pub(super) fn request(&mut self, text: &str) {
    text.clone_into(&mut self.request);
    trim_start(&mut self.request);
    self.answer.clear();
  }

  pub(super) const fn begin_reply(&mut self) {
    self.first_delta = true;
  }

  pub(super) fn answer(&mut self, delta: &str) {
    // An announcement can ask a new question. Keep the last spoken answer, not a concatenation
    // of replies or the app's instructions. A rejected response never gets this far.
    if std::mem::take(&mut self.first_delta) {
      self.answer.clear();
    }
    self.answer.push_str(delta);
    trim_start(&mut self.answer);
  }

  pub(super) const fn pending(&self) -> bool {
    matches!(self.state, State::Waiting { .. } | State::Checking { .. })
  }

  pub(super) const fn waiting(&self) -> bool {
    matches!(self.state, State::Waiting { .. })
  }

  pub(super) const fn blocked(&self) -> bool {
    matches!(self.state, State::Blocked { .. })
  }

  pub(super) const fn interrupted(&self) -> Option<SpeechCheck> {
    if self.awaiting_next {
      return Some(SpeechCheck::Unclear);
    }
    match self.state {
      State::Waiting { .. } | State::Checking { .. } => Some(SpeechCheck::Unclear),
      State::Accepted(_) | State::Blocked { excerpt: Some(_), .. } => Some(SpeechCheck::Directed),
      State::Open | State::Blocked { excerpt: None, .. } => None,
    }
  }
}

impl Client {
  /// A response belongs either to the app or to a set of spoken items. In the latter case, start
  /// the check alongside generation. Only the transcript can overtake its own response.
  pub(super) fn check_address(&mut self) {
    if self.address.waiting() {
      if self.speech.missing(None) {
        return;
      }
    } else {
      self.address.awaiting_next = false;
      self.emit(ProviderEvent::SpeechCheck(SpeechCheck::Pending));
    }
    self.address.token += 1;
    let token = self.address.token;
    let reports = self.reports.clone();
    let Some(words) = self.speech.words() else {
      self.address.state = State::Waiting {
        _timer: Task::spawn(async move {
          sleep(WORDS_WAIT).await;
          let _ = reports.send(Report::Reviewed(token, Decision::Unclear("no transcript")));
        }),
      };
      return;
    };
    if words.is_empty() || words.len() > SPEECH_BYTES {
      self.address.state = self.unclear_address("unusable transcript");
      return;
    }
    let reviewer = self.address.reviewer.clone();
    let input = json!({
      "speech": words,
      "previous_request": self.address.request,
      "previous_answer": self.address.answer,
      "pending_work": self.sequencer.pending_work(),
    })
    .to_string();
    let task = Task::spawn(async move {
      let start = Instant::now();
      let result = match timeout(REVIEW_WAIT, reviewer.complete(prompts::VOICE_ADDRESS, &input)).await {
        Err(_) => Decision::Unclear("address check timed out"),
        Ok(Err(error)) => {
          // Error bodies may quote input. Only the numeric status is safe to retain.
          let status = error
            .strip_prefix("xAI ")
            .and_then(|s| s.split_once(':')?.0.parse::<u16>().ok());
          tracing::warn!(provider = "xai", status, "speech check request failed");
          Decision::Unclear("address check failed")
        }
        Ok(Ok(answer)) => decision(words, &answer),
      };
      tracing::debug!(
        provider = "xai",
        token,
        ms = start.elapsed().as_millis(),
        "voice address check finished"
      );
      let _ = reports.send(Report::Reviewed(token, result));
    });
    self.address.state = State::Checking { _task: task };
  }

  fn unclear_address(&self, reason: &'static str) -> State {
    tracing::info!(provider = "xai", reason, "speech could not be verified");
    self.emit(ProviderEvent::SpeechCheck(SpeechCheck::Unclear));
    State::blocked(reason, None)
  }

  pub(super) fn reviewed(&mut self, token: u64, decision: Decision) {
    if !self.address.pending() || self.address.token != token {
      return;
    }
    let room = matches!(decision, Decision::Room);
    self.address.state = match decision {
      Decision::Direct(words) => State::Accepted(words),
      Decision::Mixed(excerpt) => State::blocked("mixed speech", Some(excerpt)),
      Decision::Room => State::blocked("room speech", None),
      Decision::Unclear(reason) => self.unclear_address(reason),
    };
    self.drain_frames();
    // Never release a held action in the gap before a buffered correction. A newer check
    // supersedes this verdict. If only the onset has arrived, keep holding until its check.
    if room && self.address.token == token {
      if self.speech.has_newer_input() {
        self.address.awaiting_next = true;
      } else {
        self.emit(ProviderEvent::SpeechCheck(SpeechCheck::Room));
      }
    }
  }

  pub(super) fn receive(&mut self, frame: Frame, size: usize) {
    if !self.address.pending() {
      self.dispatch_frame(frame);
      return;
    }
    // A handshake or a heartbeat must not be starved by the classifier.
    if let Frame::Event(event, cursor) = &frame
      && event.get("type").and_then(Value::as_str) == Some("ping")
    {
      self.handle(event, *cursor);
      return;
    }
    if self.address.bytes + size > MAX_MESSAGE || self.address.frames.len() >= 2_048 {
      self.teardown(Some("Too much data waiting for the speech check.".to_owned()));
      return;
    }
    self.address.bytes += size;
    self.address.frames.push_back((frame, size));
    if self.address.waiting() {
      self.drain_frames();
    }
  }

  fn drain_frames(&mut self) {
    // A response.done in the backlog can be followed by a speech_started already on the wire.
    // Don't send a queued message in the gap between replaying the two.
    self.sequencer.defer_messages();
    loop {
      let next = match self.address.state {
        State::Checking { .. } => return,
        State::Waiting { .. } => {
          let Some(index) = self.address.frames.iter().position(|(frame, _)| {
            let Frame::Event(event, _) = frame else { return false };
            event.get("type").and_then(Value::as_str) == Some("conversation.item.input_audio_transcription.completed")
              && self.speech.missing(event.get("item_id").and_then(Value::as_str))
          }) else {
            return;
          };
          self.address.frames.remove(index)
        }
        _ => self.address.frames.pop_front(),
      };
      let Some((frame, size)) = next else { break };
      self.address.bytes -= size;
      self.dispatch_frame(frame);
    }
    let out = self.sequencer.caught_up();
    self.send_all(out);
  }

  fn dispatch_frame(&mut self, frame: Frame) {
    match frame {
      Frame::Audio(bytes) => {
        if !self.address.blocked() {
          self.audio(None, pcm_from_bytes(&bytes));
        }
      }
      Frame::Event(event, cursor) => {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or_default();
        if kind.starts_with("response.") && !matches!(kind, "response.created" | "response.done") {
          let id = event.get("response_id").and_then(Value::as_str);
          if !self.speech.is_current(id) || (id.is_some() && id == self.address.rejected_id.as_deref()) {
            return;
          }
          if let State::Blocked { output, .. } = &mut self.address.state {
            // Some servers omit output from response.done. Save ids only, not the proposed content.
            if matches!(kind, "response.output_item.added" | "response.output_item.done")
              && let Some(item_id) = event
                .get("item")
                .and_then(|item| item.get("id"))
                .and_then(Value::as_str)
              && !output.iter().any(|seen| seen == item_id)
            {
              output.push(item_id.to_owned());
            }
            return;
          }
        }
        self.handle(&event, cursor);
      }
    }
  }

  /// Only the first real effect of an approved response gives the person the floor.
  pub(super) fn answered(&mut self, id: Option<&str>, evidence: &'static str) {
    if self.speech.answered(id, evidence)
      && let State::Accepted(words) = std::mem::take(&mut self.address.state)
    {
      self.admit(words);
    }
  }

  fn admit(&mut self, words: String) {
    self.emit(ProviderEvent::SpeechCheck(SpeechCheck::Directed));
    self.address.request(&words);
    self.emit(ProviderEvent::UserSpeechStarted);
    self.emit(ProviderEvent::UserSpeechStopped);
    self.emit(ProviderEvent::UserTranscript(words));
  }

  /// Remove the generated answer and its input from the server's conversation before requesting
  /// any owed reply. Never run a proposed call based on a mixture of room and directed speech.
  pub(super) fn finish_address(&mut self, response: Option<&Value>) -> Option<&'static str> {
    let (reason, excerpt, mut output) = match std::mem::take(&mut self.address.state) {
      State::Blocked {
        reason,
        excerpt,
        output,
      } => (reason, excerpt, output),
      State::Accepted(_) => {
        // An empty or interrupted reply is not evidence for playback. It is still unsafe to
        // let a pending change through after a possible correction.
        self.emit(ProviderEvent::SpeechCheck(SpeechCheck::Directed));
        return None;
      }
      _ => return None,
    };
    self.address.rejected_id = response
      .and_then(|r| r.get("id"))
      .and_then(Value::as_str)
      .map(str::to_owned);
    let items = response.and_then(|r| r.get("output")).and_then(Value::as_array);
    for id in items.into_iter().flatten().filter_map(|item| item.get("id")?.as_str()) {
      if !output.iter().any(|seen| seen == id) {
        output.push(id.to_owned());
      }
    }
    for id in output.iter().rev().map(String::as_str).chain(self.speech.items().rev()) {
      self.send_json(&json!({"type":"conversation.item.delete", "item_id":id}));
    }
    if let Some(words) = excerpt {
      self.admit(words.clone());
      let out = self.sequencer.queue_message(words);
      self.send_all(out);
    }
    Some(reason)
  }
}
