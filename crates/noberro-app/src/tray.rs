//! The menu bar item: its icon follows the phase, a primary click toggles the session, and the secondary click opens
//! the menu. Lives on the main thread.

use std::collections::HashMap;

use noberro_session::Config;
use noberro_session::prompts::shorten;
use noberro_session::provider::{self, PROVIDERS};
use tray_icon::menu::accelerator::Accelerator;
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::hotkey::Shortcut;
use crate::icons::{self, Glyph};
use crate::platform;
use crate::state::{AppState, phase_label, update_label};

/// The app's name as people see it.
pub const APP_NAME: &str = "Noberro";

/// The longest notice the menu shows, in characters.
const NOTICE_CHARS: usize = 64;

/// Immediately below Mute microphone, before the separator.
const NOTICE_AT: usize = 8;

/// The id of a provider's item is this prefix and the provider's id.
const PROVIDER_PREFIX: &str = "provider:";

/// What a menu item asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
  /// Start or stop a session.
  Talk,
  /// Start voice only if it is still idle when the orb menu closes.
  StartVoice,
  /// End voice only if it is still active when the orb menu closes.
  EndVoice,
  /// Open Chat.
  Chat,
  /// Show Chat as a floating orb.
  MinimizeChat,
  /// Ask for a spoken catch-up.
  Brief,
  /// Turn Watch on or off ("Tell me when an agent is ready").
  Watch,
  /// Mute or unmute the microphone.
  Mute,
  /// Start the conversation's context over, once confirmed.
  ResetContext,
  /// Open the Context window.
  ShowContext,
  /// Use this provider ([`provider::ProviderInfo::id`]) from the next conversation on.
  Provider(&'static str),
  /// Open the settings.
  Settings,
  /// Restart into the update that waits.
  Update,
  /// End the app.
  Quit,
}

/// One provider in the Provider submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEntry {
  /// Its [`provider::ProviderInfo::id`].
  pub id: &'static str,
  /// Its name, and whether it still needs an API key.
  pub label: String,
  /// It is the provider in use.
  pub checked: bool,
}

/// The Provider submenu's title: the provider in use, by name.
pub fn providers_title(current: &str) -> String {
  format!(
    "Provider: {}",
    provider::info(current).map_or(current, |info| info.name)
  )
}

/// Every built-in provider for the Provider submenu: the one in use checked, and those without an API key in
/// `keyed` marked as not set up.
pub fn provider_entries(current: &str, keyed: &[&str]) -> Vec<ProviderEntry> {
  PROVIDERS
    .iter()
    .map(|info| ProviderEntry {
      id: info.id,
      label: if keyed.contains(&info.id) {
        info.name.to_owned()
      } else {
        format!("{} (not set up)", info.name)
      },
      checked: info.id == current,
    })
    .collect()
}

const ITEMS: [(&str, MenuAction); 13] = [
  ("talk", MenuAction::Talk),
  ("start-voice", MenuAction::StartVoice),
  ("end-voice", MenuAction::EndVoice),
  ("chat", MenuAction::Chat),
  ("chat-minimize", MenuAction::MinimizeChat),
  ("brief", MenuAction::Brief),
  ("context-reset", MenuAction::ResetContext),
  ("context-show", MenuAction::ShowContext),
  ("watch", MenuAction::Watch),
  ("mute", MenuAction::Mute),
  ("settings", MenuAction::Settings),
  ("update", MenuAction::Update),
  ("quit", MenuAction::Quit),
];

/// The Context submenu's title.
pub const CONTEXT_TITLE: &str = "Context";

/// The Context submenu's items, in order: what each asks for and its label.
pub const CONTEXT_ITEMS: [(MenuAction, &str); 2] = [
  (MenuAction::ResetContext, "New conversation"),
  (MenuAction::ShowContext, "Show context"),
];

/// The id of `action`'s item.
fn item_id(action: MenuAction) -> &'static str {
  ITEMS.iter().find(|(_, item)| *item == action).map_or("", |(id, _)| *id)
}

