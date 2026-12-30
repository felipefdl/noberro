//! Text stays local until Enter, blur or leaving the page. Each field compares against the exact value it loaded,
//! not a whole profile snapshot, so an unrelated edit in the file never invalidates the form.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, AppContext as _, Context, Div, Entity, ParentElement as _, SharedString, Styled as _, Subscription,
  Window, px, relative,
};
use noberro_session::profile::preset_role;
use noberro_session::{Config, EditError, ProfileConfig};

use super::ui::{self, Tone};
use super::{AppPage, ProfileTab, SettingsTarget, SettingsView, WriterTab};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Field {
  Name,
  Role,
  Preferences,
  Instruction,
  Language,
  Vision,
  Model,
  Program,
  Hc,
  Herdr,
  Home,
  Address,
}

impl Field {
  pub(super) const fn title(self) -> &'static str {
    match self {
      Self::Name => "Name",
      Self::Role => "Role",
      Self::Preferences => "Preferences",
      Self::Instruction => "Instruction",
      Self::Language => "Language",
      Self::Vision => "Vision model",
      Self::Model => "Model ID",
      Self::Program => "Default program",
      Self::Hc => "hc command",
      Self::Herdr => "herdr-app path",
      Self::Home => "App home",
      Self::Address => "External apps address",
    }
  }

  const fn page(target: &SettingsTarget) -> &'static [Self] {
    match target {
      SettingsTarget::Profile { tab, .. } => match tab {
        ProfileTab::General => &[Self::Name],
        ProfileTab::Instructions => &[Self::Role, Self::Preferences],
        ProfileTab::Voice => &[Self::Language, Self::Vision],
        ProfileTab::Buttons | ProfileTab::Connectors | ProfileTab::ExternalApps => &[],
      },
      SettingsTarget::Writer {
        tab: WriterTab::Writer, ..
      } => &[Self::Name, Self::Instruction],
      SettingsTarget::Writer {
        tab: WriterTab::Model, ..
      } => &[Self::Model, Self::Language],
      SettingsTarget::Herdr(_) => &[Self::Program, Self::Hc, Self::Herdr, Self::Home],
      SettingsTarget::App(AppPage::General) => &[Self::Address],
      _ => &[],
    }
  }

  const fn commits(self, event: &InputEvent) -> bool {
    match event {
      InputEvent::Change | InputEvent::Focus => false,
      InputEvent::Blur => true,
      InputEvent::PressEnter { .. } => !matches!(self, Self::Role | Self::Preferences | Self::Instruction),
    }
  }

  const fn placeholder(self) -> &'static str {
    match self {
      Self::Hc => "hc",
      Self::Herdr => "herdr-app",
      Self::Home => "Default location",
      Self::Language => "Automatic",
      Self::Vision | Self::Model => "Provider default",
      Self::Program => "No default",
      Self::Preferences => "For example: Keep answers to one sentence.",
      Self::Instruction => "Describe what to write and how it should sound.",
      _ => "",
    }
  }

  fn read(self, config: &Config, target: &SettingsTarget) -> Result<String, EditError> {
    let value = match target {
      SettingsTarget::Profile { id, .. } | SettingsTarget::Herdr(id) => {
        let p = config.profile(id).ok_or(EditError::ProfileMissing)?;
        match self {
          Self::Name => p.name.clone(),
          Self::Role => p.own_role().unwrap_or_else(|| preset_role(p.template)).to_owned(),
          Self::Preferences => p.instructions.clone().unwrap_or_default(),
          Self::Language => p.provider_settings().language_hint.unwrap_or_default(),
          Self::Vision => p.provider_settings().vision_model.unwrap_or_default(),
          Self::Program => p.herdr.default_program.clone().unwrap_or_default(),
          Self::Hc => p.herdr.hc.clone(),
          Self::Herdr => p.herdr.program.clone(),
          Self::Home => p
            .herdr
            .home
            .as_ref()
            .map_or_else(String::new, |path| path.display().to_string()),
          _ => {
            return Err(EditError::Invalid(
              "The selected page no longer contains this field.".into(),
            ));
          }
        }
      }
      SettingsTarget::Writer { id, .. } => {
        let writer = config.writer(id).ok_or(EditError::WriterMissing)?;
        match self {
          Self::Name => writer.name.clone(),
          Self::Instruction => writer.instruction.clone(),
          Self::Model => writer.model.clone().unwrap_or_default(),
          Self::Language => writer.language_hint.clone().unwrap_or_default(),
          _ => {
            return Err(EditError::Invalid(
              "The selected page no longer contains this field.".into(),
            ));
          }
        }
      }
      _ => match self {
        Self::Address => config.endpoint.bind.to_string(),
        _ => {
          return Err(EditError::Invalid(
            "The selected page no longer contains this field.".into(),
          ));
        }
      },
    };
    Ok(value)
  }

  fn write(self, config: &mut Config, target: &SettingsTarget, text: &str) -> Result<(), EditError> {
    let language = |provider: &str| {
      super::voice::checked_language(provider, text)
        .map_err(|expected| EditError::Invalid(format!("Use {expected} for xAI.")))
    };
    let trimmed = text.trim();
    let optional = || (!trimmed.is_empty()).then(|| trimmed.to_owned());
    match target {
      SettingsTarget::Profile { id, .. } | SettingsTarget::Herdr(id) => {
        let p = config.profile_mut(id)?;
        match self {
          Self::Name => config.rename_profile(id, text)?,
          Self::Role => {
            p.role = custom_text(text, preset_role(p.template));
            p.role_connectors = None;
          }
          Self::Preferences => p.instructions = custom_text(text, ""),
          Self::Language => {
            let hint = language(&p.provider)?;
            provider_block(p).language_hint = hint;
          }
          Self::Vision => provider_block(p).vision_model = optional(),
          Self::Program => p.herdr.default_program = optional(),
          Self::Hc => p.herdr.hc = optional().unwrap_or_else(|| "hc".into()),
          Self::Herdr => p.herdr.program = optional().unwrap_or_else(|| "herdr-app".into()),
          Self::Home => p.herdr.home = optional().map(PathBuf::from),
          _ => {
            return Err(EditError::Invalid(
              "The selected page no longer contains this field.".into(),
            ));
          }
        }
      }
      SettingsTarget::Writer { id, .. } => match self {
        Self::Name => config.rename_writer(id, text)?,
        Self::Instruction => text.clone_into(&mut config.writer_mut(id)?.instruction),
        Self::Language => {
          let writer = config.writer_mut(id)?;
          writer.language_hint = language(&writer.provider)?;
        }
        Self::Model => {
          let writer = config.writer_mut(id)?;
          writer.model = optional();
          writer.effort = writer.resolve().effort;
        }
        _ => {
          return Err(EditError::Invalid(
            "The selected page no longer contains this field.".into(),
          ));
        }
      },
      _ => match self {
        Self::Address => {
          config.endpoint.bind = trimmed
            .parse()
            .map_err(|_| EditError::Invalid("Enter an address and port, like 127.0.0.1:3040.".into()))?;
        }
        _ => {
          return Err(EditError::Invalid(
            "The selected page no longer contains this field.".into(),
          ));
        }
      },
    }
    Ok(())
  }
}

