//! The built-in herdr-core agent tools as a tool source, in process.

use std::collections::BTreeSet;
use std::time::Duration;

use noberro_agents::{ASK_NOBERRO, Agents};
use serde_json::Value;

use super::{CallResult, Listing, Mention, SourceTool, ToolSource, WatchReply};
use crate::config::{HerdrAppSettings, ResolvedProfile};
use crate::herdr_app;
use crate::util::BoxFuture;

/// The agent tool the session polls itself for updates; never offered to the model.
pub(super) const WATCH_TOOL: &str = "watch_agents";
/// The agent tool that blocks until an agent stops working; never offered to the voice model, which never waits:
/// the session tells the person when an agent is ready.
pub(super) const WAIT_TOOL: &str = "wait_agent";
/// The agent tool that returns [`Agents::instructions`] to a client that was never given them; never offered to the
/// voice model, whose prompt already holds them.
pub(super) const SKILL_TOOL: &str = "skill";
/// The argument that makes `send_message` block until the agent's turn ends; left out for the voice model.
pub(super) const WAIT_ARGUMENT: &str = "wait_seconds";
/// Shows an agent in the Herdr app window; a desktop session's own tool, never served to other clients.
pub const SHOW_AGENT: &str = "show_agent";

/// The agent tools over one herdr-core client. Names are not prefixed.
pub struct AgentsSource {
  agents: Agents,
  key: String,
  /// The Herdr window, while `[herdr_app]` is enabled: offer [`SHOW_AGENT`] and tell the session the agent in front.
  window: Option<HerdrAppSettings>,
}

impl AgentsSource {
  /// The tools over `agents`.
  pub fn new(agents: Agents) -> Self {
    let key = format!("agents:read_only={}", agents.read_only());
    Self {
      agents,
      key,
      window: None,
    }
  }

  /// Agents always start in the Herdr window. Enabling window integration also adds [`SHOW_AGENT`] and the
  /// agent in front to the session context.
  pub fn from_settings(config: &ResolvedProfile) -> Self {
    let settings = &config.profile.herdr;
    let herdr_app = config.herdr_app();
    let key = format!(
      "agents:{}:{}:{}:{:?}:{:?}:window={herdr_app:?}",
      config.profile.id, settings.hc, settings.read_only, settings.default_program, settings.project_folders
    );
    let memory = noberro_agents::memory::MemoryFile::default_location().for_profile(config.profile.id.as_str());
    let agents = settings.tools().with_memory(memory);
    let window = herdr_app.enabled.then_some(herdr_app);
    Self { agents, key, window }
  }

  /// [`SHOW_AGENT`]: the live terminal `agent` names, shown in the Herdr window before it answers. An exited one is
  /// refused before the window is asked anything.
  async fn show_agent(&self, arguments: Value) -> CallResult {
    let Some(agent) = arguments.get("agent").and_then(Value::as_str) else {
      return CallResult::error(
        "show_agent needs `agent`: the agent's project, name, words of its session title, or handle.",
      );
    };
    let Some(window) = &self.window else {
      return CallResult::error("The Herdr window is turned off in settings.");
    };
    let mention = match self.agents.resolve_live(agent).await {
      Ok(mention) => mention,
      Err(text) => return CallResult::error(text),
    };
    match herdr_app::show(window, &mention.address).await {
      Ok(placed) => {
        let note = if placed {
          " It had no tab there, so it got a new one."
        } else {
          ""
        };
        CallResult {
          about: vec![mention.clone()],
          show: true,
          ..CallResult::text(format!("Now showing {} in the Herdr window.{note}", mention.label))
        }
      }
      Err(error) => CallResult::error(format!(
        "Could not show {} in the Herdr window: {error}. Tell the person it is not showing.",
        mention.label
      )),
    }
  }
}

