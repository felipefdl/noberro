//! The Instructions page: the prompts a person can edit, one tab each, the built-in text until it is edited, with
//! Reset to default.

use std::time::Duration;

use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::{
  App, AppContext as _, Context, Div, Entity, Focusable as _, ParentElement as _, Styled as _, Subscription, Task,
  WeakEntity, Window, relative,
};
use noberro_session::Config;
use noberro_session::prompts::{AGENT_BRIEFING, Offered, default_instructions};

use super::SettingsView;
use super::ui;
use crate::platform;

/// How long typing pauses before a prompt is saved.
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// A prompt the page edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prompt {
  /// How Noberro behaves in a conversation.
  Conversation,
  /// How a catch-up is told.
  CatchUp,
}

impl Prompt {
  const ALL: [Self; 2] = [Self::Conversation, Self::CatchUp];

  const fn label(self) -> &'static str {
    match self {
      Self::Conversation => "Conversation",
      Self::CatchUp => "Catch-up",
    }
  }

  /// What the prompt is for and when an edit applies.
  const fn help(self) -> &'static str {
    match self {
      Self::Conversation => "Edits save automatically and apply to the next conversation.",
      Self::CatchUp => {
        "What Brief me tells you, and in what order. Edits save automatically and apply to the next one."
      }
    }
  }

  /// What to know while writing.
  const fn hint(self) -> &'static str {
    match self {
      Self::Conversation => "Use Markdown: # for a topic and - for a rule.",
      Self::CatchUp => {
        "Use Markdown: # for a topic and - for a rule. Noberro always checks your agents first and never reads out IDs."
      }
    }
  }

  /// What Reset to default asks.
  const fn reset_title(self) -> &'static str {
    match self {
      Self::Conversation => "Replace your instructions?",
      Self::CatchUp => "Replace your catch-up instructions?",
    }
  }

  /// The complete built-in text. The conversation's names every tool, whatever this configuration offers.
  fn built_in(self) -> String {
    match self {
      Self::Conversation => default_instructions(Offered::ALL),
      Self::CatchUp => AGENT_BRIEFING.to_owned(),
    }
  }

  /// The person's text in `config`; none means the built-in one.
  fn own(self, config: &Config) -> Option<&str> {
    match self {
      Self::Conversation => config.instructions.as_deref(),
      Self::CatchUp => config.catch_up_instructions.as_deref(),
    }
  }

  fn set_own(self, config: &mut Config, text: Option<String>) {
    match self {
      Self::Conversation => config.instructions = text,
      Self::CatchUp => config.catch_up_instructions = text,
    }
  }

  /// The text the editor shows for `config`.
  fn shown(self, config: &Config) -> String {
    self.own(config).map_or_else(|| self.built_in(), str::to_owned)
  }
}

/// One prompt's editor.
struct PromptEditor {
  text: Entity<EditorState>,
  /// Saves a moment after typing pauses.
  save: Option<Task<()>>,
}

/// The page's own state.
pub struct InstructionsPane {
  open: Prompt,
  conversation: PromptEditor,
  catch_up: PromptEditor,
}

impl InstructionsPane {
  pub fn new(config: &Config, window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
    let mut editor = |prompt: Prompt| PromptEditor {
      text: cx.new(|cx| {
        EditorState::new(window, cx)
          .language("markdown")
          .line_number(false)
          .folding(false)
          .soft_wrap(true)
          .default_value(prompt.shown(config))
      }),
      save: None,
    };
    Self {
      open: Prompt::Conversation,
      conversation: editor(Prompt::Conversation),
      catch_up: editor(Prompt::CatchUp),
    }
  }

  const fn editor(&self, prompt: Prompt) -> &PromptEditor {
    match prompt {
      Prompt::Conversation => &self.conversation,
      Prompt::CatchUp => &self.catch_up,
    }
  }

  const fn editor_mut(&mut self, prompt: Prompt) -> &mut PromptEditor {
    match prompt {
      Prompt::Conversation => &mut self.conversation,
      Prompt::CatchUp => &mut self.catch_up,
    }
  }
}

