//! The app on the main thread: it folds session events into [`AppState`], keeps the tray, the shortcut, and the panel
//! in step with it, turns clicks, menu choices, and shortcut presses into session commands, and owns the settings.

pub mod preferences;
mod sharing;

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui_kit::{AppContext as _, Context, Entity, Task};
use noberro_remote::{ProfileError, SpeedError, SpeedState, TailcatStatus};
use noberro_session::config::{AgentDelivery, Speed};
use noberro_session::secrets::CredentialEdits;
use noberro_session::{
  AgentNotification, CHAT_LINES, Config, ConfigError, EditError, Phase, ProfileId, SessionEvent, ShortcutTarget,
  WriterId, WriterMode, WriterPhase, provider,
};
use tokio::sync::mpsc;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

use crate::chat;
use crate::context;
use crate::controller::{Controller, UiEvent, WriterEvent};
use crate::hotkey::{self, HotkeyError, Hotkeys};
use crate::hud::Hud;
use crate::media::Media;
use crate::platform::{self, NotificationAction, Notifications};
use crate::settings;
use crate::state::{AppState, Changes, Update};
use crate::tray::{MenuAction, Tray};
use preferences::{SettingsTarget, open_settings};

/// How often the config file is checked for outside edits.
const CONFIG_POLL: Duration = Duration::from_secs(2);
/// The panel closes the moment a session ends.
const HUD_LINGER: Duration = Duration::ZERO;
/// How long the panel stays after an error, so it can be read.
const HUD_LINGER_ERROR: Duration = Duration::from_secs(3);
/// The confirmation shared by every New conversation action.
const RESET_TITLE: &str = "Start a new conversation?";
const RESET_DETAIL: &str =
  "This clears the saved messages and memory of this conversation on all your devices. You cannot undo it.";

/// The running app.
pub struct AppModel {
  token_errors: HashSet<ProfileId>,
  endpoint: Option<Result<SocketAddr, String>>,
  /// The settings the session, the shortcut, the endpoint, and the panel run with.
  applied: Config,
  writers: WriterActivity,
  file: ConfigFile,
  state: Entity<AppState>,
  hud: Entity<Hud>,
  draft: Entity<chat::Draft>,
  drafts: HashMap<String, Entity<chat::Draft>>,
  controller: Controller,
  notifications: Notifications,
  banners: Banners,
  watches: HashMap<String, bool>,
  tray: Option<Tray>,
  hotkeys: Option<Hotkeys>,
  /// Why a shortcut in the applied settings is not active.
  hotkey_errors: HashMap<ShortcutTarget, HotkeyError>,
  /// The shortcut is released while Settings records a new one.
  hotkey_paused: bool,
  /// The built-in providers with an API key, as last read.
  keyed: Vec<&'static str>,
  keys_loaded: bool,
  route_generation: u64,
  roles: preferences::RoleRevisions,
  /// Which start of the paired-device listener the latest reports belong to.
  remote_generation: u64,
  remote_status: RemoteStatus,
  tailcat_status: TailcatStatus,
  /// Pauses other apps' media while a conversation is open (`[app] pause_media`).
  media: Media,
  tasks: Vec<Task<()>>,
}

impl AppModel {
  pub fn new(config: Config, controller: Controller, media: Media, cx: &mut Context<Self>) -> Self {
    let config_path = Config::path();
    #[cfg(debug_assertions)]
    let demo = crate::demo::active();
    let state = cx.new(|_| AppState::new());
    let model = cx.weak_entity();
    let hud = cx.new(|_| Hud::new(state.clone(), model));
    Self {
      file: ConfigFile {
        stamp: modified(&config_path),
        path: config_path,
        writable: true,
        #[cfg(debug_assertions)]
        demo,
      },
      token_errors: HashSet::new(),
      endpoint: None,
      applied: config,
      writers: WriterActivity::default(),
      state,
      hud,
      draft: cx.new(|_| chat::Draft::default()),
      drafts: HashMap::new(),
      notifications: controller.notifications(),
      banners: Banners::default(),
      watches: HashMap::new(),
      controller,
      tray: None,
      hotkeys: None,
      hotkey_errors: HashMap::new(),
      hotkey_paused: false,
      keyed: Vec::new(),
      keys_loaded: false,
      route_generation: 0,
      roles: preferences::RoleRevisions::default(),
      remote_generation: 0,
      remote_status: RemoteStatus::Off,
      tailcat_status: TailcatStatus::Off,
      media,
      tasks: Vec::new(),
    }
  }

  /// Adds the tray item, registers the shortcut, serves the endpoint, and starts handling `events`.
  pub fn start(&mut self, mut events: mpsc::UnboundedReceiver<UiEvent>, cx: &mut Context<Self>) {
    #[cfg(target_os = "macos")]
    if crate::updater::enabled() {
      self.state.update(cx, |state, _| state.update = Update::Idle);
    }
    match Tray::new(self.state.read(cx)) {
      Ok(tray) => self.tray = Some(tray),
      Err(error) => tracing::error!(%error, "could not add the menu bar item"),
    }
    self.controller.check_keys();
    match Hotkeys::new() {
      Ok(hotkeys) => self.hotkeys = Some(hotkeys),
      Err(error) => self.notice(error.to_string(), cx),
    }
    self.register_hotkey(cx);
    self.restart_remote(cx);
    self.tasks.push(cx.spawn(async move |this, cx| {
      while let Some(event) = events.recv().await {
        if this.update(cx, |model, cx| model.handle(event, cx)).is_err() {
          return;
        }
      }
    }));
    self.tasks.push(cx.spawn(async move |this, cx| {
      loop {
        cx.background_executor().timer(CONFIG_POLL).await;
        if this.update(cx, Self::follow_file).is_err() {
          return;
        }
      }
    }));
  }