pub(super) fn provider_block(profile: &mut ProfileConfig) -> &mut noberro_session::config::ProviderSettings {
  profile
    .providers
    .entry(profile.provider.clone())
    .or_insert_with_key(|id| noberro_session::config::ProviderSettings::default_for(id))
}

fn custom_text(text: &str, built_in: &str) -> Option<String> {
  (!text.trim().is_empty() && text.trim() != built_in.trim()).then(|| text.to_owned())
}

enum Control {
  Single(Entity<InputState>),
  Multi(Entity<EditorState>),
}

impl Control {
  fn value(&self, cx: &App) -> SharedString {
    match self {
      Self::Single(input) => input.read(cx).value(),
      Self::Multi(editor) => editor.read(cx).value(),
    }
  }

  fn replace(&self, value: SharedString, window: &mut Window, cx: &mut App) {
    match self {
      Self::Single(input) => input.update(cx, |input, cx| input.set_value(value, window, cx)),
      Self::Multi(editor) => editor.update(cx, |editor, cx| editor.set_value(value, window, cx)),
    }
  }
}

struct Draft {
  control: Control,
  state: TextState,
  _subscription: Subscription,
}

struct TextState {
  loaded: SharedString,
  error: Option<String>,
}

impl TextState {
  /// Only replace the field after a successful save. Rejected input belongs to the control until the person resolves it.
  fn finish(&mut self, result: Result<String, String>) -> bool {
    match result {
      Ok(value) => {
        self.loaded = value.into();
        self.error = None;
        true
      }
      Err(reason) => {
        self.error = Some(reason);
        false
      }
    }
  }
}

