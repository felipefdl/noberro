//! [`AudioIo`]: the running audio, its threads, and the supervisor that keeps a route up through device changes.
//!
//! Three kinds of thread run:
//!
//! - the device callbacks (real-time): copy microphone samples into a ring, fill the output from the jitter buffer;
//! - the capture thread: echo cancellation (WebRTC engine), resampling to 24 kHz, metering, 20 ms chunks;
//! - the supervisor: owns the device streams, rebuilds them when the configured or default device changes, a device
//!   disappears or appears, or the callbacks stall (sleep and wake), and tops up the playback ring.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tokio::sync::mpsc as tokio_mpsc;

use crate::dsp::CaptureThread;
use crate::jitter::{JitterBuffer, JitterStats};
use crate::level::AtomicF32;
use crate::playout::{FlushControl, PlayQueue, RING_SECONDS};
use crate::route::{Built, CaptureRoute, DeviceKey};
use crate::{AudioConfig, AudioError, Engine, Levels, Pcm, SAMPLE_RATE};

/// Microphone chunks buffered for a slow reader before new ones are dropped: 1.6 s.
const CHANNEL_CHUNKS: usize = 80;
/// How often the supervisor wakes.
const TICK: Duration = Duration::from_millis(20);
/// How often it compares the devices in use with the devices wanted.
const DEVICE_POLL: Duration = Duration::from_millis(500);
/// Callback silence that means the route died (sleep, a vanished device).
const STALL: Duration = Duration::from_secs(2);
/// Wait between failed rebuilds.
const RETRY: Duration = Duration::from_secs(1);

/// Counters for diagnostics and the probe.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioStats {
  /// Times playback ran dry in the middle of audio.
  pub underruns: u64,
  /// Silent 10 ms blocks dropped from playback to keep its delay down.
  pub trims: u64,
  /// The playback prebuffer, in ms.
  pub playout_delay_ms: f32,
  /// Microphone chunks dropped because the reader fell behind.
  pub dropped_chunks: u64,
  /// Routes built after the first one (device changes, recoveries).
  pub reroutes: u64,
  /// Input device latency (sound at the microphone to the input callback), in ms, as the device reports it; 0 when
  /// the engine does not expose it (system voice processing).
  pub input_latency_ms: f32,
  /// Output device latency (output callback to sound at the speaker), in ms; 0 when not exposed.
  pub output_latency_ms: f32,
  /// The WebRTC echo canceller's echo return loss enhancement, in dB.
  pub erle_db: Option<f32>,
  /// The WebRTC echo canceller's echo path delay estimate, in ms.
  pub echo_delay_ms: Option<i32>,
}

/// Counters the threads update.
#[derive(Debug, Default)]
pub struct StatsCounters {
  underruns: AtomicU64,
  trims: AtomicU64,
  target: AtomicU64,
  pub dropped_chunks: AtomicU64,
  reroutes: AtomicU64,
  pub input_latency_us: AtomicU32,
  pub output_latency_us: AtomicU32,
  pub erle_db: AtomicF32,
  pub erle_known: AtomicBool,
  pub echo_delay_ms: AtomicU32,
  pub echo_delay_known: AtomicBool,
}

impl StatsCounters {
  /// Records the jitter buffer's counters; real-time safe.
  pub fn record_jitter(&self, stats: JitterStats) {
    self.underruns.store(stats.underruns, Ordering::Relaxed);
    self.trims.store(stats.trims, Ordering::Relaxed);
    self
      .target
      .store(crate::convert::widen(stats.target), Ordering::Relaxed);
  }
}

/// State shared by every thread of one [`AudioIo`].
#[derive(Debug, Default)]
pub struct Shared {
  /// Set when the threads must exit.
  pub stop: AtomicBool,
  /// The microphone yields nothing while set.
  pub muted: AtomicBool,
  /// Meter levels.
  pub input_level: AtomicF32,
  /// The microphone level before the speech gate.
  pub input_ungated_level: AtomicF32,
  /// Meter levels.
  pub output_level: AtomicF32,
  /// Playback flush requests.
  pub flush: FlushControl,
  /// The stream position the output device has reached ([`AudioIo::playback`]).
  pub played: AtomicU64,
  /// Samples playback keeps queued ahead of a start ([`AudioIo::set_playout_lead`]).
  pub playout_lead: AtomicUsize,
  /// Counters.
  pub stats: StatsCounters,
}

/// Running audio: microphone capture and playback on one engine. Dropping it stops the audio.
pub struct AudioIo {
  shared: Arc<Shared>,
  queue: Arc<Mutex<PlayQueue>>,
  engine: Engine,
  threads: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for AudioIo {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("AudioIo")
      .field("engine", &self.engine)
      .finish_non_exhaustive()
  }
}

