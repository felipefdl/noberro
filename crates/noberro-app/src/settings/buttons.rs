//! The list reflects saved buttons. The sheet stages all three fields until Add button or Save.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
  AnyElement, AppContext as _, Context, Div, Entity, ParentElement as _, SharedString, Styled as _, Window, div, px,
  relative,
};
use noberro_session::{ButtonConfig, Config, EditError, MAX_BUTTONS, ProfileConfig, ProfileId, ShortcutTarget};

use super::ui::{self, Tone};
use super::{SettingsTarget, SettingsView};

const EMPTY: &str = "No buttons yet. A button starts voice with an instruction you write. It appears in the menu bar and on your iPhone, Watch and CarPlay.";
const LIMIT: &str = "A profile can have three buttons.";
const NOTE: &str = "Buttons run in this profile. Their shortcuts work while it is active.";

#[derive(Default)]
pub(super) struct ButtonsPane {
  editor: Option<ButtonEditor>,
  deleting: Option<String>,
}

impl ButtonsPane {
  pub(super) const fn pending(&self) -> bool {
    self.editor.is_some()
  }

  pub(super) fn record(&mut self, shortcut: String) {
    if let Some(editor) = &mut self.editor {
      editor.form.shortcut = shortcut;
      if matches!(editor.form.problem, Some((Field::Shortcut, _))) {
        editor.form.problem = None;
      }
    }
  }
}

struct ButtonEditor {
  form: Form,
  name: Entity<InputState>,
  instruction: Entity<EditorState>,
  deleting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
  Name,
  Shortcut,
  Instruction,
}

#[derive(Clone, Copy)]
enum Action {
  Cancel,
  Save,
  Delete,
}

struct Form {
  profile: ProfileId,
  original: Option<ButtonConfig>,
  shortcut: String,
  problem: Option<(Field, String)>,
}

impl Form {
  fn new(profile: ProfileId, original: Option<ButtonConfig>) -> Self {
    let shortcut = original
      .as_ref()
      .map_or_else(String::new, |button| button.shortcut.clone());
    Self {
      profile,
      original,
      shortcut,
      problem: None,
    }
  }

  fn reason(&self, field: Field) -> Option<String> {
    self
      .problem
      .as_ref()
      .filter(|(key, _)| *key == field)
      .map(|(_, message)| message.clone())
  }

  /// The transaction also reserves the key and writes the file. A failure there must keep the same form open.
  fn submit(
    &mut self,
    name: &str,
    instruction: &str,
    action: Action,
    transact: impl FnOnce(&mut Change<'_>) -> Result<(), String>,
  ) -> bool {
    if matches!(action, Action::Cancel) {
      return true;
    }
    let mut change = Change {
      form: self,
      name,
      instruction,
      delete: matches!(action, Action::Delete),
      field: Field::Name,
    };
    let result = transact(&mut change);
    let field = change.field;
    self.problem = result.err().map(|message| (field, message));
    self.problem.is_none()
  }
}

struct Change<'a> {
  form: &'a Form,
  name: &'a str,
  instruction: &'a str,
  delete: bool,
  field: Field,
}

impl Change<'_> {
  fn apply(&mut self, config: &mut Config) -> Result<(), EditError> {
    let owner = &self.form.profile;
    let original = self.form.original.as_ref();
    if self.delete {
      return delete_saved(config, owner, original.ok_or(EditError::ButtonMissing)?);
    }
    if let Some(button) = original {
      check_original(config, owner, button)?;
    }
    if !self.name.trim().is_empty() && self.instruction.trim().is_empty() {
      self.field = Field::Instruction;
    }
    let id = if let Some(button) = original {
      config.update_button(owner, &button.id, self.name, self.instruction)?;
      button.id.clone()
    } else {
      config.add_button(owner, self.name, self.instruction)?
    };
    if self.form.shortcut != original.map_or("", |button| button.shortcut.as_str()) {
      self.field = Field::Shortcut;
      config.set_shortcut(
        &ShortcutTarget::Button {
          profile: owner.clone(),
          id,
        },
        self.form.shortcut.clone(),
      )?;
    }
    Ok(())
  }
}

