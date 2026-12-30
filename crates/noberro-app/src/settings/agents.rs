//! Herdr configuration and external app access for the selected assistant.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, Context, Div, Entity, IntoElement as _, ParentElement as _, Styled as _, Task, Window, div, px,
};
use noberro_agents::{ExternalTools, Programs};
use noberro_mcp_server::setup::Harness;
use noberro_session::ProfileConfig;
use noberro_session::config::AgentDelivery;

use super::fields::Field;
use super::ui::{self, Tone};
use super::{AppPage, ProfileTab, SettingsTarget, SettingsView, navigation};
use crate::app::preferences::{EndpointStatus, no_tools_reason};

/// How long a Copy button reads "Copied".
const COPIED_FOR: Duration = Duration::from_secs(2);
/// What stands for the token on screen; Copy copies the real one.
const HIDDEN_TOKEN: &str = "<token>";
/// Width of the Copy and Rotate buttons, so "Copied" does not resize them.
const BUTTON_WIDTH: f32 = 76.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TokenAction {
  Copy,
  Rotate,
  Setup(Harness),
}

#[derive(Default)]
struct Rotation {
  confirming: bool,
}

impl Rotation {
  const fn request(&mut self) -> bool {
    let confirmed = self.confirming;
    self.confirming = !confirmed;
    confirmed
  }
}

pub struct AgentsPane {
  rotation: Rotation,
  token_note: Option<(String, Tone)>,
  harness: Harness,
  copied: Option<TokenAction>,
  token_task: Option<Task<()>>,
  copied_task: Option<Task<()>>,
  hc: Option<String>,
  programs: Option<Programs>,
  programs_task: Option<Task<()>>,
}

impl Default for AgentsPane {
  fn default() -> Self {
    Self {
      rotation: Rotation::default(),
      token_note: None,
      harness: Harness::ClaudeCode,
      copied: None,
      token_task: None,
      copied_task: None,
      hc: None,
      programs: None,
      programs_task: None,
    }
  }
}

impl SettingsView {
  pub(super) fn sync_external_apps(&mut self, cx: &App) {
    if let SettingsTarget::Profile {
      id,
      tab: ProfileTab::ExternalApps,
    } = &self.target
      && matches!(self.model.read(cx).endpoint_status(id), EndpointStatus::Off)
    {
      self.agents.rotation.confirming = false;
    }
  }

  pub(super) fn load_programs(&mut self, cx: &Context<Self>) {
    let SettingsTarget::Herdr(id) = &self.target else {
      return;
    };
    let model = self.model.read(cx);
    let Some(profile) = model.config().profile(id) else {
      return;
    };
    let hc = &profile.herdr.hc;
    if self.agents.hc.as_ref() == Some(hc) {
      return;
    }
    let hc = hc.clone();
    let target = self.target.clone();
    self.agents.hc = Some(hc.clone());
    self.agents.programs = None;
    let list = model.request_programs(id);
    self.agents.programs_task = Some(cx.spawn(async move |this, cx| {
      let programs = match list {
        Ok(task) => task.await.map_err(|error| error.to_string()),
        Err(error) => Err(error),
      }
      .unwrap_or_else(|error| Programs {
        names: Vec::new(),
        error: Some(error),
      });
      let _ = this.update(cx, |view, cx| {
        if view.target == target && view.agents.hc.as_ref() == Some(&hc) {
          view.agents.programs = Some(programs);
          cx.notify();
        }
      });
    }));
  }

  fn token_action(&mut self, action: TokenAction, cx: &mut Context<Self>) {
    let SettingsTarget::Profile {
      id,
      tab: ProfileTab::ExternalApps,
    } = &self.target
    else {
      return;
    };
    if self.agents.token_task.is_some() || matches!(self.model.read(cx).endpoint_status(id), EndpointStatus::Off) {
      return;
    }
    self.agents.token_note = None;
    self.agents.copied = None;
    self.agents.copied_task = None;
    cx.notify();
    if action == TokenAction::Rotate && !self.agents.rotation.request() {
      return;
    }
    self.agents.rotation.confirming = false;
    let task = self.model.update(cx, |model, cx| match action {
      TokenAction::Copy => model.copy_token(id, cx),
      TokenAction::Rotate => model.rotate_token(id, cx),
      TokenAction::Setup(harness) => model.copy_setup(id, harness, cx),
    });
    self.agents.token_task = Some(cx.spawn(async move |this, cx| {
      let result = task.await;
      let _ = this.update(cx, |view, cx| {
        view.agents.token_task = None;
        match result {
          Err(error) => view.agents.token_note = Some((error, Tone::Bad)),
          Ok(()) if action == TokenAction::Rotate => {
            view.agents.token_note = Some(("Give each app the new token.".into(), Tone::Good));
          }
          Ok(()) => {
            view.agents.copied = Some(action);
            view.agents.copied_task = Some(cx.spawn(async move |this, cx| {
              cx.background_executor().timer(COPIED_FOR).await;
              let _ = this.update(cx, |view, cx| {
                view.agents.copied = None;
                cx.notify();
              });
            }));
          }
        }
        cx.notify();
      });
    }));
  }

