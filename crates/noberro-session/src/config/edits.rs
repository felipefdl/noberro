//! Mutations shared by the desktop editors and the shortcut registrar.

use std::collections::BTreeMap;

use super::{
  ButtonConfig, Config, MAX_BUTTONS, McpServerConfig, Preset, ProfileConfig, ProfileId, WriterConfig, WriterId,
  WriterMode, WriterTemplate, new_id,
};
use crate::secrets::{CredentialEdits, keys};

/// An edit refused before changing the collection.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
  #[error("That profile no longer exists.")]
  /// The selected assistant was removed.
  ProfileMissing,
  /// The selected request was removed.
  #[error("That button no longer exists.")]
  ButtonMissing,
  /// No free slot remains.
  #[error("A profile can have up to three buttons. Delete one before adding another.")]
  ButtonLimit,
  #[error("That writer no longer exists.")]
  /// The selected writer was removed.
  WriterMissing,
  #[error("That connector no longer exists.")]
  /// The connector is no longer in this profile.
  ConnectorMissing,
  #[error("{0}")]
  /// Reason an input was rejected.
  Invalid(String),
}

/// Identity does not change when a row is renamed or moved.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShortcutTarget {
  /// Toggle assistant voice.
  Talk,
  /// Open assistant chat.
  Chat,
  /// Select the next assistant.
  NextProfile,
  /// Toggle the compact voice view.
  Orb,
  /// Run a spoken request on its active profile.
  Button {
    /// Owner of the button.
    profile: ProfileId,
    /// Stable identity within that profile.
    id: String,
  },
  /// Toggle agent monitoring for the active profile.
  Watch(ProfileId),
  /// Toggle microphone capture.
  Mute,
  /// Request a confirmed reset.
  NewConversation,
  /// Show conversation context.
  Context,
  /// Open Settings.
  Settings,
  /// Select an assistant and toggle voice.
  Profile(ProfileId),
  /// Open a writer or invoke the open writer's primary action.
  Writer {
    /// Stable identity, independent of the display name.
    id: WriterId,
    /// Starting mode, ignored when this writer is already open.
    mode: WriterMode,
  },
}

impl ShortcutTarget {
  /// Only these bindings can share a key across distinct profiles. Switch shortcuts are global.
  pub const fn scoped_profile(&self) -> Option<&ProfileId> {
    match self {
      Self::Button { profile, .. } | Self::Watch(profile) => Some(profile),
      _ => None,
    }
  }

  /// Fixed actions in Settings order.
  pub const FIXED: [Self; 8] = [
    Self::Talk,
    Self::Chat,
    Self::NextProfile,
    Self::Orb,
    Self::Mute,
    Self::NewConversation,
    Self::Context,
    Self::Settings,
  ];
}

fn unique_name<'a>(kind: &str, base: &str, others: impl Iterator<Item = &'a str>) -> Result<String, EditError> {
  if let Some(reason) = super::name_problem(kind, base, []) {
    return Err(EditError::Invalid(reason));
  }
  let taken: std::collections::HashSet<_> = others.map(|name| name.trim().to_lowercase()).collect();
  let mut name = base.trim().to_owned();
  let mut number = 1;
  while taken.contains(&name.to_lowercase()) {
    number += 1;
    let suffix = format!(" {number}");
    name = base.trim().chars().take(40 - suffix.len()).collect();
    name.push_str(&suffix);
  }
  Ok(name)
}

impl ProfileConfig {
  fn button_index(&self, id: &str) -> Result<usize, EditError> {
    self
      .buttons
      .iter()
      .position(|button| button.id == id)
      .ok_or(EditError::ButtonMissing)
  }

  fn validate_button(&self, index: Option<usize>, name: &str, instruction: &str) -> Result<(), EditError> {
    let others = self
      .buttons
      .iter()
      .enumerate()
      .filter(|(i, _)| Some(*i) != index)
      .map(|(_, b)| b.name.as_str());
    if let Some(reason) = super::name_problem("button", name, others) {
      return Err(EditError::Invalid(reason));
    }
    if instruction.trim().is_empty() {
      return Err(EditError::Invalid("Give the button an instruction.".to_owned()));
    }
    Ok(())
  }

  pub(super) fn validate_buttons(&self) -> Result<(), EditError> {
    if self.buttons.len() > MAX_BUTTONS {
      return Err(EditError::ButtonLimit);
    }
    for (index, button) in self.buttons.iter().enumerate() {
      super::load::validate_id("button", &button.id).map_err(EditError::Invalid)?;
      if self.buttons.iter().take(index).any(|other| other.id == button.id) {
        return Err(EditError::Invalid(
          "Each button needs a unique id within its profile.".to_owned(),
        ));
      }
      self.validate_button(Some(index), &button.name, &button.instruction)?;
    }
    Ok(())
  }
}