struct TextEdit<'a> {
  field: Field,
  target: &'a SettingsTarget,
  provider: Option<&'a str>,
  loaded: &'a str,
  typed: &'a str,
}

impl TextEdit<'_> {
  fn apply(&self, config: &mut Config) -> Result<String, EditError> {
    if field_provider(self.target, config) != self.provider {
      return Err(EditError::Invalid(
        "The provider changed. Discard this edit and select the provider again.".into(),
      ));
    }
    let saved = self.field.read(config, self.target)?;
    if saved != self.typed && saved != self.loaded {
      return Err(EditError::Invalid(CONFLICT.into()));
    }
    self.field.write(config, self.target, self.typed)?;
    self.field.read(config, self.target)
  }
}

#[derive(Default)]
pub(super) struct Fields {
  drafts: BTreeMap<Field, Draft>,
  provider: Option<String>,
}

fn field_provider<'a>(target: &SettingsTarget, config: &'a Config) -> Option<&'a str> {
  match target {
    SettingsTarget::Profile {
      id,
      tab: ProfileTab::Voice,
    } => Some(&config.profile(id)?.provider),
    SettingsTarget::Writer {
      id,
      tab: WriterTab::Model,
    } => Some(&config.writer(id)?.provider),
    _ => None,
  }
}