/// The tray item and its menu.
pub struct Tray {
  icon: TrayIcon,
  menu: Menu,
  talk: MenuItem,
  chat: MenuItem,
  /// The two items the orb replaces. The native menu exposes no shortcut getter.
  #[cfg(any(target_os = "macos", target_os = "windows"))]
  orb_shortcuts: std::cell::Cell<(Option<Accelerator>, Option<Accelerator>)>,
  minimize: MenuItem,
  brief: MenuItem,
  watch: CheckMenuItem,
  mute: CheckMenuItem,
  providers: Submenu,
  /// One item per entry of [`PROVIDERS`], in its order.
  provider_items: Vec<CheckMenuItem>,
  notice: MenuItem,
  notice_shown: bool,
  /// Restart to update, shown above Quit only while an update waits.
  update: MenuItem,
  update_shown: bool,
  glyph: Glyph,
  images: HashMap<Glyph, Icon>,
}

impl Tray {
  /// Adds the item to the menu bar, with `current` as the provider in use.
  pub fn new(state: &AppState, current: &str) -> Result<Self, String> {
    let id = item_id;
    let talk = MenuItem::with_id(id(MenuAction::Talk), "Talk", true, None);
    let chat = MenuItem::with_id(id(MenuAction::Chat), "Chat", true, None);
    let minimize = MenuItem::with_id(id(MenuAction::MinimizeChat), "Minimize to orb", true, None);
    let brief = MenuItem::with_id(id(MenuAction::Brief), "Brief me", true, None);
    let context = Submenu::new(CONTEXT_TITLE, true);
    for (action, label) in CONTEXT_ITEMS {
      context
        .append(&MenuItem::with_id(id(action), label, true, None))
        .map_err(|error| error.to_string())?;
    }
    let watch = CheckMenuItem::with_id(
      id(MenuAction::Watch),
      "Tell me when an agent is ready",
      true,
      state.watching(),
      None,
    );
    let mute = CheckMenuItem::with_id(id(MenuAction::Mute), "Mute microphone", true, state.muted, None);
    let settings = MenuItem::with_id(id(MenuAction::Settings), "Settings...", true, None);
    let notice = MenuItem::new("", false, None);
    let quit = MenuItem::with_id(id(MenuAction::Quit), format!("Quit {APP_NAME}"), true, None);
    let update = MenuItem::with_id(id(MenuAction::Update), "", true, None);
    let providers = Submenu::new(providers_title(current), true);
    let provider_items: Vec<CheckMenuItem> = provider_entries(current, &[])
      .into_iter()
      .map(|entry| {
        CheckMenuItem::with_id(
          format!("{PROVIDER_PREFIX}{}", entry.id),
          entry.label,
          true,
          entry.checked,
          None,
        )
      })
      .collect();
    for item in &provider_items {
      providers.append(item).map_err(|error| error.to_string())?;
    }
    let menu = Menu::new();
    menu
      .append_items(&[
        &talk,
        &chat,
        &minimize,
        &brief,
        &context,
        &PredefinedMenuItem::separator(),
        &watch,
        &mute,
        &PredefinedMenuItem::separator(),
        &providers,
        &settings,
        &PredefinedMenuItem::separator(),
        &quit,
      ])
      .map_err(|error| error.to_string())?;
    let glyph = Glyph::for_phase(&state.phase, state.muted);
    let mut images = HashMap::new();
    let image = image(&mut images, glyph)?;
    let builder = TrayIconBuilder::new().with_id(APP_NAME);
    // A template image follows the menu bar's light or dark look on macOS; other systems draw the icon as it is.
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(image);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(image);
    let icon = builder
      .with_menu(Box::new(menu.clone()))
      .with_menu_on_left_click(false)
      .with_tooltip(tooltip(state))
      .build()
      .map_err(|error| error.to_string())?;
    let mut tray = Self {
      icon,
      menu,
      talk,
      chat,
      #[cfg(any(target_os = "macos", target_os = "windows"))]
      orb_shortcuts: std::cell::Cell::default(),
      minimize,
      brief,
      watch,
      mute,
      providers,
      provider_items,
      notice,
      notice_shown: false,
      update,
      update_shown: false,
      glyph,
      images,
    };
    tray.update(state);
    Ok(tray)
  }

  /// Keeps the tray's native window alive while the orb menu is open.
  #[cfg(target_os = "windows")]
  pub fn icon(&self) -> TrayIcon {
    self.icon.clone()
  }