impl Config {
  /// Lookup by stable id, with no fallback.
  pub fn profile(&self, id: &ProfileId) -> Option<&ProfileConfig> {
    self.profiles.iter().find(|item| &item.id == id)
  }

  /// Resolve an editor target, refusing stale selections.
  pub fn profile_mut(&mut self, id: &ProfileId) -> Result<&mut ProfileConfig, EditError> {
    self
      .profiles
      .iter_mut()
      .find(|item| &item.id == id)
      .ok_or(EditError::ProfileMissing)
  }

  /// Add a uniquely named profile at the end of the list.
  pub fn add_profile(&mut self, template: Preset) -> Result<ProfileId, EditError> {
    self.insert_profile(ProfileConfig::preset_defaults(template))
  }

  fn insert_profile(&mut self, mut item: ProfileConfig) -> Result<ProfileId, EditError> {
    item.name = unique_name(
      "profile",
      &item.name,
      self.profiles.iter().map(|other| other.name.as_str()),
    )?;
    let id = item.id.clone();
    if self.profiles.is_empty() {
      self.active_profile = Some(id.clone());
    }
    self.profiles.push(item);
    Ok(id)
  }

  /// Duplicate settings and header values under fresh ids, never the token or shortcuts.
  pub fn duplicate_profile(&mut self, id: &ProfileId, edits: &mut CredentialEdits) -> Result<ProfileId, EditError> {
    let mut item = self.profile(id).ok_or(EditError::ProfileMissing)?.clone();
    item.id = ProfileId(new_id());
    item.shortcut.clear();
    item.herdr.watch_hotkey.clear();
    for button in &mut item.buttons {
      button.id = new_id();
      button.shortcut.clear();
    }
    for server in &mut item.connectors {
      let old = std::mem::replace(&mut server.id, new_id());
      for name in &server.headers {
        edits.copy(keys::mcp_header(&old, name), keys::mcp_header(&server.id, name));
      }
    }
    self.insert_profile(item)
  }

  /// Validate against siblings, ignoring case and surrounding whitespace.
  pub fn rename_profile(&mut self, id: &ProfileId, name: &str) -> Result<(), EditError> {
    let others = self
      .profiles
      .iter()
      .filter(|item| &item.id != id)
      .map(|item| item.name.as_str());
    if let Some(problem) = ProfileConfig::name_problem(name, others) {
      return Err(EditError::Invalid(problem));
    }
    name.trim().clone_into(&mut self.profile_mut(id)?.name);
    Ok(())
  }

  /// Remove the definition and stage revocation. Stop the actor before deleting its files.
  pub fn delete_profile(&mut self, id: &ProfileId, edits: &mut CredentialEdits) -> Result<(), EditError> {
    let index = self
      .profiles
      .iter()
      .position(|item| &item.id == id)
      .ok_or(EditError::ProfileMissing)?;
    let removed = self.profiles.remove(index);
    for server in &removed.connectors {
      edits.remove_headers(server);
    }
    edits.remove(keys::endpoint_token(id));
    if self.active_profile.as_ref() == Some(id) {
      self.active_profile = self.profiles.first().map(|item| item.id.clone());
    }
    Ok(())
  }

  /// Lookup by stable id, with no fallback.
  pub fn writer(&self, id: &WriterId) -> Option<&WriterConfig> {
    self.writers.iter().find(|item| &item.id == id)
  }

  /// Resolve an editor target, refusing stale selections.
  pub fn writer_mut(&mut self, id: &WriterId) -> Result<&mut WriterConfig, EditError> {
    self
      .writers
      .iter_mut()
      .find(|item| &item.id == id)
      .ok_or(EditError::WriterMissing)
  }

  /// Append a spoken request and return its stable id. Assign a shortcut with `set_shortcut`.
  pub fn add_button(&mut self, profile: &ProfileId, name: &str, instruction: &str) -> Result<String, EditError> {
    let item = self.profile_mut(profile)?;
    if item.buttons.len() >= MAX_BUTTONS {
      return Err(EditError::ButtonLimit);
    }
    item.validate_button(None, name, instruction)?;
    let id = new_id();
    item.buttons.push(ButtonConfig {
      id: id.clone(),
      name: name.trim().to_owned(),
      instruction: instruction.to_owned(),
      shortcut: String::new(),
    });
    Ok(id)
  }