  pub(super) fn show_herdr_sheet(window: &mut Window, cx: &mut Context<Self>) {
    let this = cx.entity();
    window.open_sheet(cx, move |sheet, _, cx| {
      this.update(cx, |view, cx| {
        let sheet = super::editor_sheet(sheet).title("Herdr");
        let SettingsTarget::Herdr(id) = &view.target else {
          return sheet;
        };
        let Some(profile) = view.model.read(cx).config().profile(id) else {
          return sheet;
        };
        let done = Button::new("herdr-done")
          .primary()
          .label("Done")
          .on_click(cx.listener(|view, _, window, cx| view.finish_herdr(false, window, cx)));
        let groups = v_flex()
          .flex_none()
          .gap(px(ui::SECTION_GAP))
          .children(view.herdr_groups(profile, cx))
          .children(view.recovery(cx));
        sheet
          .child(groups)
          .footer(super::sheet_footer(h_flex().child(done), cx))
          .on_close(cx.listener(|view, _, window, cx| view.finish_herdr(true, window, cx)))
      })
    });
  }

  fn finish_herdr(&mut self, dismissed: bool, window: &mut Window, cx: &mut Context<Self>) {
    let SettingsTarget::Herdr(id) = &self.target else {
      return;
    };
    let target = navigation::connectors_target(id.clone());
    if self.commit_current(Some(window), cx) {
      self.select(target, window, cx);
    } else if dismissed {
      // The kit closes the sheet before notifying us about Escape or the close button.
      Self::show_herdr_sheet(window, cx);
    }
  }

  fn herdr_groups(&self, profile: &ProfileConfig, cx: &Context<Self>) -> Vec<Div> {
    let agents = &profile.herdr;
    let toggle = |title, help, on, enabled, field: fn(&mut noberro_session::config::HerdrSettings) -> &mut bool| {
      let id = profile.id.clone();
      self.toggle(
        title,
        help,
        (on, enabled),
        move |config, on| {
          *field(&mut config.profile_mut(&id)?.herdr) = on;
          Ok(())
        },
        cx,
      )
    };
    let mut rows = vec![toggle(
      "Read only",
      "Allow listing and reading, but not starting or messaging.",
      agents.read_only,
      true,
      |agents| &mut agents.read_only,
    )];
    let choices = [
      (AgentDelivery::Notifications, "Notifications only"),
      (AgentDelivery::Speech, "Speak automatically"),
      (AgentDelivery::Both, "Notifications and speech"),
    ];
    let selected = choices
      .iter()
      .find(|(mode, _)| *mode == agents.delivery)
      .map_or("", |(_, label)| *label);
    let id = profile.id.clone();
    let this = cx.weak_entity();
    let title = "When voice is off";
    let menu = ui::menu(
      "delivery",
      title,
      choices
        .iter()
        .map(|(_, label)| ((*label).into(), (*label).into()))
        .collect(),
      selected,
      move |value, _, cx| {
        if let Some((mode, _)) = choices.iter().find(|(_, label)| *label == value.as_ref()) {
          let _ = this.update(cx, |view, cx| {
            view.save(
              title,
              |config| {
                config.profile_mut(&id)?.herdr.delivery = *mode;
                Ok(())
              },
              cx,
            );
          });
        }
      },
    );
    rows.push(self.setting(title, "How to deliver agent updates.", menu, cx));
    rows.push(self.program_row(cx));
    rows.push(toggle(
      "Herdr window previews",
      "Preview agents during replies.",
      agents.previews,
      true,
      |agents| &mut agents.previews,
    ));
    rows.push(toggle(
      "Focus agents",
      "Switch to each agent instead of previewing it.",
      agents.focus,
      agents.previews,
      |agents| &mut agents.focus,
    ));
    rows.push(self.shortcut_row(
      noberro_session::ShortcutTarget::Watch(profile.id.clone()),
      "Watch agents shortcut",
      "Turn agent updates on or off while this profile is active.",
      cx,
    ));
    let mut groups = vec![ui::group("", None, rows, cx)];
    groups.extend(self.projects_page(profile, &cx.weak_entity(), cx));
    groups.push(self.installation(cx));
    groups
  }

