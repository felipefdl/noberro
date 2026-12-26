//! The Voice, Shortcuts, and App pages: the provider, its API key and voice, the global shortcuts, the floating
//! panel, pausing media while talking, and opening at login.

use std::collections::HashMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex};
use gpui_kit::{
  AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
  KeyDownEvent, ModifiersChangedEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
  Subscription, Task, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use noberro_audio::Clip;
use noberro_session::config::{ProviderSettings, Speed};
use noberro_session::provider::xai::TRANSCRIPTION_HINTS;
use noberro_session::provider::{self, ENGLISH, PROVIDERS, SampleText, VoiceOption};
use noberro_session::secrets::keys;
use noberro_session::tone::StartTone;
use noberro_session::{Config, Secrets, SecretsError};

use super::SettingsView;
use super::shortcut::{self, Recorded};
use super::ui::{self, Tone};
use crate::app::{self, AppModel};
use crate::hotkey::{HotkeyError, Shortcut};
use crate::platform::{self, LoginItem};

/// Where the API key stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyCheck {
  /// Reading the keychain.
  Loading,
  /// No key.
  Missing,
  /// Writing the keychain.
  Saving,
  /// Asking the provider.
  Checking,
  /// The provider accepted it and offers this many voices.
  Valid(usize),
  /// The provider refused it, or could not be reached.
  Invalid(String),
  /// The keychain refused it.
  NotSaved(String),
}

/// Leave room in the control column for the 32 px sample button and an 8 px gap.
const VOICE_MENU_WIDTH: f32 = ui::MENU_WIDTH - 40.0;

/// Where the voice sample stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sample {
  /// Nothing loads or plays.
  Idle,
  /// Asking the provider for it.
  Loading,
  /// Playing it.
  Playing,
  /// It could not be had or played.
  Failed(String),
}

/// The page's own state.
pub struct General {
  pub key_input: Entity<InputState>,
  language_input: Entity<InputState>,
  /// The language as the field last took it from the settings or saved it.
  language: String,
  /// Why the typed language was not saved.
  language_error: Option<String>,
  /// The provider whose key the field shows.
  provider: String,
  /// The key as the keychain has it.
  stored: Option<String>,
  check: KeyCheck,
  voices: Vec<VoiceOption>,
  /// The recorder of every shortcut.
  recorders: HashMap<Shortcut, FocusHandle>,
  /// While a recorder listens: which shortcut, and the modifiers held so far.
  recording: Option<(Shortcut, String)>,
  /// Why the last key pressed in the recorder was not taken.
  refusal: Option<&'static str>,
  login: LoginItem,
  /// The voice sample: where it stands, its sentence, the language asked for when that sentence is English in its
  /// place, the clip playing, and the work that loads and plays it.
  sample: Sample,
  sample_text: &'static SampleText,
  sample_asked: Option<String>,
  clip: Option<Clip>,
  sample_task: Option<Task<()>>,
  login_error: Option<String>,
  key_task: Option<Task<()>>,
  check_task: Option<Task<()>>,
  login_task: Option<Task<()>>,
}

impl General {
  pub fn new(config: &Config, window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
    let key_input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Paste the key"));
    let language = config.provider_settings().language_hint.unwrap_or_default();
    let language_input = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder("Automatic")
        .default_value(language.clone())
    });
    Self {
      key_input,
      language_input,
      language,
      language_error: None,
      provider: config.provider.clone(),
      stored: None,
      check: KeyCheck::Loading,
      voices: Vec::new(),
      recorders: Shortcut::ALL
        .into_iter()
        .map(|which| (which, cx.focus_handle()))
        .collect(),
      recording: None,
      refusal: None,
      login: LoginItem::Off,
      sample: Sample::Idle,
      sample_text: &ENGLISH,
      sample_asked: None,
      clip: None,
      sample_task: None,
      login_error: None,
      key_task: None,
      check_task: None,
      login_task: None,
    }
  }

  fn held_modifiers(&self, which: Shortcut) -> Option<&str> {
    self
      .recording
      .as_ref()
      .filter(|(listening, _)| *listening == which)
      .map(|(_, held)| held.as_str())
  }
}

/// Saves the key and the language when their field loses focus or Enter is pressed, and stops recording a shortcut
/// when the recorder loses focus.
pub fn subscribe(general: &General, window: &mut Window, cx: &mut Context<SettingsView>) -> Vec<Subscription> {
  let mut subscriptions = Vec::with_capacity(2 + Shortcut::ALL.len());
  subscriptions.extend([
    cx.subscribe_in(&general.key_input, window, |view, _, event: &InputEvent, _, cx| {
      if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
        view.commit_key(cx);
      }
    }),
    cx.subscribe_in(
      &general.language_input,
      window,
      |view, _, event: &InputEvent, window, cx| {
        if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
          view.commit_language(window, cx);
        }
      },
    ),
  ]);
  for (which, recorder) in &general.recorders {
    let which = *which;
    subscriptions.push(cx.on_blur(recorder, window, move |view, _, cx| {
      if view.general.held_modifiers(which).is_some() {
        view.stop_recording(cx);
      }
    }));
  }
  subscriptions
}

