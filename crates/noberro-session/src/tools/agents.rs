//! The built-in herdr-core agent tools as a tool source, in process.

use std::time::Duration;

use noberro_agents::Agents;
use noberro_agents::hc::{HcClient, HcConfig};
use serde_json::Value;

use super::{CallResult, Listing, Mention, SourceTool, ToolSource, WatchReply};
use crate::config::{AgentsSettings, HerdrAppSettings};
use crate::herdr_app;
use crate::util::BoxFuture;

/// The agent tool the session polls itself for updates; never offered to the model.
const WATCH_TOOL: &str = "watch_agents";
/// The agent tool that blocks until an agent stops working; never offered to the voice model, which never waits:
/// the session tells the person when an agent is ready.
const WAIT_TOOL: &str = "wait_agent";
/// The agent tool that returns [`Agents::instructions`] to a client that was never given them; never offered to the
/// voice model, whose prompt already holds them.
const SKILL_TOOL: &str = "skill";
/// The argument that makes `send_message` block until the agent's turn ends; left out for the voice model.
const WAIT_ARGUMENT: &str = "wait_seconds";
/// Where `send_message`'s description starts on [`WAIT_ARGUMENT`], which runs to its end.
const WAIT_SENTENCE: &str = " With wait_seconds";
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

  /// The tools as `settings` ask (the hc executable, read-only, and the default program), starting agents in the
  /// Herdr window of `herdr_app` always; with that window enabled, also [`SHOW_AGENT`], and the agent in front in the
  /// session context.
  pub fn from_settings(settings: &AgentsSettings, herdr_app: &HerdrAppSettings) -> Self {
    let default_program = settings.default_program();
    let mut key = format!(
      "agents:hc={}:read_only={}:default_program={default_program:?}:herdr_app={}:home={:?}",
      settings.hc, settings.read_only, herdr_app.program, herdr_app.home
    );
    let agents = Agents::new(
      HcClient::new(HcConfig::new(settings.hc.clone())),
      herdr_app.window(),
      settings.read_only,
    )
    .with_default_program(default_program);
    let window = herdr_app.enabled.then(|| herdr_app.clone());
    if window.is_some() {
      key.push_str(":window=on");
    }
    Self { agents, key, window }
  }

  /// [`SHOW_AGENT`]: the agent resolved as the agent tools do, shown in the Herdr window before it answers.
  async fn show_agent(&self, arguments: Value) -> CallResult {
    let Some(agent) = arguments.get("agent").and_then(Value::as_str) else {
      return CallResult::error(
        "show_agent needs `agent`: the agent's project, name, words of its session title, or handle.",
      );
    };
    let Some(window) = &self.window else {
      return CallResult::error("The Herdr window is turned off in settings.");
    };
    let mention = match self.agents.resolve(agent).await {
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
    name: SHOW_AGENT.to_owned(),
    description: "Shows an agent in the Herdr app window, the person's window of agents and terminals. Call it only \
when the person asks to open, show, or go to an agent; never on your own, and never just to answer a question about \
an agent."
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
      .filter(|tool| ![WATCH_TOOL, WAIT_TOOL, SKILL_TOOL].contains(&tool.name))
      .map(|tool| {
        let mut parameters = tool.input_schema;
        if let Some(properties) = parameters.get_mut("properties").and_then(Value::as_object_mut) {
          properties.remove(WAIT_ARGUMENT);
        }
        let description = tool
          .description
          .split_once(WAIT_SENTENCE)
          .map_or(tool.description, |(head, _)| head);
        SourceTool {
          name: tool.name.to_owned(),
          description: description.to_owned(),
          parameters,
        }
      })
      .collect();
    if self.window.is_some() {
      tools.push(show_agent_tool());
    }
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
      if tool == WAIT_TOOL {
        return CallResult::error("There is no such tool here: the app tells the person when an agent is ready.");
      }
      if let Some(arguments) = arguments.as_object_mut() {
        arguments.remove(WAIT_ARGUMENT);
      }
      CallResult::of_agents(self.agents.call(&tool, arguments).await)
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
      let result = self.agents.watch(cursor.as_deref(), wait).await?;
      Ok(WatchReply {
        cursor: result.cursor,
        updates: result.updates,
        about: result.about,
        plain: result.plain,
      })
    })
  }

  fn resolve(&self, agent: String) -> Option<BoxFuture<'_, Result<Mention, String>>> {
    Some(Box::pin(async move { self.agents.resolve(&agent).await }))
  }

  fn agents_now(&self) -> Option<BoxFuture<'_, Result<Vec<Mention>, String>>> {
    Some(Box::pin(self.agents.agents_now()))
  }

  fn digest_material(&self, address: String) -> Option<BoxFuture<'_, Result<Option<String>, String>>> {
    Some(Box::pin(async move { self.agents.digest_material(&address).await }))
  }

  fn close(&self) -> BoxFuture<'_, ()> {
    Box::pin(std::future::ready(()))
  }
}
