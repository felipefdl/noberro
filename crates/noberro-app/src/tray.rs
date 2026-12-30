//! Menu bar presentation. Empty sections contribute neither items nor separators.

use std::collections::HashMap;

use noberro_session::{Config, ShortcutTarget};
use tray_icon::menu::accelerator::Accelerator;
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::app::WriterActivity;
use crate::hotkey;
use crate::icons::{self, Glyph};
use crate::platform;
use crate::state::{AppState, phase_label, update_label};

pub const APP_NAME: &str = "Noberro";
const WRITER_PREFIX: &str = "writer:";
const PROFILE_PREFIX: &str = "profile:";
const BUTTON_PREFIX: &str = "button:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
  Talk,
  StartVoice,
  EndVoice,
  Chat,
  ToggleOrb,
  Watch,
  Mute,
  Settings,
  Update,
  Quit,
}

const ITEMS: [(&str, MenuAction, &str); 10] = [
  ("talk", MenuAction::Talk, "waveform"),
  ("start-voice", MenuAction::StartVoice, "waveform"),
  ("end-voice", MenuAction::EndVoice, "phone.down"),
  ("chat", MenuAction::Chat, "bubble.left"),
  ("orb-toggle", MenuAction::ToggleOrb, "macwindow"),
  ("watch", MenuAction::Watch, "bell"),
  ("mute", MenuAction::Mute, "mic.slash"),
  ("settings", MenuAction::Settings, "gearshape"),
  ("update", MenuAction::Update, "arrow.clockwise"),
  ("quit", MenuAction::Quit, "power"),
];

fn symbol(id: &MenuId, active: bool) -> Option<&'static str> {
  match id.as_ref() {
    "profiles" => Some("person.2"),
    "writers" => Some("pencil.line"),
    "talk" if active => Some("phone.down"),
    name if name.starts_with(BUTTON_PREFIX) => Some("list.bullet"),
    _ => ITEMS
      .iter()
      .find(|(name, _, _)| id == *name)
      .map(|(_, _, symbol)| *symbol),
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row<'a> {
  Talk,
  Chat,
  Buttons(&'a [noberro_session::ButtonConfig]),
  Watch,
  Profiles,
  Writers,
  Mute,
  Update,
  Settings,
  Quit,
  Separator,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Assistant {
  None,
  Conversation,
  Agents,
}

#[derive(Clone, Copy)]
struct Gates<'a> {
  buttons: &'a [noberro_session::ButtonConfig],
  assistant: Assistant,
  writers: bool,
  capture: bool,
  update: bool,
}

impl<'a> Gates<'a> {
  fn new(config: &'a Config, state: &AppState, capture: bool) -> Self {
    Self {
      buttons: config.active().map_or(&[], |profile| profile.buttons.as_slice()),
      assistant: match config.active() {
        None => Assistant::None,
        Some(profile) if profile.herdr.enabled => Assistant::Agents,
        Some(_) => Assistant::Conversation,
      },
      writers: !config.writers.is_empty(),
      capture,
      update: state.update.ready().is_some(),
    }
  }

  fn rows(self) -> impl Iterator<Item = Row<'a>> {
    let mut started = false;
    let profile = self.assistant != Assistant::None;
    let agents = self.assistant == Assistant::Agents;
    [
      [profile.then_some(Row::Talk), profile.then_some(Row::Chat)],
      [
        (!self.buttons.is_empty()).then_some(Row::Buttons(self.buttons)),
        agents.then_some(Row::Watch),
      ],
      [profile.then_some(Row::Profiles), self.writers.then_some(Row::Writers)],
      [self.capture.then_some(Row::Mute), self.update.then_some(Row::Update)],
      [Some(Row::Settings), Some(Row::Quit)],
    ]
    .into_iter()
    .flat_map(move |section| {
      let nonempty = section.iter().any(Option::is_some);
      let separator = (started && nonempty).then_some(Row::Separator);
      started |= nonempty;
      separator.into_iter().chain(section.into_iter().flatten())
    })
  }
}

