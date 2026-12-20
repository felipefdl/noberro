//! The capture thread: reads the microphone ring a route fills and turns it into 20 ms chunks of 24 kHz PCM.
//!
//! With the WebRTC engine it also runs the processing module: the played signal (resampled to 48 kHz through a
//! drift-steered resampler) goes in as the reverse stream as soon as each 10 ms frame of it is complete, then each
//! 10 ms microphone frame is processed and resampled to 24 kHz. With system voice processing the OS has already done
//! that work and the thread only resamples (when needed), meters, and chunks.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use rtrb::Consumer;
use tokio::sync::mpsc::Sender;
use tokio::sync::mpsc::error::TrySendError;

use crate::chunker::Chunker;
use crate::convert::{count_f64, samples_for_ms, to_i32, widen};
use crate::drift::DriftController;
use crate::gate::Gating;
use crate::highpass::HighPass;
use crate::io::{RouteReceiver, Shared};
use crate::level::LevelMeter;
use crate::processing::{APM_RATE, FRAME, Processor, plan};
use crate::resample::PushResampler;
use crate::route::{CaptureRoute, RouteTiming};
use crate::{AudioConfig, AudioError, Engine, Pcm, SAMPLE_RATE};

/// Sleep between polls of the rings when there is nothing to do.
const IDLE: Duration = Duration::from_millis(1);
/// Samples moved out of a ring per read.
const SCRATCH: usize = 4_096;
/// Frames between updates of the echo canceller statistics: 0.5 s.
const STATS_EVERY: u64 = 50;

/// Where processed 24 kHz audio goes: the speech gate, the meters, and the 20 ms chunks.
struct Sink {
  shared: Arc<Shared>,
  tx: Sender<Pcm>,
  chunker: Chunker,
  meter: LevelMeter,
  ungated_meter: LevelMeter,
  gating: Option<Gating>,
  muted: bool,
}

impl Sink {
  /// Records the speech probability of the next 10 ms of audio.
  #[cfg(feature = "neural-denoise")]
  fn speech(&mut self, probability: f32) {
    if let Some(gating) = self.gating.as_mut() {
      gating.speech(probability);
    }
  }

  fn emit(&mut self, block: &[f32]) {
    let Self {
      shared,
      tx,
      chunker,
      meter,
      ungated_meter,
      gating,
      muted,
    } = self;
    if shared.muted.load(Ordering::Relaxed) {
      if !*muted {
        *muted = true;
        chunker.clear();
        meter.reset();
        ungated_meter.reset();
        if let Some(gating) = gating.as_mut() {
          gating.reset();
        }
        shared.input_level.store(0.0);
        shared.input_ungated_level.store(0.0);
      }
      return;
    }
    *muted = false;
    shared
      .input_ungated_level
      .store(ungated_meter.update(block, SAMPLE_RATE));
    let mut send = |samples: &[f32]| {
      shared.input_level.store(meter.update(samples, SAMPLE_RATE));
      let dropped = &shared.stats.dropped_chunks;
      chunker.push(samples, |chunk| {
        if let Err(TrySendError::Full(_)) = tx.try_send(chunk) {
          dropped.fetch_add(1, Ordering::Relaxed);
        }
      });
    };
    match gating.as_mut() {
      Some(gating) => gating.push(block, send),
      None => send(block),
    }
  }
}

/// The played signal's path into the echo canceller.
struct ReferencePath {
  consumer: Consumer<f32>,
  resampler: PushResampler,
  frame: Vec<f32>,
  /// 48 kHz render samples fed to the module on this route.
  fed: u64,
  drift: DriftController,
}

/// The WebRTC engine's per-thread state.
struct WebRtc {
  processor: Processor,
  /// Rumble filter ahead of the module, with noise suppression on.
  highpass: Option<HighPass>,
  /// The neural suppressor after the module.
  #[cfg(feature = "neural-denoise")]
  neural: Option<crate::neural::NeuralDenoiser>,
  /// The same network in analysis only on the microphone ahead of the module, for the speech gate.
  #[cfg(feature = "neural-denoise")]
  detector: Option<crate::neural::NeuralDenoiser>,
  /// Gain control after the neural suppressor.
  post_gain: Option<Processor>,
  frame: Vec<f32>,
  out: Vec<f32>,
  down: PushResampler,
  /// 48 kHz capture samples processed on this route.
  processed: u64,
  frames: u64,
}

/// The route being read.
struct Active {
  capture: Consumer<f32>,
  resampler: PushResampler,
  reference: Option<ReferencePath>,
  timing: Arc<RouteTiming>,
}

/// The capture thread's state.
pub struct CaptureThread {
  engine: Engine,
  routes: RouteReceiver,
  route: Option<Active>,
  webrtc: Option<WebRtc>,
  /// Speech detection for the speech gate when the OS processes the audio.
  #[cfg(feature = "neural-denoise")]
  detector: Option<crate::neural::SpeechDetector>,
  sink: Sink,
  scratch: Vec<f32>,
  staged: Vec<f32>,
}

