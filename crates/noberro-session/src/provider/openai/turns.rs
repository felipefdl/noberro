//! Who is speaking to whom: which transcribed speech was meant for the assistant, and where an answer begins and
//! ends.
//!
//! Live transcribes everything the microphone picks up and decides by itself what to answer, without saying so.
//! Transcribed words are therefore only a candidate until Live reacts to them. Two things admit them:
//!
//! - an answer of the voice model begins: the first words, or the first audio, of a new stretch of speech;
//! - the voice model delegates work.
//!
//! The rest of what the assistant says proves nothing about the words heard meanwhile: the remainder of an answer,
//! a result the backend returned (the app's news included), and the line that acknowledges work just started.
//! A candidate nobody answers is dropped, never joined to later speech, and its words reach neither the session,
//! the log, nor the judge of answers. The one exception is speech that ends while the backend works. It may take
//! back a request that is about to change something, so the session gets it once for review
//! ([`ProviderEvent::ReviewSpeech`]) and this side is done with it.
//!
//! Transcription trails speech by about a second, so words that arrive just after an answer or a delegation began
//! belong to what it reacted to. Function calls wait while an utterance is open: a call never overtakes the words
//! that asked for it, nor words that may correct it.

use std::time::Duration;

use tokio::time::Instant;

use super::sequencer::Source;
use super::{Client, Report, SPEECH_END, SPEECH_PEAK, Timer};
use crate::audio::Pcm;
use crate::prompts;
use crate::provider::ProviderEvent;

/// No transcript fragment from the user for this long ends their utterance. Fragments of one sentence arrive up to
/// half a second apart.
pub(super) const USER_PAUSE: Duration = Duration::from_millis(900);
/// How long the first words of an answer wait for the last fragments of what the user said, which arrive up to a
/// quarter of a second after the answer begins.
pub(super) const LATE_FRAGMENT: Duration = Duration::from_millis(400);
/// How far transcription trails speech: words that arrive within this of the start of an answer were spoken before
/// it.
pub(super) const WORDS_LAG: Duration = Duration::from_secs(1);
/// How long speech that has ended may still be answered. The voice model answers within a second or two.
pub(super) const ANSWER_WAIT: Duration = Duration::from_secs(5);
/// A delegation this long before the first transcribed words of an utterance belongs to that utterance, and what
/// the voice says for the first time this long after work started acknowledges that work.
pub(super) const HANDOVER_LEADS: Duration = Duration::from_secs(3);
/// Most a function call waits for an utterance to end.
pub(super) const CALL_HOLD: Duration = Duration::from_secs(3);
/// How long an answer stays open for speech that is due: the audio of words that arrived, or a result the backend
/// just returned. It begins within a second or two.
pub(super) const RESULT_WAIT: Duration = Duration::from_secs(4);
/// Samples of silence after which new words are a new answer when there is something new to say: 600 ms, the longest
/// pause measured inside one.
const ANSWER_GAP: usize = 14_400;

/// Where an utterance stands.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Standing {
  /// Its words are arriving and nothing has answered them.
  #[default]
  Candidate,
  /// It ended unanswered and may still be answered for [`ANSWER_WAIT`].
  Ended,
  /// Admitted while the assistant talks over it: the user gets the floor once the assistant stops.
  Interrupting,
  /// Admitted after its answer began to play: giving the user the floor now would cut that answer.
  Answered,
  /// Admitted, and [`ProviderEvent::UserSpeechStarted`] was sent.
  Started,
}

/// The user's latest utterance, from transcript fragments.
#[derive(Default)]
pub(super) struct Utterance {
  words: String,
  standing: Standing,
  began: Option<Instant>,
}

impl Utterance {
  const fn admitted(&self) -> bool {
    matches!(
      self.standing,
      Standing::Interrupting | Standing::Answered | Standing::Started
    )
  }

  /// There are words nothing has answered.
  const fn pending(&self) -> bool {
    !self.admitted() && !self.words.is_empty()
  }

  /// More of its words may come.
  fn open(&self) -> bool {
    self.admitted() || (self.pending() && self.standing == Standing::Candidate)
  }

  /// Admitted, and the session does not know yet.
  pub(super) const fn unannounced(&self) -> bool {
    matches!(self.standing, Standing::Interrupting | Standing::Answered)
  }
}