fn check_original(config: &Config, owner: &ProfileId, original: &ButtonConfig) -> Result<(), EditError> {
  let profile = config.profile(owner).ok_or(EditError::ProfileMissing)?;
  if !profile.buttons.contains(original) {
    return Err(EditError::Invalid(
      "This button changed in the file. Reopen it before making changes.".into(),
    ));
  }
  Ok(())
}

fn delete_saved(config: &mut Config, owner: &ProfileId, original: &ButtonConfig) -> Result<(), EditError> {
  check_original(config, owner, original)?;
  config.delete_button(owner, &original.id)
}

fn moves(index: usize, count: usize) -> [(&'static str, Option<usize>); 2] {
  [
    ("Move up", index.checked_sub(1)),
    ("Move down", (index + 1 < count).then_some(index + 1)),
  ]
}

fn summary(button: &ButtonConfig) -> String {
  let first = button.instruction.lines().next().unwrap_or_default();
  if button.shortcut.is_empty() {
    first.to_owned()
  } else {
    format!("{} · {first}", button.shortcut)
  }
}

fn limit_reason(profile: &ProfileConfig) -> Option<&'static str> {
  (profile.buttons.len() >= MAX_BUTTONS).then_some(LIMIT)
}

fn empty_note(profile: &ProfileConfig) -> Option<&'static str> {
  profile.buttons.is_empty().then_some(EMPTY)
}

impl SettingsView {
  pub(super) fn open_button(
    &mut self,
    owner: &ProfileId,
    id: Option<&str>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    if self.buttons.pending() {
      return;
    }
    let Some(profile) = self.model.read(cx).config().profile(owner) else {
      return;
    };
    let original = id
      .and_then(|id| profile.buttons.iter().find(|button| button.id == id))
      .cloned();
    if id.is_some() && original.is_none() {
      return;
    }
    let name = cx.new(|cx| {
      InputState::new(window, cx)
        .default_value(original.as_ref().map_or_else(String::new, |button| button.name.clone()))
    });
    let instruction = cx.new(|cx| {
      EditorState::new(window, cx)
        .language("markdown")
        .line_number(false)
        .folding(false)
        .soft_wrap(true)
        .placeholder("What should this assistant do when you press the button?")
        .default_value(
          original
            .as_ref()
            .map_or_else(String::new, |button| button.instruction.clone()),
        )
    });
    self.buttons.deleting = None;
    self.buttons.editor = Some(ButtonEditor {
      form: Form::new(owner.clone(), original),
      name,
      instruction,
      deleting: false,
    });
    self.reset_button_recording(cx);
    Self::show_button_sheet(window, cx);
  }

  fn show_button_sheet(window: &mut Window, cx: &mut Context<Self>) {
    let this = cx.entity();
    window.open_sheet(cx, move |sheet, _, cx| {
      this.update(cx, |view, cx| {
        let sheet = super::editor_sheet(sheet);
        let Some(editor) = &view.buttons.editor else {
          return sheet;
        };
        sheet
          .title(if editor.form.original.is_some() {
            "Edit button"
          } else {
            "New button"
          })
          .child(view.button_fields(editor, cx))
          .footer(super::sheet_footer(Self::button_footer(editor, cx), cx))
          .on_close(cx.listener(|view, _, _, cx| view.discard_button(cx)))
      })
    });
    cx.notify();
  }

  pub(super) fn resume_button(cx: &Context<Self>) -> Button {
    ui::button("resume-button", "Resume editing")
      .on_click(cx.listener(|_, _, window, cx| Self::show_button_sheet(window, cx)))
  }

  fn discard_button(&mut self, cx: &mut Context<Self>) {
    self.reset_button_recording(cx);
    self.buttons.editor = None;
    self.error = None;
    cx.notify();
  }

  fn submit_button(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
    self.stop_recording(cx);
    let Some(editor) = &mut self.buttons.editor else { return };
    let name = editor.name.read(cx).value();
    let instruction = editor.instruction.read(cx).value();
    if editor.form.submit(&name, &instruction, action, |change| {
      self
        .model
        .update(cx, |model, cx| model.edit(|config| change.apply(config), cx))
    }) {
      self.discard_button(cx);
      window.close_sheet(cx);
    }
    cx.notify();
  }