  /// Edit the label and request, preserving the shortcut and position.
  pub fn update_button(
    &mut self,
    profile: &ProfileId,
    id: &str,
    name: &str,
    instruction: &str,
  ) -> Result<(), EditError> {
    let item = self.profile_mut(profile)?;
    let index = item.button_index(id)?;
    item.validate_button(Some(index), name, instruction)?;
    let button = item.buttons.get_mut(index).ok_or(EditError::ButtonMissing)?;
    name.trim().clone_into(&mut button.name);
    instruction.clone_into(&mut button.instruction);
    Ok(())
  }

  /// Remove the request and its shortcut.
  pub fn delete_button(&mut self, profile: &ProfileId, id: &str) -> Result<(), EditError> {
    let item = self.profile_mut(profile)?;
    let index = item.button_index(id)?;
    item.buttons.remove(index);
    Ok(())
  }

  /// Move a button to a zero-based position, preserving the order of its siblings.
  pub fn reorder_button(&mut self, profile: &ProfileId, id: &str, position: usize) -> Result<(), EditError> {
    let item = self.profile_mut(profile)?;
    let index = item.button_index(id)?;
    if position >= item.buttons.len() {
      return Err(EditError::Invalid("Choose a position in the button list.".to_owned()));
    }
    if index != position {
      let button = item.buttons.remove(index);
      item.buttons.insert(position, button);
    }
    Ok(())
  }

  /// Add a uniquely named writer from a template, without assigning shortcuts.
  pub fn add_writer(&mut self, template: WriterTemplate) -> Result<WriterId, EditError> {
    self.insert_writer(template.writer())
  }

  fn insert_writer(&mut self, mut item: WriterConfig) -> Result<WriterId, EditError> {
    item.name = unique_name(
      "writer",
      &item.name,
      self.writers.iter().map(|other| other.name.as_str()),
    )?;
    let id = item.id.clone();
    self.writers.push(item);
    Ok(id)
  }

  /// Duplicate settings without taking the original shortcuts.
  pub fn duplicate_writer(&mut self, id: &WriterId) -> Result<WriterId, EditError> {
    let mut item = self.writer(id).ok_or(EditError::WriterMissing)?.clone();
    item.id = WriterId(new_id());
    item.one_shot_hotkey.clear();
    item.discuss_hotkey.clear();
    self.insert_writer(item)
  }

  /// Validate against siblings, ignoring case and surrounding whitespace.
  pub fn rename_writer(&mut self, id: &WriterId, name: &str) -> Result<(), EditError> {
    let others = self
      .writers
      .iter()
      .filter(|item| &item.id != id)
      .map(|item| item.name.as_str());
    if let Some(problem) = WriterConfig::name_problem(name, others) {
      return Err(EditError::Invalid(problem));
    }
    name.trim().clone_into(&mut self.writer_mut(id)?.name);
    Ok(())
  }

  /// Remove the definition. The caller persists before cleaning up local state.
  pub fn delete_writer(&mut self, id: &WriterId) -> Result<(), EditError> {
    let index = self
      .writers
      .iter()
      .position(|item| &item.id == id)
      .ok_or(EditError::WriterMissing)?;
    self.writers.remove(index);
    Ok(())
  }

  /// Change the active assistant without reordering the list.
  pub fn activate(&mut self, id: &ProfileId) -> Result<(), EditError> {
    self.profile(id).ok_or(EditError::ProfileMissing)?;
    self.active_profile = Some(id.clone());
    Ok(())
  }

  /// Add or edit a connector, rejecting stale sheets. Omitted or blank values keep existing credentials.
  pub fn put_connector(
    &mut self,
    profile: &ProfileId,
    original: Option<&McpServerConfig>,
    server: McpServerConfig,
    headers: BTreeMap<String, String>,
    edits: &mut CredentialEdits,
  ) -> Result<(), EditError> {
    if server.id.trim().is_empty() || server.id.contains('/') {
      return Err(EditError::Invalid(
        "The connector needs an id without slashes.".to_owned(),
      ));
    }
    if self
      .profiles
      .iter()
      .any(|p| &p.id != profile && p.connectors.iter().any(|s| s.id == server.id))
    {
      return Err(EditError::Invalid(
        "Another profile already uses this connector id.".to_owned(),
      ));
    }
    let connectors = &mut self.profile_mut(profile)?.connectors;
    if connectors.iter().find(|item| item.id == server.id) != original {
      return Err(EditError::Invalid(
        "This connector changed in the file. Reopen it to see those changes.".into(),
      ));
    }
    let others = connectors
      .iter()
      .filter(|item| item.id != server.id)
      .map(|item| item.label.as_str());
    if let Some(problem) = McpServerConfig::label_problem(&server.label, others) {
      return Err(EditError::Invalid(problem));
    }
    if let Some(old) = original {
      for name in &old.headers {
        if !server.headers.contains(name) {
          edits.remove(keys::mcp_header(&old.id, name));
        }
      }
    }
    for (name, value) in headers {
      if server.headers.contains(&name) && !value.is_empty() {
        edits.set(keys::mcp_header(&server.id, &name), value);
      }
    }
    if let Some(existing) = connectors.iter_mut().find(|item| item.id == server.id) {
      *existing = server;
    } else {
      connectors.push(server);
    }
    Ok(())
  }

