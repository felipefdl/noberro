//! The listener checks the credential store on each authorization so rotations apply across processes.

use std::fmt;
use std::io;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::{Secrets, SecretsError, keys};
use crate::{Config, ConfigLoad, LoadKind, ProfileConfig, ProfileId};

/// An external app credential. Only expose the value for authorization, copying or harness setup.
#[derive(PartialEq, Eq)]
pub struct EndpointToken(String);

impl fmt::Debug for EndpointToken {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("EndpointToken([redacted])")
  }
}

impl EndpointToken {
  /// The raw credential. Never display it in an error or log.
  pub fn expose(&self) -> &str {
    &self.0
  }

  /// Read the current token without creating or caching one.
  pub fn load(secrets: &dyn Secrets, id: &ProfileId) -> Result<Option<Self>, SecretsError> {
    let key = keys::endpoint_token(id);
    match secrets.read(&key)? {
      Some(value) if value.trim().is_empty() => Err(SecretsError {
        key,
        message: "The external app token is empty. Rotate it in Settings.".to_owned(),
      }),
      value => Ok(value.map(Self)),
    }
  }

  /// Create a credential only if this profile has none.
  pub fn load_or_create(secrets: &dyn Secrets, id: &ProfileId) -> Result<Self, SecretsError> {
    Self::load(secrets, id)?.map_or_else(|| Self::rotate(secrets, id), Ok)
  }

  /// Replace this profile's token with 32 bytes from the system random source.
  pub fn rotate(secrets: &dyn Secrets, id: &ProfileId) -> Result<Self, SecretsError> {
    let key = keys::endpoint_token(id);
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|error| SecretsError {
      key: key.clone(),
      message: error.to_string(),
    })?;
    let value = URL_SAFE_NO_PAD.encode(bytes);
    secrets.set(&key, Some(&value))?;
    Ok(Self(value))
  }

  /// Revoke only this profile's token.
  pub fn revoke(secrets: &dyn Secrets, id: &ProfileId) -> Result<(), SecretsError> {
    secrets.set(&keys::endpoint_token(id), None)
  }
}

impl Config {
  /// Match the request against enabled profiles only. The transport supplies its constant-time comparison.
  pub fn endpoint_for(&self, secrets: &dyn Secrets, matches: impl Fn(&str) -> bool) -> Option<&ProfileConfig> {
    self.profiles.iter().find(|profile| {
      profile.endpoint.enabled
        && matches!(EndpointToken::load(secrets, &profile.id), Ok(Some(token)) if matches(token.expose()))
    })
  }
}

impl ConfigLoad {
  /// Before saving a migrated config, move the released sibling `token` file into the Coding credential slot.
  pub fn migrate_token(&self, config_path: &Path, secrets: &dyn Secrets) -> io::Result<()> {
    if self.kind != LoadKind::Migrated {
      return Ok(());
    }
    let path = config_path.with_file_name("token");
    let contents = match std::fs::read_to_string(&path) {
      Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
      result => result?,
    };
    let token = contents.trim();
    if token.is_empty() {
      return Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "The external app token file is empty.",
      ));
    }
    secrets
      .set(&keys::endpoint_token(&ProfileId::from("coding")), Some(token))
      .map_err(io::Error::other)?;
    std::fs::remove_file(path)
  }
}
