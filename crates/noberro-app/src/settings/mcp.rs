//! Connectors: MCP server settings, JSON import, connection testing, and tool selection.

use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement as _, ParentElement as _, SharedString,
  Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};
use noberro_session::config::{McpKind, McpRoute, McpServerConfig};
use noberro_session::{EditError, ProfileConfig, ProfileId};

use noberro_session::secrets::keys;
use noberro_session::tools::ToolSource as _;
use noberro_session::tools::import::{self, Skipped, header_problem};
use noberro_session::tools::mcp::{DiscoveredTool, McpSource, ToolEffect};

use super::ui::{self, FIELD_WIDTH, Tone};
use super::{SettingsView, navigation};
use crate::platform;

/// Width of a header or variable name next to its value.
const NAME_WIDTH: f32 = 140.0;

/// What Test connection found.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Probe {
  Idle,
  Running,
  Listed(Vec<DiscoveredTool>),
  Failed(String),
}

/// Which tools the editor lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
  All,
  On,
  Off,
}

/// A name and value row: a header (value kept in the keychain) or an environment variable.
struct Pair {
  name: Entity<InputState>,
  value: Entity<InputState>,
}

/// One draft owns its stable keychain identity from creation through testing and persistence.
struct Editor {
  profile: ProfileId,
  original: Option<McpServerConfig>,
  id: String,
  kind: McpKind,
  label: Entity<InputState>,
  url: Entity<InputState>,
  command: Entity<InputState>,
  args: Vec<Entity<InputState>>,
  env: Vec<Pair>,
  headers: Vec<Pair>,
  route: McpRoute,
  /// The tools selected for this Mac.
  enabled_tools: BTreeSet<String>,
  /// The tools approved for the voice provider, all of the server at `hosted_url`.
  hosted_tools: BTreeSet<String>,
  hosted_url: String,
  /// What the saved connector needs before the voice provider gets its tools.
  review: Option<&'static str>,
  all_tools: bool,
  watch_tool: Option<String>,
  probe: Probe,
  search: Entity<InputState>,
  filter: Filter,
  error: Option<String>,
  confirm_delete: bool,
  _search: Subscription,
  _address: Subscription,
  probe_task: Option<Task<()>>,
  approve_task: Option<Task<()>>,
}

impl Editor {
  fn listed(&self) -> &[DiscoveredTool] {
    match &self.probe {
      Probe::Listed(tools) => tools,
      _ => &[],
    }
  }

  /// The listed tools that can be selected.
  fn available(&self) -> impl Iterator<Item = &DiscoveredTool> {
    let watch = self.watch_tool.as_deref().filter(|_| self.route == McpRoute::Local);
    self
      .listed()
      .iter()
      .filter(move |tool| !tool.watch_only && watch != Some(tool.name.as_str()))
  }

  /// The names selected for the current route.
  const fn picks(&self) -> &BTreeSet<String> {
    match self.route {
      McpRoute::Local => &self.enabled_tools,
      McpRoute::Provider => &self.hosted_tools,
    }
  }

  fn selected(&self, tool: &str) -> bool {
    (self.route == McpRoute::Local && self.all_tools) || self.picks().contains(tool)
  }

  fn effect(&self, tool: &str) -> Option<ToolEffect> {
    self
      .available()
      .find(|known| known.name == tool)
      .map(|known| known.effect)
  }

  /// Shows what the server at `url` listed. An approval holds for one server and for a tool it still has.
  fn show_listed(&mut self, url: String, tools: Vec<DiscoveredTool>) {
    if self.hosted_url != url {
      self.hosted_tools.clear();
      self.hosted_url = url;
    }
    self
      .hosted_tools
      .retain(|name| tools.iter().any(|tool| &tool.name == name));
    self.probe = Probe::Listed(tools);
  }

  /// Why the approved tools cannot be saved with `server`: they were approved for another address.
  fn approval_problem(&self, server: &McpServerConfig) -> Option<String> {
    (server.route == McpRoute::Provider
      && !self.hosted_tools.is_empty()
      && server.url.as_deref() != Some(self.hosted_url.as_str()))
    .then(|| "The address changed. Test the connection and choose the tools again.".to_owned())
  }
}

/// The labels an import added and the entries it skipped, or why nothing could be read.
type ImportOutcome = Result<(Vec<String>, Vec<Skipped>), String>;

/// Paste MCP JSON.
struct Import {
  profile: ProfileId,
  text: Entity<TextareaState>,
  /// What the last import did: the labels added and the entries skipped, or why nothing could be read.
  result: Option<ImportOutcome>,
}

/// The page's own state.
#[derive(Default)]
pub struct McpPane {
  editor: Option<Editor>,
  import: Option<Import>,
}

impl McpPane {
  pub(super) const fn pending(&self) -> bool {
    self.editor.is_some() || self.import.is_some()
  }
}

type Headers = BTreeMap<String, String>;

/// An empty field means keep a stored value only while its endpoint and header name are unchanged.
fn checked_headers(
  original: Option<&McpServerConfig>,
  server: &McpServerConfig,
  pairs: Vec<(String, String)>,
) -> Result<Headers, String> {
  if let Some(problem) = header_problem(&pairs) {
    return Err(problem);
  }
  for (name, value) in &pairs {
    let saved_here =
      original.is_some_and(|old| old.id == server.id && old.url == server.url && old.headers.contains(name));
    if value.is_empty() && !saved_here {
      return Err("Enter new header values for this address or remove the blank headers.".into());
    }
  }
  Ok(pairs.into_iter().collect())
}

