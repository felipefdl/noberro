//! System voice processing on macOS: one voice-processing I/O unit (`kAudioUnitSubType_VoiceProcessingIO`) that
//! records and plays. Apple's echo canceller uses what the unit plays as its far-end reference, so playback goes
//! through the same unit. The unit converts both directions to 24 kHz mono float itself.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::macos_helpers::{
  get_audio_device_ids, get_audio_device_supports_scope, get_default_device_id, get_device_name,
};
use coreaudio::audio_unit::render_callback::{Args, data};
use coreaudio::audio_unit::{AudioUnit, Element, IOType, SampleFormat, Scope, StreamFormat};
use objc2_audio_toolbox::{
  AUVoiceIOOtherAudioDuckingConfiguration, AUVoiceIOOtherAudioDuckingLevel, kAUVoiceIOProperty_BypassVoiceProcessing,
  kAUVoiceIOProperty_OtherAudioDuckingConfiguration, kAUVoiceIOProperty_VoiceProcessingEnableAGC,
  kAudioOutputUnitProperty_CurrentDevice, kAudioOutputUnitProperty_EnableIO,
};

use crate::convert::samples_for_ms;
use crate::devices::{device_name, find_named, matches};
use crate::io::Shared;
use crate::jitter::JitterBuffer;
use crate::playout::OutputChain;
use crate::route::{Built, CaptureRoute, DeviceKey, RING_SECONDS, RouteTiming};
use crate::{AudioConfig, AudioError, SAMPLE_RATE};

/// The unit's settings that follow from the config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitSettings {
  /// Bypass the voice processing entirely (raw microphone).
  pub bypass: bool,
  /// Apple's automatic gain control.
  pub agc: bool,
}

impl UnitSettings {
  /// Apple's unit cancels echo and suppresses noise as one stage that cannot be split: either switch keeps it on,
  /// and only both off bypasses it. Gain control is separate.
  pub const fn from_config(config: &AudioConfig) -> Self {
    Self {
      bypass: !(config.echo_cancellation || config.noise_suppression),
      agc: config.auto_gain,
    }
  }
}

/// The devices the config asks for right now.
pub fn desired_key(config: &AudioConfig) -> Option<DeviceKey> {
  let (input, output) = resolve(config)?;
  Some((input.to_string(), output.to_string()))
}

/// The input and output device ids: the configured ones when connected, else the defaults.
fn resolve(config: &AudioConfig) -> Option<(u32, u32)> {
  let input = config
    .input_device
    .as_deref()
    .and_then(|w| find(w, true))
    .or_else(|| get_default_device_id(true))?;
  let output = config
    .output_device
    .as_deref()
    .and_then(|w| find(w, false))
    .or_else(|| get_default_device_id(false))?;
  Some((input, output))
}

/// The Core Audio device `wanted` names (by name, or by a [`crate::devices`] id) in one direction.
fn find(wanted: &str, input: bool) -> Option<u32> {
  let scope = if input { Scope::Input } else { Scope::Output };
  let ids = get_audio_device_ids().ok()?;
  let by_name = |name: &str| {
    ids.iter().copied().find(|&id| {
      get_device_name(id).is_ok_and(|n| matches(&n, &id.to_string(), name))
        && get_audio_device_supports_scope(id, scope).unwrap_or(false)
    })
  };
  by_name(wanted).or_else(|| {
    let host = cpal::default_host();
    find_named(&host, wanted, input).and_then(|device| by_name(&device_name(&device)))
  })
}

fn unit_error(what: &str) -> impl FnOnce(coreaudio::Error) -> AudioError + '_ {
  move |e| AudioError::Device(format!("voice processing: {what}: {e}"))
}

fn set<T>(
  unit: &mut AudioUnit,
  id: u32,
  scope: Scope,
  element: Element,
  value: &T,
  what: &str,
) -> Result<(), AudioError> {
  unit
    .set_property(id, scope, element, Some(value))
    .map_err(unit_error(what))
}

