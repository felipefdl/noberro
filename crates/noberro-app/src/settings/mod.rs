//! The Settings window: sections on the left, their settings on the right, as cards of rows. Every change applies
//! at once through [`AppModel::edit`], which saves the config file and applies it; API keys and header values go to
//! the keychain. Opening it brings the app to the front; closing it leaves the app running in the menu bar.

mod about;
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
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::sidebar::{Sidebar, SidebarGroup, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, TitleBar, h_flex, v_flex};
use gpui_kit::{
  App, Context, Div, Entity, FontWeight, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, px,
};

use crate::app::AppModel;

pub use general::provider_block;

const TITLE: &str = "Noberro Settings";
/// The window's size when it opens, and the smallest it gets.
const WIDTH: f32 = 1000.0;
const HEIGHT: f32 = 740.0;
const MIN_WIDTH: f32 = 820.0;
const MIN_HEIGHT: f32 = 580.0;
/// The width of the sections sidebar.
const SECTIONS_WIDTH: f32 = 212.0;
/// Keep labels and controls close enough to scan, even in a maximized window.
const PAGE_WIDTH: f32 = 820.0;

/// A page of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
  Voice,
  Audio,
  Shortcuts,
  Agents,
  Projects,
  Connectors,
  Instructions,
  ExternalApps,
  Devices,
  App,
  About,
}

impl Section {
  const GROUPS: &[(&str, &[Self])] = &[
    ("General", &[Self::Voice, Self::Audio, Self::Shortcuts, Self::App]),
    ("Workspace", &[Self::Agents, Self::Projects, Self::Instructions]),
    ("Connections", &[Self::Devices, Self::Connectors, Self::ExternalApps]),
    ("Noberro", &[Self::About]),
  ];