  fn button_fields(&self, editor: &ButtonEditor, cx: &Context<Self>) -> Div {
    let form = &editor.form;
    let name = ui::row_with_error(
      "Name",
      None,
      div()
        .w(px(ui::FIELD_WIDTH))
        .child(Input::new(&editor.name).aria_label("Name")),
      form.reason(Field::Name).map(|reason| ui::status(reason, Tone::Bad, cx)),
    );
    let shortcut = self.button_shortcut_row(&form.shortcut, form.reason(Field::Shortcut), cx);
    v_flex()
      .w_full()
      .flex_1()
      .min_h_0()
      .pb_3()
      .gap_2()
      .child(ui::group("", None, vec![name, shortcut], cx))
      .child(ui::section_title("Instruction", cx))
      .child(
        div().relative().flex_1().min_h_0().overflow_hidden().child(
          div().absolute().inset_0().child(
            Editor::new(&editor.instruction)
              .aria_label("Instruction")
              .h(relative(1.0)),
          ),
        ),
      )
      .child(ui::status(form.reason(Field::Instruction).unwrap_or_default(), Tone::Bad, cx).flex_none())
  }

  fn button_footer(editor: &ButtonEditor, cx: &Context<Self>) -> Div {
    let edit = editor.form.original.is_some();
    let mut actions = h_flex().w_full().items_center().gap_2();
    if edit {
      actions = if editor.deleting {
        actions
          .child(
            ui::button("keep-button", "Keep").on_click(cx.listener(|view, _, _, cx| {
              if let Some(editor) = &mut view.buttons.editor {
                editor.deleting = false;
              }
              cx.notify();
            })),
          )
          .child(
            Button::new("confirm-button")
              .danger()
              .label("Delete")
              .on_click(cx.listener(|view, _, window, cx| view.submit_button(Action::Delete, window, cx))),
          )
      } else {
        actions.child(
          ui::button("delete-button", "Delete button").on_click(cx.listener(|view, _, _, cx| {
            if let Some(editor) = &mut view.buttons.editor {
              editor.deleting = true;
            }
            cx.notify();
          })),
        )
      };
    }
    actions
      .child(div().flex_1())
      .child(
        ui::button("cancel-button", "Cancel").on_click(cx.listener(|view, _, window, cx| {
          view.submit_button(Action::Cancel, window, cx);
        })),
      )
      .child(
        Button::new("apply-button")
          .primary()
          .label(if edit { "Save" } else { "Add button" })
          .on_click(cx.listener(|view, _, window, cx| view.submit_button(Action::Save, window, cx))),
      )
  }

  pub(super) fn buttons_page(&self, profile: &ProfileConfig, cx: &Context<Self>) -> Vec<Div> {
    let owner = profile.id.clone();
    let limit = limit_reason(profile);
    let add = if self.buttons.pending() {
      Self::resume_button(cx)
    } else {
      ui::button("add-button", "Add button")
        .disabled(limit.is_some())
        .on_click(cx.listener(move |view, _, window, cx| view.open_button(&owner, None, window, cx)))
    };
    let header = h_flex()
      .items_center()
      .justify_between()
      .w_full()
      .child(ui::section_title("Buttons", cx))
      .child(add);
    let mut rows = Vec::new();
    for (index, button) in profile.buttons.iter().enumerate() {
      rows.push(self.button_row(profile, button, index, cx));
    }
    if let Some(note) = empty_note(profile) {
      rows.push(ui::note_row(note, cx));
    }
    vec![
      v_flex()
        .flex_none()
        .w_full()
        .child(header)
        .child(ui::status(limit.unwrap_or_default(), Tone::Muted, cx))
        .child(ui::group("", Some(NOTE.into()), rows, cx)),
    ]
  }