pub struct Tray {
  icon: TrayIcon,
  menu: Menu,
  glyph: (Glyph, bool),
  images: HashMap<(Glyph, bool), Icon>,
  #[cfg(any(target_os = "macos", target_os = "windows"))]
  talk_key: Option<Accelerator>,
}

impl Tray {
  pub fn new(state: &AppState) -> Result<Self, String> {
    let menu = Menu::new();
    let glyph = glyph(state);
    let mut images = HashMap::new();
    let image = image(&mut images, glyph)?;
    let builder = TrayIconBuilder::new().with_id(APP_NAME);
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(image);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(image);
    let icon = builder
      .with_menu(Box::new(menu.clone()))
      .with_menu_on_left_click(false)
      .build()
      .map_err(|error| error.to_string())?;
    Ok(Self {
      icon,
      menu,
      glyph,
      images,
      #[cfg(any(target_os = "macos", target_os = "windows"))]
      talk_key: None,
    })
  }

  #[cfg(target_os = "windows")]
  pub fn icon(&self) -> TrayIcon {
    self.icon.clone()
  }

  #[cfg(any(target_os = "macos", target_os = "windows"))]
  pub fn orb_menu(&self, active: bool) -> Result<Menu, tray_icon::menu::Error> {
    use tray_icon::menu::MenuItemKind;
    let menu = Menu::new();
    menu.append(&MenuItem::with_id("orb-toggle", "Expand to panel", true, None))?;
    let (id, label) = if active {
      ("end-voice", "End voice")
    } else {
      ("start-voice", "Talk")
    };
    let voice = MenuItem::with_id(id, label, true, self.talk_key);
    for item in &self.menu.items() {
      menu.append(match item {
        MenuItemKind::MenuItem(i) if i.id() == "talk" => &voice,
        MenuItemKind::MenuItem(i) => i,
        MenuItemKind::Submenu(i) => i,
        MenuItemKind::Predefined(i) => i,
        MenuItemKind::Check(i) => i,
        MenuItemKind::Icon(i) => i,
      })?;
    }
    platform::set_menu_symbols(&menu, &|id| symbol(id, active));
    Ok(menu)
  }

  pub fn writer(id: &MenuId) -> Option<&str> {
    id.as_ref().strip_prefix(WRITER_PREFIX)
  }
  pub fn profile(id: &MenuId) -> Option<&str> {
    id.as_ref().strip_prefix(PROFILE_PREFIX)
  }
  pub fn button(id: &MenuId) -> Option<(&str, &str)> {
    id.as_ref().strip_prefix(BUTTON_PREFIX)?.split_once(':')
  }

  pub fn action(id: &MenuId) -> Option<MenuAction> {
    ITEMS
      .iter()
      .find(|(name, _, _)| id == *name)
      .map(|(_, action, _)| *action)
  }