impl SettingsView {
  fn open_editor(
    &mut self,
    profile: &ProfileId,
    id: Option<&str>,
    kind: McpKind,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    if self.mcp.pending() {
      return;
    }
    let Some(owner) = self.model.read(cx).config().profile(profile) else {
      return;
    };
    let existing = id.and_then(|id| owner.connectors.iter().find(|server| server.id == id).cloned());
    if id.is_some() && existing.is_none() {
      return;
    }
    let server = existing.clone().unwrap_or_else(|| McpServerConfig {
      kind,
      ..McpServerConfig::new()
    });
    let label_input = text_input(&server.label, "home", window, cx);
    let url = text_input(
      server.url.as_deref().unwrap_or_default(),
      "https://example.com/mcp",
      window,
      cx,
    );
    let command = text_input(server.command.as_deref().unwrap_or_default(), "npx", window, cx);
    let args = server.args.iter().map(|arg| text_input(arg, "", window, cx)).collect();
    let env = server
      .env
      .iter()
      .map(|(name, value)| Pair {
        name: text_input(name, "NAME", window, cx),
        value: text_input(value, "value", window, cx),
      })
      .collect();
    let headers = server
      .headers
      .iter()
      .map(|name| Pair {
        name: text_input(name, "Authorization", window, cx),
        value: secret_input(window, cx),
      })
      .collect();
    let search = text_input("", "Search tools", window, cx);
    let search_changed = cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| {
      if matches!(event, InputEvent::Change) {
        cx.notify();
      }
    });
    let address = cx.subscribe_in(&url, window, |view, _, event: &InputEvent, window, cx| {
      if matches!(event, InputEvent::Change)
        && let Some(editor) = &mut view.mcp.editor
      {
        editor.probe_task = None;
        editor.approve_task = None;
        editor.probe = Probe::Idle;
        editor.hosted_tools.clear();
        editor.enabled_tools.clear();
        editor.watch_tool = None;
        editor.all_tools = false;
        for pair in &editor.headers {
          pair.value.update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.notify();
      }
    });
    self.mcp.import = None;
    self.mcp.editor = Some(Editor {
      profile: profile.clone(),
      original: existing,
      id: server.id.clone(),
      kind: server.kind,
      label: label_input,
      url,
      command,
      args,
      env,
      headers,
      route: match server.kind {
        McpKind::Http => server.route,
        McpKind::Stdio => McpRoute::Local,
      },
      hosted_tools: server.hosted_tools().into_iter().collect(),
      hosted_url: server.url.as_deref().unwrap_or_default().trim().to_owned(),
      review: server.hosted_review(),
      // All tools granted to a voice provider does not turn into all tools on this Mac.
      all_tools: server.all_tools && server.hosted_review().is_none(),
      enabled_tools: server.enabled_tools.into_iter().collect(),
      watch_tool: server.watch_tool,
      probe: Probe::Idle,
      search,
      filter: Filter::All,
      error: None,
      confirm_delete: false,
      _search: search_changed,
      _address: address,
      probe_task: None,
      approve_task: None,
    });
    Self::show_connector_sheet(window, cx);
  }

  fn show_connector_sheet(window: &mut Window, cx: &mut Context<Self>) {
    let this = cx.entity();
    window.open_sheet(cx, move |sheet, _, cx| {
      let view = this.read(cx);
      let weak = this.downgrade();
      let sheet = super::editor_sheet(sheet);
      if let Some(editor) = &view.mcp.editor {
        let edit = editor.original.is_some();
        let title = if edit { "Edit connector" } else { "New connector" };
        let actions = editor_actions(editor, &weak, cx);
        sheet
          .title(title)
          .children(editor_page(editor, &weak, cx))
          .footer(super::sheet_footer(actions, cx))
      } else if let Some(panel) = &view.mcp.import {
        sheet
          .title("Import connectors")
          .child(import_group(panel, cx))
          .footer(super::sheet_footer(import_actions(&weak), cx))
      } else {
        sheet
      }
    });
    cx.notify();
  }

  fn add_row(&mut self, what: Row, window: &mut Window, cx: &mut Context<Self>) {
    let Some(editor) = &mut self.mcp.editor else {
      return;
    };
    match what {
      Row::Header => editor.headers.push(Pair {
        name: text_input("", "Authorization", window, cx),
        value: secret_input(window, cx),
      }),
      Row::Arg => editor.args.push(text_input("", "", window, cx)),
      Row::Env => editor.env.push(Pair {
        name: text_input("", "NAME", window, cx),
        value: text_input("", "value", window, cx),
      }),
    }
    cx.notify();
  }

  fn remove_row(&mut self, what: Row, index: usize, cx: &mut Context<Self>) {
    let Some(editor) = &mut self.mcp.editor else {
      return;
    };
    match what {
      Row::Header => drop(editor.headers.try_remove(index)),
      Row::Arg => drop(editor.args.try_remove(index)),
      Row::Env => drop(editor.env.try_remove(index)),
    }
    cx.notify();
  }

