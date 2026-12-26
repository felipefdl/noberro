//! The menu bar item: its icon follows the phase, a primary click toggles the session, and the secondary click opens
//! the menu. Lives on the main thread.

use std::borrow::Cow;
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
  /// Turn the floating panel into the orb, or the orb back into the panel.
  ToggleOrb,
  /// Ask for a spoken catch-up.
  Brief,
  /// Turn agent notifications on or off.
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
  ("orb-toggle", MenuAction::ToggleOrb),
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

fn chat_label(orb: bool, unread: usize) -> Cow<'static, str> {
  let title = if orb { "Open Chat" } else { "Chat" };
  if unread == 0 {
    Cow::Borrowed(title)
  } else {
    Cow::Owned(format!("{title} ({unread} unread)"))
  }
}

/// The orb item's label: what it does while the panel is, or is not, `minimized` to the orb.
const fn orb_label(minimized: bool) -> &'static str {
  if minimized {
    "Expand to panel"
  } else {
    "Minimize to orb"
  }
}

/// The ids of the submenus, which ask for nothing themselves.
const CONTEXT_ID: &str = "context";
const PROVIDERS_ID: &str = "providers";

/// What the menu's symbols follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
  /// A conversation is open.
  active: bool,
  /// The panel is minimized to the orb.
  minimized: bool,
}

/// The SF Symbol beside the item `id`.
fn symbol(id: &MenuId, shown: Shown) -> Option<&'static str> {
  if id == CONTEXT_ID {
    return Some("text.quote");
  }
  if id == PROVIDERS_ID {
    return Some("cpu");
  }
  Some(match Tray::action(id)? {
    MenuAction::Talk if shown.active => "phone.down",
    MenuAction::EndVoice => "phone.down",
    MenuAction::Talk | MenuAction::StartVoice => "waveform",
    MenuAction::Chat => "bubble.left",
    MenuAction::ToggleOrb if shown.minimized => "macwindow",
    MenuAction::ToggleOrb => "arrow.down.right.and.arrow.up.left",
    MenuAction::Brief => "list.bullet",
    MenuAction::Watch => "bell",
    MenuAction::Mute => "mic.slash",
    MenuAction::ResetContext => "square.and.pencil",
    MenuAction::ShowContext => "doc.text",
    MenuAction::Settings => "gearshape",
    MenuAction::Update => "arrow.clockwise",
    MenuAction::Quit => "power",
    MenuAction::Provider(_) => return None,
  })
}

/// The tray item and its menu.
pub struct Tray {
  icon: TrayIcon,
  menu: Menu,
  talk: MenuItem,
  chat: MenuItem,
  unread_shown: usize,
  /// The two items the orb replaces. The native menu exposes no shortcut getter.
  #[cfg(any(target_os = "macos", target_os = "windows"))]
  orb_shortcuts: std::cell::Cell<(Option<Accelerator>, Option<Accelerator>)>,
  orb: MenuItem,
  brief: MenuItem,
  watch: CheckMenuItem,
  mute: CheckMenuItem,
  reset: MenuItem,
  show_context: MenuItem,
  settings: MenuItem,
  providers: Submenu,
  /// One item per entry of [`PROVIDERS`], in its order.
  provider_items: Vec<CheckMenuItem>,
  notice: MenuItem,
  notice_shown: bool,
  /// Restart to update, shown above Quit only while an update waits.
  update: MenuItem,
  update_shown: bool,
  shown: Shown,
  /// The picture shown, and whether it has the dot of an update that waits.
  glyph: (Glyph, bool),
  images: HashMap<(Glyph, bool), Icon>,
}