  /// The last applied settings.
  pub const fn config(&self) -> &Config {
    &self.applied
  }

  /// Merge the edit into the latest file, then apply it only after a successful save.
  pub fn edit<T>(
    &mut self,
    edit: impl FnOnce(&mut Config) -> Result<T, EditError>,
    cx: &mut Context<Self>,
  ) -> Result<T, String> {
    self.follow_file(cx);
    self.edit_current(edit, cx)
  }

  fn edit_current<T>(
    &mut self,
    edit: impl FnOnce(&mut Config) -> Result<T, EditError>,
    cx: &mut Context<Self>,
  ) -> Result<T, String> {
    self.transaction(|config, _| edit(config), cx)
  }

  /// Stage credential changes alongside their definitions. Neither goes live unless both saves succeed.
  pub fn edit_credentials<T>(
    &mut self,
    edit: impl FnOnce(&mut Config, &mut CredentialEdits) -> Result<T, EditError>,
    cx: &mut Context<Self>,
  ) -> Result<T, String> {
    self.follow_file(cx);
    self.transaction(edit, cx)
  }

  fn transaction<T>(
    &mut self,
    edit: impl FnOnce(&mut Config, &mut CredentialEdits) -> Result<T, EditError>,
    cx: &mut Context<Self>,
  ) -> Result<T, String> {
    if !self.writable() {
      return Err("Settings are read-only. Check the settings file for errors.".to_owned());
    }
    let mut candidate = self.applied.clone();
    let mut credentials = CredentialEdits::default();
    let result = edit(&mut candidate, &mut credentials).map_err(|error| error.to_string())?;
    if candidate != self.applied || !credentials.is_empty() {
      self.pause_hotkey(false, cx);
      if credentials.is_empty() {
        hotkey::save_edit(self.hotkeys.as_mut(), &self.applied, &candidate, || {
          self.file.save(&candidate)
        })?;
        self.apply(candidate, true, cx);
      } else {
        let _guard = self
          .controller
          .credentials()
          .try_lock_owned()
          .map_err(|_| "Wait for the current token change to finish.".to_owned())?;
        let affected = candidate
          .profiles
          .iter()
          .filter(|p| {
            self
              .applied
              .profile(&p.id)
              .is_some_and(|old| old.connectors == p.connectors)
              && p.connectors.iter().any(|server| credentials.touches_connector(server))
          })
          .map(|p| p.id.clone())
          .collect::<Vec<_>>();
        let config = Arc::new(candidate);
        hotkey::save_edit(self.hotkeys.as_mut(), &self.applied, &config, || {
          let path = self.file.path.clone();
          let config = Arc::clone(&config);
          let secrets = self.controller.secrets();
          let work = self.controller.spawn_blocking(move || {
            credentials.commit(secrets.as_ref(), || {
              config
                .save_to(&path)
                .map_err(|error| format!("Could not save the settings: {error}"))?;
              Ok(modified(&path))
            })
          });
          self.file.stamp = self.controller.finish_save(work)?;
          Ok(())
        })?;
        self.apply(Arc::unwrap_or_clone(config), true, cx);
        for id in affected {
          self.roles.invalidate(&id);
          self.controller.refresh_tools(id);
        }
      }
    }
    Ok(result)
  }

  /// The settings file can be saved to. Off while it has an error, so its text is never replaced.
  pub const fn writable(&self) -> bool {
    #[cfg(debug_assertions)]
    if self.file.demo {
      return false;
    }
    self.file.writable
  }

  /// The session's helpers on tokio.
  pub const fn controller(&self) -> &Controller {
    &self.controller
  }

  /// Reads again which providers have an API key, after Settings saved or removed one.
  pub fn refresh_keys(&self) {
    self.controller.check_keys();
  }

  /// Whether paired devices can connect, and where.
  pub const fn remote_status(&self) -> &RemoteStatus {
    &self.remote_status
  }

  /// The optional iPhone route, independent of direct access.
  pub const fn tailcat_status(&self) -> TailcatStatus {
    self.tailcat_status
  }

  /// What the session is doing.
  pub const fn state(&self) -> &Entity<AppState> {
    &self.state
  }

  /// Releases the shortcuts while Settings records a new one, so pressing an old one reaches the window; `false`
  /// registers them again.
  pub fn pause_hotkey(&mut self, paused: bool, cx: &mut Context<Self>) {
    if self.hotkey_paused == paused {
      return;
    }
    self.hotkey_paused = paused;
    if paused {
      if let Some(hotkeys) = &mut self.hotkeys {
        hotkeys.clear();
      }
    } else {
      self.register_hotkey(cx);
    }
  }

