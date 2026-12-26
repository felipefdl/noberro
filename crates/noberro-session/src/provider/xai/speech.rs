//! Server VAD may start several times for one audio item. Its transcript is provisional until both
//! the address check and a nonempty response agree. App-initiated responses cannot admit speech.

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
  provisional: Vec<Utterance>,
  response: Option<Response>,
  serial: u64,
}

impl Speech {
  pub(super) fn reset(&mut self) {
    for utterance in self.provisional.drain(..) {
      utterance.decided("discard", "connection ended");
    }
    self.response = None;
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
    let mut index = 0;
    self.provisional.retain_mut(|utterance| {
      let keep = index < covered || (utterance.stage != Stage::Settled && utterance.committed);
      index += 1;
      if keep {
        utterance.stage = Stage::Ended;
      } else {
        utterance.decided("discard", "no response");
      }
      keep
    });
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

  pub(super) fn stopped(&mut self, item: Option<&str>, committed: bool) {
    let Some(utterance) = self.provisional.last_mut() else {
      return;
    };
    if utterance.stage == Stage::Speaking {
      utterance.stage = Stage::Ended;
    }
    if item.is_some() && utterance.item.as_deref() != item && !utterance.committed {
      utterance.item = item.map(str::to_owned);
    }
    utterance.committed |= committed;
  }

  pub(super) fn settled(&mut self) {
    let covered = self.covered();
    for utterance in self.provisional.iter_mut().skip(covered) {
      if utterance.stage == Stage::Ended {
        utterance.stage = Stage::Settled;
      }
    }
  }

  /// During a review, only the missing transcript for that response may overtake buffered events.
  pub(super) fn missing(&self, item: Option<&str>) -> bool {
    self
      .provisional
      .iter()
      .take(self.covered())
      .any(|u| u.words.is_none() && (item.is_none() || u.item.as_deref() == item))
  }

  pub(super) fn transcribed(&mut self, item: Option<&str>, words: &str) {
    if let Some(utterance) = self
      .provisional
      .iter_mut()
      .find(|u| u.words.is_none() && (item.is_none() || u.item.as_deref() == item))
    {
      utterance.words = Some(words.trim().to_owned());
      utterance.committed = true;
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
    match (self.response.as_ref().and_then(|response| response.id.as_deref()), id) {
      (Some(current), Some(id)) => current == id,
      _ => true,
    }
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

  /// A pause can split a single request across two committed items. Wait for both, in order.
  pub(super) fn words(&self) -> Option<String> {
    let mut said = String::new();
    for utterance in self.provisional.iter().take(self.covered()) {
      let words = utterance.words.as_deref()?;
      if !said.is_empty() && !words.is_empty() {
        said.push(' ');
      }
      said.push_str(words);
    }
    Some(said)
  }

  pub(super) fn items(&self) -> impl DoubleEndedIterator<Item = &str> {
    self
      .provisional
      .iter()
      .take(self.covered())
      .filter(|u| u.committed)
      .filter_map(|u| u.item.as_deref())
  }

  pub(super) fn answered(&mut self, id: Option<&str>, evidence: &'static str) -> bool {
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
    }
    covers > 0
  }

  pub(super) fn response_done(&mut self, cut: bool, rejected: Option<&'static str>) -> Ended {
    let Some(response) = self.response.take() else {
      return Ended::Answered;
    };
    if response.answered {
      return Ended::Answered;
    }
    if response.covers == 0 {
      return Ended::Silent;
    }
    // A request cut off before any output may continue in the next item, but rejected speech never does.
    if rejected.is_none() && cut && self.provisional.len() > response.covers {
      return Ended::Ignored;
    }
    for utterance in self.provisional.drain(..response.covers) {
      utterance.decided("discard", rejected.unwrap_or("empty response"));
    }
    Ended::Ignored
  }

  const fn covered(&self) -> usize {
    match &self.response {
      Some(response) => response.covers,
      None => 0,
    }
  }
}