impl SettingsView {
  /// Reads the provider's key from the keychain into the field, then checks it.
  pub(super) fn load_key(&mut self, window: &Window, cx: &mut Context<Self>) {
    self.stop_sample(cx);
    let provider = self.model.read(cx).config().provider.clone();
    self.general.provider.clone_from(&provider);
    self.general.check = KeyCheck::Loading;
    self.general.voices.clear();
    self.general.check_task = None;
    let controller = self.model.read(cx).controller();
    let secrets = controller.secrets();
    let read = controller.spawn_blocking(move || secrets.get(&keys::api_key(&provider)));
    self.general.key_task = Some(cx.spawn_in(window, async move |this, cx| {
      let key = read
        .await
        .ok()
        .flatten()
        .map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty());
      let _ = this.update_in(cx, |view, window, cx| {
        view.general.key_input.update(cx, |input, cx| {
          input.set_value(key.clone().unwrap_or_default(), window, cx);
        });
        view.general.stored.clone_from(&key);
        match key {
          Some(key) => view.check_key(key, cx),
          None => view.general.check = KeyCheck::Missing,
        }
        cx.notify();
      });
    }));
  }

  /// Saves the key in the field when it differs from the stored one, then checks it. An empty field removes it.
  pub(super) fn commit_key(&mut self, cx: &mut Context<Self>) {
    let value = self.general.key_input.read(cx).value().trim().to_owned();
    let key = (!value.is_empty()).then_some(value);
    if key == self.general.stored || self.general.check == KeyCheck::Loading {
      return;
    }
    self.general.check = KeyCheck::Saving;
    self.general.check_task = None;
    let controller = self.model.read(cx).controller();
    let secrets = controller.secrets();
    let provider = self.general.provider.clone();
    let value = key.clone();
    let save = controller.spawn_blocking(move || save_key(secrets.as_ref(), &provider, value.as_deref()));
    self.general.key_task = Some(cx.spawn(async move |this, cx| {
      let saved = save.await;
      let _ = this.update(cx, |view, cx| {
        match saved {
          Ok(Ok(())) => {
            view.general.stored.clone_from(&key);
            view.model.read(cx).refresh_keys();
            if let Some(key) = key {
              view.check_key(key, cx);
            } else {
              view.general.voices.clear();
              view.general.check = KeyCheck::Missing;
            }
          }
          Ok(Err(error)) => view.general.check = KeyCheck::NotSaved(error.message),
          Err(error) => view.general.check = KeyCheck::NotSaved(error.to_string()),
        }
        cx.notify();
      });
    }));
    cx.notify();
  }

  /// The Validate button: saves a changed key, or checks the stored one again.
  fn validate(&mut self, cx: &mut Context<Self>) {
    let value = self.general.key_input.read(cx).value().trim().to_owned();
    if Some(&value) != self.general.stored.as_ref() {
      self.commit_key(cx);
    } else if let Some(key) = self.general.stored.clone() {
      self.check_key(key, cx);
    }
  }

  /// The Paste button: replaces the field with the clipboard's text and saves it.
  fn paste_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
      return;
    };
    let text = text.trim().to_owned();
    self
      .general
      .key_input
      .update(cx, |input, cx| input.set_value(text, window, cx));
    self.commit_key(cx);
  }

  /// Asks the provider for its voices with `key`, which also shows whether the key works.
  fn check_key(&mut self, key: String, cx: &Context<Self>) {
    self.general.check = KeyCheck::Checking;
    let provider = self.general.provider.clone();
    let fetch = self
      .model
      .read(cx)
      .controller()
      .spawn(async move { provider::voices(&provider, &key).await });
    self.general.check_task = Some(cx.spawn(async move |this, cx| {
      let answer = fetch.await;
      let _ = this.update(cx, |view, cx| {
        match answer {
          Ok(Ok(voices)) => {
            view.general.check = KeyCheck::Valid(voices.len());
            view.general.voices = voices;
          }
          Ok(Err(error)) => {
            view.general.voices.clear();
            view.general.check = KeyCheck::Invalid(error.to_string());
          }
          Err(error) => view.general.check = KeyCheck::Invalid(error.to_string()),
        }
        cx.notify();
      });
    }));
  }

  /// Plays `voice`'s sample, in the language the page shows, through the configured output, stopping the one
  /// playing. Nothing plays while a conversation is open, so a sample never talks over the assistant.
  fn play_sample(&mut self, voice: String, cx: &mut Context<Self>) {
    self.stop_sample(cx);
    if self.model.read(cx).state().read(cx).phase.is_active() {
      return;
    }
    let Some(api_key) = self.general.stored.clone() else {
      self.general.sample = Sample::Failed("Add the API key to hear a sample.".to_owned());
      cx.notify();
      return;
    };
    let (text, asked) = self.sample_language(cx);
    self.general.sample_text = text;
    self.general.sample_asked = asked;
    self.general.sample = Sample::Loading;
    let model = self.model.read(cx);
    let output = model.config().audio.io.output_device.clone();
    let controller = model.controller().clone();
    let provider = self.general.provider.clone();
    let samples = controller.voice_samples();
    let fetch = {
      let (provider, voice) = (provider.clone(), voice.clone());
      controller.spawn(async move { samples.get(&provider, &api_key, &voice, text).await })
    };
    self.general.sample_task = Some(cx.spawn(async move |this, cx| {
      let played = match fetch.await {
        Ok(Ok(pcm)) => match controller
          .spawn_blocking(move || Clip::play(output.as_deref(), &pcm))
          .await
        {
          Ok(Ok(playing)) => Ok(playing),
          Ok(Err(error)) => Err(format!("Could not play it: {error}")),
          Err(error) => Err(error.to_string()),
        },
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
      };
      let done = match played {
        Ok((clip, done)) => {
          let _ = this.update(cx, |view, cx| {
            view.general.clip = Some(clip);
            view.general.sample = Sample::Playing;
            cx.notify();
          });
          done
        }
        Err(error) => {
          tracing::warn!(%provider, %voice, %error, "the voice sample failed");
          let _ = this.update(cx, |view, cx| {
            view.general.sample = Sample::Failed(error);
            cx.notify();
          });
          return;
        }
      };
      let _ = done.await;
      let _ = this.update(cx, |view, cx| {
        view.general.clip = None;
        view.general.sample = Sample::Idle;
        cx.notify();
      });
    }));
    cx.notify();
  }

  /// Stops the sample that loads or plays, and clears a failure.
  pub(super) fn stop_sample(&mut self, cx: &mut Context<Self>) {
    self.general.sample_task = None;
    self.general.clip = None;
    if self.general.sample != Sample::Idle {
      self.general.sample = Sample::Idle;
      cx.notify();
    }
  }

  /// Plays `tone` once through the configured output, in place of the sample that loads or plays. Nothing plays
  /// while a conversation is open, where the tone already sounded.
  fn play_tone(&mut self, tone: StartTone, cx: &mut Context<Self>) {
    self.stop_sample(cx);
    let model = self.model.read(cx);
    let Some(pcm) = tone.pcm() else { return };
    if model.state().read(cx).phase.is_active() {
      return;
    }
    let output = model.config().audio.io.output_device.clone();
    let controller = model.controller().clone();
    self.general.sample_task = Some(cx.spawn(async move |this, cx| {
      let done = match controller
        .spawn_blocking(move || Clip::play(output.as_deref(), &pcm))
        .await
      {
        Ok(Ok((clip, done))) => {
          let _ = this.update(cx, |view, _| view.general.clip = Some(clip));
          done
        }
        Ok(Err(error)) => {
          tracing::warn!(%error, "the start tone failed");
          return;
        }
        Err(error) => {
          tracing::warn!(%error, "the start tone failed");
          return;
        }
      };
      let _ = done.await;
      let _ = this.update(cx, |view, _| view.general.clip = None);
    }));
  }

  /// Stops the sample when a conversation opens.
  pub(super) fn sync_sample(&mut self, cx: &mut Context<Self>) {
    if self.general.sample != Sample::Idle && self.model.read(cx).state().read(cx).phase.is_active() {
      self.stop_sample(cx);
    }
  }

  /// The sentence for the language the page shows: the Language field as typed, else the system's language. English
  /// stands in for a language with no sentence, which comes back with it.
  fn sample_language(&self, cx: &App) -> (&'static SampleText, Option<String>) {
    let typed = self.general.language_input.read(cx).value().trim().to_owned();
    let language = if typed.is_empty() {
      sys_locale::get_locale().unwrap_or_default()
    } else {
      typed
    };
    provider::sample_text(&language).map_or_else(
      || (&ENGLISH, (!language.is_empty()).then_some(language)),
      |text| (text, None),
    )
  }

  /// Saves the typed language. One the provider would ignore stays in the field, unsaved, with the reason.
  pub(super) fn commit_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let typed = self.general.language_input.read(cx).value();
    if typed == self.general.language {
      self.general.language_error = None;
      cx.notify();
      return;
    }
    self.model.update(cx, AppModel::follow_file);
    let provider = &self.model.read(cx).config().provider;
    if *provider != self.general.provider {
      // The file switched providers: the field is about to show the other one's language.
      return;
    }
    match checked_language(provider, &typed) {
      Ok(hint) => {
        let language = hint.clone().unwrap_or_default();
        if typed != language {
          self
            .general
            .language_input
            .update(cx, |input, cx| input.set_value(language.clone(), window, cx));
        }
        self.general.language = language;
        self.general.language_error = None;
        edit_provider(&self.model, cx, |settings| settings.language_hint = hint);
      }
      Err(expected) => self.general.language_error = Some(format!("Not saved. Grok takes {expected}.")),
    }
    cx.notify();
  }

  /// Follows outside changes: another provider's key and language, and the language when nothing typed is lost.
  pub(super) fn sync_general(&mut self, config: &Config, window: &mut Window, cx: &mut Context<Self>) {
    let switched = config.provider != self.general.provider;
    if switched {
      self.load_key(window, cx);
    }
    let language = config.provider_settings().language_hint.unwrap_or_default();
    let input = &self.general.language_input;
    let shown = input.read(cx).value();
    let typing = shown != self.general.language && input.read(cx).focus_handle(cx).is_focused(window);
    if switched || (language != self.general.language && !typing) {
      if shown != language {
        input.update(cx, |input, cx| input.set_value(language.clone(), window, cx));
      }
      self.general.language = language;
      self.general.language_error = None;
    }
  }

  /// The line under Language: why the typed code was not saved, what Grok does with the saved one, else what to
  /// enter.
  fn language_status(&self, config: &Config, cx: &App) -> Div {
    if let Some(error) = &self.general.language_error {
      return ui::status(error.clone(), Tone::Bad, cx);
    }
    let hint = config.provider_settings().language_hint.unwrap_or_default();
    match checked_language(&config.provider, &hint) {
      Err(expected) => ui::status(
        format!("Grok ignores {hint} and detects speech. Use {expected}."),
        Tone::Bad,
        cx,
      ),
      Ok(Some(code)) if config.provider == "xai" && !TRANSCRIPTION_HINTS.contains(&code.as_str()) => ui::status(
        format!("Grok has no hint for {code} and detects speech."),
        Tone::Muted,
        cx,
      ),
      Ok(_) => ui::status("A code like en or pt-BR. Blank detects it.", Tone::Muted, cx),
    }
  }

  fn start_recording(&mut self, which: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(recorder) = self.general.recorders.get(&which) {
      window.focus(recorder, cx);
    }
    self.general.recording = Some((which, String::new()));
    self.general.refusal = None;
    self.model.update(cx, |model, cx| model.pause_hotkey(true, cx));
    cx.notify();
  }

  fn stop_recording(&mut self, cx: &mut Context<Self>) {
    if self.general.recording.take().is_some() {
      self.model.update(cx, |model, cx| model.pause_hotkey(false, cx));
      cx.notify();
    }
  }

  fn record_key(&mut self, which: Shortcut, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
    if self.general.held_modifiers(which).is_none() {
      if matches!(event.keystroke.key.as_str(), "space" | "enter") {
        self.start_recording(which, window, cx);
        cx.stop_propagation();
      }
      return;
    }
    cx.stop_propagation();
    let spec = match shortcut::record(event.keystroke.modifiers, &event.keystroke.key) {
      Recorded::Shortcut(spec) => spec,
      Recorded::Clear => String::new(),
      Recorded::Cancel => {
        self.stop_recording(cx);
        return;
      }
      Recorded::Refused(reason) => {
        self.general.refusal = Some(reason);
        cx.notify();
        return;
      }
    };
    self.set_shortcut(which, spec, cx);
    self.stop_recording(cx);
  }

  /// Saves `spec` as the keys of `which`; blank removes them.
  fn set_shortcut(&self, which: Shortcut, spec: String, cx: &mut Context<Self>) {
    self.model.update(cx, |model, cx| {
      model.edit(|config| which.set_spec(config, spec), cx);
    });
  }

  fn record_modifiers(&mut self, event: &ModifiersChangedEvent, cx: &mut Context<Self>) {
    if let Some((_, held)) = &mut self.general.recording {
      *held = shortcut::held(event.modifiers);
      cx.notify();
    }
  }

  /// Reads whether the app opens at login from the system, which is the source of truth.
  pub(super) fn refresh_login(&mut self, cx: &Context<Self>) {
    let read = self.model.read(cx).controller().spawn_blocking(platform::login_item);
    self.general.login_task = Some(cx.spawn(async move |this, cx| {
      if let Ok(login) = read.await {
        let _ = this.update(cx, |view, cx| {
          view.general.login = login;
          cx.notify();
        });
      }
    }));
  }

  fn set_login(&mut self, on: bool, cx: &Context<Self>) {
    let controller = self.model.read(cx).controller();
    let change = controller.spawn_blocking(move || platform::set_login_item(on).map(|()| platform::login_item()));
    self.general.login_error = None;
    self.general.login_task = Some(cx.spawn(async move |this, cx| {
      let changed = change.await;
      let _ = this.update(cx, |view, cx| {
        match changed {
          Ok(Ok(login)) => view.general.login = login,
          Ok(Err(error)) => view.general.login_error = Some(error),
          Err(error) => view.general.login_error = Some(error.to_string()),
        }
        cx.notify();
      });
    }));
  }

  pub(super) fn voice_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let config = self.model.read(cx).config();
    let info = provider::info(&config.provider);
    let settings = config.provider_settings();
    let connectors = super::mcp::unusable_connectors(config);
    let model = &self.model;
    // Meta issues Muse's key under its own name.
    let key_name = if config.provider == "meta" {
      "Meta Model"
    } else {
      info.map_or("the provider", |info| info.name)
    };
    let providers = PROVIDERS
      .iter()
      .map(|provider| (provider.id.into(), provider.name.into()))
      .collect();
    let connection = ui::group(
      "Connection",
      None,
      vec![
        ui::row(
          "Provider",
          Some(connectors.map_or_else(
            || ui::status("Each provider has its own API key in Keychain.", Tone::Muted, cx),
            |problem| ui::status(problem, Tone::Bad, cx),
          )),
          ui::menu("provider", "Provider", providers, &config.provider, {
            let model = model.clone();
            move |id, _, cx| {
              model.update(cx, |model, cx| {
                model.edit(|config| app::switch_provider(config, &id), cx);
              });
            }
          }),
        ),
        self.key_row(this, key_name, cx),
      ],
      cx,
    );
    let voice_models = info
      .map_or(&[][..], |info| info.voice_models)
      .iter()
      .map(|name| ((*name).into(), (*name).into()))
      .collect();
    let language = &self.general.language_input;
    let mut speech = vec![self.voice_row(this, &settings.voice, cx)];
    if info.is_some_and(|info| info.speed) {
      let pace = speed_note(&config.provider);
      speech.push(speed_row(model, settings.speed, ui::status(pace, Tone::Muted, cx)));
    }
    speech.extend([
      ui::row(
        "Language",
        Some(self.language_status(config, cx)),
        Input::new(language).aria_label("Language").w(px(ui::FIELD_WIDTH)),
      ),
      self.start_tone_row(this, config.audio.start_tone, cx),
    ]);
    let mut models = vec![ui::row(
      "Voice model",
      None,
      ui::menu("voice-model", "Voice model", voice_models, &settings.model, {
        let model = model.clone();
        move |name, _, cx| edit_provider(&model, cx, |settings| settings.model = name.to_string())
      }),
    )];
    models.extend(backend_row(model, info, &settings, cx));
    let models_title = settings.reasoning.map_or("Models", |reasoning| {
      let levels = reasoning_levels(&config.provider, &settings.backend_model);
      models.push(ui::row(
        "Backend reasoning effort",
        Some(ui::status(levels, Tone::Muted, cx)),
        ui::switch("reasoning", "High backend reasoning effort", reasoning, true, {
          let model = model.clone();
          move |on, cx| edit_provider(&model, cx, |settings| settings.reasoning = Some(on))
        }),
      ));
      "Models and reasoning"
    });
    let mut groups = vec![
      connection,
      ui::group("Speech", None, speech, cx),
      ui::group(models_title, None, models, cx),
    ];
    groups.extend(search_group(model, info, &settings, cx));
    groups
  }

  /// The start tone menu. Choosing a tone saves it and plays it once.
  fn start_tone_row(&self, this: &WeakEntity<Self>, tone: StartTone, cx: &App) -> AnyElement {
    let tones = StartTone::ALL
      .iter()
      .map(|tone| (tone_id(*tone).into(), tone_label(*tone).into()))
      .collect();
    ui::row(
      "Start tone",
      Some(ui::help("Plays when you start voice.", cx)),
      ui::menu("start-tone", "Start tone", tones, tone_id(tone), {
        let (model, this) = (self.model.clone(), this.clone());
        move |id, _, cx| {
          let Some(tone) = StartTone::ALL.into_iter().find(|tone| tone_id(*tone) == id.as_ref()) else {
            return;
          };
          model.update(cx, |model, cx| model.edit(|config| config.audio.start_tone = tone, cx));
          let _ = this.update(cx, |view, cx| view.play_tone(tone, cx));
        }
      }),
    )
  }

  /// The voice menu with the sample's play button beside it. Choosing a voice saves it and plays its sample, so
  /// walking the menu compares voices; the button plays the voice shown, and stops it while it plays.
  fn voice_row(&self, this: &WeakEntity<Self>, voice: &str, cx: &App) -> AnyElement {
    let talking = self.model.read(cx).state().read(cx).phase.is_active();
    let language = self.general.sample_text.name;
    let (text, tone): (SharedString, Tone) = match &self.general.sample {
      _ if talking => ("Samples wait until you stop voice.".into(), Tone::Muted),
      Sample::Failed(error) => (format!("Sample failed: {error}").into(), Tone::Bad),
      Sample::Loading => (format!("Loading a sample in {language}").into(), Tone::Muted),
      Sample::Playing => self.general.sample_asked.as_ref().map_or_else(
        || (format!("Playing a sample in {language}.").into(), Tone::Muted),
        |asked| {
          (
            format!("No sample sentence for {asked}: playing English.").into(),
            Tone::Muted,
          )
        },
      ),
      Sample::Idle if self.general.voices.is_empty() => ("Validate the key to load voices.".into(), Tone::Muted),
      Sample::Idle => ("Choose a voice to hear a sample.".into(), Tone::Muted),
    };
    let menu = ui::sized_menu(VOICE_MENU_WIDTH, "voice", "Voice", self.voice_options(voice), voice, {
      let (model, this) = (self.model.clone(), this.clone());
      move |voice, _, cx| {
        edit_provider(&model, cx, |settings| settings.voice = voice.to_string());
        let _ = this.update(cx, |view, cx| view.play_sample(voice.to_string(), cx));
      }
    });
    let busy = matches!(self.general.sample, Sample::Loading | Sample::Playing);
    let label = if busy { "Stop the sample" } else { "Play a sample" };
    let sample = Button::new("voice-sample")
      .icon(if self.general.sample == Sample::Playing {
        IconName::Square
      } else {
        IconName::Play
      })
      .outline()
      .loading(self.general.sample == Sample::Loading)
      .disabled(talking || self.general.stored.is_none())
      .accessibility_label(label)
      .tooltip(label)
      .on_click({
        let this = this.clone();
        let voice = voice.to_owned();
        move |_, _, cx| {
          let _ = this.update(cx, |view, cx| {
            if matches!(view.general.sample, Sample::Loading | Sample::Playing) {
              view.stop_sample(cx);
            } else {
              view.play_sample(voice.clone(), cx);
            }
          });
        }
      });
    ui::row(
      "Voice",
      Some(ui::status(text, tone, cx)),
      h_flex()
        .w(px(ui::MENU_WIDTH))
        .gap_2()
        .items_center()
        .justify_between()
        .child(menu)
        .child(sample),
    )
  }

  /// The voices the provider offers, with the configured one kept when the list has not loaded.
  fn voice_options(&self, current: &str) -> Vec<(SharedString, SharedString)> {
    let mut options: Vec<(SharedString, SharedString)> = self
      .general
      .voices
      .iter()
      .map(|voice| {
        let label = if voice.summary.is_empty() {
          voice.name.clone()
        } else {
          format!("{} ({})", voice.name, voice.summary)
        };
        (voice.id.clone().into(), label.into())
      })
      .collect();
    if !options.iter().any(|(id, _)| id.as_ref() == current) {
      options.insert(0, (current.to_owned().into(), current.to_owned().into()));
    }
    options
  }

  fn key_row(&self, this: &WeakEntity<Self>, name: &str, cx: &App) -> AnyElement {
    let (text, tone): (SharedString, Tone) = match &self.general.check {
      KeyCheck::Loading => ("Reading the keychain".into(), Tone::Muted),
      KeyCheck::Missing => (format!("Add your {name} API key to start talking.").into(), Tone::Bad),
      KeyCheck::Saving => ("Saving to the keychain".into(), Tone::Muted),
      KeyCheck::Checking => ("Checking the key".into(), Tone::Muted),
      KeyCheck::Valid(count) => (format!("The key works. {count} voices available.").into(), Tone::Good),
      KeyCheck::Invalid(error) => (format!("The key did not work: {error}").into(), Tone::Bad),
      KeyCheck::NotSaved(error) => (format!("Could not save the key: {error}").into(), Tone::Bad),
    };
    let busy = matches!(
      self.general.check,
      KeyCheck::Loading | KeyCheck::Saving | KeyCheck::Checking
    );
    let paste = ui::button("paste-key", "Paste").on_click({
      let this = this.clone();
      move |_, window, cx| {
        let _ = this.update(cx, |view, cx| view.paste_key(window, cx));
      }
    });
    let validate = ui::button("validate-key", "Validate").disabled(busy).on_click({
      let this = this.clone();
      move |_, _, cx| {
        let _ = this.update(cx, Self::validate);
      }
    });
    ui::block(
      "API key",
      Some(ui::status(text, tone, cx)),
      None,
      h_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(
          div()
            .flex_1()
            .min_w_0()
            .child(Input::new(&self.general.key_input).aria_label("API key").mask_toggle()),
        )
        .child(paste)
        .child(validate),
    )
  }

  pub(super) fn shortcuts_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let row = |which| self.shortcut_row(which, this, cx);
    vec![
      ui::group(
        "Conversation",
        Some("Shortcuts work in any app. Click one and press new keys, or click × to remove it.".into()),
        vec![
          row(Shortcut::Talk),
          row(Shortcut::Mute),
          row(Shortcut::Chat),
          row(Shortcut::Orb),
          row(Shortcut::NewConversation),
        ],
        cx,
      ),
      ui::group(
        "Agent updates",
        None,
        vec![row(Shortcut::Brief), row(Shortcut::Watch)],
        cx,
      ),
      ui::group(
        "Windows",
        None,
        vec![row(Shortcut::ShowContext), row(Shortcut::Settings)],
        cx,
      ),
    ]
  }

  fn shortcut_row(&self, which: Shortcut, this: &WeakEntity<Self>, cx: &App) -> AnyElement {
    let model = self.model.read(cx);
    let title = which.name();
    let hotkey = which.spec(model.config());
    let purpose = match which {
      Shortcut::Talk => "Start or stop voice without clearing chat.",
      Shortcut::Brief => "Hear a summary without using the mic.",
      Shortcut::Watch => "Turn alerts for agent updates on or off.",
      Shortcut::Chat => "Open Chat and focus the message field.",
      Shortcut::Orb => "Switch between the orb and the floating panel.",
      Shortcut::Mute => "Mute or unmute your microphone.",
      Shortcut::NewConversation => "Clear the conversation after you confirm.",
      Shortcut::ShowContext => "See what the assistant knows right now.",
      Shortcut::Settings => "Open this window.",
    };
    let error = model.hotkey_error(which).map(hotkey_problem);
    let recording = self.general.held_modifiers(which);
    let (text, tone): (SharedString, Tone) = match (recording, self.general.refusal, error) {
      (Some(_), Some(reason), _) => (reason.into(), Tone::Bad),
      (Some(_), None, _) => ("Press the keys now.".into(), Tone::Muted),
      (None, _, Some(error)) => (error.into(), Tone::Bad),
      (None, _, None) => (purpose.into(), Tone::Muted),
    };
    let shown: SharedString = match recording {
      Some("") => "Press keys".into(),
      Some(held) => held.to_owned().into(),
      None if hotkey.is_empty() => "Not set".into(),
      None => hotkey.to_owned().into(),
    };
    let listening = recording.is_some();
    let theme = cx.theme();
    let field = div()
      .id(SharedString::from(format!("shortcut-recorder-{title}")))
      .when_some(self.general.recorders.get(&which), |field, recorder| {
        field.track_focus(recorder)
      })
      .tab_index(0)
      .focus_visible(|style| style.border_color(theme.ring))
      .role(gpui_kit::Role::Button)
      .aria_label(format!("{title}: {shown}"))
      .w(px(ui::MENU_WIDTH))
      .h_8()
      .px_8()
      .flex()
      .items_center()
      .justify_center()
      .rounded(theme.radius)
      .border_1()
      .border_color(if listening { theme.ring } else { theme.input })
      .bg(if listening { theme.accent } else { theme.background })
      .text_sm()
      .when(hotkey.is_empty() && !listening, |field| {
        field.text_color(theme.muted_foreground)
      })
      .cursor_pointer()
      .child(shown)
      .on_click({
        let this = this.clone();
        move |_, window, cx| {
          let _ = this.update(cx, |view, cx| view.start_recording(which, window, cx));
        }
      })
      .capture_key_down({
        let this = this.clone();
        move |event, window, cx| {
          let _ = this.update(cx, |view, cx| view.record_key(which, event, window, cx));
        }
      })
      .on_modifiers_changed({
        let this = this.clone();
        move |event, _, cx| {
          let _ = this.update(cx, |view, cx| view.record_modifiers(event, cx));
        }
      });
    // The slot beside the keys is always there, so setting or removing a shortcut moves nothing.
    let remove = (!hotkey.is_empty()).then(|| {
      let this = this.clone();
      h_flex().absolute().right_1().top_0().bottom_0().child(
        Button::new(SharedString::from(format!("shortcut-remove-{title}")))
          .ghost()
          .xsmall()
          .icon(IconName::Close)
          .accessibility_label(format!("Remove the {title} shortcut"))
          .tooltip("Remove shortcut")
          .on_click(move |_, _, cx| {
            let _ = this.update(cx, |view, cx| {
              view.set_shortcut(which, String::new(), cx);
              view.stop_recording(cx);
            });
          }),
      )
    });
    ui::row(
      title,
      Some(ui::status(text, tone, cx)),
      div().relative().child(field).children(remove),
    )
  }

  pub(super) fn app_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let model = &self.model;
    let hud = model.read(cx).config().app.hud;
    let debug_logs = model.read(cx).config().app.debug_logs;
    let pause_media = platform::MEDIA_PAUSE_AVAILABLE && model.read(cx).config().app.pause_media;
    let pause_media_help = if platform::MEDIA_PAUSE_AVAILABLE {
      "Pause playback in other apps during voice and resume it afterward. Requires Accessibility access."
    } else {
      "Not available on this system."
    };
    let log_folder =
      crate::logs::dir().map_or_else(String::new, |dir| format!(" The log folder is {}.", dir.display()));
    let behavior = ui::group(
      "Startup and voice",
      None,
      vec![
        self.login_row(this, cx),
        ui::row(
          "Show the floating panel",
          Some(ui::help(
            "Show live captions at the top of the screen during voice.",
            cx,
          )),
          ui::switch("hud", "Show the floating panel", hud, true, {
            let model = model.clone();
            move |on, cx| model.update(cx, |model, cx| model.edit(|config| config.app.hud = on, cx))
          }),
        ),
        ui::row(
          "Pause media while talking",
          Some(ui::help(pause_media_help, cx)),
          ui::switch(
            "pause-media",
            "Pause media while talking",
            pause_media,
            platform::MEDIA_PAUSE_AVAILABLE,
            {
              let model = model.clone();
              move |on, cx| {
                if on {
                  // The system's prompt for the Accessibility permission the media key needs, when it is missing.
                  drop(
                    model
                      .read(cx)
                      .controller()
                      .spawn_blocking(platform::request_media_key_access),
                  );
                }
                model.update(cx, |model, cx| model.edit(|config| config.app.pause_media = on, cx));
              }
            },
          ),
        ),
      ],
      cx,
    );
    let history = ui::group(
      "History and logs",
      None,
      vec![
        ui::row(
          "Conversation history",
          Some(ui::help(
            "This Mac saves your conversation. A new conversation clears messages and memory on all devices.",
            cx,
          )),
          ui::button("app-new-conversation", "New conversation").on_click({
            let model = model.clone();
            move |_, _, cx| model.update(cx, |model, cx| model.confirm_reset(cx))
          }),
        ),
        ui::row(
          "Debug logs",
          Some(ui::help(
            format!("Record full conversations, tool calls and MCP requests for troubleshooting.{log_folder}"),
            cx,
          )),
          ui::switch("debug-logs", "Debug logs", debug_logs, true, {
            let model = model.clone();
            move |on, cx| model.update(cx, |model, cx| model.edit(|config| config.app.debug_logs = on, cx))
          }),
        ),
      ],
      cx,
    );
    vec![behavior, history]
  }

  fn login_row(&self, this: &WeakEntity<Self>, cx: &App) -> AnyElement {
    let login = &self.general.login;
    let (text, tone): (SharedString, Tone) = match (&self.general.login_error, login) {
      (Some(error), _) => (error.clone().into(), Tone::Bad),
      (None, LoginItem::On | LoginItem::Off) => ("Open Noberro in the menu bar.".into(), Tone::Muted),
      (None, LoginItem::NeedsApproval) => ("Allow Noberro in Login Items to finish.".into(), Tone::Bad),
      (None, LoginItem::Unavailable) => ("Available when Noberro runs as an app.".into(), Tone::Muted),
    };
    let on = matches!(login, LoginItem::On | LoginItem::NeedsApproval);
    let approve = (*login == LoginItem::NeedsApproval)
      .then(|| ui::button("login-items", "Open Login Items").on_click(|_, _, _| platform::open_login_items_settings()));
    let this = this.clone();
    ui::row(
      "Launch at login",
      Some(ui::status(text, tone, cx)),
      h_flex().gap_2().items_center().children(approve).child(ui::switch(
        "launch-at-login",
        "Launch at login",
        on,
        *login != LoginItem::Unavailable,
        move |on, cx| {
          let _ = this.update(cx, |view, cx| view.set_login(on, cx));
        },
      )),
    )
  }
}

