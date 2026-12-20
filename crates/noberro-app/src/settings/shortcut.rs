//! Recording the global shortcut: a key press in the Settings window becomes the text the config keeps, such as
//! `Ctrl+Alt+Space`. Pure, so the tests cover every key the recorder accepts.

use gpui_kit::Modifiers;

/// What a key press means while the recorder listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recorded {
  /// A combination to use.
  Shortcut(String),
  /// Escape alone: stop listening and keep the shortcut.
  Cancel,
  /// Backspace or Delete alone: no shortcut.
  Clear,
  /// A key that cannot start a session by itself, or one the system shortcut service does not know.
  Refused(&'static str),
}

/// The meaning of pressing `key` (GPUI's name, such as `space`, `k`, or `f5`) with `modifiers`.
pub fn record(modifiers: Modifiers, key: &str) -> Recorded {
  let held = modifiers.control || modifiers.alt || modifiers.platform;
  if !held && !modifiers.shift {
    match key {
      "escape" => return Recorded::Cancel,
      "backspace" | "delete" => return Recorded::Clear,
      _ => {}
    }
  }
  let Some(name) = key_name(key) else {
    return Recorded::Refused("That key cannot be part of a shortcut.");
  };
  if !held && !is_function_key(&name) {
    return Recorded::Refused("Hold Control, Option, or Command with the key.");
  }
  let mut parts = Vec::with_capacity(5);
  if modifiers.control {
    parts.push("Ctrl");
  }
  if modifiers.alt {
    parts.push("Alt");
  }
  if modifiers.shift {
    parts.push("Shift");
  }
  if modifiers.platform {
    parts.push("Cmd");
  }
  parts.push(&name);
  Recorded::Shortcut(parts.join("+"))
}

/// The modifiers held so far, for the recorder to show while it waits for the key, such as `Ctrl+Alt+`.
pub fn held(modifiers: Modifiers) -> String {
  [
    (modifiers.control, "Ctrl+"),
    (modifiers.alt, "Alt+"),
    (modifiers.shift, "Shift+"),
    (modifiers.platform, "Cmd+"),
  ]
  .into_iter()
  .filter_map(|(on, text)| on.then_some(text))
  .collect()
}

/// The shortcut service's name for GPUI's key name.
fn key_name(key: &str) -> Option<String> {
  let named = match key {
    "space" => "Space",
    "enter" => "Enter",
    "tab" => "Tab",
    "backspace" => "Backspace",
    "delete" => "Delete",
    "escape" => "Escape",
    "up" => "Up",
    "down" => "Down",
    "left" => "Left",
    "right" => "Right",
    "home" => "Home",
    "end" => "End",
    "pageup" => "PageUp",
    "pagedown" => "PageDown",
    "insert" => "Insert",
    "-" | "=" | "[" | "]" | "\\" | ";" | "'" | "," | "." | "/" | "`" => key,
    _ => {
      let mut chars = key.chars();
      return match (chars.next(), chars.next()) {
        (Some(only), None) if only.is_ascii_alphanumeric() => Some(only.to_ascii_uppercase().to_string()),
        (Some('f'), Some(_)) => key
          .strip_prefix('f')
          .and_then(|number| number.parse::<u8>().ok())
          .filter(|number| (1..=24).contains(number))
          .map(|number| format!("F{number}")),
        _ => None,
      };
    }
  };
  Some(named.to_owned())
}

fn is_function_key(name: &str) -> bool {
  name
    .strip_prefix('F')
    .is_some_and(|number| number.parse::<u8>().is_ok())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::hotkey;

  /// Modifiers from their initials: `c`ontrol, `a`lt, `s`hift, and `p`latform (Command).
  fn mods(held: &str) -> Modifiers {
    Modifiers {
      control: held.contains('c'),
      alt: held.contains('a'),
      shift: held.contains('s'),
      platform: held.contains('p'),
      ..Modifiers::default()
    }
  }

  #[test]
  fn combinations_become_text_the_shortcut_service_parses() {
    let cases = [
      (mods("ca"), "space", "Ctrl+Alt+Space"),
      (mods("sp"), "k", "Shift+Cmd+K"),
      (mods("c"), "5", "Ctrl+5"),
      (mods("a"), "f5", "Alt+F5"),
      (mods("p"), "pagedown", "Cmd+PageDown"),
      (mods("c"), "/", "Ctrl+/"),
      (mods(""), "f12", "F12"),
    ];
    for (modifiers, key, expected) in cases {
      assert_eq!(record(modifiers, key), Recorded::Shortcut(expected.to_owned()));
      assert!(hotkey::parse(expected).unwrap().is_some(), "{expected} parses");
    }
  }

  #[test]
  fn bare_keys_are_refused_and_escape_and_delete_are_commands() {
    let none = Modifiers::default();
    assert_eq!(record(none, "escape"), Recorded::Cancel);
    assert_eq!(record(none, "backspace"), Recorded::Clear);
    assert!(matches!(record(none, "k"), Recorded::Refused(_)));
    assert!(matches!(record(mods("s"), "k"), Recorded::Refused(_)));
    assert!(matches!(record(mods("c"), "f25"), Recorded::Refused(_)));
    assert!(matches!(record(mods("c"), "§"), Recorded::Refused(_)));
    assert_eq!(
      record(mods("c"), "escape"),
      Recorded::Shortcut("Ctrl+Escape".to_owned())
    );
  }

  #[test]
  fn held_modifiers_show_in_order() {
    assert_eq!(held(mods("casp")), "Ctrl+Alt+Shift+Cmd+");
    assert_eq!(held(Modifiers::default()), "");
  }
}