  /// The server as the editor has it, with its header values, or what is wrong with it.
  fn edited_server(&self, editor: &Editor, cx: &App) -> Result<(McpServerConfig, BTreeMap<String, String>), String> {
    let config = self.model.read(cx).config();
    let label = value(&editor.label, cx);
    let others = config
      .profile(&editor.profile)
      .ok_or_else(|| EditError::ProfileMissing.to_string())?
      .connectors
      .iter()
      .filter(|server| server.id != editor.id)
      .map(|server| server.label.as_str());
    if let Some(problem) = McpServerConfig::label_problem(&label, others) {
      return Err(problem);
    }
    let mut server = McpServerConfig {
      label,
      enabled: editor.original.as_ref().is_some_and(|server| server.enabled),
      kind: editor.kind,
      id: editor.id.clone(),
      watch_tool: editor.watch_tool.clone(),
      ..McpServerConfig::default()
    };
    let mut header_values = BTreeMap::new();
    match editor.kind {
      McpKind::Http => {
        let url = value(&editor.url, cx);
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) || !url.contains("://") || url.len() < 9 {
          return Err("Enter the server's http:// or https:// address.".to_owned());
        }
        let pairs: Vec<(String, String)> = editor
          .headers
          .iter()
          .map(|pair| (value(&pair.name, cx), value(&pair.value, cx)))
          .filter(|(name, value)| !name.is_empty() || !value.is_empty())
          .collect();
        server.url = Some(url);
        server.route = editor.route;
        header_values = checked_headers(editor.original.as_ref(), &server, pairs)?;
        server.headers = header_values.keys().cloned().collect();
      }
      McpKind::Stdio => {
        let command = value(&editor.command, cx);
        if command.is_empty() {
          return Err("Enter the command that starts the server.".to_owned());
        }
        server.command = Some(command);
        server.args = editor
          .args
          .iter()
          .map(|arg| value(arg, cx))
          .filter(|arg| !arg.is_empty())
          .collect();
        for pair in &editor.env {
          let (name, value) = (value(&pair.name, cx), value(&pair.value, cx));
          if name.is_empty() && value.is_empty() {
            continue;
          }
          if name.is_empty() || name.contains('=') {
            return Err("Each environment variable needs a name without =.".to_owned());
          }
          server.env.insert(name, value);
        }
      }
    }
    match server.route {
      McpRoute::Local => {
        server.enabled_tools = editor.enabled_tools.iter().cloned().collect();
        server.all_tools = editor.all_tools;
      }
      McpRoute::Provider => {
        server.enabled_tools = editor.hosted_tools.iter().cloned().collect();
        server.hosted_approved.clone_from(&server.enabled_tools);
      }
    }
    Ok((server, header_values))
  }

  fn submit_editor(&mut self, delete: bool, window: &mut Window, cx: &mut Context<Self>) {
    let Some(editor) = &self.mcp.editor else { return };
    let result = if delete {
      let Some(original) = &editor.original else { return };
      self.model.update(cx, |model, cx| {
        model.edit_credentials(
          |config, edits| {
            let profile = config.profile(&editor.profile).ok_or(EditError::ProfileMissing)?;
            if !profile.connectors.contains(original) {
              return Err(EditError::Invalid(
                "This connector changed in the file. Reopen it before deleting it.".into(),
              ));
            }
            config.delete_connector(&editor.profile, &editor.id, edits)
          },
          cx,
        )
      })
    } else {
      self.edited_server(editor, cx).and_then(|(server, headers)| {
        if let Some(problem) = editor.approval_problem(&server) {
          return Err(problem);
        }
        self.model.update(cx, |model, cx| {
          model.edit_credentials(
            |config, edits| config.put_connector(&editor.profile, editor.original.as_ref(), server, headers, edits),
            cx,
          )
        })
      })
    };
    match result {
      Ok(()) => {
        self.mcp.editor = None;
        self.error = None;
        window.close_sheet(cx);
      }
      Err(message) => {
        if let Some(editor) = &mut self.mcp.editor {
          editor.error = Some(message);
        }
      }
    }
    cx.notify();
  }

  /// Discover the full catalog from this computer without changing the connector or its tool selection.
  fn test_connection(&mut self, cx: &mut Context<Self>) {
    self.model.update(cx, crate::app::AppModel::follow_file);
    let Some(editor) = &self.mcp.editor else {
      return;
    };
    let edited = if let Some(original) = &editor.original
      && !self
        .model
        .read(cx)
        .config()
        .profile(&editor.profile)
        .is_some_and(|profile| profile.connectors.contains(original))
    {
      Err("The connector changed in the file. Reopen it before testing.".to_owned())
    } else {
      self.edited_server(editor, cx)
    };
    let Some(editor) = &mut self.mcp.editor else {
      return;
    };
    let (server, headers) = match edited {
      Ok(edited) => edited,
      Err(problem) => {
        editor.probe = Probe::Failed(problem);
        cx.notify();
        return;
      }
    };
    editor.probe = Probe::Running;
    let url = server.url.clone().unwrap_or_default();
    let controller = self.model.read(cx).controller();
    let secrets = controller.secrets();
    let id = server.id.clone();
    let load = controller.spawn_blocking(move || {
      let mut headers = headers;
      for (name, value) in &mut headers {
        if value.is_empty() {
          *value = secrets
            .get(&keys::mcp_header(&id, name))
            .ok_or_else(|| format!("Enter a value for {name}."))?;
        }
      }
      Ok::<_, String>(headers)
    });
    let listing = controller.spawn(async move {
      let headers = load
        .await
        .map_err(|_| "Could not read the headers from Keychain.".to_owned())??;

      let source = McpSource::new(server, headers);
      let tools = source.discover().await;
      source.close().await;
      drop(source);
      tools
    });
    editor.probe_task = Some(cx.spawn(async move |this, cx| {
      let listing = listing
        .await
        .map_err(|error| error.to_string())
        .and_then(|listing| listing);
      let _ = this.update(cx, |view, cx| {
        if let Some(editor) = &mut view.mcp.editor {
          match listing {
            Ok(tools) => editor.show_listed(url, tools),
            Err(error) => editor.probe = Probe::Failed(error),
          }
        }
        cx.notify();
      });
    }));
    cx.notify();
  }

  /// Selects a tool for the current route. The voice provider calls its tools without Noberro in between, so one that
  /// does not plainly read is only selected there after the person confirms it.
  fn set_tool_shown(&mut self, tool: &str, shown: bool, cx: &mut Context<Self>) {
    let Some(editor) = &mut self.mcp.editor else {
      return;
    };
    match (editor.route, editor.effect(tool)) {
      (McpRoute::Local, _) if shown => {
        editor.enabled_tools.insert(tool.to_owned());
      }
      (McpRoute::Local, _) => {
        editor.enabled_tools.remove(tool);
      }
      (McpRoute::Provider, _) if !shown => {
        editor.hosted_tools.remove(tool);
      }
      (McpRoute::Provider, Some(ToolEffect::Reads)) => {
        editor.hosted_tools.insert(tool.to_owned());
      }
      (McpRoute::Provider, Some(effect)) => {
        let url = editor.hosted_url.clone();
        editor.approve_task = Some(Self::approve_hosted(tool.to_owned(), effect, url, cx));
      }
      (McpRoute::Provider, None) => {}
    }
    cx.notify();
  }

  /// Asks before the voice provider may call `tool` of the server at `url` on its own.
  fn approve_hosted(tool: String, effect: ToolEffect, url: String, cx: &Context<Self>) -> Task<()> {
    // The alert runs a nested event loop: ask from a task, outside this update.
    cx.spawn(async move |this, cx| {
      let detail = format!(
        "{} The provider calls it from its own cloud, so Noberro can't check or stop a call. To keep calls on this \
Mac, set Connects from to This Mac.",
        effect_note(effect)
      );
      if !platform::confirm(
        &format!("Let the voice provider use {tool} on its own?"),
        &detail,
        "Allow",
        "Cancel",
      ) {
        return;
      }
      let _ = this.update(cx, |view, cx| {
        // The answer is about the tool that was shown, not one a newer test found under its name.
        if let Some(editor) = &mut view.mcp.editor
          && editor.hosted_url == url
          && editor.effect(&tool) == Some(effect)
        {
          editor.hosted_tools.insert(tool);
          cx.notify();
        }
      });
    })
  }

  fn open_import(&mut self, profile: ProfileId, window: &mut Window, cx: &mut Context<Self>) {
    let text = cx.new(|cx| {
      TextareaState::new(window, cx)
        .rows(8)
        .placeholder("{\"mcpServers\": {\"home\": {\"url\": \"https://example.com/mcp\"}}}")
    });
    text.update(cx, |input, cx| input.focus(window, cx));
    self.mcp.editor = None;
    self.mcp.import = Some(Import {
      profile,
      text,
      result: None,
    });
    Self::show_connector_sheet(window, cx);
  }

  /// Reads the pasted JSON, adds every server it can, and says why the others were skipped. Labels follow the same
  /// rules as the editor: a name that cannot be a label, or one already taken, is skipped.
  fn run_import(&mut self, cx: &mut Context<Self>) {
    let Some(panel) = &mut self.mcp.import else {
      return;
    };
    let text = panel.text.read(cx).value().to_string();
    let imported = match import::parse(&text) {
      Ok(imported) => imported,
      Err(error) => {
        panel.result = Some(Err(error.to_string()));
        cx.notify();
        return;
      }
    };
    let Some(profile) = self.model.read(cx).config().profile(&panel.profile) else {
      panel.result = Some(Err(EditError::ProfileMissing.to_string()));
      cx.notify();
      return;
    };
    let mut taken: Vec<String> = profile.connectors.iter().map(|server| server.label.clone()).collect();
    let mut skipped = imported.skipped;
    let mut accepted = Vec::new();
    for server in imported.servers {
      if let Some(problem) = McpServerConfig::label_problem(&server.config.label, taken.iter().map(String::as_str)) {
        skipped.push(Skipped {
          name: server.config.label.clone(),
          reason: problem,
        });
      } else {
        taken.push(server.config.label.clone());
        accepted.push(server);
      }
    }
    if accepted.is_empty() {
      panel.result = Some(Ok((Vec::new(), skipped)));
      cx.notify();
      return;
    }
    let added = self.model.update(cx, |model, cx| {
      model.edit_credentials(
        |config, edits| {
          let mut added = Vec::with_capacity(accepted.len());
          for server in accepted {
            added.push(server.config.label.clone());
            config.put_connector(&panel.profile, None, server.config, server.header_values, edits)?;
          }
          Ok(added)
        },
        cx,
      )
    });
    panel.result = Some(added.map(|added| (added, skipped)));
    cx.notify();
  }

  pub(super) fn mcp_page(&self, profile: &ProfileConfig, cx: &Context<Self>) -> Vec<Div> {
    let id = profile.id.clone();
    let configure = navigation::configure_target(profile).map(|target| {
      ui::button("configure-herdr", "Configure").on_click(cx.listener(move |view, _, window, cx| {
        view.show(target.clone(), window, cx);
      }))
    });
    let this = cx.weak_entity();
    let herdr = ui::switch("herdr", "Herdr", profile.herdr.enabled, true, move |enabled, cx| {
      let _ = this.update(cx, |view, cx| {
        view.save(
          "Herdr",
          |config| {
            config.profile_mut(&id)?.herdr.enabled = enabled;
            Ok(())
          },
          cx,
        );
      });
    });
    let id = profile.id.clone();
    let built_in = vec![
      self.setting(
        "Herdr",
        "List, read, start and message coding agents.",
        h_flex()
          .items_center()
          .gap_3()
          .child(h_flex().w(px(112.0)).justify_end().children(configure))
          .child(herdr),
        cx,
      ),
      self.toggle(
        "Screen",
        "Let the assistant see your screen when you ask.",
        (profile.screen, true),
        move |config, on| {
          config.profile_mut(&id)?.screen = on;
          Ok(())
        },
        cx,
      ),
    ];
    vec![
      ui::group("Built in", None, built_in, cx),
      self.connector_list(profile, cx),
    ]
  }

  pub(super) fn resume_connector(cx: &Context<Self>) -> Button {
    ui::button("resume-connector", "Resume editing").on_click(cx.listener(|_, _, window, cx| {
      Self::show_connector_sheet(window, cx);
    }))
  }

  fn connector_list(&self, profile: &ProfileConfig, cx: &Context<Self>) -> Div {
    let owner = profile.id.clone();
    let this = cx.weak_entity();
    let add = if self.mcp.pending() {
      Self::resume_connector(cx).into_any_element()
    } else {
      ui::button("add-connector", "Add")
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
          [
            ("HTTP", Some(McpKind::Http)),
            ("Command", Some(McpKind::Stdio)),
            ("Paste JSON", None),
          ]
          .into_iter()
          .fold(menu, |menu, (label, kind)| {
            let this = this.clone();
            let owner = owner.clone();
            menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
              let _ = this.update(cx, |view, cx| match kind {
                Some(kind) => view.open_editor(&owner, None, kind, window, cx),
                None => view.open_import(owner.clone(), window, cx),
              });
            }))
          })
        })
        .into_any_element()
    };
    let header = h_flex()
      .items_center()
      .justify_between()
      .w_full()
      .child(ui::section_title("Your connectors", cx))
      .child(add);
    let mut rows = Vec::new();
    for server in &profile.connectors {
      let owner = profile.id.clone();
      let id = server.id.clone();
      let kind = server.kind;
      let edit = ui::button(SharedString::from(format!("edit-{id}")), "Edit")
        .accessibility_label(format!("Edit {}", server.label))
        .disabled(self.mcp.pending())
        .on_click(cx.listener(move |view, _, window, cx| view.open_editor(&owner, Some(&id), kind, window, cx)));
      let owner = profile.id.clone();
      let id = server.id.clone();
      let this = cx.weak_entity();
      let enabled = ui::switch(
        SharedString::from(format!("enabled-{id}")),
        server.label.clone(),
        server.enabled,
        !self.mcp.pending(),
        move |enabled, cx| {
          let _ = this.update(cx, |view, cx| {
            view.save(&id, |config| config.set_connector_enabled(&owner, &id, enabled), cx);
          });
        },
      );
      let summary = match server.kind {
        McpKind::Http => server.url.as_deref(),
        McpKind::Stdio => server.command.as_deref(),
      };
      rows.push(ui::row_with_error(
        server.label.clone(),
        Some(ui::help(summary.unwrap_or_default().to_owned(), cx)),
        h_flex().items_center().gap_3().child(edit).child(enabled),
        self.problem(&server.id, cx),
      ));
    }
    if rows.is_empty() {
      rows.push(ui::note_row("No connectors added.", cx));
    }
    v_flex()
      .flex_none()
      .w_full()
      .child(header)
      .child(ui::group("", None, rows, cx))
  }
}