impl SettingsView {
  pub(super) fn load_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.fields = Fields::default();
    self.fields.provider = field_provider(&self.target, self.model.read(cx).config()).map(str::to_owned);
    for &field in Field::page(&self.target) {
      let Ok(text) = field.read(self.model.read(cx).config(), &self.target) else {
        continue;
      };
      let loaded = SharedString::from(text);
      let (control, subscription) = match field {
        Field::Role | Field::Preferences | Field::Instruction => {
          let editor = cx.new(|cx| {
            EditorState::new(window, cx)
              .language("markdown")
              .line_number(false)
              .folding(false)
              .soft_wrap(true)
              .placeholder(field.placeholder())
              .default_value(loaded.clone())
          });
          let subscription = cx.subscribe_in(&editor, window, move |view, _, event: &InputEvent, window, cx| {
            view.field_event(field, event, window, cx);
          });
          (Control::Multi(editor), subscription)
        }
        _ => {
          let input = cx.new(|cx| {
            InputState::new(window, cx)
              .placeholder(field.placeholder())
              .default_value(loaded.clone())
          });
          let subscription = cx.subscribe_in(&input, window, move |view, _, event: &InputEvent, window, cx| {
            view.field_event(field, event, window, cx);
          });
          (Control::Single(input), subscription)
        }
      };
      self.fields.drafts.insert(
        field,
        Draft {
          control,
          state: TextState { loaded, error: None },
          _subscription: subscription,
        },
      );
    }
  }

  fn field_event(&mut self, field: Field, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
    let Some(draft) = self.fields.drafts.get_mut(&field) else {
      return;
    };
    if field.commits(event) {
      self.commit_field(field, Some(window), cx);
    } else if matches!(event, InputEvent::Change) {
      let cleared = draft.state.error.take().is_some();
      let stale = field == Field::Role && self.instructions.pending() && draft.control.value(cx) != draft.state.loaded;
      if stale {
        self.instructions.invalidate();
      }
      if stale || cleared {
        cx.notify();
      }
    }
  }

  pub(super) fn dirty(&self, cx: &App) -> bool {
    self
      .fields
      .drafts
      .values()
      .any(|draft| draft.control.value(cx) != draft.state.loaded)
  }

  pub(super) fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let provider = field_provider(&self.target, self.model.read(cx).config());
    if self.fields.provider.as_deref() != provider {
      if self.dirty(cx) {
        self.error = Some("The provider changed in the file. Discard your local edit to reload.".into());
      } else {
        self.load_fields(window, cx);
        self.load_voices(cx);
      }
      return;
    }
    for (&field, draft) in &mut self.fields.drafts {
      let Ok(saved) = field.read(self.model.read(cx).config(), &self.target) else {
        continue;
      };
      if saved == draft.state.loaded.as_ref() {
        continue;
      }
      let typed = draft.control.value(cx);
      if typed == draft.state.loaded || typed == saved {
        draft.state.loaded = saved.into();
        draft.state.error = None;
        if typed != draft.state.loaded {
          draft.control.replace(draft.state.loaded.clone(), window, cx);
        }
      } else {
        draft.state.error = Some(CONFLICT.into());
      }
    }
  }

  pub(super) fn commit_fields(&mut self, mut window: Option<&mut Window>, cx: &mut Context<Self>) -> bool {
    let mut saved = true;
    for &field in Field::page(&self.target) {
      if !self.commit_field(field, window.as_deref_mut(), cx) {
        saved = false;
      }
    }
    saved
  }

  pub(super) fn commit_field(&mut self, field: Field, window: Option<&mut Window>, cx: &mut Context<Self>) -> bool {
    let Some(draft) = self.fields.drafts.get_mut(&field) else {
      return true;
    };
    let typed = draft.control.value(cx);
    if typed == draft.state.loaded {
      draft.state.error = None;
      return true;
    }
    let edit = TextEdit {
      field,
      target: &self.target,
      provider: self.fields.provider.as_deref(),
      loaded: &draft.state.loaded,
      typed: &typed,
    };
    let result = self
      .model
      .update(cx, |model, cx| model.edit(|config| edit.apply(config), cx));
    cx.notify();
    let saved = draft.state.finish(result);
    if saved
      && typed != draft.state.loaded
      && let Some(window) = window
    {
      draft.control.replace(draft.state.loaded.clone(), window, cx);
    }
    saved
  }

  pub(super) fn recovery(&self, cx: &Context<Self>) -> Option<Div> {
    let (&field, draft) = self
      .fields
      .drafts
      .iter()
      .find(|(_, draft)| draft.state.error.is_some())?;
    let mut actions = h_flex().flex_none().gap_2();
    if draft.state.error.as_deref() == Some(CONFLICT) {
      let seen = field.read(self.model.read(cx).config(), &self.target).ok()?;
      actions = actions.child(ui::button("keep-typed", "Keep my text").on_click(cx.listener(
        move |view, _, window, cx| {
          if let Some(draft) = view.fields.drafts.get_mut(&field) {
            draft.state.loaded = seen.clone().into();
            view.commit_field(field, Some(window), cx);
          }
        },
      )));
    }
    Some(
      actions.child(
        ui::button("reload-field", "Use file text").on_click(cx.listener(move |view, _, window, cx| {
          if !super::navigation::exists(&view.target, view.model.read(cx).config()) {
            let target = super::navigation::initial(view.model.read(cx).config());
            view.select(target, window, cx);
          } else if let Some(draft) = view.fields.drafts.get_mut(&field) {
            draft.control.replace(draft.state.loaded.clone(), window, cx);
            draft.state.error = None;
            view.error = None;
            view.sync_fields(window, cx);
            cx.notify();
          }
        })),
      ),
    )
  }

  pub(super) fn choose_program(&mut self, text: SharedString, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(draft) = self.fields.drafts.get(&Field::Program) {
      draft.control.replace(text, window, cx);
      self.commit_field(Field::Program, Some(window), cx);
    }
  }

  pub(super) fn removed_item(&self, cx: &App) -> Vec<Div> {
    self
      .fields
      .drafts
      .iter()
      .filter(|(_, draft)| draft.control.value(cx) != draft.state.loaded)
      .map(|(&field, draft)| match draft.control {
        Control::Multi(_) => self.text_area(field, cx),
        Control::Single(_) => v_flex().child(self.input(field)),
      })
      .collect()
  }

  pub(super) fn input(&self, field: Field) -> Div {
    let mut control = gpui_kit::div().w(px(ui::FIELD_WIDTH));
    if let Some(Draft {
      control: Control::Single(input),
      ..
    }) = self.fields.drafts.get(&field)
    {
      control = control.child(Input::new(input).aria_label(field.title()));
    }
    control
  }

  pub(super) fn text_row(&self, field: Field, help: impl Into<SharedString>, cx: &App) -> AnyElement {
    ui::row_with_error(
      field.title(),
      Some(ui::help(help, cx)),
      self.input(field),
      self.field_error(field, cx),
    )
  }

  pub(super) fn field_error(&self, field: Field, cx: &App) -> Option<Div> {
    self
      .fields
      .drafts
      .get(&field)?
      .state
      .error
      .as_ref()
      .map(|message| ui::status(message.clone(), Tone::Bad, cx))
  }

  pub(super) fn text_area(&self, field: Field, cx: &App) -> Div {
    let Some(Draft {
      control: Control::Multi(editor),
      ..
    }) = self.fields.drafts.get(&field)
    else {
      return v_flex().child("This field is no longer available.");
    };
    v_flex()
      .flex_1()
      .min_h_0()
      .child(
        Editor::new(editor)
          .readonly(field == Field::Role && self.instructions.reviewing())
          .aria_label(field.title())
          .h(relative(1.0)),
      )
      .child(
        self
          .field_error(field, cx)
          .unwrap_or_else(|| ui::status("", Tone::Muted, cx))
          .flex_none(),
      )
  }
}

