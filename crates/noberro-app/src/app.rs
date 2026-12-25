//! The app on the main thread: it folds session events into [`AppState`], keeps the tray, the shortcut, and the panel
//! in step with it, turns clicks, menu choices, and shortcut presses into session commands, and owns the settings.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use gpui_kit::{AppContext as _, Context, Entity, Task};
use noberro_remote::{SpeedError, SpeedState, TailcatStatus};
use noberro_session::config::{AgentDelivery, Speed};
use noberro_session::{Config, ConfigError, Phase, SessionEvent, provider};
use tokio::sync::mpsc;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

use crate::chat;
use crate::context;
use crate::controller::{Controller, UiEvent};
use crate::hotkey::{HotkeyError, Hotkeys, Shortcut};
use crate::hud::Hud;
use crate::media::Media;
use crate::platform::{self, NotificationAction, Notifications};
use crate::settings::{self, Focus};
use crate::state::{AppState, Changes, Update};
use crate::tray::{MenuAction, Tray};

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
  /// The settings as edited (the menu, the file); [`AppModel::commit`] saves and applies them.
  config: Config,
  /// The settings the session, the shortcut, the endpoint, and the panel run with.
  applied: Config,
  file: ConfigFile,
  state: Entity<AppState>,
  hud: Entity<Hud>,
  draft: Entity<chat::Draft>,
  controller: Controller,
  notifications: Notifications,
  tray: Option<Tray>,
  hotkeys: Option<Hotkeys>,
  /// Why a shortcut in the applied settings is not active.
  hotkey_errors: HashMap<Shortcut, HotkeyError>,
  /// The shortcut is released while Settings records a new one.
  hotkey_paused: bool,
  /// The built-in providers with an API key, as last read; the tray marks the others as not set up.
  keyed: Vec<&'static str>,
  /// Which start of the paired-device listener the latest reports belong to.
  remote_generation: u64,
  remote_status: RemoteStatus,
  tailcat_status: TailcatStatus,
  /// Pauses other apps' media while a conversation is open (`[app] pause_media`).
  media: Media,
  tasks: Vec<Task<()>>,
}

impl AppModel {
  /// The app for `config` (`load_error` says why the file could not be used), driving `controller`, with `media`
  /// following its conversations.
  pub fn new(
    config: Config,
    load_error: Option<String>,
    controller: Controller,
    media: Media,
    cx: &mut Context<Self>,
  ) -> Self {
    let config_path = Config::path();
    let state = cx.new(|_| AppState::new());
    let model = cx.weak_entity();
    let hud = cx.new(|_| Hud::new(state.clone(), model));
    let mut model = Self {
      file: ConfigFile {
        stamp: modified(&config_path),
        path: config_path,
        writable: load_error.is_none(),
      },
      applied: config.clone(),
      config,
      state,
      hud,
      draft: cx.new(|_| chat::Draft::default()),
      notifications: controller.notifications(),
      controller,
      tray: None,
      hotkeys: None,
      hotkey_errors: HashMap::new(),
      hotkey_paused: false,
      keyed: Vec::new(),
      remote_generation: 0,
      remote_status: RemoteStatus::Off,
      tailcat_status: TailcatStatus::Off,
      media,
      tasks: Vec::new(),
    };
    if let Some(error) = load_error {
      model.notice(format!("Using default settings: {error}"), cx);
    }
    model
  }

  /// Adds the tray item, registers the shortcut, serves the endpoint, and starts handling `events`.
  pub fn start(&mut self, mut events: mpsc::UnboundedReceiver<UiEvent>, cx: &mut Context<Self>) {
    #[cfg(target_os = "macos")]
    if crate::updater::enabled() {
      self.state.update(cx, |state, _| state.update = Update::Idle);
    }
    match Tray::new(self.state.read(cx), &self.config.provider) {
      Ok(tray) => self.tray = Some(tray),
      Err(error) => tracing::error!(%error, "could not add the menu bar item"),
    }
    cx.observe(&self.hud, |model, hud, cx| {
      if let Some(tray) = &mut model.tray {
        tray.set_minimized(hud.read(cx).is_minimized());
      }
    })
    .detach();
    self.controller.check_keys();
    match Hotkeys::new() {
      Ok(hotkeys) => self.hotkeys = Some(hotkeys),
      Err(error) => self.notice(error.to_string(), cx),
    }
    self.register_hotkey(cx);
    self.controller.configure_endpoint(&self.applied);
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

  /// The settings as edited.
  pub const fn config(&self) -> &Config {
    &self.config
  }

  /// Changes the settings with `edit`, then saves and applies them. Edits made to the file since it was last read are
  /// picked up first, so saving writes `edit` over them and nothing else.
  pub fn edit(&mut self, edit: impl FnOnce(&mut Config), cx: &mut Context<Self>) {
    self.follow_file(cx);
    edit(&mut self.config);
    self.commit(true, cx);
  }

  /// The settings file can be saved to. Off while it has an error, so its text is never replaced.
  pub const fn writable(&self) -> bool {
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

  /// Why the `which` shortcut is not active, if it is not.
  pub fn hotkey_error(&self, which: Shortcut) -> Option<&HotkeyError> {
    self.hotkey_errors.get(&which)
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
        for which in Shortcut::ALL {
          if let Err(error) = hotkeys.set(which, "") {
            tracing::warn!(%error, "could not release the shortcut");
          }
        }
      }
    } else {
      self.register_hotkey(cx);
    }
  }