/// The provider's own searches, when it has any.
fn search_group(
  model: &Entity<AppModel>,
  info: Option<&provider::ProviderInfo>,
  settings: &ProviderSettings,
  cx: &App,
) -> Option<Div> {
  let mut searches = Vec::new();
  if info.is_some_and(|info| info.web_search) {
    searches.push(ui::row(
      "Web search",
      Some(ui::help("Looks things up on the web when you ask.", cx)),
      ui::switch("web-search", "Web search", settings.web_search, true, {
        let model = model.clone();
        move |on, cx| edit_provider(&model, cx, |settings| settings.web_search = on)
      }),
    ));
  }
  if info.is_some_and(|info| info.x_search) {
    searches.push(ui::row(
      "X search",
      Some(ui::help("Searches posts on X when you ask.", cx)),
      ui::switch("x-search", "X search", settings.x_search, true, {
        let model = model.clone();
        move |on, cx| edit_provider(&model, cx, |settings| settings.x_search = on)
      }),
    ));
  }
  let name = info.map_or("the provider", |info| info.name);
  (!searches.is_empty()).then(|| {
    ui::group(
      "Search",
      Some(format!("Run by {name}, not on this Mac.").into()),
      searches,
      cx,
    )
  })
}

/// What to expect of the speed from a provider that takes it as an instruction to the voice, not a playback rate.
fn speed_note(provider: &str) -> &'static str {
  match provider {
    "openai" => "GPT-Live may not speed up.",
    "meta" => "Muse may not match it exactly.",
    _ => "",
  }
}