impl CaptureThread {
  /// The thread for `engine`, reading routes from `routes` and sending chunks to `tx`.
  pub fn new(
    engine: Engine,
    config: &AudioConfig,
    shared: Arc<Shared>,
    tx: Sender<Pcm>,
    routes: RouteReceiver,
  ) -> Result<Self, AudioError> {
    let gate = config.speech_gate && cfg!(feature = "neural-denoise");
    #[cfg(feature = "neural-denoise")]
    let detector = match engine {
      Engine::WebRtc => None,
      _ if gate => Some(crate::neural::SpeechDetector::new()?),
      _ => None,
    };
    let webrtc = match engine {
      Engine::WebRtc => Some({
        let plan = plan(config);
        WebRtc {
          processor: Processor::new(plan.module),
          highpass: config.noise_suppression.then(|| HighPass::new(APM_RATE)),
          #[cfg(feature = "neural-denoise")]
          neural: plan.neural.then(crate::neural::NeuralDenoiser::new),
          #[cfg(feature = "neural-denoise")]
          detector: gate.then(crate::neural::NeuralDenoiser::new),
          post_gain: plan.post_gain.map(Processor::new),
          frame: Vec::with_capacity(FRAME),
          out: vec![0.0; FRAME],
          down: PushResampler::new(APM_RATE, SAMPLE_RATE, FRAME, false)?,
          processed: 0,
          frames: 0,
        }
      }),
      _ => None,
    };
    Ok(Self {
      engine,
      routes,
      route: None,
      webrtc,
      #[cfg(feature = "neural-denoise")]
      detector,
      sink: Sink {
        shared,
        tx,
        chunker: Chunker::default(),
        meter: LevelMeter::default(),
        ungated_meter: LevelMeter::default(),
        gating: gate.then(Gating::default),
        muted: false,
      },
      scratch: vec![0.0; SCRATCH],
      staged: Vec::with_capacity(SCRATCH * 2),
    })
  }

  /// Runs until the shared stop flag is set.
  pub fn run(mut self) {
    while !self.sink.shared.stop.load(Ordering::Relaxed) {
      while let Ok(route) = self.routes.try_recv() {
        self.install(route);
      }
      if !self.step() {
        thread::sleep(IDLE);
      }
    }
  }

  fn install(&mut self, route: CaptureRoute) {
    let rate = if self.webrtc.is_some() { APM_RATE } else { SAMPLE_RATE };
    let built = (|| -> Result<Active, AudioError> {
      let resampler = PushResampler::new(route.capture_rate, rate, samples_for_ms(route.capture_rate, 10), false)?;
      let reference = match route.reference {
        Some(reference) if self.webrtc.is_some() => Some(ReferencePath {
          resampler: PushResampler::new(
            reference.rate,
            APM_RATE,
            samples_for_ms(reference.rate, 2).max(16),
            true,
          )?,
          consumer: reference.consumer,
          frame: Vec::with_capacity(FRAME),
          fed: 0,
          drift: DriftController::default(),
        }),
        _ => None,
      };
      Ok(Active {
        capture: route.capture,
        resampler,
        reference,
        timing: Arc::clone(&route.timing),
      })
    })();
    match built {
      Ok(active) => {
        if let Some(webrtc) = self.webrtc.as_mut() {
          webrtc.frame.clear();
          webrtc.processed = 0;
        }
        self.route = Some(active);
      }
      Err(e) => {
        tracing::warn!(error = %e, engine = self.engine.label(), "capture route unusable");
        route.timing.broken.store(true, Ordering::Relaxed);
        self.route = None;
      }
    }
  }

  /// Moves whatever the rings hold through the pipeline; false when there was nothing.
  fn step(&mut self) -> bool {
    let Some(route) = self.route.as_mut() else { return false };
    let mut worked = false;
    if let (Some(reference), Some(webrtc)) = (route.reference.as_mut(), self.webrtc.as_mut()) {
      worked |= pump_reference(reference, &mut webrtc.processor, &mut self.scratch);
    }
    let (popped, _) = route.capture.pop_partial_slice(&mut self.scratch);
    if popped.is_empty() {
      return worked;
    }
    self.staged.clear();
    let staged = &mut self.staged;
    route.resampler.push(popped, |block| staged.extend_from_slice(block));
    match self.webrtc.as_mut() {
      None => {
        #[cfg(feature = "neural-denoise")]
        if let Some(detector) = self.detector.as_mut() {
          let sink = &mut self.sink;
          detector.feed(&self.staged, |probability| sink.speech(probability));
        }
        self.sink.emit(&self.staged);
      }
      Some(webrtc) => {
        for &sample in &self.staged {
          webrtc.frame.push(sample);
          if webrtc.frame.len() == FRAME {
            process_frame(webrtc, route, &mut self.sink);
          }
        }
      }
    }
    true
  }
}

/// Feeds every complete 10 ms frame of the played signal to the module.
fn pump_reference(reference: &mut ReferencePath, processor: &mut Processor, scratch: &mut [f32]) -> bool {
  let mut worked = false;
  loop {
    let (popped, _) = reference.consumer.pop_partial_slice(scratch);
    if popped.is_empty() {
      return worked;
    }
    worked = true;
    let frame = &mut reference.frame;
    let fed = &mut reference.fed;
    reference.resampler.push(popped, |block| {
      for &sample in block {
        frame.push(sample);
        if frame.len() == FRAME {
          processor.render(frame);
          frame.clear();
          *fed += widen(FRAME);
        }
      }
    });
  }
}

