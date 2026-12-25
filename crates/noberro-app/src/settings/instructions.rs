//! The Instructions page: the texts a person can write, one tab each. The conversation's are preferences added to the
//! built-in instructions; the catch-up's takes the place of the built-in text it starts from.

use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::{Disableable as _, h_flex, v_flex};
use gpui_kit::{
  App, AppContext as _, Context, Div, Entity, ParentElement as _, SharedString, Styled as _, Subscription, WeakEntity,
  Window, div, relative,
};
use noberro_session::Config;
use noberro_session::prompts::{AGENT_BRIEFING, is_instruction_template};

use super::ui::{self, Tone};
use super::{Section, SettingsView};
use crate::platform;

/// A text the page edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prompt {
  /// What the person wants from every conversation, added to the built-in instructions.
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

  /// What the text is for and when an edit applies.
  const fn help(self) -> &'static str {
    match self {
      Self::Conversation => {
        "Your preferences for every conversation, such as tone, detail, or names. They save when you leave the \
         editor. An open voice conversation follows them once it is quiet, and Chat from your next message."
      }
      Self::CatchUp => {
        "What Brief me tells you, and in what order. It saves when you leave the editor and applies to the next \
         catch-up."
      }
    }
  }

  /// What to know while writing.
  const fn hint(self) -> &'static str {
    match self {
      Self::Conversation => {
        "Use Markdown: # for a topic and - for a rule. Your preferences add to Noberro's built-in instructions, \
         which always apply."
      }
      Self::CatchUp => {
        "Use Markdown: # for a topic and - for a rule. Noberro always checks all your agents before it speaks, then \
         follows this text. It never reads out IDs, greets you, or ends with a question. When it cannot check your \
         agents, it gives a short built-in report instead."
      }
    }
  }

  /// What an empty editor shows.
  const fn placeholder(self) -> &'static str {
    match self {
      Self::Conversation => "For example: Keep answers to one sentence.",
      Self::CatchUp => "Leave this blank to use the built-in text.",
    }
  }

  /// The text the editor starts from.
  const fn built_in(self) -> &'static str {
    match self {
      Self::Conversation => "",
      Self::CatchUp => AGENT_BRIEFING,
    }
  }

  /// The label of the button that puts [`Self::built_in`] back.
  const fn reset_label(self) -> &'static str {
    match self {
      Self::Conversation => "Clear",
      Self::CatchUp => "Reset to default",
    }
  }

  /// The person's text in `config`; `None` when absent or blank.
  fn own(self, config: &Config) -> Option<&str> {
    match self {
      Self::Conversation => config.instructions.as_deref(),
      Self::CatchUp => config.catch_up_instructions.as_deref(),
    }
    .filter(|text| !text.trim().is_empty())
  }

  fn set_own(self, config: &mut Config, text: Option<String>) {
    match self {
      Self::Conversation => config.instructions = text,
      Self::CatchUp => config.catch_up_instructions = text,
    }
  }

  /// The text the editor shows for `config`.
  fn shown(self, config: &Config) -> &str {
    self.own(config).unwrap_or_else(|| self.built_in())
  }

  /// What `text` in the editor saves as. Blank text, or the built-in one, is none of the person's own.
  fn typed(self, text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty() && trimmed != self.built_in().trim()).then(|| text.to_owned())
  }

  /// Whether `own` is a copy of the built-in instructions, which the session leaves out until it is edited down.
  fn needs_review(self, own: Option<&str>) -> bool {
    self == Self::Conversation && own.is_some_and(is_instruction_template)
  }
}

/// Where an editor's text stands against the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
  /// The settings have it.
  Current,
  /// The settings changed and nothing typed is lost by showing them.
  Outdated,
  /// Typed and not saved.
  Edited,
  /// Typed and not saved, and the settings changed since: the person picks one of the two.
  Conflict,
}

/// What an editor last took from the settings or saved to them.
struct Loaded {
  own: Option<String>,
  /// The editor's text at that moment.
  text: SharedString,
  /// See [`Prompt::needs_review`].
  review: bool,
}

impl Loaded {
  fn new(prompt: Prompt, own: Option<String>, text: SharedString) -> Self {
    let review = prompt.needs_review(own.as_deref());
    Self { own, text, review }
  }

  /// Where `text` in the editor stands when the settings hold `saved`.
  fn standing(&self, prompt: Prompt, text: &str, saved: Option<&str>) -> Standing {
    match (self.text != *text, saved != self.own.as_deref()) {
      (false, false) => Standing::Current,
      (false, true) => Standing::Outdated,
      (true, false) => Standing::Edited,
      (true, true) if prompt.typed(text).as_deref() == saved => Standing::Outdated,
      (true, true) => Standing::Conflict,
    }
  }
}