  fn button_row(&self, profile: &ProfileConfig, button: &ButtonConfig, index: usize, cx: &Context<Self>) -> AnyElement {
    let owner = profile.id.clone();
    let id = button.id.clone();
    let deleting = self.buttons.deleting.as_ref() == Some(&id);
    let mut actions = h_flex().items_center().justify_end().gap_2().w(px(160.0));
    if deleting {
      let original = button.clone();
      actions = actions
        .child(
          ui::button(SharedString::from(format!("keep-{id}")), "Keep").on_click(cx.listener(|view, _, _, cx| {
            view.buttons.deleting = None;
            cx.notify();
          })),
        )
        .child(
          Button::new(SharedString::from(format!("remove-{id}")))
            .danger()
            .label("Delete")
            .on_click(cx.listener(move |view, _, _, cx| {
              if view
                .save(&original.id, |config| delete_saved(config, &owner, &original), cx)
                .is_some()
              {
                view.buttons.deleting = None;
              }
            })),
        );
    } else {
      let target = SettingsTarget::Button {
        profile: owner,
        id: id.clone(),
      };
      let edit = ui::button(SharedString::from(format!("edit-{id}")), "Edit")
        .accessibility_label(format!("Edit {}", button.name))
        .disabled(self.buttons.pending())
        .on_click(cx.listener(move |view, _, window, cx| view.show(target.clone(), window, cx)));
      actions = actions.child(edit).child(self.button_menu(profile, button, index, cx));
    }
    let status = self
      .problem(&id, cx)
      .or_else(|| deleting.then(|| ui::status("Delete this button and its shortcut?", Tone::Warning, cx)));
    ui::row_with_error(
      button.name.clone(),
      Some(ui::help(summary(button), cx)),
      actions,
      status,
    )
  }

