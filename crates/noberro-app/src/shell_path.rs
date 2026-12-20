//! Adopts the PATH of the person's login shell. An app started from Finder or launchd gets only the system
//! folders, so `hc`, `herdr-app`, and MCP stdio servers installed in `~/.local/bin` or Homebrew would not be
//! found; with the shell's PATH they are found as they are in a terminal. The app reads that PATH and sets it
//! on itself before anything else runs. It never restarts itself with it: macOS ties the menu bar item to the
//! process as it was launched, and refuses one that replaced its image.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead as _, BufReader, IsTerminal as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// How long the shell may take to start and print its PATH.
const LIMIT: Duration = Duration::from_secs(3);

/// The line printed before the shell's PATH.
const START: &[u8] = b"__NOBERRO_PATH_START__";

/// The line printed after the shell's PATH.
const END: &[u8] = b"__NOBERRO_PATH_END__";

/// What the shell runs. `printenv` prints PATH colon-joined in every shell, fish included, and the markers frame
/// it apart from whatever the shell's startup files print.
const SCRIPT: &str = "echo __NOBERRO_PATH_START__; command printenv PATH; echo __NOBERRO_PATH_END__";

/// Why the shell's PATH could not be read.
#[derive(Debug, thiserror::Error)]
pub enum Error {
  /// The shell did not start.
  #[error("cannot start the shell: {0}")]
  Spawn(std::io::Error),
  /// The shell did not finish within the limit.
  #[error("the shell took longer than {0:?}")]
  Timeout(Duration),
  /// The shell exited with a failure status.
  #[error("the shell exited with {0}")]
  Exit(ExitStatus),
  /// The shell printed no PATH between the markers.
  #[error("the shell printed no PATH")]
  Missing,
}

/// The merged PATH and where its entries came from.
#[derive(Debug)]
pub struct Merged {
  /// The new PATH: the shell's entries, then the current ones the shell did not list.
  pub path: OsString,
  /// How many entries came from the shell.
  pub shell: usize,
  /// How many entries were kept from the current PATH because the shell did not list them.
  pub kept: usize,
}

/// What `adopt` did, for `main` to log once logging exists.
#[derive(Debug)]
pub enum Outcome {
  /// The app runs with the PATH of this login shell.
  Adopted(PathBuf, Merged),
  /// The lookup was not needed.
  Skipped(&'static str),
  /// The lookup failed; the app carries on with its own PATH.
  Kept(Error),
}

impl Outcome {
  /// Logs the outcome in one line.
  pub fn log(&self) {
    match self {
      Self::Adopted(shell, merged) => tracing::info!(
        shell = %shell.display(),
        entries = merged.shell,
        kept = merged.kept,
        "running with the login shell's PATH"
      ),
      Self::Skipped(reason) => tracing::debug!(reason, "kept the current PATH"),
      Self::Kept(error) => tracing::warn!(%error, "could not adopt the login shell's PATH; keeping the current one"),
    }
  }
}

/// The shell to ask, from whether stderr is a terminal and `SHELL`, or why none is asked.
fn shell_to_ask(terminal: bool, shell: Option<&OsStr>) -> Result<&Path, &'static str> {
  if terminal {
    return Err("started from a terminal, which already gave its PATH");
  }
  shell
    .filter(|shell| !shell.is_empty())
    .map(Path::new)
    .ok_or("SHELL is not set")
}

/// Reads the login shell's PATH and makes it this process's, keeping current entries the shell does not list.
/// Must be the first thing `main` does: the environment may change only while no other thread reads it.
pub fn adopt() -> Outcome {
  let shell = std::env::var_os("SHELL");
  let shell = match shell_to_ask(std::io::stderr().is_terminal(), shell.as_deref()) {
    Ok(shell) => shell,
    Err(reason) => return Outcome::Skipped(reason),
  };
  let current = std::env::var_os("PATH").unwrap_or_default();
  match login_path(shell, &current, LIMIT) {
    Ok(merged) => {
      crate::platform::set_path(&merged.path);
      Outcome::Adopted(shell.to_owned(), merged)
    }
    Err(error) => Outcome::Kept(error),
  }
}

/// Runs `shell -ilc` (login and interactive, so both profile and rc files apply) and returns its PATH merged
/// with `current`. Kills the shell once `limit` passes.
pub fn login_path(shell: &Path, current: &OsStr, limit: Duration) -> Result<Merged, Error> {
  let shell_path = read_shell_path(shell, limit)?;
  let mut seen = HashSet::new();
  let mut entries: Vec<PathBuf> = Vec::new();
  for entry in std::env::split_paths(&shell_path) {
    if !entry.as_os_str().is_empty() && seen.insert(entry.clone()) {
      entries.push(entry);
    }
  }
  let shell_count = entries.len();
  if shell_count == 0 {
    return Err(Error::Missing);
  }
  for entry in std::env::split_paths(current) {
    if !entry.as_os_str().is_empty() && seen.insert(entry.clone()) {
      entries.push(entry);
    }
  }
  let kept = entries.len().saturating_sub(shell_count);
  // Entries came out of `split_paths`, so none holds a separator and joining cannot fail.
  let path = std::env::join_paths(entries).map_err(|_| Error::Missing)?;
  Ok(Merged {
    path,
    shell: shell_count,
    kept,
  })
}

