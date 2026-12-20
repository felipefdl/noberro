//! The Audio page: microphone access, the devices, a live input level, a test that records two
//! seconds and plays them back, keeping the microphone ready, and the voice processing.
//!
//! While the page is showing and no session holds the microphone, a monitor runs the audio engine with the settings
//! as they are, on tokio (opening audio blocks), and the page follows device changes by listing them again every two
//! seconds.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Disableable as _};
use gpui_kit::{
  AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _, Render, SharedString,
  Styled as _, Task, WeakEntity, Window, div, px, relative,
};
use noberro_audio::{
  AudioConfig, AudioIo, DeviceInfo, Devices, Engine, MicrophonePermission, SAMPLE_RATE, devices, microphone_permission,
};
use tokio::sync::{mpsc, oneshot};

use super::ui::{self, Tone};
use super::{Section, SettingsView};
use crate::app::AppModel;
use crate::controller::Controller;

/// How often the page lists the devices and reads microphone access again.
const DEVICE_POLL: Duration = Duration::from_secs(2);
/// How often the level meter redraws.
const METER_FRAME: Duration = Duration::from_millis(33);
/// How long the test records, and then plays.
const TEST_LENGTH: Duration = Duration::from_secs(2);
/// The Privacy & Security pane for the microphone.
const MICROPHONE_PRIVACY_URL: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// The engines the page offers, with what each one is.
const ENGINES: &[(Engine, &str, &str)] = &[
  (Engine::Auto, "Auto", "Recommended. Uses WebRTC."),
  (
    Engine::WebRtc,
    "WebRTC",
    "Echo cancellation, volume, and noise suppression done in the app.",
  ),
  #[cfg(target_os = "macos")]
  (
    Engine::SystemVoiceProcessing,
    "System",
    "The system's voice processing, as calls use it. Cancels less echo than WebRTC.",
  ),
];

/// Where the audio test is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Test {
  Idle,
  Recording,
  Playing,
  Done,
}

/// The page's own state.
pub struct AudioPane {
  devices: Devices,
  devices_error: Option<String>,
  permission: Option<MicrophonePermission>,
  /// The person asked to be prompted for microphone access.
  allow_prompt: bool,
  /// A session holds the microphone.
  session_active: bool,
  monitor: Option<Monitor>,
  /// The monitor's audio is open.
  opened: bool,
  /// The settings the monitor was opened with, kept after a failure so it is not retried until they change.
  monitor_config: Option<AudioConfig>,
  monitor_error: Option<String>,
  meter: Entity<Meter>,
  test: Test,
  poll: Option<Task<()>>,
  open_task: Option<Task<()>>,
  test_task: Option<Task<()>>,
}

impl AudioPane {
  pub fn new(cx: &mut Context<SettingsView>) -> Self {
    Self {
      devices: Devices::default(),
      devices_error: None,
      permission: None,
      allow_prompt: false,
      session_active: false,
      monitor: None,
      opened: false,
      monitor_config: None,
      monitor_error: None,
      meter: cx.new(|_| Meter::default()),
      test: Test::Idle,
      poll: None,
      open_task: None,
      test_task: None,
    }
  }
}

impl SettingsView {
  /// Runs the monitor and the device poll while the Audio page shows, and stops them otherwise.
  pub(super) fn sync_audio(&mut self, cx: &mut Context<Self>) {
    if self.section != Section::Audio {
      self.audio.poll = None;
      self.close_monitor(cx);
      return;
    }
    if self.audio.poll.is_none() {
      self.start_device_poll(cx);
    }
    let model = self.model.read(cx);
    let busy = model.state().read(cx).phase.is_active();
    let config = model.config().audio.io.clone();
    if busy != self.audio.session_active {
      self.audio.session_active = busy;
      cx.notify();
    }
    let permitted = match self.audio.permission {
      Some(MicrophonePermission::Granted | MicrophonePermission::NotRequired) => true,
      Some(MicrophonePermission::Undetermined) => self.audio.allow_prompt,
      _ => false,
    };
    if busy || !permitted {
      self.close_monitor(cx);
      return;
    }
    if self.audio.monitor_config.as_ref() != Some(&config) {
      self.open_monitor(config, cx);
    }
  }