impl AudioIo {
  /// Opens the devices and starts the engine. Returns the handle and the processed microphone as 20 ms chunks of
  /// 24 kHz PCM. On macOS this asks for microphone access first when the user has not decided yet, and blocks until
  /// they answer.
  pub fn start(config: AudioConfig) -> Result<(Self, tokio_mpsc::Receiver<Pcm>), AudioError> {
    let engine = config.engine.resolve();
    if engine == Engine::SystemVoiceProcessing && !cfg!(target_os = "macos") {
      return Err(AudioError::Unsupported(
        "System voice processing is only available on macOS.".to_owned(),
      ));
    }
    #[cfg(target_os = "macos")]
    crate::macos::permission::ensure_microphone_access()?;

    let shared = Arc::new(Shared::default());
    let (producer, consumer) = rtrb::RingBuffer::new(usize::try_from(SAMPLE_RATE).unwrap_or(24_000) * RING_SECONDS);
    let queue = Arc::new(Mutex::new(PlayQueue::new(producer)));
    let jitter = Arc::new(Mutex::new(JitterBuffer::new(consumer)));
    let (pcm_tx, pcm_rx) = tokio_mpsc::channel(CHANNEL_CHUNKS);
    let (route_tx, route_rx) = mpsc::channel();

    let capture = CaptureThread::new(engine, &config, Arc::clone(&shared), pcm_tx, route_rx)?;
    let capture = thread::Builder::new()
      .name("noberro-capture".to_owned())
      .spawn(move || capture.run())
      .map_err(|e| AudioError::Device(format!("starting the capture thread: {e}")))?;

    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let supervisor = Supervisor {
      engine,
      config,
      shared: Arc::clone(&shared),
      queue: Arc::clone(&queue),
      jitter,
      route_tx,
    };
    let supervisor = thread::Builder::new()
      .name("noberro-audio".to_owned())
      .spawn(move || supervisor.run(&ready_tx))
      .map_err(|e| AudioError::Device(format!("starting the audio thread: {e}")))?;

    let io = Self {
      shared,
      queue,
      engine,
      threads: vec![supervisor, capture],
    };
    match ready_rx.recv() {
      Ok(Ok(())) => Ok((io, pcm_rx)),
      Ok(Err(e)) => Err(e),
      Err(_) => Err(AudioError::Device("the audio thread exited while starting".to_owned())),
    }
  }

  /// Queues assistant audio (24 kHz PCM, any chunk size) behind what is already queued.
  #[expect(clippy::needless_pass_by_value, reason = "the contract hands the buffer over")]
  pub fn play(&self, pcm: Pcm) {
    self.queue.lock().unwrap_or_else(PoisonError::into_inner).push(&pcm);
  }

  /// Makes each start of playback wait until `lead` of audio is queued, for a provider that sends audio as it is
  /// generated, in real time: when its generation stalls, what is queued is all there is to play. Zero (the
  /// default) suits a provider that sends a reply faster than it plays.
  pub fn set_playout_lead(&self, lead: std::time::Duration) {
    let samples = usize::try_from(lead.as_millis())
      .unwrap_or(usize::MAX)
      .saturating_mul(24);
    self.shared.playout_lead.store(samples, Ordering::Relaxed);
  }

  /// Stops playback: what is playing fades out over 5 ms and everything queued is dropped. Audio queued after this
  /// call plays normally.
  pub fn flush(&self) {
    self
      .queue
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .flush(&self.shared.flush);
  }

  /// Where playback is, in samples at [`crate::SAMPLE_RATE`] counted from the start of the stream: how far the queue
  /// reaches and how far the output device has taken audio from it. Flushed audio counts as passed, so after a
  /// flush both meet where the next queued audio starts.
  pub fn playback(&self) -> crate::Playback {
    let queued = self.queue.lock().unwrap_or_else(PoisonError::into_inner).position();
    crate::Playback {
      queued,
      played: self.shared.played.load(Ordering::Relaxed),
    }
  }

  /// Mutes or unmutes the microphone; while muted no chunks are produced.
  pub fn set_muted(&self, muted: bool) {
    self.shared.muted.store(muted, Ordering::Relaxed);
  }

  /// Current input and output levels; cheap enough to poll every frame.
  pub fn levels(&self) -> Levels {
    Levels {
      input: self.shared.input_level.load(),
      output: self.shared.output_level.load(),
      input_ungated: self.shared.input_ungated_level.load(),
    }
  }

  /// The engine running.
  pub const fn engine(&self) -> Engine {
    self.engine
  }

  /// Diagnostic counters.
  pub fn stats(&self) -> AudioStats {
    let stats = &self.shared.stats;
    let ms = |samples: u64| crate::convert::count_f64(samples) * 1_000.0 / f64::from(SAMPLE_RATE);
    AudioStats {
      underruns: stats.underruns.load(Ordering::Relaxed),
      trims: stats.trims.load(Ordering::Relaxed),
      playout_delay_ms: narrow(ms(stats.target.load(Ordering::Relaxed))),
      dropped_chunks: stats.dropped_chunks.load(Ordering::Relaxed),
      reroutes: stats.reroutes.load(Ordering::Relaxed),
      input_latency_ms: narrow(f64::from(stats.input_latency_us.load(Ordering::Relaxed)) / 1_000.0),
      output_latency_ms: narrow(f64::from(stats.output_latency_us.load(Ordering::Relaxed)) / 1_000.0),
      erle_db: stats.erle_known.load(Ordering::Relaxed).then(|| stats.erle_db.load()),
      echo_delay_ms: stats
        .echo_delay_known
        .load(Ordering::Relaxed)
        .then(|| i32::try_from(stats.echo_delay_ms.load(Ordering::Relaxed)).unwrap_or(i32::MAX)),
    }
  }
}

