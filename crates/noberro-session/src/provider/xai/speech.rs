//! Which speech belongs to the conversation. The server detects and transcribes everything the microphone picks up,
//! also a cough, a television, or people talking to each other, and the model answers those with an empty response.
//!
//! An utterance is provisional until the response the server gave it produces something: speech, text, or a tool
//! call. Only then is it admitted, once. An utterance whose response stays empty is dropped, and so is one that got
//! no response by the time somebody speaks again or the connection ends. A response the app asked for is no evidence
//! about speech.
//!
//! Speech the person split with a pause stays together: when new speech cuts a response off before it said anything,
//! the model never decided on what came before, so the next response decides on both.
//!
//! Decisions are logged with the utterance's number and age, never its words.

use tokio::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
  Speaking,
  Ended,
  /// Ended, and the server gave it no response in the usual time. A late one still counts, until new speech starts.
  Settled,
}

struct Utterance {
  /// Its number on this conversation, for the log.
  serial: u64,
  /// The conversation items it is known by.
  items: Vec<String>,
  started: Instant,
  stage: Stage,
  /// The transcript, empty when there was nothing to transcribe.
  words: Option<String>,
  /// Admitted, and its transcript took too long to wait for.
  overdue: bool,
}

impl Utterance {
  /// Whether `item` names it. A transcript without an item belongs to the first utterance without one.
  fn is(&self, item: Option<&str>) -> bool {
    item.map_or_else(
      || self.words.is_none(),
      |item| self.items.iter().any(|known| known == item),
    )
  }

  fn decided(&self, decision: &'static str, reason: &'static str) {
    tracing::info!(
      provider = "xai",
      decision,
      reason,
      turn = self.serial,
      elapsed_ms = self.started.elapsed().as_millis(),
      "voice admission"
    );
  }

  fn waits(&self, reason: &'static str) {
    tracing::debug!(
      provider = "xai",
      decision = "wait",
      reason,
      turn = self.serial,
      elapsed_ms = self.started.elapsed().as_millis(),
      "voice admission"
    );
  }
}

struct Response {
  id: Option<String>,
  /// How many of the oldest provisional utterances it is the server's response to.
  covers: usize,
  answered: bool,
}

/// How a response ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
  /// It said something or called a tool.
  Answered,
  /// It was the server's response to speech, and nothing came of it.
  Ignored,
  /// Nothing came of it, and it was not about speech.
  Silent,
}

#[derive(Default)]
pub struct Speech {
  /// Not admitted, oldest first. Only the last can still be going on.
  provisional: Vec<Utterance>,
  /// Admitted, with the transcript still to be told.
  admitted: Vec<Utterance>,
  response: Option<Response>,
  serial: u64,
}

impl Speech {
  /// The connection ended: speech without an answer goes with it.
  pub fn reset(&mut self) {
    for utterance in self.provisional.drain(..) {
      utterance.decided("discard", "connection ended");
    }
    self.admitted.clear();
    self.response = None;
  }

  pub fn started(&mut self, item: Option<&str>) {
    let covered = self.covered();
    let mut index = 0;
    self.provisional.retain_mut(|utterance| {
      let keep = index < covered || utterance.stage != Stage::Settled;
      index += 1;
      if keep {
        utterance.stage = Stage::Ended;
      } else {
        utterance.decided("discard", "no response");
      }
      keep
    });
    self.serial += 1;
    let utterance = Utterance {
      serial: self.serial,
      items: item.map(str::to_owned).into_iter().collect(),
      started: Instant::now(),
      stage: Stage::Speaking,
      words: None,
      overdue: false,
    };
    utterance.waits("speech detected");
    self.provisional.push(utterance);
  }

  /// The utterance ended, or its audio became the conversation item `item`.
  pub fn stopped(&mut self, item: Option<&str>) {
    let known = item.and_then(|item| self.provisional.iter().position(|utterance| utterance.is(Some(item))));
    let utterance = match known {
      Some(index) => self.provisional.get_mut(index),
      None => self.provisional.last_mut(),
    };
    let Some(utterance) = utterance else {
      return;
    };
    if utterance.stage == Stage::Speaking {
      utterance.stage = Stage::Ended;
    }
    if let (None, Some(item)) = (known, item) {
      utterance.items.push(item.to_owned());
    }
  }

