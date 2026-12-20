//! The microphone permission (macOS privacy consent).
//!
//! Without consent Core Audio still runs but delivers silence, so the status is checked up front and, when the user
//! has not decided yet, the system prompt is shown and answered before audio starts. A bundled app needs
//! `NSMicrophoneUsageDescription` in its Info.plist (and `com.apple.security.device.audio-input` with the hardened
//! runtime) or the system ends the process at this point. A binary run from a terminal is covered by the terminal
//! app's own consent.
#![allow(
  unsafe_code,
  reason = "AVFoundation's authorization API is Objective-C; objc2 marks every message send and framework constant unsafe"
)]

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};

use crate::{AudioError, MicrophonePermission};

/// How long to wait for the user to answer the prompt.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);

/// The current consent state, without prompting.
pub fn status() -> MicrophonePermission {
  // SAFETY: `AVMediaTypeAudio` is an immutable constant exported by AVFoundation, which this crate links.
  let Some(media) = (unsafe { AVMediaTypeAudio }) else {
    return MicrophonePermission::Undetermined;
  };
  // SAFETY: a class method taking a valid media type constant; callable from any thread.
  match unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) } {
    AVAuthorizationStatus::Authorized => MicrophonePermission::Granted,
    AVAuthorizationStatus::NotDetermined => MicrophonePermission::Undetermined,
    AVAuthorizationStatus::Restricted => MicrophonePermission::Restricted,
    _ => MicrophonePermission::Denied,
  }
}

/// Returns once microphone access is granted, asking for it when the user has not decided yet.
pub fn ensure_microphone_access() -> Result<(), AudioError> {
  match status() {
    MicrophonePermission::Granted | MicrophonePermission::NotRequired => Ok(()),
    MicrophonePermission::Undetermined => {
      // SAFETY: as in `status`.
      let Some(media) = (unsafe { AVMediaTypeAudio }) else {
        return Err(AudioError::Device(
          "AVFoundation did not provide the audio media type.".to_owned(),
        ));
      };
      request(media)
    }
    MicrophonePermission::Restricted => Err(AudioError::PermissionDenied(
      "Microphone access is blocked on this Mac by a management profile or parental controls.".to_owned(),
    )),
    MicrophonePermission::Denied => Err(denied()),
  }
}

fn request(media: &objc2_av_foundation::AVMediaType) -> Result<(), AudioError> {
  let (tx, rx) = mpsc::sync_channel(1);
  let handler = RcBlock::new(move |granted: Bool| {
    let _ = tx.try_send(granted.as_bool());
  });
  // SAFETY: a class method taking a valid media type and a block that AVFoundation retains for as long as it needs
  // it; the block only sends on a channel, which is safe from the arbitrary queue it is called on.
  unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &handler) };
  match rx.recv_timeout(PROMPT_TIMEOUT) {
    Ok(true) => Ok(()),
    Ok(false) => Err(denied()),
    Err(_) => Err(AudioError::PermissionDenied(
      "The microphone permission prompt was not answered.".to_owned(),
    )),
  }
}

fn denied() -> AudioError {
  AudioError::PermissionDenied(
    "Microphone access is off. Turn it on in System Settings > Privacy & Security > Microphone (for a command run \
     in a terminal, the entry is the terminal app), then try again."
      .to_owned(),
  )
}
