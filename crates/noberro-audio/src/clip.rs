//! [`Clip`]: one finished piece of audio played on an output device alone, with no microphone and no voice
//! processing, such as a voice sample in settings.
//!
//! The clip is resampled to the device rate before its stream starts, so the device callback only copies samples.
//! The stream lives on a thread of its own (a `cpal` stream cannot move between threads on every OS), which ends
//! when the clip has played or was stopped.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait as _, StreamTrait};
use cpal::{Device, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, Stream, StreamConfig};
use tokio::sync::oneshot;

use crate::convert::{count_f32, sample_from_i16, samples_for_ms};
use crate::cpal_backend::{pick_config, stream_config};
use crate::devices::{device_name, find};
use crate::resample::PushResampler;
use crate::{AudioError, SAMPLE_RATE};

/// How often the clip's thread checks whether it is done.
const TICK: Duration = Duration::from_millis(10);
/// Fade at a stop, so cutting a clip short does not click.
const FADE_MS: u32 = 5;
/// Time past the clip's length after which its thread gives up on a device that stopped calling back.
const GRACE: Duration = Duration::from_secs(2);
/// The output's device buffer.
const BUFFER_MS: u32 = 20;
/// Input frames the resampler takes at a time.
const RESAMPLE_CHUNK: usize = 1_024;

/// A clip playing. Dropping it stops the clip with a short fade.
#[derive(Debug)]
pub struct Clip {
  stop: Arc<AtomicBool>,
}

impl Clip {
  /// Plays `pcm` (16-bit mono at [`SAMPLE_RATE`]) on `output_device` (a name or id from [`crate::devices`]; `None`
  /// is the system default). Returns once the stream runs, with a receiver that fires when the clip has played to
  /// its end or was stopped. Blocks while the device opens: call it off the UI thread.
  pub fn play(output_device: Option<&str>, pcm: &[i16]) -> Result<(Self, oneshot::Receiver<()>), AudioError> {
    let host = cpal::default_host();
    let device = find(&host, output_device, false)
      .or_else(|| host.default_output_device())
      .ok_or_else(|| AudioError::NoDevice("No speaker or headset is connected.".to_owned()))?;
    let supported = pick_config(device.default_output_config(), || {
      device.supported_output_configs().map(Iterator::collect)
    })?;
    let rate = supported.sample_rate();
    let samples = resample(pcm, rate)?;
    let length =
      Duration::from_secs_f64(crate::convert::count_f64(crate::convert::widen(samples.len())) / f64::from(rate));
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let (done_tx, done_rx) = oneshot::channel();
    let thread_stop = Arc::clone(&stop);
    thread::Builder::new()
      .name("noberro-clip".to_owned())
      .spawn(move || {
        let finished = Arc::new(AtomicBool::new(false));
        let cursor = Cursor::new(
          samples,
          samples_for_ms(rate, FADE_MS),
          Arc::clone(&thread_stop),
          Arc::clone(&finished),
        );
        let config = stream_config(&supported, true, BUFFER_MS);
        let opened = match supported.sample_format() {
          SampleFormat::I16 => open::<i16>(&device, &config, cursor),
          SampleFormat::I32 => open::<i32>(&device, &config, cursor),
          _ => open::<f32>(&device, &config, cursor),
        };
        let stream = match opened {
          Ok(stream) => stream,
          Err(error) => {
            let _ = ready_tx.send(Err(error));
            return;
          }
        };
        tracing::debug!(device = %device_name(&device), rate, "playing a clip");
        let _ = ready_tx.send(Ok(()));
        let deadline = Instant::now() + length + GRACE;
        while !finished.load(Ordering::Relaxed) && Instant::now() < deadline {
          thread::sleep(TICK);
        }
        drop(stream);
        let _ = done_tx.send(());
      })
      .map_err(|error| AudioError::Device(format!("starting playback: {error}")))?;
    match ready_rx.recv() {
      Ok(Ok(())) => Ok((Self { stop }, done_rx)),
      Ok(Err(error)) => Err(error),
      Err(_) => Err(AudioError::Device("playback ended while starting".to_owned())),
    }
  }
}

impl Drop for Clip {
  fn drop(&mut self) {
    self.stop.store(true, Ordering::Relaxed);
  }
}