fn editor_page(editor: &Editor, this: &WeakEntity<SettingsView>, cx: &App) -> Vec<Div> {
  let mut rows = vec![label_row(editor, cx)];
  match editor.kind {
    McpKind::Http => {
      rows.push(field_row(
        "Address",
        "The server's Streamable HTTP address.",
        &editor.url,
        cx,
      ));
      rows.push(route_row(editor.route, this, cx));
      rows.push(pairs_block(
        "Headers",
        "Leave values blank to keep saved headers at this address.",
        &editor.headers,
        Row::Header,
        "Add header",
        this,
        cx,
      ));
    }
    McpKind::Stdio => {
      rows.push(field_row(
        "Command",
        "The program that starts the server.",
        &editor.command,
        cx,
      ));
      rows.push(args_block(&editor.args, this, cx));
      rows.push(pairs_block(
        "Environment",
        "Variables set for the command.",
        &editor.env,
        Row::Env,
        "Add variable",
        this,
        cx,
      ));
    }
  }
  vec![ui::group("", None, rows, cx), tools_group(editor, this, cx)]
}

/// Which list of rows an action is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
  Header,
  Arg,
  Env,
}

fn text_input(
  value: &str,
  placeholder: &str,
  window: &mut Window,
  cx: &mut Context<SettingsView>,
) -> Entity<InputState> {
  let value = value.to_owned();
  let placeholder = placeholder.to_owned();
  cx.new(|cx| {
    InputState::new(window, cx)
      .placeholder(placeholder)
      .default_value(value)
  })
}

