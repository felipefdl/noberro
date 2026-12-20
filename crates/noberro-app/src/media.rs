//! Pausing other apps' media while a conversation is open (`[app] pause_media`), and resuming it after.
//!
//! The app follows the session's phase as [`crate::state::AppState`] sees it: leaving rest (Idle, Watching, an
//! error) opens a conversation, whoever opened it (the person, or the session itself to announce an agent or give
//! the brief); returning to rest ends it. Opening pauses only when another process plays audio, and only what the
//! play/pause media key stops; ending resumes only what the app paused, and only when nothing has started playing
//! since.
//!
//! The media key is a toggle sent to the system's Now Playing app, so every press is checked against what plays
//! before and after it: a press that started playback is undone at once, and the resume press is skipped when the
//! person played something in the meantime.

use std::collections::BTreeSet;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::platform;

/// How long players get to start or stop their audio after the key, before the outputs are read again.
const SETTLE: Duration = Duration::from_millis(700);

/// What the app pauses media through: the system, or a fake in tests.
pub trait MediaControl {
  /// The processes other than Noberro sending audio to an output now; `None` when the system cannot say.
  fn playing(&self) -> Option<BTreeSet<i32>>;
  /// Presses the play/pause media key; `false` when it could not be sent.
  fn play_pause(&self) -> bool;
  /// Waits for players to react to a press.
  fn settle(&self);
}

/// The system's audio outputs and media key ([`platform::other_audio_output`], [`platform::press_play_pause`]).
pub struct SystemMedia;

impl MediaControl for SystemMedia {
  fn playing(&self) -> Option<BTreeSet<i32>> {
    platform::other_audio_output().map(BTreeSet::from_iter)
  }

  fn play_pause(&self) -> bool {
    platform::press_play_pause()
  }

  fn settle(&self) {
    std::thread::sleep(SETTLE);
  }
}

/// What a phase change asks of media.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
  Pause,
  Resume,
}

/// A conversation opening (`was_active` false, `active` true) pauses when `enabled`; one ending resumes what the app
/// paused, also when the setting was turned off meanwhile.
pub const fn step(was_active: bool, active: bool, enabled: bool) -> Option<Step> {
  match (was_active, active) {
    (false, true) if enabled => Some(Step::Pause),
    (true, false) => Some(Step::Resume),
    _ => None,
  }
}

/// Pauses and resumes media through `C`, remembering what it paused.
pub struct MediaPause<C> {
  control: C,
  /// What still played right after the app paused media; `None` while the app has paused nothing.
  paused: Option<BTreeSet<i32>>,
}

impl<C: MediaControl> MediaPause<C> {
  pub const fn new(control: C) -> Self {
    Self { control, paused: None }
  }

  pub fn run(&mut self, step: Step) {
    match step {
      Step::Pause => self.pause(),
      Step::Resume => self.resume(),
    }
  }

  fn pause(&mut self) {
    if self.paused.is_some() {
      return;
    }
    let Some(before) = self.control.playing() else {
      tracing::debug!("media left alone: the system does not say what plays");
      return;
    };
    if before.is_empty() {
      return;
    }
    if !self.control.play_pause() {
      tracing::info!("could not pause media: Noberro needs the Accessibility permission to press the media key");
      return;
    }
    self.control.settle();
    let after = self.control.playing().unwrap_or_default();
    if !after.is_subset(&before) {
      // The audio was not media the key controls, and the key started the Now Playing app instead.
      tracing::info!("the media key started playback instead of pausing it; undone");
      self.control.play_pause();
      return;
    }
    tracing::debug!(?before, ?after, "paused media");
    self.paused = Some(after);
  }

  fn resume(&mut self) {
    let Some(held) = self.paused.take() else {
      return;
    };
    let Some(now) = self.control.playing() else {
      return;
    };
    if !now.is_subset(&held) {
      tracing::debug!(?now, ?held, "media played again during the conversation; left as it is");
      return;
    }
    if self.control.play_pause() {
      tracing::debug!("resumed media");
    } else {
      tracing::info!("could not resume media: Noberro needs the Accessibility permission to press the media key");
    }
  }
}

/// Runs [`MediaPause`] on a thread of its own, steps in order, since each press waits for players to react.
pub struct Media {
  steps: Option<mpsc::Sender<Step>>,
  thread: Option<JoinHandle<()>>,
}

