//! The global shortcuts, each for one action of the app.

use std::collections::HashMap;

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use noberro_session::{Config, ShortcutTarget, WriterMode};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HotkeyError {
  #[error("The shortcut {0} is not a key combination. Use a form like Ctrl+Alt+Space in Settings.")]
  Invalid(String),
  #[error("The shortcut {0} is taken by another app. Choose another one.")]
  Taken(String),
  #[error("The shortcut {0} is already the {1} shortcut. Choose another one.")]
  InUse(String, String),
  #[error("Global shortcuts are unavailable: {0}")]
  Unavailable(String),
}

impl HotkeyError {
  pub fn notice(&self) -> String {
    let mut text = self.to_string();
    if matches!(self, Self::InUse(..) | Self::Taken(_)) {
      text.pop();
      text.push_str(" in Settings.");
    }
    text
  }
}

pub fn parse(spec: &str) -> Result<Option<HotKey>, HotkeyError> {
  let spec = spec.trim();
  if spec.is_empty() {
    return Ok(None);
  }
  spec
    .parse::<HotKey>()
    .map(Some)
    .map_err(|_| HotkeyError::Invalid(spec.to_owned()))
}

pub fn name(config: &Config, target: &ShortcutTarget) -> String {
  match target {
    ShortcutTarget::Talk => "Talk",
    ShortcutTarget::Chat => "Chat",
    ShortcutTarget::NextProfile => "Next profile",
    ShortcutTarget::Button { profile, id } => config
      .profile(profile)
      .and_then(|profile| profile.buttons.iter().find(|button| &button.id == id))
      .map_or("Button", |button| &button.name),
    ShortcutTarget::Watch(_) => "Watch agents",
    ShortcutTarget::Orb => "Toggle orb",
    ShortcutTarget::Mute => "Mute microphone",
    ShortcutTarget::NewConversation => "New conversation",
    ShortcutTarget::Context => "Show context",
    ShortcutTarget::Settings => "Settings",
    ShortcutTarget::Profile(id) => config.profile(id).map_or("Profile", |p| &p.name),
    ShortcutTarget::Writer { id, mode } => {
      let writer = config.writer(id).map_or("Writer", |w| w.name.as_str());
      let mode = match mode {
        WriterMode::OneShot => "One shot",
        WriterMode::Discuss => "Discuss",
      };
      return format!("{writer} ({mode})");
    }
  }
  .to_owned()
}

pub fn validate(config: &Config, target: &ShortcutTarget, spec: &str) -> Result<(), HotkeyError> {
  if let Some(key) = parse(spec)?
    && let Some((other, _)) = config.shortcuts().find(|(other, keys)| {
      other != target
        && !matches!((target.scoped_profile(), other.scoped_profile()), (Some(a), Some(b)) if a != b)
        && parse(keys).ok().flatten() == Some(key)
    })
  {
    return Err(HotkeyError::InUse(spec.trim().to_owned(), name(config, &other)));
  }
  Ok(())
}

fn enabled(config: &Config, target: &ShortcutTarget) -> bool {
  let Some(active) = config.active() else {
    return matches!(
      target,
      ShortcutTarget::Writer { .. } | ShortcutTarget::Mute | ShortcutTarget::Settings
    );
  };
  target.scoped_profile().is_none_or(|id| id == &active.id)
    && (!matches!(target, ShortcutTarget::Watch(_)) || active.herdr.enabled)
}

/// Keep all previously registered keys until both the OS and the file accept the edit.
pub fn save_edit(
  hotkeys: Option<&mut Hotkeys>,
  old: &Config,
  new: &Config,
  save: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
  save_with(hotkeys, old, new, save)
}

trait Registration {
  fn reserve(&self, key: HotKey, spec: &str) -> Result<bool, String>;
  fn accept(&mut self, added: Vec<(HotKey, ShortcutTarget)>);
  fn release(&self, key: HotKey);
}

impl Registration for Hotkeys {
  fn reserve(&self, key: HotKey, spec: &str) -> Result<bool, String> {
    if self.held.contains_key(&key) {
      return Ok(false);
    }
    self
      .manager
      .register(key)
      .map_err(|_| HotkeyError::Taken(spec.to_owned()).to_string())?;
    Ok(true)
  }

  fn accept(&mut self, added: Vec<(HotKey, ShortcutTarget)>) {
    self.held.extend(added);
  }

  fn release(&self, key: HotKey) {
    if let Err(error) = self.manager.unregister(key) {
      tracing::warn!(%error, "could not release the old shortcut");
    }
  }
}

