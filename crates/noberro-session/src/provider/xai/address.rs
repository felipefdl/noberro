//! Grok can answer a question intended for someone in the room. Check the addressee independently
//! before releasing words or effects. Only wordless signals go ahead of the verdict: that someone
//! started speaking, and the sound of the reply under review, which a rejection takes back.
//! Socket I/O, microphone input and the app's work continue.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::time::{Instant, sleep, timeout};

use super::super::TextProvider;
use super::{
  Client, MAX_MESSAGE, ProviderEvent, Report, SPEECH_STARTED, SpeechCheck, WORDS_WAIT, audio_delta, pcm_from_bytes,
};
use crate::prompts;
use crate::util::Task;

const REVIEW_WAIT: Duration = Duration::from_secs(5);
const CONTEXT_BYTES: usize = 1_200;
const SPEECH_BYTES: usize = 16_384;

pub(super) enum Frame {
  /// A replayed response can only answer results the server had when it started.
  Event(Map<String, Value>, u64),
  Audio(Vec<u8>),
  /// Where the reply under review was heard. The session already has the sound.
  Previewed,
}

impl Frame {
  fn is_onset(&self) -> bool {
    matches!(self, Self::Event(event, _) if event.get("type").and_then(Value::as_str) == Some(SPEECH_STARTED))
  }
}

/// The sound of the reply under review, sent ahead of the verdict.
#[derive(Default, Clone, Copy)]
enum Preview {
  #[default]
  Off,
  /// Nothing but silence so far.
  Ready,
  Playing,
  /// The reply ended or newer speech cut it off. What was sent still needs the verdict.
  Played,
}

impl Preview {
  const fn close(&mut self) {
    *self = match self {
      Self::Off | Self::Ready => Self::Off,
      Self::Playing | Self::Played => Self::Played,
    };
  }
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
  preview: Preview,
  frames: VecDeque<(Frame, usize)>,
  bytes: usize,
  /// Onsets in `frames`, each already reported.
  onsets: usize,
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
      preview: Preview::Off,
      frames: VecDeque::new(),
      bytes: 0,
      onsets: 0,
      rejected_id: None,
      awaiting_next: false,
      request: String::new(),
      answer: String::new(),
      first_delta: true,
    }
  }

  pub(super) fn reset(&mut self) {
    self.state = State::Open;
    self.preview = Preview::Off;
    self.frames.clear();
    self.bytes = 0;
    self.onsets = 0;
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

  /// Someone spoke after what is being replayed.
  pub(super) const fn onset_queued(&self) -> bool {
    self.onsets > 0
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

  /// Take the preview back before anything else is said about the speech it answered.
  pub(super) fn discard_preview(&mut self) {
    if matches!(
      std::mem::take(&mut self.address.preview),
      Preview::Playing | Preview::Played
    ) {
      self.emit(ProviderEvent::DiscardPreview);
    }
  }

  /// Lets the reply whose check just began be heard, along with what the backlog already has of it.
  pub(super) fn start_preview(&mut self) {
    // Newer speech took the floor from this reply.
    if !self.address.pending() || self.speech.has_newer_input() || self.address.onset_queued() {
      return;
    }
    self.address.preview = Preview::Ready;
    for (frame, size) in std::mem::take(&mut self.address.frames) {
      match self.preview(frame) {
        Some(frame) => self.address.frames.push_back((frame, size)),
        None => self.address.bytes -= size,
      }
    }
  }

  /// Sends the sound of the reply under review and returns what is left to hold for the verdict.
  fn preview(&mut self, frame: Frame) -> Option<Frame> {
    if matches!(self.address.preview, Preview::Off | Preview::Played) {
      return Some(frame);
    }
    let pcm = match &frame {
      Frame::Audio(bytes) => Some(pcm_from_bytes(bytes)),
      Frame::Previewed => None,
      Frame::Event(event, _) => {
        let field = |key: &str| event.get(key).and_then(Value::as_str);
        match field("type").unwrap_or_default() {
          SPEECH_STARTED | "response.created" => {
            self.address.preview.close();
            None
          }
          "response.done" => {
            let id = event.get("response").and_then(|r| r.get("id")).and_then(Value::as_str);
            if self.speech.is_current(id) {
              self.address.preview.close();
            }
            None
          }
          "response.output_audio.delta" | "response.audio.delta" if !self.is_stale(field("response_id")) => {
            audio_delta(event)
          }
          _ => None,
        }
      }
    };
    let Some(pcm) = pcm else { return Some(frame) };
    // Silence before the first sound is no answer to speech.
    let silent = matches!(self.address.preview, Preview::Ready) && pcm.iter().all(|sample| *sample == 0);
    if silent || pcm.is_empty() {
      return None;
    }
    self.address.preview = Preview::Playing;
    self.emit(ProviderEvent::PreviewAudio(pcm));
    Some(Frame::Previewed)
  }

  /// The event is of an earlier response or a rejected one.
  fn is_stale(&self, id: Option<&str>) -> bool {
    !self.speech.is_current(id) || (id.is_some() && id == self.address.rejected_id.as_deref())
  }

  fn unclear_address(&mut self, reason: &'static str) -> State {
    self.discard_preview();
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
      Decision::Direct(words) => {
        self.address.preview = Preview::Off;
        State::Accepted(words)
      }
      Decision::Mixed(excerpt) => {
        self.discard_preview();
        State::blocked("mixed speech", Some(excerpt))
      }
      Decision::Room => {
        self.discard_preview();
        State::blocked("room speech", None)
      }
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
    // Someone speaking cuts playback at once, even while older speech is under review.
    if frame.is_onset() {
      self.emit(ProviderEvent::SpeechOnset);
    }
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
    let Some(frame) = self.preview(frame) else { return };
    self.address.bytes += size;
    self.address.onsets += usize::from(frame.is_onset());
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
      self.address.onsets -= usize::from(frame.is_onset());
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
      Frame::Previewed => {
        if !self.address.blocked() {
          self.answered(None, "speech");
        }
      }
      Frame::Event(event, cursor) => {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or_default();
        if kind.starts_with("response.") && !matches!(kind, "response.created" | "response.done") {
          let id = event.get("response_id").and_then(Value::as_str);
          if self.is_stale(id) {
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
        // Newer speech has its own outcome to come.
        if !self.speech.newer_unresolved() {
          self.emit(ProviderEvent::SpeechIgnored);
        }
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