impl Media {
  pub fn start(control: impl MediaControl + Send + 'static) -> Self {
    let (steps, receiver) = mpsc::channel();
    let thread = std::thread::Builder::new()
      .name("media".to_owned())
      .spawn(move || {
        let mut media = MediaPause::new(control);
        for step in receiver {
          media.run(step);
        }
      })
      .inspect_err(|error| tracing::warn!(%error, "could not start the media thread"))
      .ok();
    Self {
      steps: thread.is_some().then_some(steps),
      thread,
    }
  }

  /// Media that is never touched: no thread, no system calls. A debug build's panel demo runs with it, so its
  /// made-up phases never press the media key.
  #[cfg(any(debug_assertions, test))]
  pub const fn off() -> Self {
    Self {
      steps: None,
      thread: None,
    }
  }

  /// Follows a phase change from `was_active` to `active`, with `[app] pause_media` as `enabled`.
  pub fn follow(&self, was_active: bool, active: bool, enabled: bool) {
    if let (Some(step), Some(steps)) = (step(was_active, active, enabled), &self.steps) {
      let _ = steps.send(step);
    }
  }

  /// Resumes what the app paused and stops the thread; join the handle to wait until it has.
  pub fn finish(&mut self) -> Option<JoinHandle<()>> {
    if let Some(steps) = self.steps.take() {
      let _ = steps.send(Step::Resume);
    }
    self.thread.take()
  }
}

#[cfg(test)]
mod tests {
  use std::cell::RefCell;

  use noberro_session::Phase;

  use super::*;

  const PLAYER: i32 = 501;
  const OTHER_PLAYER: i32 = 502;
  const CALL: i32 = 503;

  /// A made-up desktop: the Now Playing app the media key toggles, and other processes sending audio.
  struct Desk {
    player_on: bool,
    others: BTreeSet<i32>,
    permitted: bool,
    presses: usize,
  }

  struct FakeMedia(RefCell<Desk>);

  impl FakeMedia {
    fn new(player_on: bool, others: &[i32]) -> Self {
      Self(RefCell::new(Desk {
        player_on,
        others: others.iter().copied().collect(),
        permitted: true,
        presses: 0,
      }))
    }
  }

  impl MediaControl for &FakeMedia {
    fn playing(&self) -> Option<BTreeSet<i32>> {
      let desk = self.0.borrow();
      let mut playing = desk.others.clone();
      if desk.player_on {
        playing.insert(PLAYER);
      }
      Some(playing)
    }

    fn play_pause(&self) -> bool {
      let mut desk = self.0.borrow_mut();
      if desk.permitted {
        desk.presses += 1;
        desk.player_on = !desk.player_on;
      }
      desk.permitted
    }

    fn settle(&self) {}
  }

  /// Plays `phases` from rest through `MediaPause`, as the app does.
  fn converse(desk: &FakeMedia, enabled: bool, phases: &[Phase]) {
    let mut media = MediaPause::new(desk);
    let mut was = false;
    for phase in phases {
      if let Some(step) = step(was, phase.is_active(), enabled) {
        media.run(step);
      }
      was = phase.is_active();
    }
  }

  #[test]
  fn opening_pauses_playing_media_and_ending_resumes_it() {
    let desk = FakeMedia::new(true, &[]);
    let mut media = MediaPause::new(&desk);
    media.run(Step::Pause);
    assert!(!desk.0.borrow().player_on, "the conversation opening paused the music");
    media.run(Step::Resume);
    let desk = desk.0.borrow();
    assert!(desk.player_on, "the conversation ending resumed it");
    assert_eq!(desk.presses, 2);
  }

  #[test]
  fn nothing_playing_means_no_key_and_nothing_to_resume() {
    let desk = FakeMedia::new(false, &[]);
    let mut media = MediaPause::new(&desk);
    media.run(Step::Pause);
    media.run(Step::Resume);
    let desk = desk.0.borrow();
    assert_eq!(desk.presses, 0, "a paused player is never started");
    assert!(!desk.player_on);
  }

  #[test]
  fn ending_without_a_pause_resumes_nothing() {
    let desk = FakeMedia::new(false, &[]);
    MediaPause::new(&desk).run(Step::Resume);
    assert_eq!(desk.0.borrow().presses, 0);
  }

  #[test]
  fn a_key_that_started_playback_is_undone_and_never_resumed() {
    // A call sends audio the key does not control; the key would start the paused Now Playing app.
    let desk = FakeMedia::new(false, &[CALL]);
    let mut media = MediaPause::new(&desk);
    media.run(Step::Pause);
    assert!(
      !desk.0.borrow().player_on,
      "the started player was paused again at once"
    );
    media.run(Step::Resume);
    let desk = desk.0.borrow();
    assert!(!desk.player_on, "what the app did not pause stays paused");
    assert_eq!(desk.presses, 2, "the press and its undo; none on resume");
  }