fn save_with(
  hotkeys: Option<&mut impl Registration>,
  old: &Config,
  new: &Config,
  save: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
  if old.shortcuts().eq(new.shortcuts()) {
    return save();
  }
  let mut added = Vec::new();
  let result = (|| {
    for (target, spec) in new.shortcuts() {
      if spec.trim().is_empty() || old.shortcuts().any(|(other, value)| other == target && value == spec) {
        continue;
      }
      validate(new, &target, spec).map_err(|error| error.to_string())?;
      let Some(keys) = hotkeys.as_deref() else {
        return Err("Global shortcuts are unavailable.".to_owned());
      };
      if let Some(key) = parse(spec).map_err(|error| error.to_string())?
        && keys.reserve(key, spec)?
      {
        if enabled(new, &target) {
          added.push((key, target));
        } else {
          // Probe the OS before saving, but don't intercept keys for another profile.
          keys.release(key);
        }
      }
    }
    save()
  })();
  if let Some(keys) = hotkeys {
    if result.is_ok() {
      keys.accept(added);
    } else {
      for (key, _) in added {
        keys.release(key);
      }
    }
  }
  result
}

pub struct Hotkeys {
  manager: GlobalHotKeyManager,
  held: HashMap<HotKey, ShortcutTarget>,
}

impl Hotkeys {
  pub fn new() -> Result<Self, HotkeyError> {
    Ok(Self {
      manager: GlobalHotKeyManager::new().map_err(|error| HotkeyError::Unavailable(error.to_string()))?,
      held: HashMap::new(),
    })
  }

  pub fn clear(&mut self) {
    for key in self.held.keys() {
      self.release(*key);
    }
    self.held.clear();
  }

  pub fn sync(&mut self, config: &Config, errors: &mut HashMap<ShortcutTarget, HotkeyError>) {
    let previous = std::mem::take(&mut self.held);
    self.held = Self::sync_with(self, previous, config, errors);
  }

  fn sync_with(
    keyboard: &impl Registration,
    mut previous: HashMap<HotKey, ShortcutTarget>,
    config: &Config,
    errors: &mut HashMap<ShortcutTarget, HotkeyError>,
  ) -> HashMap<HotKey, ShortcutTarget> {
    let mut held = HashMap::new();
    for (target, spec) in config.shortcuts() {
      if !enabled(config, &target) {
        continue;
      }
      let key = match parse(spec) {
        Ok(Some(key)) => key,
        Ok(None) => continue,
        Err(error) => {
          errors.insert(target, error);
          continue;
        }
      };
      if let Some(other) = held.get(&key) {
        errors.insert(target, HotkeyError::InUse(spec.to_owned(), name(config, other)));
      } else if previous.remove(&key).is_some() || keyboard.reserve(key, spec).is_ok() {
        held.insert(key, target);
      } else {
        errors.insert(target, HotkeyError::Taken(spec.to_owned()));
      }
    }
    for key in previous.into_keys() {
      keyboard.release(key);
    }
    held
  }

  pub fn pressed(&self, event: GlobalHotKeyEvent) -> Option<ShortcutTarget> {
    if event.state() != HotKeyState::Pressed {
      return None;
    }
    self
      .held
      .iter()
      .find(|(key, _)| key.id() == event.id())
      .map(|(_, target)| target.clone())
  }
}

#[cfg(test)]
pub mod tests {
  use super::*;

  #[derive(Default)]
  struct Keyboard {
    held: std::cell::RefCell<std::collections::HashSet<HotKey>>,
  }

  impl Registration for Keyboard {
    fn reserve(&self, key: HotKey, _: &str) -> Result<bool, String> {
      if self.held.borrow_mut().insert(key) {
        Ok(true)
      } else {
        Err("Taken".into())
      }
    }
    fn release(&self, key: HotKey) {
      self.held.borrow_mut().remove(&key);
    }
    fn accept(&mut self, _: Vec<(HotKey, ShortcutTarget)>) {}
  }

  pub fn save_candidate(old: &Config, candidate: &Config, taken: Option<&str>) -> Result<(), String> {
    let mut keyboard = Keyboard::default();
    if let Some(spec) = taken {
      keyboard.reserve(parse(spec).unwrap().unwrap(), spec).unwrap();
    }
    save_with(Some(&mut keyboard), old, candidate, || Ok(()))
  }

  #[test]
  fn os_refusal_and_disk_failure_leave_the_previous_key_registered() {
    let old = Config::default();
    let mut new = old.clone();
    new.set_shortcut(&ShortcutTarget::Talk, "Ctrl+Alt+Y".into()).unwrap();
    let previous = parse(&old.hotkey).unwrap().unwrap();
    let candidate = parse(&new.hotkey).unwrap().unwrap();
    let mut keyboard = Keyboard::default();
    keyboard.held.get_mut().extend([previous, candidate]);
    assert_eq!(
      save_with(Some(&mut keyboard), &old, &new, || panic!("saved a refused binding")),
      Err("Taken".into())
    );
    keyboard.release(candidate);
    assert!(save_with(Some(&mut keyboard), &old, &new, || Err("Disk full".into())).is_err());
    assert!(keyboard.held.get_mut().contains(&previous));
    assert!(!keyboard.held.get_mut().contains(&candidate));
    save_with(Some(&mut keyboard), &old, &new, || Ok(())).unwrap();
    assert!(keyboard.held.get_mut().contains(&candidate));
  }