  fn start_device_poll(&mut self, cx: &Context<Self>) {
    let controller = self.model.read(cx).controller().clone();
    self.audio.poll = Some(cx.spawn(async move |this, cx| {
      loop {
        let read = controller.spawn_blocking(|| (devices(), microphone_permission()));
        let Ok((listed, permission)) = read.await else {
          return;
        };
        let updated = this.update(cx, |view, cx| {
          let audio = &mut view.audio;
          let mut changed = audio.permission != Some(permission);
          audio.permission = Some(permission);
          match listed {
            Ok(listed) if listed != audio.devices => {
              audio.devices = listed;
              audio.devices_error = None;
              // A device came or went: a monitor that failed to open may work now.
              if audio.monitor.is_none() {
                audio.monitor_config = None;
              }
              changed = true;
            }
            Ok(_) => {}
            Err(error) => {
              changed |= audio.devices_error.as_deref() != Some(&error.to_string());
              audio.devices_error = Some(error.to_string());
            }
          }
          if changed {
            view.sync_audio(cx);
            cx.notify();
          }
        });
        if updated.is_err() {
          return;
        }
        cx.background_executor().timer(DEVICE_POLL).await;
      }
    }));
  }

  fn open_monitor(&mut self, config: AudioConfig, cx: &mut Context<Self>) {
    self.close_monitor(cx);
    self.audio.monitor_config = Some(config.clone());
    let (monitor, opened) = Monitor::start(self.model.read(cx).controller(), config);
    let level = monitor.level.clone();
    self.audio.monitor = Some(monitor);
    self.audio.open_task = Some(cx.spawn(async move |this, cx| {
      let opened = opened
        .await
        .unwrap_or_else(|_| Err("the audio engine stopped while opening".to_owned()));
      let _ = this.update(cx, |view, cx| {
        match opened {
          Ok(()) => {
            view.audio.opened = true;
            view.audio.meter.update(cx, |meter, cx| meter.show(Some(level), cx));
          }
          Err(error) => {
            view.audio.monitor = None;
            view.audio.monitor_error = Some(error);
          }
        }
        cx.notify();
      });
    }));
    cx.notify();
  }

  fn close_monitor(&mut self, cx: &mut Context<Self>) {
    self.audio.open_task = None;
    self.audio.opened = false;
    self.audio.test_task = None;
    self.audio.test = Test::Idle;
    self.audio.monitor_error = None;
    if self.audio.monitor.take().is_some() || self.audio.monitor_config.take().is_some() {
      self.audio.meter.update(cx, |meter, cx| meter.show(None, cx));
      cx.notify();
    }
  }

  fn run_test(&mut self, cx: &mut Context<Self>) {
    let Some(monitor) = &self.audio.monitor else {
      return;
    };
    let (done_tx, done) = oneshot::channel();
    if monitor.commands.send(Command::Test(done_tx)).is_err() {
      return;
    }
    self.audio.test = Test::Recording;
    self.audio.test_task = Some(cx.spawn(async move |this, cx| {
      let recorded = done.await.is_ok();
      let _ = this.update(cx, |view, cx| {
        view.audio.test = if recorded { Test::Playing } else { Test::Idle };
        cx.notify();
      });
      if !recorded {
        return;
      }
      cx.background_executor().timer(TEST_LENGTH).await;
      let _ = this.update(cx, |view, cx| {
        view.audio.test = Test::Done;
        cx.notify();
      });
    }));
    cx.notify();
  }

  fn allow_microphone(&mut self, cx: &mut Context<Self>) {
    self.audio.allow_prompt = true;
    self.sync_audio(cx);
  }

