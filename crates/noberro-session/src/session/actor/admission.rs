//! Speech that overlaps delegated work may be a cancellation, even when the speaker stays quiet.
//! Keep reads and playback running. Only changes wait for the verdict.

use std::collections::VecDeque;
use std::time::Duration;

use super::{Actor, CallTarget, Internal, Task, prompts, timers};
use crate::provider::SpeechCheck;
use crate::tools::screen;

const REVIEW_WAIT: Duration = Duration::from_secs(3);
const CHECK_FAILED: &str = "The speech check failed. If you were speaking to Noberro, please say it again.";
const UNVERIFIED: &str =
  "Not run: a possible correction could not be verified. Ask the person to confirm the action before trying again.";
pub(super) const OUT_OF_DATE: &str = "Not run: the person spoke or typed again before this ran. Follow their latest words, and make the call again only if they still want it.";

#[derive(Default)]
pub(super) struct Admission {
  review: Option<Review>,
  /// The changes held while the provider decides whether an utterance was for the assistant.
  check: Option<Vec<Call>>,
  block: Option<Block>,
}

struct Review {
  task: Task,
  next: VecDeque<String>,
  held: Vec<Call>,
}

pub(super) enum Call {
  New {
    call_id: String,
    name: String,
    arguments: String,
  },
  Resolved(CallTarget),
  Timer(timers::Event),
  Screen(super::permissions::Reviewed),
}

enum Block {
  Correction {
    words: String,
    reported: bool,
  },
  Unclear {
    /// It outlives the work and the connection: only words the person is known to have said or typed end it.
    until_words: bool,
  },
}

pub(super) struct Reviewed {
  token: u64,
  decision: Decision,
}