  fn handle(&mut self, event: UiEvent, cx: &mut Context<Self>) {
    match event {
      #[cfg(debug_assertions)]
      UiEvent::Session(event) => self.session_event(&event, cx),
      UiEvent::ProfileEvent { profile, event } => self.profile_event(&profile, event, cx),
      UiEvent::Notification(action, id) => self.notification_action(action, id, cx),
      UiEvent::Tray(event) => self.tray_event(&event, cx),
      UiEvent::Menu(event) => match Tray::action(event.id()) {
        Some(MenuAction::Talk) => self.toggle(cx),
        Some(MenuAction::StartVoice) => {
          if !self.state.read(cx).phase.is_active() {
            self.start_voice();
          }
        }
        Some(MenuAction::EndVoice) => self.end_voice(cx),
        Some(MenuAction::Chat) => self.show_chat(cx),
        Some(MenuAction::ToggleOrb) => self.toggle_orb(cx),
        Some(MenuAction::Watch) => self.toggle_watch(cx),
        Some(MenuAction::Mute) => self.toggle_mute(cx),
        Some(MenuAction::Settings) => open_settings(cx.entity(), settings::last_target(&self.applied, cx), cx),
        Some(MenuAction::Update) => self.restart_to_update(cx),
        Some(MenuAction::Quit) => self.request_quit(false, cx),
        None => self.choose_menu_item(event.id()),
      },
      UiEvent::Hotkey(event) => {
        if let Some(target) = self.hotkeys.as_ref().and_then(|hotkeys| hotkeys.pressed(event)) {
          self.shortcut(target, cx);
        }
      }
      UiEvent::Writer(id, mode) => self.controller.writer(id, mode, &self.applied),
      UiEvent::Profile { id, talk } => self.select_profile(&id, talk, cx),
      UiEvent::Writing(event) => {
        if self.writers.observe(&event) {
          self.refresh_tray(cx);
        }
        if matches!(event, WriterEvent::Opened(..)) && self.state.read(cx).watching() {
          self.notifications.request_permission();
        }
        let hud = self.hud.clone();
        cx.defer(move |cx| hud.update(cx, |hud, cx| hud.writing(event, cx)));
      }
      UiEvent::NeedsKey(provider) => {
        let name = provider::info(&provider).map_or(provider.as_str(), |info| info.name);
        self.sync_hud(cx);
        self.notice(format!("Add your {name} API key in Settings."), cx);
        open_settings(cx.entity(), SettingsTarget::ApiKey(provider), cx);
        self.controller.check_keys();
      }
      UiEvent::Keys(keyed) => {
        self.keys_loaded = true;
        self.keyed = keyed;
        cx.notify();
      }
      UiEvent::Notice(text) => self.notice(text, cx),
      UiEvent::Endpoint { bind, listening } => self.listener_changed(bind, Some(listening), cx),
      UiEvent::EndpointStopped(bind) => self.listener_changed(bind, None, cx),
      UiEvent::TokenAccess { id, ok } => {
        if ok {
          self.token_errors.remove(&id);
        } else if self
          .applied
          .profile(&id)
          .is_some_and(|profile| profile.endpoint.enabled)
        {
          self.token_errors.insert(id);
        }
        cx.notify();
      }
      #[cfg(target_os = "macos")]
      UiEvent::Update(update) => self.set_update(update, cx),
      UiEvent::Remote { generation, listening } => {
        if generation == self.remote_generation {
          self.remote_status = match listening {
            Ok(address) => RemoteStatus::Listening(address),
            Err(error) => {
              let bind = self.applied.remote.bind;
              self.notice(format!("Paired devices cannot connect on {bind}: {error}"), cx);
              RemoteStatus::Failed(error)
            }
          };
          cx.notify();
        }
      }
      UiEvent::Tailcat { generation, status } => {
        if generation == self.remote_generation {
          self.tailcat_status = status;
          cx.notify();
        }
      }
      UiEvent::Profiles { choice, reply } => self.device_profiles(choice, reply, cx),
      UiEvent::Speed { change, reply } => {
        // A device that went away no longer waits for the answer.
        let _ = reply.send(self.device_speed(change, cx));
      }
    }
  }

  fn choose_menu_item(&self, item: &tray_icon::menu::MenuId) {
    if let Some(id) = Tray::writer(item) {
      let id = WriterId::from(id);
      self.controller.choose_writer(id.clone(), self.writers.mode(&id));
    } else if let Some(id) = Tray::profile(item) {
      self.controller.choose_profile(id.into(), false);
    } else if let Some((profile, id)) = Tray::button(item) {
      self.controller.run_button(profile.into(), id.to_owned());
    }
  }

  fn listener_changed(
    &mut self,
    bind: SocketAddr,
    listening: Option<Result<SocketAddr, String>>,
    cx: &mut Context<Self>,
  ) {
    if self.applied.endpoint.bind == bind {
      self.endpoint = listening;
      cx.notify();
    }
  }

  fn tray_event(&self, event: &TrayIconEvent, cx: &mut Context<Self>) {
    let TrayIconEvent::Click {
      button, button_state, ..
    } = event
    else {
      return;
    };
    if matches!((button, button_state), (MouseButton::Left, MouseButtonState::Up))
      && self.applied.active().is_some()
      && self.writers.open.is_none()
    {
      self.toggle(cx);
    }
  }

  fn shortcut(&mut self, which: ShortcutTarget, cx: &mut Context<Self>) {
    match which {
      ShortcutTarget::Writer { id, mode } => self.controller.choose_writer(id, mode),
      ShortcutTarget::Profile(id) => self.controller.choose_profile(id, true),
      ShortcutTarget::Mute => self.toggle_mute(cx),
      ShortcutTarget::Settings => open_settings(cx.entity(), settings::last_target(&self.applied, cx), cx),
      _ if self.applied.active().is_none() => {}
      ShortcutTarget::Talk => self.toggle(cx),
      ShortcutTarget::NextProfile => {
        if let Some(event) = next_profile(&self.applied) {
          self.handle(event, cx);
        } else {
          self.hud.update(cx, |hud, cx| hud.show_profiles(1, cx));
        }
      }
      ShortcutTarget::Chat => self.show_chat(cx),
      ShortcutTarget::Orb => self.toggle_orb(cx),
      ShortcutTarget::Button { profile, id } => self.controller.run_button(profile, id),
      ShortcutTarget::Watch(profile) => {
        if self.active_profile_id() == Some(&profile) {
          self.toggle_watch(cx);
        }
      }
      ShortcutTarget::NewConversation => self.confirm_reset(cx),
      ShortcutTarget::Context => context::open(cx.entity(), cx),
    }
  }

