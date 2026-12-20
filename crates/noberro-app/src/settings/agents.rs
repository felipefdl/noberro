//! The Agents page (the agent tools, the screen, the catch-up) and the Other clients page (the endpoint that
//! shares the agent tools, its token, and the command that adds it to each harness).

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, Focusable as _, ParentElement as _,
  SharedString, Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};
use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Programs};
use noberro_mcp_server::setup::Harness;
use noberro_mcp_server::token::TokenFile;
use noberro_session::{Config, provider};

use super::SettingsView;
use super::ui::{self, Tone};
use crate::app::AppModel;

/// How long a Copy button reads "Copied".
const COPIED_FOR: Duration = Duration::from_secs(2);
/// What stands for the token on screen; Copy copies the real one.
const HIDDEN_TOKEN: &str = "••••••••••••";
/// Width of the Copy and Rotate buttons, so "Copied" does not resize them.
const BUTTON_WIDTH: f32 = 76.0;

/// The page's own state.
pub struct AgentsPane {
  bind_input: Entity<InputState>,
  hc_input: Entity<InputState>,
  /// The default program as a command line; blank is none.
  program_input: Entity<InputState>,
  /// The default program the field last showed or saved, so a menu pick replaces the field's text even while it has
  /// focus, and a later blur does not save the old text back.
  program_shown: String,
  /// Custom… was picked and no command entered yet: the command field shows, empty.
  program_custom: bool,
  vision_input: Entity<InputState>,
  /// The provider's own vision model, which the empty field shows.
  vision_placeholder: String,
  bind_error: Option<String>,
  /// The bearer token, or why it could not be read.
  token: Option<Result<String, String>>,
  /// What the last token action did.
  token_note: Option<(String, Tone)>,
  /// The Copy button that last copied, for its "Copied" label.
  copied: Option<SharedString>,
  token_task: Option<Task<()>>,
  copied_task: Option<Task<()>>,
  /// The programs for the default program menu (with why hc could not be asked, if so); `None` while loading.
  programs: Option<Programs>,
  programs_task: Option<Task<()>>,
}

impl AgentsPane {
  pub fn new(config: &Config, window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
    let bind = config.endpoint.bind.to_string();
    let vision = config.screen.vision_model.clone().unwrap_or_default();
    let default_vision = provider::info(&config.provider).map_or("", |info| info.vision_model);
    let hc = config.agents.hc.clone();
    let program = config.agents.default_program().unwrap_or_default();
    Self {
      hc_input: cx.new(|cx| InputState::new(window, cx).placeholder("hc").default_value(hc)),
      program_input: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder("codex --no-daemon")
          .default_value(program.clone())
      }),
      program_shown: program,
      program_custom: false,
      vision_placeholder: default_vision.to_owned(),
      vision_input: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder(default_vision.to_owned())
          .default_value(vision)
      }),
      bind_input: cx.new(|cx| {
        InputState::new(window, cx)
          .placeholder("127.0.0.1:3040")
          .default_value(bind)
      }),
      bind_error: None,
      token: None,
      token_note: None,
      copied: None,
      token_task: None,
      copied_task: None,
      programs: None,
      programs_task: None,
    }
  }
}

/// Saves the address, the hc command, the default program, and the vision model when their field loses focus or
/// Enter is pressed.
pub fn subscribe(agents: &AgentsPane, window: &Window, cx: &mut Context<SettingsView>) -> Vec<Subscription> {
  vec![
    cx.subscribe_in(&agents.bind_input, window, |view, _, event: &InputEvent, _, cx| {
      if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
        view.commit_bind(cx);
      }
    }),
    cx.subscribe_in(&agents.hc_input, window, |view, _, event: &InputEvent, _, cx| {
      if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
        view.commit_hc(cx);
      }
    }),
    cx.subscribe_in(
      &agents.program_input,
      window,
      |view, _, event: &InputEvent, window, cx| {
        if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
          view.commit_program(Some(window), cx);
        }
      },
    ),
    cx.subscribe_in(&agents.vision_input, window, |view, _, event: &InputEvent, _, cx| {
      if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
        view.commit_vision(cx);
      }
    }),
  ]
}