const CONFLICT: &str = "The file changed while you were typing. Choose which text to keep.";

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn writer_model_language_validates_the_selected_provider_and_clears_to_automatic() {
    let mut config = Config::default();
    let id = config.add_writer(noberro_session::WriterTemplate::Blank).unwrap();
    let target = SettingsTarget::Writer {
      id: id.clone(),
      tab: WriterTab::Model,
    };
    assert!(Field::page(&target).contains(&Field::Language));
    for provider in noberro_session::provider::PROVIDERS {
      provider.id.clone_into(&mut config.writer_mut(&id).unwrap().provider);
      if provider.id == "xai" {
        assert!(Field::Language.write(&mut config, &target, "en-US").is_err());
      }
      Field::Language.write(&mut config, &target, " pt-BR ").unwrap();
      assert_eq!(Field::Language.read(&config, &target).unwrap(), "pt-BR");
      Field::Language.write(&mut config, &target, " ").unwrap();
      assert_eq!(config.writer(&id).unwrap().language_hint, None);
    }
  }

  #[test]
  fn blur_commits_the_inactive_profile_but_typing_and_newlines_do_not() {
    let mut config = Config::default();
    let active = config.active().unwrap().id.clone();
    let id = config.add_profile(noberro_session::Preset::General).unwrap();
    let target = SettingsTarget::Profile {
      id: id.clone(),
      tab: ProfileTab::Instructions,
    };
    let loaded = Field::Role.read(&config, &target).unwrap();
    let edit = TextEdit {
      field: Field::Role,
      target: &target,
      provider: None,
      loaded: &loaded,
      typed: "Draft one.\nKeep it short.",
    };
    let enter = InputEvent::PressEnter {
      secondary: false,
      shift: false,
    };
    assert!(Field::Name.commits(&enter));
    for event in [InputEvent::Change, enter, InputEvent::Blur] {
      assert_eq!(edit.field.read(&config, &target).unwrap(), loaded);
      if edit.field.commits(&event) {
        edit.apply(&mut config).unwrap();
      }
    }
    assert_eq!(config.profile(&id).unwrap().role.as_deref(), Some(edit.typed));
    assert_eq!(config.active().unwrap().id, active);
    assert_ne!(config.active().unwrap().role.as_deref(), Some(edit.typed));
  }

  #[test]
  fn installation_and_default_program_stay_with_the_edited_assistant() {
    let mut config = Config::default();
    let active = config.active().unwrap().clone();
    let id = config.add_profile(noberro_session::Preset::Coding).unwrap();
    let target = SettingsTarget::Herdr(id);
    for (field, text) in [
      (Field::Program, "studio"),
      (Field::Hc, "/studio/bin/hc"),
      (Field::Herdr, "/studio/bin/herdr-app"),
      (Field::Home, "/studio/home"),
    ] {
      field.write(&mut config, &target, text).unwrap();
      assert_eq!(field.read(&config, &target).unwrap(), text);
    }
    assert_eq!(config.active().unwrap().herdr, active.herdr);
  }

  #[test]
  fn leaving_a_writer_commits_its_instruction_but_rejects_a_duplicate_name() {
    let mut config = Config::default();
    let other = config.add_writer(noberro_session::WriterTemplate::Blank).unwrap();
    config.rename_writer(&other, "Studio").unwrap();
    let id = config.add_writer(noberro_session::WriterTemplate::Blank).unwrap();
    let target = SettingsTarget::Writer {
      id: id.clone(),
      tab: WriterTab::Writer,
    };
    let before = config.writer(&id).unwrap().name.clone();
    let mut errors = Vec::new();
    for &field in Field::page(&target) {
      let loaded = field.read(&config, &target).unwrap();
      let typed = if field == Field::Name {
        "  studio "
      } else {
        "Write meeting notes."
      };
      let edit = TextEdit {
        field,
        target: &target,
        provider: None,
        loaded: &loaded,
        typed,
      };
      let mut state = TextState {
        loaded: loaded.clone().into(),
        error: None,
      };
      if !state.finish(edit.apply(&mut config).map_err(|error| error.to_string())) {
        errors.push((edit.typed.to_owned(), state.error.unwrap()));
      }
    }
    assert_eq!(errors.len(), 1);
    let (input, reason) = errors.first().unwrap();
    assert_eq!(input, "  studio ");
    assert!(reason.to_lowercase().contains("already"), "{reason}");
    let writer = config.writer(&id).unwrap();
    assert_eq!(writer.name, before);
    assert_eq!(writer.instruction, "Write meeting notes.");
  }

  #[test]
  fn another_file_edit_before_keep_my_text_reopens_the_conflict() {
    let mut config = Config::default();
    let id = config.active().unwrap().id.clone();
    let target = SettingsTarget::Profile {
      id: id.clone(),
      tab: ProfileTab::Instructions,
    };
    let mut edit = TextEdit {
      field: Field::Role,
      target: &target,
      provider: None,
      loaded: "First edit",
      typed: "My text",
    };
    config.profile_mut(&id).unwrap().role = Some("Second edit".into());
    assert_eq!(edit.apply(&mut config).unwrap_err().to_string(), CONFLICT);
    assert_eq!(config.active().unwrap().own_role(), Some("Second edit"));
    edit.loaded = "Second edit";
    edit.apply(&mut config).unwrap();
    assert_eq!(config.active().unwrap().own_role(), Some("My text"));
  }
}
