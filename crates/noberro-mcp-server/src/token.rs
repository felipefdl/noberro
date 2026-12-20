//! The bearer token: one line in one file, readable only by its owner where the system has file modes.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Random bytes in a new token.
const TOKEN_BYTES: usize = 32;

/// The file that holds the bearer token. The file is read on every use, so a rotation applies at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenFile {
  path: PathBuf,
}

impl TokenFile {
  /// The token file at `path`.
  pub fn new(path: impl Into<PathBuf>) -> Self {
    Self { path: path.into() }
  }

  /// `<config>/noberro/token` in the per-user configuration folder.
  pub fn default_location() -> io::Result<Self> {
    let config = dirs::config_dir().ok_or_else(|| {
      io::Error::new(
        io::ErrorKind::NotFound,
        "this system has no per-user configuration folder",
      )
    })?;
    Ok(Self::new(config.join("noberro").join("token")))
  }

  /// Where the token lives.
  pub fn path(&self) -> &Path {
    &self.path
  }

  /// The token, created on first use.
  pub fn load_or_create(&self) -> io::Result<String> {
    match self.load() {
      Err(error) if error.kind() == io::ErrorKind::NotFound => {
        let token = generate()?;
        self.write(&token)?;
        Ok(token)
      }
      other => other,
    }
  }

  /// The token as it is in the file now.
  pub fn load(&self) -> io::Result<String> {
    let token = fs::read_to_string(&self.path)?.trim().to_owned();
    if token.is_empty() {
      return Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{} is empty; run `noberro token rotate`", self.path.display()),
      ));
    }
    Ok(token)
  }

  /// Replaces the token with a new random one.
  pub fn rotate(&self) -> io::Result<()> {
    self.write(&generate()?)
  }

  /// Writes `token` atomically: a reader sees the old token or the new one, never half of either.
  fn write(&self, token: &str) -> io::Result<()> {
    let folder = self
      .path
      .parent()
      .filter(|folder| !folder.as_os_str().is_empty())
      .unwrap_or_else(|| Path::new("."));
    create_private_folder(folder)?;
    // tempfile creates the file readable and writable by its owner only (0600 on Unix).
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    writeln!(file, "{token}")?;
    file.as_file().sync_all()?;
    file.persist(&self.path).map_err(|error| error.error)?;
    Ok(())
  }
}

/// A new token: 32 bytes from the system's random source, URL-safe base64 without padding.
fn generate() -> io::Result<String> {
  let mut bytes = [0_u8; TOKEN_BYTES];
  getrandom::fill(&mut bytes).map_err(io::Error::other)?;
  Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[cfg(unix)]
fn create_private_folder(folder: &Path) -> io::Result<()> {
  use std::os::unix::fs::DirBuilderExt;
  fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)
}

#[cfg(not(unix))]
fn create_private_folder(folder: &Path) -> io::Result<()> {
  fs::create_dir_all(folder)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn file() -> (tempfile::TempDir, TokenFile) {
    let dir = tempfile::tempdir().unwrap();
    let file = TokenFile::new(dir.path().join("nested").join("token"));
    (dir, file)
  }

  #[test]
  fn first_use_creates_a_random_url_safe_token_and_later_uses_reuse_it() {
    let (_dir, file) = file();
    let token = file.load_or_create().unwrap();
    assert_eq!(URL_SAFE_NO_PAD.decode(&token).unwrap().len(), TOKEN_BYTES);
    assert!(
      token
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    );
    assert_eq!(file.load_or_create().unwrap(), token);
    assert_eq!(file.load().unwrap(), token);
  }

  #[test]
  fn rotate_replaces_the_token() {
    let (_dir, file) = file();
    let before = file.load_or_create().unwrap();
    file.rotate().unwrap();
    let after = file.load().unwrap();
    assert_ne!(before, after);
    assert_eq!(file.load_or_create().unwrap(), after);
  }

  #[test]
  fn an_empty_file_is_an_error_not_an_empty_token() {
    let (dir, file) = file();
    fs::create_dir_all(dir.path().join("nested")).unwrap();
    fs::write(file.path(), "\n").unwrap();
    assert_eq!(file.load().unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(file.load_or_create().unwrap_err().kind(), io::ErrorKind::InvalidData);
  }

  #[test]
  fn a_missing_file_is_not_found() {
    let (_dir, file) = file();
    assert_eq!(file.load().unwrap_err().kind(), io::ErrorKind::NotFound);
  }

  #[cfg(unix)]
  #[test]
  fn the_file_and_its_folder_are_private_to_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, file) = file();
    file.load_or_create().unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(file.path()), 0o600);
    assert_eq!(mode(file.path().parent().unwrap()), 0o700);
    file.rotate().unwrap();
    assert_eq!(mode(file.path()), 0o600);
  }
}
