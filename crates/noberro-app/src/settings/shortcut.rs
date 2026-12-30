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

use super::SettingsView;
use super::ui::{self, Tone};
use crate::hotkey;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::{
  AnyElement, Context, Div, FocusHandle, InteractiveElement as _, IntoElement as _, KeyDownEvent, ParentElement as _,
  SharedString, Styled as _, Subscription, Window, div, px,
};
use noberro_session::ShortcutTarget;

#[derive(Clone, PartialEq, Eq)]
enum Binding {
  Saved(ShortcutTarget),
  ButtonDraft,
}

struct Refusal {
  target: Binding,
  input: String,
  reason: String,
}

impl Refusal {
  fn submit(target: &Binding, input: String, apply: impl FnOnce(String) -> Result<(), String>) -> Option<Self> {
    apply(input.clone()).err().map(|reason| Self {
      target: target.clone(),
      input,
      reason,
    })
  }

  fn message(&self) -> String {
    if self.input.is_empty() {
      self.reason.clone()
    } else {
      format!("{} not saved. {}", self.input, self.reason)
    }
  }
}

pub(super) struct Recorder {
  focus: FocusHandle,
  _blur: Subscription,
  listening: Option<Binding>,
  held: String,
  refused: Option<Refusal>,
}

impl Recorder {
  pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
    let focus = cx.focus_handle();
    let blur = cx.on_blur(&focus, window, |view, _, cx| view.stop_recording(cx));
    Self {
      focus,
      _blur: blur,
      listening: None,
      held: String::new(),
      refused: None,
    }
  }
}

impl SettingsView {
  fn listen(&mut self, target: Binding, window: &mut Window, cx: &mut Context<Self>) {
    self.recorder.listening = Some(target);
    self.recorder.held.clear();
    self.recorder.refused = None;
    window.focus(&self.recorder.focus, cx);
    self.model.update(cx, |model, cx| model.pause_hotkey(true, cx));
    cx.notify();
  }

  pub(super) fn stop_recording(&mut self, cx: &mut Context<Self>) {
    if self.recorder.listening.take().is_some() {
      self.model.update(cx, |model, cx| model.pause_hotkey(false, cx));
      cx.notify();
    }
  }

  fn submit_shortcut(&mut self, target: &Binding, spec: String, cx: &mut Context<Self>) {
    self.stop_recording(cx);
    self.recorder.refused = match target {
      Binding::Saved(action) => Refusal::submit(target, spec, |input| {
        self.model.update(cx, |model, cx| model.set_shortcut(action, input, cx))
      }),
      Binding::ButtonDraft => {
        self.buttons.record(spec);
        None
      }
    };
    cx.notify();
  }