#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "display values well inside f32 range"
)]
const fn narrow(x: f64) -> f32 {
  x as f32
}

impl Drop for AudioIo {
  fn drop(&mut self) {
    self.shared.stop.store(true, Ordering::Relaxed);
    for thread in self.threads.drain(..) {
      let _ = thread.join();
    }
  }
}

/// Owns the device streams and keeps them running.
struct Supervisor {
  engine: Engine,
  config: AudioConfig,
  shared: Arc<Shared>,
  queue: Arc<Mutex<PlayQueue>>,
  jitter: Arc<Mutex<JitterBuffer>>,
  route_tx: Sender<CaptureRoute>,
}

/// The route in use and what the watchdog knows about it.
struct Running {
  /// Held for their side effect: dropping them stops the devices.
  _streams: Box<dyn std::any::Any>,
  key: DeviceKey,
  timing: Arc<crate::route::RouteTiming>,
  beats: u64,
  last_beat: Instant,
}

impl Supervisor {
  fn run(self, ready: &SyncSender<Result<(), AudioError>>) {
    let mut route = match self.build() {
      Ok(built) => {
        let _ = ready.send(Ok(()));
        Some(self.install(built))
      }
      Err(e) => {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = ready.send(Err(e));
        return;
      }
    };
    let mut next_poll = Instant::now() + DEVICE_POLL;
    let mut retry_at = Instant::now();
    while !self.shared.stop.load(Ordering::Relaxed) {
      thread::sleep(TICK);
      self
        .queue
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .drain_overflow();
      let now = Instant::now();
      let poll = now >= next_poll;
      if poll {
        next_poll = now + DEVICE_POLL;
      }
      let reason = route
        .as_mut()
        .map_or(Some("no route"), |running| self.rebuild_reason(running, now, poll));
      let Some(reason) = reason else { continue };
      if now < retry_at {
        continue;
      }
      tracing::info!(reason, engine = self.engine.label(), "rebuilding the audio route");
      // Stop the old streams before opening new ones: the jitter buffer moves to the new output callback.
      route = None;
      match self.build() {
        Ok(built) => {
          route = Some(self.install(built));
          self.shared.stats.reroutes.fetch_add(1, Ordering::Relaxed);
        }
        Err(e) => {
          tracing::warn!(error = %e, "audio route failed; retrying");
          retry_at = now + RETRY;
        }
      }
    }
  }

  fn rebuild_reason(&self, route: &mut Running, now: Instant, poll: bool) -> Option<&'static str> {
    if route.timing.broken.swap(false, Ordering::Relaxed) {
      return Some("a stream reported an error");
    }
    let beats = route.timing.capture_beats.load(Ordering::Relaxed);
    if beats != route.beats {
      route.beats = beats;
      route.last_beat = now;
    } else if now.duration_since(route.last_beat) > STALL {
      return Some("the input stopped delivering audio");
    }
    let stats = &self.shared.stats;
    stats
      .input_latency_us
      .store(route.timing.input_latency_us.load(Ordering::Relaxed), Ordering::Relaxed);
    stats.output_latency_us.store(
      route.timing.output_latency_us.load(Ordering::Relaxed),
      Ordering::Relaxed,
    );
    if poll && self.desired_key().is_some_and(|wanted| wanted != route.key) {
      return Some("the devices changed");
    }
    None
  }

  fn desired_key(&self) -> Option<DeviceKey> {
    match self.engine {
      #[cfg(target_os = "macos")]
      Engine::SystemVoiceProcessing => crate::macos::vpio::desired_key(&self.config),
      _ => crate::cpal_backend::desired_key(&self.config),
    }
  }

  fn build(&self) -> Result<Built, AudioError> {
    match self.engine {
      #[cfg(target_os = "macos")]
      Engine::SystemVoiceProcessing => crate::macos::vpio::build(&self.config, &self.shared, &self.jitter),
      _ => crate::cpal_backend::build(&self.config, &self.shared, &self.jitter),
    }
  }

  fn install(&self, built: Built) -> Running {
    tracing::info!(
      devices = built.description,
      engine = self.engine.label(),
      "audio route running"
    );
    let timing = Arc::clone(&built.capture.timing);
    let _ = self.route_tx.send(built.capture);
    Running {
      _streams: built.streams,
      key: built.key,
      timing,
      beats: 0,
      last_beat: Instant::now(),
    }
  }
}

/// The receiving end of route handoffs, for the capture thread.
pub type RouteReceiver = Receiver<CaptureRoute>;