/// A stretch of the assistant's speech, words and audio, up to the silence that ends it.
#[derive(Clone, Copy)]
pub(super) struct Stretch {
  /// It answers the user: not a backend result, nor an acknowledgement of work.
  answers: bool,
  /// Some of its words went to the session.
  let_out: bool,
}

/// An answer given without the backend, for the judge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Exchange {
  /// What the user said.
  pub(super) said: String,
  /// What the voice model answered.
  pub(super) answer: String,
  /// The last answer the backend gave before it, empty when there was none: repeating it is no new claim.
  pub(super) confirmed: String,
}

/// An answer with the judge, or found to need backend work that waits for the user to finish.
pub(super) struct Recovery {
  exchange: Exchange,
  due: bool,
}

impl Client {
  /// Words the microphone picked up.
  pub(super) fn user_fragment(&mut self, delta: &str) {
    if self.utterance.standing == Standing::Ended {
      self.forget_speech("newer speech followed it");
    }
    if self.utterance.words.is_empty() && !self.utterance.admitted() {
      self.next_utterance();
      if self.replied_at.is_some_and(|at| at.elapsed() < WORDS_LAG) {
        self.admit(Standing::Answered, "its words came just after the answer began");
      }
    }
    self.utterance.words.push_str(delta);
    let pause = if self.held.is_empty() {
      USER_PAUSE
    } else {
      LATE_FRAGMENT
    };
    self.timers.arm(Timer::UserPause, pause, &self.reports);
  }

  fn next_utterance(&mut self) {
    self.utterances += 1;
    self.utterance = Utterance {
      began: Some(Instant::now()),
      ..Utterance::default()
    };
  }

  /// The one record of an admission decision; never the words.
  fn log_admission(&self, decision: &'static str, reason: &'static str) {
    tracing::info!(
      provider = "openai",
      decision,
      reason,
      utterance = self.utterances,
      waited_ms = self.utterance.began.map_or(0, |at| at.elapsed().as_millis()),
      "voice admission"
    );
  }

  /// The utterance was meant for the assistant. `standing` is how the session learns of it.
  fn admit(&mut self, standing: Standing, reason: &'static str) {
    self.timers.cancel(Timer::Unanswered);
    let late = standing == Standing::Answered;
    if self.asked.is_empty() || (self.answered && !late) {
      // A new request: what was asked, answered, and handed over so far is behind it.
      self.asked.clear();
      self.handed_over = false;
      if !late {
        self.answer.clear();
      }
    }
    if !late {
      self.answered = false;
    }
    self.void_recovery("the user went on");
    self.turn_open = true;
    self.log_admission("admit", reason);
    let ended = self.utterance.standing == Standing::Ended;
    self.utterance.standing = standing;
    if standing == Standing::Started {
      self.user_starts();
    }
    if ended {
      self.close_utterance();
    }
  }

  /// The user has the floor.
  fn user_starts(&mut self) {
    self.utterance.standing = Standing::Started;
    self.emit(ProviderEvent::UserSpeechStarted);
    self.report_working();
  }

  /// Drops words nobody answered.
  fn forget_speech(&mut self, reason: &'static str) {
    self.timers.cancel(Timer::UserPause);
    self.timers.cancel(Timer::Unanswered);
    self.log_admission("discard", reason);
    self.utterance = Utterance::default();
  }

  /// Nobody answered the utterance in time.
  pub(super) fn unanswered(&mut self) {
    self.forget_speech("nobody answered it");
    self.recover();
  }

  /// Ends the user's utterance, if one is open, and the answer that waited only for it.
  pub(super) fn flush_user(&mut self) {
    self.close_utterance();
    self.maybe_turn_done();
  }

  fn close_utterance(&mut self) {
    self.timers.cancel(Timer::UserPause);
    if self.utterance.admitted() {
      self.close_admitted();
    } else {
      self.close_candidate();
    }
    self.release_calls();
  }

  fn close_candidate(&mut self) {
    let said = self.utterance.words.trim();
    if said.is_empty() {
      self.utterance = Utterance::default();
      self.recover();
    } else if self.working || !self.held_calls.is_empty() {
      let words = said.to_owned();
      self.log_admission("review", "it ended unanswered while the backend works");
      self.utterance = Utterance::default();
      self.reviewed_at = Some(Instant::now());
      self.void_recovery("later speech is under review");
      self.emit(ProviderEvent::ReviewSpeech(words));
    } else if self.utterance.standing == Standing::Candidate {
      self.utterance.standing = Standing::Ended;
      self.timers.arm(Timer::Unanswered, ANSWER_WAIT, &self.reports);
    }
  }