  pub(super) fn audio_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let model = &self.model;
    let audio = &model.read(cx).config().audio;
    let devices = ui::group(
      "Devices",
      None,
      vec![
        self.access_row(this, cx),
        device_row(
          model,
          true,
          &self.audio.devices.inputs,
          self.audio.devices_error.as_deref(),
          cx,
        ),
        self.level_row(this, cx),
        device_row(model, false, &self.audio.devices.outputs, None, cx),
        ui::row(
          "Keep the microphone ready",
          Some(ui::help(
            "Talk starts instantly. The microphone indicator stays on while Noberro runs.",
            cx,
          )),
          ui::switch("keep-ready", "Keep the microphone ready", audio.keep_ready, true, {
            let model = model.clone();
            move |on, cx| model.update(cx, |model, cx| model.edit(|config| config.audio.keep_ready = on, cx))
          }),
        ),
      ],
      cx,
    );
    vec![devices, processing_group(model, &audio.io, cx)]
  }

  fn access_row(&self, this: &WeakEntity<Self>, cx: &App) -> AnyElement {
    let prompting = self.audio.allow_prompt && self.audio.monitor.is_some();
    let (text, tone, action): (&str, Tone, Option<Button>) = match self.audio.permission {
      None => ("Checking access", Tone::Muted, None),
      Some(MicrophonePermission::Granted | MicrophonePermission::NotRequired) => ("Allowed.", Tone::Good, None),
      Some(MicrophonePermission::Undetermined) => (
        "Not asked yet. Allow it to hear the level and run the test.",
        Tone::Muted,
        Some(ui::button("allow-microphone", "Allow").disabled(prompting).on_click({
          let this = this.clone();
          move |_, _, cx| {
            let _ = this.update(cx, Self::allow_microphone);
          }
        })),
      ),
      Some(MicrophonePermission::Denied) => (
        "Not allowed. Turn on Noberro in Privacy and Security, Microphone.",
        Tone::Bad,
        Some(ui::button("open-privacy", "Open Settings").on_click(|_, _, cx| cx.open_url(MICROPHONE_PRIVACY_URL))),
      ),
      Some(MicrophonePermission::Restricted) => ("Blocked by a profile or parental controls.", Tone::Bad, None),
    };
    ui::row(
      "Microphone access",
      Some(ui::status(text, tone, cx)),
      div().children(action),
    )
  }

  fn level_row(&self, this: &WeakEntity<Self>, cx: &App) -> AnyElement {
    let open = self.audio.opened;
    let (text, tone): (SharedString, Tone) = match (&self.audio.monitor_error, self.audio.test) {
      _ if self.audio.session_active => ("In use by a conversation.".into(), Tone::Muted),
      (Some(error), _) => (format!("Could not open audio: {error}").into(), Tone::Bad),
      (None, Test::Recording) => ("Recording two seconds. Say something.".into(), Tone::Muted),
      (None, Test::Playing) => ("Playing it back on the output.".into(), Tone::Muted),
      (None, Test::Done) => ("Played back. Did it sound right?".into(), Tone::Good),
      (None, Test::Idle) if self.audio.monitor.is_some() && !open => ("Opening the microphone".into(), Tone::Muted),
      (None, Test::Idle) if open => ("Test plays back two seconds.".into(), Tone::Muted),
      (None, Test::Idle) => ("Needs microphone access.".into(), Tone::Muted),
    };
    let testing = matches!(self.audio.test, Test::Recording | Test::Playing);
    let test_button = ui::button("audio-test", "Test")
      .loading(testing)
      .disabled(!open || testing)
      .on_click({
        let this = this.clone();
        move |_, _, cx| {
          let _ = this.update(cx, Self::run_test);
        }
      });
    ui::row(
      "Input level",
      Some(ui::status(text, tone, cx)),
      div()
        .w(px(ui::MENU_WIDTH))
        .flex()
        .gap_3()
        .items_center()
        .child(div().flex_1().child(self.audio.meter.clone()))
        .child(test_button),
    )
  }
}

