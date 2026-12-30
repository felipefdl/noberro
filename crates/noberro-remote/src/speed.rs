//! The seam the listener reads and changes the computer's speaking speed through (`/v1/speed`). Each host implements
//! it over its own settings: the menu bar app through its Settings, the CLI's `talk` through the config file and its
//! session; tests and the `loopback` example with a setting in memory.

use noberro_session::config::Speed;
use noberro_session::{BoxFuture, ProfileConfig, ProfileId, provider};

/// The speaking speed in effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeedState {
  /// Profile and provider whose setting the device read.
  pub profile: ProfileId,
  /// Voice provider id.
  pub provider: String,
  /// The multiplier in effect for the voice provider in use.
  pub speed: Speed,
  /// Whether the voice provider in use can change its speed.
  pub adjustable: bool,
}

impl SpeedState {
  /// The speed `config` gives the voice provider it uses, and whether that provider can change it.
  pub fn of(config: &ProfileConfig) -> Self {
    Self {
      profile: config.id.clone(),
      provider: config.provider.clone(),
      speed: config.provider_settings().speed,
      adjustable: provider::info(&config.provider).is_some_and(|info| info.speed),
    }
  }
}

/// Why the speaking speed could not be read or changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpeedError {
  /// The profile or provider changed since the read.
  #[error("The profile or voice provider changed. Read the speed again.")]
  StaleRoute,
  /// No assistant is configured.
  #[error("This computer has no assistant.")]
  NoAssistant,
  /// The assistant cannot be reached.
  #[error("The assistant is unavailable.")]
  Unavailable,
  /// The voice provider in use cannot change its speed.
  #[error("the voice provider in use cannot change its speed")]
  NotAdjustable,
  /// The setting could not be read or saved on this computer.
  #[error("{0}")]
  Failed(String),
}

/// The computer's speaking speed, as paired devices read and change it.
///
/// It is the computer's own setting, the one its settings edit: a change applies to the computer and to every device.
pub trait SpeedSetting: Send + Sync {
  /// The speed in effect.
  fn speed(&self) -> BoxFuture<'_, Result<SpeedState, SpeedError>>;
  /// Saves `speed` as the setting and applies it, then returns the speed in effect. It returns once the change has
  /// been applied or has failed; [`SpeedError::NotAdjustable`] changes nothing.
  /// Compare both ids at the point of mutation and return [`SpeedError::StaleRoute`] on a mismatch.
  fn set_speed(
    &self,
    profile: ProfileId,
    provider: String,
    speed: Speed,
  ) -> BoxFuture<'_, Result<SpeedState, SpeedError>>;
}

#[cfg(test)]
mod tests {
  use noberro_session::config::ProviderSettings;

  use super::*;

  #[test]
  fn the_state_is_the_speed_of_the_provider_in_use_and_whether_it_can_change_it() {
    let mut config = ProfileConfig::preset_defaults(noberro_session::Preset::Coding);
    "xai".clone_into(&mut config.provider);
    assert_eq!(
      SpeedState::of(&config),
      SpeedState {
        profile: config.id.clone(),
        provider: config.provider.clone(),
        speed: Speed::NORMAL,
        adjustable: true
      },
      "a provider with no settings block runs at its default"
    );

    let mut xai = ProviderSettings::default_for("xai");
    xai.speed = Speed::new(1.25);
    config.providers.insert("xai".to_owned(), xai);
    let mut openai = ProviderSettings::default_for("openai");
    openai.speed = Speed::new(0.75);
    config.providers.insert("openai".to_owned(), openai);
    assert_eq!(
      SpeedState::of(&config),
      SpeedState {
        profile: config.id.clone(),
        provider: config.provider.clone(),
        speed: Speed::new(1.25),
        adjustable: true
      }
    );

    "openai".clone_into(&mut config.provider);
    assert_eq!(
      SpeedState::of(&config),
      SpeedState {
        profile: config.id.clone(),
        provider: config.provider.clone(),
        speed: Speed::new(0.75),
        adjustable: true
      }
    );

    "unknown".clone_into(&mut config.provider);
    assert!(!SpeedState::of(&config).adjustable);
  }
}