  fn profile_event(&mut self, profile: &str, event: SessionEvent, cx: &mut Context<Self>) {
    if self.active_profile_id().is_some_and(|id| id.as_str() == profile) {
      self.session_event(&event, cx);
    } else if self.applied.profiles.iter().any(|p| p.id.as_str() == profile) {
      match event {
        SessionEvent::AgentNotification(update) => self.notifications.post(&self.banners.record(profile, &update)),
        SessionEvent::NotificationsCleared => self.banners.clear(profile),
        SessionEvent::Watch(on) => {
          self.watches.insert(profile.to_owned(), on);
        }
        _ => {}
      }
    }
  }

  fn session_event(&mut self, event: &SessionEvent, cx: &mut Context<Self>) {
    let (changes, was_active, active) = self.state.update(cx, |state, cx| {
      let was_active = state.phase.is_active();
      let changes = state.apply(event);
      if let SessionEvent::AgentNotification(update) = event
        && self.hud.read(cx).chat_visible()
      {
        state.open_update(update.id);
      }
      if changes != Changes::default() {
        cx.notify();
      }
      (changes, was_active, state.phase.is_active())
    });
    self.media.follow(was_active, active, self.applied.app.pause_media);
    if changes.phase {
      self.sync_hud(cx);
    }
    if changes.tray() {
      self.refresh_tray(cx);
    }
    match event {
      SessionEvent::Watch(true) if changes.menu => self.request_notifications(),
      SessionEvent::AgentNotification(update) => {
        let Some(profile) = self.applied.active() else { return };
        let banner = self.banners.record(profile.id.as_str(), update);
        self.notifications.post(&banner);
      }
      SessionEvent::NotificationsCleared => {
        if let Some(profile) = self.applied.active() {
          self.banners.clear(profile.id.as_str());
        }
        self.notifications.clear();
      }
      _ => {}
    }
  }

  fn request_notifications(&self) {
    if self
      .applied
      .active()
      .is_some_and(|profile| profile.herdr.delivery != AgentDelivery::Speech)
    {
      self.notifications.request_permission();
    }
  }

  fn notification_action(&mut self, action: NotificationAction, token: u64, cx: &mut Context<Self>) {
    let Some((_, profile, update)) = self.banners.entries.iter().find(|(key, _, _)| *key == token).cloned() else {
      return;
    };
    let profile = ProfileId(profile);
    if self.active_profile_id() != Some(&profile) {
      self.select_profile(&profile, false, cx);
    }
    let Some(selected) = self.applied.active().filter(|p| p.id == profile) else {
      return;
    };
    let id = update.id;
    let opened = self.state.update(cx, |state, _| {
      if state.notification(id).is_none() {
        state.apply(&SessionEvent::AgentNotification(update));
      }
      let Some(update) = state.open_update(id) else {
        return false;
      };
      match action {
        NotificationAction::Chat => state.chat_target = Some(id),
        NotificationAction::ShowAgent => {
          if let Some(agent) = &update.agent
            && let Some(resolved) = self.applied.resolve(&profile)
          {
            self.controller.show_agent(resolved.herdr_app(), agent.clone());
          }
        }
        NotificationAction::Talk => self.controller.talk(&selected.provider, Some(update.clone())),
      }
      true
    });
    if opened {
      if matches!(action, NotificationAction::Chat) {
        self.show_chat(cx);
      } else {
        self.refresh_tray(cx);
      }
    }
  }

  /// A paired device's assistants, after switching to `choice` when there is one. The switch goes through
  /// [`AppModel::activate`], as the menu's does.
  fn device_profiles(
    &mut self,
    choice: Option<ProfileId>,
    reply: crate::controller::ProfileReply,
    cx: &mut Context<Self>,
  ) {
    if let Some(id) = choice {
      if let Err(error) = self.activate(&id, cx) {
        let failure = if self.applied.profile(&id).is_none() {
          ProfileError::UnknownProfile
        } else {
          ProfileError::Failed(error)
        };
        // A device that went away no longer waits for the answer.
        let _ = reply.send(Err(failure));
        return;
      }
    } else {
      self.follow_file(cx);
    }
    self.controller.device_profiles(reply);
  }

  /// A paired device's speaking speed: the applied one, after `change` when there is one. A change goes through
  /// [`AppModel::edit`]'s path, as the Settings menu's speed row does, and fails when the settings could not be saved.
  fn device_speed(
    &mut self,
    change: Option<(ProfileId, String, Speed)>,
    cx: &mut Context<Self>,
  ) -> Result<SpeedState, SpeedError> {
    self.follow_file(cx);
    let profile = self.applied.active().ok_or(SpeedError::NoAssistant)?;
    if let Some((id, provider, speed)) = change {
      if id != profile.id || provider != profile.provider {
        return Err(SpeedError::StaleRoute);
      }
      if !SpeedState::of(profile).adjustable {
        return Err(SpeedError::NotAdjustable);
      }
      self
        .edit_current(
          |config| {
            config
              .profile_mut(&id)?
              .providers
              .entry(provider)
              .or_insert_with_key(|id| noberro_session::config::ProviderSettings::default_for(id))
              .speed = speed;
            Ok(())
          },
          cx,
        )
        .map_err(SpeedError::Failed)?;
    }
    self.applied.active().map(SpeedState::of).ok_or(SpeedError::NoAssistant)
  }