/// The engine and the processing switches.
fn processing_group(model: &Entity<AppModel>, io: &AudioConfig, cx: &App) -> Div {
  let engine_help = ENGINES
    .iter()
    .find(|(engine, _, _)| *engine == io.engine)
    .map_or("", |(_, _, help)| help);
  let neural_applies = io.noise_suppression && io.engine.resolve() == Engine::WebRtc;
  ui::group(
    "Voice processing",
    Some("The defaults suit most rooms. Change them if the test sounds wrong.".into()),
    vec![
      ui::row(
        "Engine",
        Some(ui::help(engine_help, cx)),
        ui::segmented(
          "engine",
          &ENGINES
            .iter()
            .map(|&(engine, label, _)| (label, engine))
            .collect::<Vec<_>>(),
          io.engine,
          {
            let model = model.clone();
            move |engine, cx| model.update(cx, |model, cx| model.edit(|config| config.audio.io.engine = engine, cx))
          },
          cx,
        ),
      ),
      audio_switch(
        model,
        "noise",
        "Noise suppression",
        "Takes steady background noise out of your voice.",
        io.noise_suppression,
        true,
        |io| &mut io.noise_suppression,
        cx,
      ),
      audio_switch(
        model,
        "neural",
        "Remove typing and clicks",
        if neural_applies {
          "Also removes sharp sounds like keys. Adds about 4 ms."
        } else {
          "Needs noise suppression and the WebRTC engine."
        },
        io.neural_noise_suppression,
        neural_applies,
        |io| &mut io.neural_noise_suppression,
        cx,
      ),
      audio_switch(
        model,
        "echo",
        "Echo cancellation",
        "Keeps the assistant's voice from the speakers out of the microphone.",
        io.echo_cancellation,
        true,
        |io| &mut io.echo_cancellation,
        cx,
      ),
      audio_switch(
        model,
        "gain",
        "Automatic volume",
        "Keeps your voice at a steady level.",
        io.auto_gain,
        true,
        |io| &mut io.auto_gain,
        cx,
      ),
    ],
    cx,
  )
}

/// A switch row over one audio processing setting.
#[expect(clippy::too_many_arguments, reason = "one row's id, texts, state, and field")]
fn audio_switch(
  model: &Entity<AppModel>,
  id: &'static str,
  title: &'static str,
  detail: &'static str,
  on: bool,
  enabled: bool,
  field: fn(&mut AudioConfig) -> &mut bool,
  cx: &App,
) -> AnyElement {
  let model = model.clone();
  ui::row(
    title,
    Some(ui::help(detail, cx)),
    ui::switch(id, title, on, enabled, move |on, cx| {
      model.update(cx, |model, cx| {
        model.edit(|config| *field(&mut config.audio.io) = on, cx);
      });
    }),
  )
}

/// The input or output picker: the system default, every connected device, and a configured one that is not
/// connected.
fn device_row(
  model: &Entity<AppModel>,
  input: bool,
  listed: &[DeviceInfo],
  error: Option<&str>,
  cx: &App,
) -> AnyElement {
  let chosen = {
    let io = &model.read(cx).config().audio.io;
    if input {
      io.input_device.clone()
    } else {
      io.output_device.clone()
    }
  };
  let default_name = listed
    .iter()
    .find(|device| device.is_default)
    .map(|device| device.name.as_str());
  let mut options: Vec<(SharedString, SharedString)> = vec![(
    SharedString::default(),
    default_name.map_or_else(
      || "System default".into(),
      |name| format!("System default ({name})").into(),
    ),
  )];
  options.extend(
    listed
      .iter()
      .map(|device| (device.name.clone().into(), device.name.clone().into())),
  );
  if let Some(chosen) = &chosen
    && !listed
      .iter()
      .any(|device| &device.name == chosen || &device.id == chosen)
  {
    options.push((chosen.clone().into(), format!("{chosen} (not connected)").into()));
  }
  let (title, description) = if input {
    ("Microphone", "Follows the system default unless you pick one.")
  } else {
    (
      "Speakers",
      "Where the assistant speaks. Follows the system default unless you pick one.",
    )
  };
  let detail = error.map_or_else(
    || ui::help(description, cx),
    |error| ui::status(format!("Could not list devices: {error}"), Tone::Bad, cx),
  );
  let model = model.clone();
  ui::row(
    title,
    Some(detail),
    ui::menu(
      if input { "input-device" } else { "output-device" },
      title,
      options,
      chosen.as_deref().unwrap_or_default(),
      move |name, _, cx| {
        let device = (!name.is_empty()).then(|| name.to_string());
        model.update(cx, |model, cx| {
          model.edit(
            |config| {
              if input {
                config.audio.io.input_device = device;
              } else {
                config.audio.io.output_device = device;
              }
            },
            cx,
          );
        });
      },
    ),
  )
}

