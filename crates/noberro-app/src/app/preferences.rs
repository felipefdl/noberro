//! Settings destinations and transactions shared by the menu, the panel and Settings.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::{App, Context, Entity};
use noberro_agents::Programs;
use noberro_session::profile::{ReferenceTool, RoleTools, generate_role, prepare_role};
use noberro_session::{Config, EditError, ProfileConfig, ProfileId, RouteInfo, ShortcutTarget, WriterId};
use tokio::task::JoinHandle;

use super::AppModel;
pub use super::sharing::{EndpointStatus, no_tools_reason};
use crate::hotkey::HotkeyError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsTarget {
  Profile { id: ProfileId, tab: ProfileTab },
  Button { profile: ProfileId, id: String },
  Herdr(ProfileId),
  Writer { id: WriterId, tab: WriterTab },
  App(AppPage),
  ApiKey(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileTab {
  General,
  Instructions,
  Buttons,
  Voice,
  Connectors,
  ExternalApps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriterTab {
  Writer,
  Model,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppPage {
  General,
  Audio,
  Shortcuts,
  ApiKeys,
  Devices,
  About,
}

pub fn open_settings(model: Entity<AppModel>, target: SettingsTarget, cx: &mut App) {
  cx.defer(move |cx| crate::settings::open(model, target, cx));
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleProposal {
  pub profile: ProfileId,
  pub revision: u64,
  pub text: String,
  pub connectors: Vec<String>,
  pub picks: Vec<ReferenceTool>,
  pub warnings: Vec<String>,
}

#[derive(Default)]
pub(super) struct RoleRevisions {
  sequence: u64,
  revisions: HashMap<ProfileId, u64>,
}

impl RoleRevisions {
  pub(super) fn update(&mut self, old: &Config, new: &Config) {
    self.revisions.retain(|id, _| new.profile(id).is_some());
    for profile in &new.profiles {
      if old
        .profile(&profile.id)
        .is_none_or(|before| role_changed(before, profile))
      {
        self.invalidate(&profile.id);
      }
    }
  }

  pub(super) fn invalidate(&mut self, id: &ProfileId) {
    self.sequence += 1;
    self.revisions.insert(id.clone(), self.sequence);
  }
}

fn role_changed(before: &ProfileConfig, after: &ProfileConfig) -> bool {
  before.role != after.role
    || before.role_connectors != after.role_connectors
    || before.template != after.template
    || before.screen != after.screen
    || before.herdr != after.herdr
    || before.connectors != after.connectors
}

impl AppModel {
  pub fn request_programs(&self, id: &ProfileId) -> Result<JoinHandle<Programs>, String> {
    let profile = self
      .applied
      .profile(id)
      .ok_or_else(|| EditError::ProfileMissing.to_string())?;
    #[cfg(debug_assertions)]
    if crate::demo::active() {
      return Ok(self.controller.spawn(async {
        Programs {
          names: vec!["Studio".into()],
          error: None,
        }
      }));
    }
    let agents = profile.herdr.tools();
    Ok(self.controller.spawn(async move { agents.programs().await }))
  }

  pub fn active_profile_id(&self) -> Option<&ProfileId> {
    self.applied.active().map(|profile| &profile.id)
  }

  pub fn route(&self) -> Option<RouteInfo> {
    crate::controller::route_info(&self.applied, self.route_generation)
  }

  pub fn has_key(&self, provider: &str) -> Option<bool> {
    self.keys_loaded.then(|| self.keyed.contains(&provider))
  }

  pub fn watching(&self, cx: &App) -> bool {
    self.applied.active().is_some_and(|profile| profile.herdr.enabled) && self.state.read(cx).watching()
  }

  pub fn hotkey_error(&self, target: &ShortcutTarget) -> Option<&HotkeyError> {
    self.hotkey_errors.get(target)
  }

  pub fn set_shortcut(&mut self, target: &ShortcutTarget, value: String, cx: &mut Context<Self>) -> Result<(), String> {
    self.edit(|config| config.set_shortcut(target, value), cx)
  }

  pub fn activate(&mut self, id: &ProfileId, cx: &mut Context<Self>) -> Result<(), String> {
    self.follow_file(cx);
    if self.active_profile_id() == Some(id) {
      return Ok(());
    }
    self.edit_current(|config| config.activate(id), cx)
  }

  pub fn role_revision(&self, id: &ProfileId) -> Option<u64> {
    self
      .applied
      .profile(id)
      .map(|_| self.roles.revisions.get(id).copied().unwrap_or_default())
  }

  pub fn reference_tools(&self, id: &ProfileId) -> JoinHandle<RoleTools> {
    #[cfg(debug_assertions)]
    if crate::demo::active() {
      return self.controller.spawn(async { RoleTools::default() });
    }
    let config = self.applied.clone();
    let id = id.clone();
    let secrets = self.controller.secrets();
    self.controller.spawn(async move {
      let Some(profile) = config.profile(&id) else {
        return RoleTools::default();
      };
      let sources = Arc::new(noberro_session::tools::DefaultSources::new(Arc::new(
        noberro_session::provider::BuiltinProviders,
      )));
      prepare_role(&config, profile, &[], secrets, sources).await
    })
  }

  pub fn request_role(
    &self,
    id: &ProfileId,
    brief: String,
    mut picks: Vec<ReferenceTool>,
  ) -> Result<JoinHandle<Result<RoleProposal, String>>, String> {
    #[cfg(debug_assertions)]
    if crate::demo::active() {
      return Err("Role generation is unavailable in the demo.".into());
    }
    let revision = self
      .role_revision(id)
      .ok_or_else(|| EditError::ProfileMissing.to_string())?;
    let profile = id.clone();
    let config = self.applied.clone();
    let secrets = self.controller.secrets();
    Ok(self.controller.spawn(async move {
      let assistant = config
        .profile(&profile)
        .ok_or_else(|| EditError::ProfileMissing.to_string())?;
      let providers = Arc::new(noberro_session::provider::BuiltinProviders);
      let sources = Arc::new(noberro_session::tools::DefaultSources::new(providers.clone()));
      let listed = prepare_role(&config, assistant, &picks, secrets.clone(), sources).await;
      picks.retain(|pick| listed.tools.iter().any(|tool| tool.reference.as_ref() == Some(pick)));
      let text = generate_role(
        assistant,
        brief.trim(),
        &listed.tools,
        &listed.references,
        secrets,
        providers,
      )
      .await?;
      if text.trim().is_empty() {
        return Err("The provider returned an empty role. Try again.".to_owned());
      }
      let connectors = assistant
        .connectors
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.label.clone())
        .collect();
      Ok(RoleProposal {
        profile,
        revision,
        text,
        connectors,
        picks,
        warnings: listed.warnings,
      })
    }))
  }

  pub fn use_role(&mut self, proposal: &RoleProposal, cx: &mut Context<Self>) -> Result<(), String> {
    self.follow_file(cx);
    if self.role_revision(&proposal.profile) != Some(proposal.revision) {
      return Err("The role or tools changed. Generate a new role to include those changes.".to_owned());
    }
    self.edit_current(
      |config| {
        let profile = config.profile_mut(&proposal.profile)?;
        profile.role = Some(proposal.text.clone());
        profile.role_connectors = Some(proposal.connectors.clone());
        Ok(())
      },
      cx,
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn role_revisions_reject_aba_and_track_only_owned_connector_changes() {
    let mut config = Config::default();
    let id = config.active().unwrap().id.clone();
    let mut server = noberro_session::config::McpServerConfig::new();
    server.label = "studio".into();
    let mut revisions = RoleRevisions::default();
    let mut updated = config.clone();
    let other = updated.add_profile(noberro_session::Preset::General).unwrap();
    updated.profile_mut(&other).unwrap().connectors.push(server);
    revisions.update(&config, &updated);
    assert!(!revisions.revisions.contains_key(&id));
    config = updated.clone();
    let mut server = noberro_session::config::McpServerConfig::new();
    server.label = "studio".into();
    updated.profile_mut(&id).unwrap().connectors.push(server);
    revisions.update(&config, &updated);
    let assigned = revisions.revisions.get(&id).copied().unwrap();
    config = updated.clone();
    updated.profile_mut(&id).unwrap().connectors[0].label = "mail".into();
    revisions.update(&config, &updated);
    let renamed = revisions.revisions.get(&id).copied().unwrap();
    assert_ne!(assigned, renamed);
    config = updated.clone();
    updated.profile_mut(&id).unwrap().role = Some("Summarize messages.".into());
    revisions.update(&config, &updated);
    revisions.update(&updated, &config);
    assert_ne!(revisions.revisions.get(&id), Some(&renamed));
  }
}
