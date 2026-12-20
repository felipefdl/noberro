//! The app's log: one file per launch, kept for 90 days, with `app.log` always the current one.
//!
//! Started from a terminal the app logs to stderr. Otherwise each launch appends to its own
//! `app-<date>-<time>.log` in the log folder ([`dir`]) and `app.log` is a hard link to it, so the newest log has
//! a stable name and earlier launches stay beside it. Files of launches older than [`KEEP`] are removed at start.
//!
//! `RUST_LOG` sets the filter when present. Otherwise it is INFO, plus DEBUG for the workspace's crates while
//! `[app] debug_logs` is on ([`set_debug`], applied whenever the settings change).

use std::fs::{File, OpenOptions};
use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, Registry, reload};

/// How long the log of a launch is kept.
const KEEP: Duration = Duration::from_hours(90 * 24);
/// The stable name of the current log.
const CURRENT: &str = "app.log";

/// Swaps the filter while the app runs; absent when `RUST_LOG` decides.
static FILTER: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();

/// Starts logging. Call once, before anything logs.
pub fn init() {
  let fixed = EnvFilter::try_from_default_env().ok();
  let adjustable = fixed.is_none();
  let filter = fixed.unwrap_or_else(|| EnvFilter::new(noberro_session::logging::directives("info", false)));
  let (filter, handle) = reload::Layer::new(filter);
  if adjustable {
    let _ = FILTER.set(handle);
  }
  let registry = tracing_subscriber::registry().with(filter);
  let file = if std::io::stderr().is_terminal() {
    None
  } else {
    dir().and_then(|dir| open(&dir, SystemTime::now()))
  };
  match file {
    Some(file) => registry
      .with(
        tracing_subscriber::fmt::layer()
          .with_ansi(false)
          .with_writer(Mutex::new(file)),
      )
      .init(),
    None => registry
      .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
      .init(),
  }
}

/// Turns the detailed log on or off, as `[app] debug_logs` says. Takes effect at once.
pub fn set_debug(on: bool) {
  let Some(handle) = FILTER.get() else {
    return;
  };
  let filter = EnvFilter::new(noberro_session::logging::directives("info", on));
  if handle.reload(filter).is_ok() {
    tracing::info!(debug_logs = on, "log detail set");
  }
}

/// The log folder: `~/Library/Logs/noberro` on macOS, under the state or cache directory elsewhere.
pub fn dir() -> Option<PathBuf> {
  #[cfg(target_os = "macos")]
  let base = dirs::home_dir().map(|home| home.join("Library").join("Logs"));
  #[cfg(not(target_os = "macos"))]
  let base = dirs::state_dir().or_else(dirs::cache_dir);
  Some(base?.join("noberro"))
}

/// Opens the log of a launch at `now` in `dir`, points `app.log` at it, and removes logs older than [`KEEP`].
fn open(dir: &Path, now: SystemTime) -> Option<File> {
  std::fs::create_dir_all(dir).ok()?;
  prune(dir, now);
  let path = dir.join(format!("app-{}.log", stamp(now)));
  let file = OpenOptions::new().create(true).append(true).open(&path).ok()?;
  let current = dir.join(CURRENT);
  keep_single_run_log(&current);
  let _ = std::fs::remove_file(&current);
  let _ = std::fs::hard_link(&path, &current);
  Some(file)
}

/// A build that kept only the last run wrote it to `app.log` itself: that file gets a launch name of its own
/// before the name is reused, so its run is kept too.
#[cfg(unix)]
fn keep_single_run_log(current: &Path) {
  use std::os::unix::fs::MetadataExt as _;
  let Ok(metadata) = std::fs::metadata(current) else {
    return;
  };
  if metadata.nlink() == 1
    && let Ok(modified) = metadata.modified()
  {
    let _ = std::fs::rename(current, current.with_file_name(format!("app-{}.log", stamp(modified))));
  }
}

/// Only Unix tells how many names a file has; elsewhere the old build's log is replaced.
#[cfg(not(unix))]
const fn keep_single_run_log(_current: &Path) {}

/// Removes the launch logs in `dir` last written more than [`KEEP`] before `now`.
fn prune(dir: &Path, now: SystemTime) {
  let Ok(entries) = std::fs::read_dir(dir) else {
    return;
  };
  for entry in entries.flatten() {
    let name = entry.file_name();
    let name = name.to_string_lossy();
    if !name.starts_with("app-") || !name.ends_with(".log") {
      continue;
    }
    let old = entry
      .metadata()
      .and_then(|metadata| metadata.modified())
      .ok()
      .and_then(|modified| now.duration_since(modified).ok())
      .is_some_and(|age| age > KEEP);
    if old {
      let _ = std::fs::remove_file(entry.path());
    }
  }
}

/// `at` as `YYYYMMDD-HHMMSS` in local time, for a file name that sorts by launch.
fn stamp(at: SystemTime) -> String {
  jiff::Timestamp::try_from(at).map_or_else(
    |_| "unknown".to_owned(),
    |timestamp| {
      jiff::ZonedDateTime::new(timestamp, jiff::tz::TimeZone::system())
        .strftime("%Y%m%d-%H%M%S")
        .to_string()
    },
  )
}

#[cfg(test)]
mod tests {
  use std::io::Write as _;

  use super::*;

  #[test]
  fn each_launch_gets_a_file_app_log_is_the_newest_and_only_old_ones_are_pruned() {
    let dir = tempfile::tempdir().unwrap();
    let now = SystemTime::now();
    let old = dir.path().join("app-20000101-000000.log");
    std::fs::write(&old, "old").unwrap();
    File::options()
      .write(true)
      .open(&old)
      .unwrap()
      .set_modified(now - KEEP - Duration::from_secs(60))
      .unwrap();
    let recent = dir.path().join("app-20260101-000000.log");
    std::fs::write(&recent, "recent").unwrap();
    std::fs::write(dir.path().join("notes.txt"), "kept").unwrap();

    let mut first = open(dir.path(), now).unwrap();
    first.write_all(b"first launch\n").unwrap();
    assert!(!old.exists(), "a log older than 90 days is removed");
    assert!(recent.exists() && dir.path().join("notes.txt").exists());
    assert_eq!(
      std::fs::read_to_string(dir.path().join(CURRENT)).unwrap(),
      "first launch\n"
    );

    let mut second = open(dir.path(), now + Duration::from_secs(5)).unwrap();
    second.write_all(b"second launch\n").unwrap();
    assert_eq!(
      std::fs::read_to_string(dir.path().join(CURRENT)).unwrap(),
      "second launch\n"
    );
    let launches: Vec<String> = std::fs::read_dir(dir.path())
      .unwrap()
      .flatten()
      .map(|entry| std::fs::read_to_string(entry.path()).unwrap())
      .filter(|text| text.ends_with("launch\n"))
      .collect();
    assert_eq!(
      launches.len(),
      3,
      "both launches are kept, and app.log is one of them: {launches:?}"
    );
  }

  #[cfg(unix)]
  #[test]
  fn the_single_run_log_of_an_earlier_build_is_kept_under_a_launch_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(CURRENT), "last run of the old build").unwrap();
    open(dir.path(), SystemTime::now()).unwrap();
    let kept = std::fs::read_dir(dir.path())
      .unwrap()
      .flatten()
      .any(|entry| std::fs::read_to_string(entry.path()).unwrap() == "last run of the old build");
    assert!(kept);
  }
}