fn secret_input(window: &mut Window, cx: &mut Context<SettingsView>) -> Entity<InputState> {
  cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Value"))
}

fn value(input: &Entity<InputState>, cx: &App) -> String {
  input.read(cx).value().trim().to_owned()
}

fn label_row(editor: &Editor, cx: &App) -> AnyElement {
  let label = value(&editor.label, cx);
  let hint: SharedString = if label.is_empty() {
    "Letters, digits, - and _ only.".into()
  } else {
    format!("The assistant sees its tools as {label}__tool.").into()
  };
  ui::row(
    "Label",
    Some(ui::status(hint, Tone::Muted, cx)),
    Input::new(&editor.label).aria_label("Label").w(px(FIELD_WIDTH)),
  )
}

fn field_row(title: &'static str, hint: &'static str, input: &Entity<InputState>, cx: &App) -> AnyElement {
  ui::row(
    title,
    Some(ui::help(hint, cx)),
    Input::new(input).aria_label(title).w(px(FIELD_WIDTH)),
  )
}

fn route_row(route: McpRoute, this: &WeakEntity<SettingsView>, cx: &App) -> AnyElement {
  let this = this.clone();
  ui::row(
    "Connects from",
    Some(ui::help(
      match route {
        McpRoute::Local => "This Mac calls the selected tools.",
        McpRoute::Provider => "The voice provider calls these tools directly.",
      },
      cx,
    )),
    ui::segmented(
      "route",
      &[("This Mac", McpRoute::Local), ("Voice provider", McpRoute::Provider)],
      route,
      move |value, cx| {
        let _ = this.update(cx, |view, cx| {
          if let Some(editor) = &mut view.mcp.editor {
            editor.route = value;
            cx.notify();
          }
        });
      },
      cx,
    ),
  )
}
fn remove_button(id: SharedString, what: Row, index: usize, this: &WeakEntity<SettingsView>) -> Button {
  let this = this.clone();
  ui::button(id, "Remove").on_click(move |_, _, cx| {
    let _ = this.update(cx, |view, cx| view.remove_row(what, index, cx));
  })
}

fn add_button(id: SharedString, label: &'static str, what: Row, this: &WeakEntity<SettingsView>) -> AnyElement {
  let this = this.clone();
  ui::button(id, label)
    .on_click(move |_, window, cx| {
      let _ = this.update(cx, |view, cx| view.add_row(what, window, cx));
    })
    .into_any_element()
}