  /// Mark updates read only once the panel has opened. A banner targets its own report;
  /// opening Chat directly starts at the first unread one.
  pub fn chat_opened(&mut self, cx: &mut Context<Self>) -> Option<u64> {
    let target = self.state.update(cx, |state, _| {
      let first_unread = state.mark_all_read();
      state.chat_target.take().or(first_unread)
    });
    if target.is_some() {
      self.refresh_tray(cx);
    }
    target
  }

  /// Defer until both the model and the window that sent the click are available again.
  pub fn show_chat(&self, cx: &mut Context<Self>) {
    if self.applied.active().is_none() {
      return;
    }
    let hud = self.hud.clone();
    let draft = self.draft.clone();
    cx.defer(move |cx| hud.update(cx, |hud, cx| hud.set_chat(Some(draft), cx)));
  }

  pub fn minimize_chat(&self, cx: &mut Context<Self>) {
    let hud = self.hud.clone();
    let draft = self.draft.clone();
    cx.defer(move |cx| hud.update(cx, |hud, cx| hud.minimize(draft, cx)));
  }

  /// Turns the orb back into the floating panel.
  pub fn restore_panel(&self, cx: &mut Context<Self>) {
    let hud = self.hud.clone();
    let draft = self.draft.clone();
    cx.defer(move |cx| hud.update(cx, |hud, cx| hud.unminimize(draft, cx)));
  }

  /// The menus and the keyboard shortcut switch between the floating panel and the orb.
  fn toggle_orb(&self, cx: &mut Context<Self>) {
    if self.hud.read(cx).is_minimized() {
      self.restore_panel(cx);
    } else {
      self.minimize_chat(cx);
    }
  }

  pub fn collapse_chat(&self, cx: &mut Context<Self>) {
    let hud = self.hud.clone();
    cx.defer(move |cx| hud.update(cx, |hud, cx| hud.set_chat(None, cx)));
  }

  /// Chat or the orb is already visible. The session's phase events keep the panel up if Chat collapses.
  pub fn start_voice(&self) {
    if let Some(profile) = self.applied.active() {
      self.controller.talk(&profile.provider, None);
    }
  }

  /// The tray, orb and keyboard shortcut toggle voice in either direction.
  pub fn toggle(&self, cx: &mut Context<Self>) {
    let Some(profile) = self.applied.active() else { return };
    // The panel follows the voice click itself, not the session's later phase events.
    if self.applied.app.hud {
      let active = self.state.read(cx).phase.is_active();
      self.hud.update(cx, |hud, cx| hud.sync(!active, Duration::ZERO, cx));
    }
    self.controller.toggle(&profile.provider);
  }