impl Tray {
  /// Adds the item to the menu bar, with `current` as the provider in use.
  pub fn new(state: &AppState, current: &str) -> Result<Self, String> {
    let id = item_id;
    let talk = MenuItem::with_id(id(MenuAction::Talk), "Talk", true, None);
    let chat = MenuItem::with_id(id(MenuAction::Chat), chat_label(false, 0), true, None);
    let orb = MenuItem::with_id(id(MenuAction::ToggleOrb), orb_label(false), true, None);
    let brief = MenuItem::with_id(id(MenuAction::Brief), "Brief me", true, None);
    let context = Submenu::with_id(CONTEXT_ID, CONTEXT_TITLE, true);
    let [reset, show_context] = CONTEXT_ITEMS.map(|(action, label)| MenuItem::with_id(id(action), label, true, None));
    context
      .append_items(&[&reset, &show_context])
      .map_err(|error| error.to_string())?;
    let toggle = |action, label: &str, checked| CheckMenuItem::with_id(id(action), label, true, checked, None);
    let watch = toggle(MenuAction::Watch, Shortcut::Watch.name(), state.watching());
    let mute = toggle(MenuAction::Mute, "Mute microphone", state.muted);
    let settings = MenuItem::with_id(id(MenuAction::Settings), "Settings...", true, None);
    let notice = MenuItem::new("", false, None);
    let quit = MenuItem::with_id(id(MenuAction::Quit), format!("Quit {APP_NAME}"), true, None);
    let update = MenuItem::with_id(id(MenuAction::Update), "", true, None);
    let providers = Submenu::with_id(PROVIDERS_ID, providers_title(current), true);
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
        &orb,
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
    let glyph = glyph(state);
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
      unread_shown: 0,
      #[cfg(any(target_os = "macos", target_os = "windows"))]
      orb_shortcuts: std::cell::Cell::default(),
      orb,
      brief,
      watch,
      mute,
      reset,
      show_context,
      settings,
      providers,
      provider_items,
      notice,
      notice_shown: false,
      update,
      update_shown: false,
      shown: Shown {
        active: state.phase.is_active(),
        minimized: false,
      },
      glyph,
      images,
    };
    tray.update(state);
    tray.show_symbols();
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
    let chat = MenuItem::with_id(
      self.chat.id().clone(),
      chat_label(true, self.unread_shown),
      self.chat.is_enabled(),
      chat_key,
    );
    let menu = Menu::new();
    // The way back to the panel comes first here; the tray keeps it below Chat.
    menu.append(&self.orb)?;
    for item in &self.menu.items() {
      menu.append(match item {
        MenuItemKind::MenuItem(i) if i.id() == self.orb.id() => continue,
        MenuItemKind::MenuItem(i) if i.id() == self.talk.id() => &voice,
        MenuItemKind::MenuItem(i) if i.id() == self.chat.id() => &chat,
        MenuItemKind::MenuItem(i) => i,
        MenuItemKind::Submenu(i) => i,
        MenuItemKind::Predefined(i) => i,
        MenuItemKind::Check(i) => i,
        MenuItemKind::Icon(i) => i,
      })?;
    }
    let shown = Shown {
      active,
      minimized: true,
    };
    platform::set_menu_symbols(&menu, &|id| symbol(id, shown));
    Ok(menu)
  }

  /// Shows the global shortcuts next to their menu items.
  pub fn set_hotkeys(&self, config: &Config, registered: impl Fn(Shortcut) -> bool) {
    let accelerator = |which: Shortcut| {
      registered(which)
        .then(|| which.spec(config).trim().parse::<Accelerator>().ok())
        .flatten()
    };
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    self
      .orb_shortcuts
      .set((accelerator(Shortcut::Talk), accelerator(Shortcut::Chat)));
    let results = [
      self.talk.set_accelerator(accelerator(Shortcut::Talk)),
      self.chat.set_accelerator(accelerator(Shortcut::Chat)),
      self.orb.set_accelerator(accelerator(Shortcut::Orb)),
      self.brief.set_accelerator(accelerator(Shortcut::Brief)),
      self.watch.set_accelerator(accelerator(Shortcut::Watch)),
      self.mute.set_accelerator(accelerator(Shortcut::Mute)),
      self.reset.set_accelerator(accelerator(Shortcut::NewConversation)),
      self.show_context.set_accelerator(accelerator(Shortcut::ShowContext)),
      self.settings.set_accelerator(accelerator(Shortcut::Settings)),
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

  /// Keeps the orb item's label in line with whether the panel is `minimized`.
  pub fn set_minimized(&mut self, minimized: bool) {
    if self.shown.minimized != minimized {
      self.shown.minimized = minimized;
      self.orb.set_text(orb_label(minimized));
      self.show_symbols();
    }
  }

  fn show_symbols(&self) {
    platform::set_menu_symbols(&self.menu, &|id| symbol(id, self.shown));
  }

  /// Brings the icon, the tooltip, and the menu in line with `state`.
  pub fn update(&mut self, state: &AppState) {
    let glyph = glyph(state);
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
    let unread = state.unread_count();
    if self.unread_shown != unread {
      self.chat.set_text(chat_label(false, unread));
      self.unread_shown = unread;
    }
    self.watch.set_checked(state.watching());
    self.mute.set_checked(state.muted);
    self.show_notice(state.notice.as_deref());
    let update_shown = self.update_shown;
    self.show_update(state.update.ready().map(update_label));
    let active = state.phase.is_active();
    if self.shown.active != active || self.update_shown != update_shown {
      self.shown.active = active;
      self.show_symbols();
    }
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
        platform::set_orange_title(&self.update, &text);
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
  let update = if state.update.ready().is_some() {
    ", update ready"
  } else {
    ""
  };
  format!("{APP_NAME}: {}{update}", phase_label(&state.phase, state.muted))
}

const fn glyph(state: &AppState) -> (Glyph, bool) {
  (
    Glyph::for_phase(&state.phase, state.muted),
    state.update.ready().is_some(),
  )
}

/// The icon for `glyph`, drawn once and kept.
fn image(images: &mut HashMap<(Glyph, bool), Icon>, glyph: (Glyph, bool)) -> Result<Icon, String> {
  if let Some(image) = images.get(&glyph) {
    return Ok(image.clone());
  }
  let image = Icon::from_rgba_with_scale(glyph.0.rgba(glyph.1), icons::SIDE, icons::SIDE, f64::from(icons::SCALE))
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
    assert_eq!(
      entry("meta"),
      ProviderEntry {
        id: "meta",
        label: "Muse (not set up)".to_owned(),
        checked: false
      }
    );
    assert_eq!(providers_title("openai"), "Provider: OpenAI");
    assert_eq!(providers_title("xai"), "Provider: xAI");
    assert_eq!(providers_title("meta"), "Provider: Muse");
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
    assert_eq!(
      Tray::action(&MenuId::new("provider:meta")),
      Some(MenuAction::Provider("meta"))
    );
    assert_eq!(Tray::action(&MenuId::new("provider:other")), None);
    assert_eq!(Tray::action(&MenuId::new("settings")), Some(MenuAction::Settings));
  }

  #[test]
  fn chat_shows_only_nonzero_unread_counts_in_both_menus() {
    for (unread, tray, orb) in [
      (0, "Chat", "Open Chat"),
      (1, "Chat (1 unread)", "Open Chat (1 unread)"),
      (2, "Chat (2 unread)", "Open Chat (2 unread)"),
    ] {
      assert_eq!(chat_label(false, unread), tray);
      assert_eq!(chat_label(true, unread), orb);
    }
    assert_eq!(Tray::action(&MenuId::new("chat")), Some(MenuAction::Chat));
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

  #[cfg(target_os = "macos")]
  #[test]
  fn every_menu_symbol_exists() {
    use objc2_app_kit::NSImage;
    use objc2_foundation::NSString;

    for id in ITEMS.map(|(id, _)| id).into_iter().chain([CONTEXT_ID, PROVIDERS_ID]) {
      for on in [false, true] {
        let shown = Shown {
          active: on,
          minimized: on,
        };
        let name = symbol(&MenuId::new(id), shown).unwrap();
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None);
        assert!(image.is_some(), "{id}: {name}");
      }
    }
  }
}
