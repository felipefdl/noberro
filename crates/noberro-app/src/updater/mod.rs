//! Self-update. Release builds check GitHub for a newer version, install it over the running bundle, and report each
//! step with [`UiEvent::Update`], so the menu offers a restart and Settings shows where it stands. There is no
//! setting: every release build updates itself. Local builds never update, because `NOBERRO_UPDATES` is set only by
//! the release workflow. Only macOS has an updater; `macos.rs` installs the downloaded bundle, and only where that
//! needs no password or dialog.

mod macos;

use std::time::Duration;

use cargo_packager_updater::{Config, UpdaterBuilder, semver::Version};
use tokio::sync::Notify;

use crate::controller::{Controller, UiEvent, UiSender};
use crate::state::Update;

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
/// What a person reads when a check fails; the log has the cause.
const UNFINISHED: &str = "The update did not finish. Check your connection and try again.";

/// Wakes the check loop before its interval ends. One loop does every check, so two never install at once.
static ASKED: Notify = Notify::const_new();

/// Whether this build updates itself.
pub fn enabled() -> bool {
  option_env!("NOBERRO_UPDATES") == Some("1")
}

/// Checks now instead of at the next interval.
pub fn check_now() {
  ASKED.notify_one();
}

/// Starts the background check loop in release builds. It stops once an update is installed.
pub fn start(controller: &Controller, ui: UiSender) {
  if !enabled() {
    return;
  }
  let work = controller.clone();
  controller.spawn(async move {
    let _ = tokio::time::timeout(FIRST_CHECK, ASKED.notified()).await;
    let mut told = false;
    loop {
      let _ = ui.send(UiEvent::Update(Update::Checking));
      let update = match work.spawn_blocking(check_and_install).await {
        Ok(Ok(Outcome::Ready(version))) => {
          tracing::info!(%version, "update installed; it waits for a restart");
          let _ = ui.send(UiEvent::Update(Update::Ready(version)));
          return;
        }
        Ok(Ok(Outcome::Current)) => {
          tracing::debug!("no newer version is published");
          Update::Current
        }
        // Logged once per run: the reason holds until the person moves the app, and the loop keeps checking.
        Ok(Ok(Outcome::Blocked(reason))) => {
          if !told {
            tracing::warn!("update skipped: {reason}");
            told = true;
          }
          Update::Failed(format!("Could not update: {reason}"))
        }
        Ok(Err(error)) => {
          tracing::warn!(%error, "update failed");
          Update::Failed(UNFINISHED.to_owned())
        }
        Err(error) => {
          tracing::warn!(%error, "update check stopped");
          Update::Failed(UNFINISHED.to_owned())
        }
      };
      let _ = ui.send(UiEvent::Update(update));
      let _ = tokio::time::timeout(INTERVAL, ASKED.notified()).await;
    }
  });
}

/// What one check came to.
enum Outcome {
  /// This version is installed over the running bundle.
  Ready(String),
  /// Nothing newer is published.
  Current,
  /// The running bundle cannot be replaced without asking, so nothing was downloaded; the reason says why.
  Blocked(String),
}

/// Checks the manifest and, when a newer version exists, downloads, verifies, and installs it.
fn check_and_install() -> Result<Outcome, String> {
  if let Some(reason) = macos::blocked() {
    return Ok(Outcome::Blocked(reason));
  }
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
    return Ok(Outcome::Current);
  };
  update.timeout = Some(DOWNLOAD_TIMEOUT);
  let version = update.version.clone();
  tracing::info!(%version, url = %update.download_url, "downloading update");
  macos::install(&update)?;
  Ok(Outcome::Ready(version))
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
