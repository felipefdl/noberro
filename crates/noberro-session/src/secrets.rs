//! Provider keys, connector credentials and external app tokens, kept out of the config file.
//!
//! [`KeyringSecrets`] stores them in the OS credential store under the service [`SERVICE`], one entry per key from
//! [`keys`]. [`MemorySecrets`] keeps them in memory (tests, one-off runs) and [`LayeredSecrets`] reads one store
//! before another.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

mod credentials;
mod endpoint;

pub use credentials::CredentialEdits;
pub use endpoint::EndpointToken;
/// The credential store service name.
pub const SERVICE: &str = "noberro";

/// The key names in the store.
pub mod keys {
  /// The API key of a voice provider: `api-key/<provider>`, such as `api-key/xai`.
  pub fn api_key(provider: &str) -> String {
    format!("api-key/{provider}")
  }

  /// The value of one HTTP header sent to an MCP server: `mcp/<id>/<header>`, such as `mcp/home/Authorization`.
  pub fn mcp_header(id: &str, header: &str) -> String {
    format!("mcp/{id}/{header}")
  }

  /// Bearer token for external apps using this assistant.
  pub fn endpoint_token(id: &crate::ProfileId) -> String {
    format!("endpoint/{id}")
  }
}

/// A secret could not be stored.
#[derive(Debug, thiserror::Error)]
#[error("could not store {key}: {message}")]
pub struct SecretsError {
  /// The key.
  pub key: String,
  /// Why.
  pub message: String,
}

/// A store of secrets by key.
pub trait Secrets: Send + Sync {
  /// The secret, or `None` when absent or unreadable.
  fn get(&self, key: &str) -> Option<String>;
  /// Read without a process cache, distinguishing an absent credential from an inaccessible one.
  fn read(&self, key: &str) -> Result<Option<String>, SecretsError> {
    Ok(self.get(key))
  }
  /// Stores `value`, or removes the key with `None`.
  fn set(&self, key: &str, value: Option<&str>) -> Result<(), SecretsError>;
}

/// The OS credential store (macOS Keychain, Windows Credential Manager, Secret Service).
///
/// A value read once stays in memory for the life of the process: the OS may ask the person to approve every read
/// (macOS does when the entry was written by another program), and one voice session start reads several.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringSecrets;

/// Values already read from or written to the credential store by this process.
static SEEN: std::sync::LazyLock<Mutex<HashMap<String, String>>> = std::sync::LazyLock::new(Mutex::default);

impl Secrets for KeyringSecrets {
  fn get(&self, key: &str) -> Option<String> {
    if let Some(value) = SEEN.lock().unwrap_or_else(PoisonError::into_inner).get(key) {
      return Some(value.clone());
    }
    let value = self
      .read(key)
      .map_err(|error| tracing::warn!(%error, "could not read a secret"))
      .ok()??;
    SEEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(key.to_owned(), value.clone());
    Some(value)
  }

  fn read(&self, key: &str) -> Result<Option<String>, SecretsError> {
    let failed = |error: keyring::Error| SecretsError {
      key: key.to_owned(),
      message: error.to_string(),
    };
    let entry = keyring::Entry::new(SERVICE, key).map_err(failed)?;
    match entry.get_password() {
      Ok(value) => Ok(Some(value)),
      Err(keyring::Error::NoEntry) => Ok(None),
      Err(error) => Err(failed(error)),
    }
  }

  fn set(&self, key: &str, value: Option<&str>) -> Result<(), SecretsError> {
    let failed = |error: keyring::Error| SecretsError {
      key: key.to_owned(),
      message: error.to_string(),
    };
    let entry = keyring::Entry::new(SERVICE, key).map_err(failed)?;
    let Some(value) = value else {
      SEEN.lock().unwrap_or_else(PoisonError::into_inner).remove(key);
      return match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(failed(error)),
      };
    };
    entry.set_password(value).map_err(failed)?;
    SEEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(key.to_owned(), value.to_owned());
    Ok(())
  }
}

/// Secrets in memory only.
#[derive(Default)]
pub struct MemorySecrets {
  values: Mutex<HashMap<String, String>>,
}

impl std::fmt::Debug for MemorySecrets {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("MemorySecrets").finish_non_exhaustive()
  }
}

impl MemorySecrets {
  /// An empty store.
  pub fn new() -> Self {
    Self::default()
  }

  /// A store holding `pairs`.
  pub fn with<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
    let values = pairs
      .into_iter()
      .map(|(key, value)| (key.to_owned(), value.to_owned()))
      .collect();
    Self {
      values: Mutex::new(values),
    }
  }
}

impl Secrets for MemorySecrets {
  fn get(&self, key: &str) -> Option<String> {
    self
      .values
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get(key)
      .cloned()
  }

  fn set(&self, key: &str, value: Option<&str>) -> Result<(), SecretsError> {
    let mut values = self.values.lock().unwrap_or_else(PoisonError::into_inner);
    match value {
      Some(value) => values.insert(key.to_owned(), value.to_owned()),
      None => values.remove(key),
    };
    drop(values);
    Ok(())
  }
}

/// Reads `top` first and `base` second; writes go to `base`.
pub struct LayeredSecrets {
  top: Arc<dyn Secrets>,
  base: Arc<dyn Secrets>,
}

impl LayeredSecrets {
  /// `top` over `base`.
  pub fn new(top: Arc<dyn Secrets>, base: Arc<dyn Secrets>) -> Self {
    Self { top, base }
  }
}

impl Secrets for LayeredSecrets {
  fn get(&self, key: &str) -> Option<String> {
    self.top.get(key).or_else(|| self.base.get(key))
  }
  fn read(&self, key: &str) -> Result<Option<String>, SecretsError> {
    self
      .top
      .read(key)?
      .map_or_else(|| self.base.read(key), |value| Ok(Some(value)))
  }

  fn set(&self, key: &str, value: Option<&str>) -> Result<(), SecretsError> {
    self.base.set(key, value)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn memory_secrets_set_get_and_remove() {
    let secrets = MemorySecrets::new();
    assert_eq!(secrets.get(&keys::api_key("xai")), None);
    secrets.set(&keys::api_key("xai"), Some("k1")).unwrap();
    assert_eq!(secrets.get("api-key/xai").as_deref(), Some("k1"));
    secrets.set("api-key/xai", None).unwrap();
    assert_eq!(secrets.get("api-key/xai"), None);
  }

  #[test]
  fn layered_secrets_read_the_top_first_and_write_the_base() {
    let top = Arc::new(MemorySecrets::with([("a", "top")]));
    let base = Arc::new(MemorySecrets::with([("a", "base"), ("b", "base")]));
    let layered = LayeredSecrets::new(top.clone(), base.clone());
    assert_eq!(layered.get("a").as_deref(), Some("top"));
    assert_eq!(layered.get("b").as_deref(), Some("base"));
    layered.set("c", Some("new")).unwrap();
    assert_eq!(base.get("c").as_deref(), Some("new"));
    assert_eq!(top.get("c"), None);
  }

  #[test]
  fn key_names_are_stable() {
    assert_eq!(keys::api_key("xai"), "api-key/xai");
    assert_eq!(keys::mcp_header("home", "Authorization"), "mcp/home/Authorization");
  }
}
