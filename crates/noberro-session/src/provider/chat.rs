//! One typed turn over HTTP. The actor owns memory across turns. Within a turn, replay the model's output
//! (including encrypted reasoning) and every function result together, without storing a conversation remotely.

use std::collections::HashSet;
use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{ProviderEvent, ProviderTool, SessionSetup, ToolUpdate, VoiceProvider, openai, responses, xai};
use crate::audio::Pcm;
use crate::util::{BoxFuture, Task};

const MAX_RESPONSE_BYTES: usize = 16 << 20;
const MAX_TOOL_ROUNDS: usize = 32;
const BAD_REPLY: &str = "The chat model returned an unreadable response.";

type Events = mpsc::UnboundedSender<ProviderEvent>;
type Reply = BoxFuture<'static, Result<Vec<u8>, String>>;

#[derive(Clone, Copy)]
pub(super) enum Api {
  OpenAi,
  Xai,
}

impl Api {
  fn tools(self, tools: &[ProviderTool]) -> Vec<Value> {
    match self {
      Self::Xai => xai::tools_payload(tools),
      Self::OpenAi => {
        let mut tools = openai::tools_payload(tools);
        // The Responses endpoint can otherwise make optional function arguments required.
        for tool in &mut tools {
          if tool.get("type").and_then(Value::as_str) == Some("function")
            && let Some(fields) = tool.as_object_mut()
          {
            fields.insert("strict".to_owned(), Value::Bool(false));
          }
        }
        tools
      }
    }
  }