  pub fn show_orb_menu(&self, window: &gpui_kit::Window, cx: &mut Context<Self>) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(tray) = &self.tray {
      match tray.orb_menu(self.state.read(cx).phase.is_active()) {
        Ok(menu) => {
          #[cfg(target_os = "macos")]
          platform::show_orb_menu(window, menu, cx);
          #[cfg(target_os = "windows")]
          platform::show_orb_menu(tray.icon(), menu, cx);
          return;
        }
        Err(error) => tracing::warn!(%error, "could not build the orb menu"),
      }
    }
    // Without a native menu, keep Chat and its controls reachable from the orb.
    #[cfg(not(target_os = "macos"))]
    let _ = window;
    self.show_chat(cx);
  }

  fn toggle_watch(&self, cx: &Context<Self>) {
    if self.applied.active().is_some_and(|profile| profile.herdr.enabled) {
      self.controller.set_watch(!self.state.read(cx).watching());
    }
  }

  /// Resets the context once the person confirms; it cannot be undone.
  pub fn confirm_reset(&self, cx: &Context<Self>) {
    let Some(route) = self.route() else { return };
    cx.spawn(async move |this, cx| {
      if platform::confirm(RESET_TITLE, RESET_DETAIL, "New conversation", "Cancel") {
        let _ = this.update(cx, |model, _| {
          if model.route().as_ref() == Some(&route) {
            model.controller.reset_context();
          }
        });
      }
    })
    .detach();
  }

  /// End is never a toggle: a late click after a remote hangup must not reopen the microphone.
  pub fn end_voice(&self, cx: &mut Context<Self>) {
    // GPUI lends the panel to its End button during the click. Wait until the window is back.
    let hud = self.hud.clone();
    cx.defer(move |cx| hud.update(cx, |hud, cx| hud.sync(false, Duration::ZERO, cx)));
    self.controller.stop();
  }

  pub fn toggle_mute(&self, cx: &Context<Self>) {
    if let Some(muted) = self.writers.capture(self.state.read(cx)) {
      self.controller.set_muted(!muted);
    }
  }

  fn notice(&mut self, text: String, cx: &mut Context<Self>) {
    tracing::info!(notice = %text);
    let changed = self.state.update(cx, |state, _| state.set_notice(text));
    if changed {
      self.refresh_tray(cx);
    }
  }

  fn refresh_tray(&mut self, cx: &Context<Self>) {
    if let Some(tray) = &mut self.tray {
      let state = self.state.read(cx);
      tray.update(state, &self.applied, &self.writers, |target| {
        self.hotkeys.is_some() && !self.hotkey_errors.contains_key(target)
      });
    }
  }

  /// Automatic panels follow voice only. Chat and the orb have their own lifetime.
  fn sync_hud(&self, cx: &mut Context<Self>) {
    let phase = &self.state.read(cx).phase;
    let visible = self.applied.app.hud && phase.is_active();
    let linger = match phase {
      _ if !self.applied.app.hud => Duration::ZERO,
      Phase::Error(_) => HUD_LINGER_ERROR,
      _ => HUD_LINGER,
    };
    self.hud.update(cx, |hud, cx| hud.sync(visible, linger, cx));
  }

  fn register_hotkey(&mut self, cx: &mut Context<Self>) {
    if self.hotkey_paused {
      return;
    }
    self.hotkey_errors.clear();
    if let Some(hotkeys) = &mut self.hotkeys {
      hotkeys.sync(&self.applied, &mut self.hotkey_errors);
    }
    cx.notify();
    if let Some(error) = self.hotkey_errors.values().next() {
      self.notice(error.notice(), cx);
    }
    self.refresh_tray(cx);
  }

  fn select_profile(&mut self, id: &ProfileId, talk: bool, cx: &mut Context<Self>) {
    let changed = self.active_profile_id() != Some(id);
    #[cfg(debug_assertions)]
    if self.file.demo {
      let mut config = self.applied.clone();
      if config.activate(id).is_ok() {
        self.apply(config, false, cx);
      }
      return;
    }
    if let Err(error) = self.activate(id, cx) {
      self.notice(error, cx);
      self.refresh_tray(cx);
      return;
    }
    if talk {
      if changed {
        self.start_voice();
      } else {
        self.toggle(cx);
      }
    } else if !changed {
      self.refresh_tray(cx);
    }
  }

  /// Serves paired devices while `[remote] enabled`, with the applied bind address and hosts; stops the running
  /// listener first.
  fn restart_remote(&mut self, cx: &mut Context<Self>) {
    self.remote_generation += 1;
    self.controller.serve_remote(&self.applied, self.remote_generation);
    self.tailcat_status = TailcatStatus::Off;
    self.remote_status = if self.applied.remote.enabled {
      RemoteStatus::Starting
    } else {
      RemoteStatus::Off
    };
    cx.notify();
  }

  fn switch_draft(&mut self, previous: Option<&ProfileId>, cx: &mut Context<Self>) {
    let draft = self
      .applied
      .active()
      .and_then(|profile| self.drafts.remove(profile.id.as_str()))
      .unwrap_or_else(|| cx.new(|_| chat::Draft::default()));
    let old = std::mem::replace(&mut self.draft, draft.clone());
    if let Some(id) = previous.filter(|id| self.applied.profile(id).is_some()) {
      self.drafts.insert(id.to_string(), old);
    }
    let hud = self.hud.clone();
    let assistant = self.applied.active().is_some();
    cx.defer(move |cx| {
      hud.update(cx, |hud, cx| {
        if assistant {
          hud.switch_draft(draft, cx);
        } else {
          hud.set_chat(None, cx);
        }
      });
    });
  }

  /// Only saved candidates and successfully loaded external edits reach the runtime.
  fn apply(&mut self, config: Config, saved: bool, cx: &mut Context<Self>) {
    self.roles.update(&self.applied, &config);
    let old = std::mem::replace(&mut self.applied, config);
    self
      .token_errors
      .retain(|id| self.applied.profile(id).is_some_and(|p| p.endpoint.enabled));
    if old.endpoint.bind != self.applied.endpoint.bind {
      self.endpoint = None;
    }
    let previous = old.active().map(|profile| &profile.id);
    let switched = previous != self.active_profile_id();
    if switched {
      self.route_generation += 1;
      if let Some(id) = previous {
        self.watches.insert(id.to_string(), self.state.read(cx).watching());
        self.notifications.request_permission();
      }
      let watch = self
        .applied
        .active()
        .is_some_and(|p| p.herdr.enabled && self.watches.remove(p.id.as_str()).unwrap_or_default());
      self.switch_draft(previous, cx);
      if self.applied.active().is_some() {
        self
          .hud
          .update(cx, |hud, cx| hud.show_profiles(self.applied.profiles.len(), cx));
      }
      let was_active = self.state.update(cx, |state, cx| {
        let active = state.phase.is_active();
        state.switch_profile(watch);
        cx.notify();
        active
      });
      self.media.follow(was_active, false, self.applied.app.pause_media);
      self.sync_hud(cx);
    }
    if old.profiles != self.applied.profiles {
      let exists = |id: &str| self.applied.profiles.iter().any(|profile| profile.id.as_str() == id);
      self.drafts.retain(|id, _| exists(id));
      self.banners.entries.retain(|(_, id, _)| exists(id));
      self.watches.retain(|id, _| {
        self
          .applied
          .profiles
          .iter()
          .any(|p| p.herdr.enabled && p.id.as_str() == id)
      });
      if self.watching(cx) {
        self.request_notifications();
      }
    }
    if old.writers != self.applied.writers {
      self.writers.modes.retain(|id, _| self.applied.writer(id).is_some());
    }
    if switched
      || old.profiles != self.applied.profiles
      || old.writers != self.applied.writers
      || old.shortcuts().ne(self.applied.shortcuts())
    {
      self.register_hotkey(cx);
    }
    if old.remote != self.applied.remote {
      self.restart_remote(cx);
    }
    if old.app != self.applied.app {
      self.sync_hud(cx);
      crate::logs::set_debug(self.applied.app.debug_logs);
    }
    cx.notify();
    self.controller.reload(self.applied.clone());
    if saved {
      for removed in old.profiles {
        if self.applied.profile(&removed.id).is_none() {
          self.controller.delete_history(removed.id);
        }
      }
    }
  }

  /// Picks up edits made to the config file outside the app.
  pub fn follow_file(&mut self, cx: &mut Context<Self>) {
    match self.file.changed() {
      None => {}
      Some(Ok(config)) => {
        if config == self.applied {
          cx.notify();
        } else {
          self.apply(config, false, cx);
        }
      }
      Some(Err(error)) => {
        self.notice(format!("The settings file has an error: {error}"), cx);
        // Settings shows that the file cannot be saved to.
        cx.notify();
      }
    }
  }

  /// Checks for a newer version now; the answer arrives as a [`UiEvent::Update`].
  pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
    self.set_update(Update::Checking, cx);
    #[cfg(target_os = "macos")]
    crate::updater::check_now();
  }

  fn set_update(&mut self, update: Update, cx: &mut Context<Self>) {
    self.state.update(cx, |state, cx| {
      state.update = update;
      cx.notify();
    });
    self.refresh_tray(cx);
    cx.notify();
  }

  /// Opens the installed update once this process has exited, then quits as Quit does.
  pub fn restart_to_update(&self, cx: &mut Context<Self>) {
    self.request_quit(true, cx);
  }

  fn request_quit(&self, restart: bool, cx: &mut Context<Self>) {
    let model = cx.entity();
    let controller = self.controller.clone();
    cx.defer(move |cx| {
      if !settings::commit_before_quit(cx) {
        return;
      }
      if restart && let Err(error) = platform::relaunch() {
        tracing::warn!(%error, "restart failed");
        return;
      }
      model.update(cx, |model, cx| model.quit(controller, cx));
    });
  }

  fn quit(&mut self, controller: Controller, cx: &Context<Self>) {
    self.remote_generation += 1;
    let media = self.media.finish();
    cx.spawn(async move |_, cx| {
      controller.shutdown().await;
      if let Some(media) = media {
        // The conversation's paused media is resumed before the app goes.
        let _ = controller.spawn_blocking(move || media.join()).await;
      }
      cx.update(|cx| cx.quit());
    })
    .detach();
  }
}