  /// Reports an admitted utterance, then what waited for it, in the order it belongs: the words, the work they
  /// started, the answer.
  fn close_admitted(&mut self) {
    let utterance = std::mem::take(&mut self.utterance);
    if utterance.standing == Standing::Started {
      self.emit(ProviderEvent::UserSpeechStopped);
    }
    let said = utterance.words.trim();
    if said.is_empty() {
      tracing::debug!("the work was delegated for speech that was never transcribed");
    } else {
      if !self.asked.is_empty() {
        self.asked.push(' ');
      }
      self.asked.push_str(said);
      self.emit(ProviderEvent::UserTranscript(said.to_owned()));
    }
    self.report_working();
    for delta in std::mem::take(&mut self.held) {
      self.let_out(delta);
    }
    if !self.speaking && !self.awaiting_result {
      self.stretch = None;
    }
  }

  /// Sends a report of the backend's work, unless it must wait: a function call for the open utterance to end, and
  /// everything after that call for the call.
  pub(super) fn report_work(&mut self, event: ProviderEvent) {
    let call = matches!(event, ProviderEvent::FunctionCall { .. });
    if self.held_calls.is_empty() {
      if !call || !self.utterance.open() {
        self.emit(event);
        return;
      }
      tracing::debug!("a function call waits for the end of the user's utterance");
      self.timers.arm(Timer::Calls, CALL_HOLD, &self.reports);
    }
    self.held_calls.push(event);
  }

  fn release_calls(&mut self) {
    self.timers.cancel(Timer::Calls);
    for event in std::mem::take(&mut self.held_calls) {
      self.emit(event);
    }
  }

  /// The voice model handed a request of the user's to the backend.
  pub(super) fn delegated_by_user(&mut self) {
    self.sequencer.person_took_over();
    let reviewed = self.reviewed_at.take().is_some_and(|at| at.elapsed() < ANSWER_WAIT);
    let known = self.recovery.is_some() || (!self.asked.is_empty() && !self.handed_over);
    if self.utterance.pending() {
      let talked_over = self.speaking && self.trailing == 0;
      let standing = if talked_over {
        Standing::Interrupting
      } else {
        Standing::Started
      };
      self.admit(standing, "work was delegated for it");
    } else if !self.utterance.admitted() && !known && !reviewed {
      // A delegation can come just before the first words of a short utterance are transcribed.
      let heard = self.speaking || self.stretch.is_some_and(|stretch| stretch.let_out);
      let standing = if heard { Standing::Answered } else { Standing::Started };
      self.next_utterance();
      self.admit(standing, "work was delegated before its words came");
      self.timers.arm(Timer::UserPause, HANDOVER_LEADS, &self.reports);
    }
    self.void_recovery("the voice model handed the request over");
    self.handed_over = true;
  }

  /// A new stretch of the assistant's speech begins. When it is neither a result nor an acknowledgement, it answers
  /// what the user said last.
  fn begin_stretch(&mut self) {
    let result = std::mem::take(&mut self.result_due);
    let acknowledges = self.work_started.take().is_some_and(|at| at.elapsed() < HANDOVER_LEADS);
    let mut answers = !result && !acknowledges;
    if answers {
      let reviewed = self.reviewed_at.take().is_some_and(|at| at.elapsed() < ANSWER_WAIT);
      // The session judges reviewed speech, so its answer counts for nothing here.
      answers = !reviewed || self.utterance.pending();
    }
    self.stretch = Some(Stretch {
      answers,
      let_out: false,
    });
    if self.utterance.standing == Standing::Interrupting {
      self.user_starts();
    }
    if !answers {
      return;
    }
    if self.utterance.pending() {
      self.replied_at = Some(Instant::now());
      self.admit(Standing::Started, "the assistant answered it");
    } else if self.utterance.admitted() || self.asked.is_empty() {
      self.replied_at = Some(Instant::now());
    }
  }