  /// Builds the orb popup from the current tray menu without changing the tray itself.
  #[cfg(any(target_os = "macos", target_os = "windows"))]
  pub fn orb_menu(&self, active: bool) -> Result<Menu, tray_icon::menu::Error> {
    use tray_icon::menu::MenuItemKind;

    let (talk_key, chat_key) = self.orb_shortcuts.get();
    // Voice can change while the menu is open. Keep the action the person saw, not a toggle.
    let (action, label) = if active {
      (MenuAction::EndVoice, "End voice")
    } else {
      (MenuAction::StartVoice, "Talk")
    };
    let voice = MenuItem::with_id(item_id(action), label, self.talk.is_enabled(), talk_key);
    let chat = MenuItem::with_id(self.chat.id().clone(), "Open Chat", self.chat.is_enabled(), chat_key);
    let menu = Menu::new();
    for item in &self.menu.items() {
      menu.append(match item {
        MenuItemKind::MenuItem(i) if i.id() == self.minimize.id() => continue,
        MenuItemKind::MenuItem(i) if i.id() == self.talk.id() => &voice,
        MenuItemKind::MenuItem(i) if i.id() == self.chat.id() => &chat,
        MenuItemKind::MenuItem(i) => i,
        MenuItemKind::Submenu(i) => i,
        MenuItemKind::Predefined(i) => i,
        MenuItemKind::Check(i) => i,
        MenuItemKind::Icon(i) => i,
      })?;
    }
    Ok(menu)
  }

  /// Shows the global shortcuts next to their menu items.
  pub fn set_hotkeys(&self, config: &Config, registered: impl Fn(Shortcut) -> bool) {
    let accelerator = |which, hotkey: &str| {
      registered(which)
        .then(|| hotkey.trim().parse::<Accelerator>().ok())
        .flatten()
    };
    let talk = accelerator(Shortcut::Talk, &config.hotkey);
    let chat = accelerator(Shortcut::Chat, &config.app.chat_hotkey);
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    self.orb_shortcuts.set((talk, chat));
    let results = [
      self.talk.set_accelerator(talk),
      self.chat.set_accelerator(chat),
      self
        .minimize
        .set_accelerator(accelerator(Shortcut::Orb, &config.app.orb_hotkey)),
      self
        .brief
        .set_accelerator(accelerator(Shortcut::Brief, &config.app.brief_hotkey)),
      self
        .watch
        .set_accelerator(accelerator(Shortcut::Watch, &config.app.watch_hotkey)),
    ];
    for error in results.into_iter().filter_map(Result::err) {
      tracing::debug!(%error, "the menu cannot show the shortcut");
    }
  }

  /// Shows `current` as the provider in use and marks the providers without an API key (not in `keyed`). Also
  /// puts back the check marks a click toggled on its own.
  pub fn set_providers(&self, current: &str, keyed: &[&str]) {
    self.providers.set_text(providers_title(current));
    for (item, entry) in self.provider_items.iter().zip(provider_entries(current, keyed)) {
      item.set_text(entry.label);
      item.set_checked(entry.checked);
    }
  }

  /// Brings the icon, the tooltip, and the menu in line with `state`.
  pub fn update(&mut self, state: &AppState) {
    let glyph = Glyph::for_phase(&state.phase, state.muted);
    if glyph != self.glyph {
      match image(&mut self.images, glyph) {
        Ok(image) => {
          #[cfg(target_os = "macos")]
          let result = self.icon.set_icon_templated(Some(image));
          #[cfg(not(target_os = "macos"))]
          let result = self.icon.set_icon(Some(image));
          if let Err(error) = result {
            tracing::warn!(%error, "could not change the tray icon");
          }
          self.glyph = glyph;
        }
        Err(error) => tracing::warn!(%error, "could not draw the tray icon"),
      }
    }
    let tooltip = tooltip(state);
    platform::label_status_item(&self.icon, &tooltip);
    if let Err(error) = self.icon.set_tooltip(Some(tooltip)) {
      tracing::debug!(%error, "could not set the tooltip");
    }
    self
      .talk
      .set_text(if state.phase.is_active() { "Stop" } else { "Talk" });
    self.watch.set_checked(state.watching());
    self.mute.set_checked(state.muted);
    self.show_notice(state.notice.as_deref());
    self.show_update(state.update.as_deref().map(update_label));
  }