  fn handle(&mut self, event: UiEvent, cx: &mut Context<Self>) {
    match event {
      UiEvent::Session(event) => self.session_event(&event, cx),
      UiEvent::Notification(action, id) => self.notification_action(action, id, cx),
      UiEvent::Tray(TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
      }) => self.toggle(cx),
      UiEvent::Tray(_) => {}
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
        Some(MenuAction::Brief) => self.brief(),
        Some(MenuAction::Watch) => self.toggle_watch(cx),
        Some(MenuAction::Mute) => self.toggle_mute(cx),
        Some(MenuAction::ResetContext) => self.confirm_reset(cx),
        Some(MenuAction::ShowContext) => context::open(cx.entity(), cx),
        Some(MenuAction::Provider(id)) => self.choose_provider(id),
        Some(MenuAction::Settings) => settings::open(cx.entity(), Focus::Start, cx),
        Some(MenuAction::Update) => self.restart_to_update(cx),
        Some(MenuAction::Quit) => self.quit(cx),
        None => {}
      },
      UiEvent::Hotkey(event) => match self.hotkeys.as_ref().and_then(|hotkeys| hotkeys.pressed(event)) {
        Some(Shortcut::Talk) => self.toggle(cx),
        Some(Shortcut::Chat) => self.show_chat(cx),
        Some(Shortcut::Orb) => self.toggle_orb(cx),
        Some(Shortcut::Brief) => self.brief(),
        Some(Shortcut::Watch) => self.toggle_watch(cx),
        Some(Shortcut::Mute) => self.toggle_mute(cx),
        Some(Shortcut::NewConversation) => self.confirm_reset(cx),
        Some(Shortcut::ShowContext) => context::open(cx.entity(), cx),
        Some(Shortcut::Settings) => settings::open(cx.entity(), Focus::Start, cx),
        None => {}
      },
      UiEvent::NeedsKey => {
        let provider = &self.applied.provider;
        let name = provider::info(provider).map_or(provider.as_str(), |info| info.name);
        self.sync_hud(cx);
        self.notice(format!("Add your {name} API key in Settings to start talking."), cx);
        settings::open(cx.entity(), Focus::ApiKey, cx);
        self.controller.check_keys();
      }
      UiEvent::Keys(keyed) => {
        self.keyed = keyed;
        self.sync_providers();
      }
      UiEvent::ProviderChosen { provider, ready } => self.provider_chosen(provider, ready, cx),
      UiEvent::Notice(text) => self.notice(text, cx),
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
      UiEvent::Speed { change, reply } => {
        // A device that went away no longer waits for the answer.
        let _ = reply.send(self.device_speed(change, cx));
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
      SessionEvent::AgentNotification(update) => self.notifications.post(update),
      SessionEvent::NotificationsCleared => self.notifications.clear(),
      _ => {}
    }
  }

  fn request_notifications(&self) {
    if self.applied.app.agent_delivery != AgentDelivery::Speech {
      self.notifications.request_permission();
    }
  }

  fn notification_action(&mut self, action: NotificationAction, id: u64, cx: &mut Context<Self>) {
    let opened = self.state.update(cx, |state, _| {
      let Some(update) = state.open_update(id) else {
        return false;
      };
      match action {
        NotificationAction::Chat => state.chat_target = Some(id),
        NotificationAction::ShowAgent => {
          if let Some(agent) = &update.agent {
            self
              .controller
              .show_agent(self.applied.herdr_app.clone(), agent.clone());
          }
        }
        NotificationAction::Talk => self.controller.talk(&self.applied.provider, Some(update.clone())),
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

  /// A paired device's speaking speed: the applied one, after `change` when there is one. A change goes through
  /// [`AppModel::edit`]'s path, as the Settings menu's speed row does, and fails when the settings could not be saved.
  fn device_speed(&mut self, change: Option<Speed>, cx: &mut Context<Self>) -> Result<SpeedState, SpeedError> {
    if let Some(speed) = change {
      self.follow_file(cx);
      if !SpeedState::of(&self.applied).adjustable {
        return Err(SpeedError::NotAdjustable);
      }
      settings::provider_block(&mut self.config).speed = speed;
      if let Some(unsaved) = self.commit(true, cx) {
        return Err(SpeedError::Failed(unsaved));
      }
    }
    Ok(SpeedState::of(&self.applied))
  }

  /// A provider picked from the menu: the one in use stays, any other is checked for an API key first.
  fn choose_provider(&self, provider: &'static str) {
    // The menu toggled the item's check mark itself; put it back until the choice is settled.
    self.sync_providers();
    if provider != self.config.provider {
      self.controller.choose_provider(provider);
    }
  }

  /// Switches to `provider` when it has an API key, as the Provider menu in Settings does: saved, used by the next
  /// conversation, and by an open one once it is quiet. Without a key it opens Settings instead.
  fn provider_chosen(&mut self, provider: &'static str, ready: bool, cx: &mut Context<Self>) {
    self.keyed.retain(|id| *id != provider);
    if ready {
      self.keyed.push(provider);
      self.edit(|config| switch_provider(config, provider), cx);
    } else {
      let name = provider::info(provider).map_or(provider, |info| info.name);
      self.notice(
        format!("{name} is not set up. Choose it in Settings and add its API key."),
        cx,
      );
      settings::open(cx.entity(), Focus::Voice, cx);
    }
    self.sync_providers();
  }

  /// The tray's Provider menu: the provider in use and which ones have a key.
  fn sync_providers(&self) {
    if let Some(tray) = &self.tray {
      tray.set_providers(&self.config.provider, &self.keyed);
    }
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
    self.controller.talk(&self.applied.provider, None);
  }

  /// The tray, orb and keyboard shortcut toggle voice in either direction.
  pub fn toggle(&self, cx: &mut Context<Self>) {
    // The panel follows the voice click itself, not the session's later phase events.
    if self.applied.app.hud {
      let active = self.state.read(cx).phase.is_active();
      self.hud.update(cx, |hud, cx| hud.sync(!active, Duration::ZERO, cx));
    }
    self.controller.toggle(&self.applied.provider);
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
    self.controller.set_watch(!self.state.read(cx).watching());
  }

  fn brief(&self) {
    self.controller.brief(&self.applied.provider);
  }

  /// Resets the context once the person confirms; it cannot be undone.
  pub fn confirm_reset(&self, cx: &Context<Self>) {
    let controller = self.controller.clone();
    // The alert runs a nested event loop: ask from a task, outside this update, so nothing holds the app meanwhile.
    cx.spawn(async move |_, _| {
      if platform::confirm(RESET_TITLE, RESET_DETAIL, "New conversation", "Cancel") {
        controller.reset_context();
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

  pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
    let muted = self.state.update(cx, |state, cx| {
      state.muted = !state.muted;
      cx.notify();
      state.muted
    });
    self.controller.set_muted(muted);
    self.refresh_tray(cx);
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
      tray.update(self.state.read(cx));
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
    let Some(hotkeys) = &mut self.hotkeys else {
      return;
    };
    // Release the previous bindings first so shortcuts can swap combinations.
    for which in Shortcut::ALL {
      let _ = hotkeys.set(which, "");
    }
    self.hotkey_errors = Shortcut::ALL
      .into_iter()
      .filter_map(|which| Some((which, hotkeys.set(which, which.spec(&self.applied)).err()?)))
      .collect();
    cx.notify();
    if let Some(error) = Shortcut::ALL.into_iter().find_map(|which| self.hotkey_error(which)) {
      self.notice(error.to_string(), cx);
    }
    if let Some(tray) = &self.tray {
      tray.set_hotkeys(&self.applied, |which| self.hotkey_error(which).is_none());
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

  /// Saves the edited settings (when `save` and the file can be written) and applies what changed: the shortcut,
  /// the endpoint, the panel, and the session. Returns why they were not saved, when `save` asked for it and they
  /// were not.
  fn commit(&mut self, save: bool, cx: &mut Context<Self>) -> Option<String> {
    if self.config == self.applied {
      return None;
    }
    let unsaved = save.then(|| self.file.save(&self.config).err()).flatten();
    // The notice of a file with an error already says what the error is.
    if let Some(message) = unsaved.as_ref().filter(|_| self.file.writable) {
      self.notice(message.clone(), cx);
    }
    let old = std::mem::replace(&mut self.applied, self.config.clone());
    if old.hotkey != self.applied.hotkey
      || old.app.brief_hotkey != self.applied.app.brief_hotkey
      || old.app.watch_hotkey != self.applied.app.watch_hotkey
      || old.app.chat_hotkey != self.applied.app.chat_hotkey
      || old.app.orb_hotkey != self.applied.app.orb_hotkey
    {
      self.register_hotkey(cx);
    }
    if old.endpoint != self.applied.endpoint
      || (self.applied.endpoint.enabled
        && (old.agents != self.applied.agents || old.herdr_app.window() != self.applied.herdr_app.window()))
    {
      self.controller.configure_endpoint(&self.applied);
    }
    if old.remote != self.applied.remote {
      self.restart_remote(cx);
    }
    if old.app.agent_delivery != self.applied.app.agent_delivery && self.state.read(cx).watching() {
      self.request_notifications();
    }
    if old.app != self.applied.app {
      self.sync_hud(cx);
      crate::logs::set_debug(self.applied.app.debug_logs);
    }
    if old.provider != self.applied.provider {
      self.sync_providers();
    }
    cx.notify();
    self.controller.reload(self.applied.clone());
    unsaved
  }

  /// Picks up edits made to the config file outside the app.
  pub fn follow_file(&mut self, cx: &mut Context<Self>) {
    match self.file.changed() {
      None => {}
      Some(Ok(config)) => {
        if config != self.config {
          self.config = config;
          self.commit(false, cx);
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
  pub fn restart_to_update(&mut self, cx: &mut Context<Self>) {
    match platform::relaunch() {
      Ok(()) => self.quit(cx),
      Err(error) => tracing::warn!(%error, "restart failed"),
    }
  }

  fn quit(&mut self, cx: &mut Context<Self>) {
    self.commit(true, cx);
    self.remote_generation += 1;
    let controller = self.controller.clone();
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
}

impl ConfigFile {
  /// Reads the file again when it changed since it was last read or saved; `None` when it did not.
  fn changed(&mut self) -> Option<Result<Config, ConfigError>> {
    let stamp = modified(&self.path);
    if stamp == self.stamp {
      return None;
    }
    self.stamp = stamp;
    let read = Config::load_from(&self.path);
    self.writable = read.is_ok();
    Some(read)
  }

  /// Saves `config`, or says why it was not saved. A file with an error stays as it is.
  fn save(&mut self, config: &Config) -> Result<(), String> {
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

/// Makes `provider` the one in use. Only [`Config::provider`] changes: every provider keeps its own settings block
/// and API key, so switching back finds them as they were.
pub fn switch_provider(config: &mut Config, provider: &str) {
  provider.clone_into(&mut config.provider);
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
  use noberro_session::config::ProviderSettings;

  use super::*;

  #[test]
  fn a_switch_persists_and_keeps_both_providers_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut config = Config::default();
    let mut xai = ProviderSettings::default_for("xai");
    xai.voice = "rex".to_owned();
    xai.speed = Speed::new(0.75);
    let mut openai = ProviderSettings::default_for("openai");
    openai.language_hint = Some("pt-BR".to_owned());
    openai.speed = Speed::new(1.25);
    openai.reasoning = Some(true);
    config.providers.insert("xai".to_owned(), xai.clone());
    config.providers.insert("openai".to_owned(), openai.clone());
    config.save_to(&path).unwrap();

    let mut switched = Config::load_from(&path).unwrap();
    switch_provider(&mut switched, "openai");
    switched.save_to(&path).unwrap();
    let loaded = Config::load_from(&path).unwrap();
    assert_eq!(loaded.provider, "openai");
    assert_eq!(loaded.provider_settings(), openai);
    assert_eq!(loaded.providers.get("xai"), Some(&xai));

    let mut back = loaded;
    switch_provider(&mut back, "xai");
    back.save_to(&path).unwrap();
    let loaded = Config::load_from(&path).unwrap();
    assert_eq!(loaded.provider, "xai");
    assert_eq!(loaded.provider_settings(), xai);
    assert_eq!(loaded.providers.get("openai"), Some(&openai));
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
    let outside = Config {
      instructions: Some("Be brief.".to_owned()),
      ..Config::default()
    };
    outside.save_to(&path).unwrap();
    assert_eq!(file.changed().unwrap().unwrap(), outside);
    file.save(&config).unwrap();
    assert!(file.changed().is_none(), "the app's own save is not an outside edit");
    assert_eq!(Config::load_from(&path).unwrap(), config);
  }
}