/// The efforts the reasoning switch stands for on `provider`'s backend model.
fn reasoning_levels(provider: &str, backend_model: &str) -> &'static str {
  let off = if provider == "meta" {
    provider::meta::backend_effort(false)
  } else {
    provider::openai::backend_effort(false, backend_model)
  };
  if off == "none" {
    "On: high. Off: none."
  } else {
    "On: high. Off: low."
  }
}

/// The speaking speed menu: the presets, and a speed set in the config file that is not one of them.
fn speed_row(model: &Entity<AppModel>, current: Speed, detail: Div) -> AnyElement {
  let mut options: Vec<(SharedString, SharedString)> = Speed::PRESETS
    .iter()
    .map(|speed| (speed.hundredths().to_string().into(), speed.label().into()))
    .collect();
  if !Speed::PRESETS.contains(&current) {
    options.push((current.hundredths().to_string().into(), current.label().into()));
  }
  ui::row(
    "Speaking speed",
    Some(detail),
    ui::menu(
      "voice-speed",
      "Speaking speed",
      options,
      &current.hundredths().to_string(),
      {
        let model = model.clone();
        move |value, _, cx| {
          if let Ok(hundredths) = value.parse::<u16>() {
            let speed = Speed::new(f64::from(hundredths) / 100.0);
            edit_provider(&model, cx, |settings| settings.speed = speed);
          }
        }
      },
    ),
  )
}