  fn record_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
    let Some(target) = self.recorder.listening.clone() else {
      return;
    };
    cx.stop_propagation();
    match record(event.keystroke.modifiers, &event.keystroke.key) {
      Recorded::Shortcut(spec) => self.submit_shortcut(&target, spec, cx),
      Recorded::Clear => self.submit_shortcut(&target, String::new(), cx),
      Recorded::Cancel => self.stop_recording(cx),
      Recorded::Refused(why) => {
        self.recorder.refused = Some(Refusal {
          target,
          input: String::new(),
          reason: why.into(),
        });
        cx.notify();
      }
    }
  }

  pub(super) fn button_shortcut_row(&self, value: &str, problem: Option<String>, cx: &Context<Self>) -> AnyElement {
    self.shortcut_control(
      Binding::ButtonDraft,
      "Shortcut".into(),
      "Run this button while this profile is active.",
      (value, problem),
      cx,
    )
  }

  pub(super) fn reset_button_recording(&mut self, cx: &mut Context<Self>) {
    self.stop_recording(cx);
    self.recorder.refused = None;
  }

  pub(super) fn shortcut_row(
    &self,
    target: ShortcutTarget,
    title: impl Into<SharedString>,
    help: &'static str,
    cx: &Context<Self>,
  ) -> AnyElement {
    let title = title.into();
    let model = self.model.read(cx);
    let saved = model
      .config()
      .shortcuts()
      .find(|(action, _)| action == &target)
      .map_or("", |(_, spec)| spec);
    let problem = model.hotkey_error(&target).map(ToString::to_string);
    self.shortcut_control(Binding::Saved(target), title, help, (saved, problem), cx)
  }

  fn shortcut_control(
    &self,
    target: Binding,
    title: SharedString,
    help: &'static str,
    (saved, problem): (&str, Option<String>),
    cx: &Context<Self>,
  ) -> AnyElement {
    let refused = self
      .recorder
      .refused
      .as_ref()
      .filter(|refusal| refusal.target == target);
    let listening = self.recorder.listening.as_ref() == Some(&target);
    let label = if listening {
      if self.recorder.held.is_empty() {
        "Press keys"
      } else {
        &self.recorder.held
      }
    } else if let Some(refusal) = refused.filter(|refusal| !refusal.input.is_empty()) {
      &refusal.input
    } else if saved.is_empty() {
      "Not set"
    } else {
      saved
    };
    let problem = refused.map(Refusal::message).or(problem);
    let button = if listening {
      div()
        .id("recording")
        .track_focus(&self.recorder.focus)
        .flex_1()
        .h_8()
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .child(label.to_owned())
        .capture_key_down(cx.listener(|view, event, _, cx| view.record_key(event, cx)))
        .on_modifiers_changed(cx.listener(|view, event: &gpui_kit::ModifiersChangedEvent, _, cx| {
          view.recorder.held = held(event.modifiers);
          cx.notify();
        }))
        .into_any_element()
    } else {
      let action = target.clone();
      Button::new(SharedString::from(format!("record-{title}")))
        .ghost()
        .label(label.to_owned())
        .accessibility_label(format!("{title}: {label}"))
        .flex_1()
        .min_w_0()
        .on_click(cx.listener(move |view, _, window, cx| view.listen(action.clone(), window, cx)))
        .into_any_element()
    };
    let remove =
      (!saved.is_empty() || refused.is_some()).then(|| Self::clear_shortcut(target, &title, refused.is_some(), cx));
    ui::row_with_error(
      title,
      Some(ui::help(
        if listening {
          "Press keys, or Escape to cancel."
        } else {
          help
        },
        cx,
      )),
      h_flex()
        .w(px(ui::FIELD_WIDTH))
        .h_8()
        .items_center()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(if listening { cx.theme().ring } else { cx.theme().border })
        .child(button)
        .child(h_flex().w(px(30.0)).justify_center().children(remove)),
      problem.map(|message| ui::status(message, Tone::Bad, cx)),
    )
  }

  fn clear_shortcut(target: Binding, title: &str, discard: bool, cx: &Context<Self>) -> Button {
    let tip = if discard {
      "Discard shortcut edit"
    } else {
      "Remove shortcut"
    };
    Button::new(SharedString::from(format!("clear-{title}")))
      .ghost()
      .small()
      .icon(IconName::Close)
      .tooltip(tip)
      .accessibility_label(format!("{tip}: {title}"))
      .on_click(cx.listener(move |view, _, _, cx| {
        if discard {
          view.recorder.refused = None;
          view.stop_recording(cx);
          cx.notify();
        } else {
          view.submit_shortcut(&target, String::new(), cx);
        }
      }))
  }

  pub(super) fn shortcuts_page(&self, cx: &Context<Self>) -> Vec<Div> {
    let rows = ShortcutTarget::FIXED
      .into_iter()
      .map(|target| {
        let help = match target {
          ShortcutTarget::Talk => "Start or stop voice.",
          ShortcutTarget::Chat => "Open Chat and focus the message field.",
          ShortcutTarget::NextProfile => "Switch profiles without starting voice.",
          ShortcutTarget::Orb => "Switch between the orb and floating panel.",
          ShortcutTarget::Mute => "Mute or unmute the microphone.",
          ShortcutTarget::NewConversation => "Clear the conversation after confirmation.",
          ShortcutTarget::Context => "Show conversation context.",
          ShortcutTarget::Settings => "Open Settings.",
          ShortcutTarget::Profile(_)
          | ShortcutTarget::Writer { .. }
          | ShortcutTarget::Button { .. }
          | ShortcutTarget::Watch(_) => "Open this item.",
        };
        let name = hotkey::name(self.model.read(cx).config(), &target);
        self.shortcut_row(target, name, help, cx)
      })
      .collect();
    vec![ui::group("", None, rows, cx)]
  }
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

  #[test]
  fn a_writer_shortcut_taken_by_a_global_action_keeps_the_rejected_combination_and_reason() {
    let mut config = noberro_session::Config::default();
    let id = config.add_writer(noberro_session::WriterTemplate::Blank).unwrap();
    let target = ShortcutTarget::Writer {
      id: id.clone(),
      mode: noberro_session::WriterMode::Discuss,
    };
    config.set_shortcut(&ShortcutTarget::Talk, "Ctrl+Alt+K".into()).unwrap();
    config.set_shortcut(&target, "Ctrl+Alt+H".into()).unwrap();
    let refusal = Refusal::submit(&Binding::Saved(target.clone()), "Alt+Ctrl+K".into(), |input| {
      hotkey::validate(&config, &target, &input).map_err(|error| error.to_string())?;
      config.set_shortcut(&target, input).map_err(|error| error.to_string())
    })
    .unwrap();
    assert_eq!(refusal.input, "Alt+Ctrl+K");
    assert!(refusal.message().contains("Talk"));
    assert_eq!(config.writer(&id).unwrap().discuss_hotkey, "Ctrl+Alt+H");
  }
}