/// The definition of [`SHOW_AGENT`].
fn show_agent_tool() -> SourceTool {
  SourceTool {
    read_only: None,
    destructive: None,
    name: SHOW_AGENT.to_owned(),
    description: "Shows a live agent in the Herdr app window, the person's window of agents and terminals. Call it \
only when the person asks to open, show, or go to an agent or a shell; never on your own, and never just to answer a \
question about one. An agent that is done or idle is still live, with or without a tab. A terminal that has finished \
has exited and cannot be shown, even by its handle. A live shell is shown only by its handle."
      .to_owned(),
    parameters: serde_json::json!({
      "type": "object",
      "properties": {
        "agent": {
          "type": "string",
          "description": "The agent: its project (enough when the project has one agent), its name, words of its \
    session title, or the handle a tool result gave it. A name as heard is matched to the closest one."
        }
      },
      "required": ["agent"],
      "additionalProperties": false
    }),
  }
}

/// Makes the texts of the agent tools `tools` true for this session, where they are all there is: takes out
/// [`WAIT_ARGUMENT`], and what a description says about it or about a tool that is not in the list.
pub(super) fn fit_to_session(tools: &mut [SourceTool]) {
  let offered: BTreeSet<String> = tools.iter().map(|tool| tool.name.clone()).collect();
  for tool in tools {
    if let Some(properties) = tool.parameters.get_mut("properties").and_then(Value::as_object_mut) {
      properties.remove(WAIT_ARGUMENT);
    }
    let mut own = BTreeSet::new();
    schema_words(&tool.parameters, &mut own);
    let gone = |word: &str| {
      word.starts_with(|c: char| c.is_ascii_lowercase())
        && word.contains('_')
        && !offered.contains(word)
        && !own.contains(word)
    };
    fit_text(&mut tool.description, &gone);
    fit_schema(&mut tool.parameters, &gone);
  }
}

/// The argument names and fixed values of `schema`, which its descriptions may name.
fn schema_words(schema: &Value, words: &mut BTreeSet<String>) {
  match schema {
    Value::Object(object) => {
      for (key, value) in object {
        match (key.as_str(), value) {
          ("properties", Value::Object(properties)) => words.extend(properties.keys().cloned()),
          ("const" | "default", Value::String(word)) => {
            words.insert(word.clone());
          }
          ("enum", Value::Array(values)) => words.extend(values.iter().filter_map(Value::as_str).map(str::to_owned)),
          _ => {}
        }
        schema_words(value, words);
      }
    }
    Value::Array(values) => values.iter().for_each(|value| schema_words(value, words)),
    _ => {}
  }
}

fn fit_schema(schema: &mut Value, gone: &dyn Fn(&str) -> bool) {
  match schema {
    Value::Object(object) => {
      for (key, value) in object {
        match value {
          Value::String(text) if key == "description" => fit_text(text, gone),
          value => fit_schema(value, gone),
        }
      }
    }
    Value::Array(values) => values.iter_mut().for_each(|value| fit_schema(value, gone)),
    _ => {}
  }
}

/// Takes the names `gone` matches out of `text`: the asides and sentences that hold one go. The first sentence says
/// what the thing is, so it stays, with the name in plain words.
fn fit_text(text: &mut String, gone: &dyn Fn(&str) -> bool) {
  let names_gone = |part: &str| part.split(|c| !is_word_char(c)).any(gone);
  if !names_gone(text) {
    return;
  }
  let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
  let line = without_asides(&line, &names_gone);
  let mut fitted = String::with_capacity(line.len());
  for (index, sentence) in line.split_inclusive(". ").enumerate() {
    if !names_gone(sentence) {
      fitted.push_str(sentence);
    } else if index == 0 {
      fitted.push_str(&in_plain_words(sentence, gone));
    }
  }
  fitted.truncate(fitted.trim_end().len());
  *text = fitted;
}

const fn is_word_char(c: char) -> bool {
  c.is_ascii_alphanumeric() || c == '_'
}

