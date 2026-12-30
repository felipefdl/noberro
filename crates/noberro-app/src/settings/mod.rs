//! Settings has one scrollable sidebar and a fixed editor header. Selection is independent of activation.

mod about;
mod agents;
mod audio;
mod buttons;
mod devices;
mod fields;
mod general;
mod instructions;
mod keys;
mod mcp;
mod navigation;
mod profiles;
mod projects;
mod shortcut;
pub mod ui;
mod voice;

use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, TitleBar, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
  App, Context, Div, Entity, FontWeight, Global, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
  Subscription, WeakEntity, Window, px, rems,
};

use crate::app::AppModel;
use crate::app::preferences::{AppPage, ProfileTab, SettingsTarget, WriterTab};

pub use navigation::last_target;

const TITLE: &str = "Noberro Settings";
const WIDTH: f32 = 1000.0;
const HEIGHT: f32 = 740.0;
const MIN_WIDTH: f32 = 820.0;
const MIN_HEIGHT: f32 = 580.0;
const SECTIONS_WIDTH: f32 = 212.0;
const PAGE_WIDTH: f32 = 820.0;

pub fn open(model: Entity<AppModel>, target: SettingsTarget, cx: &mut App) {
  let initial = target.clone();
  crate::window::open(
    TITLE,
    (WIDTH, HEIGHT),
    (MIN_WIDTH, MIN_HEIGHT),
    cx,
    move |window, cx| SettingsView::new(model, initial, window, cx),
    move |view, window, cx| {
      view.refresh_login(cx);
      view.show(target, window, cx);
    },
  );
}

struct OpenSettings(WeakEntity<SettingsView>);
impl Global for OpenSettings {}

/// Called outside the model update, before shutting down the controller or starting an update.
pub fn commit_before_quit(cx: &mut App) -> bool {
  let Some(open) = cx.try_global::<OpenSettings>().and_then(|open| open.0.upgrade()) else {
    return true;
  };
  open.update(cx, |view, cx| view.commit_current(None, cx))
}

fn editor_sheet(sheet: gpui_kit::component::sheet::Sheet) -> gpui_kit::component::sheet::Sheet {
  sheet.size(px(620.0)).overlay_closable(false).resizable(false)
}

/// Kit measures sheet children as scroll content (auto height). Its footer slot is a sibling
/// of that viewport. Extend the bar through the slot's `px_4` / `py_3` insets, keeping the actions inset.
fn sheet_footer(actions: Div, cx: &App) -> Div {
  h_flex()
    .flex_none()
    .h(px(64.0))
    .flex_grow(1.0)
    .mx(rems(-1.0))
    .my(rems(-0.75))
    .px_4()
    .border_t_1()
    .border_color(cx.theme().border)
    .bg(cx.theme().background)
    .items_center()
    .justify_end()
    .child(actions)
}

pub struct SettingsView {
  model: Entity<AppModel>,
  target: SettingsTarget,
  buttons: buttons::ButtonsPane,
  confirm_delete: bool,
  error: Option<String>,
  problems: std::collections::HashMap<String, String>,
  fields: fields::Fields,
  general: general::General,
  audio: audio::AudioPane,
  agents: agents::AgentsPane,
  projects: projects::ProjectsPane,
  mcp: mcp::McpPane,
  references: instructions::References,
  instructions: instructions::InstructionsPane,
  voice: voice::VoicePane,
  recorder: shortcut::Recorder,
  keys: keys::ApiKeys,
  devices: devices::DevicesPane,
  _subscriptions: Vec<Subscription>,
}