impl SettingsView {
  /// Reads the token, making one when there is none.
  pub(super) fn load_token(&mut self, cx: &Context<Self>) {
    let read = self
      .model
      .read(cx)
      .controller()
      .spawn_blocking(|| TokenFile::default_location().and_then(|file| file.load_or_create()));
    self.agents.token_task = Some(cx.spawn(async move |this, cx| {
      let token = read
        .await
        .map_err(|error| error.to_string())
        .and_then(|read| read.map_err(|error| error.to_string()));
      let _ = this.update(cx, |view, cx| {
        view.agents.token = Some(token);
        cx.notify();
      });
    }));
  }

  /// Lists the programs for the default program menu: known agent commands on the PATH, templates, and the
  /// programs hc's terminals reported.
  pub(super) fn load_programs(&mut self, cx: &Context<Self>) {
    let hc = self.model.read(cx).config().agents.hc.clone();
    let list = self.model.read(cx).controller().spawn(async move {
      Agents::new(
        HcClient::new(HcConfig::new(hc)),
        noberro_agents::Window::default(),
        true,
      )
      .programs()
      .await
    });
    self.agents.programs_task = Some(cx.spawn(async move |this, cx| {
      let programs = list.await.unwrap_or_else(|error| Programs {
        names: Vec::new(),
        error: Some(error.to_string()),
      });
      let _ = this.update(cx, |view, cx| {
        view.agents.programs = Some(programs);
        cx.notify();
      });
    }));
  }

  /// Saves the default program typed in its field and leaves Custom. An empty field saves nothing and falls back to
  /// the saved program, restoring the field's text when `window` is given (not while the window closes).
  pub(super) fn commit_program(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
    let text = self.agents.program_input.read(cx).value().to_string();
    let saved = self.model.read(cx).config().agents.default_program();
    let program = program_after_commit(&text, saved.as_deref());
    self.agents.program_custom = false;
    if text.trim().is_empty() {
      let shown = self.agents.program_shown.clone();
      if let Some(window) = window {
        self
          .agents
          .program_input
          .update(cx, |input, cx| input.set_value(shown, window, cx));
      }
    } else {
      self.agents.program_shown = program.clone().unwrap_or_default();
    }
    save_program(&self.model, program, cx);
    cx.notify();
  }

  /// A choice in the Default program menu: None or a listed program is saved at once; Custom shows the command field,
  /// empty and focused, and saves nothing until a command is entered.
  fn pick_program(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
    if value != CUSTOM {
      self.agents.program_custom = false;
      save_program(&self.model, (!value.is_empty()).then(|| value.to_owned()), cx);
      cx.notify();
      return;
    }
    if self.program_choice(cx) != CUSTOM {
      self.agents.program_custom = true;
      let input = &self.agents.program_input;
      input.update(cx, |input, cx| input.set_value("", window, cx));
    }
    let input = &self.agents.program_input;
    input.update(cx, |input, cx| input.focus(window, cx));
    cx.notify();
  }

  /// The menu value checked now: `""` for None, a listed program, or [`CUSTOM`].
  fn program_choice(&self, cx: &App) -> String {
    let saved = self.model.read(cx).config().agents.default_program();
    let listed = self.agents.programs.as_ref().map(|programs| programs.names.as_slice());
    program_choice(listed, saved.as_deref(), self.agents.program_custom).to_owned()
  }