/// Changes the current provider's settings, then saves and applies them. Nothing changes when the file switched
/// providers meanwhile: the value is not the new one's.
fn edit_provider(model: &Entity<AppModel>, cx: &mut App, change: impl FnOnce(&mut ProviderSettings)) {
  model.update(cx, |model, cx| {
    let provider = model.config().provider.clone();
    model.edit(
      |config| {
        if config.provider == provider {
          change(provider_block(config));
        }
      },
      cx,
    );
  });
}

/// What `typed` saves as for `provider`: `None` when blank, and Grok's own spelling of a code it takes. The error
/// says what to enter instead of a code Grok would ignore. A language Grok has no hint for still saves, since it also
/// sets the language Noberro starts in.
fn checked_language(provider: &str, typed: &str) -> Result<Option<String>, String> {
  let typed = typed.trim();
  if typed.is_empty() {
    return Ok(None);
  }
  if provider != "xai" {
    return Ok(Some(typed.to_owned()));
  }
  let code = typed.replace('_', "-");
  if let Some(known) = TRANSCRIPTION_HINTS
    .iter()
    .find(|known| known.eq_ignore_ascii_case(&code))
  {
    return Ok(Some((*known).to_owned()));
  }
  let primary = |code: &str| code.split('-').next().unwrap_or_default().to_ascii_lowercase();
  let language = primary(&code);
  if !matches!(language.len(), 2 | 3) || !language.bytes().all(|byte| byte.is_ascii_lowercase()) {
    return Err("a code like en or pt-BR".to_owned());
  }
  let accepted: Vec<&str> = TRANSCRIPTION_HINTS
    .iter()
    .copied()
    .filter(|known| primary(known) == language)
    .collect();
  if accepted.is_empty() {
    Ok(Some(code))
  } else {
    Err(accepted.join(" or "))
  }
}