/// The config file, and whether the app may write it.
struct ConfigFile {
  path: PathBuf,
  /// The file was read, so saving it loses nothing. Off while it does not parse.
  writable: bool,
  /// When it last changed, as last read or saved.
  stamp: Option<SystemTime>,
  #[cfg(debug_assertions)]
  demo: bool,
}

impl ConfigFile {
  /// Reads the file again when it changed since it was last read or saved; `None` when it did not.
  fn changed(&mut self) -> Option<Result<Config, ConfigError>> {
    #[cfg(debug_assertions)]
    if self.demo {
      return None;
    }
    let stamp = modified(&self.path);
    if stamp == self.stamp {
      return None;
    }
    self.stamp = stamp;
    let read = Config::load_from(&self.path).map(|loaded| loaded.config);
    self.writable = read.is_ok();
    Some(read)
  }

  /// Saves `config`, or says why it was not saved. A file with an error stays as it is.
  fn save(&mut self, config: &Config) -> Result<(), String> {
    #[cfg(debug_assertions)]
    if self.demo {
      return Ok(());
    }
    if !self.writable {
      return Err("The settings file has an error, so the settings were not saved.".to_owned());
    }
    config
      .save_to(&self.path)
      .map_err(|error| format!("Could not save the settings: {error}"))?;
    self.stamp = modified(&self.path);
    Ok(())
  }
}

/// When the file at `path` last changed; `None` when it does not exist.
fn modified(path: &std::path::Path) -> Option<SystemTime> {
  std::fs::metadata(path).and_then(|metadata| metadata.modified()).ok()
}

#[derive(Default)]
pub struct WriterActivity {
  modes: HashMap<WriterId, WriterMode>,
  open: Option<u64>,
  muted: Option<bool>,
}

impl WriterActivity {
  pub const fn is_open(&self) -> bool {
    self.open.is_some()
  }

  pub fn mode(&self, id: &WriterId) -> WriterMode {
    self.modes.get(id).copied().unwrap_or_default()
  }

  pub fn capture(&self, state: &AppState) -> Option<bool> {
    if self.open.is_some() {
      self.muted
    } else {
      state.phase.is_active().then_some(state.muted)
    }
  }

  fn observe(&mut self, event: &WriterEvent) -> bool {
    match event {
      WriterEvent::Opened(run, id, _, mode, _) => {
        self.modes.insert(id.clone(), *mode);
        self.open = Some(*run);
        self.muted = None;
      }
      WriterEvent::State(run, state) if self.open == Some(*run) => {
        let muted = matches!(
          state.phase,
          WriterPhase::Recording | WriterPhase::Listening | WriterPhase::Thinking | WriterPhase::Speaking
        )
        .then_some(state.muted);
        if self.muted == muted && self.modes.get(&state.writer) == Some(&state.mode) {
          return false;
        }
        self.muted = muted;
        self.modes.insert(state.writer.clone(), state.mode);
      }
      WriterEvent::Closed(run) if self.open == Some(*run) => {
        self.open = None;
        self.muted = None;
      }
      _ => return false,
    }
    true
  }
}