impl SettingsView {
  fn new(model: Entity<AppModel>, target: SettingsTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let devices = devices::DevicesPane::new(window, cx);
    crate::window::sync_appearance(window, cx);
    let app_state = model.read(cx).state().clone();
    let mut subscriptions = vec![
      cx.observe_in(&model, window, |view, _, window, cx| view.model_changed(window, cx)),
      cx.observe(&app_state, |view, _, cx| {
        view.sync_audio(cx);
        view.sync_sample(cx);
        if view.app_page_selected(AppPage::About) {
          cx.notify();
        }
      }),
      cx.observe_window_appearance(window, |_, window, cx| crate::window::sync_appearance(window, cx)),
      cx.on_app_quit(|view, cx| {
        view.commit_current(None, cx);
        std::future::ready(())
      }),
    ];
    subscriptions.extend(devices::subscribe(&devices, window, cx));
    let mut view = Self {
      model,
      target: SettingsTarget::App(AppPage::General),
      buttons: buttons::ButtonsPane::default(),
      confirm_delete: false,
      error: None,
      problems: std::collections::HashMap::new(),
      fields: fields::Fields::default(),
      general: general::General::default(),
      audio: audio::AudioPane::new(cx),
      agents: agents::AgentsPane::default(),
      projects: projects::ProjectsPane::new(dirs::home_dir()),
      mcp: mcp::McpPane::default(),
      references: instructions::References::default(),
      instructions: instructions::InstructionsPane::default(),
      voice: voice::VoicePane::default(),
      recorder: shortcut::Recorder::new(window, cx),
      keys: keys::ApiKeys::default(),
      devices,
      _subscriptions: subscriptions,
    };
    view.refresh_login(cx);
    if let Some(page) = navigation::sheet_page(&target) {
      // Kit installs the window's sheet host only after the initial view has been built.
      view.select(page.clone(), window, cx);
      let this = cx.weak_entity();
      window.on_next_frame(move |window, cx| {
        let _ = this.update(cx, |view, cx| {
          if view.target == page {
            view.show(target, window, cx);
          }
        });
      });
    } else {
      view.select(target, window, cx);
    }
    let this = cx.weak_entity();
    cx.set_global(OpenSettings(this.clone()));
    window.on_window_should_close(cx, move |window, cx| {
      this
        .update(cx, |view, cx| {
          if view.commit_current(Some(window), cx) {
            return true;
          }
          if !view.keys.unsaved() {
            cx.spawn_in(window, async move |this, cx| {
              if crate::platform::confirm(
                "Close without saving?",
                "Closing Settings discards unsaved changes.",
                "Discard",
                "Keep editing",
              ) {
                let _ = this.update_in(cx, |_, window, _| window.remove_window());
              }
            })
            .detach();
          }
          false
        })
        .unwrap_or(true)
    });
    view
  }

