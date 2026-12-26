//! Connectors: MCP server settings, JSON import, connection testing, and tool selection.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::{
  AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement as _, ParentElement as _, SharedString,
  Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};
use noberro_session::Config;
use noberro_session::config::{McpKind, McpRoute, McpServerConfig};
use noberro_session::provider::{self, ProviderInfo};
use noberro_session::secrets::{Secrets, keys};
use noberro_session::tools::ToolSource as _;
use noberro_session::tools::import::{self, Skipped, header_problem};
use noberro_session::tools::mcp::{DiscoveredTool, McpSource, ToolEffect};

use super::SettingsView;
use super::ui::{self, FIELD_WIDTH, Tone};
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

/// The server being added or edited. Nothing is saved until Save.
struct Editor {
  /// The label of the server being edited; `None` for a new one.
  original: Option<String>,
  kind: McpKind,
  label: Entity<InputState>,
  url: Entity<InputState>,
  command: Entity<InputState>,
  args: Vec<Entity<InputState>>,
  env: Vec<Pair>,
  headers: Vec<Pair>,
  /// The header names stored before editing, whose secrets go when they are removed or the label changes.
  stored_headers: Vec<String>,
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
  saving: bool,
  confirm_delete: bool,
  _search: Subscription,
  load_task: Option<Task<()>>,
  probe_task: Option<Task<()>>,
  approve_task: Option<Task<()>>,
  save_task: Option<Task<()>>,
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
  text: Entity<TextareaState>,
  /// What the last import did: the labels added and the entries skipped, or why nothing could be read.
  result: Option<ImportOutcome>,
  task: Option<Task<()>>,
}

/// The page's own state.
#[derive(Default)]
pub struct McpPane {
  editor: Option<Editor>,
  import: Option<Import>,
  /// What the last list action did.
  notice: Option<(String, Tone)>,
}