  fn button_menu(
    &self,
    profile: &ProfileConfig,
    button: &ButtonConfig,
    index: usize,
    cx: &Context<Self>,
  ) -> impl gpui_kit::IntoElement + use<> {
    let owner = profile.id.clone();
    let id = button.id.clone();
    let positions = moves(index, profile.buttons.len());
    let this = cx.weak_entity();
    Button::new(SharedString::from(format!("button-menu-{id}")))
      .ghost()
      .icon(IconName::Ellipsis)
      .accessibility_label(format!("More actions for {}", button.name))
      .disabled(self.buttons.pending())
      .dropdown_menu(move |mut menu, _, _| {
        for (label, position) in positions {
          let this = this.clone();
          let id = id.clone();
          let owner = owner.clone();
          menu = menu.item(
            PopupMenuItem::new(label)
              .disabled(position.is_none())
              .on_click(move |_, _, cx| {
                if let Some(position) = position {
                  let _ = this.update(cx, |view, cx| {
                    view.save(&id, |config| config.reorder_button(&owner, &id, position), cx);
                  });
                }
              }),
          );
        }
        let this = this.clone();
        let id = id.clone();
        menu
          .separator()
          .item(PopupMenuItem::new("Delete").on_click(move |_, _, cx| {
            let _ = this.update(cx, |view, cx| {
              view.buttons.deleting = Some(id.clone());
              cx.notify();
            });
          }))
      })
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::controller::route_info;
  use crate::hotkey::tests::save_candidate;
  use noberro_session::Preset;

  fn home() -> (Config, ProfileId) {
    let mut config = Config::default();
    let id = config.add_profile(Preset::Home).unwrap();
    config.activate(&id).unwrap();
    (config, id)
  }

  fn apply(form: &mut Form, config: &mut Config, name: &str, text: &str, action: Action, taken: Option<&str>) -> bool {
    form.submit(name, text, action, |change| {
      let mut candidate = config.clone();
      change.apply(&mut candidate).map_err(|error| error.to_string())?;
      save_candidate(config, &candidate, taken)?;
      *config = candidate;
      Ok(())
    })
  }

  #[test]
  fn sheet_add_and_edit_publish_all_three_fields_together() {
    let (mut config, owner) = home();
    let mut form = Form::new(owner.clone(), None);
    form.shortcut = "Ctrl+Alt+Y".into();
    assert!(apply(
      &mut form,
      &mut config,
      "Lights",
      "Report lights.\nStart upstairs.",
      Action::Save,
      None
    ));
    let original = config.active().unwrap().buttons.first().unwrap().clone();
    assert_eq!(summary(&original), "Ctrl+Alt+Y · Report lights.");
    let mut edit = Form::new(owner, Some(original.clone()));
    edit.shortcut = "Ctrl+Alt+U".into();
    let saved = config.clone();
    assert!(!apply(
      &mut edit,
      &mut config,
      "Doors",
      "Check the garage.",
      Action::Save,
      Some("Ctrl+Alt+U")
    ));
    assert_eq!(edit.reason(Field::Shortcut).as_deref(), Some("Taken"));
    assert_eq!(config, saved);
    assert!(apply(
      &mut edit,
      &mut config,
      "Doors",
      "Check the garage.",
      Action::Save,
      None
    ));
    assert_eq!(
      config.active().unwrap().buttons,
      [ButtonConfig {
        id: original.id,
        name: "Doors".into(),
        instruction: "Check the garage.".into(),
        shortcut: "Ctrl+Alt+U".into()
      }]
    );
  }

  #[test]
  fn refused_fields_leave_the_sheet_open_and_cancel_never_saves() {
    let (mut config, owner) = home();
    config.add_button(&owner, "Lights", "Check the lights.").unwrap();
    config.set_shortcut(&ShortcutTarget::Talk, "Ctrl+Alt+Y".into()).unwrap();
    let saved = config.clone();
    let mut form = Form::new(owner, None);
    form.shortcut = "Ctrl+Alt+Y".into();
    for (name, text, field, reason) in [
      (" ", "Check.", Field::Name, "a name"),
      ("Doors", " ", Field::Instruction, "an instruction"),
      (" lights ", "Check.", Field::Name, "already named"),
      (
        "An unusually long name for checking the studio lights",
        "Check.",
        Field::Name,
        "40 characters",
      ),
      ("Doors", "Check.", Field::Shortcut, "Talk"),
    ] {
      assert!(!apply(&mut form, &mut config, name, text, Action::Save, None));
      assert!(form.reason(field).unwrap().contains(reason));
      assert_eq!(config, saved);
    }
    form.shortcut.clear();
    assert!(form.submit("Doors", "Check.", Action::Cancel, |_| panic!("cancel tried to save")));
    assert_eq!(config, saved);
  }

  #[test]
  fn moving_and_deleting_from_the_row_or_sheet_updates_the_route() {
    let (mut config, owner) = home();
    assert!(empty_note(config.active().unwrap()).is_some());
    let first = config.add_button(&owner, "Lights", "Report lights.").unwrap();
    let second = config.add_button(&owner, "Music", "Report music.").unwrap();
    let [(_, up), (_, down)] = moves(0, 2);
    assert_eq!(up, None);
    config.reorder_button(&owner, &first, down.unwrap()).unwrap();
    let route = route_info(&config, 1).unwrap();
    assert_eq!(route.buttons.first().unwrap().id, second);
    let [(_, up), (_, down)] = moves(1, 2);
    assert_eq!(down, None);
    config.reorder_button(&owner, &first, up.unwrap()).unwrap();
    assert_eq!(route_info(&config, 1).unwrap().buttons.first().unwrap().id, first);
    let row = config.active().unwrap().buttons.first().unwrap().clone();
    delete_saved(&mut config, &owner, &row).unwrap();
    let remaining = config.active().unwrap().buttons.first().unwrap().clone();
    assert_eq!(remaining.id, second);
    let mut edit = Form::new(owner, Some(remaining));
    assert_eq!(empty_note(config.active().unwrap()), None);
    assert!(apply(&mut edit, &mut config, "", "", Action::Delete, None));
    assert_eq!(
      route_info(&config, 1).unwrap().buttons,
      Vec::<noberro_session::ButtonInfo>::new()
    );
    assert_eq!(limit_reason(config.active().unwrap()), None);
    assert!(empty_note(config.active().unwrap()).unwrap().contains("starts voice"));
  }

  #[test]
  fn a_fourth_button_is_refused_even_if_the_sheet_was_already_open() {
    let (mut config, owner) = home();
    let mut form = Form::new(owner.clone(), None);
    for name in ["Weather", "Lights", "Music"] {
      assert_eq!(limit_reason(config.active().unwrap()), None);
      config.add_button(&owner, name, "Report the status.").unwrap();
    }
    assert_eq!(
      limit_reason(config.active().unwrap()),
      Some("A profile can have three buttons.")
    );
    let saved = config.clone();
    assert!(!apply(&mut form, &mut config, "Doors", "Check.", Action::Save, None));
    assert!(form.reason(Field::Name).unwrap().contains("three buttons"));
    assert_eq!(config, saved);
  }
}