  /// Turn a connector on or off without changing its grants or credentials.
  pub fn set_connector_enabled(&mut self, profile: &ProfileId, id: &str, enabled: bool) -> Result<(), EditError> {
    let connectors = &mut self.profile_mut(profile)?.connectors;
    let server = connectors
      .iter_mut()
      .find(|item| item.id == id)
      .ok_or(EditError::ConnectorMissing)?;
    server.enabled = enabled;
    Ok(())
  }

  /// Remove one connector and stage deletion of its credentials.
  pub fn delete_connector(
    &mut self,
    profile: &ProfileId,
    id: &str,
    edits: &mut CredentialEdits,
  ) -> Result<(), EditError> {
    let connectors = &mut self.profile_mut(profile)?.connectors;
    let index = connectors
      .iter()
      .position(|item| item.id == id)
      .ok_or(EditError::ConnectorMissing)?;
    edits.remove_headers(&connectors.remove(index));
    Ok(())
  }

  /// Enumerate every binding, including unassigned shortcuts.
  pub fn shortcuts(&self) -> impl Iterator<Item = (ShortcutTarget, &str)> {
    use ShortcutTarget as Target;
    [
      (Target::Talk, self.hotkey.as_str()),
      (Target::Chat, self.app.chat_hotkey.as_str()),
      (Target::NextProfile, self.app.profile_hotkey.as_str()),
      (Target::Orb, self.app.orb_hotkey.as_str()),
      (Target::Mute, self.app.mute_hotkey.as_str()),
      (Target::NewConversation, self.app.new_conversation_hotkey.as_str()),
      (Target::Context, self.app.context_hotkey.as_str()),
      (Target::Settings, self.app.settings_hotkey.as_str()),
    ]
    .into_iter()
    .chain(self.profiles.iter().flat_map(|p| {
      [
        (Target::Profile(p.id.clone()), p.shortcut.as_str()),
        (Target::Watch(p.id.clone()), p.herdr.watch_hotkey.as_str()),
      ]
      .into_iter()
      .chain(p.buttons.iter().map(|button| {
        (
          Target::Button {
            profile: p.id.clone(),
            id: button.id.clone(),
          },
          button.shortcut.as_str(),
        )
      }))
    }))
    .chain(self.writers.iter().flat_map(|w| {
      [WriterMode::OneShot, WriterMode::Discuss].map(|mode| (Target::Writer { id: w.id.clone(), mode }, w.hotkey(mode)))
    }))
  }

  /// Set a validated binding, or clear it with an empty string.
  pub fn set_shortcut(&mut self, target: &ShortcutTarget, value: String) -> Result<(), EditError> {
    use ShortcutTarget as Target;
    let slot = match target {
      Target::Talk => &mut self.hotkey,
      Target::Chat => &mut self.app.chat_hotkey,
      Target::NextProfile => &mut self.app.profile_hotkey,
      Target::Orb => &mut self.app.orb_hotkey,
      Target::Button { profile, id } => {
        let item = self.profile_mut(profile)?;
        &mut item
          .buttons
          .iter_mut()
          .find(|button| &button.id == id)
          .ok_or(EditError::ButtonMissing)?
          .shortcut
      }
      Target::Watch(profile) => &mut self.profile_mut(profile)?.herdr.watch_hotkey,
      Target::Mute => &mut self.app.mute_hotkey,
      Target::NewConversation => &mut self.app.new_conversation_hotkey,
      Target::Context => &mut self.app.context_hotkey,
      Target::Settings => &mut self.app.settings_hotkey,
      Target::Profile(id) => &mut self.profile_mut(id)?.shortcut,
      Target::Writer {
        id,
        mode: WriterMode::OneShot,
      } => &mut self.writer_mut(id)?.one_shot_hotkey,
      Target::Writer {
        id,
        mode: WriterMode::Discuss,
      } => &mut self.writer_mut(id)?.discuss_hotkey,
    };
    *slot = value;
    Ok(())
  }
}
