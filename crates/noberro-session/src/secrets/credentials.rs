//! Credential changes staged alongside a private config candidate.

use std::collections::BTreeMap;

use super::{Secrets, keys};
use crate::config::McpServerConfig;

/// One settings transaction. No credential is read or written until `commit`.
#[derive(Default)]
pub struct CredentialEdits {
  changes: BTreeMap<String, Change>,
}

enum Change {
  Copy(String),
  Set(String),
  Remove,
}

impl CredentialEdits {
  pub(crate) fn copy(&mut self, source: String, target: String) {
    self.changes.insert(target, Change::Copy(source));
  }

  pub(crate) fn set(&mut self, key: String, value: String) {
    self.changes.insert(key, Change::Set(value));
  }

  pub(crate) fn remove(&mut self, key: String) {
    self.changes.insert(key, Change::Remove);
  }

  pub(crate) fn remove_headers(&mut self, server: &McpServerConfig) {
    for name in &server.headers {
      self.remove(keys::mcp_header(&server.id, name));
    }
  }

  /// Whether the saved connector has a header affected by this transaction.
  pub fn touches_connector(&self, server: &McpServerConfig) -> bool {
    server
      .headers
      .iter()
      .any(|name| self.changes.contains_key(&keys::mcp_header(&server.id, name)))
  }

  /// Whether the edit can skip credential storage entirely.
  pub const fn is_empty(&self) -> bool {
    self.changes.is_empty()
  }

  /// Save the candidate only after all credential changes succeed. Restore previous values on either failure.
  pub fn commit<T>(self, secrets: &dyn Secrets, save: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let mut previous = Vec::new();
    let apply = || {
      for (key, change) in self.changes {
        let value = match change {
          Change::Copy(source) => secrets.read(&source).map_err(|error| error.to_string())?,
          Change::Set(value) => Some(value),
          Change::Remove => None,
        };
        let old = secrets.read(&key).map_err(|error| error.to_string())?;
        if value != old {
          secrets.set(&key, value.as_deref()).map_err(|error| error.to_string())?;
          previous.push((key, old));
        }
      }
      save()
    };
    apply().map_err(|mut message| {
      for (key, old) in previous.into_iter().rev() {
        if let Err(error) = secrets.set(&key, old.as_deref()) {
          message.push_str(" Could not restore a credential: ");
          message.push_str(&error.to_string());
        }
      }
      message
    })
  }
}
