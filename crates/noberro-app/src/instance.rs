//! One app per user: an exclusive lock on a file next to the config, held for the life of the process.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

/// Takes the lock at `path`. `None` means another instance holds it.
pub fn acquire(path: &Path) -> io::Result<Option<File>> {
  if let Some(parent) = path.parent() {
    fs::create_dir_all(parent)?;
  }
  let file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
  match file.try_lock() {
    Ok(()) => Ok(Some(file)),
    Err(TryLockError::WouldBlock) => Ok(None),
    Err(TryLockError::Error(error)) => Err(error),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_second_instance_is_refused_until_the_first_exits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("app.lock");
    let first = acquire(&path).unwrap();
    assert!(first.is_some());
    assert!(acquire(&path).unwrap().is_none());
    drop(first);
    assert!(acquire(&path).unwrap().is_some());
  }
}
