//! Which of the words heard a response belongs to. The server detects and transcribes everything the microphone picks
//! up, and the model can answer with an empty response.
//!
//! An utterance begins a request once the server's response to it says something or calls a tool, and only once. A
//! response the app asked for is no evidence about speech. Server VAD may start several times for one audio item.
//!
//! Nothing waits for a transcript. One that comes after its speech was admitted is matched by its item and told as
//! that request's words only while no later speech was admitted: the session takes the words it gets for the latest
//! turn. Every other transcript still goes in the chat and the record ([`Speech::take_unanswered`]).
//!
//! Decisions are logged with the utterance's number and age, never its words.
use tokio::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
  Speaking,
  Ended,
  /// The server has had time to respond. A late answer still counts until another item starts.
  Settled,
}

struct Utterance {
  serial: u64,
  item: Option<String>,
  started: Instant,
  stage: Stage,
  committed: bool,
  words: Option<String>,
}

impl Utterance {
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
}

struct Response {
  id: Option<String>,
  /// The oldest provisional items, ending before this response began.
  covers: usize,
  answered: bool,
  /// Someone spoke since, or was speaking when it began.
  interrupted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ended {
  Answered,
  /// An automatic response to speech that did not become a turn.
  Ignored,
  /// An empty response that was not about speech.
  Silent,
}

#[derive(Default)]
pub(super) struct Speech {
  /// Not admitted, oldest first. Only the last can still be going on.
  provisional: Vec<Utterance>,
  /// The latest admitted turn, until its words are told.
  admitted: Vec<Utterance>,
  /// Words that begin no request, until they are told.
  unanswered: Vec<String>,
  /// Items left behind before their transcript came.
  overdue: Vec<String>,
  /// A mute ended this item locally. Its server stop may arrive after the microphone opens on another one.
  muted_item: Option<String>,
  response: Option<Response>,
  serial: u64,
}

impl Speech {
  /// The connection ended. What was heard and not told stays for [`Self::take_unanswered`].
  pub(super) fn reset(&mut self) {
    let mut left = std::mem::take(&mut self.admitted);
    for utterance in self.provisional.drain(..) {
      utterance.decided("record", "connection ended");
      left.push(utterance);
    }
    self.set_aside(left);
    self.overdue.clear();
    self.muted_item = None;
    self.response = None;
  }

  /// Keeps the words of `utterances`, which begin no request, or the items whose words are still to come.
  fn set_aside(&mut self, utterances: Vec<Utterance>) {
    for Utterance { words, item, .. } in utterances {
      match (words, item) {
        (Some(words), _) if !words.is_empty() => self.unanswered.push(words),
        (None, Some(item)) => self.overdue.push(item),
        _ => {}
      }
    }
  }

  /// What the person said that began no request, oldest first, given once.
  pub(super) fn take_unanswered(&mut self) -> Vec<String> {
    std::mem::take(&mut self.unanswered)
  }

  pub(super) fn started(&mut self, item: Option<&str>) {
    if let Some(response) = &mut self.response {
      response.interrupted = true;
    }
    let covered = self.covered();
    if let Some(last) = self.provisional.last_mut()
      && !last.committed
      && item.is_some()
      && last.item.as_deref() == item
    {
      last.stage = Stage::Speaking;
      return;
    }
    let mut left = Vec::new();
    for (index, mut utterance) in std::mem::take(&mut self.provisional).into_iter().enumerate() {
      let cut_by_mute = self.muted_item.is_some() && self.muted_item == utterance.item;
      if index < covered || (!cut_by_mute && utterance.stage != Stage::Settled && utterance.committed) {
        utterance.stage = Stage::Ended;
        self.provisional.push(utterance);
      } else {
        utterance.decided("record", "no response");
        left.push(utterance);
      }
    }
    self.set_aside(left);
    self.serial += 1;
    self.provisional.push(Utterance {
      serial: self.serial,
      item: item.map(str::to_owned),
      started: Instant::now(),
      stage: Stage::Speaking,
      committed: false,
      words: None,
    });
  }

  /// Returns false for a late end that cannot belong to the current speech.
  pub(super) fn stopped(&mut self, item: Option<&str>, committed: bool, muted: bool) -> bool {
    let Some(utterance) = self.provisional.last_mut() else {
      // Speech can have been admitted before its stop.
      return true;
    };
    if item.is_some() && item == self.muted_item.as_deref() && item != utterance.item.as_deref() {
      return false;
    }
    if utterance.stage == Stage::Speaking {
      utterance.stage = Stage::Ended;
      if muted {
        self.muted_item.clone_from(&utterance.item);
      }
    }
    if item.is_some() && utterance.item.as_deref() != item && !utterance.committed {
      utterance.item = item.map(str::to_owned);
    }
    utterance.committed |= committed;
    true
  }

