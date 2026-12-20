//! macOS: the new bundle is installed over the running one at once, and the restart opens it
//! ([`crate::platform::relaunch`]).

use cargo_packager_updater::Update;

/// Downloads, verifies, and installs the new bundle over the running one.
pub fn install(update: &Update) -> Result<(), String> {
  update.download_and_install().map_err(|error| error.to_string())
}