  /// The rows for the program `start_agent` runs when the person names none: the menu (None, the programs found,
  /// Custom…), and while Custom is the choice, a row with the command field under it.
  fn default_program_rows(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<AnyElement> {
    let (status, tone) = match &self.agents.programs {
      None => ("Looking up agent programs…".to_owned(), Tone::Muted),
      Some(Programs { error: Some(error), .. }) => (format!("Could not ask hc: {}", one_line(error)), Tone::Bad),
      Some(programs) if programs.names.is_empty() => {
        ("None found. Choose Custom… to type a command.".to_owned(), Tone::Muted)
      }
      Some(_) => (
        "Started when you ask for an agent without naming one.".to_owned(),
        Tone::Muted,
      ),
    };
    let listed = self
      .agents
      .programs
      .as_ref()
      .map_or(&[][..], |programs| programs.names.as_slice());
    let choice = self.program_choice(cx);
    let this = this.clone();
    let mut rows = vec![ui::row(
      "Default program",
      Some(ui::status(status, tone, cx)),
      ui::menu(
        "default-program",
        "Default program",
        program_options(listed),
        &choice,
        move |value, window, cx| {
          let _ = this.update(cx, |view, cx| view.pick_program(&value, window, cx));
        },
      ),
    )];
    if choice == CUSTOM {
      rows.push(ui::row(
        "Command",
        Some(ui::help("Any command line. Saves on Enter.", cx)),
        Input::new(&self.agents.program_input)
          .aria_label("Default program command")
          .small()
          .w(px(ui::FIELD_WIDTH)),
      ));
    }
    rows
  }

  fn rotate_token(&mut self, cx: &Context<Self>) {
    let rotate = self.model.read(cx).controller().spawn_blocking(|| {
      let file = TokenFile::default_location()?;
      file.rotate()?;
      file.load()
    });
    self.agents.token_task = Some(cx.spawn(async move |this, cx| {
      let rotated = rotate
        .await
        .map_err(|error| error.to_string())
        .and_then(|read| read.map_err(|error| error.to_string()));
      let _ = this.update(cx, |view, cx| {
        match rotated {
          Ok(token) => {
            view.agents.token = Some(Ok(token));
            view.agents.token_note = Some((
              "New token made. Clients that used the old one need the new command.".to_owned(),
              Tone::Good,
            ));
          }
          Err(error) => view.agents.token_note = Some((format!("Could not make a new token: {error}"), Tone::Bad)),
        }
        cx.notify();
      });
    }));
  }

  fn copy(&mut self, id: SharedString, text: String, cx: &mut Context<Self>) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    self.agents.copied = Some(id);
    self.agents.copied_task = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(COPIED_FOR).await;
      let _ = this.update(cx, |view, cx| {
        view.agents.copied = None;
        cx.notify();
      });
    }));
    cx.notify();
  }

  pub(super) fn commit_bind(&mut self, cx: &mut Context<Self>) {
    let text = self.agents.bind_input.read(cx).value().trim().to_owned();
    match text.parse::<SocketAddr>() {
      Ok(bind) => {
        self.agents.bind_error = None;
        if bind != self.model.read(cx).config().endpoint.bind {
          self
            .model
            .update(cx, |model, cx| model.edit(|config| config.endpoint.bind = bind, cx));
        }
      }
      Err(_) => self.agents.bind_error = Some(format!("{text} is not an address and port, such as 127.0.0.1:3040.")),
    }
    cx.notify();
  }

  /// Saves the hc command; blank means `hc`.
  pub(super) fn commit_hc(&self, cx: &mut Context<Self>) {
    let text = self.agents.hc_input.read(cx).value().trim().to_owned();
    let hc = if text.is_empty() { "hc".to_owned() } else { text };
    if hc != self.model.read(cx).config().agents.hc {
      self
        .model
        .update(cx, |app, cx| app.edit(|config| config.agents.hc = hc, cx));
    }
  }

  /// Saves the vision model; blank means the provider's own.
  pub(super) fn commit_vision(&self, cx: &mut Context<Self>) {
    let text = self.agents.vision_input.read(cx).value().trim().to_owned();
    let model = (!text.is_empty()).then_some(text);
    if model != self.model.read(cx).config().screen.vision_model {
      self.model.update(cx, |app, cx| {
        app.edit(|config| config.screen.vision_model = model, cx);
      });
    }
  }

  /// Follows the address, the hc command, the default program, and the vision model when they change outside their
  /// fields.
  pub(super) fn sync_agents(&mut self, config: &Config, window: &mut Window, cx: &mut Context<Self>) {
    let input = &self.agents.hc_input;
    if !input.read(cx).focus_handle(cx).is_focused(window) && input.read(cx).value() != config.agents.hc {
      let hc = config.agents.hc.clone();
      input.update(cx, |input, cx| input.set_value(hc, window, cx));
    }
    let program = config.agents.default_program().unwrap_or_default();
    if program != self.agents.program_shown {
      self.agents.program_shown.clone_from(&program);
      let input = &self.agents.program_input;
      input.update(cx, |input, cx| input.set_value(program, window, cx));
    }
    let vision = config.screen.vision_model.clone().unwrap_or_default();
    let default_vision = provider::info(&config.provider).map_or("", |info| info.vision_model);
    let input = &self.agents.vision_input;
    if !input.read(cx).focus_handle(cx).is_focused(window) && input.read(cx).value() != vision {
      input.update(cx, |input, cx| input.set_value(vision, window, cx));
    }
    if self.agents.vision_placeholder != default_vision {
      default_vision.clone_into(&mut self.agents.vision_placeholder);
      input.update(cx, |input, cx| {
        input.set_placeholder(default_vision.to_owned(), window, cx);
      });
    }
    let bind = config.endpoint.bind.to_string();
    let input = &self.agents.bind_input;
    if !input.read(cx).focus_handle(cx).is_focused(window) && input.read(cx).value() != bind {
      input.update(cx, |input, cx| input.set_value(bind, window, cx));
      self.agents.bind_error = None;
    }
  }

  pub(super) fn agents_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let model = &self.model;
    let config = model.read(cx).config();
    let mut tool_rows = vec![
      config_switch(
        model,
        "agent-tools",
        "Use my agents",
        "Lets the assistant list, read, start, and message your herdr-core agents.",
        config.agents.enabled,
        true,
        |config| &mut config.agents.enabled,
        cx,
      ),
      config_switch(
        model,
        "read-only",
        "Read only",
        "Only lists and reads. Nothing is started or sent.",
        config.agents.read_only,
        config.agents.enabled,
        |config| &mut config.agents.read_only,
        cx,
      ),
      ui::row(
        "herdr-core command",
        Some(ui::help(
          "The hc program. Change it only if hc is not on your PATH.",
          cx,
        )),
        Input::new(&self.agents.hc_input)
          .aria_label("herdr-core command")
          .small()
          .w(px(ui::FIELD_WIDTH)),
      ),
    ];
    tool_rows.extend(self.default_program_rows(this, cx));
    let tools = ui::group("Agent tools", None, tool_rows, cx);
    let herdr_window = ui::group(
      "Herdr window",
      None,
      vec![
        config_switch(
          model,
          "herdr-window",
          "Show agents in the Herdr window",
          "Peeks at the agent being answered about, lists the agents during a brief, and tells the assistant which agent is in front when a conversation opens. Does nothing while the window is closed.",
          config.herdr_app.enabled,
          true,
          |config| &mut config.herdr_app.enabled,
          cx,
        ),
        config_switch(
          model,
          "herdr-focus",
          "Focus each agent as the voice reaches it",
          "Switches the window to each agent as it is spoken about, instead of peeking.",
          config.herdr_app.auto_focus,
          config.herdr_app.enabled,
          |config| &mut config.herdr_app.auto_focus,
          cx,
        ),
      ],
      cx,
    );
    let screen = ui::group(
      "Screen",
      None,
      vec![
        config_switch(
          model,
          "see-screen",
          "See my screen",
          "Lets the assistant look at your front window when you ask, and show it to an agent.",
          config.screen.enabled,
          true,
          |config| &mut config.screen.enabled,
          cx,
        ),
        ui::row(
          "Vision model",
          Some(ui::help("Reads the screen. Leave blank for the provider's own.", cx)),
          Input::new(&self.agents.vision_input)
            .aria_label("Vision model")
            .small()
            .disabled(!config.screen.enabled)
            .w(px(ui::FIELD_WIDTH)),
        ),
      ],
      cx,
    );
    vec![tools, herdr_window, screen]
  }

  pub(super) fn clients_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    let model = &self.model;
    let config = model.read(cx).config();
    let endpoint = format!("http://{}/mcp", reachable(config.endpoint.bind));
    let serve = ui::group(
      "Endpoint",
      None,
      vec![
        config_switch(
          model,
          "serve",
          "Share my agent tools",
          "Other MCP clients on this Mac get the same agent tools while Noberro runs.",
          config.endpoint.enabled,
          true,
          |config| &mut config.endpoint.enabled,
          cx,
        ),
        self.bind_row(config, cx),
        self.token_row(this, cx),
      ],
      cx,
    );
    let harnesses = ui::group(
      "Add to a harness",
      Some(if config.endpoint.enabled {
        "Each command includes the token.".into()
      } else {
        "Each command includes the token. Turn on Share my agent tools for them to connect.".into()
      }),
      Harness::ALL
        .into_iter()
        .map(|harness| self.harness_row(this, harness, &endpoint, cx))
        .collect(),
      cx,
    );
    vec![serve, harnesses]
  }

  fn bind_row(&self, config: &Config, cx: &App) -> AnyElement {
    let (text, tone): (SharedString, Tone) = match &self.agents.bind_error {
      Some(error) => (error.clone().into(), Tone::Bad),
      None if !config.endpoint.bind.ip().is_loopback() => {
        ("Other computers on your network can reach it.".into(), Tone::Bad)
      }
      None => ("Only this Mac can reach it.".into(), Tone::Muted),
    };
    ui::row(
      "Address",
      Some(ui::status(text, tone, cx)),
      Input::new(&self.agents.bind_input)
        .aria_label("Address")
        .small()
        .w(px(ui::FIELD_WIDTH)),
    )
  }

  fn token_row(&self, this: &WeakEntity<Self>, cx: &App) -> AnyElement {
    let token = &self.agents.token;
    let copied = self.agents.copied.as_deref() == Some("token");
    let (text, tone) = match (&self.agents.token_note, token) {
      (Some((note, tone)), _) => (SharedString::from(note.clone()), *tone),
      (None, Some(Err(error))) => (format!("Could not read the token: {error}").into(), Tone::Bad),
      (None, None) => ("Reading the token".into(), Tone::Muted),
      (None, Some(Ok(_))) => ("Clients send it with every request.".into(), Tone::Muted),
    };
    let value = token.as_ref().and_then(|token| token.as_ref().ok()).cloned();
    let copy = ui::button("copy-token", if copied { "Copied" } else { "Copy" })
      .w(px(BUTTON_WIDTH))
      .disabled(value.is_none())
      .on_click({
        let this = this.clone();
        move |_, _, cx| {
          if let Some(value) = value.clone() {
            let _ = this.update(cx, |view, cx| view.copy("token".into(), value, cx));
          }
        }
      });
    let rotate = ui::button("rotate-token", "Rotate").w(px(BUTTON_WIDTH)).on_click({
      let this = this.clone();
      move |_, _, cx| {
        let _ = this.update(cx, |view, cx| view.rotate_token(cx));
      }
    });
    ui::row(
      "Token",
      Some(ui::status(text, tone, cx)),
      h_flex().gap_2().child(copy).child(rotate),
    )
  }

  fn harness_row(&self, this: &WeakEntity<Self>, harness: Harness, endpoint: &str, cx: &App) -> AnyElement {
    let token = self
      .agents
      .token
      .as_ref()
      .and_then(|token| token.as_ref().ok())
      .cloned();
    let command = token.map(|token| harness.setup(endpoint, &token));
    let shown = one_line(&harness.setup(endpoint, HIDDEN_TOKEN));
    let id = SharedString::from(format!("copy-{}", harness.id()));
    let copied = self.agents.copied.as_ref() == Some(&id);
    let copy = ui::button(id.clone(), if copied { "Copied" } else { "Copy" })
      .w(px(BUTTON_WIDTH))
      .disabled(command.is_none())
      .on_click({
        let this = this.clone();
        move |_, _, cx| {
          if let Some(command) = command.clone() {
            let _ = this.update(cx, |view, cx| view.copy(id.clone(), command, cx));
          }
        }
      });
    ui::row(
      harness.label(),
      Some(
        v_flex()
          .gap_1()
          .child(
            div()
              .text_xs()
              .font_family(cx.theme().mono_font_family.clone())
              .text_color(cx.theme().foreground)
              .truncate()
              .child(shown),
          )
          .child(ui::help(harness.note(), cx)),
      ),
      copy,
    )
  }
}