  const fn title(self) -> &'static str {
    match self {
      Self::Voice => "Voice",
      Self::Audio => "Audio",
      Self::Shortcuts => "Shortcuts",
      Self::Agents => "Agents",
      Self::Projects => "Projects",
      Self::Connectors => "Connectors",
      Self::Instructions => "Instructions",
      Self::ExternalApps => "External apps",
      Self::Devices => "Devices",
      Self::App => "App",
      Self::About => "About",
    }
  }

  /// Its icon, from the kit's bundled set.
  const fn icon(self) -> IconName {
    match self {
      Self::Voice => IconName::CircleUser,
      Self::Audio => IconName::Mic,
      Self::Shortcuts => IconName::SquareTerminal,
      Self::Agents => IconName::Bot,
      Self::Projects => IconName::FolderOpen,
      Self::Connectors => IconName::Network,
      Self::Instructions => IconName::FileText,
      Self::ExternalApps => IconName::Globe,
      Self::Devices => IconName::Cpu,
      Self::App => IconName::Settings,
      Self::About => IconName::Info,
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

/// Opens the Settings window, or brings the open one forward, and the app with it.
pub fn open(model: Entity<AppModel>, focus: Focus, cx: &mut App) {
  crate::window::open(
    TITLE,
    (WIDTH, HEIGHT),
    (MIN_WIDTH, MIN_HEIGHT),
    cx,
    move |window, cx| SettingsView::new(model, focus, window, cx),
    move |view, window, cx| view.focus(focus, window, cx),
  );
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
    crate::window::sync_appearance(window, cx);
    let app_state = model.read(cx).state().clone();
    let mut subscriptions = vec![
      cx.observe_in(&model, window, |view, _, window, cx| view.model_changed(window, cx)),
      cx.observe(&app_state, |view, _, cx| {
        view.sync_audio(cx);
        view.sync_sample(cx);
      }),
      cx.observe_window_appearance(window, |_, window, cx| crate::window::sync_appearance(window, cx)),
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
    // after the window is gone. Instructions that could not be saved keep the window open.
    let this = cx.weak_entity();
    window.on_window_should_close(cx, move |window, cx| {
      this
        .update(cx, |view, cx| {
          view.stop_sample(cx);
          view.commit_key(cx);
          view.commit_language(window, cx);
          view.commit_bind(cx);
          view.commit_hc(cx);
          view.commit_program(None, cx);
          view.commit_vision(cx);
          view.commit_instructions(cx);
          view.commit_host(None, cx);
          view.may_close(window, cx)
        })
        .unwrap_or(true)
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
    self.sync_instructions(window, cx);
    self.sync_pairing(cx);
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

  fn sidebar(&self, cx: &Context<Self>) -> Sidebar<SidebarGroup<SidebarMenu>> {
    let item = |section: Section| {
      let selected = section == self.section;
      let color = if selected {
        crate::window::accent(cx)
      } else {
        cx.theme().muted_foreground
      };
      SidebarMenuItem::new(section.title())
        .id(section.title())
        .min_h(px(36.0))
        .gap_x_3()
        .icon(Icon::new(section.icon()).size(px(18.0)).text_color(color))
        .active(selected)
        .on_click(cx.listener(move |view, _, window, cx| view.show(section, window, cx)))
    };
    Sidebar::new("settings-sections")
      .collapsible(false)
      .w(px(SECTIONS_WIDTH))
      .children(Section::GROUPS.iter().map(|&(title, sections)| {
        SidebarGroup::new(title).child(
          SidebarMenu::new()
            .gap(px(6.0))
            .pb_2()
            .children(sections.iter().copied().map(item)),
        )
      }))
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
      Section::Connectors => self.mcp_page(&this, cx),
      Section::Instructions => self.instructions_page(&this, cx),
      Section::ExternalApps => self.external_apps_page(&this, cx),
      Section::Devices => self.devices_page(&this, cx),
      Section::App => self.app_page(&this, cx),
      Section::About => self.about_page(cx),
    };
    let footer = if self.section == Section::Connectors {
      self.server_actions(&this, cx)
    } else {
      None
    };
    let title = Label::new(self.section.title())
      .text_2xl()
      .font_weight(FontWeight::SEMIBOLD);
    let mut page = v_flex()
      .w_full()
      .max_w(px(PAGE_WIDTH))
      .flex_grow(1.0)
      .min_h_0()
      .px_8()
      .pb_7()
      .gap_7();
    let note = match self.section {
      Section::Connectors => Some(
        "Turn on only the tools you need. Too many tools can make it harder for the voice assistant to choose \
         the right one.",
      ),
      Section::ExternalApps => Some("Let other apps work with Noberro through MCP."),
      _ => None,
    };
    let header = if let Some(note) = note {
      Some(
        v_flex().flex_none().items_center().child(
          v_flex()
            .w_full()
            .max_w(px(PAGE_WIDTH))
            .px_8()
            .pt_7()
            .pb_5()
            .gap_2()
            .child(title)
            .child(ui::help(note, cx)),
        ),
      )
    } else {
      page = page.pt_7().child(title);
      None
    };
    let content = v_flex().flex_1().min_h_0().items_center().child(page.children(body));
    // The instructions editor scrolls its own text. Other pages and the server editor scroll independently.
    let content = if self.section == Section::Instructions {
      content.into_any_element()
    } else {
      let scroll_id = if footer.is_some() {
        "server-editor"
      } else {
        self.section.title()
      };
      content.overflow_y_scrollbar().id(scroll_id).into_any_element()
    };
    let detail = v_flex()
      .flex_1()
      .min_w_0()
      .h_full()
      .children(header)
      .child(content)
      .children(footer.map(|actions| {
        v_flex()
          .flex_none()
          .items_center()
          .border_t_1()
          .border_color(cx.theme().border)
          .child(actions.w_full().max_w(px(PAGE_WIDTH)).px_8().py_4())
      }));
    v_flex()
      .size_full()
      .bg(cx.theme().background)
      .text_color(cx.theme().foreground)
      .child(TitleBar::new().child(Label::new(TITLE).text_sm().font_weight(FontWeight::SEMIBOLD)))
      .child(h_flex().flex_1().min_h_0().child(self.sidebar(cx)).child(detail))
  }
}