  fn model_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let config = self.model.read(cx).config();
    self.references.retain_profiles(config);
    if navigation::exists(&self.target, config) {
      self.sync_fields(window, cx);
      self.sync_instructions(cx);
      self.sync_external_apps(cx);
      if let SettingsTarget::Herdr(id) = &self.target {
        if self
          .model
          .read(cx)
          .config()
          .profile(id)
          .is_some_and(|p| p.herdr.enabled)
        {
          self.load_programs(cx);
        } else {
          self.show(navigation::connectors_target(id.clone()), window, cx);
          return;
        }
      }
    } else {
      if !self.dirty(cx) && !self.mcp.pending() && !self.buttons.pending() {
        self.select(navigation::initial(config), window, cx);
        return;
      }
      self.error = Some("This item was removed from the file. Copy your text before discarding it.".into());
      self.commit_fields(Some(window), cx);
    }
    self.sync_pairing(cx);
    self.sync_audio(cx);
    cx.notify();
  }

  fn commit_current(&mut self, mut window: Option<&mut Window>, cx: &mut Context<Self>) -> bool {
    self.stop_recording(cx);
    self.stop_sample(cx);
    if !self.commit_fields(window.as_deref_mut(), cx) {
      return false;
    }
    if self.app_page_selected(AppPage::Devices) && !self.commit_host(window, cx) {
      return false;
    }
    let reason = if self.mcp.pending() {
      Some("Finish editing the connector or discard the changes.")
    } else if self.buttons.pending() {
      Some("Finish editing the button or discard the changes.")
    } else if self.keys.unsaved() {
      Some("Wait for Keychain or retry the failed change.")
    } else if self.instructions.pending() {
      Some("Use or discard the generated role before leaving.")
    } else {
      None
    };
    self.error = reason.map(str::to_owned);
    cx.notify();
    reason.is_none()
  }

  fn show(&mut self, target: SettingsTarget, window: &mut Window, cx: &mut Context<Self>) {
    if target != self.target && self.commit_current(Some(window), cx) {
      self.select(target, window, cx);
    }
  }

  fn select(&mut self, target: SettingsTarget, window: &mut Window, cx: &mut Context<Self>) {
    if self.references.dismiss() || matches!(self.target, SettingsTarget::Herdr(_)) {
      window.close_sheet(cx);
    }
    let config = self.model.read(cx).config();
    self.target = navigation::resolve(config, target);
    self.confirm_delete = false;
    self.error = None;
    self.problems.clear();
    self.instructions = instructions::InstructionsPane::default();
    self.buttons = buttons::ButtonsPane::default();
    self.voice = voice::VoicePane::default();
    self.agents = agents::AgentsPane::default();
    self.projects = projects::ProjectsPane::new(dirs::home_dir());
    self.load_fields(window, cx);
    if let SettingsTarget::Button { profile, id } = &self.target {
      let owner = profile.clone();
      let id = id.clone();
      self.target = SettingsTarget::Profile {
        id: owner.clone(),
        tab: ProfileTab::Buttons,
      };
      self.open_button(&owner, Some(&id), window, cx);
    }
    navigation::remember(&self.target, cx);
    match self.target {
      SettingsTarget::Profile {
        tab: ProfileTab::Instructions,
        ..
      } => self.start_instructions(window, cx),
      SettingsTarget::Profile {
        tab: ProfileTab::Voice, ..
      }
      | SettingsTarget::Writer {
        tab: WriterTab::Model, ..
      } => self.load_voices(cx),
      SettingsTarget::Herdr(_) => {
        Self::show_herdr_sheet(window, cx);
        self.load_programs(cx);
      }
      _ => {}
    }
    self.sync_audio(cx);
    self.sync_devices(cx);
    cx.notify();
  }

  fn body(&self, cx: &Context<Self>) -> Vec<Div> {
    let config = self.model.read(cx).config();
    match &self.target {
      SettingsTarget::Profile { id, tab } => {
        let Some(profile) = config.profile(id) else {
          if self.buttons.pending() {
            return vec![h_flex().child(Self::resume_button(cx))];
          }
          if self.mcp.pending() {
            return vec![h_flex().child(Self::resume_connector(cx))];
          }
          return self.removed_item(cx);
        };
        match tab {
          ProfileTab::General => self.profile_page(profile, cx),
          ProfileTab::Instructions => self.instructions_page(profile, cx),
          ProfileTab::Buttons => self.buttons_page(profile, cx),
          ProfileTab::Voice => self.voice_page(profile, cx),
          ProfileTab::Connectors => self.mcp_page(profile, cx),
          ProfileTab::ExternalApps => self.external_apps_page(profile, cx),
        }
      }
      SettingsTarget::Button { profile, .. } => config
        .profile(profile)
        .map_or_else(|| self.removed_item(cx), |profile| self.buttons_page(profile, cx)),
      SettingsTarget::Herdr(id) => config
        .profile(id)
        .map_or_else(|| self.removed_item(cx), |profile| self.mcp_page(profile, cx)),
      SettingsTarget::Writer { id, tab } => {
        let Some(writer) = config.writer(id) else {
          return self.removed_item(cx);
        };
        match tab {
          WriterTab::Writer => self.writer_page(writer, cx),
          WriterTab::Model => self.model_page(writer, cx),
        }
      }
      SettingsTarget::App(AppPage::General) => self.app_page(cx),
      SettingsTarget::App(AppPage::Audio) => self.audio_page(cx),
      SettingsTarget::App(AppPage::Shortcuts) => self.shortcuts_page(cx),
      SettingsTarget::ApiKey(_) | SettingsTarget::App(AppPage::ApiKeys) => self.keys_page(cx),
      SettingsTarget::App(AppPage::Devices) => self.devices_page(&cx.weak_entity(), cx),
      SettingsTarget::App(AppPage::About) => self.about_page(cx),
    }
  }
}

impl Render for SettingsView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let editor = matches!(
      self.target,
      SettingsTarget::Profile {
        tab: ProfileTab::Instructions,
        ..
      } | SettingsTarget::Writer {
        tab: WriterTab::Writer,
        ..
      }
    );
    let page = v_flex()
      .w_full()
      .max_w(px(PAGE_WIDTH))
      .flex_grow(1.0)
      .min_h_0()
      .px_6()
      .py_3()
      .gap(px(if editor { 16.0 } else { ui::SECTION_GAP }))
      .children(self.body(cx));
    let content = v_flex().flex_1().w_full().min_h_0().items_center().child(page);
    let content = if editor {
      content.into_any_element()
    } else {
      content
        .overflow_y_scrollbar()
        .id(SharedString::from(format!("settings-{:?}", self.target)))
        .into_any_element()
    };
    let detail = v_flex()
      .flex_1()
      .min_w_0()
      .h_full()
      .items_center()
      .child(self.header(cx))
      .child(content);
    v_flex()
      .size_full()
      .bg(cx.theme().background)
      .text_color(cx.theme().foreground)
      .child(TitleBar::new().child(Label::new(TITLE).text_sm().font_weight(FontWeight::SEMIBOLD)))
      .child(h_flex().flex_1().min_h_0().child(self.sidebar(cx)).child(detail))
  }
}