/// Saves `program` as the default program when it changed.
fn save_program(model: &Entity<AppModel>, program: Option<String>, cx: &mut App) {
  if program != model.read(cx).config().agents.default_program() {
    model.update(cx, |app, cx| {
      app.edit(|config| config.agents.default_program = program, cx);
    });
  }
}

/// A switch row over one boolean in the config.
#[expect(clippy::too_many_arguments, reason = "one row's id, texts, state, and field")]
fn config_switch(
  model: &Entity<AppModel>,
  id: &'static str,
  title: &'static str,
  detail: &'static str,
  on: bool,
  enabled: bool,
  field: fn(&mut Config) -> &mut bool,
  cx: &App,
) -> AnyElement {
  let model = model.clone();
  ui::row(
    title,
    Some(ui::help(detail, cx)),
    ui::switch(id, title, on, enabled, move |on, cx| {
      model.update(cx, |model, cx| model.edit(|config| *field(config) = on, cx));
    }),
  )
}

/// The address clients use for a server bound to `bind`: an unspecified address is reached on loopback.
fn reachable(bind: SocketAddr) -> SocketAddr {
  match bind {
    SocketAddr::V4(v4) if v4.ip().is_unspecified() => SocketAddr::from((Ipv4Addr::LOCALHOST, v4.port())),
    SocketAddr::V6(v6) if v6.ip().is_unspecified() => SocketAddr::from((Ipv6Addr::LOCALHOST, v6.port())),
    other => other,
  }
}

