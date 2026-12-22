//! The Instructions page: the session prompt, the built-in one until it is edited, with Reset to default.

use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::{
  App, AppContext as _, Context, Div, Entity, Focusable as _, ParentElement as _, Styled as _, Subscription, Task,
  WeakEntity, Window, relative,
};

/// How long typing pauses before the prompt is saved.
const SAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);
use noberro_session::Config;
use noberro_session::prompts::{Offered, default_instructions};

use super::SettingsView;
use super::ui;
use crate::platform;

/// The page's own state.
pub struct InstructionsPane {
  text: Entity<EditorState>,
  /// Saves a moment after typing pauses.
  save: Option<Task<()>>,
}

impl InstructionsPane {
  pub fn new(config: &Config, window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
    let text = shown(config);
    Self {
      text: cx.new(|cx| {
        EditorState::new(window, cx)
          .language("markdown")
          .line_number(false)
          .folding(false)
          .soft_wrap(true)
          .default_value(text)
      }),
      save: None,
    }
  }
}

/// Saves the prompt half a second after typing pauses, and when the editor loses focus.
pub fn subscribe(pane: &InstructionsPane, window: &Window, cx: &mut Context<SettingsView>) -> Vec<Subscription> {
  vec![
    cx.subscribe_in(&pane.text, window, |view, _, event: &InputEvent, _, cx| match event {
      InputEvent::Blur => {
        view.instructions.save = None;
        view.commit_instructions(cx);
      }
      InputEvent::Change => {
        view.instructions.save = Some(cx.spawn(async move |view, cx| {
          cx.background_executor().timer(SAVE_DELAY).await;
          let _ = view.update(cx, |view, cx| view.commit_instructions(cx));
        }));
      }
      _ => {}
    }),
  ]
}

/// The complete built-in prompt: every tool offered, whatever this configuration offers.
fn built_in() -> String {
  default_instructions(Offered::ALL)
}

/// The text the editor shows for `config`: the configured prompt, or the built-in one.
fn shown(config: &Config) -> String {
  config.instructions.clone().unwrap_or_else(built_in)
}

impl SettingsView {
  /// Saves the edited prompt. Text equal to the built-in prompt, or blank, means the built-in one.
  pub(super) fn commit_instructions(&self, cx: &mut Context<Self>) {
    let text = self.instructions.text.read(cx).value().to_string();
    let trimmed = text.trim();
    let instructions = (!trimmed.is_empty() && trimmed != built_in().trim()).then_some(text);
    if instructions != self.model.read(cx).config().instructions {
      self.model.update(cx, |model, cx| {
        model.edit(|config| config.instructions = instructions, cx);
      });
    }
  }

  /// Puts the built-in prompt back once the person confirms.
  fn confirm_reset_instructions(window: &Window, cx: &Context<Self>) {
    // The alert runs a nested event loop: ask from a task, outside this update.
    cx.spawn_in(window, async move |this, cx| {
      if platform::confirm(
        "Replace your instructions?",
        "The built-in prompt takes the place of your text. You cannot undo it.",
        "Replace",
        "Cancel",
      ) {
        let _ = this.update_in(cx, |view, window, cx| view.reset_instructions(window, cx));
      }
    })
    .detach();
  }

  fn reset_instructions(&self, window: &mut Window, cx: &mut Context<Self>) {
    self
      .instructions
      .text
      .update(cx, |text, cx| text.set_value(built_in(), window, cx));
    self
      .model
      .update(cx, |model, cx| model.edit(|config| config.instructions = None, cx));
  }

  /// Follows the prompt when it changes outside the editor.
  pub(super) fn sync_instructions(&self, config: &Config, window: &mut Window, cx: &mut Context<Self>) {
    let text = &self.instructions.text;
    let wanted = shown(config);
    if !text.read(cx).focus_handle(cx).is_focused(window) && text.read(cx).value() != wanted {
      text.update(cx, |text, cx| text.set_value(wanted, window, cx));
    }
  }

  pub(super) fn instructions_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let custom = self.model.read(cx).config().instructions.is_some();
    let this = this.clone();
    let reset = ui::button("instructions-reset", "Reset to default")
      .disabled(!custom)
      .on_click(move |_, window, cx| {
        let _ = this.update(cx, |_, cx| Self::confirm_reset_instructions(window, cx));
      });
    let heading = if custom { "Custom prompt" } else { "Built-in prompt" };
    let toolbar = h_flex()
      .items_center()
      .gap_3()
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .gap_1()
          .text_sm()
          .child(heading)
          .child(ui::help(
            "Edits save automatically and apply to the next conversation.",
            cx,
          )),
      )
      .child(reset);
    vec![
      v_flex()
        .flex_1()
        .min_h_0()
        .gap_3()
        .child(toolbar)
        .child(
          v_flex().flex_1().min_h_0().child(
            Editor::new(&self.instructions.text)
              .aria_label("Instructions")
              .h(relative(1.0)),
          ),
        )
        .child(ui::help("Use Markdown: # for a topic and - for a rule.", cx)),
    ]
  }
}