/// `text` without the parentheses `drop` picks.
fn without_asides(text: &str, drop: &dyn Fn(&str) -> bool) -> String {
  let mut kept = String::with_capacity(text.len());
  let mut rest = text;
  while let Some((head, aside, tail)) = rest
    .split_once(" (")
    .and_then(|(head, tail)| tail.split_once(')').map(|(aside, tail)| (head, aside, tail)))
  {
    kept.push_str(head);
    if !drop(aside) {
      kept.push_str(" (");
      kept.push_str(aside);
      kept.push(')');
    }
    rest = tail;
  }
  kept.push_str(rest);
  kept
}

/// `text` with each name `gone` matches, and the backticks around it, replaced by what it stands for.
fn in_plain_words(text: &str, gone: &dyn Fn(&str) -> bool) -> String {
  let mut plain = String::with_capacity(text.len());
  for piece in text.split_inclusive(|c| !is_word_char(c)) {
    let word = piece.trim_end_matches(|c| !is_word_char(c));
    if !gone(word) {
      plain.push_str(piece);
      continue;
    }
    let mut after = piece.strip_prefix(word).unwrap_or_default();
    if let Some(unquoted) = after.strip_prefix('`')
      && plain.ends_with('`')
    {
      plain.pop();
      after = unquoted;
    }
    plain.push_str(match word {
      "check_agents" => "the agent overview",
      "ignore_agents" => "a request to hide them",
      "list_templates" => "the person",
      _ => "another tool",
    });
    plain.push_str(after);
  }
  plain
}

impl AgentsSource {
  /// The tools' client, shared with this source.
  pub const fn agents(&self) -> &Agents {
    &self.agents
  }
}

impl ToolSource for AgentsSource {
  fn key(&self) -> &str {
    &self.key
  }

  fn changes(&self, tool: &str) -> bool {
    // The catalog marks the tools that only read; `show_agent`, which is not in it, moves the window.
    !self
      .agents
      .tool_defs()
      .iter()
      .any(|def| def.name == tool && def.read_only)
  }

  fn label(&self) -> &'static str {
    "agents"
  }

  fn prefixed(&self) -> bool {
    false
  }

  fn list(&self) -> BoxFuture<'_, Result<Listing, String>> {
    let mut tools: Vec<SourceTool> = self
      .agents
      .tool_defs()
      .into_iter()
      .filter(|tool| ![WATCH_TOOL, WAIT_TOOL, SKILL_TOOL, ASK_NOBERRO].contains(&tool.name))
      .map(|tool| SourceTool {
        read_only: None,
        destructive: None,
        name: tool.name.to_owned(),
        description: tool.description.to_owned(),
        parameters: tool.input_schema,
      })
      .collect();
    if self.window.is_some() {
      tools.push(show_agent_tool());
    }
    fit_to_session(&mut tools);
    let listing = Listing {
      tools,
      instructions: Some(self.agents.instructions()),
    };
    Box::pin(std::future::ready(Ok(listing)))
  }

  fn call(&self, tool: String, mut arguments: Value) -> BoxFuture<'_, CallResult> {
    Box::pin(async move {
      if self.window.is_some() && tool == SHOW_AGENT {
        return self.show_agent(arguments).await;
      }
      if matches!(tool.as_str(), ASK_NOBERRO | SKILL_TOOL) {
        return CallResult::error("This tool is only available to external clients.");
      }
      if tool == WAIT_TOOL {
        return CallResult::error("There is no such tool here: the app tells the person when an agent is ready.");
      }
      if let Some(arguments) = arguments.as_object_mut() {
        arguments.remove(WAIT_ARGUMENT);
      }
      CallResult::of_agents(self.agents.call_in_session(&tool, arguments).await)
    })
  }

  fn context(&self) -> BoxFuture<'_, Option<String>> {
    Box::pin(async move {
      let in_front = async {
        match &self.window {
          Some(window) => herdr_app::agent_in_front(window).await,
          None => None,
        }
      };
      self.agents.known_names(in_front).await
    })
  }

  fn watches(&self) -> bool {
    true
  }

  fn watch(&self, cursor: Option<String>, wait: Duration) -> BoxFuture<'_, Result<WatchReply, String>> {
    Box::pin(async move {
      let (result, started) = self.agents.watch_with_starts(cursor.as_deref(), wait).await?;
      Ok(WatchReply {
        cursor: result.cursor,
        updates: result.updates,
        about: result.about,
        shared: result.shared,
        started,
      })
    })
  }

  fn resolve(&self, agent: String) -> Option<BoxFuture<'_, Result<Mention, String>>> {
    Some(Box::pin(async move { self.agents.resolve(&agent).await }))
  }

  fn agents_now(&self) -> Option<BoxFuture<'_, Result<Vec<Mention>, String>>> {
    Some(Box::pin(self.agents.agents_now()))
  }

  fn agents_for_reports(&self) -> Option<BoxFuture<'_, Result<Vec<Mention>, String>>> {
    Some(Box::pin(self.agents.agents_for_reports()))
  }

  fn digest_material<'a>(&'a self, address: &'a str) -> Option<BoxFuture<'a, Result<Option<String>, String>>> {
    Some(Box::pin(self.agents.digest_screen(address)))
  }

  fn close(&self) -> BoxFuture<'_, ()> {
    Box::pin(std::future::ready(()))
  }
}

