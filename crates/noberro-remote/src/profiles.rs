//! The computer owns the active assistant. Devices choose by stable id, never by display name.

use noberro_session::{BoxFuture, ProfileId};
use serde::Serialize;

/// The only profile details a paired device needs to choose an assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileEntry {
  /// Stable across renames.
  pub id: ProfileId,
  /// Display name.
  pub name: String,
}

/// The computer's selection and assistants in display order.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ProfileState {
  /// Absent only when the list is empty.
  pub active: Option<ProfileId>,
  /// All configured assistants, including those without a usable session.
  pub profiles: Vec<ProfileEntry>,
}

/// Why the computer could not list or select an assistant.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
  /// The id is not in the current list.
  #[error("This assistant is no longer on the computer. Refresh the list and choose again.")]
  UnknownProfile,
  /// A local error, not sent to the device.
  #[error("{0}")]
  Failed(String),
}

/// Choose the same active assistant as the computer's own settings.
pub trait ProfileChoice: Send + Sync {
  /// List assistants without opening a conversation.
  fn list(&self) -> BoxFuture<'_, Result<ProfileState, ProfileError>>;
  /// Apply the choice before replying. Choosing the active id leaves open streams alone.
  fn choose(&self, id: ProfileId) -> BoxFuture<'_, Result<ProfileState, ProfileError>>;
}

/// A host serving just one assistant, such as `noberro talk`.
impl ProfileChoice for ProfileEntry {
  fn list(&self) -> BoxFuture<'_, Result<ProfileState, ProfileError>> {
    Box::pin(async {
      Ok(ProfileState {
        active: Some(self.id.clone()),
        profiles: vec![self.clone()],
      })
    })
  }

  fn choose(&self, id: ProfileId) -> BoxFuture<'_, Result<ProfileState, ProfileError>> {
    if id == self.id {
      self.list()
    } else {
      Box::pin(async { Err(ProfileError::UnknownProfile) })
    }
  }
}