/// A replacement the person confirms first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replace {
  /// The built-in text over the person's.
  BuiltIn,
  /// The settings file's text over the typed one.
  File,
  /// The typed text over the settings file's.
  Typed,
}

impl Replace {
  /// The alert's title, detail, and button.
  const fn question(self, prompt: Prompt) -> (&'static str, &'static str, &'static str) {
    match (self, prompt) {
      (Self::BuiltIn, Prompt::Conversation) => (
        "Clear your preferences?",
        "Noberro goes back to its built-in instructions alone. You cannot undo it.",
        "Clear",
      ),
      (Self::BuiltIn, Prompt::CatchUp) => (
        "Replace your catch-up instructions?",
        "The built-in text takes the place of yours. You cannot undo it.",
        "Replace",
      ),
      (Self::File, _) => (
        "Use the text in the settings file?",
        "It takes the place of the text you typed here. You cannot undo it.",
        "Replace",
      ),
      (Self::Typed, _) => (
        "Keep the text you typed?",
        "It takes the place of the text in the settings file. You cannot undo it.",
        "Replace",
      ),
    }
  }
}

/// One text's editor.
struct PromptEditor {
  text: Entity<EditorState>,
  loaded: Loaded,
  standing: Standing,
}

/// The page's own state.
pub struct InstructionsPane {
  open: Prompt,
  conversation: PromptEditor,
  catch_up: PromptEditor,
}

