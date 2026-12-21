//! The audio the session opens: the computer's own, or a paired device's while one holds the conversation.
//!
//! [`AudioSwitch::opener`] is the [`AudioOpener`] the app and the CLI give the session. With no device attached it
//! opens the local audio as the session always has. When a device attaches, an open local device is closed (the
//! computer's microphone is released) by ending its microphone, which makes the session open audio again, now the
//! device's; when the device detaches for good its microphone ends the same way and audio is local again.
//!
//! The remote device plays by sending audio frames, knows playback positions from the device's `played` reports
//! (flushed and discarded audio counts as played), meters the audio passing through, holds back the start of a
//! stretch of speech for the playout lead (the device keeps only a small fixed cushion), and passes the microphone
//! through the audio crate's speech gate in 20 ms chunks.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use bytes::Bytes;
use noberro_session::audio::{
  AudioConfig, AudioDevice, AudioOpener, CHUNK_SAMPLES, Levels, MicrophoneFilter, Pcm, Playback, SAMPLE_RATE, pcm_level,
};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::codec::Downlink;
use crate::frame::{self, ServerMessage};

/// Microphone chunks waiting for the session, at most: 1.3 s.
const MIC_QUEUE: usize = 64;
/// How long the partial last packet of a stretch waits for more audio before it goes out padded with silence.
const TAIL_WAIT: Duration = Duration::from_millis(60);
/// The microphone level falls to silence when no audio came for this long (a muted device sends none).
const INPUT_STALE: Duration = Duration::from_millis(200);

/// Where frames to one device's stream go.
pub type Outbox = mpsc::UnboundedSender<Bytes>;

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Switches the session's audio between the computer's and a paired device's. Cheap to clone.
#[derive(Clone)]
pub struct AudioSwitch {
  inner: Arc<SwitchInner>,
}

struct SwitchInner {
  local: AudioOpener,
  state: Mutex<SwitchState>,
}

#[derive(Default)]
struct SwitchState {
  /// The local device the session holds, if it holds one.
  local: Weak<LocalDevice>,
  remote: Option<Arc<RemoteDevice>>,
}

impl AudioSwitch {
  /// A switch over `local`, the computer's own audio (`noberro_session::audio::opener(system_audio())`).
  pub fn new(local: AudioOpener) -> Self {
    Self {
      inner: Arc::new(SwitchInner {
        local,
        state: Mutex::new(SwitchState::default()),
      }),
    }
  }

  /// The opener to give the session: the device's audio while one is attached, else the local audio.
  pub fn opener(&self) -> AudioOpener {
    let inner = self.inner.clone();
    Arc::new(move |config: AudioConfig| {
      let remote = lock(&inner.state).remote.clone();
      if let Some(remote) = remote {
        return remote.open(&config);
      }
      let (device, mic) = (inner.local)(config.clone())?;
      let (local, mic) = LocalDevice::start(device, mic);
      let mut state = lock(&inner.state);
      if let Some(remote) = state.remote.clone() {
        // A device attached while the local audio opened: it is the device's now.
        drop(state);
        local.close();
        return remote.open(&config);
      }
      state.local = Arc::downgrade(&local);
      drop(state);
      let device: Arc<dyn AudioDevice> = local;
      Ok((device, mic))
    })
  }

  /// A device holds the session's audio.
  pub fn is_remote(&self) -> bool {
    lock(&self.inner.state).remote.is_some()
  }

  /// Gives the session's audio to the paired device (the one already attached, or a new one), closing the local
  /// audio if the session holds it.
  pub fn attach(&self) -> Arc<RemoteDevice> {
    let mut state = lock(&self.inner.state);
    if let Some(remote) = &state.remote {
      return remote.clone();
    }
    if let Some(local) = state.local.upgrade() {
      tracing::info!("a paired device takes the audio: the computer's microphone and speakers close");
      local.close();
    }
    let remote = RemoteDevice::new();
    state.remote = Some(remote.clone());
    remote
  }

  /// The attached device, if any.
  pub fn remote(&self) -> Option<Arc<RemoteDevice>> {
    lock(&self.inner.state).remote.clone()
  }

