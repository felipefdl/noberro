//! Self-update. Release builds check GitHub for a newer version, install it over the running bundle, and send
//! [`UiEvent::UpdateReady`] so the menu offers a restart. There is no setting: every release build updates itself.
//! Local builds never update, because `NOBERRO_UPDATES` is set only by the release workflow. Only macOS has an
//! updater; `macos.rs` installs the downloaded bundle.

mod macos;

use std::time::Duration;

use cargo_packager_updater::{Config, UpdaterBuilder, semver::Version};

use crate::controller::{Controller, UiEvent, UiSender};

/// Manifest the release workflow attaches to every GitHub release.
const ENDPOINT: &str = "https://github.com/felipefdl/noberro/releases/latest/download/latest.json";
/// Minisign public key that verifies the downloaded bundle.
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDhGOThBMkMyNDY0NTQwNDgKUldSSVFFVkd3cUtZanhlQnNZTkNoMWQyaDFkSW5UV1k4MTIxVkt2cEZ5K3cyWERzdCszNW1jVUQK";

/// After launch, the app settles before the first check.
const FIRST_CHECK: Duration = Duration::from_secs(15);
/// A long-running app keeps checking at this interval.
const INTERVAL: Duration = Duration::from_hours(4);
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(10);

/// Starts the background check loop in release builds. It stops once an update is installed.
pub fn start(controller: &Controller, ui: UiSender) {
  if option_env!("NOBERRO_UPDATES") != Some("1") {
    return;
  }
  let work = controller.clone();
  controller.spawn(async move {
    tokio::time::sleep(FIRST_CHECK).await;
    loop {
      match work.spawn_blocking(check_and_install).await {
        Ok(Ok(Some(version))) => {
          let _ = ui.send(UiEvent::UpdateReady(version));
          return;
        }
        Ok(Ok(None)) => {}
        Ok(Err(error)) => tracing::warn!(%error, "update failed"),
        Err(error) => tracing::warn!(%error, "update check stopped"),
      }
      tokio::time::sleep(INTERVAL).await;
    }
  });
}

/// Checks the manifest and, when a newer version exists, downloads, verifies, and installs it. The installed
/// version, or `None` when nothing newer is published.
fn check_and_install() -> Result<Option<String>, String> {
  let current: Version = env!("CARGO_PKG_VERSION").parse().map_err(|error| format!("{error}"))?;
  let config = Config {
    endpoints: vec![ENDPOINT.parse().map_err(|error| format!("{error}"))?],
    pubkey: PUBKEY.into(),
    windows: None,
  };
  let updater = UpdaterBuilder::new(current, config)
    .timeout(CHECK_TIMEOUT)
    .build()
    .map_err(|error| error.to_string())?;
  let Some(mut update) = updater.check().map_err(|error| error.to_string())? else {
    return Ok(None);
  };
  update.timeout = Some(DOWNLOAD_TIMEOUT);
  let version = update.version.clone();
  macos::install(&update)?;
  Ok(Some(version))
}

#[cfg(test)]
mod tests {
  use base64::Engine;

  use super::{ENDPOINT, PUBKEY, Version};

  #[test]
  fn endpoint_and_key_are_well_formed() {
    assert!(ENDPOINT.starts_with("https://github.com/felipefdl/noberro/releases/latest/download/"));
    let key = base64::engine::general_purpose::STANDARD
      .decode(PUBKEY)
      .unwrap_or_default();
    assert!(String::from_utf8_lossy(&key).contains("minisign public key"));
  }

  #[test]
  fn package_version_is_semver() {
    assert!(env!("CARGO_PKG_VERSION").parse::<Version>().is_ok());
  }
}