  pub fn update(
    &mut self,
    state: &AppState,
    config: &Config,
    writers: &WriterActivity,
    registered: impl Fn(&ShortcutTarget) -> bool,
  ) {
    let capture = writers.capture(state);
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
    let mut tooltip = format!("{APP_NAME}: {}", phase_label(&state.phase, capture.unwrap_or(false)));
    if let Some(profile) = config.active() {
      tooltip.push_str(" · ");
      tooltip.push_str(&profile.name);
    }
    if let Some(text) = &state.notice {
      tooltip.push('\n');
      tooltip.push_str(text);
    }
    platform::label_status_item(&self.icon, &tooltip);
    if let Err(error) = self.icon.set_tooltip(Some(tooltip)) {
      tracing::debug!(%error, "could not set the tooltip");
    }
    self
      .icon
      .set_show_menu_on_left_click(config.active().is_none() || writers.is_open());
    let accelerator = |target: ShortcutTarget| {
      if !registered(&target) {
        return None;
      }
      config
        .shortcuts()
        .find(|(action, _)| *action == target)?
        .1
        .trim()
        .parse::<Accelerator>()
        .ok()
    };
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
      self.talk_key = accelerator(ShortcutTarget::Talk);
    }
    if let Err(error) = self.populate(state, config, writers, capture, accelerator) {
      tracing::warn!(%error, "could not update the tray menu");
    }
  }

  fn append_buttons(
    &self,
    profile: &noberro_session::ProfileId,
    buttons: &[noberro_session::ButtonConfig],
    key: &impl Fn(ShortcutTarget) -> Option<Accelerator>,
  ) -> Result<(), tray_icon::menu::Error> {
    for button in buttons {
      self.menu.append(&MenuItem::with_id(
        format!("{BUTTON_PREFIX}{profile}:{}", button.id),
        button.name.replace('&', "&&"),
        true,
        key(ShortcutTarget::Button {
          profile: profile.clone(),
          id: button.id.clone(),
        }),
      ))?;
    }
    Ok(())
  }

  fn populate(
    &self,
    state: &AppState,
    config: &Config,
    writers: &WriterActivity,
    capture: Option<bool>,
    key: impl Fn(ShortcutTarget) -> Option<Accelerator>,
  ) -> Result<(), tray_icon::menu::Error> {
    let profile = config.active();
    let active = state.phase.is_active();
    let gates = Gates::new(config, state, capture.is_some());
    let menu = &self.menu;
    for _ in menu.items() {
      menu.remove_at(0);
    }
    for row in gates.rows() {
      match row {
        Row::Separator => menu.append(&PredefinedMenuItem::separator())?,
        Row::Talk => menu.append(&MenuItem::with_id(
          "talk",
          if active { "Stop" } else { "Talk" },
          true,
          key(ShortcutTarget::Talk),
        ))?,
        Row::Chat => {
          let unread = state.unread_count();
          let label = if unread == 0 {
            "Chat".to_owned()
          } else {
            format!("Chat ({unread} unread)")
          };
          menu.append(&MenuItem::with_id("chat", label, true, key(ShortcutTarget::Chat)))?;
        }
        Row::Buttons(buttons) => {
          let Some(selected) = profile else { continue };
          self.append_buttons(&selected.id, buttons, &key)?;
        }
        Row::Watch => {
          let Some(selected) = profile else { continue };
          menu.append(&CheckMenuItem::with_id(
            "watch",
            "Watch agents",
            true,
            state.watching(),
            key(ShortcutTarget::Watch(selected.id.clone())),
          ))?;
        }
        Row::Profiles => {
          let Some(selected) = profile else { continue };
          let submenu = Submenu::with_id("profiles", selected.name.replace('&', "&&"), true);
          for p in &config.profiles {
            submenu.append(&CheckMenuItem::with_id(
              format!("{PROFILE_PREFIX}{}", p.id),
              p.name.replace('&', "&&"),
              true,
              p.id == selected.id,
              key(ShortcutTarget::Profile(p.id.clone())),
            ))?;
          }
          menu.append(&submenu)?;
        }
        Row::Writers => {
          let submenu = Submenu::with_id("writers", "Writers", true);
          for writer in &config.writers {
            let mode = writers.mode(&writer.id);
            let target = ShortcutTarget::Writer {
              id: writer.id.clone(),
              mode,
            };
            submenu.append(&MenuItem::with_id(
              format!("{WRITER_PREFIX}{}", writer.id),
              hotkey::name(config, &target).replace('&', "&&"),
              true,
              key(target),
            ))?;
          }
          menu.append(&submenu)?;
        }
        Row::Mute => menu.append(&CheckMenuItem::with_id(
          "mute",
          "Mute microphone",
          true,
          capture.unwrap_or_default(),
          key(ShortcutTarget::Mute),
        ))?,
        Row::Update => {
          let update = MenuItem::with_id("update", "Restart to update", true, None);
          menu.append(&update)?;
          if let Some(version) = state.update.ready() {
            platform::set_orange_title(&update, &update_label(version));
          }
        }
        Row::Settings => menu.append(&MenuItem::with_id(
          "settings",
          "Settings...",
          true,
          key(ShortcutTarget::Settings),
        ))?,
        Row::Quit => menu.append(&MenuItem::with_id("quit", "Quit Noberro", true, None))?,
      }
    }
    platform::set_menu_symbols(menu, &|id| symbol(id, active));
    Ok(())
  }
}