  /// Gives the audio back to the computer: the device's microphone ends, so a session holding it opens audio again.
  pub fn detach(&self) {
    let remote = lock(&self.inner.state).remote.take();
    if let Some(remote) = remote {
      tracing::info!("the paired device gave the audio back");
      remote.close();
    }
  }
}

/// The computer's audio as the switch hands it out, so the switch can close it under the session.
struct LocalDevice {
  device: Mutex<Option<Arc<dyn AudioDevice>>>,
  forward: AbortHandle,
}

impl LocalDevice {
  /// Wraps `device`, forwarding its microphone to the returned receiver until closed.
  fn start(device: Arc<dyn AudioDevice>, mut mic: mpsc::Receiver<Pcm>) -> (Arc<Self>, mpsc::Receiver<Pcm>) {
    let (sender, receiver) = mpsc::channel(MIC_QUEUE);
    let forward = tokio::spawn(async move {
      while let Some(chunk) = mic.recv().await {
        if sender.send(chunk).await.is_err() {
          return;
        }
      }
    });
    let local = Arc::new(Self {
      device: Mutex::new(Some(device)),
      forward: forward.abort_handle(),
    });
    (local, receiver)
  }

  /// Drops the device (closing it) and ends the microphone the session reads.
  fn close(&self) {
    self.forward.abort();
    lock(&self.device).take();
  }

  fn device(&self) -> Option<Arc<dyn AudioDevice>> {
    lock(&self.device).clone()
  }
}

impl AudioDevice for LocalDevice {
  fn play(&self, pcm: Pcm) {
    if let Some(device) = self.device() {
      device.play(pcm);
    }
  }

  fn flush(&self) {
    if let Some(device) = self.device() {
      device.flush();
    }
  }

  fn set_muted(&self, muted: bool) {
    if let Some(device) = self.device() {
      device.set_muted(muted);
    }
  }

  fn levels(&self) -> Levels {
    self.device().map_or_default(|device| device.levels())
  }

  fn playback(&self) -> Option<Playback> {
    self.device()?.playback()
  }

  fn set_playout_lead(&self, lead: Duration) {
    if let Some(device) = self.device() {
      device.set_playout_lead(lead);
    }
  }
}

/// A paired device as the session's audio device. Positions are in samples of everything the session played into
/// it; a stream's `played` reports count its wire samples from where that stream started, which the stream's
/// [`Downlink`] turns back into the session's (a stretch's padding never counts).
pub struct RemoteDevice {
  me: Weak<Self>,
  state: Mutex<RemoteState>,
}

#[derive(Default)]
struct RemoteState {
  /// The stream audio goes to, with its encoder.
  link: Option<Downlink>,
  /// Pads and sends the tail of a stretch when no more audio follows promptly.
  tail_timer: Option<AbortHandle>,
  /// Where microphone chunks go: the session's receiver of the latest open.
  mic: Option<mpsc::Sender<Pcm>>,
  filter: Option<MicrophoneFilter>,
  /// The microphone's state as the session set it; unknown until it opens the device.
  muted: Option<bool>,
  lead: Duration,
  /// Everything the session played.
  queued: u64,
  /// Played at least this far: flushed, or discarded with no stream to send it to.
  floor: u64,
  /// Where the bound stream started.
  base: u64,
  /// The start of a stretch held back for the playout lead.
  held: Vec<i16>,
  hold_timer: Option<AbortHandle>,
  /// Pieces sent and not yet played: where each ends and its level.
  pieces: VecDeque<(u64, f32)>,
  input_at: Option<Instant>,
}

impl RemoteState {
  /// Everything the session played that is not held back for the lead: on the wire, or waiting in a partial
  /// packet.
  fn sent(&self) -> u64 {
    self.queued.saturating_sub(widen(self.held.len()))
  }

  fn played(&self) -> u64 {
    let reported = self.link.as_ref().map_or(0, Downlink::played);
    self.floor.max(self.base.saturating_add(reported)).min(self.sent())
  }

  fn send(&mut self, samples: &[i16]) {
    let Some(link) = self.link.as_mut() else { return };
    let start = self.queued.saturating_sub(widen(self.held.len() + samples.len()));
    link.push(samples);
    let mut end = start;
    for piece in samples.chunks(CHUNK_SAMPLES) {
      end = end.saturating_add(widen(piece.len()));
      self.pieces.push_back((end, pcm_level(piece)));
    }
  }