  #[test]
  fn media_the_person_played_meanwhile_is_left_alone() {
    let desk = FakeMedia::new(true, &[]);
    let mut media = MediaPause::new(&desk);
    media.run(Step::Pause);
    desk.0.borrow_mut().player_on = true;
    media.run(Step::Resume);
    assert!(desk.0.borrow().player_on, "the resume press would have paused it");

    let desk = FakeMedia::new(true, &[]);
    let mut media = MediaPause::new(&desk);
    media.run(Step::Pause);
    desk.0.borrow_mut().others.insert(OTHER_PLAYER);
    media.run(Step::Resume);
    let desk = desk.0.borrow();
    assert!(
      !desk.player_on,
      "with something else started, the paused player stays paused"
    );
    assert_eq!(desk.presses, 1);
  }

  #[test]
  fn without_permission_nothing_is_paused_or_resumed() {
    let desk = FakeMedia::new(true, &[]);
    desk.0.borrow_mut().permitted = false;
    let mut media = MediaPause::new(&desk);
    media.run(Step::Pause);
    desk.0.borrow_mut().permitted = true;
    media.run(Step::Resume);
    let desk = desk.0.borrow();
    assert!(desk.player_on);
    assert_eq!(desk.presses, 0, "nothing was paused, so nothing is resumed");
  }

  #[test]
  fn a_conversation_the_person_opens_pauses_and_resumes_when_it_returns_to_rest() {
    let desk = FakeMedia::new(true, &[]);
    converse(
      &desk,
      true,
      &[Phase::Connecting, Phase::Listening, Phase::Thinking, Phase::Speaking],
    );
    assert!(!desk.0.borrow().player_on, "paused for the whole conversation");
    assert_eq!(desk.0.borrow().presses, 1, "phases inside a conversation press nothing");

    let desk = FakeMedia::new(true, &[]);
    converse(&desk, true, &[Phase::Connecting, Phase::Listening, Phase::Idle]);
    assert!(desk.0.borrow().player_on);
    assert_eq!(desk.0.borrow().presses, 2);
  }

  #[test]
  fn an_announcement_the_app_opens_from_watch_pauses_the_same_way() {
    let desk = FakeMedia::new(true, &[]);
    converse(
      &desk,
      true,
      &[Phase::Watching, Phase::Connecting, Phase::Speaking, Phase::Watching],
    );
    let desk = desk.0.borrow();
    assert!(desk.player_on, "resumed once the announcement ended and Watch was back");
    assert_eq!(desk.presses, 2);
  }

  #[test]
  fn with_the_setting_off_nothing_is_touched() {
    let desk = FakeMedia::new(true, &[]);
    converse(
      &desk,
      false,
      &[Phase::Connecting, Phase::Speaking, Phase::Error("lost".to_owned())],
    );
    let desk = desk.0.borrow();
    assert!(desk.player_on);
    assert_eq!(desk.presses, 0);
  }

  /// Counts what reaches it, from the media thread.
  #[derive(Clone, Default)]
  struct Counter(std::sync::Arc<std::sync::Mutex<(usize, usize)>>);

  impl MediaControl for Counter {
    fn playing(&self) -> Option<BTreeSet<i32>> {
      let mut seen = self.0.lock().unwrap();
      seen.0 += 1;
      // Playing until the first press, then paused.
      Some(if seen.1 == 0 {
        BTreeSet::from([PLAYER])
      } else {
        BTreeSet::new()
      })
    }

    fn play_pause(&self) -> bool {
      self.0.lock().unwrap().1 += 1;
      true
    }

    fn settle(&self) {}
  }

  #[test]
  fn the_media_thread_pauses_and_resumes_and_media_off_has_none() {
    let counter = Counter::default();
    let mut media = Media::start(counter.clone());
    media.follow(false, true, true);
    media.follow(true, false, true);
    media.finish().unwrap().join().unwrap();
    assert_eq!(counter.0.lock().unwrap().1, 2, "the pause, then the resume");

    let mut off = Media::off();
    off.follow(false, true, true);
    off.follow(true, false, true);
    assert!(off.finish().is_none(), "no thread, so nothing can reach the media key");
  }

  #[test]
  fn turning_the_setting_off_mid_conversation_still_resumes_what_was_paused() {
    assert_eq!(step(false, true, false), None);
    assert_eq!(step(true, false, false), Some(Step::Resume));
    assert_eq!(step(true, true, true), None);
    assert_eq!(step(false, false, true), None);
  }
}
