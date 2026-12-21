//! The Settings window: sections on the left, their settings on the right, as cards of rows. Every change applies
//! at once through [`AppModel::edit`], which saves the config file and applies it; API keys and header values go to
//! the keychain. Opening it brings the app to the front; closing it leaves the app running in the menu bar.

mod agents;
mod audio;
mod devices;
mod general;
mod instructions;
mod mcp;
mod projects;
mod shortcut;
pub mod ui;

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Theme, h_flex, v_flex};
use gpui_kit::{
  AnyWindowHandle, App, AppContext as _, Bounds, Context, Div, Entity, FontWeight, Global, InteractiveElement as _,
  IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
  TitlebarOptions, WeakEntity, Window, WindowBounds, WindowKind, WindowOptions, div, prelude::FluentBuilder as _, px,
  size,
};

use crate::app::AppModel;

pub use general::provider_block;

/// The window's size when it opens, and the smallest it gets.
const WIDTH: f32 = 860.0;
const HEIGHT: f32 = 640.0;
const MIN_WIDTH: f32 = 760.0;
const MIN_HEIGHT: f32 = 480.0;
/// The width of the sections sidebar.
const SECTIONS_WIDTH: f32 = 200.0;

/// A page of the window, in sidebar order: what a person sets up, first to last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
  Voice,
  Audio,
  Shortcuts,
  Agents,
  Projects,
  Servers,
  Instructions,
  Clients,
  Devices,
  App,
}

impl Section {
  const ALL: [Self; 10] = [
    Self::Voice,
    Self::Audio,
    Self::Shortcuts,
    Self::Agents,
    Self::Projects,
    Self::Servers,
    Self::Instructions,
    Self::Clients,
    Self::Devices,
    Self::App,
  ];

  const fn title(self) -> &'static str {
    match self {
      Self::Voice => "Voice",
      Self::Audio => "Audio",
      Self::Shortcuts => "Shortcuts",
      Self::Agents => "Agents",
      Self::Projects => "Projects",
      Self::Servers => "MCP servers",
      Self::Instructions => "Instructions",
      Self::Clients => "Other clients",
      Self::Devices => "Devices",
      Self::App => "App",
    }
  }

  /// Its icon, from the kit's bundled set.
  const fn icon(self) -> IconName {
    match self {
      Self::Voice => IconName::CircleUser,
      Self::Audio => IconName::Mic,
      Self::Shortcuts => IconName::SquareTerminal,
      Self::Agents => IconName::Bot,
      Self::Projects => IconName::FolderSearch,
      Self::Servers => IconName::Network,
      Self::Instructions => IconName::FileText,
      Self::Clients => IconName::Globe,
      Self::Devices => IconName::Cpu,
      Self::App => IconName::Settings,
    }
  }
}

/// Why the settings open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
  /// From the menu.
  Start,
  /// A session was asked for without an API key: the key field.
  ApiKey,
  /// A provider picked from the menu is not set up: the Voice page, where the provider and its key are.
  Voice,
}

/// The open Settings window, if any.
#[derive(Default)]
struct OpenWindow {
  window: Option<(AnyWindowHandle, WeakEntity<SettingsView>)>,
  opening: bool,
}

impl Global for OpenWindow {}

/// Opens the Settings window, or brings the open one forward, and the app with it.
pub fn open(model: Entity<AppModel>, focus: Focus, cx: &mut App) {
  cx.activate(true);
  // Deferred: the caller may be updating the model, which the window reads as it builds.
  cx.defer(move |cx| {
    let open = cx.default_global::<OpenWindow>();
    if open.opening {
      return;
    }
    if let Some((handle, view)) = open.window.clone() {
      let shown = handle.update(cx, |_, window, cx| {
        window.activate_window();
        if let Some(view) = view.upgrade() {
          view.update(cx, |view, cx| view.focus(focus, window, cx));
        }
      });
      if shown.is_ok() {
        return;
      }
    }
    cx.default_global::<OpenWindow>().opening = true;
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(WIDTH), px(HEIGHT)),
        cx,
      ))),
      titlebar: Some(TitlebarOptions {
        title: Some("Noberro Settings".into()),
        ..TitlebarOptions::default()
      }),
      focus: true,
      show: true,
      kind: WindowKind::Normal,
      is_resizable: true,
      is_minimizable: true,
      window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
      app_id: Some("git.felipefdl.noberro".to_owned()),
      ..WindowOptions::default()
    };
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
      cx.new(|cx| SettingsView::new(model, focus, window, cx))
    });
    cx.spawn(async move |cx| {
      let opened = opening.await;
      cx.update(|cx| {
        let open = cx.default_global::<OpenWindow>();
        open.opening = false;
        match opened {
          Ok((handle, view)) => open.window = Some((handle, view.downgrade())),
          Err(error) => tracing::warn!(%error, "could not open the settings window"),
        }
      });
    })
    .detach();
  });
}

/// The window's content.
pub struct SettingsView {
  model: Entity<AppModel>,
  section: Section,
  general: general::General,
  audio: audio::AudioPane,
  agents: agents::AgentsPane,
  projects: projects::ProjectsPane,
  mcp: mcp::McpPane,
  instructions: instructions::InstructionsPane,
  devices: devices::DevicesPane,
  _subscriptions: Vec<Subscription>,
}