/// The live input level: a bar that redraws itself while a monitor runs, apart from the rest of the window.
#[derive(Default)]
pub struct Meter {
  level: Option<Arc<AtomicU32>>,
  frames: Option<Task<()>>,
}

impl Meter {
  fn show(&mut self, level: Option<Arc<AtomicU32>>, cx: &mut Context<Self>) {
    self.frames = level.is_some().then(|| {
      cx.spawn(async move |this, cx| {
        loop {
          cx.background_executor().timer(METER_FRAME).await;
          if this.update(cx, |_, cx| cx.notify()).is_err() {
            return;
          }
        }
      })
    });
    self.level = level;
    cx.notify();
  }
}

impl Render for Meter {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let level = self.level.as_ref().map_or(0.0, |level| {
      f32::from_bits(level.load(Ordering::Relaxed)).clamp(0.0, 1.0)
    });
    div()
      .w_full()
      .h(px(8.0))
      .rounded_full()
      .bg(cx.theme().secondary)
      .border_1()
      .border_color(cx.theme().border)
      .overflow_hidden()
      .child(div().h_full().w(relative(level)).rounded_full().bg(cx.theme().success))
  }
}

/// A request to the monitor.
enum Command {
  /// Record [`TEST_LENGTH`], play it back, and answer once playback starts.
  Test(oneshot::Sender<()>),
}

/// Running audio for the page: the input level, and the test. Dropping it stops the audio on tokio.
struct Monitor {
  level: Arc<AtomicU32>,
  commands: mpsc::UnboundedSender<Command>,
}

impl Monitor {
  /// Opens audio with `config` on tokio. The receiver answers once it opened or failed.
  fn start(controller: &Controller, config: AudioConfig) -> (Self, oneshot::Receiver<Result<(), String>>) {
    let level = Arc::new(AtomicU32::new(0));
    let (commands, receiver) = mpsc::unbounded_channel();
    let (ready, opened) = oneshot::channel();
    let runner = controller.clone();
    controller.spawn(run(runner, config, level.clone(), receiver, ready));
    (Self { level, commands }, opened)
  }
}

/// The monitor's task: publishes the input level, records and plays a test on request, and stops when the
/// [`Monitor`] is dropped.
async fn run(
  controller: Controller,
  config: AudioConfig,
  level: Arc<AtomicU32>,
  mut commands: mpsc::UnboundedReceiver<Command>,
  ready: oneshot::Sender<Result<(), String>>,
) {
  let opened = controller.spawn_blocking(move || AudioIo::start(config)).await;
  let (io, mut mic) = match opened {
    Ok(Ok(opened)) => opened,
    Ok(Err(error)) => {
      let _ = ready.send(Err(error.to_string()));
      return;
    }
    Err(error) => {
      let _ = ready.send(Err(error.to_string()));
      return;
    }
  };
  if ready.send(Ok(())).is_err() {
    let _ = controller.spawn_blocking(move || drop(io)).await;
    return;
  }
  let test_samples = usize::try_from(u64::from(SAMPLE_RATE) * TEST_LENGTH.as_secs()).unwrap_or(usize::MAX);
  let mut ticks = tokio::time::interval(METER_FRAME);
  let mut recording: Option<(Vec<i16>, oneshot::Sender<()>)> = None;
  loop {
    tokio::select! {
      _ = ticks.tick() => level.store(io.levels().input_ungated.to_bits(), Ordering::Relaxed),
      command = commands.recv() => match command {
        Some(Command::Test(done)) => recording = Some((Vec::with_capacity(test_samples), done)),
        None => break,
      },
      chunk = mic.recv() => {
        let Some(chunk) = chunk else { break };
        let full = recording.as_mut().is_some_and(|(samples, _)| {
          samples.extend_from_slice(&chunk);
          samples.len() >= test_samples
        });
        if full && let Some((samples, done)) = recording.take() {
          io.play(samples);
          let _ = done.send(());
        }
      }
    }
  }
  // Closing audio joins its threads: keep that off the async workers.
  let _ = controller.spawn_blocking(move || drop(io)).await;
}
