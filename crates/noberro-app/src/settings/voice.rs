//! Model options are bound to the selected item and its explicit provider, never to the active conversation.

use super::fields::{Field, provider_block};
use super::ui;
use super::{SettingsTarget, SettingsView};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, h_flex};
use gpui_kit::{AnyElement, Context, Div, ParentElement as _, SharedString, Styled as _, Task};
use noberro_audio::Clip;
use noberro_session::config::Speed;
use noberro_session::provider::xai::TRANSCRIPTION_HINTS;
use noberro_session::provider::{self, PROVIDERS, VoiceOption};
use noberro_session::secrets::keys;
use noberro_session::tone::StartTone;
use noberro_session::{Config, EditError, ProfileConfig, WriterConfig};

/// Leave room in the control column for the 32 px sample button and an 8 px gap.
const VOICE_MENU_WIDTH: f32 = ui::MENU_WIDTH - 40.0;

/// Where the voice sample stands.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
enum Sample {
  /// Nothing loads or plays.
  #[default]
  Idle,
  /// Asking the provider for it.
  Loading,
  /// Playing it.
  Playing,
  /// It could not be had or played.
  Failed(String),
}

#[derive(Default)]
pub(super) struct VoicePane {
  provider: String,
  voices: Vec<VoiceOption>,
  error: Option<String>,
  list: Option<Task<()>>,
  sample: Sample,
  sample_task: Option<Task<()>>,
  clip: Option<Clip>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
  Provider,
  Voice,
  VoiceModel,
  TextModel,
  Effort,
  Speed,
}
impl Choice {
  const fn title(self) -> &'static str {
    match self {
      Self::Provider => "Provider",
      Self::Voice => "Voice",
      Self::VoiceModel => "Voice model",
      Self::TextModel => "Text model",
      Self::Effort => "Effort",
      Self::Speed => "Speaking speed",
    }
  }

  fn set(self, config: &mut Config, target: &SettingsTarget, provider: &str, value: &str) -> Result<(), EditError> {
    let stale = || EditError::Invalid("The provider changed. Choose again.".into());
    let speed = || {
      value
        .parse::<u16>()
        .map(|value| Speed::new(f64::from(value) / 100.0))
        .map_err(|_| EditError::Invalid("Choose a speaking speed.".into()))
    };
    match target {
      SettingsTarget::Profile { id, .. } => {
        let profile = config.profile_mut(id)?;
        if profile.provider != provider {
          return Err(stale());
        }
        match self {
          Self::Provider => value.clone_into(&mut profile.provider),
          Self::Voice => value.clone_into(&mut provider_block(profile).voice),
          Self::VoiceModel => value.clone_into(&mut provider_block(profile).model),
          Self::TextModel => value.clone_into(&mut provider_block(profile).backend_model),
          Self::Speed => provider_block(profile).speed = speed()?,
          Self::Effort => return Err(stale()),
        }
      }
      SettingsTarget::Writer { id, .. } => {
        let writer = config.writer_mut(id)?;
        if writer.provider != provider {
          return Err(stale());
        }
        let choice = || (!value.is_empty()).then(|| value.to_owned());
        match self {
          Self::Provider if writer.provider != value => {
            value.clone_into(&mut writer.provider);
            writer.voice = None;
            writer.voice_model = None;
            writer.model = None;
            writer.effort = None;
          }
          Self::Provider => {}
          Self::Voice => writer.voice = choice(),
          Self::VoiceModel => writer.voice_model = choice(),
          Self::TextModel => {
            writer.model = choice();
            writer.effort = writer.resolve().effort;
          }
          Self::Effort => writer.effort = choice(),
          Self::Speed => writer.speed = (!value.is_empty()).then(speed).transpose()?,
        }
      }
      _ => return Err(stale()),
    }
    Ok(())
  }
}

impl SettingsView {
  pub(super) fn load_voices(&mut self, cx: &Context<Self>) {
    self.voice = VoicePane::default();
    let model = self.model.read(cx);
    let config = model.config();
    let provider = match &self.target {
      SettingsTarget::Profile { id, .. } => config.profile(id).map(|p| &p.provider),
      SettingsTarget::Writer { id, .. } => config.writer(id).map(|w| &w.provider),
      _ => None,
    };
    let Some(provider) = provider.cloned() else { return };
    self.voice.provider.clone_from(&provider);
    let controller = model.controller();
    let secrets = controller.secrets();
    let slot = keys::api_key(&provider);
    let read = controller.spawn_blocking(move || secrets.get(&slot));
    let request = controller.spawn(async move {
      let key = read.await.ok().flatten().ok_or("Add an API key to list voices.")?;
      provider::voices(&provider, &key)
        .await
        .map_err(|_| "Could not list voices. Check the API key and connection.")
    });
    self.voice.list = Some(cx.spawn(async move |this, cx| {
      let result = request.await.unwrap_or(Err("Could not load voices."));
      let _ = this.update(cx, |view, cx| {
        view.voice.list = None;
        match result {
          Ok(voices) => view.voice.voices = voices,
          Err(message) => view.voice.error = Some(message.to_owned()),
        }
        cx.notify();
      });
    }));
  }