impl SettingsView {
  fn new(model: Entity<AppModel>, focus: Focus, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let config = model.read(cx).config().clone();
    let general = general::General::new(&config, window, cx);
    let agents = agents::AgentsPane::new(&config, window, cx);
    let instructions = instructions::InstructionsPane::new(&config, window, cx);
    let devices = devices::DevicesPane::new(window, cx);
    // The kit starts in light mode: follow the system, now and when it changes.
    Theme::sync_system_appearance(Some(window), cx);
    let app_state = model.read(cx).state().clone();
    let mut subscriptions = vec![
      cx.observe_in(&model, window, |view, _, window, cx| view.model_changed(window, cx)),
      cx.observe(&app_state, |view, _, cx| {
        view.sync_audio(cx);
        view.sync_sample(cx);
      }),
      cx.observe_window_appearance(window, |_, window, cx| Theme::sync_system_appearance(Some(window), cx)),
    ];
    subscriptions.extend(general::subscribe(&general, window, cx));
    subscriptions.extend(agents::subscribe(&agents, window, cx));
    subscriptions.extend(instructions::subscribe(&instructions, window, cx));
    subscriptions.extend(devices::subscribe(&devices, window, cx));
    let mut view = Self {
      model,
      section: Section::Voice,
      general,
      audio: audio::AudioPane::new(cx),
      agents,
      projects: projects::ProjectsPane::new(dirs::home_dir()),
      mcp: mcp::McpPane::default(),
      instructions,
      devices,
      _subscriptions: subscriptions,
    };
    view.load_key(window, cx);
    view.load_token(cx);
    view.focus(focus, window, cx);
    // Closing does not blur the focused field: save what it holds. The keychain write runs on tokio, so it finishes
    // after the window is gone.
    let this = cx.weak_entity();
    window.on_window_should_close(cx, move |_, cx| {
      let _ = this.update(cx, |view, cx| {
        view.stop_sample(cx);
        view.commit_key(cx);
        view.commit_language(cx);
        view.commit_bind(cx);
        view.commit_hc(cx);
        view.commit_program(None, cx);
        view.commit_vision(cx);
        view.commit_instructions(cx);
        view.commit_host(None, cx);
      });
      true
    });
    view
  }

  /// Shows what `focus` asks for, and reads launch at login again, which can change in System Settings.
  fn focus(&mut self, focus: Focus, window: &mut Window, cx: &mut Context<Self>) {
    self.refresh_login(cx);
    match focus {
      Focus::Start => {}
      Focus::Voice => self.show(Section::Voice, window, cx),
      Focus::ApiKey => {
        self.show(Section::Voice, window, cx);
        self.general.key_input.update(cx, |input, cx| input.focus(window, cx));
      }
    }
  }

  /// The settings changed (here or in the file): follow them in the fields and the audio monitor.
  fn model_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let config = self.model.read(cx).config().clone();
    self.sync_general(&config, window, cx);
    self.sync_agents(&config, window, cx);
    self.sync_instructions(&config, window, cx);
    self.sync_audio(cx);
    cx.notify();
  }

  /// Shows `section`; the audio monitor runs only while its page shows, and the Agents page lists hc's programs
  /// each time it shows. Leaving the Agents page settles its custom program field as a blur would.
  fn show(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
    if self.section != section {
      if self.section == Section::Agents {
        self.commit_program(Some(window), cx);
      }
      self.section = section;
      self.sync_audio(cx);
      self.sync_devices(cx);
      if section == Section::Agents {
        self.load_programs(cx);
      }
      cx.notify();
    }
  }

  fn sidebar(&self, cx: &Context<Self>) -> Div {
    let mut sections = v_flex()
      .w(px(SECTIONS_WIDTH))
      .h_full()
      .flex_none()
      .p_3()
      .gap_0p5()
      .bg(cx.theme().sidebar)
      .border_r_1()
      .border_color(cx.theme().sidebar_border);
    for section in Section::ALL {
      let selected = section == self.section;
      let theme = cx.theme();
      sections = sections.child(
        h_flex()
          .id(section.title())
          .h(px(32.0))
          .px_2p5()
          .gap_2p5()
          .items_center()
          .rounded(px(8.0))
          .text_sm()
          .cursor_pointer()
          .text_color(if selected {
            theme.sidebar_accent_foreground
          } else {
            theme.sidebar_foreground
          })
          .when(selected, |item| item.bg(theme.sidebar_accent))
          .when(!selected, |item| {
            item.hover(|item| item.bg(theme.sidebar_accent.opacity(0.5)))
          })
          .on_click(cx.listener(move |view, _, window, cx| view.show(section, window, cx)))
          .child(Icon::new(section.icon()).size_4().text_color(if selected {
            theme.foreground
          } else {
            theme.muted_foreground
          }))
          .child(section.title()),
      );
    }
    sections
  }
}

impl Render for SettingsView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let this = cx.weak_entity();
    let body: Vec<Div> = match self.section {
      Section::Voice => self.voice_page(&this, cx),
      Section::Audio => self.audio_page(&this, cx),
      Section::Shortcuts => self.shortcuts_page(&this, cx),
      Section::Agents => self.agents_page(&this, cx),
      Section::Projects => self.projects_page(&this, cx),
      Section::Servers => self.mcp_page(&this, cx),
      Section::Instructions => self.instructions_page(&this, cx),
      Section::Clients => self.clients_page(&this, cx),
      Section::Devices => self.devices_page(&this, cx),
      Section::App => self.app_page(&this, cx),
    };
    // Each section keeps its own scroll position.
    let content = v_flex()
      .id(SharedString::from(format!("settings-content-{}", self.section.title())))
      .flex_1()
      .h_full()
      .min_w_0()
      .px_6()
      .pt_5()
      .pb_10()
      .gap_6()
      .child(
        div()
          .text_xl()
          .font_weight(FontWeight::SEMIBOLD)
          .child(self.section.title()),
      )
      .children(body)
      .overflow_y_scrollbar();
    h_flex()
      .size_full()
      .bg(cx.theme().background)
      .text_color(cx.theme().foreground)
      .child(self.sidebar(cx))
      .child(content)
  }
}
