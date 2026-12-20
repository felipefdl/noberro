//! The audio seam: what the session needs of a microphone and speakers.
//!
//! The session speaks to audio through [`AudioDevice`], so a session can run with the audio crate's [`AudioIo`],
//! with no audio at all (typed turns), or with a test double.

use std::sync::Arc;

use tokio::sync::mpsc;

pub use noberro_audio::{
  AudioConfig, AudioError, AudioIo, CHUNK_SAMPLES, DeviceInfo, Devices, Engine, Levels, MicrophoneFilter, Pcm,
  Playback, SAMPLE_RATE, devices, pcm_level,
};

/// Opens the microphone and speakers: the audio crate's [`AudioIo::start`] or anything with the same shape.
pub type AudioFactory = Arc<dyn Fn(AudioConfig) -> Result<(AudioIo, mpsc::Receiver<Pcm>), AudioError> + Send + Sync>;

/// Opens any [`AudioDevice`]; the general form of [`AudioFactory`] the session runs on.
///
/// A device closes itself by ending its microphone (dropping the sender of the receiver it was opened with): the
/// session then drops it and opens audio again through the opener, at once in a conversation, else as
/// `[audio] keep_ready` says. An opener that switches between devices (a paired phone's and the computer's own) works
/// through this.
pub type AudioOpener =
  Arc<dyn Fn(AudioConfig) -> Result<(Arc<dyn AudioDevice>, mpsc::Receiver<Pcm>), String> + Send + Sync>;

/// What the session does with running audio. Dropping the device stops it.
pub trait AudioDevice: Send + Sync {
  /// Queues assistant audio for playback.
  fn play(&self, pcm: Pcm);
  /// Drops queued playback at once (barge-in, stop).
  fn flush(&self);
  /// Mutes or unmutes the microphone.
  fn set_muted(&self, muted: bool);
  /// Current input and output levels.
  fn levels(&self) -> Levels;
  /// Where playback is in the output stream, when the device can tell ([`AudioIo::playback`]).
  fn playback(&self) -> Option<Playback> {
    None
  }
  /// Makes each start of playback wait until `lead` of audio is queued ([`AudioIo::set_playout_lead`]), for a
  /// provider that sends its audio in real time ([`crate::provider::ProviderInfo::playout_lead`]).
  fn set_playout_lead(&self, lead: std::time::Duration) {
    let _ = lead;
  }
}

impl AudioDevice for AudioIo {
  fn play(&self, pcm: Pcm) {
    Self::play(self, pcm);
  }

  fn flush(&self) {
    Self::flush(self);
  }

  fn set_muted(&self, muted: bool) {
    Self::set_muted(self, muted);
  }

  fn levels(&self) -> Levels {
    Self::levels(self)
  }

  fn playback(&self) -> Option<Playback> {
    Some(Self::playback(self))
  }

  fn set_playout_lead(&self, lead: std::time::Duration) {
    Self::set_playout_lead(self, lead);
  }
}

/// An [`AudioOpener`] over an [`AudioFactory`].
pub fn opener(factory: AudioFactory) -> AudioOpener {
  Arc::new(move |config| {
    let (io, mic) = factory(config).map_err(|error| error.to_string())?;
    let device: Arc<dyn AudioDevice> = Arc::new(io);
    Ok((device, mic))
  })
}

/// The audio crate's own start, as an [`AudioFactory`].
pub fn system_audio() -> AudioFactory {
  Arc::new(AudioIo::start)
}