  fn installation(&self, cx: &App) -> Div {
    ui::group(
      "Installation",
      Some("Only the active profile watches agents. Scheduled checks still notify you.".into()),
      vec![
        self.text_row(Field::Hc, "The command that connects to herdr-core.", cx),
        self.text_row(Field::Herdr, "The program that controls the Herdr window.", cx),
        self.text_row(Field::Home, "Leave blank to use Herdr's default home.", cx),
      ],
      cx,
    )
  }

  fn program_row(&self, cx: &Context<Self>) -> AnyElement {
    let help = match &self.agents.programs {
      None => ui::help("Looking up agent programs...", cx),
      Some(Programs { error: Some(_), .. }) => {
        ui::status("Herdr is not reachable. Check the hc command.", Tone::Bad, cx)
      }
      Some(_) => ui::help("Choose a program or type a command.", cx),
    };
    let mut choices = vec![("".into(), "None".into())];
    if let Some(programs) = &self.agents.programs {
      choices.extend(
        programs
          .names
          .iter()
          .map(|name| (name.clone().into(), name.clone().into())),
      );
    }
    let this = cx.weak_entity();
    let picker = ui::sized_menu(
      108.0,
      "programs",
      "Default program",
      choices,
      "Choose",
      move |value, window, cx| {
        let _ = this.update(cx, |view, cx| view.choose_program(value, window, cx));
      },
    );
    ui::row_with_error(
      "Default program",
      Some(help),
      h_flex()
        .gap_2()
        .child(self.input(Field::Program).w(px(152.0)))
        .child(picker),
      self.field_error(Field::Program, cx),
    )
  }