enum Decision {
  Addressed(String),
  Room,
  Unclear(&'static str),
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Verdict {
  addressed: bool,
}

impl Admission {
  pub(super) const fn holding(&mut self) -> Option<&mut Vec<Call>> {
    match &mut self.review {
      Some(review) => Some(&mut review.held),
      None => self.check.as_mut(),
    }
  }

  /// The provider is deciding whether an utterance was for the assistant.
  pub(super) const fn checking(&self) -> bool {
    self.check.is_some()
  }

  /// Calls wait for that decision.
  pub(super) fn holds_calls(&self) -> bool {
    self.check.as_ref().is_some_and(|held| !held.is_empty())
  }

  const fn until_words(&self) -> bool {
    matches!(self.block, Some(Block::Unclear { until_words: true }))
  }

  pub(super) fn end_work(&mut self) {
    self.review = None;
    if !self.until_words() {
      self.block = None;
    }
  }

  /// What still holds on the next connection.
  pub(super) fn carried(mut self) -> Self {
    self.end_work();
    self.check = None;
    self
  }

  pub(super) fn correct(&mut self, text: &str) {
    match &mut self.block {
      Some(Block::Correction { words, reported }) => {
        words.push(' ');
        words.push_str(text);
        *reported = false;
      }
      _ => {
        self.block = Some(Block::Correction {
          words: text.to_owned(),
          reported: false,
        });
      }
    }
  }

  /// A response already on its way when the person interrupted cannot have seen the refusal.
  pub(super) fn response_started(&mut self) {
    if matches!(self.block, Some(Block::Correction { reported: true, .. })) {
      self.block = None;
    }
  }
}

impl Actor {
  pub(super) fn changes(&self, name: &str) -> bool {
    matches!(
      name,
      prompts::SET_TIMER
        | prompts::CANCEL_TIMER
        | prompts::TURN_ON_WATCH
        | prompts::TURN_OFF_WATCH
        | prompts::END_CONVERSATION
        | screen::LOOK_AT_SCREEN
        | screen::SHOW_SCREEN_TO_AGENT
    ) || self.registry.changes(name)
  }

  pub(super) fn hold_for_review(&mut self, name: &str) -> Option<&mut Vec<Call>> {
    if self.work.admission.holding().is_some() && self.changes(name) {
      self.work.admission.holding()
    } else {
      None
    }
  }

  pub(super) fn declined_after_correction(&mut self, call_id: &str, name: &str) -> bool {
    if self.work.admission.block.is_none() || !self.changes(name) {
      return false;
    }
    let output = match &mut self.work.admission.block {
      Some(Block::Correction { words, reported }) => {
        *reported = true;
        prompts::unconfirmed_call(words)
      }
      Some(Block::Unclear { .. }) => UNVERIFIED.to_owned(),
      None => return false,
    };
    tracing::info!(%name, reason = "pending correction", "action declined");
    self.decline(call_id, name, output);
    true
  }

  pub(super) fn screen_request_missing(&mut self, call_id: &str, name: &str, arguments: &str) -> bool {
    if screen::quoted_request(name, arguments, &self.turns.asked) {
      return false;
    }
    tracing::info!(%name, reason = "missing current screen request", "action declined");
    self.decline(call_id, name, "Not run: the screen call needs complete arguments and an exact quote from the current request. If permission is unclear, ask the person. Never invent a quote.".to_owned());
    true
  }

  pub(super) fn review_speech(&mut self, speech: String) {
    if !self.work.working || speech.trim().is_empty() {
      return;
    }
    if let Some(review) = &mut self.work.admission.review {
      review.next.push_back(speech);
      return;
    }
    let task = self.check_speech(speech);
    self.work.admission.review = Some(Review {
      task,
      next: VecDeque::new(),
      held: Vec::new(),
    });
  }

  fn check_speech(&mut self, speech: String) -> Task {
    self.review_token += 1;
    let token = self.review_token;
    let model = self.text_model();
    let input = serde_json::json!({"request": self.turns.asked, "speech": speech}).to_string();
    let internal = self.internal.clone();
    Task::spawn(async move {
      let started = tokio::time::Instant::now();
      let decision = if let Some(model) = model {
        match tokio::time::timeout(REVIEW_WAIT, model.complete(prompts::SPEECH_REVIEW, &input)).await {
          Err(_) => Decision::Unclear("timeout"),
          Ok(Err(_)) => Decision::Unclear("provider error"),
          Ok(Ok(answer)) => match serde_json::from_str::<Verdict>(&answer) {
            Ok(Verdict { addressed: true }) => Decision::Addressed(speech),
            Ok(Verdict { addressed: false }) => Decision::Room,
            Err(_) => Decision::Unclear("invalid verdict"),
          },
        }
      } else {
        Decision::Unclear("no text model")
      };
      tracing::debug!(token, ms = started.elapsed().as_millis(), "speech review finished");
      let _ = internal.send(Internal::SpeechReviewed(Reviewed { token, decision }));
    })
  }

  pub(super) fn speech_reviewed(&mut self, Reviewed { token, decision }: Reviewed) {
    if token != self.review_token {
      return;
    }
    let Some(mut review) = self.work.admission.review.take() else {
      return;
    };
    let outcome = match decision {
      Decision::Addressed(speech) => {
        self.join_in();
        self.last_speech = tokio::time::Instant::now();
        self.work.admission.correct(&speech);
        self.turns.asked.clear();
        self.user_said(speech);
        "correction"
      }
      Decision::Room => "room speech",
      Decision::Unclear(reason) => {
        self.work.admission.block = Some(Block::Unclear { until_words: false });
        reason
      }
    };
    tracing::info!(token, outcome, held = review.held.len(), "speech review");
    if let Some(next) = review.next.pop_front() {
      review.task = self.check_speech(next);
      self.work.admission.review = Some(review);
      return;
    }
    self.resume(review.held);
  }

  /// The provider decides whether an utterance was for the assistant. None of this is the person speaking: it neither
  /// interrupts nor counts as activity.
  pub(super) fn speech_check(&mut self, check: SpeechCheck) {
    tracing::info!(?check, "speech check");
    match check {
      SpeechCheck::Pending => {
        self.work.admission.check.get_or_insert_default();
      }
      SpeechCheck::Room => {
        if let Some(held) = self.work.admission.check.take() {
          self.resume(held);
        }
      }
      // Until the words arrive, later calls of the earlier work are out of date too.
      SpeechCheck::Directed => self.refuse_changes(OUT_OF_DATE),
      SpeechCheck::Unclear => {
        self.refuse_changes(UNVERIFIED);
        self.notice(CHECK_FAILED);
      }
    }
  }

  fn refuse_changes(&mut self, output: &str) {
    self.decline_unstarted(output);
    self.work.admission.check = None;
    self.work.admission.block = Some(Block::Unclear { until_words: true });
  }

  /// The person is known to have said or typed something: their words replace an unverified utterance.
  pub(super) fn new_words(&mut self) {
    if self.work.admission.checking() {
      self.decline_unstarted(OUT_OF_DATE);
    }
    if self.work.admission.until_words() {
      self.work.admission.block = None;
    }
  }

  /// Declines the changes that wait for the provider's check, or for their target or permission. Left to finish, a
  /// lookup could run its change after a later request lifted the refusal.
  fn decline_unstarted(&mut self, output: &str) {
    let resolving: Vec<String> = self
      .tools
      .iter()
      .filter(|(_, run)| run.unstarted() && self.changes(&run.name))
      .map(|(call_id, _)| call_id.clone())
      .collect();
    for call_id in resolving {
      if let Some(run) = self.tools.remove(&call_id) {
        self.decline(&call_id, &run.name, output.to_owned());
      }
    }
    let held = self.work.admission.check.as_mut().map_or_default(std::mem::take);
    for call in held {
      // The others were resolving, and are declined above.
      if let Call::New { call_id, name, .. } = call {
        self.decline(&call_id, &name, output.to_owned());
      }
    }
  }

  fn resume(&mut self, held: Vec<Call>) {
    for call in held {
      match call {
        Call::New {
          call_id,
          name,
          arguments,
        } => self.dispatch_call(call_id, name, arguments),
        Call::Resolved(target) => self.call_target(target),
        Call::Timer(event) => self.timer_event(event),
        Call::Screen(result) => self.screen_reviewed(result),
      }
    }
  }
}