  /// The server had time to respond to what ended.
  pub fn settled(&mut self) {
    let covered = self.covered();
    for utterance in self.provisional.iter_mut().skip(covered) {
      if utterance.stage == Stage::Ended {
        utterance.stage = Stage::Settled;
        utterance.waits("no response yet");
      }
    }
  }

  /// The transcript of `item`. One for speech that was dropped, or was told already, is ignored.
  pub fn transcribed(&mut self, item: Option<&str>, words: &str) {
    let utterance = self
      .admitted
      .iter_mut()
      .chain(&mut self.provisional)
      .find(|utterance| utterance.is(item));
    if let Some(utterance) = utterance {
      utterance.words = Some(words.to_owned());
    }
  }

  /// A response started. One the app asked for (`ours`) answers no speech.
  pub fn response_created(&mut self, id: Option<&str>, ours: bool) {
    let mut covers = 0;
    if !ours {
      for utterance in &mut self.provisional {
        if utterance.stage == Stage::Speaking {
          break;
        }
        utterance.stage = Stage::Ended;
        utterance.waits("response started");
        covers += 1;
      }
    }
    self.response = Some(Response {
      id: id.map(str::to_owned),
      covers,
      answered: false,
    });
  }

  /// Whether an event of response `id` belongs to the response in flight, also when either has no id.
  pub fn is_current(&self, id: Option<&str>) -> bool {
    match (self.response.as_ref().and_then(|response| response.id.as_deref()), id) {
      (Some(current), Some(id)) => current == id,
      _ => true,
    }
  }

  /// Whether the response in flight is to speech and has produced nothing yet.
  pub const fn undecided(&self) -> bool {
    self.covered() > 0
  }

  /// Response `id` produced `evidence`. Returns whether that admits speech.
  pub fn answered(&mut self, id: Option<&str>, evidence: &'static str) -> bool {
    if !self.is_current(id) {
      return false;
    }
    let Some(response) = &mut self.response else {
      return false;
    };
    response.answered = true;
    let covers = std::mem::take(&mut response.covers);
    for utterance in self.provisional.drain(..covers) {
      utterance.decided("admit", evidence);
      self.admitted.push(utterance);
    }
    covers > 0
  }

  /// The response in flight ended; `cut` when the server says it did not complete.
  pub fn response_done(&mut self, cut: bool) -> Ended {
    let Some(response) = self.response.take() else {
      return Ended::Answered;
    };
    if response.answered {
      return Ended::Answered;
    }
    if response.covers == 0 {
      return Ended::Silent;
    }
    if cut && self.provisional.len() > response.covers {
      for utterance in self.provisional.iter().take(response.covers) {
        utterance.waits("more speech cut the response off");
      }
      return Ended::Ignored;
    }
    let reason = if cut { "response cut off" } else { "empty response" };
    for utterance in self.provisional.drain(..response.covers) {
      utterance.decided("discard", reason);
    }
    Ended::Ignored
  }

  /// The transcripts of admitted speech that have arrived, each given once.
  pub fn take_words(&mut self) -> Option<String> {
    let mut said = String::new();
    self.admitted.retain_mut(|utterance| {
      let Some(words) = utterance.words.take() else {
        return true;
      };
      let words = words.trim();
      if !said.is_empty() && !words.is_empty() {
        said.push(' ');
      }
      said.push_str(words);
      false
    });
    (!said.is_empty()).then_some(said)
  }

  /// Whether a transcript of admitted speech is still worth waiting for.
  pub fn awaits_words(&self) -> bool {
    self.admitted.iter().any(|utterance| !utterance.overdue)
  }

  /// Nothing waits any longer for the missing transcripts. They are still told when they arrive.
  pub fn words_overdue(&mut self) {
    for utterance in &mut self.admitted {
      if !utterance.overdue {
        utterance.overdue = true;
        utterance.decided("release", "no transcript yet");
      }
    }
  }

  const fn covered(&self) -> usize {
    match &self.response {
      Some(response) => response.covers,
      None => 0,
    }
  }
}