/// Saves a prompt half a second after typing pauses, and when its editor loses focus.
pub fn subscribe(pane: &InstructionsPane, window: &Window, cx: &mut Context<SettingsView>) -> Vec<Subscription> {
  Prompt::ALL
    .into_iter()
    .map(|prompt| {
      cx.subscribe_in(
        &pane.editor(prompt).text,
        window,
        move |view, _, event: &InputEvent, _, cx| match event {
          InputEvent::Blur => {
            view.instructions.editor_mut(prompt).save = None;
            view.commit_prompt(prompt, cx);
          }
          InputEvent::Change => {
            view.instructions.editor_mut(prompt).save = Some(cx.spawn(async move |view, cx| {
              cx.background_executor().timer(SAVE_DELAY).await;
              let _ = view.update(cx, |view, cx| view.commit_prompt(prompt, cx));
            }));
          }
          _ => {}
        },
      )
    })
    .collect()
}

impl SettingsView {
  /// Saves every edited prompt.
  pub(super) fn commit_instructions(&self, cx: &mut Context<Self>) {
    for prompt in Prompt::ALL {
      self.commit_prompt(prompt, cx);
    }
  }

  /// Saves the edited `prompt`. Text equal to the built-in one, or blank, means the built-in one.
  fn commit_prompt(&self, prompt: Prompt, cx: &mut Context<Self>) {
    let text = self.instructions.editor(prompt).text.read(cx).value().to_string();
    let trimmed = text.trim();
    let own = (!trimmed.is_empty() && trimmed != prompt.built_in().trim()).then_some(text);
    if own.as_deref() != prompt.own(self.model.read(cx).config()) {
      self.model.update(cx, |model, cx| {
        model.edit(|config| prompt.set_own(config, own), cx);
      });
    }
  }

  /// Puts the built-in text of `prompt` back once the person confirms.
  fn confirm_reset_prompt(prompt: Prompt, window: &Window, cx: &Context<Self>) {
    // The alert runs a nested event loop: ask from a task, outside this update.
    cx.spawn_in(window, async move |this, cx| {
      if platform::confirm(
        prompt.reset_title(),
        "The built-in prompt takes the place of your text. You cannot undo it.",
        "Replace",
        "Cancel",
      ) {
        let _ = this.update_in(cx, |view, window, cx| view.reset_prompt(prompt, window, cx));
      }
    })
    .detach();
  }

  fn reset_prompt(&self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
    self
      .instructions
      .editor(prompt)
      .text
      .update(cx, |text, cx| text.set_value(prompt.built_in(), window, cx));
    self
      .model
      .update(cx, |model, cx| model.edit(|config| prompt.set_own(config, None), cx));
  }

  /// Follows the prompts when they change outside their editors.
  pub(super) fn sync_instructions(&self, config: &Config, window: &mut Window, cx: &mut Context<Self>) {
    for prompt in Prompt::ALL {
      let text = &self.instructions.editor(prompt).text;
      let wanted = prompt.shown(config);
      if !text.read(cx).focus_handle(cx).is_focused(window) && text.read(cx).value() != wanted {
        text.update(cx, |text, cx| text.set_value(wanted, window, cx));
      }
    }
  }

  pub(super) fn instructions_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let prompt = self.instructions.open;
    let custom = prompt.own(self.model.read(cx).config()).is_some();
    let tabs = ui::segmented(
      "prompt",
      &Prompt::ALL.map(|prompt| (prompt.label(), prompt)),
      prompt,
      {
        let this = this.clone();
        move |prompt, cx| {
          let _ = this.update(cx, |view, cx| {
            view.commit_instructions(cx);
            view.instructions.open = prompt;
            cx.notify();
          });
        }
      },
      cx,
    );
    let this = this.clone();
    let reset = ui::button("instructions-reset", "Reset to default")
      .disabled(!custom)
      .on_click(move |_, window, cx| {
        let _ = this.update(cx, |_, cx| Self::confirm_reset_prompt(prompt, window, cx));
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
          .child(ui::help(prompt.help(), cx)),
      )
      .child(reset);
    vec![
      v_flex()
        .flex_1()
        .min_h_0()
        .gap_3()
        .child(h_flex().child(tabs))
        .child(toolbar)
        .child(
          v_flex().flex_1().min_h_0().child(
            Editor::new(&self.instructions.editor(prompt).text)
              .aria_label(prompt.label())
              .h(relative(1.0)),
          ),
        )
        .child(ui::help(prompt.hint(), cx)),
    ]
  }
}