/// `pcm` at [`SAMPLE_RATE`] as float samples at `rate`.
fn resample(pcm: &[i16], rate: u32) -> Result<Arc<[f32]>, AudioError> {
  let input: Vec<f32> = pcm.iter().map(|&sample| sample_from_i16(sample)).collect();
  let mut resampler = PushResampler::new(SAMPLE_RATE, rate, RESAMPLE_CHUNK, false)?;
  let mut output = Vec::with_capacity(input.len() * usize::try_from(rate / SAMPLE_RATE + 1).unwrap_or(2));
  resampler.push(&input, |block| output.extend_from_slice(block));
  // The resampler holds back a partial chunk and its filter delay: push silence to bring the end of the clip out.
  let flush = vec![0.0; RESAMPLE_CHUNK * 2];
  resampler.push(&flush, |block| output.extend_from_slice(block));
  Ok(output.into())
}

fn open<T>(device: &Device, config: &StreamConfig, mut cursor: Cursor) -> Result<Stream, AudioError>
where
  T: SizedSample + FromSample<f32> + Send + 'static,
{
  let channels = usize::from(config.channels).max(1);
  let stream = device
    .build_output_stream::<T, _, _>(
      *config,
      move |data: &mut [T], _: &OutputCallbackInfo| {
        for frame in data.chunks_exact_mut(channels) {
          frame.fill(T::from_sample(cursor.next()));
        }
      },
      |_| {},
      None,
    )
    .map_err(|error| AudioError::Device(format!("opening playback: {error}")))?;
  stream
    .play()
    .map_err(|error| AudioError::Device(format!("starting playback: {error}")))?;
  Ok(stream)
}

/// Where the device callback is in the clip. Real-time safe: no allocation, no lock.
struct Cursor {
  samples: Arc<[f32]>,
  position: usize,
  fade: usize,
  /// Samples of the fade still to play once a stop was asked for.
  fading: Option<usize>,
  stop: Arc<AtomicBool>,
  finished: Arc<AtomicBool>,
}

impl Cursor {
  fn new(samples: Arc<[f32]>, fade: usize, stop: Arc<AtomicBool>, finished: Arc<AtomicBool>) -> Self {
    Self {
      samples,
      position: 0,
      fade: fade.max(1),
      fading: None,
      stop,
      finished,
    }
  }

  /// The next output sample: the clip, faded out after a stop, then silence once it has ended.
  fn next(&mut self) -> f32 {
    if self.fading.is_none() && self.stop.load(Ordering::Relaxed) {
      self.fading = Some(self.fade);
    }
    let Some(&sample) = self.samples.get(self.position) else {
      self.finished.store(true, Ordering::Relaxed);
      return 0.0;
    };
    let gain = match &mut self.fading {
      None => 1.0,
      Some(0) => {
        self.finished.store(true, Ordering::Relaxed);
        return 0.0;
      }
      Some(left) => {
        *left -= 1;
        count_f32(*left) / count_f32(self.fade)
      }
    };
    self.position += 1;
    sample * gain
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn cursor(samples: &[f32], fade: usize) -> (Cursor, Arc<AtomicBool>, Arc<AtomicBool>) {
    let stop = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let cursor = Cursor::new(samples.into(), fade, Arc::clone(&stop), Arc::clone(&finished));
    (cursor, stop, finished)
  }

  #[test]
  fn a_clip_plays_through_then_is_silent_and_finished() {
    let (mut cursor, _, finished) = cursor(&[0.5, -0.5, 0.25], 4);
    let played: Vec<f32> = (0..5).map(|_| cursor.next()).collect();
    assert_eq!(played, [0.5, -0.5, 0.25, 0.0, 0.0]);
    assert!(finished.load(Ordering::Relaxed));
  }

  #[test]
  fn a_stop_fades_out_without_a_jump_and_ends_the_clip() {
    let (mut cursor, stop, finished) = cursor(&[1.0; 100], 4);
    assert_eq!(cursor.next(), 1.0);
    stop.store(true, Ordering::Relaxed);
    let tail: Vec<f32> = (0..6).map(|_| cursor.next()).collect();
    assert_eq!(tail, [0.75, 0.5, 0.25, 0.0, 0.0, 0.0]);
    assert!(finished.load(Ordering::Relaxed));
  }

  #[test]
  fn resampling_keeps_the_clip_length_at_the_device_rate() {
    let pcm = vec![1_000i16; 24_000];
    let resampled = resample(&pcm, 48_000).expect("resamples");
    // One second of audio, plus at most the flushed silence.
    assert!(resampled.len() >= 48_000 && resampled.len() <= 48_000 + 4 * RESAMPLE_CHUNK);
  }
}