  pub(super) fn external_apps_page(&self, profile: &ProfileConfig, cx: &Context<Self>) -> Vec<Div> {
    let model = self.model.read(cx);
    let endpoint = &profile.endpoint;
    let id = profile.id.clone();
    let read_only_id = id.clone();
    let target = self.target.clone();
    let add = ui::button("add-to-app", "Add to an app")
      .disabled(!endpoint.enabled)
      .on_click(cx.listener(move |_, _, window, cx| {
        let view = cx.entity();
        let target = target.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
          if view.read(cx).target != target {
            return dialog.title("The selected profile changed.");
          }
          Self::setup_dialog(dialog, &view, cx)
        });
      }));
    let general = ui::button("external-address", "App › General").on_click(cx.listener(|view, _, window, cx| {
      view.show(SettingsTarget::App(AppPage::General), window, cx);
    }));
    let status = model.endpoint_status(&profile.id);
    let address = match status {
      EndpointStatus::Listening(address) => address,
      _ => model.config().endpoint.bind,
    };
    let listener = match status {
      EndpointStatus::Failed(error) => Some(ui::status(error.to_owned(), Tone::Bad, cx)),
      EndpointStatus::Starting => Some(ui::help("Starting the listener...", cx)),
      _ => None,
    };
    let rows = vec![
      self.toggle(
        "Allow external apps",
        "Apps use this profile's token to connect.",
        (endpoint.enabled, true),
        move |config, on| {
          config.profile_mut(&id)?.endpoint.enabled = on;
          Ok(())
        },
        cx,
      ),
      self.external_tools_row(profile, cx),
      self.toggle(
        "Read only",
        "Allow only listing and reading agents. Excludes Ask.",
        (endpoint.read_only, endpoint.enabled),
        move |config, on| {
          config.profile_mut(&read_only_id)?.endpoint.read_only = on;
          Ok(())
        },
        cx,
      ),
      self.token_row(endpoint.enabled, cx),
      ui::row(
        "Connect an app",
        Some(ui::help("Copy the setup command for your app.", cx)),
        add,
      ),
      ui::row_with_error(
        "Listener address",
        Some(ui::help(address.to_string(), cx)),
        general,
        listener,
      ),
    ];
    vec![ui::group("", None, rows, cx)]
  }

  fn external_tools_row(&self, profile: &ProfileConfig, cx: &Context<Self>) -> AnyElement {
    let id = profile.id.clone();
    let tools = profile.endpoint.tools;
    let choices = [
      (ExternalTools::Ask, "Ask only"),
      (ExternalTools::All, "Both"),
      (ExternalTools::Agents, "Direct only"),
    ];
    let menu = if profile.endpoint.enabled {
      let options = choices
        .into_iter()
        .map(|(value, label)| (value.id().into(), label.into()))
        .collect();
      let this = cx.weak_entity();
      ui::menu("endpoint-tools", "Tools", options, tools.id(), move |value, _, cx| {
        if let Some(choice) = ExternalTools::from_id(&value) {
          let _ = this.update(cx, |view, cx| {
            view.save(
              "Tools",
              |config| {
                config.profile_mut(&id)?.endpoint.tools = choice;
                Ok(())
              },
              cx,
            );
          });
        }
      })
      .into_any_element()
    } else {
      let label = choices
        .iter()
        .find(|(choice, _)| *choice == tools)
        .map_or("", |(_, label)| *label);
      ui::button("endpoint-tools", label)
        .accessibility_label(format!("Tools: {label}"))
        .dropdown_caret(true)
        .disabled(true)
        .into_any_element()
    };
    let help = match (profile.offers_ask(), profile.offers_direct()) {
      (true, true) => "Ask this assistant or use agent tools directly.",
      (true, false) if tools == ExternalTools::All => "Ask only. Turn on Herdr for direct tools.",
      (true, false) => "Continue this assistant's conversation.",
      (false, true) if tools == ExternalTools::All => "Direct tools only. Read only excludes Ask.",
      (false, true) => "Use agent tools without the assistant.",
      (false, false) => "No tools available.",
    };
    ui::row_with_error(
      "Tools",
      Some(ui::help(help, cx)),
      menu,
      self
        .problem("Tools", cx)
        .or_else(|| unavailable(profile).map(|reason| ui::status(reason, Tone::Muted, cx))),
    )
  }

  fn token_row(&self, enabled: bool, cx: &Context<Self>) -> AnyElement {
    let confirming = self.agents.rotation.confirming;
    let disabled = !enabled || self.agents.token_task.is_some();
    let copied = self.agents.copied == Some(TokenAction::Copy);
    let detail = if confirming {
      ui::status("Apps using this token will lose access.", Tone::Warning, cx)
    } else if let Some((note, tone)) = &self.agents.token_note {
      ui::status(note.clone(), *tone, cx)
    } else {
      ui::help("Apps send it with every request.", cx)
    };
    let copy = ui::button(
      "copy-token",
      if confirming {
        "Cancel"
      } else if copied {
        "Copied"
      } else {
        "Copy"
      },
    )
    .w(px(BUTTON_WIDTH))
    .disabled(disabled)
    .on_click(cx.listener(|view, _, _, cx| {
      if view.agents.rotation.confirming {
        view.agents.rotation.confirming = false;
        cx.notify();
      } else {
        view.token_action(TokenAction::Copy, cx);
      }
    }));
    let rotate = ui::button("rotate-token", if confirming { "Confirm" } else { "Rotate" })
      .w(px(BUTTON_WIDTH))
      .disabled(disabled)
      .on_click(cx.listener(|view, _, _, cx| view.token_action(TokenAction::Rotate, cx)));
    ui::row("Token", Some(detail), h_flex().gap_2().child(copy).child(rotate))
  }

  fn setup_dialog(dialog: Dialog, this: &Entity<Self>, cx: &App) -> Dialog {
    let view = this.read(cx);
    if let SettingsTarget::Profile { id, .. } = &view.target
      && matches!(view.model.read(cx).endpoint_status(id), EndpointStatus::Off)
    {
      return dialog.title("External apps are off for this profile.");
    }
    let harness = view.agents.harness;
    let options = Harness::ALL
      .into_iter()
      .map(|agent| (agent.id().into(), agent.label().into()))
      .collect();
    let picker = ui::menu("setup-app", "App", options, harness.id(), {
      let this = this.clone();
      move |id, _, cx| {
        if let Some(agent) = Harness::from_id(&id) {
          this.update(cx, |view, cx| {
            view.agents.harness = agent;
            cx.notify();
          });
        }
      }
    });
    let preview = div()
      .w_full()
      .rounded_lg()
      .bg(cx.theme().secondary)
      .overflow_hidden()
      .child(
        div()
          .w_full()
          .h(px(78.0))
          .p_3()
          .text_xs()
          .line_height(px(18.0))
          .font_family(cx.theme().mono_font_family.clone())
          .text_color(cx.theme().foreground)
          .child(harness.setup(&view.model.read(cx).client_endpoint(), HIDDEN_TOKEN))
          .overflow_y_scrollbar()
          .id(harness.id()),
      );
    let copied = view.agents.copied == Some(TokenAction::Setup(harness));
    let target = view.target.clone();
    let copy_setup = move |view: &mut Self, cx: &mut Context<Self>| {
      if view.target == target {
        view.token_action(TokenAction::Setup(harness), cx);
      }
    };
    let copy = Button::new("copy-setup")
      .label(if copied { "Copied" } else { "Copy" })
      .primary()
      .w(px(BUTTON_WIDTH))
      .disabled(view.agents.token_task.is_some())
      .on_click({
        let this = this.clone();
        let copy_setup = copy_setup.clone();
        move |_, _, cx| this.update(cx, &copy_setup)
      });
    let close = Button::new("close-setup")
      .label("Close")
      .ghost()
      .on_click(|_, window, cx| window.close_dialog(cx));
    let footer = DialogFooter::new()
      .border_t_1()
      .border_color(cx.theme().border)
      .pt_3()
      .items_center()
      .child(
        match &view.agents.token_note {
          Some((note, Tone::Bad)) => ui::status(note.clone(), Tone::Bad, cx),
          _ => ui::help("Copied text may include your token.", cx),
        }
        .flex_1(),
      )
      .child(close)
      .child(copy);
    let this = this.clone();
    dialog
      .title("Add to an app")
      .centered()
      .w(px(560.0))
      .child(
        v_flex()
          .w_full()
          .gap_2()
          .child(h_flex().child(picker))
          .child(
            v_flex()
              .h(px(36.0))
              .justify_center()
              .child(ui::help(harness.note(), cx)),
          )
          .child(preview),
      )
      .footer(footer)
      .on_ok(move |_, _, cx| {
        this.update(cx, &copy_setup);
        false
      })
  }
}

