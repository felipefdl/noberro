//! Device streams for the WebRTC engine, through `cpal`: an input stream that copies the microphone (mixed to mono)
//! into a ring, and an output stream that runs the [`OutputChain`] and copies what it played into a second ring as the
//! echo canceller's reference.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{
  BufferSize, Device, ErrorKind, FromSample, InputCallbackInfo, OutputCallbackInfo, SampleFormat, SizedSample, Stream,
  StreamConfig, SupportedBufferSize, SupportedStreamConfig,
};
use rtrb::{Consumer, Producer};

use crate::convert::{count_f32, samples_for_ms};
use crate::devices::{device_name, find, identity};
use crate::io::Shared;
use crate::jitter::JitterBuffer;
use crate::playout::OutputChain;
use crate::route::{Built, CaptureRoute, DeviceKey, RING_SECONDS, Reference, RouteTiming};
use crate::{AudioConfig, AudioError};

/// Largest output callback handled in one pass; bigger ones are split.
const MAX_FRAMES: usize = 8_192;

/// The devices the config asks for right now, following defaults and hot-plug.
pub fn desired_key(config: &AudioConfig) -> Option<DeviceKey> {
  let host = cpal::default_host();
  let input = find(&host, config.input_device.as_deref(), true)?;
  let output = find(&host, config.output_device.as_deref(), false)?;
  Some((identity(&input), identity(&output)))
}

/// Opens both streams.
pub fn build(
  config: &AudioConfig,
  shared: &Arc<Shared>,
  jitter: &Arc<Mutex<JitterBuffer>>,
) -> Result<Built, AudioError> {
  let host = cpal::default_host();
  let input = find(&host, config.input_device.as_deref(), true)
    .ok_or_else(|| AudioError::NoDevice("No microphone is connected.".to_owned()))?;
  let output = find(&host, config.output_device.as_deref(), false)
    .ok_or_else(|| AudioError::NoDevice("No speaker or headset is connected.".to_owned()))?;
  let timing = Arc::new(RouteTiming::default());

  let input_config = pick_config(input.default_input_config(), || {
    input.supported_input_configs().map(Iterator::collect)
  })?;
  let input_rate = input_config.sample_rate();
  let (input_stream, capture_rx) = open_input(&input, &input_config, &timing)?;

  let output_config = pick_config(output.default_output_config(), || {
    output.supported_output_configs().map(Iterator::collect)
  })?;
  let output_rate = output_config.sample_rate();
  let (output_stream, reference_rx) = open_output(&output, &output_config, shared, jitter, &timing)?;

  input_stream
    .play()
    .map_err(|e| device_error("starting the microphone", &e))?;
  output_stream
    .play()
    .map_err(|e| device_error("starting playback", &e))?;

  let description = format!(
    "{} ({input_rate} Hz) -> {} ({output_rate} Hz)",
    device_name(&input),
    device_name(&output)
  );
  Ok(Built {
    streams: Box::new((input_stream, output_stream)),
    capture: CaptureRoute {
      capture: capture_rx,
      capture_rate: input_rate,
      reference: Some(Reference {
        consumer: reference_rx,
        rate: output_rate,
      }),
      timing,
    },
    key: (identity(&input), identity(&output)),
    description,
  })
}

fn ring_len(rate: u32) -> usize {
  samples_for_ms(rate, 1_000).max(4_096) * RING_SECONDS
}

fn device_error(what: &str, error: &cpal::Error) -> AudioError {
  if error.kind() == ErrorKind::PermissionDenied {
    return AudioError::PermissionDenied(
      "Microphone access is off for this app. Turn it on in the system's privacy settings.".to_owned(),
    );
  }
  AudioError::Device(format!("{what}: {error}"))
}

/// The device's default configuration when its sample format is one handled here, else a float configuration at
/// the same rate.
pub fn pick_config(
  default: Result<SupportedStreamConfig, cpal::Error>,
  supported: impl FnOnce() -> Result<Vec<cpal::SupportedStreamConfigRange>, cpal::Error>,
) -> Result<SupportedStreamConfig, AudioError> {
  let default = default.map_err(|e| device_error("reading the device format", &e))?;
  if matches!(
    default.sample_format(),
    SampleFormat::F32 | SampleFormat::I16 | SampleFormat::I32
  ) {
    return Ok(default);
  }
  let rate = default.sample_rate();
  supported()
    .ok()
    .and_then(|ranges| {
      ranges
        .into_iter()
        .find(|r| r.sample_format() == SampleFormat::F32)
        .and_then(|r| r.try_with_sample_rate(rate))
    })
    .ok_or_else(|| AudioError::Device(format!("unsupported device sample format {}", default.sample_format())))
}

/// The microphone's device buffer: 5 ms, so audio reaches the capture thread soon after it is sampled.
const INPUT_BUFFER_MS: u32 = 5;
/// The output's device buffer: 10 ms, room for the resampler and limiter on a busy machine.
const OUTPUT_BUFFER_MS: u32 = 10;

/// A device buffer of `ms` when the device allows it (lower latency), else its default.
pub fn stream_config(supported: &SupportedStreamConfig, fixed: bool, ms: u32) -> StreamConfig {
  let mut config = supported.config();
  let want = u32::try_from(samples_for_ms(supported.sample_rate(), ms)).unwrap_or(480);
  if fixed && let SupportedBufferSize::Range { min, max } = supported.buffer_size() {
    config.buffer_size = BufferSize::Fixed(want.clamp(*min, *max));
  }
  config
}