impl SettingsView {
  fn open_editor(&mut self, label: Option<&str>, kind: McpKind, window: &mut Window, cx: &mut Context<Self>) {
    let existing = label.and_then(|label| {
      self
        .model
        .read(cx)
        .config()
        .mcp_servers
        .iter()
        .find(|server| server.label == label)
        .cloned()
    });
    let server = existing.clone().unwrap_or_else(|| McpServerConfig {
      kind,
      ..McpServerConfig::default()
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
    self.mcp.import = None;
    self.mcp.notice = None;
    self.mcp.editor = Some(Editor {
      original: existing.as_ref().map(|server| server.label.clone()),
      kind: server.kind,
      label: label_input,
      url,
      command,
      args,
      env,
      headers,
      stored_headers: existing.as_ref().map_or_else(Vec::new, |server| server.headers.clone()),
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
      saving: false,
      confirm_delete: false,
      _search: search_changed,
      load_task: None,
      probe_task: None,
      approve_task: None,
      save_task: None,
    });
    if let Some(server) = existing
      && !server.headers.is_empty()
    {
      self.load_header_values(&server, window, cx);
    }
    cx.notify();
  }

  /// Fills the header value fields from the keychain.
  fn load_header_values(&mut self, server: &McpServerConfig, window: &Window, cx: &Context<Self>) {
    let secrets = self.model.read(cx).controller().secrets();
    let names = server
      .headers
      .iter()
      .map(|name| keys::mcp_header(&server.label, name))
      .collect::<Vec<_>>();
    let read = self
      .model
      .read(cx)
      .controller()
      .spawn_blocking(move || names.iter().map(|key| secrets.get(key)).collect::<Vec<_>>());
    let task = cx.spawn_in(window, async move |this, cx| {
      let Ok(values) = read.await else {
        return;
      };
      let _ = this.update_in(cx, |view, window, cx| {
        let Some(editor) = &view.mcp.editor else {
          return;
        };
        for (pair, value) in editor.headers.iter().zip(values) {
          pair
            .value
            .update(cx, |input, cx| input.set_value(value.unwrap_or_default(), window, cx));
        }
      });
    });
    if let Some(editor) = &mut self.mcp.editor {
      editor.load_task = Some(task);
    }
  }

  fn close_editor(&mut self, cx: &mut Context<Self>) {
    self.mcp.editor = None;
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
      Row::Header if index < editor.headers.len() => drop(editor.headers.remove(index)),
      Row::Arg if index < editor.args.len() => drop(editor.args.remove(index)),
      Row::Env if index < editor.env.len() => drop(editor.env.remove(index)),
      _ => {}
    }
    cx.notify();
  }

  /// The server as the editor has it, with its header values, or what is wrong with it.
  fn edited_server(&self, editor: &Editor, cx: &App) -> Result<(McpServerConfig, BTreeMap<String, String>), String> {
    let config = self.model.read(cx).config();
    let label = value(&editor.label, cx);
    let others = config
      .mcp_servers
      .iter()
      .map(|server| server.label.as_str())
      .filter(|other| Some(*other) != editor.original.as_deref());
    if let Some(problem) = McpServerConfig::label_problem(&label, others) {
      return Err(problem);
    }
    let enabled = editor
      .original
      .as_ref()
      .and_then(|original| config.mcp_servers.iter().find(|server| &server.label == original))
      .is_some_and(|server| server.enabled);
    let mut server = McpServerConfig {
      label,
      kind: editor.kind,
      enabled,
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
        if let Some(problem) = header_problem(&pairs) {
          return Err(problem);
        }
        server.url = Some(url);
        server.route = editor.route;
        server.headers = pairs.iter().map(|(name, _)| name.clone()).collect();
        header_values = pairs.into_iter().collect();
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

  fn save_editor(&mut self, cx: &mut Context<Self>) {
    let Some(editor) = &self.mcp.editor else {
      return;
    };
    let edited = self
      .edited_server(editor, cx)
      .and_then(|edited| editor.approval_problem(&edited.0).map_or(Ok(edited), Err));
    let original = editor.original.clone();
    let stored = editor.stored_headers.clone();
    let Some(editor) = &mut self.mcp.editor else {
      return;
    };
    let (server, header_values) = match edited {
      Ok(edited) => edited,
      Err(problem) => {
        editor.error = Some(problem);
        cx.notify();
        return;
      }
    };
    editor.error = None;
    editor.saving = true;
    let secrets = self.model.read(cx).controller().secrets();
    let label = server.label.clone();
    let store = self
      .model
      .read(cx)
      .controller()
      .spawn_blocking(move || store_headers(&*secrets, &label, &header_values, original.as_deref(), &stored));
    let task = cx.spawn(async move |this, cx| {
      let stored = store.await.map_err(|error| error.to_string()).and_then(|stored| stored);
      let _ = this.update(cx, |view, cx| {
        match stored {
          Ok(()) => {
            let original = view.mcp.editor.as_ref().and_then(|editor| editor.original.clone());
            let label = server.label.clone();
            view.model.update(cx, |model, cx| {
              model.edit(
                |config| match config
                  .mcp_servers
                  .iter_mut()
                  .find(|entry| Some(&entry.label) == original.as_ref())
                {
                  Some(entry) => *entry = server,
                  None => config.mcp_servers.push(server),
                },
                cx,
              );
            });
            view.mcp.notice = Some((format!("Saved {label}."), Tone::Good));
            view.mcp.editor = None;
          }
          Err(error) => {
            if let Some(editor) = &mut view.mcp.editor {
              editor.saving = false;
              editor.error = Some(format!("Could not save the headers: {error}"));
            }
          }
        }
        cx.notify();
      });
    });
    if let Some(editor) = &mut self.mcp.editor {
      editor.save_task = Some(task);
    }
    cx.notify();
  }

  fn delete_server(&mut self, cx: &mut Context<Self>) {
    let Some(editor) = &self.mcp.editor else {
      return;
    };
    let Some(label) = editor.original.clone() else {
      return;
    };
    let names = editor.stored_headers.clone();
    let secrets = self.model.read(cx).controller().secrets();
    let forget = label.clone();
    // The headers' secrets go with the server; a failure only leaves unused entries in the keychain.
    drop(self.model.read(cx).controller().spawn_blocking(move || {
      for name in names {
        if let Err(error) = secrets.set(&keys::mcp_header(&forget, &name), None) {
          tracing::warn!(%error, "could not remove a header secret");
        }
      }
    }));
    self.model.update(cx, |model, cx| {
      model.edit(|config| config.mcp_servers.retain(|server| server.label != label), cx);
    });
    self.mcp.notice = Some((format!("Deleted {label}."), Tone::Muted));
    self.mcp.editor = None;
    cx.notify();
  }

  /// Discover the full catalog from this computer without changing the connector or its tool selection.
  fn test_connection(&mut self, cx: &mut Context<Self>) {
    let Some(editor) = &self.mcp.editor else {
      return;
    };
    let edited = self.edited_server(editor, cx);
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
    let listing = self.model.read(cx).controller().spawn(async move {
      let source = McpSource::new(server, headers);
      let tools = source.discover().await;
      source.close().await;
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

  fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let text = cx.new(|cx| {
      TextareaState::new(window, cx)
        .rows(8)
        .placeholder("{\"mcpServers\": {\"home\": {\"url\": \"https://example.com/mcp\"}}}")
    });
    text.update(cx, |input, cx| input.focus(window, cx));
    self.mcp.editor = None;
    self.mcp.notice = None;
    self.mcp.import = Some(Import {
      text,
      result: None,
      task: None,
    });
    cx.notify();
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
    let mut taken: Vec<String> = self
      .model
      .read(cx)
      .config()
      .mcp_servers
      .iter()
      .map(|server| server.label.clone())
      .collect();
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
    let secrets = self.model.read(cx).controller().secrets();
    let store = self.model.read(cx).controller().spawn_blocking(move || {
      let mut stored = Vec::new();
      let mut failed = Vec::new();
      for server in accepted {
        match server.store_headers(&*secrets) {
          Ok(()) => stored.push(server.config),
          Err(error) => failed.push(Skipped {
            name: server.config.label,
            reason: format!("its headers could not be saved: {}", error.message),
          }),
        }
      }
      (stored, failed)
    });
    panel.task = Some(cx.spawn(async move |this, cx| {
      let Ok((stored, failed)) = store.await else {
        return;
      };
      let _ = this.update(cx, |view, cx| {
        skipped.extend(failed);
        let added: Vec<String> = stored.iter().map(|server| server.label.clone()).collect();
        if !stored.is_empty() {
          view.model.update(cx, |model, cx| {
            model.edit(|config| config.mcp_servers.extend(stored), cx);
          });
        }
        if let Some(panel) = &mut view.mcp.import {
          panel.result = Some(Ok((added, skipped)));
        }
        cx.notify();
      });
    }));
    cx.notify();
  }

  /// Keep Save and Cancel in reach even when the server lists many tools.
  pub(super) fn server_actions(&self, this: &WeakEntity<Self>, cx: &App) -> Option<Div> {
    self.mcp.editor.as_ref().map(|editor| actions_bar(editor, this, cx))
  }

  pub(super) fn mcp_page(&self, this: &WeakEntity<Self>, cx: &App) -> Vec<Div> {
    if let Some(editor) = &self.mcp.editor {
      return editor_page(editor, &self.model.read(cx).config().provider, this, cx);
    }
    let servers = &self.model.read(cx).config().mcp_servers;
    let mut rows: Vec<AnyElement> = servers.iter().map(|server| self.server_row(server, this, cx)).collect();
    if rows.is_empty() {
      rows.push(ui::note_row(
        "No connectors configured. Add a connector above or paste its MCP JSON.",
        cx,
      ));
    }
    let (notice, tone) = self.mcp.notice.clone().unwrap_or_else(|| {
      (
        "New connectors and their tools are off by default.".to_owned(),
        Tone::Muted,
      )
    });
    let add = |id: &'static str, label: &'static str, kind: McpKind| {
      let this = this.clone();
      ui::button(id, label).on_click(move |_, window, cx| {
        let _ = this.update(cx, |view, cx| view.open_editor(None, kind, window, cx));
      })
    };
    let paste = ui::button("mcp-import", "Paste JSON").on_click({
      let this = this.clone();
      move |_, window, cx| {
        let _ = this.update(cx, |view, cx| view.open_import(window, cx));
      }
    });
    let actions = v_flex()
      .gap_2()
      .child(
        h_flex()
          .flex_wrap()
          .gap_2()
          .child(add("mcp-add-http", "Add HTTP connector", McpKind::Http))
          .child(add("mcp-add-command", "Add command connector", McpKind::Stdio))
          .child(paste),
      )
      .child(ui::status(notice, tone, cx));
    let mut page = vec![actions];
    if let Some(panel) = &self.mcp.import {
      page.push(import_group(panel, this, cx));
    }
    page.push(ui::group(
      "Configured connectors",
      Some("Edit a connector to choose its tools. Turn it on here to use them.".into()),
      rows,
      cx,
    ));
    page
  }

  fn server_row(&self, server: &McpServerConfig, this: &WeakEntity<Self>, cx: &App) -> AnyElement {
    let label = server.label.clone();
    let mut summary = String::new();
    let mut tone = Tone::Muted;
    if server.kind == McpKind::Http && server.route == McpRoute::Provider {
      let (text, hosted_tone) = hosted_summary(server, &self.model.read(cx).config().provider);
      summary.push_str(&text);
      tone = hosted_tone;
    } else if server.all_tools {
      summary.push_str(if server.watch_tool.is_some() {
        "All tools except the watch tool"
      } else {
        "All tools"
      });
    } else {
      let count = server
        .enabled_tools
        .iter()
        .filter(|name| Some(name.as_str()) != server.watch_tool.as_deref())
        .count();
      summary.push_str(&count_line(count));
      if let Some(watch) = &server.watch_tool {
        let _ = write!(summary, ", watch: {watch}");
      }
    }
    summary.push_str(", ");
    match server.kind {
      McpKind::Http => summary.push_str(server.url.as_deref().unwrap_or_default()),
      McpKind::Stdio => {
        summary.push_str(server.command.as_deref().unwrap_or_default());
        for arg in &server.args {
          summary.push(' ');
          summary.push_str(arg);
        }
      }
    }
    let edit = ui::button(SharedString::from(format!("edit-{label}")), "Edit").on_click({
      let this = this.clone();
      let label = label.clone();
      move |_, window, cx| {
        let _ = this.update(cx, |view, cx| view.open_editor(Some(&label), McpKind::Http, window, cx));
      }
    });
    let model = self.model.clone();
    let switch = ui::switch(
      SharedString::from(format!("enable-{label}")),
      format!("Use {label}"),
      server.enabled,
      true,
      {
        let label = label.clone();
        move |on, cx| {
          model.update(cx, |model, cx| {
            model.edit(
              |config| {
                if let Some(server) = config.mcp_servers.iter_mut().find(|server| server.label == label) {
                  server.enabled = on;
                }
              },
              cx,
            );
          });
        }
      },
    );
    ui::row(
      label,
      Some(ui::status(summary, tone, cx)),
      h_flex().gap_3().items_center().child(edit).child(switch),
    )
  }
}

fn editor_page(editor: &Editor, provider: &str, this: &WeakEntity<SettingsView>, cx: &App) -> Vec<Div> {
  let title = match (&editor.original, editor.kind) {
    (Some(label), _) => format!("Edit {label}"),
    (None, McpKind::Http) => "New HTTP connector".to_owned(),
    (None, McpKind::Stdio) => "New command connector".to_owned(),
  };
  let mut rows = vec![label_row(editor, cx)];
  match editor.kind {
    McpKind::Http => {
      rows.push(field_row(
        "Address",
        "The server's Streamable HTTP address.",
        &editor.url,
        cx,
      ));
      rows.push(route_row(editor.route, provider, this, cx));
      rows.push(pairs_block(
        "Headers",
        "Sent with every request. Values are kept in the keychain.",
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
  vec![ui::group(title, None, rows, cx), tools_group(editor, this, cx)]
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

/// Writes the header values under `label`, removes the ones left blank, and drops the secrets of `stored` headers
/// under `original` that are gone (or all of them when the label changed).
fn store_headers(
  secrets: &dyn Secrets,
  label: &str,
  values: &BTreeMap<String, String>,
  original: Option<&str>,
  stored: &[String],
) -> Result<(), String> {
  for (name, value) in values {
    let value = (!value.is_empty()).then_some(value.as_str());
    secrets
      .set(&keys::mcp_header(label, name), value)
      .map_err(|error| error.message)?;
  }
  if let Some(original) = original {
    for name in stored {
      if original != label || !values.contains_key(name) {
        secrets
          .set(&keys::mcp_header(original, name), None)
          .map_err(|error| error.message)?;
      }
    }
  }
  Ok(())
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

/// The provider `id` when it cannot connect to MCP servers itself.
fn without_remote_mcp(id: &str) -> Option<&'static ProviderInfo> {
  provider::info(id).filter(|info| !info.supports_remote_mcp())
}

/// The line for connectors that are on but go through a voice provider that cannot use them. They stay unused: they
/// never move to this Mac on their own.
pub(super) fn unusable_connectors(config: &Config) -> Option<String> {
  let info = without_remote_mcp(&config.provider)?;
  let count = config
    .mcp_servers
    .iter()
    .filter(|server| server.enabled && server.kind == McpKind::Http && server.route == McpRoute::Provider)
    .count();
  match count {
    0 => None,
    1 => Some(format!("{} can't use 1 connector. See Connectors.", info.name)),
    count => Some(format!("{} can't use {count} connectors. See Connectors.", info.name)),
  }
}

/// What the list says about a connector on the provider route while `provider` is in use.
fn hosted_summary(server: &McpServerConfig, provider: &str) -> (String, Tone) {
  if let Some(info) = without_remote_mcp(provider) {
    let tone = if server.enabled { Tone::Bad } else { Tone::Muted };
    return (format!("Voice provider: not available with {}", info.name), tone);
  }
  server.hosted_review().map_or_else(
    || {
      let count = count_line(server.hosted_tools().len());
      (format!("Voice provider: {count}"), Tone::Muted)
    },
    |review| (format!("Voice provider: {review}"), Tone::Bad),
  )
}

/// Who connects on `route`, and that the provider in use cannot when that is so.
fn route_help(route: McpRoute, provider: &str) -> SharedString {
  match (route, without_remote_mcp(provider)) {
    (McpRoute::Local, _) => "Local or network server. Choose which tools to share.".into(),
    (McpRoute::Provider, None) => "Public server. The provider calls the tools you turn on from its own cloud.".into(),
    (McpRoute::Provider, Some(info)) => format!(
      "Not available with {}. Choose This Mac to use this connector with it.",
      info.name
    )
    .into(),
  }
}

fn route_row(route: McpRoute, provider: &str, this: &WeakEntity<SettingsView>, cx: &App) -> AnyElement {
  let this = this.clone();
  ui::row(
    "Connects from",
    Some(ui::help(route_help(route, provider), cx)),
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

fn actions_bar(editor: &Editor, this: &WeakEntity<SettingsView>, cx: &App) -> Div {
  let on = |action: fn(&mut SettingsView, &mut Context<SettingsView>)| {
    let this = this.clone();
    move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
      let _ = this.update(cx, action);
    }
  };
  let delete = if editor.confirm_delete {
    h_flex()
      .gap_2()
      .child(
        Button::new("delete-confirm")
          .label("Delete")
          .danger()
          .on_click(on(SettingsView::delete_server)),
      )
      .child(ui::button("delete-keep", "Keep").on_click(on(|view, cx| {
        if let Some(editor) = &mut view.mcp.editor {
          editor.confirm_delete = false;
        }
        cx.notify();
      })))
  } else {
    h_flex().children(editor.original.is_some().then(|| {
      ui::button("delete", "Delete connector").on_click(on(|view, cx| {
        if let Some(editor) = &mut view.mcp.editor {
          editor.confirm_delete = true;
        }
        cx.notify();
      }))
    }))
  };
  let (text, tone): (SharedString, Tone) = match (&editor.error, editor.confirm_delete) {
    (Some(error), _) => (error.clone().into(), Tone::Bad),
    (None, true) => (
      "Deletes the connector and its header values. This cannot be undone.".into(),
      Tone::Bad,
    ),
    (None, false) if editor.original.is_none() => ("Save, then turn on the connector in the list.".into(), Tone::Muted),
    (None, false) => ("Nothing changes until you save.".into(), Tone::Muted),
  };
  v_flex()
    .gap_2()
    .child(
      h_flex().w_full().justify_between().items_center().child(delete).child(
        h_flex()
          .gap_2()
          .child(ui::button("editor-cancel", "Cancel").on_click(on(SettingsView::close_editor)))
          .child(
            Button::new("editor-save")
              .label("Save")
              .primary()
              .w(px(72.0))
              .disabled(editor.saving)
              .on_click(on(SettingsView::save_editor)),
          ),
      ),
    )
    .child(ui::status(text, tone, cx))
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

/// "1 tool selected".
fn count_line(count: usize) -> String {
  match count {
    0 => "No tools selected".to_owned(),
    1 => "1 tool selected".to_owned(),
    count => format!("{count} tools selected"),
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
        .gap_1()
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

fn import_group(panel: &Import, this: &WeakEntity<SettingsView>, cx: &App) -> Div {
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
  let close = {
    let this = this.clone();
    ui::button("import-close", "Close").on_click(move |_, _, cx| {
      let _ = this.update(cx, |view, cx| {
        view.mcp.import = None;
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
  ui::group(
    "Paste JSON",
    None,
    vec![ui::block(
      "MCP JSON",
      Some(ui::status(line, tone, cx)),
      Some(h_flex().gap_2().child(close).child(run).into_any_element()),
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

  fn hosted(enabled: bool) -> McpServerConfig {
    McpServerConfig {
      label: "home".to_owned(),
      kind: McpKind::Http,
      url: Some("https://example.com/mcp".to_owned()),
      route: McpRoute::Provider,
      enabled_tools: vec!["read".to_owned()],
      hosted_approved: vec!["read".to_owned()],
      enabled,
      ..McpServerConfig::default()
    }
  }

  #[test]
  fn an_approved_provider_connector_says_muse_cannot_use_it() {
    let unavailable = "Voice provider: not available with Muse".to_owned();
    assert_eq!(hosted_summary(&hosted(true), "meta"), (unavailable.clone(), Tone::Bad));
    assert_eq!(hosted_summary(&hosted(false), "meta"), (unavailable, Tone::Muted));
    for provider in ["xai", "openai"] {
      assert_eq!(
        hosted_summary(&hosted(true), provider),
        ("Voice provider: 1 tool selected".to_owned(), Tone::Muted),
        "{provider}"
      );
    }
  }

  #[test]
  fn only_connectors_in_use_through_the_provider_count_against_muse() {
    let mut config = Config {
      provider: "meta".to_owned(),
      mcp_servers: vec![
        hosted(false),
        McpServerConfig {
          route: McpRoute::Local,
          ..hosted(true)
        },
      ],
      ..Config::default()
    };
    assert_eq!(unusable_connectors(&config), None);
    config.mcp_servers.push(hosted(true));
    assert_eq!(
      unusable_connectors(&config).as_deref(),
      Some("Muse can't use 1 connector. See Connectors.")
    );
    "xai".clone_into(&mut config.provider);
    assert_eq!(unusable_connectors(&config), None);
  }
}
