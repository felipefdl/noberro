//! Voice audio for Noberro: microphone capture with echo cancellation, noise suppression, and gain control,
//! and playback of the assistant's voice. Every boundary is 16-bit mono at [`SAMPLE_RATE`].
//!
//! Two engines do the voice processing:
//!
//! - [`Engine::WebRtc`] (every OS, and what [`Engine::Auto`] picks): `cpal` capture and playback with the WebRTC
//!   audio processing module (AEC3, AGC2, high-pass filter) and a neural noise suppressor, run at 48 kHz on 10 ms
//!   frames, the played signal as the echo canceller's reverse stream.
//! - [`Engine::SystemVoiceProcessing`] (macOS): Apple's voice-processing I/O unit, the echo canceller, noise
//!   suppressor, and gain control calling apps use. Playback goes through the same unit, so it has the far-end
//!   reference. Measured on a USB microphone and USB speakers it cancelled far less echo than the WebRTC engine
//!   (18-29 dB against 48-77 dB) and took seconds to converge, so it is opt-in.
//!
//! [`AudioIo`] owns one running engine. Its audio callbacks never allocate, lock, or log; device changes (a headset
//! plugged in, the default device switched, sleep and wake) rebuild the device streams without ending the session.

mod chunker;
mod clip;
mod convert;
mod cpal_backend;
mod devices;
mod drift;
mod dsp;
mod filter;
mod gate;
mod highpass;
mod io;
mod jitter;
mod level;
mod limiter;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(feature = "neural-denoise")]
mod neural;
mod playout;
mod processing;
mod resample;
mod route;

use serde::{Deserialize, Serialize};

pub use clip::Clip;
/// Convert between 16-bit PCM and the float samples the resampler uses.
pub use convert::{sample_from_i16, sample_to_i16};
pub use devices::{DeviceInfo, Devices, devices};
pub use filter::{MicrophoneFilter, pcm_level};
pub use io::{AudioIo, AudioStats};
/// Resample a finished recording in fixed-size output blocks.
pub use resample::PullResampler;

/// Sample rate of every PCM boundary, in Hz: what the microphone yields and what [`AudioIo::play`] takes.
pub const SAMPLE_RATE: u32 = 24_000;

/// Samples in one microphone chunk: 20 ms at [`SAMPLE_RATE`].
pub const CHUNK_SAMPLES: usize = 480;

/// 16-bit mono samples at [`SAMPLE_RATE`].
pub type Pcm = Vec<i16>;

/// The engine that does the voice processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
  /// The recommended engine: [`Engine::WebRtc`] on every OS.
  #[default]
  Auto,
  /// The OS's own voice processing (macOS: the voice-processing I/O unit).
  SystemVoiceProcessing,
  /// The WebRTC audio processing module over plain device streams.
  WebRtc,
}

impl Engine {
  /// The engine [`Engine::Auto`] stands for; other values are returned as they are.
  #[must_use]
  pub const fn resolve(self) -> Self {
    match self {
      Self::Auto => Self::WebRtc,
      other => other,
    }
  }

  /// A short name for logs and settings.
  pub const fn label(self) -> &'static str {
    match self {
      Self::Auto => "auto",
      Self::SystemVoiceProcessing => "system voice processing",
      Self::WebRtc => "WebRTC",
    }
  }
}

/// How to open audio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools, reason = "independent processing switches")]
pub struct AudioConfig {
  /// The engine.
  pub engine: Engine,
  /// The microphone, by name (or a device id from [`devices`]); `None` follows the system default.
  pub input_device: Option<String>,
  /// The speaker or headset, by name (or a device id from [`devices`]); `None` follows the system default.
  pub output_device: Option<String>,
  /// Suppress background noise in the microphone.
  pub noise_suppression: bool,
  /// Cancel the assistant's voice where the microphone picks it up from the speakers.
  pub echo_cancellation: bool,
  /// Keep the microphone level steady.
  pub auto_gain: bool,
  /// WebRTC engine: suppress noise with a neural network (`RNNoise`) instead of WebRTC's statistical suppressor. It
  /// removes more noise, keypresses and other non-steady sounds included, and harms speech less, for about 4 ms more
  /// latency. Needs the `neural-denoise` feature (on by default); ignored without it and by the system engine.
  pub neural_noise_suppression: bool,
  /// Send the microphone only while someone speaks: keystrokes, clicks, and other sounds between words become
  /// silence, so the voice model never takes them for speech. Adds 100 ms of capture latency (the look-ahead that
  /// keeps word onsets). Works with both engines; needs the `neural-denoise` feature (its speech detector) and is
  /// ignored without it.
  pub speech_gate: bool,
}

impl Default for AudioConfig {
  /// The automatic engine on the default devices with every kind of processing on.
  fn default() -> Self {
    Self {
      engine: Engine::Auto,
      input_device: None,
      output_device: None,
      noise_suppression: true,
      echo_cancellation: true,
      auto_gain: true,
      neural_noise_suppression: true,
      speech_gate: true,
    }
  }
}

/// Input and output levels from 0 (silence, -50 dBFS and below) to 1 (full scale).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Levels {
  /// The microphone as sent: processed and, with the speech gate on, silent between words; 0 while muted.
  pub input: f32,
  /// What is playing.
  pub output: f32,
  /// The processed microphone before the speech gate (equal to `input` without it): shows that the microphone hears
  /// something, keystrokes included, for a settings screen; 0 while muted.
  pub input_ungated: f32,
}

/// Where playback is ([`AudioIo::playback`]): stream positions in samples at [`SAMPLE_RATE`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Playback {
  /// The end of everything queued so far: where the next queued sample goes.
  pub queued: u64,
  /// How far the output device has taken audio: everything before it was heard (or flushed).
  pub played: u64,
}

/// Whether the OS lets this app use the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicrophonePermission {
  /// Access is granted.
  Granted,
  /// The user turned access off.
  Denied,
  /// Policy (device management, parental controls) blocks access.
  Restricted,
  /// The user has not been asked yet; [`AudioIo::start`] asks.
  Undetermined,
  /// This OS has no per-app microphone consent.
  NotRequired,
}

/// The microphone consent state, without prompting.
#[cfg_attr(
  not(target_os = "macos"),
  expect(clippy::missing_const_for_fn, reason = "the macOS version queries the system")
)]
pub fn microphone_permission() -> MicrophonePermission {
  #[cfg(target_os = "macos")]
  {
    macos::permission::status()
  }
  #[cfg(not(target_os = "macos"))]
  {
    MicrophonePermission::NotRequired
  }
}

/// Audio could not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AudioError {
  /// The OS denies microphone access to this app.
  #[error("{0}")]
  PermissionDenied(String),
  /// No input or output device is available.
  #[error("{0}")]
  NoDevice(String),
  /// The engine does not run on this OS.
  #[error("{0}")]
  Unsupported(String),
  /// A device or the audio system failed.
  #[error("{0}")]
  Device(String),
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn auto_picks_webrtc_and_explicit_engines_stay() {
    assert_eq!(Engine::Auto.resolve(), Engine::WebRtc);
    assert_eq!(Engine::SystemVoiceProcessing.resolve(), Engine::SystemVoiceProcessing);
    assert_eq!(Engine::WebRtc.resolve(), Engine::WebRtc);
  }
}