  fn message(&self, message: &ServerMessage<'_>) {
    if let Some(link) = &self.link {
      let _ = link.out().send(frame::message(message));
    }
  }

  /// Ends the stretch on the wire: its last partial packet goes out padded.
  fn pad_tail(&mut self) {
    if let Some(timer) = self.tail_timer.take() {
      timer.abort();
    }
    if let Some(link) = self.link.as_mut() {
      link.pad();
    }
  }

  fn release(&mut self) {
    if let Some(timer) = self.hold_timer.take() {
      timer.abort();
    }
    let held = std::mem::take(&mut self.held);
    if !held.is_empty() {
      self.send(&held);
    }
  }

  /// Counts everything not yet played as played: the held start is dropped and nothing sent is waited for.
  fn drop_pending(&mut self) {
    for timer in [self.hold_timer.take(), self.tail_timer.take()].into_iter().flatten() {
      timer.abort();
    }
    if let Some(link) = self.link.as_mut() {
      link.discard(self.held.len());
    }
    self.held.clear();
    self.floor = self.queued;
    self.pieces.clear();
  }
}

impl RemoteDevice {
  fn new() -> Arc<Self> {
    Arc::new_cyclic(|me| Self {
      me: me.clone(),
      state: Mutex::new(RemoteState::default()),
    })
  }

  /// Opens the device for the session: a new microphone channel (ending the previous one's) and filter.
  fn open(&self, config: &AudioConfig) -> Result<(Arc<dyn AudioDevice>, mpsc::Receiver<Pcm>), String> {
    let filter = MicrophoneFilter::new(config.speech_gate).map_err(|error| error.to_string())?;
    let (sender, receiver) = mpsc::channel(MIC_QUEUE);
    let mut state = lock(&self.state);
    state.mic = Some(sender);
    state.filter = Some(filter);
    drop(state);
    let me: Arc<dyn AudioDevice> = self.me.upgrade().ok_or("the paired device is gone")?;
    Ok((me, receiver))
  }

  /// Ends the microphone the session reads: it lets go of this device.
  fn close(&self) {
    let mut state = lock(&self.state);
    state.mic = None;
    state.filter = None;
  }

  /// Sends audio and messages to stream `stream` from now on, through a new encoder; its `played` reports count
  /// from here. Tells it the microphone's state when known.
  pub fn bind(&self, stream: u64, out: Outbox) {
    let mut state = lock(&self.state);
    state.drop_pending();
    state.base = state.queued;
    state.link = match Downlink::new(stream, out) {
      Ok(link) => Some(link),
      Err(error) => {
        tracing::error!(%error, "no Opus encoder: the device gets no audio");
        None
      }
    };
    if let Some(muted) = state.muted {
      state.message(&ServerMessage::Muted { muted });
    }
  }

  /// Stops sending to stream `stream` if it is the bound one: what it had not played counts as played, and audio
  /// played meanwhile is discarded.
  pub fn unbind(&self, stream: u64) {
    let mut state = lock(&self.state);
    if state.link.as_ref().is_some_and(|link| link.stream() == stream) {
      state.drop_pending();
      state.link = None;
      state.base = state.queued;
    }
  }

  /// The bound stream's device has played (or dropped) `position` samples of it.
  pub fn played(&self, position: u64) {
    if let Some(link) = lock(&self.state).link.as_mut() {
      link.report(position);
    }
  }

  /// Everything the session played into the device has played.
  pub fn all_played(&self) -> bool {
    let state = lock(&self.state);
    state.played() >= state.queued
  }

  /// Microphone samples from the bound stream.
  pub fn microphone(&self, samples: &[i16]) {
    let mut state = lock(&self.state);
    if state.muted == Some(true) {
      return;
    }
    state.input_at = Some(Instant::now());
    let RemoteState { mic, filter, .. } = &mut *state;
    let (Some(mic), Some(filter)) = (mic.as_ref(), filter.as_mut()) else {
      return;
    };
    filter.push(samples, |chunk| {
      // A full queue means the session is behind; the oldest audio is what it would have read first, so the newest
      // chunk is the one dropped.
      let _ = mic.try_send(chunk);
    });
    drop(state);
  }