#[expect(clippy::too_many_arguments, reason = "one block's texts, rows, and actions")]
fn pairs_block(
  title: &'static str,
  hint: &'static str,
  pairs: &[Pair],
  what: Row,
  add_label: &'static str,
  this: &WeakEntity<SettingsView>,
  cx: &App,
) -> AnyElement {
  ui::block(
    title,
    Some(ui::help(hint, cx)),
    Some(add_button(format!("add-{title}").into(), add_label, what, this)),
    v_flex().gap_2().children(pairs.iter().enumerate().map(|(index, pair)| {
      h_flex()
        .gap_2()
        .items_center()
        .child(Input::new(&pair.name).aria_label("Name").w(px(NAME_WIDTH)))
        .child(
          div().flex_1().min_w_0().child(
            Input::new(&pair.value)
              .aria_label("Value")
              .mask_toggle_if(what == Row::Header),
          ),
        )
        .child(remove_button(
          format!("remove-{title}-{index}").into(),
          what,
          index,
          this,
        ))
    })),
  )
}

fn args_block(args: &[Entity<InputState>], this: &WeakEntity<SettingsView>, cx: &App) -> AnyElement {
  ui::block(
    "Arguments",
    Some(ui::help("One per row, passed as they are.", cx)),
    Some(add_button("add-arg".into(), "Add argument", Row::Arg, this)),
    v_flex().gap_2().children(args.iter().enumerate().map(|(index, arg)| {
      h_flex()
        .gap_2()
        .items_center()
        .child(div().flex_1().min_w_0().child(Input::new(arg).aria_label("Argument")))
        .child(remove_button(
          format!("remove-arg-{index}").into(),
          Row::Arg,
          index,
          this,
        ))
    })),
  )
}

fn editor_actions(editor: &Editor, this: &WeakEntity<SettingsView>, cx: &App) -> Div {
  let mut actions = h_flex().items_center().gap_2();
  if editor.original.is_some() {
    let this = this.clone();
    actions = actions.child(
      Button::new("delete-connector")
        .danger()
        .label(if editor.confirm_delete {
          "Confirm deletion"
        } else {
          "Delete"
        })
        .on_click(move |_, window, cx| {
          let _ = this.update(cx, |view, cx| {
            if let Some(editor) = &mut view.mcp.editor {
              if editor.confirm_delete {
                view.submit_editor(true, window, cx);
              } else {
                editor.confirm_delete = true;
                cx.notify();
              }
            }
          });
        }),
    );
  }
  let discard = this.clone();
  let apply = this.clone();
  let label = if editor.original.is_some() {
    "Update connector"
  } else {
    "Add connector"
  };
  actions = actions
    .child(div().flex_1())
    .child(
      ui::button("discard-connector", "Discard").on_click(move |_, window, cx| {
        let _ = discard.update(cx, |view, cx| {
          view.mcp.editor = None;
          view.error = None;
          window.close_sheet(cx);
          cx.notify();
        });
      }),
    )
    .child(
      Button::new("apply-connector")
        .primary()
        .label(label)
        .on_click(move |_, window, cx| {
          let _ = apply.update(cx, |view, cx| view.submit_editor(false, window, cx));
        }),
    );
  v_flex()
    .w_full()
    .child(ui::status(editor.error.clone().unwrap_or_default(), Tone::Bad, cx))
    .child(actions)
}

/// A voice provider never gets all tools, so its switch stays off and the help says why.
fn all_tools_row(editor: &Editor, this: &WeakEntity<SettingsView>, cx: &App) -> AnyElement {
  let local = editor.route == McpRoute::Local;
  let hint: SharedString = match (editor.route, editor.review) {
    (McpRoute::Local, _) => {
      "Include tools added later, except the watch tool. Turn off to use your individual selections.".into()
    }
    (McpRoute::Provider, Some(review)) => format!("{review}.").into(),
    (McpRoute::Provider, None) => {
      "Not available for a voice provider. It only gets the tools you turn on below, never ones added later.".into()
    }
  };
  let this = this.clone();
  ui::row(
    "All tools",
    Some(ui::help(hint, cx)),
    ui::switch(
      "all-tools",
      "All tools",
      local && editor.all_tools,
      local,
      move |on, cx| {
        let _ = this.update(cx, |view, cx| {
          if let Some(editor) = &mut view.mcp.editor {
            editor.all_tools = on;
            cx.notify();
          }
        });
      },
    ),
  )
}

fn connection_row(editor: &Editor, this: &WeakEntity<SettingsView>, cx: &App) -> AnyElement {
  let (text, tone): (SharedString, Tone) = match &editor.probe {
    Probe::Idle => ("Test from this Mac without changing your settings.".into(), Tone::Muted),
    Probe::Running => ("Connecting".into(), Tone::Muted),
    Probe::Listed(_) => {
      let total = editor.available().count();
      let on = editor.available().filter(|tool| editor.selected(&tool.name)).count();
      (
        format!("Connected from this Mac. Tools selected: {on} of {total}.").into(),
        Tone::Good,
      )
    }
    Probe::Failed(error) => (format!("Could not connect: {error}").into(), Tone::Bad),
  };
  let this = this.clone();
  let connect = ui::button("mcp-test", "Test connection")
    .disabled(editor.probe == Probe::Running)
    .on_click(move |_, _, cx| {
      let _ = this.update(cx, SettingsView::test_connection);
    });
  ui::row("Connection", Some(ui::status(text, tone, cx)), connect)
}