impl InstructionsPane {
  pub fn new(config: &Config, window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
    let mut editor = |prompt: Prompt| {
      let text = cx.new(|cx| {
        EditorState::new(window, cx)
          .language("markdown")
          .line_number(false)
          .folding(false)
          .soft_wrap(true)
          .placeholder(prompt.placeholder())
          .default_value(prompt.shown(config).to_owned())
      });
      let value = text.read(cx).value();
      PromptEditor {
        text,
        loaded: Loaded::new(prompt, prompt.own(config).map(str::to_owned), value),
        standing: Standing::Current,
      }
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

/// Saves a text when its editor loses focus and when the app quits, never while it is being typed.
pub fn subscribe(pane: &InstructionsPane, window: &Window, cx: &mut Context<SettingsView>) -> Vec<Subscription> {
  let mut subscriptions = vec![cx.on_app_quit(|view, cx| {
    view.commit_instructions(cx);
    std::future::ready(())
  })];
  subscriptions.extend(Prompt::ALL.map(|prompt| {
    cx.subscribe_in(
      &pane.editor(prompt).text,
      window,
      move |view, _, event: &InputEvent, _, cx| match event {
        InputEvent::Blur => view.commit_prompt(prompt, cx),
        InputEvent::Change => view.update_standing(prompt, cx),
        _ => {}
      },
    )
  }));
  subscriptions
}

impl SettingsView {
  /// Saves every edited text.
  pub(super) fn commit_instructions(&mut self, cx: &mut Context<Self>) {
    for prompt in Prompt::ALL {
      self.commit_prompt(prompt, cx);
    }
  }

  /// Saves the edited `prompt`. An editor nobody typed in saves nothing, whatever the settings hold by now.
  fn commit_prompt(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
    let editor = self.instructions.editor(prompt);
    let text = editor.text.read(cx).value();
    if text != editor.loaded.text {
      let own = prompt.typed(&text);
      if self.save_prompt(prompt, own.clone(), cx) {
        self.instructions.editor_mut(prompt).loaded = Loaded::new(prompt, own, text);
        cx.notify();
      }
    }
    self.update_standing(prompt, cx);
  }

  /// Saves `own` as `prompt`, or returns false and changes nothing when the settings file has an error or holds a
  /// text this editor did not start from.
  fn save_prompt(&self, prompt: Prompt, own: Option<String>, cx: &mut Context<Self>) -> bool {
    let base = self.instructions.editor(prompt).loaded.own.as_deref();
    self.model.update(cx, |model, cx| {
      model.follow_file(cx);
      let save = model.writable() && prompt.own(model.config()) == base;
      if save {
        model.edit(|config| prompt.set_own(config, own), cx);
      }
      save
    })
  }

  fn update_standing(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
    let editor = self.instructions.editor(prompt);
    let saved = prompt.own(self.model.read(cx).config());
    let standing = editor.loaded.standing(prompt, &editor.text.read(cx).value(), saved);
    if standing != editor.standing {
      self.instructions.editor_mut(prompt).standing = standing;
      cx.notify();
    }
  }

  /// Shows the settings' text for `prompt`, in place of the editor's.
  fn load_prompt(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
    let config = self.model.read(cx).config();
    let own = prompt.own(config).map(str::to_owned);
    let shown = prompt.shown(config).to_owned();
    let editor = self.instructions.editor_mut(prompt);
    let value = editor.text.update(cx, |text, cx| {
      if text.value() != shown {
        text.set_value(shown, window, cx);
      }
      text.value()
    });
    editor.loaded = Loaded::new(prompt, own, value);
    editor.standing = Standing::Current;
    cx.notify();
  }

  /// Follows the texts when they change outside their editors. Typed text stays: the page asks which one to keep.
  pub(super) fn sync_instructions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    for prompt in Prompt::ALL {
      self.update_standing(prompt, cx);
      if self.instructions.editor(prompt).standing == Standing::Outdated {
        self.load_prompt(prompt, window, cx);
      }
    }
  }

  /// Makes the replacement once the person confirms.
  fn confirm_replace(&self, prompt: Prompt, replace: Replace, window: &Window, cx: &Context<Self>) {
    let (title, detail, action) = replace.question(prompt);
    // The answer is about the text the settings hold now: a later one asks again.
    let seen = prompt.own(self.model.read(cx).config()).map(str::to_owned);
    // The alert runs a nested event loop: ask from a task, outside this update.
    cx.spawn_in(window, async move |this, cx| {
      if platform::confirm(title, detail, action, "Cancel") {
        let _ = this.update_in(cx, |view, window, cx| match replace {
          Replace::BuiltIn => {
            if view.save_prompt(prompt, None, cx) {
              view.load_prompt(prompt, window, cx);
            }
          }
          Replace::File => view.load_prompt(prompt, window, cx),
          Replace::Typed => {
            view.instructions.editor_mut(prompt).loaded.own = seen;
            view.commit_prompt(prompt, cx);
          }
        });
      }
    })
    .detach();
  }

  /// Whether the window may close after its fields were saved. A typed text that could not be saved shows, and closes
  /// with the window only once the person agrees to lose it.
  pub(super) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let unsaved = Prompt::ALL.into_iter().find(|prompt| {
      matches!(
        self.instructions.editor(*prompt).standing,
        Standing::Edited | Standing::Conflict
      )
    });
    let Some(prompt) = unsaved else {
      return true;
    };
    self.instructions.open = prompt;
    self.show(Section::Instructions, window, cx);
    cx.notify();
    cx.spawn_in(window, async move |this, cx| {
      if platform::confirm(
        "Close without saving?",
        "The text you typed in Instructions could not be saved. Closing Settings discards it.",
        "Discard",
        "Cancel",
      ) {
        let _ = this.update_in(cx, |_, window, _| window.remove_window());
      }
    })
    .detach();
    false
  }

  /// The line that says which text is in use and whether the editor's is saved.
  fn prompt_status(&self, prompt: Prompt, cx: &App) -> Div {
    let editor = self.instructions.editor(prompt);
    let (text, tone) = match editor.standing {
      _ if !self.model.read(cx).writable() => (
        "Cannot save: the settings file has an error. Fix the file, then save again.",
        Tone::Bad,
      ),
      Standing::Conflict => (
        "Not saved: the settings file changed while you were typing. Choose which text to keep.",
        Tone::Bad,
      ),
      Standing::Edited => ("Not saved yet.", Tone::Muted),
      Standing::Current | Standing::Outdated if editor.loaded.review => (
        "Not in use: this is a copy of the built-in instructions. Delete it and keep only your own preferences.",
        Tone::Bad,
      ),
      Standing::Current | Standing::Outdated => (
        match (prompt, editor.loaded.own.is_some()) {
          (Prompt::Conversation, true) => "Your preferences are in use.",
          (Prompt::Conversation, false) => "No preferences yet.",
          (Prompt::CatchUp, true) => "Your text is in use.",
          (Prompt::CatchUp, false) => "The built-in text is in use.",
        },
        Tone::Muted,
      ),
    };
    ui::status(text, tone, cx)
  }

  /// The buttons for `prompt`: which text to keep in a conflict, else reset and save.
  fn prompt_actions(&self, this: &WeakEntity<Self>, prompt: Prompt, cx: &App) -> Div {
    let editor = self.instructions.editor(prompt);
    let writable = self.model.read(cx).writable();
    let replace = |id: &'static str, label: &'static str, replace: Replace| {
      let this = this.clone();
      ui::button(id, label)
        .disabled(!writable)
        .on_click(move |_, window, cx| {
          let _ = this.update(cx, |view, cx| view.confirm_replace(prompt, replace, window, cx));
        })
    };
    let actions = h_flex().flex_none().gap_2();
    if editor.standing == Standing::Conflict {
      return actions
        .child(replace("instructions-use-file", "Use file text", Replace::File))
        .child(replace("instructions-keep-typed", "Keep my text", Replace::Typed));
    }
    let edited = editor.standing == Standing::Edited;
    let custom = edited || editor.loaded.own.is_some() || editor.loaded.text.trim() != prompt.built_in().trim();
    let this = this.clone();
    actions
      .child(replace("instructions-reset", prompt.reset_label(), Replace::BuiltIn).disabled(!writable || !custom))
      .child(
        ui::button("instructions-save", "Save")
          .disabled(!writable || !edited)
          .on_click(move |_, _, cx| {
            let _ = this.update(cx, |view, cx| view.commit_prompt(prompt, cx));
          }),
      )
  }

  pub(super) fn instructions_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let prompt = self.instructions.open;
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
    // The help has the whole width, so it wraps the same whichever buttons show.
    let toolbar = h_flex()
      .items_center()
      .gap_3()
      .child(div().flex_1().min_w_0().child(self.prompt_status(prompt, cx)))
      .child(self.prompt_actions(this, prompt, cx));
    vec![
      v_flex()
        .flex_1()
        .min_h_0()
        .gap_3()
        .child(h_flex().child(tabs))
        .child(ui::help(prompt.help(), cx))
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

#[cfg(test)]
mod tests {
  use super::*;

  fn loaded(prompt: Prompt, config: &Config) -> Loaded {
    Loaded::new(
      prompt,
      prompt.own(config).map(str::to_owned),
      prompt.shown(config).to_owned().into(),
    )
  }

  #[test]
  fn preferences_start_empty_and_a_catch_up_from_the_built_in_text() {
    let mut config = Config::default();
    assert_eq!(Prompt::Conversation.shown(&config), "");
    assert_eq!(Prompt::CatchUp.shown(&config), AGENT_BRIEFING);
    config.instructions = Some(" \n".to_owned());
    config.catch_up_instructions = Some(" \n".to_owned());
    assert_eq!(Prompt::Conversation.shown(&config), "");
    assert_eq!(Prompt::CatchUp.shown(&config), AGENT_BRIEFING);
    config.instructions = Some("- Be brief.\n".to_owned());
    assert_eq!(Prompt::Conversation.shown(&config), "- Be brief.\n");
  }

  #[test]
  fn blank_and_built_in_text_save_as_none() {
    for prompt in Prompt::ALL {
      assert_eq!(prompt.typed(" \n"), None);
      assert_eq!(prompt.typed(&format!("{}\n", prompt.built_in())), None);
      assert_eq!(prompt.typed("- Be brief.\n").as_deref(), Some("- Be brief.\n"));
    }
  }

  #[test]
  fn an_outside_edit_replaces_only_text_nobody_typed() {
    let prompt = Prompt::Conversation;
    let config = Config {
      instructions: Some("- Be brief.".to_owned()),
      ..Config::default()
    };
    let loaded = loaded(prompt, &config);
    let standing = |text, saved| loaded.standing(prompt, text, saved);
    assert_eq!(standing("- Be brief.", Some("- Be brief.")), Standing::Current);
    assert_eq!(standing("- Be brief.", Some("- Be funny.")), Standing::Outdated);
    assert_eq!(standing("- Be brief.", None), Standing::Outdated);
    assert_eq!(standing("- Be brief. And", Some("- Be brief.")), Standing::Edited);
    assert_eq!(standing("- Be brief. And", Some("- Be funny.")), Standing::Conflict);
    assert_eq!(standing("- Be brief. And", None), Standing::Conflict);
    assert_eq!(standing("", Some("- Be funny.")), Standing::Conflict);
  }

  #[test]
  fn the_same_edit_on_both_sides_is_no_conflict() {
    let prompt = Prompt::CatchUp;
    let loaded = loaded(
      prompt,
      &Config {
        catch_up_instructions: Some("- Failures first.".to_owned()),
        ..Config::default()
      },
    );
    assert_eq!(
      loaded.standing(prompt, "- One sentence.", Some("- One sentence.")),
      Standing::Outdated
    );
    assert_eq!(loaded.standing(prompt, "", None), Standing::Outdated);
  }
}