  fn hold_for_lead(&self, state: &mut RemoteState) {
    let Some(me) = self.me.upgrade() else { return };
    let lead = state.lead;
    let timer = tokio::spawn(async move {
      tokio::time::sleep(lead).await;
      let mut state = lock(&me.state);
      state.release();
      me.wait_for_tail(&mut state);
      drop(state);
    });
    state.hold_timer = Some(timer.abort_handle());
  }

  /// Pads and sends the partial packet once no more audio has come for [`TAIL_WAIT`], so the end of an answer is
  /// never held back; more audio first restarts the wait.
  fn wait_for_tail(&self, state: &mut RemoteState) {
    if let Some(timer) = state.tail_timer.take() {
      timer.abort();
    }
    let Some(stream) = state
      .link
      .as_ref()
      .filter(|link| link.pending() > 0)
      .map(Downlink::stream)
    else {
      return;
    };
    let Some(me) = self.me.upgrade() else { return };
    if tokio::runtime::Handle::try_current().is_err() {
      return;
    }
    let timer = tokio::spawn(async move {
      tokio::time::sleep(TAIL_WAIT).await;
      let mut state = lock(&me.state);
      if state.link.as_ref().is_some_and(|link| link.stream() == stream) {
        state.tail_timer = None;
        state.pad_tail();
      }
    });
    state.tail_timer = Some(timer.abort_handle());
  }
}

impl AudioDevice for RemoteDevice {
  fn play(&self, pcm: Pcm) {
    if pcm.is_empty() {
      return;
    }
    let mut state = lock(&self.state);
    let idle = state.played() >= state.queued;
    state.queued = state.queued.saturating_add(widen(pcm.len()));
    if state.link.is_none() {
      // No stream: the audio is discarded and counts as played.
      state.floor = state.queued;
      return;
    }
    let lead = samples_for(state.lead);
    if !state.held.is_empty() || (idle && lead > 0) {
      let starting = state.held.is_empty();
      state.held.extend_from_slice(&pcm);
      if state.held.len() >= lead {
        state.release();
        self.wait_for_tail(&mut state);
        drop(state);
      } else if starting && tokio::runtime::Handle::try_current().is_ok() {
        self.hold_for_lead(&mut state);
      }
      return;
    }
    state.send(&pcm);
    self.wait_for_tail(&mut state);
    drop(state);
  }

  fn flush(&self) {
    let mut state = lock(&self.state);
    state.drop_pending();
    state.message(&ServerMessage::Flush);
  }

  fn set_muted(&self, muted: bool) {
    let mut state = lock(&self.state);
    state.muted = Some(muted);
    if muted {
      if let Some(filter) = state.filter.as_mut() {
        filter.reset();
      }
      state.input_at = None;
    }
    state.message(&ServerMessage::Muted { muted });
  }

  fn levels(&self) -> Levels {
    let mut state = lock(&self.state);
    let played = state.played();
    while state.pieces.front().is_some_and(|(end, _)| *end <= played) {
      state.pieces.pop_front();
    }
    let output = state.pieces.front().map_or(0.0, |(_, level)| *level);
    let fresh = state.input_at.is_some_and(|at| at.elapsed() < INPUT_STALE);
    let (input, input_ungated) = match state.filter.as_ref() {
      Some(filter) if fresh => (filter.input_level(), filter.input_ungated_level()),
      _ => (0.0, 0.0),
    };
    drop(state);
    Levels {
      input,
      output,
      input_ungated,
    }
  }

  fn playback(&self) -> Option<Playback> {
    let state = lock(&self.state);
    Some(Playback {
      queued: state.queued,
      played: state.played(),
    })
  }

  fn set_playout_lead(&self, lead: Duration) {
    lock(&self.state).lead = lead;
  }
}

fn widen(count: usize) -> u64 {
  u64::try_from(count).unwrap_or(u64::MAX)
}

/// Samples in `duration` at the session's rate.
fn samples_for(duration: Duration) -> usize {
  let samples = duration.as_millis().saturating_mul(u128::from(SAMPLE_RATE)) / 1_000;
  usize::try_from(samples).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests;