  /// A chunk of the output stream. Only stretches with speech in them are played: from the first chunk with speech,
  /// through the short silences inside the answer, to [`SPEECH_END`] of silence. The silence between answers is
  /// dropped, so the session hears audio only while the assistant speaks.
  pub(super) fn assistant_audio(&mut self, pcm: Pcm) {
    let speech = pcm.iter().any(|sample| sample.unsigned_abs() >= SPEECH_PEAK);
    if speech {
      if !self.speaking {
        self.speaking = true;
        self.turn_open = true;
        // Speech that begins after the backend answered is its result being spoken.
        self.awaiting_result = false;
        self.timers.cancel(Timer::Result);
        tracing::debug!(
          silent_chunks_dropped = self.trace.silent_chunks,
          "speech gate opens: the output stream has speech in it"
        );
        self.trace.silent_chunks = 0;
        self.trace.speech_chunks = 0;
        self.trace.speech_samples = 0;
        self.trace.speech_peak = 0;
        if self.stretch.is_none() {
          self.begin_stretch();
        }
      }
      self.trailing = 0;
      self.trace.speech_chunks += 1;
      self.trace.speech_samples += pcm.len();
      self.trace.speech_peak = self
        .trace
        .speech_peak
        .max(pcm.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or(0));
      self.emit(ProviderEvent::Audio(pcm));
    } else if self.speaking {
      self.trailing += pcm.len();
      self.trace.speech_chunks += 1;
      self.trace.speech_samples += pcm.len();
      self.emit(ProviderEvent::Silence(pcm));
      if self.trailing >= SPEECH_END {
        self.speaking = false;
        self.trailing = 0;
        tracing::debug!(
          chunks = self.trace.speech_chunks,
          audio_ms = self.trace.speech_samples / 24,
          peak = self.trace.speech_peak,
          "speech gate closes: a second of silence"
        );
        if self.held.is_empty() {
          self.stretch = None;
        }
        if self.utterance.standing == Standing::Interrupting {
          self.user_starts();
        }
        self.maybe_turn_done();
      }
    } else {
      self.trace.silent_chunks += 1;
    }
  }

  /// Words of the assistant. The first words of an answer wait until the utterance they answer has ended: its last
  /// fragments arrive after the answer begins, and would otherwise read as a new utterance after it.
  pub(super) fn assistant_words(&mut self, delta: &str) {
    self.turn_open = true;
    if !self.speaking && !self.awaiting_result {
      // Words arrive ahead of their audio: the answer is not over before it was spoken.
      self.awaiting_result = true;
      self.timers.arm(Timer::Result, RESULT_WAIT, &self.reports);
    }
    let something_new =
      self.result_due || self.utterance.pending() || self.utterance.standing == Standing::Interrupting;
    let paused = self.speaking && self.trailing >= ANSWER_GAP;
    if self.stretch.is_none() || (paused && something_new) {
      self.begin_stretch();
    }
    let first = self.stretch.is_some_and(|stretch| !stretch.let_out);
    if !self.held.is_empty() || (first && self.utterance.admitted()) {
      if self.held.is_empty() {
        tracing::debug!("the answer's first words wait for the end of the user's utterance");
        let wait = if self.utterance.words.is_empty() {
          WORDS_LAG
        } else {
          LATE_FRAGMENT
        };
        self.timers.arm(Timer::UserPause, wait, &self.reports);
      }
      self.held.push(delta.to_owned());
      return;
    }
    self.let_out(delta.to_owned());
  }

  fn let_out(&mut self, delta: String) {
    if let Some(stretch) = &mut self.stretch {
      stretch.let_out = true;
      if stretch.answers {
        self.answer.push_str(&delta);
      }
    }
    self.answered = true;
    self.emit(ProviderEvent::AssistantDelta(delta));
  }

  /// Speech that was due did not begin.
  pub(super) fn result_overdue(&mut self) {
    tracing::debug!("speech that was due did not begin: the answer no longer waits for it");
    self.awaiting_result = false;
    self.result_due = false;
    if !self.speaking && self.held.is_empty() {
      self.stretch = None;
    }
    self.maybe_turn_done();
  }