/// The settings block of the provider in use, made from its defaults when the file has none. Only that block is
/// edited: the other providers' blocks stay as they are.
pub fn provider_block(config: &mut Config) -> &mut ProviderSettings {
  let id = config.provider.clone();
  config
    .providers
    .entry(id)
    .or_insert_with_key(|id| ProviderSettings::default_for(id))
}

/// The backend model menu, for a provider that delegates to one.
fn backend_row(
  model: &Entity<AppModel>,
  info: Option<&provider::ProviderInfo>,
  settings: &ProviderSettings,
  cx: &App,
) -> Option<AnyElement> {
  let info = info.filter(|info| !info.backend_models.is_empty())?;
  Some(ui::row(
    "Backend model",
    Some(ui::help("Handles answers and tool calls.", cx)),
    ui::menu(
      "backend-model",
      "Backend model",
      backend_options(info.backend_models, &settings.backend_model),
      &settings.backend_model,
      {
        let model = model.clone();
        move |name, _, cx| edit_provider(&model, cx, |settings| settings.backend_model = name.to_string())
      },
    ),
  ))
}

/// The backend models `models` offers, with `current` kept when the config file names another one.
fn backend_options(models: &[&str], current: &str) -> Vec<(SharedString, SharedString)> {
  let mut options: Vec<(SharedString, SharedString)> =
    models.iter().map(|name| ((*name).into(), (*name).into())).collect();
  if !current.is_empty() && !models.contains(&current) {
    options.insert(0, (current.to_owned().into(), current.to_owned().into()));
  }
  options
}