  async fn post(self, key: &str, body: Vec<u8>) -> Result<Vec<u8>, String> {
    let (base, name) = match self {
      Self::Xai => (xai::API_BASE, "xAI"),
      Self::OpenAi => (openai::API_BASE, "OpenAI"),
    };
    let mut response = responses::post(base, key, body, Duration::from_secs(90))
      .await
      .map_err(|error| {
        if error.is_timeout() {
          format!("The chat request to {name} timed out.")
        } else {
          format!("Could not reach {name} for chat.")
        }
      })?;
    let status = response.status();
    if !status.is_success() {
      return Err(format!("{name} rejected the chat request (HTTP {}).", status.as_u16()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| BAD_REPLY)? {
      if chunk.len() > MAX_RESPONSE_BYTES - bytes.len() {
        return Err(format!("The chat response from {name} was too large."));
      }
      bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
  }
}

pub(super) struct Chat {
  commands: mpsc::UnboundedSender<Command>,
  _task: Task,
}

impl Chat {
  pub(super) fn new(api: Api, mut setup: SessionSetup) -> Self {
    let key = Arc::new(std::mem::take(&mut setup.api_key));
    Self::with_post(api, setup, move |body| {
      let key = Arc::clone(&key);
      Box::pin(async move { api.post(&key, body).await })
    })
  }

  fn with_post(api: Api, setup: SessionSetup, post: impl Fn(Vec<u8>) -> Reply + Send + 'static) -> Self {
    let (commands, receiver) = mpsc::unbounded_channel();
    let task = Task::spawn(run(Client::new(api, setup), receiver, post));
    Self { commands, _task: task }
  }

  fn send(&self, command: Command) {
    let _ = self.commands.send(command);
  }
}

impl VoiceProvider for Chat {
  fn connect(&self) -> mpsc::UnboundedReceiver<ProviderEvent> {
    let (events, receiver) = mpsc::unbounded_channel();
    self.send(Command::Connect(events));
    receiver
  }

  // Never send microphone data to the text model.
  fn send_audio(&self, _pcm: Pcm) {}

  fn send_text(&self, text: String) {
    self.send(Command::Message("user", text));
  }

  fn send_follow_up(&self, text: String) {
    self.send(Command::Message("developer", text));
  }

  fn send_context(&self, text: String) {
    self.send(Command::Context(text));
  }

  fn send_history(&self, text: String) {
    self.send(Command::History(text));
  }

  fn send_instructions(&self, text: String) {
    self.send(Command::Instructions(text));
  }

  fn send_function_output(&self, call_id: String, output: String) {
    self.send(Command::Output(call_id, output));
  }

  fn update_tools(&self, update: ToolUpdate) {
    self.send(Command::Update(update));
  }

  fn acknowledge_function(&self, _call_id: String, _output: String) {
    // No remote conversation to update when a tool ends the turn without a reply.
    self.close();
  }

  fn disconnect(&self) {
    self.send(Command::Disconnect);
  }

  fn close(&self) {
    self.disconnect();
  }
}

enum Command {
  Connect(Events),
  Message(&'static str, String),
  Context(String),
  History(String),
  Instructions(String),
  Output(String, String),
  Update(ToolUpdate),
  Disconnect,
}

struct Client {
  api: Api,
  setup: SessionSetup,
  tools: Vec<Value>,
  history: Option<String>,
  context: Option<String>,
}

#[derive(Serialize)]
struct Request<'a> {
  model: &'a str,
  instructions: &'a str,
  store: bool,
  include: [&'static str; 1],
  max_output_tokens: u32,
  #[serde(skip_serializing_if = "Option::is_none")]
  reasoning: Option<Value>,
  tools: &'a [Value],
  input: &'a [Value],
}

impl Client {
  fn new(api: Api, mut setup: SessionSetup) -> Self {
    let tools = api.tools(&std::mem::take(&mut setup.tools));
    Self {
      api,
      setup,
      tools,
      history: None,
      context: None,
    }
  }

  fn request(&self, input: &[Value]) -> Result<Vec<u8>, String> {
    let (model, effort) = match self.api {
      Api::OpenAi => {
        let model = self
          .setup
          .delegation
          .as_ref()
          .map(|d| d.backend_model.as_str())
          .filter(|model| !model.is_empty())
          .unwrap_or(openai::TEXT_MODEL);
        (model, Some(openai::backend_effort(self.setup.reasoning, model)))
      }
      Api::Xai => {
        let effort = xai::reasoning_effort(xai::TEXT_MODEL).map(|low| if self.setup.reasoning { "high" } else { low });
        (xai::TEXT_MODEL, effort)
      }
    };
    let combined;
    let instructions = if self.history.is_none() && self.context.is_none() {
      &self.setup.instructions
    } else {
      combined = xai::instructions(&self.setup, self.history.as_deref(), self.context.as_deref());
      &combined
    };
    serde_json::to_vec(&Request {
      model,
      instructions,
      store: false,
      include: ["reasoning.encrypted_content"],
      max_output_tokens: 8_192,
      reasoning: effort.map(|effort| json!({"effort": effort})),
      tools: &self.tools,
      input,
    })
    .map_err(|_| "Could not encode the chat request.".to_owned())
  }
}

/// Keep processing prompt changes and cancellation while a request is in flight. Only a new message or the
/// last outstanding tool result can start a request. Dropping the request cancels it without replaying it.
async fn run(mut client: Client, mut commands: mpsc::UnboundedReceiver<Command>, post: impl Fn(Vec<u8>) -> Reply) {
  let mut active: Option<Turn> = None;
  let mut request: Reply = Box::pin(pending());
  loop {
    let command = tokio::select! {
      command = commands.recv() => command,
      result = &mut request => {
        request = Box::pin(pending());
        if let Some(turn) = &mut active
          && let Err(error) = result.and_then(|bytes| turn.answer(&bytes))
        {
          turn.emit(ProviderEvent::Closed(Some(error)));
          active = None;
        }
        continue;
      }
    };
    match command {
      None => break,
      Some(Command::Connect(events)) => {
        request = Box::pin(pending());
        if let Some(previous) = active.take() {
          previous.emit(ProviderEvent::Closed(None));
        }
        let turn = Turn::new(events);
        turn.emit(ProviderEvent::Ready);
        active = Some(turn);
      }
      Some(Command::Disconnect) => {
        request = Box::pin(pending());
        if let Some(previous) = active.take() {
          previous.emit(ProviderEvent::Closed(None));
        }
      }
      Some(Command::History(text)) => client.history = Some(text),
      Some(Command::Context(text)) => client.context = Some(text),
      Some(Command::Instructions(text)) => client.setup.instructions = text,
      Some(Command::Update(update)) => {
        client.setup.instructions = update.instructions;
        client.tools = client.api.tools(&update.tools);
      }
      Some(input) => {
        if let Some(turn) = &mut active
          && turn.accept(input)
        {
          match client.request(&turn.input) {
            Ok(body) => request = post(body),
            Err(error) => {
              turn.emit(ProviderEvent::Closed(Some(error)));
              active = None;
            }
          }
        }
      }
    }
  }
}

struct Turn {
  events: Events,
  input: Vec<Value>,
  pending: HashSet<String>,
  answered: HashSet<String>,
  rounds: usize,
}

#[derive(Deserialize)]
struct Response {
  status: Option<String>,
  error: Option<serde::de::IgnoredAny>,
  output: Vec<Value>,
}

impl Turn {
  fn new(events: Events) -> Self {
    Self {
      events,
      input: Vec::new(),
      pending: HashSet::new(),
      answered: HashSet::new(),
      rounds: 0,
    }
  }

  fn emit(&self, event: ProviderEvent) {
    let _ = self.events.send(event);
  }

  fn accept(&mut self, command: Command) -> bool {
    match command {
      Command::Message(role, text) if self.input.is_empty() => {
        self
          .input
          .push(json!({"role": role, "content": [{"type": "input_text", "text": text}]}));
        true
      }
      Command::Output(id, output) if self.pending.remove(&id) => {
        self
          .input
          .push(json!({"type": "function_call_output", "call_id": id, "output": output}));
        self.answered.insert(id);
        self.pending.is_empty()
      }
      _ => false,
    }
  }

  fn answer(&mut self, bytes: &[u8]) -> Result<(), String> {
    let response: Response = serde_json::from_slice(bytes).map_err(|_| BAD_REPLY)?;
    if response.error.is_some() || response.status.is_some_and(|status| status != "completed") {
      return Err("The chat model did not finish its response.".to_owned());
    }
    // Validate the entire batch before dispatch: a malformed sibling must not leave half a set of writes running.
    let mut events = Vec::new();
    for item in &response.output {
      let kind = field(item, "type")?;
      if kind == "function_call" {
        events.push(self.function_call(item)?);
      } else if let Some(tool) = kind.strip_suffix("_call") {
        let name = item.get("name").and_then(Value::as_str).unwrap_or(tool);
        events.push(ProviderEvent::HostedTool(name.to_owned()));
        events.push(ProviderEvent::HostedToolDone(name.to_owned()));
      }
    }
    if self.pending.is_empty() {
      let text = responses::text_from_output(&response.output).ok_or("The chat model returned no text.")?;
      events.push(ProviderEvent::AssistantDelta(text));
      events.push(ProviderEvent::TurnDone);
    } else {
      self.rounds += 1;
      if self.rounds > MAX_TOOL_ROUNDS {
        return Err("The chat model reached the tool call limit for one message.".to_owned());
      }
      self.input.extend(response.output);
    }
    for event in events {
      self.emit(event);
    }
    Ok(())
  }

  fn function_call(&mut self, item: &Value) -> Result<ProviderEvent, String> {
    let id = field(item, "call_id")?;
    if self.answered.contains(id) || !self.pending.insert(id.to_owned()) {
      return Err("The chat model repeated a tool call ID.".to_owned());
    }
    Ok(ProviderEvent::FunctionCall {
      call_id: id.to_owned(),
      name: field(item, "name")?.to_owned(),
      arguments: field(item, "arguments")?.to_owned(),
    })
  }
}

fn field<'a>(item: &'a Value, key: &str) -> Result<&'a str, &'static str> {
  item
    .get(key)
    .and_then(Value::as_str)
    .filter(|text| !text.is_empty())
    .ok_or(BAD_REPLY)
}

#[cfg(test)]
mod tests;