/// Sets the unit's devices, formats, and processing switches before it initializes.
fn configure(unit: &mut AudioUnit, input: u32, output: u32, settings: UnitSettings) -> Result<(), AudioError> {
  let on = 1u32;
  set(
    unit,
    kAudioOutputUnitProperty_EnableIO,
    Scope::Input,
    Element::Input,
    &on,
    "enabling input",
  )?;
  set(
    unit,
    kAudioOutputUnitProperty_EnableIO,
    Scope::Output,
    Element::Output,
    &on,
    "enabling output",
  )?;
  set(
    unit,
    kAudioOutputUnitProperty_CurrentDevice,
    Scope::Global,
    Element::Input,
    &input,
    "selecting the microphone",
  )?;
  set(
    unit,
    kAudioOutputUnitProperty_CurrentDevice,
    Scope::Global,
    Element::Output,
    &output,
    "selecting the speaker",
  )?;

  let format = StreamFormat {
    sample_rate: f64::from(SAMPLE_RATE),
    sample_format: SampleFormat::F32,
    flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
    channels: 1,
  };
  unit
    .set_stream_format(format, Scope::Input, Element::Output)
    .map_err(unit_error("setting the playback format"))?;
  unit
    .set_stream_format(format, Scope::Output, Element::Input)
    .map_err(unit_error("setting the capture format"))?;

  let bypass = u32::from(settings.bypass);
  set(
    unit,
    kAUVoiceIOProperty_BypassVoiceProcessing,
    Scope::Global,
    Element::Output,
    &bypass,
    "setting bypass",
  )?;
  let agc = u32::from(settings.agc);
  set(
    unit,
    kAUVoiceIOProperty_VoiceProcessingEnableAGC,
    Scope::Global,
    Element::Output,
    &agc,
    "setting gain control",
  )?;
  // By default the unit turns other apps' audio far down while it runs; keep that to the minimum, and only while
  // someone speaks. Older systems lack the property, which only costs the ducking behavior.
  let ducking = AUVoiceIOOtherAudioDuckingConfiguration {
    mEnableAdvancedDucking: 1,
    mDuckingLevel: AUVoiceIOOtherAudioDuckingLevel::Min,
  };
  if let Err(e) = set(
    unit,
    kAUVoiceIOProperty_OtherAudioDuckingConfiguration,
    Scope::Global,
    Element::Output,
    &ducking,
    "ducking",
  ) {
    tracing::debug!(error = %e, "voice processing ducking configuration not applied");
  }
  Ok(())
}

/// Builds and starts the unit.
pub fn build(
  config: &AudioConfig,
  shared: &Arc<Shared>,
  jitter: &Arc<Mutex<JitterBuffer>>,
) -> Result<Built, AudioError> {
  let (input_id, output_id) =
    resolve(config).ok_or_else(|| AudioError::NoDevice("No microphone or speaker is connected.".to_owned()))?;
  let settings = UnitSettings::from_config(config);
  let mut unit = AudioUnit::new_uninitialized(IOType::VoiceProcessingIO).map_err(unit_error("creating the unit"))?;

  configure(&mut unit, input_id, output_id, settings)?;

  let timing = Arc::new(RouteTiming::default());
  let (mut capture_tx, capture_rx) = rtrb::RingBuffer::new(samples_for_ms(SAMPLE_RATE, 1_000) * RING_SECONDS);
  let input_timing = Arc::clone(&timing);
  unit
    .set_input_callback(move |args: Args<data::Interleaved<f32>>| {
      input_timing.capture_beats.fetch_add(1, Ordering::Relaxed);
      let _ = capture_tx.push_partial_slice(args.data.buffer);
      Ok(())
    })
    .map_err(unit_error("installing the capture callback"))?;
  let mut chain = OutputChain::new(Arc::clone(shared), Arc::clone(jitter), SAMPLE_RATE)?;
  unit
    .set_render_callback(move |args: Args<data::Interleaved<f32>>| {
      chain.render(args.data.buffer);
      Ok(())
    })
    .map_err(unit_error("installing the playback callback"))?;

  unit.initialize().map_err(unit_error("initializing"))?;
  unit.start().map_err(unit_error("starting"))?;

  let name = |id: u32| get_device_name(id).unwrap_or_else(|_| id.to_string());
  Ok(Built {
    description: format!(
      "{} -> {} (voice processing{})",
      name(input_id),
      name(output_id),
      if settings.bypass { " bypassed" } else { "" }
    ),
    streams: Box::new(unit),
    capture: CaptureRoute {
      capture: capture_rx,
      capture_rate: SAMPLE_RATE,
      reference: None,
      timing,
    },
    key: (input_id.to_string(), output_id.to_string()),
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn processing_switches_map_to_unit_settings() {
    let on = UnitSettings::from_config(&AudioConfig::default());
    assert_eq!(
      on,
      UnitSettings {
        bypass: false,
        agc: true
      }
    );
    let echo_only = AudioConfig {
      noise_suppression: false,
      auto_gain: false,
      ..AudioConfig::default()
    };
    assert_eq!(
      UnitSettings::from_config(&echo_only),
      UnitSettings {
        bypass: false,
        agc: false
      }
    );
    let off = AudioConfig {
      noise_suppression: false,
      echo_cancellation: false,
      auto_gain: false,
      ..AudioConfig::default()
    };
    assert_eq!(
      UnitSettings::from_config(&off),
      UnitSettings {
        bypass: true,
        agc: false
      }
    );
  }
}