/// Stores `provider`'s API key, or removes it with `None`. Every provider's key has its own entry, so this never
/// touches another provider's.
fn save_key(secrets: &dyn Secrets, provider: &str, key: Option<&str>) -> Result<(), SecretsError> {
  secrets.set(&keys::api_key(provider), key)
}

/// What the settings show when a shortcut is not active.
fn hotkey_problem(error: &HotkeyError) -> String {
  match error {
    HotkeyError::Invalid(spec) => format!("{spec} is not a key combination. Record another one."),
    HotkeyError::Taken(spec) => format!("Another app already uses {spec}. Record a different one."),
    HotkeyError::InUse(spec, action) => format!("{spec} is already the {action} shortcut. Record a different one."),
    HotkeyError::Unavailable(reason) => format!("Global shortcuts are unavailable: {reason}"),
  }
}

/// The start tone's id in the menu: its name in the config file.
const fn tone_id(tone: StartTone) -> &'static str {
  match tone {
    StartTone::Off => "off",
    StartTone::Blip => "blip",
    StartTone::Pip => "pip",
    StartTone::Rise => "rise",
    StartTone::Step => "step",
    StartTone::Double => "double",
    StartTone::Climb => "climb",
    StartTone::Lift => "lift",
  }
}

/// The start tone's name in the menu.
const fn tone_label(tone: StartTone) -> &'static str {
  match tone {
    StartTone::Off => "Off",
    StartTone::Blip => "Blip",
    StartTone::Pip => "Pip",
    StartTone::Rise => "Rise",
    StartTone::Step => "Step",
    StartTone::Double => "Double",
    StartTone::Climb => "Climb",
    StartTone::Lift => "Lift",
  }
}