  #[test]
  fn targets_share_one_namespace_including_both_writer_modes() {
    let mut config = Config::default();
    let id = config.writers.first().unwrap().id.clone();
    let shot = ShortcutTarget::Writer {
      id: id.clone(),
      mode: WriterMode::OneShot,
    };
    let discuss = ShortcutTarget::Writer {
      id,
      mode: WriterMode::Discuss,
    };
    config.set_shortcut(&shot, "Ctrl+Alt+Y".into()).unwrap();
    for other in [
      ShortcutTarget::Talk,
      ShortcutTarget::Profile(config.profiles.first().unwrap().id.clone()),
      discuss,
    ] {
      assert!(
        matches!(validate(&config, &other, "Control+Alt+Y"), Err(HotkeyError::InUse(_, label)) if label.contains("One shot"))
      );
    }
    assert_eq!(validate(&config, &shot, "Ctrl+Alt+Y"), Ok(()));
  }

  #[test]
  fn scoped_bindings_move_with_the_active_profile_and_herdr() {
    let mut config = Config::default();
    let coding = config.active().unwrap().id.clone();
    let home = config.add_profile(noberro_session::Preset::Home).unwrap();
    let id = config.add_button(&home, "Studio", "Check the lights.").unwrap();
    let studio = ShortcutTarget::Button {
      profile: home.clone(),
      id,
    };
    let watch = ShortcutTarget::Watch(coding.clone());
    let shared = "Ctrl+Alt+Y";
    let key = parse(shared).unwrap().unwrap();
    config.set_shortcut(&watch, shared.into()).unwrap();
    assert_eq!(validate(&config, &studio, "Control+Alt+Y"), Ok(()));
    config.set_shortcut(&studio, shared.into()).unwrap();
    let other = ShortcutTarget::Watch(home.clone());
    assert!(matches!(validate(&config, &other, shared), Err(HotkeyError::InUse(..))));
    let keyboard = Keyboard::default();
    let mut errors = HashMap::new();
    let held = Hotkeys::sync_with(&keyboard, HashMap::new(), &config, &mut errors);
    assert_eq!(held.get(&key), Some(&watch));
    config.activate(&home).unwrap();
    let held = Hotkeys::sync_with(&keyboard, held, &config, &mut errors);
    assert_eq!(held.get(&key), Some(&studio));
    config.profile_mut(&coding).unwrap().herdr.enabled = false;
    config.activate(&coding).unwrap();
    let held = Hotkeys::sync_with(&keyboard, held, &config, &mut errors);
    assert!(!held.contains_key(&key));
    assert!(!keyboard.held.borrow().contains(&key));
    assert!(errors.is_empty());
  }

  #[test]
  fn even_inactive_buttons_cannot_shadow_a_global_profile_or_writer_key() {
    let mut config = Config::default();
    let home = config.add_profile(noberro_session::Preset::Home).unwrap();
    let id = config.add_button(&home, "Lights", "Check the lights.").unwrap();
    let button = ShortcutTarget::Button { profile: home, id };
    for target in [
      ShortcutTarget::Talk,
      ShortcutTarget::Profile(config.active().unwrap().id.clone()),
      ShortcutTarget::Writer {
        id: config.writers.first().unwrap().id.clone(),
        mode: WriterMode::Discuss,
      },
    ] {
      config.set_shortcut(&target, "Ctrl+Alt+Y".into()).unwrap();
      assert!(matches!(
        validate(&config, &button, "Control+Alt+Y"),
        Err(HotkeyError::InUse(..))
      ));
      config.set_shortcut(&target, String::new()).unwrap();
    }
    assert!(
      ShortcutTarget::FIXED
        .iter()
        .all(|target| target.scoped_profile().is_none())
    );
  }

  #[test]
  fn a_refused_or_conflicting_binding_never_reaches_disk() {
    let old = Config::default();
    let mut new = old.clone();
    for spec in [old.hotkey.as_str(), "Ctrl+Alt+Y", "Ctrl+Banana"] {
      new.set_shortcut(&ShortcutTarget::Settings, spec.to_owned()).unwrap();
      assert!(save_edit(None, &old, &new, || panic!("saved rejected binding")).is_err());
    }
    new.set_shortcut(&ShortcutTarget::Settings, String::new()).unwrap();
    assert_eq!(save_edit(None, &old, &new, || Ok(())), Ok(()));
  }
}