  fn play_sample(&mut self, voice: String, cx: &mut Context<Self>) {
    self.stop_sample(cx);
    let model = self.model.read(cx);
    if model.state().read(cx).phase.is_active() {
      return;
    }
    let language = match &self.target {
      SettingsTarget::Profile { id, .. } => model
        .config()
        .profile(id)
        .and_then(|p| p.provider_settings().language_hint),
      SettingsTarget::Writer { id, .. } => model.config().writer(id).and_then(|w| w.language_hint.clone()),
      _ => None,
    }
    .or_else(sys_locale::get_locale)
    .unwrap_or_default();
    let text = provider::sample_text(&language).unwrap_or(&provider::ENGLISH);
    let secrets = model.controller().secrets();
    self.voice.sample = Sample::Loading;
    let output = model.config().audio.io.output_device.clone();
    let controller = model.controller().clone();
    let provider = self.voice.provider.clone();
    let samples = controller.voice_samples();
    let fetch = {
      let slot = keys::api_key(&provider);
      let read = controller.spawn_blocking(move || secrets.get(&slot));
      controller.spawn(async move {
        let key = read.await.ok().flatten().ok_or("Add an API key to hear a sample.")?;
        samples
          .get(&provider, &key, &voice, text)
          .await
          .map_err(|_| "The provider could not play this voice.")
      })
    };
    self.voice.sample_task = Some(cx.spawn(async move |this, cx| {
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
            view.voice.clip = Some(clip);
            view.voice.sample = Sample::Playing;
            cx.notify();
          });
          done
        }
        Err(error) => {
          tracing::warn!(%error, "the voice sample failed");
          let _ = this.update(cx, |view, cx| {
            view.voice.sample = Sample::Failed(error);
            cx.notify();
          });
          return;
        }
      };
      let _ = done.await;
      let _ = this.update(cx, |view, cx| {
        view.voice.clip = None;
        view.voice.sample = Sample::Idle;
        cx.notify();
      });
    }));
    cx.notify();
  }

  /// Stops the sample that loads or plays, and clears a failure.
  pub(super) fn stop_sample(&mut self, cx: &mut Context<Self>) {
    self.voice.sample_task = None;
    self.voice.clip = None;
    if self.voice.sample != Sample::Idle {
      self.voice.sample = Sample::Idle;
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
    self.voice.sample_task = Some(cx.spawn(async move |this, cx| {
      let done = match controller
        .spawn_blocking(move || Clip::play(output.as_deref(), &pcm))
        .await
      {
        Ok(Ok((clip, done))) => {
          let _ = this.update(cx, |view, _| view.voice.clip = Some(clip));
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
      let _ = this.update(cx, |view, _| view.voice.clip = None);
    }));
  }

  /// Stops the sample when a conversation opens.
  pub(super) fn sync_sample(&mut self, cx: &mut Context<Self>) {
    if self.voice.sample != Sample::Idle && self.model.read(cx).state().read(cx).phase.is_active() {
      self.stop_sample(cx);
    }
  }

  fn option_row(
    &self,
    choice: Choice,
    help: &str,
    options: Vec<(SharedString, SharedString)>,
    current: &str,
    cx: &Context<Self>,
  ) -> AnyElement {
    let title = choice.title();
    let this = cx.weak_entity();
    let provider = self.voice.provider.clone();
    let target = self.target.clone();
    let sample = choice == Choice::Voice;
    let menu = ui::sized_menu(
      if sample { VOICE_MENU_WIDTH } else { ui::MENU_WIDTH },
      title,
      title,
      options,
      current,
      move |value, window, cx| {
        let _ = this.update(cx, |view, cx| {
          if view.target != target || !view.commit_fields(Some(window), cx) {
            return;
          }
          if view
            .save(title, |config| choice.set(config, &target, &provider, &value), cx)
            .is_some()
            && sample
          {
            view.play_sample(value.to_string(), cx);
          }
        });
      },
    );
    let mut controls = h_flex().items_center().gap_2().child(menu);
    if sample {
      let busy = matches!(self.voice.sample, Sample::Loading | Sample::Playing);
      let voice = current.to_owned();
      let label = if busy { "Stop sample" } else { "Play a sample" };
      controls = controls.child(
        Button::new("sample")
          .outline()
          .icon(if busy { IconName::Square } else { IconName::Play })
          .tooltip(label)
          .accessibility_label(label)
          .disabled(self.model.read(cx).state().read(cx).phase.is_active())
          .on_click(cx.listener(move |view, _, _, cx| {
            if busy {
              view.stop_sample(cx);
            } else {
              view.play_sample(voice.clone(), cx);
            }
          })),
      );
    }
    self.setting(title, help.to_owned(), controls, cx)
  }

  fn common_rows(&self, provider: &str, voice: &str, model: &str, cx: &Context<Self>) -> Vec<AnyElement> {
    let options = PROVIDERS
      .iter()
      .map(|info| (info.id.into(), info.name.into()))
      .collect();
    let provider_row = self.option_row(
      Choice::Provider,
      "Each provider uses its own API key.",
      options,
      provider,
      cx,
    );
    let key = match self.model.read(cx).has_key(provider) {
      Some(true) => "Saved in Keychain.",
      Some(false) => "Add a key before starting voice.",
      None => "Checking Keychain...",
    };
    let id = provider.to_owned();
    let jump = ui::button("open-api-keys", "API keys")
      .on_click(cx.listener(move |view, _, window, cx| view.show(SettingsTarget::ApiKey(id.clone()), window, cx)));
    let options = self
      .voice
      .voices
      .iter()
      .map(|option| (option.id.clone().into(), option.name.clone().into()))
      .collect();
    let status = match &self.voice.sample {
      Sample::Failed(reason) => reason.as_str(),
      Sample::Playing => "Playing a sample.",
      Sample::Loading => "Loading a sample...",
      Sample::Idle if self.voice.list.is_some() => "Loading voices...",
      Sample::Idle => self
        .voice
        .error
        .as_deref()
        .unwrap_or("Choose a voice to hear a sample."),
    };
    let models = provider::info(provider).map_or(&[][..], |info| info.voice_models);
    let mut rows = vec![
      provider_row,
      ui::row("API key", Some(ui::help(key, cx)), jump),
      self.option_row(Choice::Voice, status, options, voice, cx),
    ];
    if !models.is_empty() {
      rows.push(self.option_row(
        Choice::VoiceModel,
        "Used for live voice.",
        backend_options(models, model),
        model,
        cx,
      ));
    }
    rows
  }

  pub(super) fn voice_page(&self, profile: &ProfileConfig, cx: &Context<Self>) -> Vec<Div> {
    let settings = profile.provider_settings();
    let provider = profile.provider.as_str();
    let info = provider::info(provider);
    let mut rows = self.common_rows(provider, &settings.voice, &settings.model, cx);
    let models = info.map_or(&[][..], |info| info.backend_models);
    if !models.is_empty() {
      rows.push(self.option_row(
        Choice::TextModel,
        "Handles answers and tool calls.",
        backend_options(models, &settings.backend_model),
        &settings.backend_model,
        cx,
      ));
    }
    let switch = |title, help, on, change: fn(&mut noberro_session::config::ProviderSettings, bool)| {
      let id = profile.id.clone();
      let provider = provider.to_owned();
      self.toggle(
        title,
        help,
        (on, true),
        move |config, on| {
          let profile = config.profile_mut(&id)?;
          if profile.provider != provider {
            return Err(EditError::Invalid("The provider changed. Choose again.".into()));
          }
          change(provider_block(profile), on);
          Ok(())
        },
        cx,
      )
    };
    if let Some(reasoning) = settings.reasoning {
      rows.push(switch(
        "Reasoning",
        reasoning_levels(provider, &settings.backend_model),
        reasoning,
        |settings, value| settings.reasoning = Some(value),
      ));
    }
    if let Some(options) = speed_options(provider, Some(settings.speed)) {
      rows.push(self.option_row(
        Choice::Speed,
        speed_note(provider),
        options,
        &settings.speed.hundredths().to_string(),
        cx,
      ));
    }
    rows.push(self.text_row(Field::Language, "A code like en or pt-BR. Blank detects it.", cx));
    if info.is_some_and(|p| p.web_search) {
      rows.push(switch(
        "Web search",
        "Let the provider search the web.",
        settings.web_search,
        |settings, on| settings.web_search = on,
      ));
    }
    if info.is_some_and(|p| p.x_search) {
      rows.push(switch(
        "X search",
        "Let the provider search posts on X.",
        settings.x_search,
        |settings, on| settings.x_search = on,
      ));
    }
    if let Some(info) = info.filter(|p| !p.vision_model.is_empty()) {
      rows.push(self.text_row(Field::Vision, format!("Default: {}", info.vision_model), cx));
    }
    vec![ui::group("", None, rows, cx)]
  }

  pub(super) fn model_page(&self, writer: &WriterConfig, cx: &Context<Self>) -> Vec<Div> {
    let resolved = writer.resolve();
    let mut rows = self.common_rows(&writer.provider, &resolved.voice, &resolved.voice_model, cx);
    let backends = provider::info(&writer.provider).map_or(&[][..], |info| info.backend_models);
    if backends.is_empty() {
      rows.push(self.text_row(Field::Model, format!("Current model: {}", resolved.text_model), cx));
    } else {
      let mut models = vec![("".into(), "Provider default".into())];
      models.extend(backend_options(backends, &resolved.text_model));
      rows.push(self.option_row(
        Choice::TextModel,
        "Used for dictation and delegated replies.",
        models,
        writer.model.as_deref().unwrap_or_default(),
        cx,
      ));
    }
    let efforts = provider::efforts(&writer.provider, &resolved.text_model);
    if !efforts.is_empty() {
      let choices = std::iter::once(("".into(), "Provider default".into()))
        .chain(efforts.iter().map(|&value| (value.into(), value.into())))
        .collect();
      rows.push(self.option_row(
        Choice::Effort,
        "How much reasoning the text model uses.",
        choices,
        resolved.effort.as_deref().unwrap_or_default(),
        cx,
      ));
    }
    if let Some(mut options) = speed_options(&writer.provider, writer.speed) {
      options.insert(0, ("".into(), "Provider default".into()));
      rows.push(
        self.option_row(
          Choice::Speed,
          "How fast this writer talks in Discuss.",
          options,
          &writer
            .speed
            .map_or_else(String::new, |speed| speed.hundredths().to_string()),
          cx,
        ),
      );
    }
    rows.push(self.text_row(
      Field::Language,
      "A code like en or pt-BR. Blank detects it. The draft follows the writer's instruction.",
      cx,
    ));
    vec![ui::group("", None, rows, cx)]
  }

  pub(super) fn start_tone_row(&self, cx: &Context<Self>) -> AnyElement {
    let tone = self.model.read(cx).config().audio.start_tone;
    let tones = StartTone::ALL
      .iter()
      .map(|tone| (tone_id(*tone).into(), tone_label(*tone).into()))
      .collect();
    let this = cx.weak_entity();
    self.setting(
      "Start tone",
      "Plays when you start voice.",
      ui::menu("start-tone", "Start tone", tones, tone_id(tone), move |id, _, cx| {
        if let Some(tone) = StartTone::ALL.into_iter().find(|tone| tone_id(*tone) == id.as_ref()) {
          let _ = this.update(cx, |view, cx| {
            if view
              .save(
                "Start tone",
                |config| {
                  config.audio.start_tone = tone;
                  Ok(())
                },
                cx,
              )
              .is_some()
            {
              view.play_tone(tone, cx);
            }
          });
        }
      }),
      cx,
    )
  }
}

fn speed_options(provider: &str, current: Option<Speed>) -> Option<Vec<(SharedString, SharedString)>> {
  if !provider::info(provider)?.speed {
    return None;
  }
  let custom = current.filter(|speed| !Speed::PRESETS.contains(speed));
  Some(
    Speed::PRESETS
      .into_iter()
      .chain(custom)
      .map(|speed| (speed.hundredths().to_string().into(), speed.label().into()))
      .collect(),
  )
}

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
pub(super) fn checked_language(provider: &str, typed: &str) -> Result<Option<String>, String> {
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
fn backend_options(models: &[&str], current: &str) -> Vec<(SharedString, SharedString)> {
  let mut options: Vec<(SharedString, SharedString)> =
    models.iter().map(|name| ((*name).into(), (*name).into())).collect();
  if !current.is_empty() && !models.contains(&current) {
    options.insert(0, (current.to_owned().into(), current.to_owned().into()));
  }
  options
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
  use super::*;

  #[test]
  fn writer_speed_follows_provider_support_without_losing_the_choice() {
    let mut config = Config::default();
    let id = config.add_writer(noberro_session::WriterTemplate::Blank).unwrap();
    let target = SettingsTarget::Writer {
      id: id.clone(),
      tab: super::super::WriterTab::Model,
    };
    let provider = config.writer(&id).unwrap().provider.clone();
    Choice::Speed.set(&mut config, &target, &provider, "125").unwrap();
    let speed = config.writer(&id).unwrap().speed;
    assert_eq!(speed, Some(Speed::new(1.25)));
    for info in PROVIDERS {
      assert_eq!(speed_options(info.id, speed).is_some(), info.speed);
    }
    Choice::Provider.set(&mut config, &target, &provider, "studio").unwrap();
    let writer = config.writer(&id).unwrap();
    assert!(speed_options(&writer.provider, writer.speed).is_none());
    assert_eq!(writer.speed, speed);
    Choice::Provider.set(&mut config, &target, "studio", &provider).unwrap();
    Choice::Speed.set(&mut config, &target, &provider, "").unwrap();
    assert_eq!(config.writer(&id).unwrap().speed, None);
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