/// Processes one full 10 ms microphone frame.
fn process_frame(webrtc: &mut WebRtc, route: &mut Active, sink: &mut Sink) {
  let rate = f64::from(APM_RATE);
  let render_pending = route
    .reference
    .as_ref()
    .map_or(0, |r| r.frame.len() + r.resampler.pending());
  let delay = route.timing.device_latency() + count_f64(widen(route.resampler.pending())) / rate
    - count_f64(widen(render_pending)) / rate;
  if let Some(highpass) = webrtc.highpass.as_mut() {
    highpass.process(&mut webrtc.frame);
  }
  #[cfg(feature = "neural-denoise")]
  if let Some(detector) = webrtc.detector.as_mut() {
    sink.speech(detector.analyze(&webrtc.frame));
  }
  webrtc
    .processor
    .capture(&webrtc.frame, to_i32(delay * 1_000.0), &mut webrtc.out);
  #[cfg(feature = "neural-denoise")]
  if let Some(neural) = webrtc.neural.as_mut() {
    neural.process(&mut webrtc.out);
  }
  if let Some(gain) = webrtc.post_gain.as_mut() {
    gain.capture_in_place(&mut webrtc.out);
  }
  webrtc.frame.clear();
  webrtc.processed += widen(FRAME);
  webrtc.frames += 1;

  if let Some(reference) = route.reference.as_mut() {
    let render = reference.fed + widen(reference.frame.len());
    let gap = (count_f64(render) - count_f64(webrtc.processed)) / rate;
    let ratio = reference.drift.update(gap, count_f64(widen(FRAME)) / rate);
    reference.resampler.set_relative_ratio(ratio);
  }
  if webrtc.frames.is_multiple_of(STATS_EVERY) {
    publish_stats(&webrtc.processor, sink);
  }
  webrtc.down.push(&webrtc.out, |block| sink.emit(block));
}

fn publish_stats(processor: &Processor, sink: &Sink) {
  let stats = &sink.shared.stats;
  if let Some(erle) = processor.erle_db() {
    #[expect(
      clippy::as_conversions,
      clippy::cast_possible_truncation,
      reason = "a dB value for display"
    )]
    stats.erle_db.store(erle as f32);
    stats.erle_known.store(true, Ordering::Relaxed);
  }
  if let Some(delay) = processor.delay_ms() {
    stats
      .echo_delay_ms
      .store(u32::try_from(delay).unwrap_or(0), Ordering::Relaxed);
    stats.echo_delay_known.store(true, Ordering::Relaxed);
  }
}

#[cfg(all(test, feature = "neural-denoise"))]
mod tests {
  use super::*;
  use crate::convert::count_f32;
  use crate::gate::GATE_FRAME;

  fn sink(capacity: usize) -> (Sink, tokio::sync::mpsc::Receiver<Pcm>) {
    let (tx, rx) = tokio::sync::mpsc::channel(capacity);
    let sink = Sink {
      shared: Arc::new(Shared::default()),
      tx,
      chunker: Chunker::default(),
      meter: LevelMeter::default(),
      ungated_meter: LevelMeter::default(),
      gating: Some(Gating::default()),
      muted: false,
    };
    (sink, rx)
  }

  /// Feeds `seconds` of a loud tone in 10 ms blocks, each with speech probability `speech`.
  fn feed(sink: &mut Sink, seconds: usize, speech: f32) {
    for block in 0..seconds * 100 {
      sink.speech(speech);
      let tone: Vec<f32> = (0..GATE_FRAME)
        .map(|i| 0.3 * (count_f32(block * GATE_FRAME + i) * 0.05).sin())
        .collect();
      sink.emit(&tone);
    }
  }

  #[test]
  fn sound_without_speech_sends_silence_and_meters_quiet() {
    let (mut sink, mut rx) = sink(1_000);
    feed(&mut sink, 1, 0.0);
    let mut chunks = 0;
    while let Ok(chunk) = rx.try_recv() {
      chunks += 1;
      assert!(chunk.iter().all(|&s| s == 0), "a closed gate sends digital silence");
    }
    assert!(chunks >= 45, "audio keeps flowing as silence: {chunks} chunks");
    assert!(sink.shared.input_level.load() < f32::EPSILON);
    assert!(sink.shared.input_ungated_level.load() > 0.5);
  }

  #[test]
  fn speech_passes_and_meters_as_sent() {
    let (mut sink, mut rx) = sink(1_000);
    feed(&mut sink, 1, 1.0);
    let mut loud = 0;
    while let Ok(chunk) = rx.try_recv() {
      loud += usize::from(chunk.iter().any(|&s| s.unsigned_abs() > 5_000));
    }
    assert!(loud >= 40, "{loud} chunks carried the tone");
    assert!(sink.shared.input_level.load() > 0.5);
  }
}