/// `text` on one line, its runs of white space as single spaces.
fn one_line(text: &str) -> String {
  text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The Default program menu's value for Custom…: never a command, so never saved.
const CUSTOM: &str = "\u{0}custom";

/// The Default program menu: None, the programs found (already sorted and each once), then Custom….
fn program_options(programs: &[String]) -> Vec<(SharedString, SharedString)> {
  std::iter::once((SharedString::default(), SharedString::from("None")))
    .chain(
      programs
        .iter()
        .map(|name| (SharedString::from(name.clone()), SharedString::from(name.clone()))),
    )
    .chain(std::iter::once((
      SharedString::from(CUSTOM),
      SharedString::from("Custom…"),
    )))
    .collect()
}

/// The menu value checked: [`CUSTOM`] while it was picked with no command entered yet, `""` (None) when nothing is
/// saved, else the saved program when it is listed (or while the list loads) and [`CUSTOM`] when it is not.
fn program_choice<'a>(listed: Option<&[String]>, saved: Option<&'a str>, custom: bool) -> &'a str {
  match (saved, listed) {
    _ if custom => CUSTOM,
    (None, _) => "",
    (Some(saved), None) => saved,
    (Some(saved), Some(listed)) if listed.iter().any(|name| name == saved) => saved,
    (Some(_), Some(_)) => CUSTOM,
  }
}