/// The raw PATH the shell prints between the markers.
fn read_shell_path(shell: &Path, limit: Duration) -> Result<OsString, Error> {
  let deadline = Instant::now().checked_add(limit).ok_or(Error::Timeout(limit))?;
  let mut child = Command::new(shell)
    .arg("-ilc")
    .arg(SCRIPT)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .map_err(Error::Spawn)?;
  let Some(stdout) = child.stdout.take() else {
    return Err(stop(&mut child, Error::Missing));
  };
  // A reader thread, so the deadline holds even when the shell or a program it left behind keeps the pipe open.
  let (lines, received) = mpsc::channel();
  std::thread::spawn(move || {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    while matches!(reader.read_until(b'\n', &mut line), Ok(read) if read > 0) {
      if lines.send(std::mem::take(&mut line)).is_err() {
        break;
      }
    }
  });
  let mut started = false;
  let mut value = None;
  loop {
    match received.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
      Ok(line) => {
        let line = line.strip_suffix(b"\n").unwrap_or(&line);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if !started {
          started = line == START;
        } else if line == END {
          break;
        } else if value.is_none() {
          value = Some(OsStr::from_bytes(line).to_owned());
        }
      }
      Err(RecvTimeoutError::Timeout) => return Err(stop(&mut child, Error::Timeout(limit))),
      Err(RecvTimeoutError::Disconnected) => break,
    }
  }
  let status = loop {
    match child.try_wait() {
      Ok(Some(status)) => break status,
      Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
      Ok(None) => return Err(stop(&mut child, Error::Timeout(limit))),
      Err(error) => return Err(stop(&mut child, Error::Spawn(error))),
    }
  };
  if !status.success() {
    return Err(Error::Exit(status));
  }
  value.filter(|value| !value.is_empty()).ok_or(Error::Missing)
}

/// Kills and reaps the shell, then hands back `error`.
fn stop(child: &mut Child, error: Error) -> Error {
  let _ = child.kill();
  let _ = child.wait();
  error
}

#[cfg(test)]
mod tests {
  use std::fs;
  use std::os::unix::fs::PermissionsExt as _;

  use super::*;

  /// A fake shell: an `sh` script that ignores its flags and runs `body`.
  fn fake_shell(dir: &tempfile::TempDir, body: &str) -> PathBuf {
    let path = dir.path().join("fake-shell");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
  }

  fn run(body: &str, current: &str, limit: Duration) -> Result<Merged, Error> {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(&dir, body);
    login_path(&shell, OsStr::new(current), limit)
  }

  #[test]
  fn noise_around_the_markers_is_ignored() {
    let body = "echo 'Welcome, Robin'\necho PATH=/nowhere\necho __NOBERRO_PATH_START__\n\
                echo /opt/tools/bin:/usr/bin\necho __NOBERRO_PATH_END__\necho 'bye /also/nowhere'";
    let merged = run(body, "", Duration::from_secs(5)).unwrap();
    assert_eq!(merged.path, OsString::from("/opt/tools/bin:/usr/bin"));
    assert_eq!((merged.shell, merged.kept), (2, 0));
  }

  #[test]
  fn shell_entries_come_first_and_current_only_ones_follow_once() {
    let body = "echo __NOBERRO_PATH_START__\necho /home/sam/.local/bin::/usr/bin:/bin:/usr/bin\n\
                echo __NOBERRO_PATH_END__";
    let merged = run(body, "/usr/bin:/app/bin::/bin:/app/bin:/sbin", Duration::from_secs(5)).unwrap();
    assert_eq!(
      merged.path,
      OsString::from("/home/sam/.local/bin:/usr/bin:/bin:/app/bin:/sbin")
    );
    assert_eq!((merged.shell, merged.kept), (3, 2));
  }

  #[test]
  fn a_failing_shell_is_an_error() {
    let body = "echo __NOBERRO_PATH_START__\necho /opt/tools/bin\necho __NOBERRO_PATH_END__\nexit 3";
    assert!(matches!(
      run(body, "/usr/bin", Duration::from_secs(5)),
      Err(Error::Exit(_))
    ));
  }

  #[test]
  fn output_without_markers_is_an_error() {
    let body = "echo /opt/tools/bin:/usr/bin";
    assert!(matches!(
      run(body, "/usr/bin", Duration::from_secs(5)),
      Err(Error::Missing)
    ));
  }

  #[test]
  fn a_slow_shell_is_killed_at_the_limit() {
    let started = Instant::now();
    let result = run("exec sleep 30", "/usr/bin", Duration::from_millis(200));
    assert!(matches!(result, Err(Error::Timeout(_))));
    assert!(started.elapsed() < Duration::from_secs(5));
  }

  #[test]
  fn a_terminal_or_a_missing_shell_asks_no_shell() {
    assert!(shell_to_ask(true, Some(OsStr::new("/bin/zsh"))).is_err());
    assert!(shell_to_ask(false, None).is_err());
    assert!(shell_to_ask(false, Some(OsStr::new(""))).is_err());
  }

  #[test]
  fn otherwise_the_shell_is_asked() {
    assert_eq!(
      shell_to_ask(false, Some(OsStr::new("/usr/local/bin/fish"))),
      Ok(Path::new("/usr/local/bin/fish"))
    );
  }
}