fn on_error(timing: Arc<RouteTiming>) -> impl FnMut(cpal::Error) + Send + 'static {
  move |error| match error.kind() {
    ErrorKind::Xrun | ErrorKind::RealtimeDenied => {}
    _ => timing.broken.store(true, Ordering::Relaxed),
  }
}

/// Opens the input stream, first with a short buffer, then with the device's default when that is refused.
fn open_input(
  device: &Device,
  supported: &SupportedStreamConfig,
  timing: &Arc<RouteTiming>,
) -> Result<(Stream, Consumer<f32>), AudioError> {
  let mut failure = None;
  for fixed in [true, false] {
    let (producer, consumer) = rtrb::RingBuffer::new(ring_len(supported.sample_rate()));
    let config = stream_config(supported, fixed, INPUT_BUFFER_MS);
    let timing = Arc::clone(timing);
    let opened = match supported.sample_format() {
      SampleFormat::I16 => input_stream::<i16>(device, &config, producer, timing),
      SampleFormat::I32 => input_stream::<i32>(device, &config, producer, timing),
      _ => input_stream::<f32>(device, &config, producer, timing),
    };
    match opened {
      Ok(stream) => return Ok((stream, consumer)),
      Err(e) => failure = Some(e),
    }
  }
  Err(failure.map_or_else(
    || AudioError::Device("opening the microphone".to_owned()),
    |e| device_error("opening the microphone", &e),
  ))
}

fn input_stream<T>(
  device: &Device,
  config: &StreamConfig,
  mut producer: Producer<f32>,
  timing: Arc<RouteTiming>,
) -> Result<Stream, cpal::Error>
where
  T: SizedSample + Send + 'static,
  f32: FromSample<T>,
{
  let channels = usize::from(config.channels).max(1);
  let scale = 1.0 / count_f32(channels);
  let errors = on_error(Arc::clone(&timing));
  device.build_input_stream::<T, _, _>(
    *config,
    move |data: &[T], info: &InputCallbackInfo| {
      timing.capture_beats.fetch_add(1, Ordering::Relaxed);
      let stamp = info.timestamp();
      RouteTiming::store_latency(&timing.input_latency_us, stamp.callback.duration_since(stamp.capture));
      let frames = (data.len() / channels).min(producer.slots());
      if let Ok(chunk) = producer.write_chunk_uninit(frames) {
        chunk.fill_from_iter(
          data
            .chunks_exact(channels)
            .map(|frame| frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() * scale),
        );
      }
    },
    errors,
    None,
  )
}

/// Opens the output stream, first with a short buffer, then with the device's default when that is refused.
fn open_output(
  device: &Device,
  supported: &SupportedStreamConfig,
  shared: &Arc<Shared>,
  jitter: &Arc<Mutex<JitterBuffer>>,
  timing: &Arc<RouteTiming>,
) -> Result<(Stream, Consumer<f32>), AudioError> {
  let mut failure = None;
  for fixed in [true, false] {
    let rate = supported.sample_rate();
    let (producer, consumer) = rtrb::RingBuffer::new(ring_len(rate));
    let chain = OutputChain::new(Arc::clone(shared), Arc::clone(jitter), rate)?;
    let config = stream_config(supported, fixed, OUTPUT_BUFFER_MS);
    let timing = Arc::clone(timing);
    let opened = match supported.sample_format() {
      SampleFormat::I16 => output_stream::<i16>(device, &config, chain, producer, timing),
      SampleFormat::I32 => output_stream::<i32>(device, &config, chain, producer, timing),
      _ => output_stream::<f32>(device, &config, chain, producer, timing),
    };
    match opened {
      Ok(stream) => return Ok((stream, consumer)),
      Err(e) => failure = Some(e),
    }
  }
  Err(failure.map_or_else(
    || AudioError::Device("opening playback".to_owned()),
    |e| device_error("opening playback", &e),
  ))
}

fn output_stream<T>(
  device: &Device,
  config: &StreamConfig,
  mut chain: OutputChain,
  mut reference: Producer<f32>,
  timing: Arc<RouteTiming>,
) -> Result<Stream, cpal::Error>
where
  T: SizedSample + FromSample<f32> + Send + 'static,
{
  let channels = usize::from(config.channels).max(1);
  let mut mono = vec![0.0f32; MAX_FRAMES];
  let errors = on_error(Arc::clone(&timing));
  device.build_output_stream::<T, _, _>(
    *config,
    move |data: &mut [T], info: &OutputCallbackInfo| {
      let stamp = info.timestamp();
      RouteTiming::store_latency(&timing.output_latency_us, stamp.playback.duration_since(stamp.callback));
      for block in data.chunks_mut(MAX_FRAMES * channels) {
        let frames = block.len() / channels;
        let Some(mono) = mono.get_mut(..frames) else { continue };
        chain.render(mono);
        let _ = reference.push_partial_slice(mono);
        for (frame, &sample) in block.chunks_exact_mut(channels).zip(mono.iter()) {
          frame.fill(T::from_sample(sample));
        }
      }
    },
    errors,
    None,
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn ring_holds_a_second_of_audio() {
    assert_eq!(ring_len(48_000), 48_000);
    assert_eq!(ring_len(44_100), 44_100);
  }
}
