//! The global shortcuts for voice, spoken catch-up, Watch, Chat, and the orb.

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

/// Why a shortcut is not active.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HotkeyError {
  /// The text does not name a key combination.
  #[error("The shortcut {0} is not a key combination. Use a form like Ctrl+Alt+Space in Settings.")]
  Invalid(String),
  /// The system refused it, usually because another app holds it.
  #[error("The shortcut {0} is taken by another app. Choose another one in Settings.")]
  Taken(String),
  /// Another of the app's shortcuts already uses it; the text names that one.
  #[error("The shortcut {0} is already the {1} shortcut. Choose another one in Settings.")]
  InUse(String, &'static str),
  /// Global shortcuts are unavailable.
  #[error("Global shortcuts are unavailable: {0}")]
  Unavailable(String),
}

/// The shortcut in `spec`, or `None` for a blank one (no shortcut).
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

/// Which global shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
  /// Starts or stops a session.
  Talk,
  /// Asks for a spoken catch-up.
  Brief,
  /// Turns Watch on and off.
  Watch,
  /// Opens Chat and focuses the message field.
  Chat,
  /// Switches between the floating orb and Chat.
  Orb,
}

impl Shortcut {
  /// Every shortcut, in registration order.
  pub const ALL: [Self; 5] = [Self::Talk, Self::Brief, Self::Watch, Self::Chat, Self::Orb];

  /// The action's name in Settings.
  pub const fn name(self) -> &'static str {
    match self {
      Self::Talk => "Talk",
      Self::Brief => "Brief me",
      Self::Watch => "Tell me when an agent is ready",
      Self::Chat => "Chat",
      Self::Orb => "Toggle orb",
    }
  }
}

/// The registered shortcuts. Lives on the main thread.
pub struct Hotkeys {
  manager: GlobalHotKeyManager,
  talk: Option<HotKey>,
  brief: Option<HotKey>,
  watch: Option<HotKey>,
  chat: Option<HotKey>,
  orb: Option<HotKey>,
}

impl Hotkeys {
  /// Connects to the system's shortcut service.
  pub fn new() -> Result<Self, HotkeyError> {
    let manager = GlobalHotKeyManager::new().map_err(|error| HotkeyError::Unavailable(error.to_string()))?;
    Ok(Self {
      manager,
      talk: None,
      brief: None,
      watch: None,
      chat: None,
      orb: None,
    })
  }

  /// Replaces the `which` shortcut with `spec`. On failure no shortcut stays registered for it, so the old one does
  /// not linger under a setting that names another.
  pub fn set(&mut self, which: Shortcut, spec: &str) -> Result<(), HotkeyError> {
    if let Some(old) = self.slot(which).take()
      && let Err(error) = self.manager.unregister(old)
    {
      tracing::warn!(%error, "could not release the old shortcut");
    }
    let Some(hotkey) = parse(spec)? else {
      return Ok(());
    };
    if let Some(other) = Shortcut::ALL
      .into_iter()
      .find(|other| *other != which && *self.slot(*other) == Some(hotkey))
    {
      return Err(HotkeyError::InUse(spec.trim().to_owned(), other.name()));
    }
    self.manager.register(hotkey).map_err(|error| {
      tracing::warn!(%error, spec, "could not register the shortcut");
      HotkeyError::Taken(spec.trim().to_owned())
    })?;
    tracing::info!(spec, ?which, "shortcut registered");
    *self.slot(which) = Some(hotkey);
    Ok(())
  }

  const fn slot(&mut self, which: Shortcut) -> &mut Option<HotKey> {
    match which {
      Shortcut::Talk => &mut self.talk,
      Shortcut::Brief => &mut self.brief,
      Shortcut::Watch => &mut self.watch,
      Shortcut::Chat => &mut self.chat,
      Shortcut::Orb => &mut self.orb,
    }
  }

  /// The shortcut `event` presses, if it is a press of one.
  pub fn pressed(&self, event: GlobalHotKeyEvent) -> Option<Shortcut> {
    if event.state() != HotKeyState::Pressed {
      return None;
    }
    [
      (self.talk, Shortcut::Talk),
      (self.brief, Shortcut::Brief),
      (self.watch, Shortcut::Watch),
      (self.chat, Shortcut::Chat),
      (self.orb, Shortcut::Orb),
    ]
    .into_iter()
    .find(|(hotkey, _)| hotkey.is_some_and(|hotkey| hotkey.id() == event.id()))
    .map(|(_, which)| which)
  }
}

#[cfg(test)]
mod tests {
  use global_hotkey::hotkey::{Code, Modifiers};

  use super::*;

  #[test]
  fn the_default_and_other_spellings_parse() {
    let hotkey = parse("Ctrl+Alt+Space").unwrap().unwrap();
    assert_eq!(
      hotkey,
      HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space)
    );
    assert_eq!(parse(" cmd+shift+KeyK ").unwrap().unwrap().key, Code::KeyK);
    assert_eq!(parse("Option+F5").unwrap().unwrap().mods, Modifiers::ALT);
  }

  #[test]
  fn blank_means_no_shortcut_and_nonsense_is_named_in_the_error() {
    assert_eq!(parse("  "), Ok(None));
    let error = parse("Ctrl+Banana").unwrap_err();
    assert_eq!(error, HotkeyError::Invalid("Ctrl+Banana".to_owned()));
    assert!(error.to_string().contains("Ctrl+Banana"));
  }
}