  /// The disabled line under the toggles: the last notice or error, or nothing.
  fn show_notice(&mut self, notice: Option<&str>) {
    match notice {
      Some(text) => {
        self.notice.set_text(shorten(text, NOTICE_CHARS));
        if !self.notice_shown {
          if let Err(error) = self.menu.insert(&self.notice, NOTICE_AT) {
            tracing::warn!(%error, "could not show the notice");
            return;
          }
          self.notice_shown = true;
        }
      }
      None if self.notice_shown && self.menu.remove(&self.notice).is_ok() => self.notice_shown = false,
      None => {}
    }
  }

  /// The restart item, right above Quit, or nothing.
  fn show_update(&mut self, label: Option<String>) {
    match label {
      Some(text) => {
        self.update.set_text(text);
        if !self.update_shown {
          // Quit is always the last item.
          let at = self.menu.items().len().saturating_sub(1);
          if let Err(error) = self.menu.insert(&self.update, at) {
            tracing::warn!(%error, "could not show the update");
            return;
          }
          self.update_shown = true;
        }
      }
      None if self.update_shown && self.menu.remove(&self.update).is_ok() => self.update_shown = false,
      None => {}
    }
  }

  /// The action of a menu item.
  pub fn action(id: &MenuId) -> Option<MenuAction> {
    if let Some(provider) = id.as_ref().strip_prefix(PROVIDER_PREFIX) {
      return provider::info(provider).map(|info| MenuAction::Provider(info.id));
    }
    ITEMS.iter().find(|(item, _)| id == *item).map(|(_, action)| *action)
  }
}

fn tooltip(state: &AppState) -> String {
  format!("{APP_NAME}: {}", phase_label(&state.phase, state.muted))
}

/// The icon for `glyph`, drawn once and kept.
fn image(images: &mut HashMap<Glyph, Icon>, glyph: Glyph) -> Result<Icon, String> {
  if let Some(image) = images.get(&glyph) {
    return Ok(image.clone());
  }
  let image = Icon::from_rgba_with_scale(glyph.rgba(), icons::SIDE, icons::SIDE, f64::from(icons::SCALE))
    .map_err(|error| error.to_string())?;
  images.insert(glyph, image.clone());
  Ok(image)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_provider_menu_checks_the_one_in_use_and_marks_those_without_a_key() {
    let entries = provider_entries("openai", &["xai"]);
    let entry = |id: &str| entries.iter().find(|entry| entry.id == id).unwrap().clone();
    assert_eq!(entries.len(), PROVIDERS.len());
    assert_eq!(
      entry("xai"),
      ProviderEntry {
        id: "xai",
        label: "xAI".to_owned(),
        checked: false
      }
    );
    assert_eq!(
      entry("openai"),
      ProviderEntry {
        id: "openai",
        label: "OpenAI (not set up)".to_owned(),
        checked: true
      }
    );
    assert_eq!(providers_title("openai"), "Provider: OpenAI");
    assert_eq!(providers_title("xai"), "Provider: xAI");
  }

  #[test]
  fn provider_items_name_known_providers_only() {
    assert_eq!(
      Tray::action(&MenuId::new("provider:openai")),
      Some(MenuAction::Provider("openai"))
    );
    assert_eq!(
      Tray::action(&MenuId::new("provider:xai")),
      Some(MenuAction::Provider("xai"))
    );
    assert_eq!(Tray::action(&MenuId::new("provider:other")), None);
    assert_eq!(Tray::action(&MenuId::new("settings")), Some(MenuAction::Settings));
  }

  #[test]
  fn the_context_submenu_resets_then_shows_and_every_item_resolves() {
    for (action, _) in CONTEXT_ITEMS {
      assert_eq!(Tray::action(&MenuId::new(item_id(action))), Some(action));
    }
    for (id, action) in ITEMS {
      assert_eq!(Tray::action(&MenuId::new(id)), Some(action), "{id}");
    }
    assert_eq!(Tray::action(&MenuId::new("context")), None);
  }
}