  /// Ends the assistant's answer once its speech has stopped, the user's words before it are in, the backend is
  /// idle, and no backend result is unspoken.
  pub(super) fn maybe_turn_done(&mut self) {
    if !self.turn_open {
      return;
    }
    if self.speaking
      || self.awaiting_result
      || self.utterance.admitted()
      || !self.held.is_empty()
      || self.working
      || !self.sequencer.is_idle()
    {
      tracing::debug!(
        speaking = self.speaking,
        speech_due = self.awaiting_result,
        user_words_due = self.utterance.admitted(),
        words_held = self.held.len(),
        working = self.working,
        backend = %self.sequencer.describe(),
        "the answer stays open"
      );
      return;
    }
    tracing::debug!("the answer ended: speech stopped, the backend is idle, nothing is due");
    self.turn_open = false;
    self.result_due = false;
    self.emit(ProviderEvent::TurnDone);
    self.judge_answer();
  }

  /// The voice model sometimes says it is doing something and hands nothing to the backend, which leaves the user
  /// waiting for nothing. An answer to the user's words that came with no backend work is judged, and
  /// [`Client::unkept`] starts the work when it was needed.
  fn judge_answer(&mut self) {
    let said = std::mem::take(&mut self.asked);
    let answer = std::mem::take(&mut self.answer);
    self.answered = false;
    if std::mem::replace(&mut self.handed_over, false) || said.trim().is_empty() || answer.trim().is_empty() {
      return;
    }
    self.judged += 1;
    let token = self.judged;
    tracing::debug!("the voice model answered without the backend: judging whether work was due");
    let exchange = Exchange {
      said,
      answer,
      confirmed: self.confirmed.clone(),
    };
    let verdict = (self.judge)(self.setup.api_key.clone(), exchange.clone());
    let reports = self.reports.clone();
    self.recovery = Some(Recovery { exchange, due: false });
    tokio::spawn(async move {
      let _ = reports.send(Report::Unkept(token, verdict.await));
    });
  }

  /// The verdict on the last answer.
  pub(super) fn unkept(&mut self, needed: bool) {
    let Some(recovery) = &mut self.recovery else {
      return;
    };
    if needed {
      recovery.due = true;
      self.recover();
    } else {
      self.recovery = None;
      tracing::info!(
        provider = "openai",
        decision = "none",
        reason = "the answer needed no backend work",
        "voice recovery"
      );
    }
  }

  /// Hands the backend the request the voice model kept, once no speech is open that may take it back.
  fn recover(&mut self) {
    if self.utterance.pending() || self.utterance.admitted() {
      return;
    }
    let Some(Recovery { exchange, .. }) = self.recovery.take_if(|recovery| recovery.due) else {
      return;
    };
    tracing::info!(
      provider = "openai",
      decision = "start",
      reason = "the voice model promised work it did not hand over",
      "voice recovery"
    );
    self.turn_open = true;
    let out = self.sequencer.queue(
      Source::Person,
      prompts::unkept_promise(&exchange.said, &exchange.answer),
    );
    self.send_or_explain(out, "the request the voice model kept");
    self.set_working(true);
  }

  /// The answer with the judge is behind the conversation: whatever the verdict, nothing starts for it.
  pub(super) fn void_recovery(&mut self, reason: &'static str) {
    if self.recovery.take().is_some() {
      tracing::info!(provider = "openai", decision = "void", reason, "voice recovery");
    }
  }

  /// The connection is ending. Admitted words still reach the session, with the calls that waited for them. Words
  /// nobody answered are dropped, and so are calls that waited for them: they may be what those words take back.
  pub(super) fn settle(&mut self) {
    self.timers = super::Timers::default();
    self.turn_open = false;
    self.speaking = false;
    self.trailing = 0;
    self.awaiting_result = false;
    self.result_due = false;
    self.backend_answered = false;
    self.working = false;
    self.reported_working = false;
    if self.utterance.admitted() {
      self.close_utterance();
    } else if self.utterance.pending() {
      self.forget_speech("the connection ended");
    }
    let mut dropped = 0;
    for event in std::mem::take(&mut self.held_calls) {
      if let ProviderEvent::FunctionCall { call_id, .. } = event {
        self.sequencer.forget_call(&call_id);
        dropped += 1;
      }
    }
    if dropped > 0 {
      tracing::info!(
        provider = "openai",
        decision = "drop",
        reason = "the connection ended before the words said over these calls were settled",
        calls = dropped,
        "voice recovery"
      );
    }
    self.void_recovery("the connection ended");
    self.stretch = None;
    self.asked.clear();
    self.answer.clear();
    self.answered = false;
    self.handed_over = false;
    self.replied_at = None;
    self.reviewed_at = None;
    self.work_started = None;
  }
}
