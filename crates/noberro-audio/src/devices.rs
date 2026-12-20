//! Audio devices: listing them for settings, and finding the one a config names.

use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};

use crate::AudioError;

/// One input or output device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
  /// A stable identifier, also accepted where a device name is.
  pub id: String,
  /// The name people see, which [`crate::AudioConfig`] uses to pick the device.
  pub name: String,
  /// Whether it is the system default for its direction.
  pub is_default: bool,
}

/// Every input and output device.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Devices {
  /// Microphones.
  pub inputs: Vec<DeviceInfo>,
  /// Speakers and headsets.
  pub outputs: Vec<DeviceInfo>,
}

/// Lists the devices.
pub fn devices() -> Result<Devices, AudioError> {
  let host = cpal::default_host();
  let default_input = host
    .default_input_device()
    .and_then(|d| d.id().ok())
    .map(|id| id.to_string());
  let default_output = host
    .default_output_device()
    .and_then(|d| d.id().ok())
    .map(|id| id.to_string());
  let list =
    |devices: Result<Vec<cpal::Device>, cpal::Error>, default: Option<&str>| -> Result<Vec<DeviceInfo>, AudioError> {
      let devices = devices.map_err(|e| AudioError::Device(format!("listing audio devices: {e}")))?;
      Ok(
        devices
          .iter()
          .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            let name = device_name(device);
            (!is_internal(&name)).then(|| DeviceInfo {
              is_default: default == Some(id.as_str()),
              id,
              name,
            })
          })
          .collect(),
      )
    };
  Ok(Devices {
    inputs: list(host.input_devices().map(Iterator::collect), default_input.as_deref())?,
    outputs: list(host.output_devices().map(Iterator::collect), default_output.as_deref())?,
  })
}

/// A device's display name, or its id when it has none.
pub fn device_name(device: &cpal::Device) -> String {
  device
    .description()
    .map(|d| d.name().to_owned())
    .or_else(|_| device.id().map(|id| id.to_string()))
    .unwrap_or_default()
}

/// Devices the OS creates for its own plumbing (macOS builds one aggregate per voice-processing unit).
pub fn is_internal(name: &str) -> bool {
  name.starts_with("VPAUAggregateAudioDevice") || name.starts_with("CADefaultDeviceAggregate")
}

/// Whether a device called `name` with id `id` is the one `wanted` names: its id, its exact name, or its name in any
/// case.
pub fn matches(name: &str, id: &str, wanted: &str) -> bool {
  id == wanted || name == wanted || name.eq_ignore_ascii_case(wanted.trim())
}

/// The connected device `wanted` names in one direction.
pub fn find_named(host: &cpal::Host, wanted: &str, input: bool) -> Option<cpal::Device> {
  let mut devices = if input {
    host.input_devices().ok()?
  } else {
    host.output_devices().ok()?
  };
  devices.find(|device| {
    let id = device.id().map_or_else(|_| String::new(), |id| id.to_string());
    matches(&device_name(device), &id, wanted)
  })
}

/// The device `wanted` names in one direction, or the system default when it names none or is not connected.
pub fn find(host: &cpal::Host, wanted: Option<&str>, input: bool) -> Option<cpal::Device> {
  wanted.and_then(|wanted| find_named(host, wanted, input)).or_else(|| {
    if input {
      host.default_input_device()
    } else {
      host.default_output_device()
    }
  })
}

/// A device's identity for noticing changes.
pub fn identity(device: &cpal::Device) -> String {
  device.id().map_or_else(|_| device_name(device), |id| id.to_string())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn names_match_exactly_by_id_or_ignoring_case() {
    assert!(matches(
      "MacBook Pro Microphone",
      "BuiltInMicrophoneDevice",
      "MacBook Pro Microphone"
    ));
    assert!(matches(
      "MacBook Pro Microphone",
      "BuiltInMicrophoneDevice",
      "macbook pro microphone"
    ));
    assert!(matches(
      "MacBook Pro Microphone",
      "BuiltInMicrophoneDevice",
      "BuiltInMicrophoneDevice"
    ));
    assert!(!matches(
      "MacBook Pro Microphone",
      "BuiltInMicrophoneDevice",
      "MacBook Pro"
    ));
  }

  #[test]
  fn os_plumbing_devices_are_hidden() {
    assert!(is_internal("VPAUAggregateAudioDevice-0x600003a1c000"));
    assert!(!is_internal("Studio Headset"));
  }
}
