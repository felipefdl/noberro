//! A route: one set of running device streams for an engine, and what it hands the capture thread.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use rtrb::Consumer;

/// Seconds of audio the capture and reference rings hold between a device callback and the capture thread.
pub const RING_SECONDS: usize = 1;

/// Which devices a route runs on: input and output identities, compared to notice device changes.
pub type DeviceKey = (String, String);

/// Shared between a route's callbacks and the threads that watch it.
#[derive(Debug, Default)]
pub struct RouteTiming {
  /// Device input latency (capture to callback), in microseconds.
  pub input_latency_us: AtomicU32,
  /// Device output latency (callback to the speaker), in microseconds.
  pub output_latency_us: AtomicU32,
  /// Input callbacks so far; the watchdog's heartbeat.
  pub capture_beats: AtomicU64,
  /// Set by a stream's error callback when the route must be rebuilt.
  pub broken: AtomicBool,
}

impl RouteTiming {
  /// Records a latency in a callback; real-time safe.
  pub fn store_latency(slot: &AtomicU32, latency: Duration) {
    slot.store(
      u32::try_from(latency.as_micros()).unwrap_or(u32::MAX),
      Ordering::Relaxed,
    );
  }

  /// Input plus output device latency, in seconds.
  pub fn device_latency(&self) -> f64 {
    let micros = u64::from(self.input_latency_us.load(Ordering::Relaxed))
      + u64::from(self.output_latency_us.load(Ordering::Relaxed));
    crate::convert::count_f64(micros) / 1e6
  }
}

/// The played signal at the output device's rate, for the echo canceller.
pub struct Reference {
  /// Mono samples as the output callback wrote them.
  pub consumer: Consumer<f32>,
  /// The output device's rate, in Hz.
  pub rate: u32,
}

/// What the capture thread reads from a route.
pub struct CaptureRoute {
  /// Mono microphone samples.
  pub capture: Consumer<f32>,
  /// Their rate, in Hz.
  pub capture_rate: u32,
  /// The played signal, when the engine cancels echo itself.
  pub reference: Option<Reference>,
  /// Latencies and heartbeat.
  pub timing: Arc<RouteTiming>,
}

/// A running route. Dropping `streams` stops the devices.
pub struct Built {
  /// The device streams; their type depends on the engine, and some are not `Send`, so routes stay on the thread
  /// that built them.
  pub streams: Box<dyn Any>,
  /// Handed to the capture thread.
  pub capture: CaptureRoute,
  /// The devices in use.
  pub key: DeviceKey,
  /// Device names for logs.
  pub description: String,
}
