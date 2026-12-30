//! The selected assistant and writer share text fields, shortcut recording and provider controls.

use gpui_kit::component::v_flex;
use gpui_kit::{AnyElement, App, Context, Div, ParentElement as _, SharedString, Styled as _};
use noberro_session::{Config, Confirmation, EditError, ProfileConfig, ShortcutTarget, WriterConfig, WriterMode};

use super::SettingsView;
use super::fields::Field;
use super::ui::{self, Tone};

impl SettingsView {
  pub(super) fn save<T>(
    &mut self,
    row: &str,
    edit: impl FnOnce(&mut Config) -> Result<T, EditError>,
    cx: &mut Context<Self>,
  ) -> Option<T> {
    let result = self.model.update(cx, |model, cx| model.edit(edit, cx));
    cx.notify();
    match result {
      Ok(value) => {
        self.problems.remove(row);
        Some(value)
      }
      Err(message) => {
        self.problems.insert(row.to_owned(), message);
        None
      }
    }
  }

  pub(super) fn problem(&self, row: &str, cx: &App) -> Option<Div> {
    self
      .problems
      .get(row)
      .map(|message| ui::status(message.clone(), Tone::Bad, cx))
  }

  pub(super) fn setting(
    &self,
    title: &'static str,
    help: impl Into<SharedString>,
    control: impl gpui_kit::IntoElement,
    cx: &App,
  ) -> AnyElement {
    ui::row_with_error(title, Some(ui::help(help, cx)), control, self.problem(title, cx))
  }

  pub(super) fn toggle(
    &self,
    title: &'static str,
    help: &'static str,
    (on, enabled): (bool, bool),
    change: impl Fn(&mut Config, bool) -> Result<(), EditError> + 'static,
    cx: &Context<Self>,
  ) -> AnyElement {
    let this = cx.weak_entity();
    self.setting(
      title,
      help,
      ui::switch(title, title, on, enabled, move |on, cx| {
        let _ = this.update(cx, |view, cx| {
          view.save(title, |config| change(config, on), cx);
        });
      }),
      cx,
    )
  }

  pub(super) fn profile_page(&self, profile: &ProfileConfig, cx: &Context<Self>) -> Vec<Div> {
    let this = cx.weak_entity();
    let id = profile.id.clone();
    let title = "Ask before acting";
    let confirmation = ui::segmented(
      "confirmation",
      &[
        ("None", Confirmation::None),
        ("Low", Confirmation::Low),
        ("High", Confirmation::High),
      ],
      profile.confirmation,
      move |value, cx| {
        let _ = this.update(cx, |view, cx| {
          view.save(
            title,
            |config| {
              config.profile_mut(&id)?.confirmation = value;
              Ok(())
            },
            cx,
          );
        });
      },
      cx,
    );
    let meaning = match profile.confirmation {
      Confirmation::None => "None: no extra confirmation.",
      Confirmation::Low => "Low: ask before risky or irreversible actions.",
      Confirmation::High => "High: ask before any change.",
    };
    let rows = vec![
      self.text_row(Field::Name, "Shown in the menu bar and on paired devices.", cx),
      ui::row_with_error(
        title,
        Some(
          v_flex()
            .child(ui::help(meaning, cx))
            .child(ui::help("Confirmation is a request to the model, not a block.", cx)),
        ),
        confirmation,
        self.problem(title, cx),
      ),
      self.shortcut_row(
        ShortcutTarget::Profile(profile.id.clone()),
        "Shortcut",
        "Switch to this profile and toggle voice.",
        cx,
      ),
    ];
    vec![ui::group("", None, rows, cx)]
  }

  pub(super) fn writer_page(&self, writer: &WriterConfig, cx: &Context<Self>) -> Vec<Div> {
    let id = &writer.id;
    let shortcut =
      |mode, label, help| self.shortcut_row(ShortcutTarget::Writer { id: id.clone(), mode }, label, help, cx);
    let rows = vec![
      self.text_row(Field::Name, "Shown in the Writers menu.", cx),
      shortcut(
        WriterMode::OneShot,
        "One shot shortcut",
        "Open One shot or use the open writer's main button.",
      ),
      shortcut(
        WriterMode::Discuss,
        "Discuss shortcut",
        "Open Discuss or use the open writer's main button.",
      ),
      self.toggle(
        "Use clipboard as context",
        "Text you copy before starting is given to this writer. You can remove it in the panel.",
        (writer.clipboard_context, true),
        {
          let id = id.clone();
          move |config, on| {
            config.writer_mut(&id)?.clipboard_context = on;
            Ok(())
          }
        },
        cx,
      ),
    ];
    vec![
      ui::group("", None, rows, cx),
      v_flex()
        .flex_1()
        .min_h_0()
        .gap_2()
        .text_sm()
        .child("Instruction")
        .child(self.text_area(Field::Instruction, cx)),
    ]
  }
}