pub fn profile_label(config: &Config) -> Option<&str> {
  config
    .active()
    .filter(|_| config.profiles.len() > 1)
    .map(|profile| profile.name.as_str())
}

fn next_profile(config: &Config) -> Option<UiEvent> {
  let profiles = &config.profiles;
  if profiles.len() < 2 {
    return None;
  }
  let selected = config.active()?;
  let active = profiles.iter().position(|profile| profile.id == selected.id)?;
  let next = profiles.get(active + 1).or_else(|| profiles.first())?;
  Some(UiEvent::Profile {
    id: next.id.clone(),
    talk: false,
  })
}

/// Session-local line IDs can collide. Native actions carry a separate token back to the original profile.
#[derive(Default)]
struct Banners {
  next: u64,
  entries: VecDeque<(u64, String, AgentNotification)>,
}

impl Banners {
  fn record(&mut self, name: &str, update: &AgentNotification) -> AgentNotification {
    self.next += 1;
    if self.entries.len() == CHAT_LINES {
      self.entries.pop_front();
    }
    self.entries.push_back((self.next, name.to_owned(), update.clone()));
    AgentNotification {
      id: self.next,
      ..update.clone()
    }
  }

  fn clear(&mut self, name: &str) {
    self.entries.retain(|(_, profile, _)| profile != name);
  }
}

/// Whether paired devices can connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteStatus {
  /// `[remote] enabled` is off.
  Off,
  /// The listener is starting.
  Starting,
  /// It listens; devices reach it at this address.
  Listening(String),
  /// It could not listen, for this reason.
  Failed(String),
}

#[cfg(test)]
mod tests {

  use super::*;

  #[test]
  fn cycling_profiles_wraps_in_list_order_without_starting_voice() {
    let mut config = Config::default();
    assert!(next_profile(&config).is_none());
    assert_eq!(profile_label(&config), None);
    for preset in [noberro_session::Preset::Personal, noberro_session::Preset::Home] {
      config
        .profiles
        .push(noberro_session::ProfileConfig::preset_defaults(preset));
    }
    for expected in ["Personal", "Home", "Coding"] {
      let Some(UiEvent::Profile { id, talk: false }) = next_profile(&config) else {
        panic!("cycle must only switch the profile");
      };
      config.activate(&id).unwrap();
      assert_eq!(profile_label(&config), Some(expected));
    }
  }

  #[test]
  fn remembered_modes_and_capture_follow_only_the_open_writer() {
    let mut activity = WriterActivity::default();
    let mut state = AppState::new();
    state.phase = Phase::Listening;
    state.muted = true;
    let id = WriterId::from("studio");
    assert_eq!(activity.capture(&state), Some(true));
    activity.observe(&WriterEvent::Opened(
      1,
      id.clone(),
      "Studio".into(),
      WriterMode::OneShot,
      None,
    ));
    let mut snapshot = noberro_session::WriterState {
      writer: id.clone(),
      mode: WriterMode::Discuss,
      phase: WriterPhase::Listening,
      ..Default::default()
    };
    activity.observe(&WriterEvent::State(1, snapshot.clone()));
    assert_eq!(activity.capture(&state), Some(false));
    snapshot.phase = WriterPhase::Transcribing;
    activity.observe(&WriterEvent::State(1, snapshot));
    assert_eq!(activity.capture(&state), None);
    activity.observe(&WriterEvent::Closed(1));
    assert_eq!(activity.capture(&state), Some(true));
    assert_eq!(activity.mode(&id), WriterMode::Discuss);
    assert_eq!(activity.mode(&WriterId::from("email")), WriterMode::OneShot);
  }

  /// Writes `text` as another program would, with a time that differs whatever the file system's clock resolution.
  fn write_outside(path: &std::path::Path, text: &str) {
    std::fs::write(path, text).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() + Duration::from_secs(60)).unwrap();
  }

  #[test]
  fn a_file_that_does_not_parse_is_never_saved_over() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let config = Config::default();
    config.save_to(&path).unwrap();
    let mut file = ConfigFile {
      stamp: modified(&path),
      path: path.clone(),
      writable: true,
      #[cfg(debug_assertions)]
      demo: false,
    };
    assert!(file.changed().is_none());

    let broken = "instructions = \"half an edit";
    write_outside(&path, broken);
    assert!(matches!(file.changed(), Some(Err(_))));
    // The same broken text reads as unchanged the next time, and is still kept.
    assert!(file.changed().is_none());
    assert!(file.save(&config).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);

    std::fs::remove_file(&path).unwrap();
    let mut outside = Config::default();
    outside.profiles.first_mut().unwrap().instructions = Some("Be brief.".into());
    outside.save_to(&path).unwrap();
    assert_eq!(file.changed().unwrap().unwrap(), outside);
    file.save(&config).unwrap();
    assert!(file.changed().is_none(), "the app's own save is not an outside edit");
    assert_eq!(Config::load_from(&path).unwrap().config, config);
  }

  #[cfg(debug_assertions)]
  #[test]
  fn panel_demos_never_overwrite_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut config = Config::default();
    config.save_to(&path).unwrap();
    let original = std::fs::read(&path).unwrap();
    let mut file = ConfigFile {
      path: path.clone(),
      stamp: None,
      writable: true,
      demo: true,
    };
    config.profiles.clear();
    file.save(&config).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(file.changed().is_none());
  }
}
