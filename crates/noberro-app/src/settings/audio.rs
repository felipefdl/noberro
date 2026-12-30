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
use super::{AppPage, SettingsView};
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
  (Engine::Auto, "Auto", "Uses WebRTC by default."),
  (Engine::WebRtc, "WebRTC", "Process audio in Noberro."),
  #[cfg(target_os = "macos")]
  (
    Engine::SystemVoiceProcessing,
    "System",
    "Less echo reduction than WebRTC.",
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
    if !self.app_page_selected(AppPage::Audio) {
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

  pub(super) fn audio_page(&self, cx: &Context<Self>) -> Vec<Div> {
    vec![self.audio_devices(cx), self.voice_processing(cx)]
  }

  fn audio_devices(&self, cx: &Context<Self>) -> Div {
    let audio = &self.model.read(cx).config().audio;
    let this = &cx.weak_entity();
    ui::group(
      "Input and output",
      None,
      vec![
        self.access_row(this, cx),
        device_row(
          self,
          true,
          &self.audio.devices.inputs,
          self.audio.devices_error.as_deref(),
          cx,
        ),
        device_row(self, false, &self.audio.devices.outputs, None, cx),
        self.level_row(this, cx),
        self.start_tone_row(cx),
        self.toggle(
          "Keep the microphone ready",
          "Start faster. The microphone indicator stays on.",
          (audio.keep_ready, true),
          |config, on| {
            config.audio.keep_ready = on;
            Ok(())
          },
          cx,
        ),
      ],
      cx,
    )
  }

  fn voice_processing(&self, cx: &Context<Self>) -> Div {
    let io = &self.model.read(cx).config().audio.io;
    let choices = ENGINES
      .iter()
      .map(|&(engine, label, _)| (label, engine))
      .collect::<Vec<_>>();
    let help = ENGINES
      .iter()
      .find(|(engine, _, _)| *engine == io.engine)
      .map_or("", |(_, _, help)| *help);
    let change = cx.weak_entity();
    let engine = ui::segmented(
      "engine",
      &choices,
      io.engine,
      move |engine, cx| {
        let _ = change.update(cx, |view, cx| {
          view.save(
            "Engine",
            |config| {
              config.audio.io.engine = engine;
              Ok(())
            },
            cx,
          );
        });
      },
      cx,
    );
    let neural = io.noise_suppression && io.engine.resolve() == Engine::WebRtc;
    let processing = vec![
      self.setting("Engine", help, engine, cx),
      self.toggle(
        "Noise suppression",
        "Reduce steady background noise.",
        (io.noise_suppression, true),
        |config, on| {
          config.audio.io.noise_suppression = on;
          Ok(())
        },
        cx,
      ),
      self.toggle(
        "Remove typing and clicks",
        if neural {
          "Reduce sharp sounds like keystrokes."
        } else {
          "Needs noise suppression and WebRTC."
        },
        (io.neural_noise_suppression, neural),
        |config, on| {
          config.audio.io.neural_noise_suppression = on;
          Ok(())
        },
        cx,
      ),
      self.toggle(
        "Echo cancellation",
        "Keep speaker audio out of the microphone.",
        (io.echo_cancellation, true),
        |config, on| {
          config.audio.io.echo_cancellation = on;
          Ok(())
        },
        cx,
      ),
      self.toggle(
        "Automatic volume",
        "Keep your voice at a steady level.",
        (io.auto_gain, true),
        |config, on| {
          config.audio.io.auto_gain = on;
          Ok(())
        },
        cx,
      ),
    ];
    ui::group("Voice processing", None, processing, cx)
  }

  fn access_row(&self, this: &WeakEntity<Self>, cx: &App) -> AnyElement {
    let prompting = self.audio.allow_prompt && self.audio.monitor.is_some();
    let (text, tone, action): (&str, Tone, Option<Button>) = match self.audio.permission {
      None => ("Checking access", Tone::Muted, None),
      Some(MicrophonePermission::Granted | MicrophonePermission::NotRequired) => ("Allowed.", Tone::Good, None),
      Some(MicrophonePermission::Undetermined) => (
        "Allow access to check your input level and test audio.",
        Tone::Muted,
        Some(ui::button("allow-microphone", "Allow").disabled(prompting).on_click({
          let this = this.clone();
          move |_, _, cx| {
            let _ = this.update(cx, Self::allow_microphone);
          }
        })),
      ),
      Some(MicrophonePermission::Denied) => (
        "Enable Noberro in Privacy & Security > Microphone.",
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
      _ if self.audio.session_active => ("In use by voice.".into(), Tone::Muted),
      (Some(error), _) => (format!("Could not open audio: {error}").into(), Tone::Bad),
      (None, Test::Recording) => ("Speak for two seconds.".into(), Tone::Muted),
      (None, Test::Playing) => ("Playing your recording.".into(), Tone::Muted),
      (None, Test::Done) => ("Playback complete.".into(), Tone::Good),
      (None, Test::Idle) if self.audio.monitor.is_some() && !open => ("Opening the microphone".into(), Tone::Muted),
      (None, Test::Idle) if open => ("Record and play back two seconds.".into(), Tone::Muted),
      (None, Test::Idle) => ("Needs microphone access.".into(), Tone::Muted),
    };
    let testing = matches!(self.audio.test, Test::Recording | Test::Playing);
    let test_button = ui::button("audio-test", "Test")
      .w(px(80.0)) // Keep the meter still when the spinner appears beside the label.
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

fn device_row(
  view: &SettingsView,
  input: bool,
  listed: &[DeviceInfo],
  error: Option<&str>,
  cx: &Context<SettingsView>,
) -> AnyElement {
  let io = &view.model.read(cx).config().audio.io;
  let chosen = if input {
    io.input_device.as_deref()
  } else {
    io.output_device.as_deref()
  };
  let connected = chosen.and_then(|name| {
    listed
      .iter()
      .find(|device| device.id == name || device.name.eq_ignore_ascii_case(name.trim()))
  });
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
  if let Some(chosen) = chosen
    && connected.is_none()
  {
    options.push((chosen.to_owned().into(), format!("{chosen} (not connected)").into()));
  }
  let title = if input { "Microphone" } else { "Speakers" };
  let detail = match error {
    Some(error) => ui::status(format!("Could not list devices: {error}"), Tone::Bad, cx),
    None if connected.is_some() => ui::status("Use this device when connected.", Tone::Muted, cx),
    None if chosen.is_some() => ui::status("Not connected.", Tone::Bad, cx),
    None => ui::status("Follow the system default.", Tone::Muted, cx),
  };
  let this = cx.weak_entity();
  let menu = ui::menu(
    if input { "input-device" } else { "output-device" },
    title,
    options,
    connected.map_or_else(|| chosen.unwrap_or_default(), |device| device.name.as_str()),
    move |name, _, cx| {
      let _ = this.update(cx, |view, cx| {
        view.save(
          title,
          |config| {
            let device = (!name.is_empty()).then(|| name.to_string());
            if input {
              config.audio.io.input_device = device;
            } else {
              config.audio.io.output_device = device;
            }
            Ok(())
          },
          cx,
        );
      });
    },
  );
  ui::row_with_error(title, Some(detail), menu, view.problem(title, cx))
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
