//! The Noberro menu bar app. Chat and voice share one conversation. No Dock icon.

mod app;
mod chat;
mod context;
mod controller;
#[cfg(debug_assertions)]
mod demo;
mod hotkey;
mod hud;
mod icons;
mod instance;
mod logs;
mod media;
mod platform;
mod settings;
#[cfg(unix)]
mod shell_path;
mod state;
mod tray;
#[cfg(target_os = "macos")]
mod updater;
mod window;

use std::process::ExitCode;
use std::sync::Arc;

use global_hotkey::GlobalHotKeyEvent;
use gpui_kit::{ActivationPolicy, AppContext as _, Entity, Global, QuitMode};
use noberro_session::secrets::keys;
use noberro_session::{Config, KeyringSecrets, LayeredSecrets, MemorySecrets, Secrets};
use tokio::sync::mpsc;
use tray_icon::TrayIconEvent;
use tray_icon::menu::MenuEvent;

use crate::app::AppModel;
use crate::controller::{Controller, UiEvent, UiSender};
use crate::media::{Media, SystemMedia};

/// Keeps the app model alive for the life of the app.
struct Root(#[allow(dead_code, reason = "held only to keep the model alive")] Entity<AppModel>);

impl Global for Root {}

/// Reads the provider API key from this file instead of the keychain, for tests and live checks. Never stored.
const KEY_FILE_ENV: &str = "NOBERRO_KEY_FILE";

fn main() -> ExitCode {
  // First: the login shell's PATH, set while no other thread reads the environment.
  #[cfg(unix)]
  let login_path = shell_path::adopt();
  // The lock comes next: a second instance must not touch the running one's log.
  let lock_path = Config::path().with_file_name("app.lock");
  let lock = instance::acquire(&lock_path);
  if matches!(lock, Ok(None)) {
    return ExitCode::SUCCESS;
  }
  logs::init();
  #[cfg(unix)]
  login_path.log();
  let _lock = lock.unwrap_or_else(|error| {
    tracing::warn!(%error, path = %lock_path.display(), "could not take the single-instance lock");
    None
  });
  let runtime = match tokio::runtime::Builder::new_multi_thread()
    .enable_all()
    .thread_name("noberro")
    .build()
  {
    Ok(runtime) => runtime,
    Err(error) => {
      tracing::error!(%error, "could not start the async runtime");
      return ExitCode::FAILURE;
    }
  };
  let config = match startup_config() {
    Ok(config) => config,
    Err(error) => {
      platform::startup_error(&error.to_string());
      return ExitCode::FAILURE;
    }
  };
  logs::set_debug(config.app.debug_logs);
  let secrets = match secrets(&config) {
    Ok(secrets) => secrets,
    Err(error) => {
      tracing::error!(%error, "could not read {KEY_FILE_ENV}");
      return ExitCode::FAILURE;
    }
  };
  let (ui, events) = mpsc::unbounded_channel();
  let controller = Controller::start(runtime.handle().clone(), &config, secrets, ui.clone(), Config::path());
  #[cfg(target_os = "macos")]
  updater::start(&controller, ui.clone());
  // A panel demo's made-up phases never reach the media key, and Show context shows a made-up document.
  #[cfg(debug_assertions)]
  let (controller, media) = if demo::start(runtime.handle(), ui.clone()) {
    (controller.with_demo_context(demo::CONTEXT), Media::off())
  } else {
    (controller, Media::start(SystemMedia))
  };
  #[cfg(not(debug_assertions))]
  let media = Media::start(SystemMedia);
  gpui_kit::application()
    .with_assets(icons::AppAssets)
    .with_quit_mode(QuitMode::Explicit)
    .run(move |cx| {
      gpui_kit::init(cx);
      cx.set_activation_policy(ActivationPolicy::Accessory);
      forward_native_events(&ui);
      let model = cx.new(|cx| AppModel::new(config, controller, media, cx));
      model.update(cx, |model, cx| model.start(events, cx));
      cx.set_global(Root(model));
    });
  drop(runtime);
  ExitCode::SUCCESS
}

/// Tray clicks, menu choices, and shortcut presses arrive on the main thread; they join the session's events.
fn forward_native_events(ui: &UiSender) {
  let sender = ui.clone();
  TrayIconEvent::set_event_handler(Some(move |event| {
    let _ = sender.send(UiEvent::Tray(event));
  }));
  let sender = ui.clone();
  MenuEvent::set_event_handler(Some(Arc::new(move |event| {
    let _ = sender.send(UiEvent::Menu(event));
  })));
  let sender = ui.clone();
  GlobalHotKeyEvent::set_event_handler(Some(move |event| {
    let _ = sender.send(UiEvent::Hotkey(event));
  }));
}

fn startup_config() -> Result<Config, noberro_session::ConfigError> {
  #[cfg(debug_assertions)]
  if demo::active() {
    return Ok(demo::profile_config());
  }
  let loaded = Config::load()?;
  if loaded.kind != noberro_session::LoadKind::Loaded {
    let path = Config::path();
    loaded
      .migrate_token(&path, &KeyringSecrets)
      .map_err(|source| noberro_session::ConfigError::Io { path, source })?;
    loaded.config.save()?;
  }
  Ok(loaded.config)
}

/// The keychain, with the key file from `NOBERRO_KEY_FILE` on top when it is set.
fn secrets(config: &Config) -> std::io::Result<Arc<dyn Secrets>> {
  #[cfg(debug_assertions)]
  if demo::active() {
    return Ok(Arc::new(MemorySecrets::new()));
  }
  let keychain: Arc<dyn Secrets> = Arc::new(KeyringSecrets);
  let Some(path) = std::env::var_os(KEY_FILE_ENV) else {
    return Ok(keychain);
  };
  let Some(provider) = config
    .active()
    .map(|profile| &profile.provider)
    .or_else(|| config.writers.first().map(|writer| &writer.provider))
  else {
    return Ok(keychain);
  };
  let key = std::fs::read_to_string(path)?;
  let top = MemorySecrets::new();
  top
    .set(&keys::api_key(provider), Some(key.trim()))
    .map_err(std::io::Error::other)?;
  Ok(Arc::new(LayeredSecrets::new(Arc::new(top), keychain)))
}