const fn glyph(state: &AppState) -> (Glyph, bool) {
  (
    Glyph::for_phase(&state.phase, state.muted),
    state.update.ready().is_some(),
  )
}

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
  fn buttons_follow_profile_order_and_edits_independently_of_watch() {
    let mut config = Config::default();
    let home = config.add_profile(noberro_session::Preset::Home).unwrap();
    let state = AppState::new();
    let available = |config: &Config| {
      let mut names = Vec::new();
      for row in Gates::new(config, &state, false).rows() {
        match row {
          Row::Buttons(buttons) => names.extend(buttons.iter().map(|button| button.name.clone())),
          Row::Watch => names.push("Watch".into()),
          _ => {}
        }
      }
      names
    };
    assert_eq!(available(&config).len(), 2);
    config.activate(&home).unwrap();
    assert_eq!(available(&config), Vec::<String>::new());
    let first = config.add_button(&home, "Morning", "Read the weather.").unwrap();
    let second = config.add_button(&home, "Lights", "Check the lights.").unwrap();
    assert_eq!(available(&config), ["Morning", "Lights"]);
    config.profile_mut(&home).unwrap().herdr.enabled = true;
    config.reorder_button(&home, &second, 0).unwrap();
    assert_eq!(available(&config), ["Lights", "Morning", "Watch"]);
    config.reorder_button(&home, &second, 1).unwrap();
    assert_eq!(available(&config), ["Morning", "Lights", "Watch"]);
    config
      .update_button(&home, &first, "Weather", "Read the weather.")
      .unwrap();
    config.delete_button(&home, &second).unwrap();
    assert_eq!(available(&config), ["Weather", "Watch"]);
    config.delete_button(&home, &first).unwrap();
    assert_eq!(available(&config), ["Watch"]);
  }

  #[test]
  fn empty_sections_disappear_in_every_menu_state() {
    for mask in 0_u8..32 {
      let profile = mask & 1 != 0;
      let agents = profile && mask & 2 != 0;
      let gates = Gates {
        buttons: &[],
        assistant: if agents {
          Assistant::Agents
        } else if profile {
          Assistant::Conversation
        } else {
          Assistant::None
        },
        writers: mask & 4 != 0,
        capture: mask & 8 != 0,
        update: mask & 16 != 0,
      };
      let rows = gates.rows().collect::<Vec<_>>();
      assert!(rows.ends_with(&[Row::Settings, Row::Quit]));
      assert_ne!(rows.first(), Some(&Row::Separator));
      assert!(!rows.windows(2).any(|pair| pair == [Row::Separator, Row::Separator]));
      for row in [Row::Talk, Row::Chat, Row::Profiles] {
        assert_eq!(rows.contains(&row), profile);
      }
      assert_eq!(rows.contains(&Row::Watch), agents);
      assert_eq!(rows.contains(&Row::Writers), gates.writers);
      assert_eq!(rows.contains(&Row::Mute), gates.capture);
      assert_eq!(rows.contains(&Row::Update), gates.update);
      assert_eq!(
        rows.iter().filter(|row| **row == Row::Separator).count(),
        [profile, agents, profile || gates.writers, gates.capture || gates.update]
          .into_iter()
          .filter(|on| *on)
          .count()
      );
    }
  }
}