fn tools_group(editor: &Editor, this: &WeakEntity<SettingsView>, cx: &App) -> Div {
  let listed = editor.listed();
  let mut rows = vec![connection_row(editor, this, cx), all_tools_row(editor, this, cx)];
  if editor.route == McpRoute::Local {
    rows.push(watch_row(editor, listed, this, cx));
  }
  if !listed.is_empty() {
    rows.push(filter_row(editor, this, cx));
    let tools = tool_rows(editor, this, cx);
    if tools.is_empty() {
      rows.push(ui::note_row("No tools match.", cx));
    }
    rows.extend(tools);
  } else if matches!(editor.probe, Probe::Listed(_)) {
    rows.push(ui::note_row("The server listed no tools.", cx));
  } else {
    rows.push(ui::note_row(selection_line(editor), cx));
  }
  ui::group("Tools", None, rows, cx)
}

/// The individual selection while no tools are listed.
fn selection_line(editor: &Editor) -> String {
  let watch = editor.watch_tool.as_deref().filter(|_| editor.route == McpRoute::Local);
  let names = editor
    .picks()
    .iter()
    .map(String::as_str)
    .filter(|name| Some(*name) != watch)
    .collect::<Vec<_>>();
  if names.is_empty() {
    "Test the connection to choose individual tools.".to_owned()
  } else {
    format!(
      "Individual selection: {}. Test the connection to make changes.",
      names.join(", ")
    )
  }
}

/// The tools that match the search and the filter, the ones that only read apart from the rest.
fn tool_rows(editor: &Editor, this: &WeakEntity<SettingsView>, cx: &App) -> Vec<AnyElement> {
  let query = editor.search.read(cx).value().to_lowercase();
  let matches = |tool: &DiscoveredTool| {
    let shown = match editor.filter {
      Filter::All => true,
      Filter::On => editor.selected(&tool.name),
      Filter::Off => !editor.selected(&tool.name),
    };
    shown && (tool.name.to_lowercase().contains(&query) || tool.description.to_lowercase().contains(&query))
  };
  let mut rows = Vec::new();
  for (heading, reads) in [("Read-only tools", true), ("Tools that may change things", false)] {
    let mut tools = editor
      .available()
      .filter(|tool| (tool.effect == ToolEffect::Reads) == reads && matches(tool))
      .peekable();
    if tools.peek().is_some() {
      rows.push(ui::note_row(heading, cx));
    }
    rows.extend(tools.map(|tool| tool_row(tool, editor, this, cx)));
  }
  rows
}

/// What a call can do, as the server describes it.
const fn effect_note(effect: ToolEffect) -> &'static str {
  match effect {
    ToolEffect::Reads => "Only reads.",
    ToolEffect::Unknown => "The server doesn't say if this tool changes anything.",
    ToolEffect::Writes => "This tool changes things.",
    ToolEffect::Destroys => "This tool may delete or overwrite things.",
  }
}

/// The switch shows the effective selection. All tools locks it without overwriting individual choices.
fn tool_row(tool: &DiscoveredTool, editor: &Editor, this: &WeakEntity<SettingsView>, cx: &App) -> AnyElement {
  let switch = {
    let this = this.clone();
    let name = tool.name.clone();
    ui::switch(
      SharedString::from(format!("tool-{name}")),
      format!("Offer {name}"),
      editor.selected(&name),
      editor.route == McpRoute::Provider || !editor.all_tools,
      move |shown, cx| {
        let _ = this.update(cx, |view, cx| view.set_tool_shown(&name, shown, cx));
      },
    )
  };
  let detail = format!("{} {}", effect_note(tool.effect), one_line(&tool.description));
  h_flex()
    .w_full()
    .py_3p5()
    .gap_5()
    .items_center()
    .child(
      v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(
          div()
            .text_sm()
            .font_family(cx.theme().mono_font_family.clone())
            .truncate()
            .child(tool.name.clone()),
        )
        .child(ui::status(detail, Tone::Muted, cx)),
    )
    .child(switch)
    .into_any_element()
}

fn filter_row(editor: &Editor, this: &WeakEntity<SettingsView>, cx: &App) -> AnyElement {
  let search = h_flex().w_full().py_3p5().gap_3().items_center().child(
    div()
      .flex_1()
      .min_w_0()
      .child(Input::new(&editor.search).aria_label("Search tools")),
  );
  let this = this.clone();
  search
    .child(ui::segmented(
      "filter",
      &[("All", Filter::All), ("On", Filter::On), ("Off", Filter::Off)],
      editor.filter,
      move |value, cx| {
        let _ = this.update(cx, |view, cx| {
          if let Some(editor) = &mut view.mcp.editor {
            editor.filter = value;
            cx.notify();
          }
        });
      },
      cx,
    ))
    .into_any_element()
}

fn watch_row(editor: &Editor, listed: &[DiscoveredTool], this: &WeakEntity<SettingsView>, cx: &App) -> AnyElement {
  let mut options: Vec<(SharedString, SharedString)> = vec![(SharedString::default(), "None".into())];
  options.extend(
    listed
      .iter()
      .map(|tool| (tool.name.clone().into(), tool.name.clone().into())),
  );
  if let Some(current) = &editor.watch_tool
    && !listed.iter().any(|tool| &tool.name == current)
  {
    options.push((current.clone().into(), current.clone().into()));
  }
  let this = this.clone();
  ui::row(
    "Watch tool",
    Some(ui::help(
      "Check for updates in the background. Not offered to the assistant.",
      cx,
    )),
    ui::menu(
      "watch-tool",
      "Watch tool",
      options,
      editor.watch_tool.as_deref().unwrap_or_default(),
      move |name, _, cx| {
        let _ = this.update(cx, |view, cx| {
          if let Some(editor) = &mut view.mcp.editor {
            editor.watch_tool = (!name.is_empty()).then(|| name.to_string());
            cx.notify();
          }
        });
      },
    ),
  )
}