  pub(super) fn settled(&mut self) {
    // A cancellation may arrive after the pause. Keep the covered words for a late answer, but none of the
    // preceding items is still live speech.
    for utterance in &mut self.provisional {
      if utterance.stage == Stage::Ended {
        utterance.stage = Stage::Settled;
      }
    }
  }

  /// The transcript of `item`. One that was told already is ignored.
  pub(super) fn transcribed(&mut self, item: Option<&str>, words: &str) {
    let words = words.trim();
    if let Some(utterance) = self
      .admitted
      .iter_mut()
      .chain(&mut self.provisional)
      .find(|u| u.words.is_none() && (item.is_none() || u.item.as_deref() == item))
    {
      utterance.words = Some(words.to_owned());
      utterance.committed = true;
    } else if let Some(at) = self.overdue.iter().position(|late| Some(late.as_str()) == item) {
      self.overdue.swap_remove(at);
      if !words.is_empty() {
        self.unanswered.push(words.to_owned());
      }
    }
  }

  pub(super) fn response_created(&mut self, id: Option<&str>, ours: bool) {
    let covers = if ours {
      0
    } else {
      self
        .provisional
        .iter()
        .take_while(|u| u.stage != Stage::Speaking)
        .count()
    };
    self.response = Some(Response {
      id: id.map(str::to_owned),
      covers,
      answered: false,
      interrupted: self.provisional.last().is_some_and(|u| u.stage == Stage::Speaking),
    });
  }

  pub(super) fn is_current(&self, id: Option<&str>) -> bool {
    self
      .response
      .as_ref()
      .is_some_and(|response| match (response.id.as_deref(), id) {
        (Some(current), Some(id)) => current == id,
        _ => true,
      })
  }

  /// Sound arriving now is older than the latest speech. Between responses it can only be a late tail.
  pub(super) fn interrupted(&self) -> bool {
    self
      .response
      .as_ref()
      .map_or_else(|| self.newer_unresolved(), |response| response.interrupted)
  }

  /// Speech after what the response covers whose outcome is still to come: a response, or a pause without one.
  pub(super) fn newer_unresolved(&self) -> bool {
    self
      .provisional
      .iter()
      .skip(self.covered())
      .any(|u| u.stage != Stage::Settled)
  }

  pub(super) const fn undecided(&self) -> bool {
    self.covered() > 0
  }

  pub(super) const fn has_newer_input(&self) -> bool {
    self.provisional.len() > self.covered()
  }

  /// The words of the latest admitted turn, given once. A pause can split one request across several items, and part of
  /// a request can mean something else, so this is `None` until every item has its transcript.
  pub(super) fn take_words(&mut self) -> Option<String> {
    if self.admitted.iter().any(|u| u.words.is_none()) {
      return None;
    }
    let mut said = String::new();
    for words in self.admitted.drain(..).filter_map(|u| u.words) {
      if !said.is_empty() && !words.is_empty() {
        said.push(' ');
      }
      said.push_str(&words);
    }
    (!said.is_empty()).then_some(said)
  }

  /// Response `id` produced `evidence`. Returns whether that admits speech.
  pub(super) fn answered(&mut self, id: Option<&str>, evidence: &'static str) -> bool {
    if !self.is_current(id) {
      return false;
    }
    let Some(response) = &mut self.response else {
      return false;
    };
    response.answered = true;
    let covers = std::mem::take(&mut response.covers);
    if covers == 0 {
      return false;
    }
    let left = std::mem::take(&mut self.admitted);
    for utterance in &left {
      utterance.decided("late", "no transcript before the next turn");
    }
    self.set_aside(left);
    for utterance in self.provisional.drain(..covers) {
      utterance.decided("admit", evidence);
      self.admitted.push(utterance);
    }
    true
  }

  pub(super) fn response_done(&mut self, cut: bool) -> Ended {
    let Some(response) = self.response.take() else {
      return Ended::Answered;
    };
    if response.answered {
      return Ended::Answered;
    }
    if response.covers == 0 {
      return Ended::Silent;
    }
    // A request cut off before any output may continue in the next item.
    if cut && self.provisional.len() > response.covers {
      return Ended::Ignored;
    }
    let left: Vec<_> = self.provisional.drain(..response.covers).collect();
    for utterance in &left {
      utterance.decided("record", if cut { "response cut off" } else { "empty response" });
    }
    self.set_aside(left);
    Ended::Ignored
  }

  const fn covered(&self) -> usize {
    match &self.response {
      Some(response) => response.covers,
      None => 0,
    }
  }
}