fn unavailable(profile: &ProfileConfig) -> Option<&'static str> {
  if profile.endpoint.enabled {
    no_tools_reason(profile)
  } else {
    Some("External apps are off for this profile.")
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use noberro_session::Preset;

  #[test]
  fn no_tools_explains_the_profile_setting_that_blocks_access() {
    let mut profile = ProfileConfig::preset_defaults(Preset::General);
    profile.endpoint.tools = ExternalTools::Agents;
    assert_eq!(unavailable(&profile), Some("External apps are off for this profile."));
    profile.endpoint.enabled = true;
    assert_eq!(unavailable(&profile), Some("Turn on Herdr to offer direct tools."));
    profile.endpoint.tools = ExternalTools::Ask;
    assert!(unavailable(&profile).is_none());
    profile.endpoint.read_only = true;
    assert_eq!(unavailable(&profile), Some("Read only excludes Ask."));
    profile.endpoint.tools = ExternalTools::All;
    assert_eq!(unavailable(&profile), Some("Herdr is off. Read only excludes Ask."));
    profile.herdr.enabled = true;
    assert!(unavailable(&profile).is_none());
    profile.endpoint.tools = ExternalTools::Ask;
    profile.endpoint.read_only = false;
    profile.herdr.read_only = true;
    assert_eq!(
      unavailable(&profile),
      Some("Herdr is read only, so apps can't use Ask.")
    );
  }

  #[test]
  fn rotating_requires_a_fresh_confirmation_after_cancel_or_success() {
    let mut rotation = Rotation::default();
    assert!(!rotation.request());
    rotation.confirming = false;
    assert!(!rotation.request());
    assert!(rotation.request());
    assert!(!rotation.request());
  }
}