/// What the command field saves: its trimmed text, or the saved program when it was left empty.
fn program_after_commit(text: &str, saved: Option<&str>) -> Option<String> {
  let text = text.trim();
  if text.is_empty() {
    saved.map(str::to_owned)
  } else {
    Some(text.to_owned())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn an_unspecified_bind_is_reached_on_loopback() {
    let any: SocketAddr = "0.0.0.0:3040".parse().unwrap();
    assert_eq!(reachable(any).to_string(), "127.0.0.1:3040");
    let any6: SocketAddr = "[::]:3041".parse().unwrap();
    assert_eq!(reachable(any6).to_string(), "[::1]:3041");
    let lan: SocketAddr = "192.168.1.20:3040".parse().unwrap();
    assert_eq!(reachable(lan), lan);
  }

  #[test]
  fn the_menu_offers_none_the_programs_then_custom_and_never_the_saved_value_itself() {
    let labels = |programs: &[&str]| -> Vec<String> {
      let programs: Vec<String> = programs.iter().map(|program| (*program).to_owned()).collect();
      program_options(&programs)
        .into_iter()
        .map(|(value, label)| {
          if value == CUSTOM {
            label.to_string()
          } else {
            format!("{value}={label}")
          }
        })
        .collect()
    };
    assert_eq!(
      labels(&[]),
      ["=None", "Custom…"],
      "a failed or empty list still offers None and Custom"
    );
    assert_eq!(
      labels(&["codex", "omp"]),
      ["=None", "codex=codex", "omp=omp", "Custom…"]
    );
  }

  #[test]
  fn the_checked_item_is_the_listed_program_none_or_custom() {
    let listed: Vec<String> = vec!["claude".to_owned(), "codex".to_owned()];
    let listed = Some(listed.as_slice());
    assert_eq!(program_choice(listed, Some("codex"), false), "codex");
    assert_eq!(program_choice(listed, Some("codex --no-daemon"), false), CUSTOM);
    assert_eq!(program_choice(listed, None, false), "");
    assert_eq!(
      program_choice(listed, Some("codex"), true),
      CUSTOM,
      "Custom… was just picked"
    );
    assert_eq!(program_choice(listed, None, true), CUSTOM);
    assert_eq!(
      program_choice(None, Some("aider --yes"), false),
      "aider --yes",
      "while the list loads the saved value shows as it is"
    );
  }

  #[test]
  fn an_empty_custom_command_falls_back_to_what_was_saved() {
    assert_eq!(program_after_commit("", Some("claude")).as_deref(), Some("claude"));
    assert_eq!(program_after_commit("   ", None), None);
    assert_eq!(
      program_after_commit("  codex --no-daemon ", Some("claude")).as_deref(),
      Some("codex --no-daemon")
    );
  }
}