fn import_group(panel: &Import, cx: &App) -> Div {
  let (line, tone): (SharedString, Tone) = match &panel.result {
    None => (
      "Imported connectors and tools start off. Header values go to the keychain.".into(),
      Tone::Muted,
    ),
    Some(Err(error)) => (error.clone().into(), Tone::Bad),
    Some(Ok((added, _))) if added.is_empty() => ("No connectors added.".into(), Tone::Bad),
    Some(Ok((added, _))) => (format!("Added {}.", added.join(", ")).into(), Tone::Good),
  };
  let skipped: Vec<Skipped> = match &panel.result {
    Some(Ok((_, skipped))) => skipped.clone(),
    _ => Vec::new(),
  };
  ui::group(
    "Paste JSON",
    None,
    vec![ui::block(
      "MCP JSON",
      Some(ui::status(line, tone, cx)),
      None,
      v_flex()
        .gap_1()
        .pb_1()
        .child(
          div()
            .text_sm()
            .font_family(cx.theme().mono_font_family.clone())
            .child(Textarea::new(&panel.text).aria_label("MCP JSON").h(px(160.0))),
        )
        .children(skipped.into_iter().map(|skip| {
          div()
            .text_xs()
            .text_color(cx.theme().danger)
            .child(format!("Skipped {}: {}", skip.name, skip.reason))
        })),
    )],
    cx,
  )
}

fn import_actions(this: &WeakEntity<SettingsView>) -> Div {
  let close = {
    let this = this.clone();
    ui::button("import-close", "Close").on_click(move |_, window, cx| {
      let _ = this.update(cx, |view, cx| {
        view.mcp.import = None;
        view.error = None;
        window.close_sheet(cx);
        cx.notify();
      });
    })
  };
  let run = {
    let this = this.clone();
    Button::new("import-run")
      .label("Add connectors")
      .primary()
      .on_click(move |_, _, cx| {
        let _ = this.update(cx, SettingsView::run_import);
      })
  };
  h_flex().gap_2().child(close).child(run)
}

/// `text` on one line.
fn one_line(text: &str) -> String {
  text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Shows the value's reveal toggle only for secret rows.
trait MaskToggleIf {
  fn mask_toggle_if(self, on: bool) -> Self;
}

impl MaskToggleIf for Input {
  fn mask_toggle_if(self, on: bool) -> Self {
    if on { self.mask_toggle() } else { self }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use noberro_session::secrets::{CredentialEdits, MemorySecrets, Secrets as _};
  use noberro_session::{Config, Preset};

  fn studio() -> McpServerConfig {
    McpServerConfig {
      label: "studio".into(),
      url: Some("https://studio.example.com/mcp".into()),
      headers: vec!["Authorization".into()],
      enabled_tools: vec!["list_projects".into()],
      ..McpServerConfig::new()
    }
  }

  #[test]
  fn sheet_saves_address_credentials_and_grants_only_for_its_profile() {
    let mut config = Config::default();
    let owner = config.add_profile(Preset::General).unwrap();
    let original = studio();
    let secrets = MemorySecrets::new();
    let slot = keys::mcp_header(&original.id, "Authorization");
    let mut edits = CredentialEdits::default();
    let initial = Headers::from([("Authorization".into(), "first".into())]);
    config
      .put_connector(&owner, None, original.clone(), initial, &mut edits)
      .unwrap();
    edits.commit(&secrets, || Ok(())).unwrap();
    assert_eq!(config.active().unwrap().connectors, []);
    let mut edited = original.clone();
    edited.label = "projects".into();
    edited.url = Some("https://projects.example.com/mcp".into());
    edited.enabled_tools = vec!["list_folders".into()];
    let headers = |value: &str| checked_headers(Some(&original), &edited, vec![("Authorization".into(), value.into())]);
    assert!(headers("").is_err());
    for fail in [true, false] {
      let mut candidate = config.clone();
      let mut edits = CredentialEdits::default();
      candidate
        .put_connector(
          &owner,
          Some(&original),
          edited.clone(),
          headers("second").unwrap(),
          &mut edits,
        )
        .unwrap();
      let result = edits.commit(&secrets, || {
        assert!(matches!(secrets.get(&slot).as_deref(), Some("second")));
        if fail {
          return Err("Could not save.".into());
        }
        config = candidate;
        Ok(())
      });
      assert_eq!(result.is_err(), fail);
      let saved = config.profile(&owner).unwrap().connectors.first().unwrap();
      assert_eq!(saved, if fail { &original } else { &edited });
      assert!(
        secrets
          .get(&slot)
          .is_some_and(|value| value == if fail { "first" } else { "second" })
      );
      assert_eq!(config.active().unwrap().connectors, []);
    }
  }

  #[test]
  fn rename_keeps_credentials_and_rejects_stale_updates() {
    let mut config = Config::default();
    let owner = config.active().unwrap().id.clone();
    let original = studio();
    let slot = keys::mcp_header(&original.id, "Authorization");
    let secrets = MemorySecrets::new();
    let mut edits = CredentialEdits::default();
    let initial = Headers::from([("Authorization".into(), "first".into())]);
    config
      .put_connector(&owner, None, original.clone(), initial, &mut edits)
      .unwrap();
    edits.commit(&secrets, || Ok(())).unwrap();
    let mut renamed = original.clone();
    renamed.label = "projects".into();
    let keep = checked_headers(Some(&original), &renamed, vec![("Authorization".into(), String::new())]).unwrap();
    let mut edits = CredentialEdits::default();
    config
      .put_connector(&owner, Some(&original), renamed.clone(), keep, &mut edits)
      .unwrap();
    edits.commit(&secrets, || Ok(())).unwrap();
    let mut edits = CredentialEdits::default();
    let replacement = Headers::from([("Authorization".into(), "second".into())]);
    assert!(
      config
        .put_connector(&owner, Some(&original), original.clone(), replacement, &mut edits)
        .is_err()
    );
    assert_eq!(config.active().unwrap().connectors, [renamed]);
    assert!(matches!(secrets.get(&slot).as_deref(), Some("first")));
  }
}