#[cfg(test)]
mod tests {
  use noberro_agents::Window;
  use noberro_agents::hc::{HcClient, HcConfig};
  use serde_json::json;

  use super::*;

  fn tool(name: &str, description: &str, parameters: Value) -> SourceTool {
    SourceTool {
      read_only: None,
      destructive: None,
      name: name.to_owned(),
      description: description.to_owned(),
      parameters,
    }
  }

  #[tokio::test]
  async fn only_external_clients_are_refused_for_how_a_message_is_worded() {
    let agents = Agents::new(
      HcClient::new(HcConfig::new("/nonexistent/hc")),
      Window::new("/nonexistent/herdr-app", None),
      false,
    );
    let arguments = json!({"agent": "t1", "text": "The user wants the tests fixed."});
    let refusal = "report about the person";
    let direct = agents.call("send_message", arguments.clone()).await;
    assert!(direct.is_error && direct.text.contains(refusal), "{}", direct.text);
    // Past the wording, the session's call only fails because there is no herdr-core here.
    let session = AgentsSource::new(agents)
      .call("send_message".to_owned(), arguments)
      .await;
    assert!(session.is_error && !session.text.contains(refusal), "{}", session.text);
  }

  #[test]
  fn descriptions_only_name_the_tools_and_arguments_that_are_offered() {
    let mut tools = [
      tool(
        "stop_agent",
        "End a program. Use only when asked, not to cancel a turn (interrupt_agent), wait, or hold on (see until). \
         Its terminal stays under list_agents all=true.",
        json!({"properties": {}}),
      ),
      tool(
        "ignore_agents",
        "Hide agents from `check_agents`: by default until a change. To replace a prompt, use stop_agent.",
        json!({"properties": {
          "until": {
            "description": "`it_changes` when left out. Then use `send_message`.",
            "oneOf": [{"const": "it_changes", "description": "Until it changes."}]
          },
          "wait_seconds": {"type": "integer"},
          "within_hours": {"description": "Pass within_hours."}
        }}),
      ),
    ];
    fit_to_session(&mut tools);
    let [stop, ignore] = tools;
    assert_eq!(
      stop.description,
      "End a program. Use only when asked, not to cancel a turn, wait, or hold on (see until)."
    );
    assert_eq!(
      ignore.description,
      "Hide agents from the agent overview: by default until a change. To replace a prompt, use stop_agent."
    );
    assert_eq!(
      ignore.parameters,
      json!({"properties": {
        "until": {
          "description": "`it_changes` when left out.",
          "oneOf": [{"const": "it_changes", "description": "Until it changes."}]
        },
        "within_hours": {"description": "Pass within_hours."}
      }})
    );
  }
}