#[cfg(test)]
mod tests {
  use noberro_session::MemorySecrets;

  use super::*;

  fn every_provider(current: &str) -> Config {
    let mut config = Config::default();
    for id in ["xai", "openai", "meta"] {
      config
        .providers
        .insert(id.to_owned(), ProviderSettings::default_for(id));
    }
    current.clone_into(&mut config.provider);
    config
  }

  #[test]
  fn editing_one_provider_leaves_the_other_block_alone() {
    for (current, other) in [
      ("openai", "xai"),
      ("xai", "openai"),
      ("meta", "openai"),
      ("openai", "meta"),
    ] {
      let mut config = every_provider(current);
      let untouched = config.providers[other].clone();
      let block = provider_block(&mut config);
      block.voice = "changed".to_owned();
      block.language_hint = Some("pt-BR".to_owned());
      block.web_search = !block.web_search;
      assert_eq!(config.providers[other], untouched, "editing {current} changed {other}");
      assert_eq!(config.provider_settings().voice, "changed");
    }
  }

  #[test]
  fn editing_a_provider_without_a_block_starts_from_its_defaults() {
    let mut config = Config::default();
    config.providers.clear();
    "openai".clone_into(&mut config.provider);
    provider_block(&mut config).reasoning = Some(true);
    let mut expected = ProviderSettings::default_for("openai");
    expected.reasoning = Some(true);
    assert_eq!(config.providers.get("openai"), Some(&expected));
    assert!(!config.providers.contains_key("xai"));
  }

  #[test]
  fn saving_or_removing_one_providers_key_keeps_the_others() {
    for (current, other) in [
      ("openai", "xai"),
      ("xai", "openai"),
      ("meta", "openai"),
      ("openai", "meta"),
    ] {
      let secrets = MemorySecrets::new();
      save_key(&secrets, other, Some("other-key")).unwrap();
      save_key(&secrets, current, Some("new-key")).unwrap();
      assert_eq!(secrets.get(&keys::api_key(current)).as_deref(), Some("new-key"));
      assert_eq!(secrets.get(&keys::api_key(other)).as_deref(), Some("other-key"));
      save_key(&secrets, current, None).unwrap();
      assert_eq!(secrets.get(&keys::api_key(current)), None);
      assert_eq!(secrets.get(&keys::api_key(other)).as_deref(), Some("other-key"));
    }
  }

  #[test]
  fn the_reasoning_line_names_the_effort_each_provider_uses_when_off() {
    assert_eq!(reasoning_levels("openai", "gpt-6-luna"), "On: high. Off: none.");
    assert_eq!(reasoning_levels("meta", "muse-spark-1.3"), "On: high. Off: low.");
  }

  #[test]
  fn the_backend_menu_keeps_a_model_the_file_names() {
    let ids = |options: Vec<(SharedString, SharedString)>| {
      options.into_iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(ids(backend_options(&["a", "b"], "b")), ["a", "b"]);
    assert_eq!(ids(backend_options(&["a", "b"], "c")), ["c", "a", "b"]);
    assert_eq!(ids(backend_options(&["a", "b"], "")), ["a", "b"]);
  }

  #[test]
  fn grok_takes_spanish_and_portuguese_only_with_a_region_it_knows() {
    for typed in ["es", "ES", "es-AR", "es-419"] {
      assert_eq!(
        checked_language("xai", typed),
        Err("es-MX or es-ES".to_owned()),
        "{typed}"
      );
    }
    for typed in ["pt", "pt-AO"] {
      assert_eq!(
        checked_language("xai", typed),
        Err("pt-BR or pt-PT".to_owned()),
        "{typed}"
      );
    }
    for (typed, saved) in [("pt-br", "pt-BR"), (" es_MX ", "es-MX"), ("EN", "en")] {
      assert_eq!(checked_language("xai", typed), Ok(Some(saved.to_owned())), "{typed}");
    }
  }

  #[test]
  fn a_language_grok_would_ignore_is_refused_or_kept_for_speaking() {
    assert_eq!(checked_language("xai", "en-US"), Err("en".to_owned()));
    assert_eq!(
      checked_language("xai", "spanish"),
      Err("a code like en or pt-BR".to_owned())
    );
    assert_eq!(checked_language("xai", "nl"), Ok(Some("nl".to_owned())));
    assert_eq!(checked_language("xai", "  "), Ok(None));
  }

  #[test]
  fn other_providers_keep_the_language_as_typed() {
    for typed in ["es", "pt", "en-US"] {
      assert_eq!(checked_language("openai", typed), Ok(Some(typed.to_owned())));
    }
  }
}
