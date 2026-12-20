//! macOS: the new bundle is installed over the running one at once, and the restart opens it
//! ([`crate::platform::relaunch`]).
//!
//! cargo-packager-updater swaps the bundle by renaming it into a temporary folder and the new one into its place.
//! Where that rename cannot work (a dmg or other read-only volume, a translocated copy, another volume than the
//! temporary folder) it fails after the whole download, and where it is not allowed (a folder or bundle the user
//! cannot write) it asks for an administrator password. So the bundle is checked first, and a bundle that cannot be
//! replaced without asking is not updated.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use cargo_packager_updater::Update;

/// Why the running bundle cannot be replaced without asking anything, or `None` when it can.
pub fn blocked() -> Option<String> {
  let exe = match std::env::current_exe() {
    Ok(exe) => exe,
    Err(error) => return Some(format!("the app's own path is unknown: {error}")),
  };
  bundle_of(&exe).map_or_else(
    || Some(format!("{} is not inside an app bundle", exe.display())),
    |bundle| blocked_at(bundle, &std::env::temp_dir()),
  )
}

/// Downloads, verifies, and installs the new bundle over the running one.
pub fn install(update: &Update) -> Result<(), String> {
  update.download_and_install().map_err(|error| error.to_string())
}

/// The `.app` that holds `exe`, laid out as `<name>.app/Contents/MacOS/<binary>`. Anything else is not replaced: the
/// updater would put the new bundle's contents in place of the binary's folder.
fn bundle_of(exe: &Path) -> Option<&Path> {
  let macos = exe.parent()?;
  let contents = macos.parent()?;
  let bundle = contents.parent()?;
  let laid_out = macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension()? == "app";
  laid_out.then_some(bundle)
}

/// Why `bundle` cannot be moved to `temp` and replaced by a new bundle without a password, or `None`.
fn blocked_at(bundle: &Path, temp: &Path) -> Option<String> {
  let shown = bundle.display();
  if bundle.components().any(|part| part.as_os_str() == "AppTranslocation") {
    return Some(format!(
      "{shown} is a translocated copy; move Noberro to Applications and open it from there"
    ));
  }
  let Some(folder) = bundle.parent() else {
    return Some(format!("{shown} has no parent folder"));
  };
  // Creating a file is the one check that covers read-only volumes and folder permissions alike, and its owner is
  // the user the app runs as.
  let probe = folder.join(format!(".noberro-update-{}", std::process::id()));
  let user = match OpenOptions::new().write(true).create_new(true).open(&probe) {
    Ok(file) => {
      let user = file.metadata().map(|metadata| metadata.uid());
      let _ = fs::remove_file(&probe);
      match user {
        Ok(user) => user,
        Err(error) => return Some(format!("{} cannot be read: {error}", folder.display())),
      }
    }
    Err(error) => return Some(format!("{} is not writable: {error}", folder.display())),
  };
  let metadata = match fs::metadata(bundle) {
    Ok(metadata) => metadata,
    Err(error) => return Some(format!("{shown} cannot be read: {error}")),
  };
  // Moving a folder to another folder rewrites its `..`, so the bundle itself must be writable by this user.
  if metadata.uid() != user || metadata.mode() & 0o200 == 0 {
    return Some(format!("{shown} is not writable by this user"));
  }
  match fs::metadata(temp) {
    Ok(temp) if temp.dev() == metadata.dev() => None,
    Ok(_) => Some(format!(
      "{shown} is on another volume than the temporary folder {}",
      temp.display()
    )),
    Err(error) => Some(format!(
      "the temporary folder {} cannot be read: {error}",
      temp.display()
    )),
  }
}

#[cfg(test)]
mod tests {
  use std::fs::{self, Permissions};
  use std::os::unix::fs::PermissionsExt as _;
  use std::path::Path;

  use super::{blocked_at, bundle_of};

  #[test]
  fn only_a_binary_inside_an_app_bundle_is_updated() {
    assert_eq!(
      bundle_of(Path::new("/Applications/Noberro.app/Contents/MacOS/noberro-app")),
      Some(Path::new("/Applications/Noberro.app"))
    );
    assert_eq!(
      bundle_of(Path::new("/target/aarch64-apple-darwin/release/noberro-app")),
      None
    );
    assert_eq!(bundle_of(Path::new("/Noberro/Contents/MacOS/noberro-app")), None);
  }

  #[test]
  fn a_bundle_in_a_writable_folder_on_the_temporary_volume_is_replaceable() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Noberro.app");
    fs::create_dir(&bundle).unwrap();
    assert_eq!(blocked_at(&bundle, dir.path()), None);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "the probe is removed");
  }

  #[test]
  fn a_read_only_folder_or_bundle_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Applications");
    let bundle = folder.join("Noberro.app");
    fs::create_dir_all(&bundle).unwrap();

    fs::set_permissions(&bundle, Permissions::from_mode(0o555)).unwrap();
    let reason = blocked_at(&bundle, dir.path());
    fs::set_permissions(&bundle, Permissions::from_mode(0o755)).unwrap();
    assert!(reason.unwrap().contains("not writable by this user"));

    fs::set_permissions(&folder, Permissions::from_mode(0o555)).unwrap();
    let reason = blocked_at(&bundle, dir.path());
    fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();
    assert!(reason.unwrap().contains("is not writable"));
  }

  #[test]
  fn a_translocated_copy_is_left_alone() {
    let bundle = Path::new("/private/var/folders/xy/T/AppTranslocation/0A1B/d/Noberro.app");
    assert!(blocked_at(bundle, Path::new("/tmp")).unwrap().contains("translocated"));
  }
}
