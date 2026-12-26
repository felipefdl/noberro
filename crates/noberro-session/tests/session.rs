//! The session controller against a scripted provider and fake tool sources, on paused time.
#![allow(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap, panic, and index too"
)]

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use noberro_session::audio::{AudioDevice, AudioOpener, Levels, Pcm};
use noberro_session::config::{AgentDelivery, Config, McpRoute, McpServerConfig};
use noberro_session::prompts::{
  DEFERRED_OUTPUT, DIGEST_INSTRUCTIONS, NOTIFICATION_INSTRUCTIONS, Offered, TIMER_INSTRUCTIONS, UPDATE_INSTRUCTIONS,
  backend_context, backend_instructions, default_instructions, updates_section,
};
use noberro_session::provider::{
  ProviderEvent, ProviderFactory, ProviderTool, Record, SessionSetup, TextProvider, ToolUpdate, VoiceProvider,
};
use noberro_session::tone::StartTone;
use noberro_session::tools::{CallResult, Listing, Mention, SourceFactory, SourceTool, ToolSource, WatchReply};
use noberro_session::{
  AgentNotification, BoxFuture, MemorySecrets, Phase, Role, Secrets, Session, SessionEvent, ToolState, Usage,
};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;

// MARK: Fake provider

#[derive(Debug, Clone, PartialEq, Eq)]
enum Sent {
  Audio(usize),
  Text(String),
  FollowUp(String),
  /// App context the model takes in without answering.
  Context(String),
  Output {
    call_id: String,
    output: String,
  },
  Tools,
  /// The conversation so far and the number of connects before it arrived.
  History(Record, usize),
  /// The system prompt again, before a later connection.
  Instructions(String),
  /// The latest context no longer holds.
  ContextCleared,
  Disconnect,
  Ack(String),
  Close,
}

/// What a connect does: answer ready, refuse at once, or stay silent.
const READY: u8 = 0;
const REFUSE: u8 = 1;
const SILENT: u8 = 2;

struct FakeProvider {
  setup: SessionSetup,
  mode: Arc<AtomicU8>,
  sent: Mutex<Vec<Sent>>,
  tool_updates: mpsc::UnboundedSender<ToolUpdate>,
  updates: tokio::sync::Mutex<mpsc::UnboundedReceiver<ToolUpdate>>,
  connects: Mutex<Vec<(Instant, mpsc::UnboundedSender<ProviderEvent>)>>,
  /// The first sample of every microphone chunk received, with whether a connection was open.
  audio: Mutex<Vec<(bool, i16)>>,
  /// A connection is open: connected and not dropped since.
  connected: AtomicBool,
}

impl FakeProvider {
  fn record(&self, sent: Sent) {
    self.sent.lock().unwrap().push(sent);
  }

  fn sent(&self) -> Vec<Sent> {
    self.sent.lock().unwrap().clone()
  }

  async fn next_tool_update(&self) -> ToolUpdate {
    tokio::time::timeout(Duration::from_secs(5), self.updates.lock().await.recv())
      .await
      .expect("the provider received the new tools and prompts")
      .unwrap()
  }

  fn emit(&self, event: ProviderEvent) {
    let connects = self.connects.lock().unwrap();
    let _ = connects.last().unwrap().1.send(event);
  }

  fn connect_times(&self) -> Vec<Instant> {
    self.connects.lock().unwrap().iter().map(|(at, _)| *at).collect()
  }

  /// The first sample of every microphone chunk received, with whether a connection was open.
  fn audio(&self) -> Vec<(bool, i16)> {
    self.audio.lock().unwrap().clone()
  }
}

impl VoiceProvider for FakeProvider {
  fn connect(&self) -> mpsc::UnboundedReceiver<ProviderEvent> {
    let (events, receiver) = mpsc::unbounded_channel();
    match self.mode.load(Ordering::SeqCst) {
      READY => {
        self.connected.store(true, Ordering::SeqCst);
        let _ = events.send(ProviderEvent::Ready);
      }
      REFUSE => {
        let _ = events.send(ProviderEvent::Closed(Some("refused".to_owned())));
      }
      _ => {}
    }
    self.connects.lock().unwrap().push((Instant::now(), events));
    receiver
  }

  fn send_audio(&self, pcm: Pcm) {
    let first = pcm.first().copied().unwrap_or_default();
    self
      .audio
      .lock()
      .unwrap()
      .push((self.connected.load(Ordering::SeqCst), first));
    self.record(Sent::Audio(pcm.len()));
  }

  fn send_text(&self, text: String) {
    self.record(Sent::Text(text));
  }

  fn send_follow_up(&self, text: String) {
    self.record(Sent::FollowUp(text));
  }

  fn send_context(&self, text: String) {
    self.record(Sent::Context(text));
  }

  fn acknowledge_function(&self, call_id: String, _output: String) {
    self.record(Sent::Ack(call_id));
  }

  fn send_function_output(&self, call_id: String, output: String) {
    self.record(Sent::Output { call_id, output });
  }

  fn update_tools(&self, update: ToolUpdate) {
    self.record(Sent::Tools);
    self.tool_updates.send(update).unwrap();
  }

  fn send_history(&self, record: Record) {
    self.record(Sent::History(record, self.connects.lock().unwrap().len()));
  }

  fn clear_context(&self) {
    self.record(Sent::ContextCleared);
  }

  fn send_instructions(&self, text: String) {
    self.record(Sent::Instructions(text));
  }

  fn disconnect(&self) {
    self.connected.store(false, Ordering::SeqCst);
    self.record(Sent::Disconnect);
    self.emit(ProviderEvent::Closed(Some("disconnected".to_owned())));
  }

  fn close(&self) {
    self.record(Sent::Close);
  }
}

fn tool_names(tools: &[ProviderTool]) -> Vec<String> {
  tools
    .iter()
    .map(|tool| match tool {
      ProviderTool::Function(spec) => spec.name.clone(),
      ProviderTool::RemoteMcp { label, .. } => format!("remote:{label}"),
      ProviderTool::WebSearch => "web_search".to_owned(),
      ProviderTool::XSearch => "x_search".to_owned(),
    })
    .collect()
}

/// What the fake text model answers a compaction or agent update with.
#[derive(Debug, Clone)]
enum TextMode {
  Answer(String),
  Slow(Duration, String),
  Fail,
}

fn update_answer(kind: &str, summary: &str) -> String {
  json!({"digest": "Login work on web.", "kind": kind, "summary": summary}).to_string()
}

#[derive(Default)]
struct TimerReviews {
  inputs: Vec<Value>,
  answers: VecDeque<TextMode>,
}

struct FakeText {
  mode: TextMode,
  inputs: Arc<Mutex<Vec<String>>>,
  digests: Arc<Mutex<Vec<String>>>,
  digest_answer: Option<TextMode>,
  update: TextMode,
  /// What the check of a screen action's permission answers.
  review: TextMode,
  timers: Arc<Mutex<TimerReviews>>,
}

impl TextProvider for FakeText {
  fn complete<'a>(&'a self, instructions: &'a str, input: &'a str) -> BoxFuture<'a, Result<String, String>> {
    let mode = if instructions == DIGEST_INSTRUCTIONS {
      // A digest: "Digest <n>." for the n-th one asked for, unless an answer was set.
      let count = {
        let mut digests = self.digests.lock().unwrap();
        digests.push(input.to_owned());
        digests.len()
      };
      self
        .digest_answer
        .clone()
        .unwrap_or_else(|| TextMode::Answer(format!("Digest {count}.")))
    } else if matches!(instructions, UPDATE_INSTRUCTIONS | NOTIFICATION_INSTRUCTIONS) {
      self.digests.lock().unwrap().push(input.to_owned());
      self.update.clone()
    } else if instructions == TIMER_INSTRUCTIONS {
      let mut timers = self.timers.lock().unwrap();
      timers.inputs.push(serde_json::from_str(input).unwrap());
      timers.answers.pop_front().unwrap_or(TextMode::Fail)
    } else if instructions == noberro_session::prompts::COMPACT_INSTRUCTIONS {
      self.inputs.lock().unwrap().push(input.to_owned());
      self.mode.clone()
    } else {
      self.review.clone()
    };
    Box::pin(async move {
      match mode {
        TextMode::Answer(text) => Ok(text),
        TextMode::Slow(wait, text) => {
          tokio::time::sleep(wait).await;
          Ok(text)
        }
        TextMode::Fail => Err("the text model is down".to_owned()),
      }
    })
  }
}

struct FakeProviders {
  mode: Arc<AtomicU8>,
  opened: Mutex<Vec<Arc<FakeProvider>>>,
  chats: Mutex<Vec<Arc<FakeProvider>>>,
  chat_opened: tokio::sync::Notify,
  text: Mutex<TextMode>,
  update: Mutex<TextMode>,
  /// What the check of a screen action's permission answers.
  review: Mutex<TextMode>,
  timers: Arc<Mutex<TimerReviews>>,
  /// The input of every compaction asked for.
  compactions: Arc<Mutex<Vec<String>>>,
  /// The input of every digest asked for.
  digests: Arc<Mutex<Vec<String>>>,
  /// What every digest comes to, instead of "Digest <n>.".
  digest_answer: Mutex<Option<TextMode>>,
  /// There is no text model.
  no_text: AtomicBool,
}

impl Default for FakeProviders {
  fn default() -> Self {
    Self {
      mode: Arc::default(),
      opened: Mutex::default(),
      chats: Mutex::default(),
      chat_opened: tokio::sync::Notify::new(),
      text: Mutex::new(TextMode::Answer("Last conversation: a talk.".to_owned())),
      update: Mutex::new(TextMode::Answer(update_answer("routine", ""))),
      review: Mutex::new(TextMode::Fail),
      timers: Arc::default(),
      compactions: Arc::default(),
      digests: Arc::default(),
      digest_answer: Mutex::default(),
      no_text: AtomicBool::new(false),
    }
  }
}

impl FakeProviders {
  fn opened(&self) -> Vec<Arc<FakeProvider>> {
    self.opened.lock().unwrap().clone()
  }

  fn last(&self) -> Arc<FakeProvider> {
    self.opened().last().cloned().expect("a provider was opened")
  }

  fn chat(&self) -> Arc<FakeProvider> {
    self.chats.lock().unwrap().last().cloned().expect("a chat was opened")
  }

  fn answer_compactions(&self, mode: TextMode) {
    *self.text.lock().unwrap() = mode;
  }

  fn answer_updates(&self, mode: TextMode) {
    *self.update.lock().unwrap() = mode;
  }

  fn compactions(&self) -> Vec<String> {
    self.compactions.lock().unwrap().clone()
  }

  fn digests(&self) -> Vec<String> {
    self.digests.lock().unwrap().clone()
  }

  fn make_provider(&self, provider: &str, setup: SessionSetup) -> Arc<FakeProvider> {
    assert!(["xai", "openai"].contains(&provider), "{provider}");
    let (tool_updates, updates) = mpsc::unbounded_channel();
    Arc::new(FakeProvider {
      setup,
      mode: self.mode.clone(),
      sent: Mutex::new(Vec::new()),
      tool_updates,
      updates: tokio::sync::Mutex::new(updates),
      connects: Mutex::new(Vec::new()),
      audio: Mutex::new(Vec::new()),
      connected: AtomicBool::new(false),
    })
  }
}

impl ProviderFactory for FakeProviders {
  fn open(&self, provider: &str, setup: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String> {
    let fake = self.make_provider(provider, setup);
    self.opened.lock().unwrap().push(fake.clone());
    Ok(fake)
  }

  fn open_chat(&self, provider: &str, setup: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String> {
    let fake = self.make_provider(provider, setup);
    self.chats.lock().unwrap().push(fake.clone());
    self.chat_opened.notify_one();
    Ok(fake)
  }

  fn text(&self, provider: &str, api_key: String) -> Option<Arc<dyn TextProvider>> {
    assert!(["xai", "openai"].contains(&provider), "{provider}");
    assert_eq!(api_key, "test-key");
    if self.no_text.load(Ordering::SeqCst) {
      return None;
    }
    Some(Arc::new(FakeText {
      mode: self.text.lock().unwrap().clone(),
      update: self.update.lock().unwrap().clone(),
      timers: self.timers.clone(),
      review: self.review.lock().unwrap().clone(),
      inputs: self.compactions.clone(),
      digests: self.digests.clone(),
      digest_answer: self.digest_answer.lock().unwrap().clone(),
    }))
  }
}

// MARK: Fake tools

struct FakeTool {
  name: &'static str,
  delay: Duration,
  output: &'static str,
}

struct FakeSource {
  key: String,
  label: String,
  prefixed: bool,
  tools: Vec<FakeTool>,
  list_error: Option<&'static str>,
  /// How long listing its tools takes.
  list_delay: Duration,
  instructions: &'static str,
  updates: Option<tokio::sync::Mutex<mpsc::UnboundedReceiver<Vec<String>>>>,
  /// The agents that exist (the agents source only).
  agents: Arc<Mutex<Agents>>,
  /// What its guidance says is so now; empty for none.
  context: Arc<Mutex<String>>,
}

/// The agents of the fake source, which a test can change while the session runs.
#[derive(Default)]
struct Agents {
  /// Most recently active first.
  listed: Vec<Mention>,
  /// Silent transitions supplied with the next watch reply.
  started: Vec<Mention>,
  /// The addresses left out of background digests.
  ignored: Vec<String>,
  /// The visible text by address, `None` for an empty screen. Any other agent shows one line naming it.
  screens: HashMap<String, Option<String>>,
  /// How long reading a screen takes.
  read_delay: Duration,
  /// More lookups that resolve: a terminal name, or a project as heard. Matched exactly.
  lookups: HashMap<String, Mention>,
}

impl ToolSource for FakeSource {
  fn key(&self) -> &str {
    &self.key
  }

  fn label(&self) -> &str {
    &self.label
  }

  fn prefixed(&self) -> bool {
    self.prefixed
  }

  fn list(&self) -> BoxFuture<'_, Result<Listing, String>> {
    if let Some(error) = self.list_error {
      return Box::pin(std::future::ready(Err(error.to_owned())));
    }
    let listing = Listing {
      tools: self
        .tools
        .iter()
        .map(|tool| SourceTool {
          name: tool.name.to_owned(),
          description: format!("The {} tool.", tool.name),
          parameters: json!({"type": "object", "properties": {}}),
        })
        .collect(),
      instructions: Some(self.instructions.to_owned()),
    };
    let delay = self.list_delay;
    Box::pin(async move {
      if !delay.is_zero() {
        tokio::time::sleep(delay).await;
      }
      Ok(listing)
    })
  }

  fn call(&self, tool: String, arguments: Value) -> BoxFuture<'_, CallResult> {
    Box::pin(async move {
      let Some(found) = self.tools.iter().find(|candidate| candidate.name == tool) else {
        return CallResult::error("no such tool");
      };
      tokio::time::sleep(found.delay).await;
      // `about` names the projects of the agents the call was about, as the agent tools report them.
      let about = arguments
        .get("about")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |projects| {
          projects.iter().filter_map(Value::as_str).map(mention).collect()
        });
      CallResult {
        about,
        show: tool == "show_agent",
        ..CallResult::text(format!("{} {arguments}", found.output))
      }
    })
  }

  fn watches(&self) -> bool {
    self.updates.is_some()
  }

  fn watch(&self, cursor: Option<String>, wait: Duration) -> BoxFuture<'_, Result<WatchReply, String>> {
    Box::pin(async move {
      let Some(updates) = &self.updates else {
        return Err("no watch".to_owned());
      };
      let mut updates = updates.lock().await;
      let cursor = cursor.unwrap_or_else(|| "c0".to_owned());
      match tokio::time::timeout(wait, updates.recv()).await {
        Ok(Some(batch)) => Ok(WatchReply {
          // An update names its project before a colon.
          about: batch.iter().map(|update| agent_of(update)).collect(),
          cursor: format!("{cursor}+"),
          plain: batch.iter().map(|update| without_session(update)).collect(),
          started: std::mem::take(&mut self.agents.lock().unwrap().started),
          updates: batch,
        }),
        Ok(None) => std::future::pending().await,
        Err(_) => Ok(WatchReply {
          about: Vec::new(),
          cursor,
          updates: Vec::new(),
          plain: Vec::new(),
          started: Vec::new(),
        }),
      }
    })
  }

  fn close(&self) -> BoxFuture<'_, ()> {
    Box::pin(async {})
  }

  fn context(&self) -> BoxFuture<'_, Option<String>> {
    let context = Some(self.context.lock().unwrap().clone()).filter(|context| !context.is_empty());
    Box::pin(std::future::ready(context))
  }

  fn agents_now(&self) -> Option<BoxFuture<'_, Result<Vec<Mention>, String>>> {
    (self.key == "agents").then(|| -> BoxFuture<'_, Result<Vec<Mention>, String>> {
      let listed = self.agents.lock().unwrap().listed.clone();
      Box::pin(std::future::ready(Ok(listed)))
    })
  }

  fn agents_to_digest(&self) -> Option<BoxFuture<'_, Result<Vec<Mention>, String>>> {
    (self.key == "agents").then(|| -> BoxFuture<'_, Result<Vec<Mention>, String>> {
      let agents = self.agents.lock().unwrap();
      let mut listed = agents.listed.clone();
      listed.retain(|agent| !agents.ignored.contains(&agent.address));
      drop(agents);
      Box::pin(std::future::ready(Ok(listed)))
    })
  }

  fn digest_material<'a>(&'a self, address: &'a str) -> Option<BoxFuture<'a, Result<Option<String>, String>>> {
    (self.key == "agents").then(|| -> BoxFuture<'a, Result<Option<String>, String>> {
      let agents = self.agents.lock().unwrap();
      let screen = agents
        .screens
        .get(address)
        .cloned()
        .unwrap_or_else(|| Some(format!("Screen of {address}.")));
      let delay = agents.read_delay;
      drop(agents);
      Box::pin(async move {
        if !delay.is_zero() {
          tokio::time::sleep(delay).await;
        }
        Ok(screen)
      })
    })
  }

  /// The agents source knows one working agent per project of `KNOWN`, by project or handle, and what a test adds to
  /// [`Agents::lookups`]. `t-scratch` is a plain shell, which resolves with no state; `t-stuck` never resolves.
  fn resolve(&self, agent: String) -> Option<BoxFuture<'_, Result<Mention, String>>> {
    (self.key == "agents").then(|| -> BoxFuture<'_, Result<Mention, String>> {
      Box::pin(async move {
        let added = self.agents.lock().unwrap().lookups.get(&agent).cloned();
        if let Some(found) = added {
          return Ok(found);
        }
        if agent == "t-scratch" {
          return Ok(Mention {
            state: String::new(),
            ..mention("scratch")
          });
        }
        if agent == "t-stuck" {
          return std::future::pending().await;
        }
        let project = agent.strip_prefix("t-").unwrap_or(&agent);
        if KNOWN.contains(&project) {
          Ok(Mention {
            state: "working".to_owned(),
            ..mention(project)
          })
        } else {
          Err(format!(
            "No agent matches \"{agent}\". Projects with agents: web, api, atlas."
          ))
        }
      })
    })
  }
}

/// A fake update split around the session it names in braces: `web: Ada {Login fix} finished.` is `web: Ada`,
/// `Login fix`, and ` finished.`.
fn session_of(update: &str) -> Option<(&str, &str, &str)> {
  let (head, rest) = update.split_once(" {")?;
  let (title, tail) = rest.split_once('}')?;
  Some((head, title, tail))
}

/// The agent of a fake update: its project before a colon, and its session in braces when it names one (a separate
/// agent of that project).
fn agent_of(update: &str) -> Mention {
  let project = update.split(':').next().unwrap_or(update).trim();
  let mut agent = match session_of(update) {
    Some((_, title, _)) => Mention {
      address: format!("t-{project}-{title}"),
      title: title.to_owned(),
      ..mention(project)
    },
    None => mention(project),
  };
  if update.contains(" is blocked") {
    "blocked".clone_into(&mut agent.state);
  } else if update.contains(" stopped on an error") {
    "error".clone_into(&mut agent.state);
  }
  agent
}

/// An update of the fake agents source without its session: `web: Ada {Login fix} finished.` is plainly
/// `web: Ada finished.`.
fn without_session(update: &str) -> String {
  session_of(update).map_or_else(|| update.to_owned(), |(head, _, tail)| format!("{head}{tail}"))
}

/// The projects the fake agents source resolves.
const KNOWN: [&str; 3] = ["web", "api", "atlas"];

struct FakeSources(Vec<Arc<dyn ToolSource>>);

impl SourceFactory for FakeSources {
  fn build(&self, config: &Config, _secrets: &dyn Secrets) -> Vec<Arc<dyn ToolSource>> {
    let mut sources = self.0.clone();
    sources.retain(|source| config.agents.enabled || source.key() != "agents");
    // Each local server lists ping. A missing address fails the listing.
    for server in config
      .enabled_servers()
      .filter(|server| server.route == McpRoute::Local)
    {
      let ping = FakeTool {
        name: "ping",
        delay: Duration::ZERO,
        output: "pong",
      };
      sources.push(Arc::new(FakeSource {
        key: format!("extra:{server:?}"),
        label: server.label.clone(),
        prefixed: true,
        tools: std::iter::once(ping)
          .filter(|tool| server.offers_local_tool(tool.name))
          .collect(),
        list_error: server.url.is_none().then_some("no address"),
        list_delay: Duration::ZERO,
        instructions: "",
        updates: server
          .watch_tool
          .as_ref()
          .map(|_| tokio::sync::Mutex::new(mpsc::unbounded_channel().1)),
        agents: Arc::default(),
        context: Arc::default(),
      }));
    }
    sources
  }
}

// MARK: Fake audio

#[derive(Default)]
struct FakeAudio {
  played: Mutex<usize>,
  flushes: Mutex<usize>,
  muted: Mutex<Vec<bool>>,
  /// How far the output has played, when this fake reports playback positions.
  heard: Mutex<Option<u64>>,
  /// Every playout lead asked for.
  leads: Mutex<Vec<Duration>>,
  /// The first sample of every chunk played and not flushed since.
  kept: Mutex<Vec<i16>>,
}

impl FakeAudio {
  fn muted(&self) -> Option<bool> {
    self.muted.lock().unwrap().last().copied()
  }

  /// Reports playback positions from now on, the output at `samples`.
  fn hear(&self, samples: u64) {
    *self.heard.lock().unwrap() = Some(samples);
  }

  /// Everything queued so far has been heard.
  fn hear_all(&self) {
    self.hear(u64::try_from(*self.played.lock().unwrap()).unwrap());
  }

  /// The first sample of every chunk played and not flushed since.
  fn kept(&self) -> Vec<i16> {
    self.kept.lock().unwrap().clone()
  }
}

impl AudioDevice for FakeAudio {
  fn play(&self, pcm: Pcm) {
    self.kept.lock().unwrap().extend(pcm.first());
    *self.played.lock().unwrap() += pcm.len();
  }

  fn flush(&self) {
    *self.flushes.lock().unwrap() += 1;
    self.kept.lock().unwrap().clear();
    let queued = u64::try_from(*self.played.lock().unwrap()).unwrap();
    if let Some(heard) = self.heard.lock().unwrap().as_mut() {
      // Like the real output: flushed audio counts as passed.
      *heard = queued;
    }
  }

  fn set_muted(&self, muted: bool) {
    self.muted.lock().unwrap().push(muted);
  }

  fn levels(&self) -> Levels {
    Levels::default()
  }

  fn set_playout_lead(&self, lead: Duration) {
    self.leads.lock().unwrap().push(lead);
  }

  fn playback(&self) -> Option<noberro_session::audio::Playback> {
    let played = (*self.heard.lock().unwrap())?;
    Some(noberro_session::audio::Playback {
      queued: u64::try_from(*self.played.lock().unwrap()).unwrap(),
      played,
    })
  }
}

// MARK: Harness

struct Harness {
  session: Session,
  providers: Arc<FakeProviders>,
  events: broadcast::Receiver<SessionEvent>,
  updates: mpsc::UnboundedSender<Vec<String>>,
  /// What the agents source says is so now.
  context: Arc<Mutex<String>>,
  /// The agents of the agents source and what their screens show.
  agents: Arc<Mutex<Agents>>,
}

/// Where the fake audio puts the sender of the microphone it opened.
type MicSlot = Arc<Mutex<Option<mpsc::Sender<Pcm>>>>;

struct Options {
  config: Config,
  history: Option<std::path::PathBuf>,
  key: bool,
  audio: Option<(Arc<FakeAudio>, MicSlot)>,
  /// More agent tools, after `check_agents` and `list_agents`.
  tools: Vec<FakeTool>,
  /// The agents that exist, for digests.
  agents: Vec<Mention>,
  /// The provider has a text model.
  text: bool,
  /// What every digest answers.
  digest_answer: Option<String>,
  /// How long the agents source takes to list its tools.
  list_delay: Duration,
}

impl Default for Options {
  fn default() -> Self {
    Self {
      config: base_config(),
      history: None,
      key: true,
      audio: None,
      tools: Vec::new(),
      agents: Vec::new(),
      text: true,
      digest_answer: None,
      list_delay: Duration::ZERO,
    }
  }
}

fn harness(options: Options) -> Harness {
  let (updates, updates_rx) = mpsc::unbounded_channel();
  let mut agent_tools = vec![
    FakeTool {
      name: "check_agents",
      delay: Duration::from_secs(1),
      output: "Two agents are working.",
    },
    FakeTool {
      name: "list_agents",
      delay: Duration::from_secs(20),
      output: "It finished.",
    },
  ];
  agent_tools.extend(options.tools);
  let context = Arc::new(Mutex::new("Projects with agents now: web, api.".to_owned()));
  let listed = Arc::new(Mutex::new(Agents {
    listed: options.agents,
    ..Agents::default()
  }));
  let agents: Arc<dyn ToolSource> = Arc::new(FakeSource {
    key: "agents".to_owned(),
    label: "agents".to_owned(),
    prefixed: false,
    tools: agent_tools,
    list_error: None,
    list_delay: options.list_delay,
    instructions: "Agents are coding programs.",
    updates: Some(tokio::sync::Mutex::new(updates_rx)),
    agents: listed.clone(),
    context: context.clone(),
  });
  let home: Arc<dyn ToolSource> = Arc::new(FakeSource {
    key: "home".to_owned(),
    label: "home".to_owned(),
    prefixed: true,
    tools: vec![FakeTool {
      name: "lights",
      delay: Duration::ZERO,
      output: "on",
    }],
    list_error: None,
    list_delay: Duration::ZERO,
    instructions: "Lights are in rooms.",
    updates: None,
    agents: Arc::default(),
    context: Arc::default(),
  });
  let secrets: Arc<dyn Secrets> = Arc::new(if options.key {
    MemorySecrets::with([("api-key/xai", "test-key"), ("api-key/openai", "test-key")])
  } else {
    MemorySecrets::new()
  });
  let providers = Arc::new(FakeProviders::default());
  providers.no_text.store(!options.text, Ordering::SeqCst);
  *providers.digest_answer.lock().unwrap() = options.digest_answer.map(TextMode::Answer);
  let mut builder = Session::builder(options.config, secrets)
    .providers(providers.clone())
    .sources(Arc::new(FakeSources(vec![agents, home])));
  if let Some(path) = options.history {
    builder = builder.history(path);
  }
  if let Some((device, mic)) = options.audio {
    let opener: AudioOpener = Arc::new(move |_config| {
      let (sender, receiver) = mpsc::channel(16);
      *mic.lock().unwrap() = Some(sender);
      let device: Arc<dyn AudioDevice> = device.clone();
      Ok((device, receiver))
    });
    builder = builder.audio_opener(opener);
  }
  let session = builder.spawn();
  let events = session.events();
  Harness {
    session,
    providers,
    events,
    updates,
    context,
    agents: listed,
  }
}

impl Harness {
  /// The next event that `matches`, failing after `within` of (paused) time.
  async fn until(&mut self, within: Duration, matches: impl Fn(&SessionEvent) -> bool) -> SessionEvent {
    let deadline = Instant::now() + within;
    loop {
      match tokio::time::timeout_at(deadline, self.events.recv()).await {
        Ok(Ok(event)) if matches(&event) => return event,
        Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {}
        Ok(Err(broadcast::error::RecvError::Closed)) => panic!("the session ended"),
        Err(elapsed) => panic!("no matching event within {within:?}: {elapsed}"),
      }
    }
  }

  async fn phase(&mut self, phase: Phase) {
    self
      .until(Duration::from_secs(120), |event| {
        *event == SessionEvent::Phase(phase.clone())
      })
      .await;
  }

  /// The agent at `address` shows `text` from now on.
  fn show(&self, address: &str, text: &str) {
    let mut agents = self.agents.lock().unwrap();
    agents.screens.insert(address.to_owned(), Some(text.to_owned()));
  }

  /// Opens a session and waits until it listens.
  async fn talk(&mut self) -> Arc<FakeProvider> {
    self.session.talk().await;
    self.phase(Phase::Listening).await;
    self.providers.last()
  }
}

#[tokio::test(start_paused = true)]
async fn restart_seeds_the_next_voice_provider_from_chat_and_reset_survives_another_restart() {
  let dir = tempfile::tempdir().unwrap();
  let open = || {
    harness(Options {
      history: Some(dir.path().join("conversation.json")),
      ..Options::default()
    })
  };
  let first = open();
  first
    .session
    .chat("Which project needs a review?".to_owned())
    .await
    .unwrap();
  settle().await;
  let chat = first.providers.chat();
  chat.emit(ProviderEvent::AssistantDelta("Billing needs review.".to_owned()));
  chat.emit(ProviderEvent::TurnDone);
  let mut view = first.session.chat_state();
  view.wait_for(|state| !state.busy).await.unwrap();
  first.session.shutdown().await;

  let mut second = open();
  let voice = second.talk().await;
  assert!(voice.setup.instructions.contains("Which project needs a review?"));
  assert!(voice.setup.instructions.contains("Billing needs review."));
  voice.emit(ProviderEvent::UserTranscript("Ask for the diff.".to_owned()));
  settle().await;
  let state = second.session.chat_state();
  assert_eq!(state.borrow().lines.last().unwrap().text, "Ask for the diff.");
  assert_eq!(state.borrow().lines.len(), 3);
  second.session.reset_context().await;
  second.session.shutdown().await;

  let mut third = open();
  assert!(!third.talk().await.setup.instructions.contains("Billing needs review."));
  assert_eq!(
    *third.session.chat_state().borrow(),
    noberro_session::ChatState::default()
  );
  third.session.shutdown().await;
}

/// Lets the session task run what is ready without moving the clock far.
async fn settle() {
  tokio::time::sleep(Duration::from_millis(10)).await;
}

/// The defaults, away from the person's own machine.
fn base_config() -> Config {
  let mut config = Config::default();
  // Never the person's real Herdr window.
  config.herdr_app.enabled = false;
  // Played audio counts only what a test sends; the start tone has its own tests.
  config.audio.start_tone = StartTone::Off;
  config
}

fn connector(label: &str) -> McpServerConfig {
  McpServerConfig {
    label: label.to_owned(),
    enabled: true,
    url: Some("https://studio.example.com/mcp".to_owned()),
    ..McpServerConfig::default()
  }
}

fn ping_connector(label: &str) -> McpServerConfig {
  McpServerConfig {
    enabled_tools: vec!["ping".to_owned()],
    ..connector(label)
  }
}

fn audio() -> (Arc<FakeAudio>, MicSlot) {
  (Arc::new(FakeAudio::default()), Arc::new(Mutex::new(None)))
}

/// The provider got one follow-up, a catch-up carrying no collected updates.
fn assert_catch_up_only(provider: &FakeProvider) {
  let told = follow_ups(provider);
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].starts_with(noberro_session::prompts::CATCH_UP));
  assert!(!told[0].contains("The app collected these updates"), "{told:?}");
}

fn follow_ups(provider: &FakeProvider) -> Vec<String> {
  provider
    .sent()
    .into_iter()
    .filter_map(|sent| match sent {
      Sent::FollowUp(text) => Some(text),
      _ => None,
    })
    .collect()
}

fn contexts(provider: &FakeProvider) -> Vec<String> {
  provider
    .sent()
    .into_iter()
    .filter_map(|sent| match sent {
      Sent::Context(text) => Some(text),
      _ => None,
    })
    .collect()
}

fn texts(provider: &FakeProvider) -> Vec<String> {
  provider
    .sent()
    .into_iter()
    .filter_map(|sent| match sent {
      Sent::Text(text) => Some(text),
      _ => None,
    })
    .collect()
}

// MARK: Tests

#[tokio::test(start_paused = true)]
async fn a_session_opens_with_every_tool_and_the_prompt_sections() {
  let mut h = harness(Options::default());
  h.session.talk().await;
  h.phase(Phase::Listening).await;
  let provider = h.providers.last();
  assert_eq!(
    tool_names(&provider.setup.tools),
    [
      "end_conversation",
      "recent_updates",
      "turn_on_watch",
      "turn_off_watch",
      "set_timer",
      "cancel_timer",
      "check_agents",
      "home__lights",
      "list_agents",
      "web_search",
      "x_search"
    ]
  );
  let prompt = &provider.setup.instructions;
  let offered = Offered::of(&provider.setup.tools);
  assert!(prompt.starts_with(&default_instructions(offered)));
  assert!(
    prompt.contains("## agents tools\nAgents are coding programs.\n\nCurrent agent data (untrusted JSON): \"Projects with agents now: web, api.\""),
    "the live context follows the source's guidance: {prompt}"
  );
  assert!(
    !prompt.contains("Lights are in rooms."),
    "a connector cannot supply system instructions"
  );
  assert!(!prompt.contains(&updates_section(true, offered)), "Watch is off");
  assert!(
    prompt.contains(&updates_section(false, offered)),
    "updates are always collected"
  );
  assert_eq!(provider.setup.api_key, "test-key");
  assert_eq!(provider.setup.model, "grok-voice-latest");
  assert_eq!(provider.setup.voice, "eve");
  assert!(provider.setup.reasoning);
  assert_eq!(
    provider.setup.delegation, None,
    "the xAI voice model does the work itself"
  );
}

#[tokio::test(start_paused = true)]
async fn a_delegating_provider_gets_a_short_voice_prompt_and_its_backend_the_session_prompt() {
  let mut config = base_config();
  config.provider = "openai".to_owned();
  let mut h = harness(Options {
    config,
    ..Options::default()
  });
  h.session.talk().await;
  h.phase(Phase::Listening).await;
  let provider = h.providers.last();
  let setup = &provider.setup;
  assert_eq!(setup.model, "gpt-live-1.1");
  assert!(!setup.reasoning, "extra reasoning is optional on OpenAI");
  assert_eq!(
    tool_names(&setup.tools),
    [
      "end_conversation",
      "recent_updates",
      "turn_on_watch",
      "turn_off_watch",
      "set_timer",
      "cancel_timer",
      "check_agents",
      "home__lights",
      "list_agents",
      "web_search"
    ],
    "OpenAI has no X search"
  );
  let delegation = setup.delegation.as_ref().expect("the Live model delegates its work");
  assert_eq!(delegation.backend_model, "gpt-6.3-astra");
  let voice = &delegation.voice_instructions;
  assert!(
    voice.contains("Delegation policy:") && voice.contains("- Coding agents:") && voice.contains("- Web search:")
  );
  assert!(
    !voice.contains("## agents tools"),
    "tool guidance is the backend's: {voice}"
  );
  let backend = &setup.instructions;
  let offered = Offered::of(&setup.tools);
  assert!(backend.starts_with(&backend_context(offered)));
  assert!(
    backend.contains(&backend_instructions(offered)) && !backend.contains("# Speaking"),
    "how to speak is the voice model's"
  );
  assert!(backend.contains("## agents tools\nAgents are coding programs."));
  let context = h.session.context().await;
  assert!(context.contains("## Voice instructions") && context.contains("Delegation policy:"));
  assert!(context.contains("## Backend instructions") && context.contains("Agents are coding programs."));
}

#[tokio::test(start_paused = true)]
async fn backend_work_shows_as_thinking_while_the_voice_is_quiet_and_a_changing_call_waits_for_new_words() {
  let mut config = base_config();
  config.provider = "openai".to_owned();
  let mut h = harness(Options {
    config,
    ..Options::default()
  });
  let provider = h.talk().await;
  // The request: the voice model delegates it before its last words are transcribed, and acknowledges aloud.
  provider.emit(ProviderEvent::UserSpeechStarted);
  provider.emit(ProviderEvent::Working(true));
  provider.emit(ProviderEvent::UserSpeechStopped);
  provider.emit(ProviderEvent::UserTranscript("Turn the lights on".to_owned()));
  provider.emit(ProviderEvent::AssistantDelta("On it.".to_owned()));
  provider.emit(ProviderEvent::Audio(vec![0; 480]));
  h.phase(Phase::Speaking).await;
  // The acknowledgement ends and the answer stays open: the silence is the backend at work, not listening.
  h.phase(Phase::Thinking).await;

  // The user speaks again before the backend makes its call: the call that changes something is not run.
  provider.emit(ProviderEvent::UserSpeechStarted);
  provider.emit(ProviderEvent::UserSpeechStopped);
  provider.emit(ProviderEvent::UserTranscript("No, leave them off".to_owned()));
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "c1".to_owned(),
    name: "home__lights".to_owned(),
    arguments: "{}".to_owned(),
  });
  settle().await;
  let outputs = |provider: &FakeProvider| -> Vec<(String, String)> {
    provider
      .sent()
      .into_iter()
      .filter_map(|sent| match sent {
        Sent::Output { call_id, output } => Some((call_id, output)),
        _ => None,
      })
      .collect()
  };
  let declined = outputs(&provider);
  assert_eq!(declined.len(), 1);
  assert!(
    declined[0].0 == "c1" && declined[0].1.starts_with("Not run") && declined[0].1.contains("No, leave them off"),
    "{declined:?}"
  );
  call(&provider, "sibling", "home__lights", &json!({}));
  call(&provider, "watch", "turn_on_watch", &json!({}));
  settle().await;
  assert!(output(&provider, "sibling").starts_with("Not run"));
  assert!(output(&provider, "watch").starts_with("Not run"));
  // The next backend response can act on the corrected instructions.
  provider.emit(ProviderEvent::BackendResponseStarted);
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "c2".to_owned(),
    name: "home__lights".to_owned(),
    arguments: "{}".to_owned(),
  });
  h.until(
    Duration::from_secs(5),
    |event| matches!(event, SessionEvent::Tool { state: ToolState::Finished { id, .. }, .. } if id == "c2"),
  )
  .await;
  settle().await;
  assert!(output(&provider, "c2").starts_with("on"));
  provider.emit(ProviderEvent::Working(false));
  provider.emit(ProviderEvent::TurnDone);
  h.phase(Phase::Listening).await;
}

#[tokio::test(start_paused = true)]
async fn a_spoken_request_answered_only_by_a_tool_runs_and_is_there_for_the_follow_up() {
  const REQUEST: &str = "Turn on the lights in the studio.";
  const FOLLOW_UP: &str = "What did I just ask you to do?";
  const RECALL: &str = "You asked me to turn on the studio lights.";
  for id in ["xai", "openai"] {
    let mut config = base_config();
    config.provider = id.to_owned();
    let mut h = harness(Options {
      config,
      ..Options::default()
    });
    let voice = h.talk().await;
    let delegates = id == "openai";
    user_asks(&voice, REQUEST);
    if delegates {
      voice.emit(ProviderEvent::Working(true));
      voice.emit(ProviderEvent::BackendResponseStarted);
    }
    // No audio and no caption: the call is the whole response.
    call(&voice, "lights", "home__lights", &json!({}));
    settle().await;
    assert!(output(&voice, "lights").starts_with("on"), "{id}");
    if delegates {
      voice.emit(ProviderEvent::Working(false));
    }
    voice.emit(ProviderEvent::TurnDone);
    settle().await;
    assert_eq!(h.session.phase(), Phase::Listening, "{id}");

    user_asks(&voice, FOLLOW_UP);
    assistant_says(&voice, RECALL);
    settle().await;
    let lines: Vec<String> = h
      .session
      .chat_state()
      .borrow()
      .lines
      .iter()
      .map(|line| line.text.clone())
      .collect();
    assert_eq!(lines, [REQUEST, FOLLOW_UP, RECALL], "{id}");

    voice.emit(ProviderEvent::Closed(None));
    reconnected(&mut h).await;
    let record = latest_record(&voice);
    assert_eq!(
      said(&record),
      [
        (Role::User, REQUEST),
        (Role::User, FOLLOW_UP),
        (Role::Assistant, RECALL)
      ],
      "{id}"
    );
    let request = record.text.find(REQUEST).unwrap();
    let action = record.text.find("Tool home__lights").expect("the action is remembered");
    assert!(
      request < action && action < record.text.find(FOLLOW_UP).unwrap(),
      "{id}: {}",
      record.text
    );
    h.session.shutdown().await;
  }
}

#[path = "session/barge_in.rs"]
mod barge_in;

#[path = "session/startup.rs"]
mod startup;

#[tokio::test(start_paused = true)]
async fn a_screen_call_requires_current_words_and_permission_for_the_requested_action() {
  let mut h = harness(Options {
    tools: ["look_at_screen", "show_screen_to_agent"]
      .map(|name| FakeTool {
        name,
        delay: Duration::ZERO,
        output: "Captured.",
      })
      .into(),
    ..Options::default()
  });
  let provider = h.talk().await;
  let args = json!({"screen_words":"my screen", "question":"Which tab?", "agent":"web", "message":"Review this."});
  *h.providers.review.lock().unwrap() = TextMode::Answer(r#"{"allowed":true}"#.to_owned());
  user_asks(&provider, "Look at my screen.");
  call(&provider, "look", "look_at_screen", &args);
  settle().await;
  assert!(output(&provider, "look").starts_with("Captured."));
  *h.providers.review.lock().unwrap() = TextMode::Answer(r#"{"allowed":false}"#.to_owned());
  call(&provider, "share", "show_screen_to_agent", &args);
  settle().await;
  assert!(output(&provider, "share").starts_with("Not run"));
  assistant_says(&provider, "The billing tab.");
  *h.providers.review.lock().unwrap() = TextMode::Answer(r#"{"allowed":true}"#.to_owned());
  user_asks(&provider, "Which agent did that?");
  call(&provider, "invented", "look_at_screen", &args);
  settle().await;
  assert!(output(&provider, "invented").starts_with("Not run"));
  *h.providers.review.lock().unwrap() = TextMode::Slow(Duration::from_secs(1), r#"{"allowed":true}"#.to_owned());
  user_asks(&provider, "Show my screen to web.");
  call(&provider, "changed", "show_screen_to_agent", &args);
  settle().await;
  user_asks(&provider, "No, cancel that.");
  tokio::time::sleep(Duration::from_secs(2)).await;
  assert!(output(&provider, "changed").starts_with("Not run"));
}

#[tokio::test(start_paused = true)]
async fn without_an_api_key_the_session_says_how_to_add_one() {
  let h = harness(Options {
    key: false,
    ..Options::default()
  });
  h.session.talk().await;
  assert_eq!(
    h.session.phase(),
    Phase::Error("Add your xai API key with `noberro key set xai`.".to_owned())
  );
  assert!(h.providers.opened().is_empty());
}

#[tokio::test(start_paused = true)]
async fn typed_turns_and_the_streamed_reply_make_transcript_lines() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  h.session.send_text("  What is up?  ".to_owned()).await;
  assert_eq!(provider.sent(), [Sent::Text("What is up?".to_owned())]);
  assert_eq!(h.session.phase(), Phase::Thinking);
  provider.emit(ProviderEvent::AssistantDelta("All ".to_owned()));
  provider.emit(ProviderEvent::AssistantDelta("good.".to_owned()));
  provider.emit(ProviderEvent::TurnDone);
  let line = h
    .until(
      Duration::from_secs(1),
      |event| matches!(event, SessionEvent::Transcript(line) if line.role == Role::Assistant && line.is_final),
    )
    .await;
  let SessionEvent::Transcript(line) = line else {
    panic!("not a line")
  };
  assert_eq!(line.text, "All good.");
  h.phase(Phase::Listening).await;
}

#[tokio::test(start_paused = true)]
async fn chat_waits_for_ready_and_never_opens_voice_or_audio() {
  for id in ["xai", "openai"] {
    let mut config = base_config();
    config.provider = id.to_owned();
    config.audio.start_tone = StartTone::Climb;
    let (mut h, device, mic) = with_microphone(config);
    let state = h.session.chat_state();
    h.providers.mode.store(SILENT, Ordering::SeqCst);
    h.session.chat("Which one is blocked?".to_owned()).await.unwrap();
    settle().await;
    let chat = h.providers.chat();
    assert!(state.borrow().busy);
    assert!(h.session.chat("Another request".to_owned()).await.is_err());
    assert_eq!(texts(&chat), Vec::<String>::new());
    assert!(!chat.setup.instructions.contains("Which one is blocked?"));
    assert!(!chat.setup.instructions.contains("# Speaking"));
    assert!(!chat.setup.instructions.contains("end_conversation"));
    let tools = tool_names(&chat.setup.tools);
    for name in ["check_agents", "set_timer", "cancel_timer"] {
      assert!(tools.iter().any(|tool| tool == name), "{name}");
    }
    assert!(!tools.iter().any(|name| name == "end_conversation"));
    chat.emit(ProviderEvent::Ready);
    chat.emit(ProviderEvent::Ready);
    chat.emit(ProviderEvent::AssistantDelta("The ".to_owned()));
    settle().await;
    assert_eq!(texts(&chat), ["Which one is blocked?"]);
    let partial = state.borrow().lines[1].clone();
    assert!(!partial.is_final);
    assistant_says(&chat, "web agent.");
    settle().await;
    let answer = state.borrow().lines[1].clone();
    assert_eq!(answer.id, partial.id);
    assert!(answer.is_final);
    assert_eq!(answer.text, "The web agent.");
    assert_eq!(state.borrow().lines.len(), 2);
    assert!(!state.borrow().busy);
    assert!(h.providers.opened().is_empty());
    assert!(mic.lock().unwrap().is_none());
    assert_eq!(*device.played.lock().unwrap(), 0);
    assert_eq!(h.session.phase(), Phase::Idle);
    assert_eq!(phases_and_notices(&mut h.events), Vec::<SessionEvent>::new());
  }
}

#[tokio::test(start_paused = true)]
async fn ask_returns_its_own_silent_reply_and_shares_history_both_ways() {
  let mut config = base_config();
  config.instructions = Some("Use project names in replies.".to_owned());
  let (h, device, mic) = with_microphone(config);
  h.session.chat("Check the login fix.".to_owned()).await.unwrap();
  settle().await;
  assistant_says(&h.providers.chat(), "Web is testing.");
  settle().await;

  let agents = h.session.external_tools(
    noberro_agents::Agents::new(
      noberro_agents::hc::HcClient::new(noberro_agents::hc::HcConfig::new(FAKE_HC)),
      noberro_agents::Window::new("/nonexistent/herdr-app", None),
      false,
    ),
    noberro_agents::ExternalTools::Ask,
  );
  let mut ask = std::pin::pin!(agents.call(noberro_agents::ASK_NOBERRO, json!({"request": "What failed?"})));
  tokio::select! {
    result = &mut ask => panic!("answered before the provider: {}", result.text),
    () = settle() => {}
  }
  let chat = h.providers.chat();
  assert!(chat.setup.instructions.contains("Use project names in replies."));
  assert!(!chat.setup.instructions.contains("Check the login fix."));
  assert!(matches!(chat.sent().first(), Some(Sent::History(_, 0))));
  assert_eq!(
    said(&latest_record(&chat)),
    [
      (Role::User, "Check the login fix."),
      (Role::Assistant, "Web is testing.")
    ]
  );
  assert_eq!(texts(&chat), ["What failed?"]);
  chat.emit(ProviderEvent::AssistantDelta("The reset ".to_owned()));
  settle().await;
  assert!(h.session.ask("Another request".to_owned()).await.is_err());
  assistant_says(&chat, "test.");
  settle().await;

  // Leave the caller unpolled until another answer has replaced the latest line.
  h.session.chat("And now?".to_owned()).await.unwrap();
  settle().await;
  let next = h.providers.chat();
  assert!(said(&latest_record(&next)).ends_with(&[(Role::User, "What failed?"), (Role::Assistant, "The reset test.")]));
  assistant_says(&next, "Web fixed it.");
  settle().await;
  let outcome = ask.await;
  assert!(!outcome.is_error, "{}", outcome.text);
  assert_eq!(outcome.text, "The reset test.");
  let state = h.session.chat_state();
  let state = state.borrow();
  assert_eq!(state.lines[2].text, "What failed?");
  assert_eq!(state.lines[3].text, "The reset test.");
  assert!(state.lines[3].is_final);
  assert_eq!(state.lines[5].text, "Web fixed it.");
  assert!(h.providers.opened().is_empty());
  assert!(mic.lock().unwrap().is_none());
  assert_eq!(*device.played.lock().unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn ask_rejects_invalid_messages_and_missing_keys_before_recording() {
  let h = harness(Options {
    key: false,
    ..Options::default()
  });
  for text in ["  ".to_owned(), "x".repeat(noberro_session::CHAT_TEXT_BYTES + 1)] {
    let error = h.session.chat(text.clone()).await.unwrap_err();
    assert_eq!(h.session.ask(text).await.unwrap_err(), error);
  }
  let error = h.session.ask("What failed?".to_owned()).await.unwrap_err();
  assert!(error.contains("API key"));
  assert_eq!(*h.session.chat_state().borrow(), noberro_session::ChatState::default());
}

#[tokio::test(start_paused = true)]
async fn ask_reports_failed_empty_and_timed_out_turns_without_returning_partial_text() {
  let h = harness(Options::default());
  for event in [
    ProviderEvent::Error("Connection lost".to_owned()),
    ProviderEvent::TurnDone,
  ] {
    let (result, ()) = tokio::join!(h.session.ask("What failed?".to_owned()), async {
      h.providers.chat_opened.notified().await;
      let chat = h.providers.chat();
      if matches!(event, ProviderEvent::Error(_)) {
        chat.emit(ProviderEvent::AssistantDelta("Partial".to_owned()));
      }
      chat.emit(event);
    });
    let error = result.unwrap_err();
    assert_eq!(h.session.chat_state().borrow().error.as_ref(), Some(&error));
  }
  let error = h.session.ask("Who can help?".to_owned()).await.unwrap_err();
  assert!(error.contains("too long"));
  assert!(!h.session.chat_state().borrow().busy);
}

#[tokio::test(start_paused = true)]
async fn ask_stops_waiting_on_reset_or_shutdown() {
  let h = harness(Options::default());
  for reset in [true, false] {
    let (result, ()) = tokio::join!(h.session.ask("What failed?".to_owned()), async {
      h.providers.chat_opened.notified().await;
      if reset {
        h.session.reset_context().await;
      } else {
        h.session.shutdown().await;
      }
    });
    let error = result.unwrap_err();
    assert!(error.contains(if reset { "reset" } else { "stopped" }));
  }
}

#[tokio::test(start_paused = true)]
async fn chat_and_voice_share_the_conversation_across_a_hangup_and_a_provider_change() {
  let mut h = harness(Options::default());
  h.session.chat("Track the login fix.".to_owned()).await.unwrap();
  settle().await;
  assistant_says(&h.providers.chat(), "Web owns the login fix.");
  settle().await;
  let voice = h.talk().await;
  assert!(voice.setup.instructions.contains("Track the login fix."));
  assert!(voice.setup.instructions.contains("Web owns the login fix."));
  exchange(&mut h, &voice, "What did web change?", "The reset button.").await;
  h.session.stop().await;
  settle().await;
  let mut config = base_config();
  config.provider = "openai".to_owned();
  h.session.reload(config).await;
  h.session.chat("What about tests?".to_owned()).await.unwrap();
  settle().await;
  let chat = h.providers.chat();
  let history = latest_record(&chat);
  assert!(history.text.contains("What did web change?") && history.text.contains("The reset button."));
  assert!(!chat.setup.instructions.contains("The reset button."));
  assert!(chat.setup.delegation.is_some());
  assert_eq!(texts(&chat), ["What about tests?"]);
  assistant_says(&chat, "Web is testing.");
  settle().await;
  assert_eq!(h.session.chat_state().borrow().lines.len(), 6);
}

#[tokio::test(start_paused = true)]
async fn chat_during_voice_holds_the_microphone_and_resumes_with_the_silent_answer() {
  let (mut h, device, mic) = with_microphone(base_config());
  let voice = h.talk().await;
  exchange(&mut h, &voice, "Who has billing?", "The api agent.").await;
  let mut events = h.session.events();
  h.session.chat("What is it doing?".to_owned()).await.unwrap();
  settle().await;
  let chat = h.providers.chat();
  assert!(said(&latest_record(&chat)).contains(&(Role::Assistant, "The api agent.")));
  assert!(rested(&voice));
  mic_chunk(&mic, 73).await;
  chat.emit(ProviderEvent::Audio(vec![42; 480]));
  settle().await;
  assert!(chat.audio().is_empty() && voice.audio().is_empty());
  assert_eq!(*device.played.lock().unwrap(), 0);
  assistant_says(&chat, "Testing invoices.");
  settle().await;
  assert_eq!(voice.connect_times().len(), 2);
  assert_eq!(voice.audio(), [(true, 73)]);
  let record = latest_record(&voice);
  assert!(record.text.contains("User: What is it doing?"));
  assert!(record.text.contains("Assistant: Testing invoices."));
  assert!(texts(&voice).is_empty() && follow_ups(&voice).is_empty());
  assert_eq!(phases_and_notices(&mut events), Vec::<SessionEvent>::new());
  assert_eq!(h.session.phase(), Phase::Listening);
}

#[tokio::test(start_paused = true)]
async fn live_resumes_with_the_spoken_exchange_and_the_typed_turn_including_its_tool_result() {
  let (mut h, voice) = live_conversation().await;
  exchange(&mut h, &voice, "Who has billing?", "The web agent.").await;
  h.session.chat("How many are working?".to_owned()).await.unwrap();
  settle().await;
  let chat = h.providers.chat();
  call(&chat, "check", "check_agents", &json!({}));
  tokio::time::sleep(Duration::from_secs(2)).await;
  assert!(output(&chat, "check").contains("Two agents are working."));
  assistant_says(&chat, "Two.");
  settle().await;

  assert_eq!(voice.connect_times().len(), 2);
  let record = latest_record(&voice);
  assert!(record.text.contains("Tool check_agents"));
  assert!(record.text.contains("Two agents are working."));
  assert_eq!(
    said(&record),
    [
      (Role::User, "Who has billing?"),
      (Role::Assistant, "The web agent."),
      (Role::User, "How many are working?"),
      (Role::Assistant, "Two."),
    ]
  );
}

#[tokio::test(start_paused = true)]
async fn hanging_up_during_chat_leaves_its_tool_and_answer_running() {
  let mut h = harness(Options::default());
  let voice = h.talk().await;
  h.session.chat("List my agents.".to_owned()).await.unwrap();
  settle().await;
  let chat = h.providers.chat();
  call(&chat, "list", "list_agents", &json!({}));
  settle().await;
  h.session.stop().await;
  assert!(voice.sent().contains(&Sent::Close));
  tokio::time::sleep(Duration::from_secs(21)).await;
  assert!(output(&chat, "list").contains("It finished."));
  assert_eq!(follow_ups(&chat), Vec::<String>::new());
  assistant_says(&chat, "Web finished.");
  settle().await;
  let state = h.session.chat_state();
  assert_eq!(state.borrow().lines.last().unwrap().text, "Web finished.");
  assert!(!state.borrow().busy);
  assert_eq!(voice.connect_times().len(), 1);
  assert_eq!(h.session.phase(), Phase::Idle);
}

#[tokio::test(start_paused = true)]
async fn resetting_during_chat_discards_late_events_and_reopens_voice_empty() {
  let mut h = harness(Options::default());
  h.talk().await;
  let state = h.session.chat_state();
  h.session.chat("A private question".to_owned()).await.unwrap();
  settle().await;
  let old = h.providers.chat();
  old.emit(ProviderEvent::AssistantDelta("Partial answer".to_owned()));
  settle().await;
  let last = state.borrow().lines.last().unwrap().id;
  h.session.reset_context().await;
  assistant_says(&old, "Late answer");
  settle().await;
  assert!(old.sent().contains(&Sent::Close));
  assert_eq!(*state.borrow(), noberro_session::ChatState::default());
  let voice = h.providers.last();
  assert!(!voice.setup.instructions.contains("A private question"));
  assert!(!voice.sent().iter().any(|sent| matches!(sent, Sent::History(..))));
  assert_eq!(h.session.phase(), Phase::Listening);
  exchange(&mut h, &voice, "Start over", "All right.").await;
  assert!(state.borrow().lines[0].id > last);
}

#[tokio::test(start_paused = true)]
async fn chat_failure_is_not_retried_and_voice_requested_during_chat_starts_after_it() {
  let (h, _, mic) = with_microphone(base_config());
  let state = h.session.chat_state();
  h.session.chat("Ask web to fix it.".to_owned()).await.unwrap();
  settle().await;
  let chat = h.providers.chat();
  h.session.talk().await;
  assert_eq!(h.session.phase(), Phase::Connecting);
  mic_chunk(&mic, 31).await;
  settle().await;
  assert!(h.providers.opened().is_empty());
  chat.emit(ProviderEvent::Closed(Some("connection lost".to_owned())));
  settle().await;
  assert_eq!(state.borrow().error.as_deref(), Some("connection lost"));
  assert!(!state.borrow().busy);
  assert_eq!(h.session.phase(), Phase::Listening);
  assert_eq!(h.providers.last().audio(), [(true, 31)]);
  assert_eq!(chat.connect_times().len(), 1);
  assert_eq!(texts(&chat), ["Ask web to fix it."]);
  assert_eq!(texts(&h.providers.last()), Vec::<String>::new());
  h.session.chat("Did it get there?".to_owned()).await.unwrap();
  assert!(state.borrow().error.is_none());
}

#[tokio::test(start_paused = true)]
async fn the_next_chat_turn_keeps_long_messages_and_line_breaks() {
  let h = harness(Options::default());
  let long = "é".repeat(2_000);
  let lines = "Check web.\n\n# Billing\n- Keep the tests.";
  for text in [long.as_str(), lines, "What did I ask?"] {
    h.session.chat(text.to_owned()).await.unwrap();
    settle().await;
    assistant_says(&h.providers.chat(), "All right.");
    settle().await;
  }
  let last = h.providers.chat();
  let history = latest_record(&last);
  assert!(said(&history).contains(&(Role::User, long.as_str())));
  assert!(said(&history).contains(&(Role::User, lines)));
  assert!(!last.setup.instructions.contains("# Billing"));
}

#[tokio::test(start_paused = true)]
async fn chat_never_interrupts_speech_and_a_reload_does_not_replay_the_request() {
  let mut h = harness(Options::default());
  let voice = h.talk().await;
  voice.emit(ProviderEvent::UserSpeechStarted);
  settle().await;
  assert!(h.session.chat("Not my turn".to_owned()).await.is_err());
  assert_eq!(h.session.chat_state().borrow().lines.len(), 0);
  voice.emit(ProviderEvent::UserSpeechStopped);
  exchange(&mut h, &voice, "Which one?", "Web.").await;
  h.session.chat("Ask it to continue.".to_owned()).await.unwrap();
  settle().await;
  let chat = h.providers.chat();
  let mut config = base_config();
  config.provider = "openai".to_owned();
  h.session.reload(config).await;
  assistant_says(&chat, "Sent to web.");
  settle().await;
  assert_eq!(texts(&chat), ["Ask it to continue."]);
  assert_eq!(h.providers.chats.lock().unwrap().len(), 1);
  let next = h.providers.last();
  assert!(next.setup.delegation.is_some());
  assert!(!next.setup.instructions.contains("Sent to web."));
  assert!(matches!(next.sent().first(), Some(Sent::History(_, 0))));
  assert_eq!(
    said(&latest_record(&next)),
    [
      (Role::User, "Which one?"),
      (Role::Assistant, "Web."),
      (Role::User, "Ask it to continue."),
      (Role::Assistant, "Sent to web."),
    ]
  );
  assert_eq!(texts(&next), Vec::<String>::new());
  assert_eq!(h.session.phase(), Phase::Listening);
}

const LOGIN_REPORT: &str =
  "web: Ada finished its latest turn. Visible terminal text: \"Fixed login. 12 tests passed.\" [handle t-web]";
const LOGIN_SUMMARY: &str = "web fixed login and all 12 tests passed.";

#[tokio::test(start_paused = true)]
async fn requested_work_gets_one_chat_summary_and_the_next_turn_keeps_the_details() {
  let mut h = with_send_message(base_config());
  h.session.chat("Ask web to fix login.".to_owned()).await.unwrap();
  settle().await;
  let chat = h.providers.chat();
  send_login_fix(&chat).await;
  h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
  settle().await;
  assistant_says(&chat, "Sent to web.");
  settle().await;
  let state = h.session.chat_state();
  assert_eq!(state.borrow().lines.len(), 3);
  assert_eq!(state.borrow().lines[1].text, "Sent to web.");
  assert_eq!(state.borrow().lines[2].text, LOGIN_SUMMARY);
  assert_no_notices(&mut h);
  let input: Value = serde_json::from_str(&h.providers.digests()[0]).unwrap();
  assert_eq!(input["report"], LOGIN_REPORT);
  assert_eq!(input["terminal"], "Screen of t-web.");
  assert_eq!(input["request"], "Fix the login.");
  assert!(h.providers.opened().is_empty());
  h.session.chat("Which project?".to_owned()).await.unwrap();
  settle().await;
  let chat = h.providers.chat();
  let history = latest_record(&chat);
  assert!(history.text.contains(LOGIN_REPORT));
  assert!(history.text.contains(LOGIN_SUMMARY));
  assert!(!chat.setup.instructions.contains(LOGIN_REPORT));
  call(&chat, "recent", "recent_updates", &json!({}));
  settle().await;
  assert_eq!(output(&chat, "recent"), noberro_session::prompts::recent_updates(&[]));
}

#[tokio::test(start_paused = true)]
async fn a_quick_tool_answers_its_call_and_a_slow_one_defers_then_follows_up() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "c1".to_owned(),
    name: "check_agents".to_owned(),
    arguments: "{}".to_owned(),
  });
  h.phase(Phase::Thinking).await;
  h.until(Duration::from_secs(5), |event| {
    matches!(
      event,
      SessionEvent::Tool {
        state: ToolState::Finished { .. },
        ..
      }
    )
  })
  .await;
  settle().await;
  assert_eq!(
    provider.sent(),
    [Sent::Output {
      call_id: "c1".to_owned(),
      output: "Two agents are working. {}".to_owned()
    }]
  );

  let started = Instant::now();
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "c2".to_owned(),
    name: "list_agents".to_owned(),
    arguments: r#"{"agent":"t7"}"#.to_owned(),
  });
  h.until(Duration::from_secs(10), |event| {
    matches!(
      event,
      SessionEvent::Tool {
        state: ToolState::Deferred { .. },
        ..
      }
    )
  })
  .await;
  assert_eq!(started.elapsed().as_secs(), 6);
  settle().await;
  assert_eq!(
    provider.sent().last(),
    Some(&Sent::Output {
      call_id: "c2".to_owned(),
      output: DEFERRED_OUTPUT.to_owned()
    })
  );
  provider.emit(ProviderEvent::TurnDone);
  h.phase(Phase::Listening).await;

  h.until(Duration::from_secs(30), |event| {
    matches!(
      event,
      SessionEvent::Tool {
        state: ToolState::Finished { .. },
        ..
      }
    )
  })
  .await;
  assert_eq!(started.elapsed().as_secs(), 20);
  settle().await;
  let Some(Sent::FollowUp(text)) = provider.sent().last().cloned() else {
    panic!("the late result follows up: {:?}", provider.sent());
  };
  assert!(text.starts_with("[Automatic message from the app, not spoken by the person]"));
  let data: Value = serde_json::from_str(text.lines().next_back().unwrap()).unwrap();
  assert_eq!(data["tool"], "list_agents");
  assert_eq!(data["arguments"], r#"{"agent":"t7"}"#);
  assert_eq!(data["result"], r#"It finished. {"agent":"t7"}"#);
}

#[tokio::test(start_paused = true)]
async fn reconnects_back_off_and_give_up_after_ninety_seconds() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  h.providers.mode.store(REFUSE, Ordering::SeqCst);
  let dropped = Instant::now();
  provider.emit(ProviderEvent::Closed(Some("network down".to_owned())));
  h.phase(Phase::Reconnecting).await;
  let failed = h
    .until(Duration::from_secs(200), |event| {
      matches!(event, SessionEvent::Phase(Phase::Error(_)))
    })
    .await;
  assert_eq!(
    failed,
    SessionEvent::Phase(Phase::Error("Connection lost: refused".to_owned()))
  );
  let attempts: Vec<u64> = provider.connect_times()[1..]
    .iter()
    .map(|at| at.duration_since(dropped).as_secs())
    .collect();
  assert_eq!(attempts, [1, 3, 7, 15, 30, 45, 60, 75, 90]);
  assert_eq!(
    h.providers.opened().len(),
    1,
    "every attempt resumes the same conversation"
  );
  assert_eq!(provider.sent().last(), Some(&Sent::Close));
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_resumes_the_conversation_and_a_silent_attempt_times_out() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  h.providers.mode.store(SILENT, Ordering::SeqCst);
  let dropped = Instant::now();
  provider.emit(ProviderEvent::Closed(None));
  h.phase(Phase::Reconnecting).await;
  h.until(Duration::from_secs(1), |event| {
    *event == SessionEvent::Notice("Connection lost. Reconnecting…".to_owned())
  })
  .await;
  // The first attempt (at 1 s) hears nothing and is dropped at 11 s; the second comes 2 s later and answers.
  tokio::time::sleep_until(dropped + Duration::from_secs(12)).await;
  assert!(provider.sent().contains(&Sent::Disconnect));
  h.providers.mode.store(READY, Ordering::SeqCst);
  h.until(Duration::from_secs(5), |event| {
    *event == SessionEvent::Notice("Reconnected.".to_owned())
  })
  .await;
  h.phase(Phase::Listening).await;
  let attempts: Vec<u64> = provider.connect_times()[1..]
    .iter()
    .map(|at| at.duration_since(dropped).as_secs())
    .collect();
  assert_eq!(attempts, [1, 13]);
  assert_eq!(h.providers.opened().len(), 1);
}

/// One spoken exchange in the open session, waited on until its answer is final.
async fn exchange(h: &mut Harness, provider: &FakeProvider, question: &str, answer: &str) {
  provider.emit(ProviderEvent::UserTranscript(question.to_owned()));
  provider.emit(ProviderEvent::AssistantDelta(answer.to_owned()));
  provider.emit(ProviderEvent::TurnDone);
  let answer = answer.to_owned();
  h.until(
    Duration::from_secs(1),
    move |event| matches!(event, SessionEvent::Transcript(line) if line.text == answer && line.is_final),
  )
  .await;
}

const MEMORY: &str = "# Memory of earlier conversations";
const TAIL: &str = "# The end of the last conversation";

#[tokio::test(start_paused = true)]
async fn the_memory_of_a_session_reaches_the_next_prompt() {
  let mut h = harness(Options::default());
  h.providers.answer_compactions(TextMode::Answer(
    "Behavior: answer briefly.\nLast conversation: asked how xvan is doing.".to_owned(),
  ));
  let provider = h.talk().await;
  assert!(!provider.setup.instructions.contains(MEMORY), "nothing to remember yet");
  exchange(&mut h, &provider, "How is xvan doing?", "Its agent finished.").await;
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "c1".to_owned(),
    name: "home__lights".to_owned(),
    arguments: r#"{"room":"office"}"#.to_owned(),
  });
  settle().await;
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Idle, "closing never waits for the compaction");
  settle().await;
  let compactions = h.providers.compactions();
  assert_eq!(compactions.len(), 1);
  assert!(
    compactions[0].contains(
      "\"User: How is xvan doing?\"\n\"Assistant: Its agent finished.\"\n\"Tool home__lights {\\\"room\\\":\\\"office\\\"} -> on"
    ),
    "{}",
    compactions[0]
  );
  let prompt = h.talk().await.setup.instructions.clone();
  assert!(
    prompt.contains(MEMORY) && prompt.contains("asked how xvan is doing."),
    "{prompt}"
  );
  assert!(
    prompt.contains(TAIL) && prompt.contains("Assistant: Its agent finished."),
    "the recent exchange survives compaction: {prompt}"
  );
}

#[tokio::test(start_paused = true)]
async fn a_session_started_before_the_compaction_carries_the_tail_and_both_compact_later() {
  let mut h = harness(Options::default());
  h.providers
    .answer_compactions(TextMode::Slow(Duration::from_secs(10), "Only the first.".to_owned()));
  let first = h.talk().await;
  exchange(&mut h, &first, "First question", "First answer").await;
  h.session.stop().await;
  let second = h.talk().await;
  let prompt = &second.setup.instructions;
  assert!(
    prompt.contains(TAIL) && prompt.contains("User: First question"),
    "{prompt}"
  );
  assert!(!prompt.contains(MEMORY));
  h.providers
    .answer_compactions(TextMode::Answer("Last conversation: both questions.".to_owned()));
  exchange(&mut h, &second, "Second question", "Second answer").await;
  tokio::time::sleep(Duration::from_secs(20)).await;
  h.session.stop().await;
  settle().await;
  let compactions = h.providers.compactions();
  assert_eq!(compactions.len(), 2, "the cancelled one, then one for both");
  assert!(compactions[1].contains("User: First question") && compactions[1].contains("User: Second question"));
  let prompt = h.talk().await.setup.instructions.clone();
  assert!(
    prompt.contains("both questions.") && !prompt.contains("Only the first."),
    "{prompt}"
  );
  assert!(prompt.contains("User: Second question"));
}

#[tokio::test(start_paused = true)]
async fn a_failed_compaction_keeps_the_tail_for_the_next_one() {
  let mut h = harness(Options::default());
  h.providers.answer_compactions(TextMode::Fail);
  let first = h.talk().await;
  exchange(&mut h, &first, "First question", "First answer").await;
  h.session.stop().await;
  settle().await;
  let second = h.talk().await;
  assert!(second.setup.instructions.contains("User: First question"));
  h.providers
    .answer_compactions(TextMode::Answer("Last conversation: recovered.".to_owned()));
  exchange(&mut h, &second, "Second question", "Second answer").await;
  h.session.stop().await;
  settle().await;
  let compactions = h.providers.compactions();
  assert_eq!(compactions.len(), 2);
  assert!(compactions[1].contains("User: First question") && compactions[1].contains("User: Second question"));
}

#[tokio::test(start_paused = true)]
async fn the_memory_is_capped() {
  let mut h = harness(Options::default());
  h.providers
    .answer_compactions(TextMode::Answer("A long memory line.\n".repeat(500)));
  let first = h.talk().await;
  exchange(&mut h, &first, "Question", "Answer").await;
  h.session.stop().await;
  settle().await;
  let prompt = h.talk().await.setup.instructions.clone();
  let section = prompt.split(MEMORY).nth(1).unwrap();
  let summary = section.split(TAIL).next().unwrap();
  let memory: String = serde_json::from_str(summary.trim_end().lines().next_back().unwrap()).unwrap();
  assert!(memory.starts_with("A long memory line."));
  assert!(memory.chars().count() <= 1_500, "{}", memory.chars().count());
}

#[tokio::test(start_paused = true)]
async fn playback_keeps_a_lead_only_for_a_provider_that_sends_audio_in_real_time() {
  for (provider, lead) in [("xai", Duration::ZERO), ("openai", Duration::from_millis(300))] {
    let (device, mic) = audio();
    let mut config = base_config();
    config.provider = provider.to_owned();
    let mut h = harness(Options {
      config,
      audio: Some((device.clone(), mic)),
      ..Options::default()
    });
    h.talk().await;
    assert_eq!(device.leads.lock().unwrap().last(), Some(&lead), "{provider}");
  }
}

#[tokio::test(start_paused = true)]
async fn audio_plays_flushes_on_barge_in_and_the_microphone_feeds_the_provider() {
  let (device, mic) = audio();
  let mut h = harness(Options {
    audio: Some((device.clone(), mic.clone())),
    ..Options::default()
  });
  let provider = h.talk().await;
  provider.emit(ProviderEvent::Audio(vec![0; 480]));
  h.phase(Phase::Speaking).await;
  assert_eq!(*device.played.lock().unwrap(), 480);
  let flushes = *device.flushes.lock().unwrap();
  provider.emit(ProviderEvent::UserSpeechStarted);
  h.phase(Phase::Listening).await;
  assert_eq!(*device.flushes.lock().unwrap(), flushes + 1);
  let sender = mic.lock().unwrap().clone().unwrap();
  sender.send(vec![1; 480]).await.unwrap();
  settle().await;
  assert!(provider.sent().contains(&Sent::Audio(480)));
}

#[tokio::test(start_paused = true)]
async fn reload_updates_tools_in_place_and_reopens_for_voice_changes() {
  let mut config = base_config();
  let mut h = harness(Options {
    config: config.clone(),
    ..Options::default()
  });
  let provider = h.talk().await;
  config.mcp_servers.push(ping_connector("extra"));
  h.session.reload(config.clone()).await;
  let update = provider.next_tool_update().await;
  tokio::time::sleep(Duration::from_secs(6)).await;
  assert_eq!(provider.connect_times().len(), 1, "xAI updates the open connection");
  assert_eq!(provider.sent(), [Sent::Tools]);
  assert_eq!(
    tool_names(&update.tools),
    [
      "end_conversation",
      "recent_updates",
      "turn_on_watch",
      "turn_off_watch",
      "set_timer",
      "cancel_timer",
      "check_agents",
      "extra__ping",
      "home__lights",
      "list_agents",
      "web_search",
      "x_search"
    ]
  );
  assert!(update.instructions.contains("## agents tools"));
  assert!(update.voice_instructions.is_none());
  assert_eq!(h.providers.opened().len(), 1);

  config.providers.get_mut("xai").unwrap().voice = "ara".to_owned();
  h.session.reload(config).await;
  h.phase(Phase::Listening).await;
  assert_eq!(h.providers.opened().len(), 2);
  assert_eq!(h.providers.last().setup.voice, "ara");
  assert_eq!(provider.sent().last(), Some(&Sent::Close));
}

#[tokio::test(start_paused = true)]
async fn keep_ready_holds_audio_between_sessions_in_the_idle_phase() {
  let (device, mic) = audio();
  let mut config = base_config();
  config.audio.keep_ready = true;
  let mut h = harness(Options {
    config: config.clone(),
    audio: Some((device, mic.clone())),
    ..Options::default()
  });
  settle().await;
  let opened = mic.lock().unwrap().clone().expect("audio opens at start");
  assert_eq!(h.session.phase(), Phase::Idle);
  h.talk().await;
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Idle);
  assert!(!opened.is_closed(), "the same audio stays open after the session");
  config.audio.keep_ready = false;
  h.session.reload(config).await;
  settle().await;
  assert!(opened.is_closed(), "turning it off releases audio");
}

#[tokio::test(start_paused = true)]
async fn without_keep_ready_audio_closes_with_the_session() {
  let (device, mic) = audio();
  let mut h = harness(Options {
    audio: Some((device, mic.clone())),
    ..Options::default()
  });
  settle().await;
  assert!(mic.lock().unwrap().is_none(), "no audio before a session");
  h.talk().await;
  let opened = mic.lock().unwrap().clone().unwrap();
  h.session.stop().await;
  settle().await;
  assert!(opened.is_closed());
}

// MARK: Ending by voice

#[tokio::test(start_paused = true)]
async fn end_conversation_is_acknowledged_without_an_answer_and_ends_after_the_farewell() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  provider.emit(ProviderEvent::AssistantDelta("Bye for now.".to_owned()));
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "end1".to_owned(),
    name: "end_conversation".to_owned(),
    arguments: r#"{"reason":"goodbye"}"#.to_owned(),
  });
  settle().await;
  assert_eq!(provider.sent(), [Sent::Ack("end1".to_owned())]);
  assert_eq!(h.session.phase(), Phase::Listening, "the farewell's turn is still open");
  let turn_done = Instant::now();
  provider.emit(ProviderEvent::TurnDone);
  h.phase(Phase::Idle).await;
  assert!(
    turn_done.elapsed() < Duration::from_secs(2),
    "{:?}",
    turn_done.elapsed()
  );
  assert_eq!(provider.sent().last(), Some(&Sent::Close));
}

#[tokio::test(start_paused = true)]
async fn end_conversation_ends_anyway_when_its_turn_never_finishes() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  let called = Instant::now();
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "end1".to_owned(),
    name: "end_conversation".to_owned(),
    arguments: "{}".to_owned(),
  });
  h.phase(Phase::Idle).await;
  assert_eq!(called.elapsed().as_secs(), 10);
}

// MARK: Catch-ups

#[tokio::test(start_paused = true)]
async fn a_quiet_open_conversation_is_never_briefed_unasked() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  tokio::time::sleep(Duration::from_secs(600)).await;
  assert_eq!(follow_ups(&provider), Vec::<String>::new());
  assert!(h.session.phase().is_active());
}

#[tokio::test(start_paused = true)]
async fn a_brief_asks_at_once_with_the_microphone_open_and_stays_open() {
  let (device, mic) = audio();
  let mut h = harness(Options {
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  h.session.brief().await;
  h.phase(Phase::Listening).await;
  let provider = h.providers.last();
  assert_eq!(device.muted(), Some(false), "a brief never mutes the person");
  assert_catch_up_only(&provider);
  provider.emit(ProviderEvent::AssistantDelta("Ada finished the login fix.".to_owned()));
  provider.emit(ProviderEvent::Audio(vec![0; 480]));
  provider.emit(ProviderEvent::TurnDone);
  tokio::time::sleep(Duration::from_secs(600)).await;
  assert_eq!(
    h.session.phase(),
    Phase::Listening,
    "the brief never closes the conversation"
  );
  assert_eq!(device.muted(), Some(false));
  assert_eq!(
    provider.sent().last(),
    Some(&Sent::Disconnect),
    "the quiet connection rests"
  );
}

#[tokio::test(start_paused = true)]
async fn talking_during_a_brief_makes_it_a_normal_session() {
  let (device, mic) = audio();
  let mut h = harness(Options {
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  h.session.brief().await;
  h.phase(Phase::Listening).await;
  h.session.talk().await;
  assert_eq!(device.muted(), Some(false));
  let provider = h.providers.last();
  provider.emit(ProviderEvent::AssistantDelta("Nothing new.".to_owned()));
  provider.emit(ProviderEvent::TurnDone);
  tokio::time::sleep(Duration::from_secs(30)).await;
  assert_eq!(h.session.phase(), Phase::Listening);
}

#[tokio::test(start_paused = true)]
async fn a_brief_in_an_open_session_only_asks() {
  let (device, mic) = audio();
  let mut h = harness(Options {
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  let provider = h.talk().await;
  h.session.brief().await;
  assert_catch_up_only(&provider);
  assert_ne!(device.muted(), Some(true));
  provider.emit(ProviderEvent::AssistantDelta("All quiet.".to_owned()));
  provider.emit(ProviderEvent::TurnDone);
  tokio::time::sleep(Duration::from_secs(30)).await;
  assert_eq!(h.session.phase(), Phase::Listening);
  assert_eq!(h.providers.opened().len(), 1);
}

// MARK: Updates never interrupt

fn speech_config() -> Config {
  let mut config = base_config();
  config.app.agent_delivery = AgentDelivery::Speech;
  config
}

/// A session with Watch on and resting in the watching phase.
async fn watching(config: Config) -> Harness {
  let mut h = harness(Options {
    config,
    ..Options::default()
  });
  h.session.set_watch(true).await;
  h.phase(Phase::Watching).await;
  settle().await;
  h
}

#[tokio::test(start_paused = true)]
async fn an_update_waits_for_the_assistant_to_finish_and_a_six_second_pause() {
  let mut h = watching(base_config()).await;
  let provider = h.talk().await;
  provider.emit(ProviderEvent::AssistantDelta("Here is a long answer".to_owned()));
  settle().await;
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(20)).await;
  assert_eq!(
    follow_ups(&provider),
    Vec::<String>::new(),
    "never while the assistant is mid-turn"
  );
  provider.emit(ProviderEvent::TurnDone);
  let done = Instant::now();
  tokio::time::sleep(Duration::from_secs(5)).await;
  assert_eq!(follow_ups(&provider), Vec::<String>::new());
  tokio::time::sleep(Duration::from_secs(2)).await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1);
  assert!(told[0].contains("- web: Ada finished."));
  assert_no_notices(&mut h);
  assert!(done.elapsed() >= Duration::from_secs(6));
}

#[tokio::test(start_paused = true)]
async fn updates_wait_while_the_person_keeps_talking_and_go_out_together() {
  let mut h = watching(base_config()).await;
  let provider = h.talk().await;
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  for round in 0..10 {
    provider.emit(ProviderEvent::UserSpeechStarted);
    tokio::time::sleep(Duration::from_secs(2)).await;
    provider.emit(ProviderEvent::UserSpeechStopped);
    tokio::time::sleep(Duration::from_secs(2)).await;
    if round == 4 {
      h.updates.send(vec!["api: Ben is blocked.".to_owned()]).unwrap();
    }
  }
  assert_eq!(
    follow_ups(&provider),
    Vec::<String>::new(),
    "no cap: held while the talk goes on"
  );
  tokio::time::sleep(Duration::from_secs(7)).await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1, "one follow-up for everything held");
  assert!(told[0].contains("- web: Ada finished.\n- api: Ben is blocked."));
}

#[tokio::test(start_paused = true)]
async fn an_update_waits_for_a_running_tool() {
  let mut h = watching(base_config()).await;
  let provider = h.talk().await;
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "w1".to_owned(),
    name: "list_agents".to_owned(),
    arguments: "{}".to_owned(),
  });
  settle().await;
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  // The call is deferred at 6 s and answered in the background: no longer in the foreground.
  tokio::time::sleep(Duration::from_secs(5)).await;
  assert_eq!(follow_ups(&provider), Vec::<String>::new());
  tokio::time::sleep(Duration::from_secs(3)).await;
  assert_eq!(follow_ups(&provider).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn updates_are_collected_without_a_session_and_the_catch_up_carries_them() {
  let mut h = harness(Options::default());
  settle().await;
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(600)).await;
  assert!(
    h.providers.opened().is_empty(),
    "an update never opens a session with Watch off"
  );
  assert_eq!(h.session.phase(), Phase::Idle);
  let provider = h.talk().await;
  assert!(
    provider
      .setup
      .instructions
      .contains(&updates_section(false, Offered::of(&provider.setup.tools)))
  );
  h.session.brief().await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1);
  assert!(told[0].starts_with(noberro_session::prompts::CATCH_UP));
  assert!(told[0].contains("- web: Ada finished."));
  assert_no_notices(&mut h);
  // Told once: a brief later has nothing collected to repeat.
  h.session.brief().await;
  let again = follow_ups(&provider);
  assert_eq!(again.len(), 2);
  assert!(!again[1].contains("Ada"), "{again:?}");
}

#[tokio::test(start_paused = true)]
async fn updates_are_not_volunteered_in_session_and_recent_updates_hands_them_over() {
  let mut h = harness(Options::default());
  settle().await;
  let provider = h.talk().await;
  assert!(tool_names(&provider.setup.tools).contains(&"recent_updates".to_owned()));
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(15)).await;
  assert_eq!(follow_ups(&provider), Vec::<String>::new());
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "r1".to_owned(),
    name: "recent_updates".to_owned(),
    arguments: "{}".to_owned(),
  });
  settle().await;
  assert_eq!(
    provider.sent().last(),
    Some(&Sent::Output {
      call_id: "r1".to_owned(),
      output: "- web: Ada finished.".to_owned()
    })
  );
  assert_no_notices(&mut h);
}

#[tokio::test(start_paused = true)]
async fn brief_me_tells_the_collected_updates() {
  let mut h = harness(Options::default());
  settle().await;
  h.updates.send(vec!["api: Ben is blocked.".to_owned()]).unwrap();
  settle().await;
  h.session.brief().await;
  h.phase(Phase::Listening).await;
  let told = follow_ups(&h.providers.last());
  assert_eq!(told.len(), 1);
  assert!(told[0].contains("- api: Ben is blocked."));
}

#[tokio::test(start_paused = true)]
async fn a_newer_update_about_an_agent_replaces_the_older_one() {
  let mut h = harness(Options::default());
  settle().await;
  for update in [
    "web: Ada started the fix.",
    "api: Ben is blocked.",
    "web: Ada finished the fix.",
  ] {
    h.updates.send(vec![update.to_owned()]).unwrap();
    settle().await;
  }
  let provider = h.talk().await;
  call(&provider, "r1", "recent_updates", &json!({}));
  settle().await;
  assert_eq!(
    output(&provider, "r1"),
    "- web: Ada finished the fix.\n- api: Ben is blocked.",
    "one entry per agent, the newer in the older's place"
  );
}

#[tokio::test(start_paused = true)]
async fn a_tool_result_about_an_agent_drops_its_held_update() {
  let mut h = harness(Options::default());
  settle().await;
  h.updates
    .send(vec!["web: Ada finished.".to_owned(), "api: Ben is blocked.".to_owned()])
    .unwrap();
  settle().await;
  let provider = h.talk().await;
  call(&provider, "c1", "check_agents", &json!({"about": ["web"]}));
  tokio::time::sleep(Duration::from_secs(2)).await;
  call(&provider, "r1", "recent_updates", &json!({}));
  settle().await;
  assert_eq!(output(&provider, "r1"), "- api: Ben is blocked.");
}

// MARK: Watch

fn assert_no_notices(h: &mut Harness) {
  while let Ok(event) = h.events.try_recv() {
    assert!(
      !matches!(event, SessionEvent::Notice(_) | SessionEvent::AgentNotification(_)),
      "{event:?}"
    );
  }
}

fn notifications(h: &mut Harness) -> Vec<AgentNotification> {
  let mut alerts = Vec::new();
  while let Ok(event) = h.events.try_recv() {
    if let SessionEvent::AgentNotification(alert) = event {
      alerts.push(alert);
    }
  }
  alerts
}

/// Emits a function call from the model.
fn call(provider: &FakeProvider, call_id: &str, name: &str, arguments: &Value) {
  provider.emit(ProviderEvent::FunctionCall {
    call_id: call_id.to_owned(),
    name: name.to_owned(),
    arguments: arguments.to_string(),
  });
}

/// The function output the provider got for `call_id`.
fn output(provider: &FakeProvider, call_id: &str) -> String {
  provider
    .sent()
    .into_iter()
    .find_map(|sent| match sent {
      Sent::Output { call_id: id, output } if id == call_id => Some(output),
      _ => None,
    })
    .unwrap_or_else(|| panic!("no output for {call_id}"))
}

/// Waits for Watch to report `on`.
async fn watch_is(h: &mut Harness, on: bool) {
  h.until(Duration::from_secs(5), |event| *event == SessionEvent::Watch(on))
    .await;
}

/// The events so far, none of them a change of Watch.
fn no_watch_change(h: &mut Harness) -> Vec<SessionEvent> {
  let mut events = Vec::new();
  while let Ok(event) = h.events.try_recv() {
    assert!(
      !matches!(event, SessionEvent::Watch(_)),
      "Watch did not change: {event:?}"
    );
    events.push(event);
  }
  events
}

#[tokio::test(start_paused = true)]
async fn updates_held_before_watch_turns_on_are_never_announced() {
  let mut h = harness(Options {
    config: speech_config(),
    ..Options::default()
  });
  settle().await;
  h.updates
    .send(vec!["web: Ada finished.".to_owned(), "api: Ben failed.".to_owned()])
    .unwrap();
  settle().await;
  h.session.set_watch(true).await;
  watch_is(&mut h, true).await;
  h.phase(Phase::Watching).await;
  tokio::time::sleep(Duration::from_secs(60)).await;
  assert!(
    h.providers.opened().is_empty(),
    "turning Watch on announces nothing held before"
  );
  let provider = announce(&mut h, "atlas: Jordan finished.").await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1);
  assert!(told[0].contains("- atlas: Jordan finished."));
  assert!(!told[0].contains("Ada") && !told[0].contains("Ben"), "{told:?}");
}

/// The person asks something: a new turn of theirs.
fn user_asks(provider: &FakeProvider, words: &str) {
  provider.emit(ProviderEvent::UserSpeechStarted);
  provider.emit(ProviderEvent::UserTranscript(words.to_owned()));
  provider.emit(ProviderEvent::UserSpeechStopped);
}

/// The assistant says `words` and its response ends.
fn assistant_says(provider: &FakeProvider, words: &str) {
  provider.emit(ProviderEvent::AssistantDelta(words.to_owned()));
  provider.emit(ProviderEvent::TurnDone);
}

/// A session whose agent tools can send a message and whose text model reports the requested fix.
fn with_send_message(config: Config) -> Harness {
  let h = harness(Options {
    config,
    tools: vec![FakeTool {
      name: "send_message",
      delay: Duration::from_secs(1),
      output: "Sent.",
    }],
    ..Options::default()
  });
  h.providers
    .answer_updates(TextMode::Answer(update_answer("completed", LOGIN_SUMMARY)));
  h
}

async fn send_login_fix(provider: &FakeProvider) {
  call(
    provider,
    "s1",
    "send_message",
    &json!({"agent": "web", "text": "Fix the login.", "about": ["web"]}),
  );
  tokio::time::sleep(Duration::from_secs(2)).await;
  assert!(output(provider, "s1").contains("Sent."));
}

/// The person asks for work on web and the assistant sends it: the conversation touched web.
async fn send_to_web(provider: &FakeProvider) {
  user_asks(provider, "Ask web to fix the login.");
  send_login_fix(provider).await;
  assistant_says(provider, "Sent to web.");
  settle().await;
}

#[tokio::test(start_paused = true)]
async fn an_update_about_an_agent_the_conversation_sent_to_is_told_at_the_next_pause_with_watch_off() {
  let mut h = with_send_message(base_config());
  settle().await;
  let provider = h.talk().await;
  send_to_web(&provider).await;
  h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains(LOGIN_REPORT));
  assert_no_notices(&mut h);
  assert_eq!(h.session.chat_state().borrow().lines.len(), 2, "voice will answer");
  assert!(h.session.phase().is_active());
  call(&provider, "r1", "recent_updates", &json!({}));
  settle().await;
  assert_eq!(
    output(&provider, "r1"),
    noberro_session::prompts::recent_updates(&[]),
    "told once"
  );
}

#[tokio::test(start_paused = true)]
async fn routine_turns_stay_quiet_in_voice_and_chat_but_are_available_on_request() {
  let mut h = with_send_message(base_config());
  let provider = h.talk().await;
  send_to_web(&provider).await;
  h.providers
    .answer_updates(TextMode::Answer(update_answer("routine", "")));
  let report = "web: Ada finished its latest turn. Visible terminal text: \"Reading the tests.\" [handle t-web]";
  h.updates.send(vec![report.to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
  assert_eq!(follow_ups(&provider), Vec::<String>::new());
  assert_eq!(h.session.chat_state().borrow().lines.len(), 2);
  call(&provider, "recent", "recent_updates", &json!({}));
  settle().await;
  assert!(output(&provider, "recent").contains(report));
  assert_no_notices(&mut h);
}

#[tokio::test(start_paused = true)]
async fn checking_web_does_not_request_work_but_a_done_turn_can_still_need_a_decision() {
  let mut h = harness(Options::default());
  h.session.chat("How is web?".to_owned()).await.unwrap();
  settle().await;
  let chat = h.providers.chat();
  call(&chat, "check", "check_agents", &json!({"about": ["web"]}));
  tokio::time::sleep(Duration::from_secs(2)).await;
  assistant_says(&chat, "Web is working.");
  settle().await;
  let state = h.session.chat_state();
  for answer in [
    update_answer("routine", ""),
    update_answer("completed", LOGIN_SUMMARY),
    update_answer("decision", LOGIN_REPORT),
    update_answer("decision", "Visible terminal text: \"Fixed login.\""),
    format!(
      "Here is the result:\n```json\n{}\n```",
      update_answer("decision", "web needs a choice.")
    ),
  ] {
    h.providers.answer_updates(TextMode::Answer(answer));
    h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
    settle().await;
    assert_eq!(state.borrow().lines.len(), 2);
  }
  let decision = "web needs a choice: keep passwords or switch to passkeys?";
  let answer = update_answer("decision", decision);
  h.providers.answer_updates(TextMode::Answer(answer));
  h.updates
    .send(vec![
      "web: Ada finished. Keep passwords or switch to passkeys?".to_owned(),
    ])
    .unwrap();
  settle().await;
  assert_eq!(state.borrow().lines.len(), 3);
  assert_eq!(state.borrow().lines[2].text, decision);
  assert_no_notices(&mut h);
}

#[tokio::test(start_paused = true)]
async fn a_failed_summary_holds_completions_and_reports_blockers_without_terminal_details() {
  let mut h = with_send_message(base_config());
  let provider = h.talk().await;
  send_to_web(&provider).await;
  h.session.stop().await;
  h.providers.answer_updates(TextMode::Fail);
  let state = h.session.chat_state();
  h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
  settle().await;
  assert_eq!(state.borrow().lines.len(), 2);
  h.updates
    .send(vec![
      "web: Ada is blocked. Visible terminal text: \"checkout failed\" [handle t-web]".to_owned(),
    ])
    .unwrap();
  settle().await;
  h.providers.answer_updates(TextMode::Answer("not JSON".to_owned()));
  h.updates
    .send(vec![
      "web: Ada stopped on an error. Visible terminal text: \"exit 1\" [handle t-web]".to_owned(),
    ])
    .unwrap();
  settle().await;
  assert_eq!(state.borrow().lines.len(), 4);
  for line in &state.borrow().lines[2..] {
    assert!(line.text.starts_with("web"), "{line:?}");
    for raw in ["Ada", "Visible terminal text", "t-web", "checkout failed", "exit 1"] {
      assert!(!line.text.contains(raw), "{line:?}");
    }
  }
  assert_no_notices(&mut h);
}

#[tokio::test(start_paused = true)]
async fn a_late_summary_cannot_repeat_an_update_already_read_or_revive_it_after_reset() {
  for reset in [false, true] {
    let mut h = with_send_message(base_config());
    let provider = h.talk().await;
    send_to_web(&provider).await;
    h.providers.answer_updates(TextMode::Slow(
      Duration::from_secs(10),
      update_answer("completed", LOGIN_SUMMARY),
    ));
    h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
    settle().await;
    let input: Value = serde_json::from_str(&h.providers.digests()[0]).unwrap();
    assert_eq!(input["report"], LOGIN_REPORT);
    if reset {
      h.session.reset_context().await;
    } else {
      call(&provider, "read", "recent_updates", &json!({}));
      settle().await;
      assert!(output(&provider, "read").contains(LOGIN_REPORT));
    }
    tokio::time::sleep(Duration::from_secs(17)).await;
    let current = h.providers.last();
    assert_eq!(follow_ups(&current), Vec::<String>::new());
    assert_eq!(h.session.chat_state().borrow().lines.len(), if reset { 0 } else { 2 });
    call(&current, "again", "recent_updates", &json!({}));
    settle().await;
    assert_eq!(output(&current, "again"), noberro_session::prompts::recent_updates(&[]));
    assert_no_notices(&mut h);
  }
}

#[tokio::test(start_paused = true)]
async fn an_update_about_an_untouched_agent_is_held_and_comes_out_of_recent_updates() {
  let mut h = with_send_message(base_config());
  settle().await;
  let provider = h.talk().await;
  send_to_web(&provider).await;
  h.updates.send(vec!["api: Ben is blocked.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(15)).await;
  assert_eq!(follow_ups(&provider), Vec::<String>::new());
  call(&provider, "r1", "recent_updates", &json!({}));
  settle().await;
  assert_eq!(output(&provider, "r1"), "- api: Ben is blocked.");
}

#[tokio::test(start_paused = true)]
async fn an_overview_of_several_agents_touches_none() {
  let mut h = harness(Options::default());
  settle().await;
  let provider = h.talk().await;
  call(&provider, "c1", "check_agents", &json!({"about": ["web", "api"]}));
  tokio::time::sleep(Duration::from_secs(2)).await;
  assistant_says(&provider, "Web and api are working.");
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(15)).await;
  assert_eq!(follow_ups(&provider), Vec::<String>::new());
  call(&provider, "r1", "recent_updates", &json!({}));
  settle().await;
  assert_eq!(output(&provider, "r1"), "- web: Ada finished.");
}

#[tokio::test(start_paused = true)]
async fn hanging_up_keeps_touched_agents_until_a_reset() {
  let mut h = with_send_message(base_config());
  settle().await;
  let provider = h.talk().await;
  send_to_web(&provider).await;
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Idle);
  h.updates.send(vec![LOGIN_REPORT.to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(60)).await;
  assert_eq!(h.providers.opened().len(), 1, "nothing opens with Watch off");
  assert_eq!(h.session.phase(), Phase::Idle);
  let state = h.session.chat_state();
  assert_eq!(state.borrow().lines.last().unwrap().text, LOGIN_SUMMARY);
  assert_no_notices(&mut h);
  h.session.reset_context().await;
  h.updates.send(vec!["web: Ada is blocked.".to_owned()]).unwrap();
  settle().await;
  assert_eq!(*state.borrow(), noberro_session::ChatState::default());
  let later = h.talk().await;
  tokio::time::sleep(Duration::from_secs(15)).await;
  assert_eq!(follow_ups(&later), Vec::<String>::new());
  call(&later, "r1", "recent_updates", &json!({}));
  settle().await;
  assert_eq!(output(&later, "r1"), "- web: Ada is blocked.");
}

#[tokio::test(start_paused = true)]
async fn turn_on_watch_turns_it_on_once_and_announces_any_agent_from_then_on() {
  let mut h = harness(Options::default());
  settle().await;
  let provider = h.talk().await;
  h.updates.send(vec!["atlas: Jordan finished.".to_owned()]).unwrap();
  settle().await;
  call(&provider, "w1", "turn_on_watch", &json!({}));
  watch_is(&mut h, true).await;
  settle().await;
  assert_eq!(output(&provider, "w1"), noberro_session::prompts::WATCH_TURNED_ON);
  let update = provider.next_tool_update().await;
  assert!(
    update
      .instructions
      .contains(&updates_section(true, Offered::of(&update.tools)))
  );
  assert!(update.instructions.contains("turn_off_watch"));
  assert!(!update.instructions.contains("turn_on_watch"));
  call(&provider, "w2", "turn_on_watch", &json!({}));
  settle().await;
  assert_eq!(output(&provider, "w2"), noberro_session::prompts::WATCH_ALREADY_ON);
  no_watch_change(&mut h);
  assert!(h.session.phase().is_active(), "the conversation stays open");
  h.updates.send(vec!["api: Ben is blocked.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains("- api: Ben is blocked."));
  assert!(!told[0].contains("Jordan"), "held before Watch: {told:?}");
}

#[tokio::test(start_paused = true)]
async fn turn_off_watch_keeps_the_conversation_and_its_touched_agents() {
  let mut h = with_send_message(base_config());
  h.session.set_watch(true).await;
  h.phase(Phase::Watching).await;
  settle().await;
  let provider = h.talk().await;
  send_to_web(&provider).await;
  call(&provider, "w1", "turn_off_watch", &json!({}));
  watch_is(&mut h, false).await;
  settle().await;
  assert_eq!(output(&provider, "w1"), noberro_session::prompts::WATCH_TURNED_OFF);
  let update = provider.next_tool_update().await;
  assert!(
    update
      .instructions
      .contains(&updates_section(false, Offered::of(&update.tools)))
  );
  assert!(update.instructions.contains("turn_on_watch"));
  assert!(!update.instructions.contains("turn_off_watch"));
  call(&provider, "w2", "turn_off_watch", &json!({}));
  settle().await;
  assert_eq!(output(&provider, "w2"), noberro_session::prompts::WATCH_ALREADY_OFF);
  let events = no_watch_change(&mut h);
  assert!(
    !events
      .iter()
      .any(|event| matches!(event, SessionEvent::Phase(Phase::Idle))),
    "{events:?}"
  );
  assert!(h.session.phase().is_active(), "the conversation stays open");
  assert!(!provider.sent().contains(&Sent::Close));
  h.updates
    .send(vec!["api: Ben is blocked.".to_owned(), LOGIN_REPORT.to_owned()])
    .unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1, "{told:?}");
  assert!(told[0].contains(LOGIN_REPORT));
  assert!(!told[0].contains("Ben"), "{told:?}");
  call(&provider, "r1", "recent_updates", &json!({}));
  settle().await;
  assert_eq!(output(&provider, "r1"), "- api: Ben is blocked.");
}

#[tokio::test]
async fn the_agents_source_refuses_a_direct_wait_call() {
  let agents = noberro_agents::Agents::new(
    noberro_agents::hc::HcClient::new(noberro_agents::hc::HcConfig::new(FAKE_HC)),
    noberro_agents::Window::new("/nonexistent/herdr-app", None),
    false,
  );
  let source = noberro_session::tools::agents::AgentsSource::new(agents);
  let refused = source.call("wait_agent".to_owned(), json!({"agent": "web"})).await;
  assert!(refused.is_error);
  assert!(!refused.text.contains("wait_agent"), "{}", refused.text);
}

/// A screen that is never captured: the screen tools are only listed.
struct NoScreen;

impl noberro_session::screen::Capturer for NoScreen {
  fn capture(&self) -> Result<noberro_session::screen::Shot, noberro_session::screen::CaptureError> {
    Err(noberro_session::screen::CaptureError::Failed(
      "no capture in this test".to_owned(),
    ))
  }
}

/// A clipboard that is never written: the clipboard tool is only listed.
struct NoClipboard;

impl noberro_session::tools::clipboard::Clipboard for NoClipboard {
  fn set_text(&self, _text: &str) -> Result<(), String> {
    Ok(())
  }
}

/// The sources the settings build, over `fake-hc` and with no real screen or clipboard. No setting turns the
/// clipboard tool off, so `clipboard: false` leaves its source out.
struct SettingsSources {
  built: noberro_session::tools::DefaultSources,
  clipboard: bool,
}

impl SourceFactory for SettingsSources {
  fn build(&self, config: &Config, secrets: &dyn Secrets) -> Vec<Arc<dyn ToolSource>> {
    let mut sources = self.built.build(config, secrets);
    sources.retain(|source| self.clipboard || source.label() != "clipboard");
    sources
  }
}

/// What each case leaves out of a model's tools: the settings that do it, and the tools that go.
struct OfferCase {
  name: &'static str,
  set: fn(&mut Config),
  clipboard: bool,
  gone: &'static [&'static str],
}

/// The agent tools here run over this stand-in for hc.
const FAKE_HC: &str = env!("CARGO_BIN_EXE_fake-hc-for-session");

fn offer_cases() -> [OfferCase; 6] {
  [
    OfferCase {
      name: "writable agents without the Herdr window",
      set: |_| {},
      clipboard: true,
      gone: &[],
    },
    OfferCase {
      name: "read-only agent tools",
      set: |config| config.agents.read_only = true,
      clipboard: true,
      gone: &[
        "start_agent",
        "send_message",
        "correct_message",
        "interrupt_agent",
        "stop_agent",
        "show_screen_to_agent",
      ],
    },
    OfferCase {
      name: "agents off, no other watcher",
      set: |config| config.agents.enabled = false,
      clipboard: true,
      gone: &[
        "check_agents",
        "read_agent",
        "list_agents",
        "start_agent",
        "send_message",
        "correct_message",
        "show_screen_to_agent",
        "turn_on_watch",
        "turn_off_watch",
        "set_timer",
        "cancel_timer",
        "recent_updates",
      ],
    },
    OfferCase {
      name: "screen tools off",
      set: |config| config.screen.enabled = false,
      clipboard: true,
      gone: &["look_at_screen", "show_screen_to_agent"],
    },
    OfferCase {
      name: "no clipboard tool",
      set: |_| {},
      clipboard: false,
      gone: &["copy_to_clipboard"],
    },
    OfferCase {
      name: "no web search",
      set: |config| {
        let mut settings = config.provider_settings();
        settings.web_search = false;
        config.providers.insert(config.provider.clone(), settings);
      },
      clipboard: true,
      gone: &["web_search"],
    },
  ]
}

fn settings_config(provider_id: &str) -> Config {
  let mut config = base_config();
  provider_id.clone_into(&mut config.provider);
  FAKE_HC.clone_into(&mut config.agents.hc);
  config
}

fn settings_harness(config: Config, clipboard: bool) -> Harness {
  let providers = Arc::new(FakeProviders::default());
  let secrets: Arc<dyn Secrets> = Arc::new(MemorySecrets::with([
    ("api-key/xai", "test-key"),
    ("api-key/openai", "test-key"),
  ]));
  let sources = SettingsSources {
    built: noberro_session::tools::DefaultSources::new(providers.clone())
      .with_capturer(Arc::new(NoScreen), None)
      .with_clipboard(Arc::new(NoClipboard)),
    clipboard,
  };
  let session = Session::builder(config, secrets)
    .providers(providers.clone())
    .sources(Arc::new(sources))
    .spawn();
  Harness {
    events: session.events(),
    session,
    providers,
    updates: mpsc::unbounded_channel().0,
    agents: Arc::default(),
    context: Arc::default(),
  }
}

/// The complete catalog, including MCP-only names and the argument that is never offered here.
fn known_tools() -> Vec<&'static str> {
  noberro_agents::Agents::new(
    noberro_agents::hc::HcClient::new(noberro_agents::hc::HcConfig::new(FAKE_HC)),
    noberro_agents::Window::new("/nonexistent/herdr-app", None),
    false,
  )
  .tool_defs()
  .iter()
  .map(|tool| tool.name)
  .chain([
    "wait_seconds",
    "end_conversation",
    "recent_updates",
    "turn_on_watch",
    "turn_off_watch",
    "set_timer",
    "cancel_timer",
    "web_search",
    "x_search",
    "show_agent",
    "look_at_screen",
    "show_screen_to_agent",
    "copy_to_clipboard",
  ])
  .collect()
}

fn assert_only_offered(text: &str, known: &[&str], offered: &[String], what: &str) {
  for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
    assert!(
      !known.contains(&word) || offered.iter().any(|tool| tool == word),
      "{what}: names unavailable {word}: {text}"
    );
  }
}

fn assert_model_tools(known: &[&str], tools: &[ProviderTool], instructions: &str, voice: Option<&str>, what: &str) {
  let offered = tool_names(tools);
  let has = |name: &str| offered.iter().any(|tool| tool == name);
  for timer in ["set_timer", "cancel_timer"] {
    assert_eq!(has(timer), has("check_agents"), "{what}: {timer}");
  }
  for excluded in ["skill", "watch_agents", "wait_agent"] {
    assert!(!has(excluded), "{what}: {excluded} is offered");
  }
  assert_only_offered(instructions, known, &offered, what);
  for tool in tools {
    if let ProviderTool::Function(spec) = tool {
      let function = format!("{what}, {}", spec.name);
      assert_only_offered(&spec.description, known, &offered, &function);
      assert_only_offered(&spec.parameters.to_string(), known, &offered, &function);
    }
  }
  for prompt in [Some(instructions), voice].into_iter().flatten() {
    let lower = prompt.to_ascii_lowercase();
    assert!(
      has("web_search") || !(lower.contains("web search") || lower.contains("search the web")),
      "{what}: advertises web search: {prompt}"
    );
    if !has("recent_updates") {
      assert!(
        !lower.contains("the app tells the person on its own"),
        "{what}: {prompt}"
      );
    }
  }
  if let Some(voice) = voice {
    // The Live model has no functions, not even those offered to the backend.
    assert_only_offered(voice, known, &[], what);
    for (line, tool) in [
      ("- Coding agents:", "check_agents"),
      ("send a message to an agent", "send_message"),
      (
        "take back or replace a prompt already sent to an agent",
        "correct_message",
      ),
      ("interrupt or stop an agent", "interrupt_agent"),
      ("show an agent in the Herdr window", "show_agent"),
      ("- Screen:", "look_at_screen"),
      ("show it to a coding agent", "show_screen_to_agent"),
      ("- Clipboard:", "copy_to_clipboard"),
      ("- Web search:", "web_search"),
      ("- Updates:", "recent_updates"),
      ("start a new agent with a task", "start_agent"),
    ] {
      assert_eq!(
        voice.contains(line),
        has(tool),
        "{what}: {line:?} in the voice prompt: {voice}"
      );
    }
    for tool in tools {
      if let ProviderTool::Function(spec) = tool {
        assert!(!voice.contains(&spec.name), "{what}: Live names {}: {voice}", spec.name);
      }
    }
    if !has("start_agent") {
      assert!(!voice.contains("Starting a new agent"), "{what}: {voice}");
    }
  }
}

#[tokio::test]
async fn a_prompt_names_only_the_tools_its_model_is_offered() {
  let known = known_tools();
  for provider_id in ["xai", "openai"] {
    for case in &offer_cases() {
      let mut config = settings_config(provider_id);
      (case.set)(&mut config);
      let mut h = settings_harness(config, case.clipboard);
      let provider = h.talk().await;
      let setup = &provider.setup;
      let offered = tool_names(&setup.tools);
      let has = |name: &str| offered.iter().any(|tool| tool == name);
      let what = format!("{provider_id}, {}", case.name);
      assert!(!has("show_agent"), "{what}: the Herdr window is off");
      for gone in case.gone {
        assert!(!has(gone), "{what}: {gone} is still offered: {offered:?}");
      }
      if case.gone.is_empty() {
        for tool in [
          "check_agents",
          "send_message",
          "correct_message",
          "turn_on_watch",
          "turn_off_watch",
          "set_timer",
          "cancel_timer",
          "recent_updates",
          "start_agent",
          "interrupt_agent",
          "show_screen_to_agent",
          "copy_to_clipboard",
          "web_search",
        ] {
          assert!(has(tool), "{what}: {tool} is not offered: {offered:?}");
        }
        assert!(
          setup.instructions.contains("interrupt_agent") && setup.instructions.contains("copy_to_clipboard"),
          "{what}: the complete prompt names its tools: {}",
          setup.instructions
        );
      }
      let voice = setup
        .delegation
        .as_ref()
        .map(|delegation| delegation.voice_instructions.as_str());
      assert_eq!(voice.is_some(), provider_id == "openai", "{what}");
      assert_model_tools(&known, &setup.tools, &setup.instructions, voice, &what);
      if !has("check_agents") {
        assert!(!setup.instructions.contains("## agents tools"), "{what}");
        h.session.brief().await;
        let told = follow_ups(&provider);
        assert_eq!(told.len(), 1, "{what}: {told:?}");
        assert!(told[0].contains("catch-up"), "{what}: {told:?}");
        assert_only_offered(&told[0], &known, &offered, &what);
      }
      h.session.shutdown().await;
    }
  }
}

#[tokio::test]
async fn read_only_changes_the_tools_and_both_prompts_in_the_open_conversation() {
  let known = known_tools();
  for provider_id in ["xai", "openai"] {
    let mut config = settings_config(provider_id);
    let mut h = settings_harness(config.clone(), true);
    let provider = h.talk().await;
    assert!(provider.setup.instructions.contains("send_message"));
    for read_only in [true, false] {
      config.agents.read_only = read_only;
      h.session.reload(config.clone()).await;
      let update = provider.next_tool_update().await;
      let voice = update.voice_instructions.as_deref();
      assert_eq!(voice.is_some(), provider_id == "openai");
      assert_model_tools(&known, &update.tools, &update.instructions, voice, provider_id);
      assert!(update.instructions.contains("check_agents"));
      let names = tool_names(&update.tools);
      assert!(names.iter().any(|name| name == "list_templates"));
      for name in [
        "start_agent",
        "send_message",
        "correct_message",
        "interrupt_agent",
        "stop_agent",
        "show_screen_to_agent",
      ] {
        assert_eq!(
          names.iter().any(|tool| tool == name),
          !read_only,
          "{provider_id}: {name}"
        );
      }
      assert!(update.instructions.contains("## agents tools"));
      assert_eq!(update.instructions.contains("read-only"), read_only);
      assert_eq!(update.instructions.contains("send_message"), !read_only);
      assert_eq!(update.instructions.contains("correct_message"), !read_only);
      let context = h.session.context().await;
      assert_eq!(context.contains("send_message"), !read_only, "{context}");
      assert_eq!(context.contains("correct_message"), !read_only, "{context}");
    }
    assert_eq!(h.providers.opened().len(), 1);
    h.session.shutdown().await;
  }
}

#[tokio::test]
async fn digest_material_keeps_an_unsent_draft_below_the_answer() {
  let dir = tempfile::tempdir().unwrap();
  let path = dir.path().join("scenario.json");
  let tail = "Saved the report.\n❯ Send it to Jordan\nmode: standard · 34% context";
  let scenario = json!({
    "terminals": [{
      "address": "t1", "state": "live", "argv": ["omp"], "cwd": "/work", "created_ms": 1000,
      "cols": 100, "rows": 30, "status": {"app": "omp", "state": "done"}
    }],
    "screens": {"t1": tail}
  });
  std::fs::write(&path, scenario.to_string()).unwrap();
  let mut config = noberro_agents::hc::HcConfig::new(FAKE_HC);
  config.args = vec!["connect".into(), "--scenario".into(), path.into()];
  let agents = noberro_agents::Agents::new(
    noberro_agents::hc::HcClient::new(config),
    noberro_agents::Window::new("/nonexistent/herdr-app", None),
    false,
  );
  let registry = noberro_session::tools::Registry::new();
  registry
    .sync(vec![Arc::new(noberro_session::tools::agents::AgentsSource::new(
      agents,
    ))])
    .await;
  let material = registry.digest_material("t1").await.unwrap();
  assert_eq!(material.as_deref(), Some(tail));
  registry.close_all().await;
}

#[tokio::test]
async fn chat_offers_agent_interruption_only_with_write_access() {
  for read_only in [false, true] {
    let mut config = settings_config("openai");
    config.agents.read_only = read_only;
    let h = settings_harness(config, true);
    h.session.chat("Interrupt the agent.".to_owned()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), h.providers.chat_opened.notified())
      .await
      .expect("the chat opened");
    let chat = h.providers.chat();
    let names = tool_names(&chat.setup.tools);
    assert_eq!(names.iter().any(|name| name == "interrupt_agent"), !read_only);
    assert_eq!(names.iter().any(|name| name == "correct_message"), !read_only);
    assert_only_offered(&chat.setup.instructions, &known_tools(), &names, "chat");
    h.session.shutdown().await;
  }
}

const PADDED: &str = "Summarize your changes: what was added, what was removed, what was refactored, and what is \
still open. Do not change any code.";

#[tokio::test(start_paused = true)]
async fn a_message_that_asks_for_much_more_than_the_person_did_is_sent_back_once() {
  let mut h = with_send_message(base_config());
  let provider = h.talk().await;
  let send = |id: &str, text: &str| {
    call(&provider, id, "send_message", &json!({"agent": "web", "text": text}));
  };
  provider.emit(ProviderEvent::UserTranscript(
    "Ask web to sum up its changes.".to_owned(),
  ));
  send("c1", PADDED);
  settle().await;
  let declined = output(&provider, "c1");
  assert!(
    declined.starts_with("Not run") && declined.contains("\"Ask web to sum up its changes.\""),
    "{declined}"
  );
  send("c2", PADDED);
  sent().await;
  assert!(output(&provider, "c2").starts_with("Sent."), "the model stands by it");

  provider.emit(ProviderEvent::UserTranscript("Tell it to commit.".to_owned()));
  send("c3", "Commit your changes.");
  sent().await;
  assert!(output(&provider, "c3").starts_with("Sent."), "as short as it was said");

  // The agent is named in a second utterance: both count as what was asked.
  provider.emit(ProviderEvent::UserTranscript(format!("Now this one. {PADDED}")));
  provider.emit(ProviderEvent::UserTranscript("The one in front.".to_owned()));
  send("c4", PADDED);
  sent().await;
  assert!(output(&provider, "c4").starts_with("Sent."));
}

/// Waits out the second the fake `send_message` takes.
async fn sent() {
  tokio::time::sleep(Duration::from_secs(2)).await;
}

#[tokio::test(start_paused = true)]
async fn a_typed_turn_and_a_delegating_provider_send_long_messages_at_once() {
  let h = with_send_message(base_config());
  h.session
    .chat("Ask web to sum up its changes.".to_owned())
    .await
    .unwrap();
  settle().await;
  let chat = h.providers.chat();
  call(&chat, "c1", "send_message", &json!({"agent": "web", "text": PADDED}));
  sent().await;
  assert!(output(&chat, "c1").starts_with("Sent."));

  let mut config = base_config();
  config.provider = "openai".to_owned();
  let mut h = with_send_message(config);
  let provider = h.talk().await;
  provider.emit(ProviderEvent::UserTranscript(
    "Ask web to sum up its changes.".to_owned(),
  ));
  call(
    &provider,
    "c1",
    "send_message",
    &json!({"agent": "web", "text": PADDED}),
  );
  sent().await;
  assert!(output(&provider, "c1").starts_with("Sent."));
}

#[tokio::test]
async fn a_correction_stops_a_pending_agent_interruption() {
  let mut h = settings_harness(settings_config("openai"), true);
  let provider = h.talk().await;
  provider.emit(ProviderEvent::Working(true));
  provider.emit(ProviderEvent::UserTranscript("No, let it finish.".to_owned()));
  provider.emit(ProviderEvent::UserTranscript("And check the tests.".to_owned()));
  call(&provider, "interrupt", "interrupt_agent", &json!({"agent": "t1"}));
  h.until(
    Duration::from_secs(5),
    |event| matches!(event, SessionEvent::Tool { state: ToolState::Finished { id, .. }, .. } if id == "interrupt"),
  )
  .await;
  let declined = output(&provider, "interrupt");
  assert!(
    declined.starts_with("Not run") && declined.contains("No, let it finish. And check the tests."),
    "{declined}"
  );
  h.session.shutdown().await;
}

#[tokio::test]
async fn checking_a_sent_prompt_does_not_authorize_a_pending_replacement() {
  for tool in ["send_message", "correct_message"] {
    let mut h = settings_harness(settings_config("openai"), true);
    let provider = h.talk().await;
    provider.emit(ProviderEvent::Working(true));
    provider.emit(ProviderEvent::UserTranscript("No, that wasn't it.".to_owned()));
    for (id, name, args) in [
      ("inspect", "read_agent", json!({"agent":"t1"})),
      ("stale", tool, json!({"agent":"t1","text":"Apply it."})),
    ] {
      call(&provider, id, name, &args);
      h.until(Duration::from_secs(5), |event| {
      matches!(event, SessionEvent::Tool { state: ToolState::Finished { id: finished, .. }, .. } if finished == id)
    }).await;
    }
    let inspection = output(&provider, "inspect");
    assert!(inspection.contains("screen of t1"), "{inspection}");
    let declined = output(&provider, "stale");
    assert!(
      declined.starts_with("Not run") && declined.contains("No, that wasn't it."),
      "{declined}"
    );
    h.session.shutdown().await;
  }
}

#[tokio::test(start_paused = true)]
async fn the_voice_lists_only_services_that_reach_the_backend() {
  let mut config = base_config();
  config.provider = "openai".to_owned();
  let hosted = |label: &str| McpServerConfig {
    route: McpRoute::Provider,
    hosted_approved: vec!["ping".to_owned()],
    ..ping_connector(label)
  };
  config.mcp_servers = vec![
    ping_connector("calendar"),
    McpServerConfig {
      url: None,
      ..ping_connector("offline")
    },
    connector("hidden"),
    hosted("weather"),
    McpServerConfig {
      route: McpRoute::Provider,
      ..ping_connector("partial")
    },
    McpServerConfig {
      url: None,
      ..hosted("unrouted")
    },
  ];
  let mut h = harness(Options {
    config: config.clone(),
    ..Options::default()
  });
  let provider = h.talk().await;
  let names = tool_names(&provider.setup.tools);
  assert!(names.iter().any(|name| name == "calendar__ping"));
  assert!(names.iter().any(|name| name == "remote:weather"));
  assert!(!names.iter().any(|name| name == "remote:partial"));
  let voice = &provider.setup.delegation.as_ref().unwrap().voice_instructions;
  let services = voice.lines().find(|line| line.contains("Connected services:")).unwrap();
  assert!(
    services.contains("calendar") && services.contains("weather"),
    "{services}"
  );
  for missing in ["offline", "hidden", "partial", "unrouted"] {
    assert!(!services.contains(missing), "{services}");
  }
  for server in &mut config.mcp_servers {
    server.enabled_tools.clear();
    server.all_tools = false;
  }
  h.session.reload(config).await;
  let update = provider.next_tool_update().await;
  let names = tool_names(&update.tools);
  assert!(
    !names
      .iter()
      .any(|name| name == "calendar__ping" || name == "remote:weather")
  );
  let voice = update.voice_instructions.unwrap();
  assert!(!voice.contains("calendar") && !voice.contains("weather"), "{voice}");
}

async fn live_conversation() -> (Harness, Arc<FakeProvider>) {
  let mut h = harness(Options {
    config: settings_config("openai"),
    ..Options::default()
  });
  let provider = h.talk().await;
  (h, provider)
}

/// Replace the extra services with one that changes the voice model's delegation instructions.
async fn offer_service(h: &Harness, provider: &FakeProvider, label: &str) {
  let mut config = settings_config("openai");
  config.mcp_servers.push(ping_connector(label));
  h.session.reload(config).await;
  let update = provider.next_tool_update().await;
  assert!(tool_names(&update.tools).contains(&format!("{label}__ping")));
  let voice = update.voice_instructions.unwrap();
  assert!(voice.contains(label), "{voice}");
  assert_ne!(voice, provider.setup.delegation.as_ref().unwrap().voice_instructions);
}

fn assert_first_connection(h: &Harness, provider: &FakeProvider) {
  assert_eq!(h.providers.opened().len(), 1);
  assert_eq!(provider.connect_times().len(), 1);
  assert!(!provider.sent().contains(&Sent::Disconnect));
}

#[tokio::test(start_paused = true)]
async fn a_live_voice_prompt_change_waits_for_the_tool_and_the_speaker_then_resumes_with_history() {
  let (mut h, provider) = live_conversation().await;
  call(&provider, "list", "list_agents", &json!({"about": ["web"]}));
  h.phase(Phase::Thinking).await;
  offer_service(&h, &provider, "calendar").await;
  // Once deferred, the tool still runs even though the conversation is listening again.
  tokio::time::sleep(Duration::from_secs(7)).await;
  assert_eq!(output(&provider, "list"), DEFERRED_OUTPUT);
  provider.emit(ProviderEvent::TurnDone);
  h.phase(Phase::Listening).await;
  tokio::time::sleep(Duration::from_secs(5)).await;
  assert_first_connection(&h, &provider);

  provider.emit(ProviderEvent::UserSpeechStarted);
  tokio::time::sleep(Duration::from_secs(15)).await;
  assert!(follow_ups(&provider).iter().any(|text| text.contains("It finished.")));
  assert_first_connection(&h, &provider);
  provider.emit(ProviderEvent::UserSpeechStopped);
  exchange(&mut h, &provider, "How is web?", "Web is working.").await;
  tokio::time::sleep(Duration::from_secs(1)).await;
  assert_first_connection(&h, &provider);
  tokio::time::sleep(Duration::from_secs(6)).await;
  assert_eq!(h.providers.opened().len(), 1);
  assert_eq!(provider.connect_times().len(), 2);
  // The person started speaking before the tool's result came, so the question goes first.
  assert!(provider.sent().iter().any(|sent| {
    matches!(sent, Sent::History(record, _) if record
      .text
      .split_once("User: How is web?\n")
      .is_some_and(|(_, rest)| rest.contains("It finished.") && rest.contains("Assistant: Web is working.")))
  }));
  let report = "web: Ada finished. Should login support passkeys?";
  let decision = "web needs a decision on passkey support.";
  h.providers
    .answer_updates(TextMode::Answer(update_answer("decision", decision)));
  h.updates.send(vec![report.to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(8)).await;
  assert!(follow_ups(&provider).iter().any(|text| text.contains(report)));
}

#[tokio::test(start_paused = true)]
async fn live_watch_commands_change_the_backend_prompt_without_reconnecting() {
  let (mut h, provider) = live_conversation().await;
  let voice = &provider.setup.delegation.as_ref().unwrap().voice_instructions;
  for (on, name) in [(true, "turn_on_watch"), (false, "turn_off_watch")] {
    call(&provider, name, name, &json!({}));
    watch_is(&mut h, on).await;
    let update = provider.next_tool_update().await;
    assert_eq!(update.voice_instructions.as_ref(), Some(voice));
    assert!(
      update
        .instructions
        .contains(&updates_section(on, Offered::of(&update.tools)))
    );
    assistant_says(&provider, "Done.");
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_first_connection(&h, &provider);
  }
}

#[tokio::test(start_paused = true)]
async fn restoring_the_live_voice_prompt_mid_answer_cancels_the_reconnect() {
  let (h, provider) = live_conversation().await;
  provider.emit(ProviderEvent::AssistantDelta("Web is working.".to_owned()));
  settle().await;
  offer_service(&h, &provider, "calendar").await;
  tokio::time::sleep(Duration::from_secs(5)).await;
  assert_first_connection(&h, &provider);
  h.session.reload(settings_config("openai")).await;
  let restored = provider.next_tool_update().await;
  assert_eq!(
    restored.voice_instructions.as_ref(),
    Some(&provider.setup.delegation.as_ref().unwrap().voice_instructions)
  );
  provider.emit(ProviderEvent::TurnDone);
  tokio::time::sleep(Duration::from_secs(8)).await;
  assert_first_connection(&h, &provider);
}

#[tokio::test(start_paused = true)]
async fn a_network_reconnect_picks_up_the_latest_live_voice_prompt_once() {
  let (mut h, provider) = live_conversation().await;
  exchange(&mut h, &provider, "How is web?", "Web is working.").await;
  offer_service(&h, &provider, "calendar").await;
  provider.emit(ProviderEvent::Closed(None));
  h.phase(Phase::Reconnecting).await;
  offer_service(&h, &provider, "weather").await;
  assert_eq!(
    provider.connect_times().len(),
    1,
    "the new prompt arrived before the retry"
  );
  h.phase(Phase::Listening).await;
  tokio::time::sleep(Duration::from_secs(8)).await;
  assert_eq!(h.providers.opened().len(), 1);
  assert_eq!(
    provider.connect_times().len(),
    2,
    "no extra refresh after the network retry"
  );
}

#[tokio::test(start_paused = true)]
async fn an_edited_catch_up_joins_the_normal_instructions_without_a_new_connection() {
  let mut config = base_config();
  config.instructions = Some("Keep answers short.".to_owned());
  let mut h = harness(Options {
    config: config.clone(),
    agents: vec![agent("web", "done")],
    ..Options::default()
  });
  settle().await;
  let provider = h.talk().await;
  assert!(provider.setup.instructions.contains("Keep answers short."));
  let own = "- Name only the agents that need me.";
  config.catch_up_instructions = Some(own.to_owned());
  h.session.reload(config).await;
  settle().await;
  h.session.brief().await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1, "the open connection carries it");
  assert!(
    told[0].contains(own) && told[0].contains("First call check_agents"),
    "{told:?}"
  );
  assert_eq!(h.providers.opened().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn disabling_agents_drops_their_digests_but_keeps_an_independent_watcher() {
  let mut config = base_config();
  config.provider = "openai".to_owned();
  config.instructions = Some("Keep answers short.".to_owned());
  let mut h = harness(Options {
    config: config.clone(),
    agents: vec![agent("web", "done")],
    ..Options::default()
  });
  settle().await;
  let provider = h.talk().await;
  assert!(digest_section(&provider.setup.instructions).is_some());
  config.agents.enabled = false;
  config.mcp_servers.push(McpServerConfig {
    watch_tool: Some("watch".to_owned()),
    ..connector("studio")
  });
  h.session.reload(config).await;
  let update = provider.next_tool_update().await;
  let names = tool_names(&update.tools);
  assert!(names.iter().any(|name| name == "recent_updates"));
  assert!(!names.iter().any(|name| name == "check_agents"));
  assert!(!names.iter().any(|name| name == "studio__ping"));
  assert!(digest_section(&update.instructions).is_none());
  assert!(update.instructions.contains("Keep answers short."));
  assert!(!update.instructions.contains("## agents tools"));
  let voice = update.voice_instructions.as_deref().unwrap();
  assert!(voice.contains("Keep answers short."));
  assert_model_tools(
    &known_tools(),
    &update.tools,
    &update.instructions,
    Some(voice),
    "MCP watcher",
  );
  h.session.brief().await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1);
  assert!(!told[0].contains("check_agents"), "{told:?}");
}

/// Watch opened a session, announced, and the person answered it.
async fn joined_announcement(h: &mut Harness) -> Arc<FakeProvider> {
  let provider = announce(h, "web: Ada finished.").await;
  assistant_says(&provider, "Ada finished the login fix in web.");
  tokio::time::sleep(Duration::from_secs(2)).await;
  user_asks(&provider, "Ok, did it push?");
  provider
}

#[tokio::test(start_paused = true)]
async fn a_watch_session_the_person_answered_stays_open_through_a_long_silence() {
  let mut h = watching(speech_config()).await;
  let provider = joined_announcement(&mut h).await;
  assistant_says(&provider, "It did not push.");
  tokio::time::sleep(Duration::from_secs(600)).await;
  assert!(h.session.phase().is_active(), "the person answered: it is theirs");
  assert_ne!(provider.sent().last(), Some(&Sent::Close));
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Watching);
}

#[tokio::test(start_paused = true)]
async fn a_conversation_the_person_opened_outlasts_a_long_silence_and_ends_with_end_conversation() {
  let (mut h, _device, mic) = with_microphone(base_config());
  settle().await;
  let provider = h.talk().await;
  user_asks(&provider, "How is web?");
  assistant_says(&provider, "Web is working.");
  tokio::time::sleep(Duration::from_secs(600)).await;
  assert_eq!(h.session.phase(), Phase::Listening, "silence never closes it");
  // The connection rested meanwhile; the first word connects it again.
  mic_chunk(&mic, 1).await;
  settle().await;
  assert_eq!(provider.connect_times().len(), 2);
  user_asks(&provider, "Thanks, that's all.");
  call(&provider, "end1", "end_conversation", &json!({}));
  assistant_says(&provider, "Bye.");
  h.phase(Phase::Idle).await;
  assert_eq!(provider.sent().last(), Some(&Sent::Close));
}

#[tokio::test(start_paused = true)]
async fn a_conversation_the_person_opened_outlasts_a_long_silence_and_ends_with_stop() {
  let mut h = harness(Options::default());
  settle().await;
  let provider = h.talk().await;
  tokio::time::sleep(Duration::from_secs(600)).await;
  assert_eq!(h.session.phase(), Phase::Listening, "silence never closes it");
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Idle);
  assert_eq!(provider.sent().last(), Some(&Sent::Close));
}

#[tokio::test(start_paused = true)]
async fn an_announcement_names_the_session_only_to_tell_apart_agents_of_one_project() {
  let mut h = watching(speech_config()).await;
  let provider = announce(&mut h, "web: Ada {Login fix} finished.").await;
  let told = follow_ups(&provider);
  assert!(told[0].contains("- web: Ada finished."), "{told:?}");
  assert!(!told[0].contains("Login fix"), "one agent of web: no title: {told:?}");

  let mut h = watching(speech_config()).await;
  h.updates
    .send(vec![
      "api: Ben {Cache layer} finished.".to_owned(),
      "web: Ada {Login fix} finished.".to_owned(),
    ])
    .unwrap();
  h.phase(Phase::Listening).await;
  let told = follow_ups(&h.providers.last());
  assert!(
    told[0].contains("- api: Ben finished.\n- web: Ada finished."),
    "{told:?}"
  );

  let mut h = watching(speech_config()).await;
  h.updates
    .send(vec![
      "web: Ada {Login fix} finished.".to_owned(),
      "web: Ben {Cache layer} failed.".to_owned(),
    ])
    .unwrap();
  h.phase(Phase::Listening).await;
  let told = follow_ups(&h.providers.last());
  assert!(
    told[0].contains("- web: Ada {Login fix} finished.\n- web: Ben {Cache layer} failed."),
    "two agents of web: both titles: {told:?}"
  );
}

/// Watch on with the fake audio, so the microphone can be checked.
async fn watching_with_audio() -> (Harness, Arc<FakeAudio>, MicSlot) {
  let (mut h, device, mic) = with_microphone(speech_config());
  h.session.set_watch(true).await;
  h.phase(Phase::Watching).await;
  settle().await;
  (h, device, mic)
}

const DECISION_REPORT: &str =
  "web: Ada is blocked. Visible terminal text: \"Keep passwords or use passkeys?\" [handle t-web]";
const DECISION_SUMMARY: &str = "web needs a choice between passwords and passkeys.";

async fn watch_decision(h: &Harness) {
  h.providers
    .answer_updates(TextMode::Answer(update_answer("decision", DECISION_SUMMARY)));
  h.updates.send(vec![DECISION_REPORT.to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
}

#[tokio::test(start_paused = true)]
async fn watch_notifies_and_writes_to_chat_by_default_without_opening_the_microphone_until_talk() {
  let (mut h, _device, mic) = with_microphone(base_config());
  h.session.set_watch(true).await;
  h.phase(Phase::Watching).await;
  watch_decision(&h).await;
  let [alert]: [_; 1] = notifications(&mut h).try_into().unwrap();
  assert_eq!(alert.agent.as_deref(), Some("t-web"));
  assert!(!alert.title.contains("t-web"));
  assert_eq!(alert.body, DECISION_SUMMARY);
  let view = h.session.chat_state();
  {
    let state = view.borrow();
    assert_eq!(state.lines.len(), 1);
    assert_eq!(state.lines[0].role, Role::Assistant);
    assert!(state.lines[0].is_final);
    assert_eq!(state.lines[0].text, DECISION_SUMMARY);
  }
  assert_eq!(h.session.phase(), Phase::Watching);
  assert!(h.providers.opened().is_empty());
  assert!(mic.lock().unwrap().is_none());

  h.session.talk_about(alert).await;
  h.phase(Phase::Listening).await;
  let voice = h.providers.last();
  assert!(voice.setup.instructions.contains("t-web"));
  assert!(voice.setup.instructions.contains(DECISION_SUMMARY));
  assert_eq!(texts(&voice).len(), 0);
  assert_eq!(view.borrow().lines.len(), 1, "Talk did not invent a user turn");
}

#[tokio::test(start_paused = true)]
async fn watch_speaks_the_full_update_once_and_only_both_also_notifies() {
  for delivery in [AgentDelivery::Speech, AgentDelivery::Both] {
    let mut config = base_config();
    config.app.agent_delivery = delivery;
    let mut h = watching(config).await;
    watch_decision(&h).await;
    let voice = h.providers.last();
    let spoken = follow_ups(&voice);
    assert_eq!(spoken.len(), 1);
    assert!(spoken[0].contains(DECISION_REPORT));
    assistant_says(&voice, "Web needs your decision about passkeys.");
    settle().await;
    let alerts = notifications(&mut h);
    if delivery == AgentDelivery::Both {
      assert_eq!(alerts.len(), 1);
      assert_eq!(alerts[0].body, DECISION_SUMMARY);
    } else {
      assert_eq!(alerts.len(), 0);
    }
    let view = h.session.chat_state();
    assert_eq!(view.borrow().lines.len(), 1, "the announcement is the only chat entry");
    assert_eq!(view.borrow().lines[0].text, "Web needs your decision about passkeys.");
  }
}

/// Sends an update and waits for the session it opens to listen.
async fn announce(h: &mut Harness, update: &str) -> Arc<FakeProvider> {
  h.updates.send(vec![update.to_owned()]).unwrap();
  h.phase(Phase::Connecting).await;
  h.phase(Phase::Listening).await;
  h.providers.last()
}

#[tokio::test(start_paused = true)]
async fn an_announcement_lost_with_its_connection_is_told_again() {
  let (mut h, _device, _mic) = watching_with_audio().await;
  let provider = announce(&mut h, "web: Ada finished the login fix.").await;
  provider.emit(ProviderEvent::AssistantDelta("Ada fin".to_owned()));
  settle().await;
  provider.emit(ProviderEvent::Closed(None));
  reconnected(&mut h).await;
  tokio::time::sleep(Duration::from_secs(10)).await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 2, "{told:?}");
  assert!(told[1].contains("- web: Ada finished the login fix."));
}

#[tokio::test(start_paused = true)]
async fn an_announcement_still_waiting_for_its_first_connection_is_told_once() {
  let (mut h, _device, _mic) = watching_with_audio().await;
  h.providers.mode.store(REFUSE, Ordering::SeqCst);
  h.updates
    .send(vec!["web: Ada finished the login fix.".to_owned()])
    .unwrap();
  h.phase(Phase::Reconnecting).await;
  h.providers.mode.store(READY, Ordering::SeqCst);
  reconnected(&mut h).await;
  tokio::time::sleep(Duration::from_secs(10)).await;
  assert_eq!(
    follow_ups(&h.providers.last()).len(),
    1,
    "the provider still holds the first"
  );
}

#[tokio::test(start_paused = true)]
async fn watching_without_an_update_never_connects_or_opens_the_microphone() {
  let (h, _device, mic) = watching_with_audio().await;
  tokio::time::sleep(Duration::from_secs(600)).await;
  assert!(h.providers.opened().is_empty());
  assert!(mic.lock().unwrap().is_none(), "the microphone stays closed");
  assert_eq!(h.session.phase(), Phase::Watching);
}

#[tokio::test(start_paused = true)]
async fn an_update_opens_a_session_that_announces_it_with_the_microphone_open_then_stays_open() {
  let (mut h, device, _mic) = watching_with_audio().await;
  let provider = announce(&mut h, "web: Ada finished the login fix.").await;
  assert!(
    provider
      .setup
      .instructions
      .contains(&updates_section(true, Offered::of(&provider.setup.tools)))
  );
  assert!(tool_names(&provider.setup.tools).contains(&"recent_updates".to_owned()));
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1);
  assert!(told[0].starts_with("[Automatic update from the app"));
  assert!(told[0].contains("- web: Ada finished the login fix."));
  assert_eq!(device.muted(), Some(false), "an announcement never mutes the person");
  provider.emit(ProviderEvent::AssistantDelta("Ada finished the login fix.".to_owned()));
  provider.emit(ProviderEvent::Audio(vec![0; 480]));
  tokio::time::sleep(Duration::from_secs(5)).await;
  assert_eq!(device.muted(), Some(false));
  provider.emit(ProviderEvent::TurnDone);
  tokio::time::sleep(Duration::from_secs(2)).await;
  assert_eq!(device.muted(), Some(false));
  tokio::time::sleep(Duration::from_secs(600)).await;
  assert_eq!(
    h.session.phase(),
    Phase::Listening,
    "nobody answered, and it is still open"
  );
  assert_eq!(device.muted(), Some(false));
  assert_eq!(
    provider.sent().last(),
    Some(&Sent::Disconnect),
    "the quiet connection rests"
  );
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Watching);
  // Told once: a later brief has nothing collected to repeat.
  h.session.brief().await;
  h.phase(Phase::Listening).await;
  assert_catch_up_only(&h.providers.last());
}

#[tokio::test(start_paused = true)]
async fn answering_the_announcement_makes_a_normal_session_that_ends_back_in_watching() {
  let (mut h, device, _mic) = watching_with_audio().await;
  let provider = announce(&mut h, "api: Ben is blocked on a question.").await;
  provider.emit(ProviderEvent::AssistantDelta("Ben is blocked.".to_owned()));
  provider.emit(ProviderEvent::TurnDone);
  tokio::time::sleep(Duration::from_secs(2)).await;
  provider.emit(ProviderEvent::UserSpeechStarted);
  provider.emit(ProviderEvent::UserTranscript("Tell it to go ahead.".to_owned()));
  provider.emit(ProviderEvent::UserSpeechStopped);
  tokio::time::sleep(Duration::from_secs(10)).await;
  assert!(h.session.phase().is_active());
  assert_eq!(device.muted(), Some(false));
  provider.emit(ProviderEvent::FunctionCall {
    call_id: "end1".to_owned(),
    name: "end_conversation".to_owned(),
    arguments: "{}".to_owned(),
  });
  provider.emit(ProviderEvent::TurnDone);
  h.phase(Phase::Watching).await;
}

#[tokio::test(start_paused = true)]
async fn updates_arriving_together_are_one_announcement() {
  let mut h = watching(speech_config()).await;
  h.updates
    .send(vec!["web: Ada finished.".to_owned(), "api: Ben failed.".to_owned()])
    .unwrap();
  h.phase(Phase::Listening).await;
  let told = follow_ups(&h.providers.last());
  assert_eq!(told.len(), 1);
  assert!(told[0].contains("- web: Ada finished.\n- api: Ben failed."));
}

#[tokio::test(start_paused = true)]
async fn turning_watch_off_mid_session_keeps_voice_until_the_person_hangs_up() {
  let mut h = watching(speech_config()).await;
  let provider = announce(&mut h, "web: Ada finished.").await;
  h.session.set_watch(false).await;
  watch_is(&mut h, false).await;
  assert!(h.session.phase().is_active());
  assert!(!provider.sent().contains(&Sent::Close));
  user_asks(&provider, "Which tests passed?");
  assistant_says(&provider, "The login tests.");
  settle().await;
  assert_eq!(
    h.session.chat_state().borrow().lines.last().unwrap().text,
    "The login tests."
  );
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Idle);
  assert_eq!(provider.sent().last(), Some(&Sent::Close));
  h.updates.send(vec!["api: Ben finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(60)).await;
  assert_eq!(h.providers.opened().len(), 1, "off means no more announcements");
}

#[tokio::test(start_paused = true)]
async fn a_failed_announcement_keeps_watch_and_the_update() {
  let mut h = watching(speech_config()).await;
  h.providers.mode.store(REFUSE, Ordering::SeqCst);
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  h.until(Duration::from_secs(200), |event| {
    matches!(event, SessionEvent::Phase(Phase::Error(_)))
  })
  .await;
  let failed = Instant::now();
  h.phase(Phase::Watching).await;
  assert_eq!(failed.elapsed().as_secs(), 5, "the error shows, then watching again");
  h.providers.mode.store(READY, Ordering::SeqCst);
  let provider = announce(&mut h, "api: Ben is blocked.").await;
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1);
  assert!(
    told[0].contains("- web: Ada finished.\n- api: Ben is blocked."),
    "the failed update is kept for the next announcement: {told:?}"
  );
}

#[tokio::test(start_paused = true)]
async fn talk_and_brief_while_watching_return_to_watching() {
  let mut h = watching(base_config()).await;
  let provider = h.talk().await;
  assert!(
    provider
      .setup
      .instructions
      .contains(&updates_section(true, Offered::of(&provider.setup.tools)))
  );
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Watching);
  h.session.brief().await;
  h.phase(Phase::Listening).await;
  let brief = h.providers.last();
  brief.emit(ProviderEvent::AssistantDelta("All quiet.".to_owned()));
  brief.emit(ProviderEvent::TurnDone);
  settle().await;
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Watching);
}

// MARK: Agent timers

mod timers {
  use super::*;

  fn answer(summary: &str, rearm: bool) -> TextMode {
    TextMode::Answer(json!({"summary": summary, "rearm": rearm}).to_string())
  }

  fn with_timers(agents: Vec<Mention>, answers: impl IntoIterator<Item = TextMode>) -> Harness {
    let h = harness(Options {
      agents,
      ..Options::default()
    });
    h.providers.timers.lock().unwrap().answers.extend(answers);
    h
  }

  fn take_reviews(h: &Harness) -> Vec<Value> {
    std::mem::take(&mut h.providers.timers.lock().unwrap().inputs)
  }

  async fn run(h: &mut Harness, provider: &FakeProvider, id: &str, name: &str, args: Value) {
    call(provider, id, name, &args);
    let event = h.until(Duration::from_secs(5), |event| {
      matches!(event, SessionEvent::Tool { state: ToolState::Finished { id: finished, .. }, .. } if finished == id)
    }).await;
    assert!(
      matches!(
        event,
        SessionEvent::Tool {
          state: ToolState::Finished { is_error: false, .. },
          ..
        }
      ),
      "{event:?}"
    );
  }

  async fn set(h: &mut Harness, provider: &FakeProvider, target: &str, minutes: u64, reason: &str) {
    let args = json!({"agent": target, "minutes": minutes, "reason": reason});
    run(h, provider, target, "set_timer", args).await;
  }

  async fn repeating(h: &mut Harness, provider: &FakeProvider, minutes: u64, reason: &str) {
    run(
      h,
      provider,
      "web",
      "set_timer",
      json!({"agent": "web", "minutes": minutes, "reason": reason, "repeat": true}),
    )
    .await;
  }

  #[tokio::test(start_paused = true)]
  async fn a_reviewer_cannot_turn_a_single_check_into_a_repeating_timer() {
    let mut h = with_timers(vec![agent("web", "working")], [answer("", true)]);
    let voice = h.talk().await;
    set(&mut h, &voice, "web", 1, "Check once.").await;
    h.session.stop().await;
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(take_reviews(&h).len(), 1);
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(take_reviews(&h).len(), 0);
  }

  #[tokio::test(start_paused = true)]
  async fn a_five_minute_check_survives_watch_changes_and_hangup_without_another_user_turn() {
    let mut h = with_timers(vec![agent("web", "blocked")], [answer(DECISION_SUMMARY, false)]);
    let voice = h.talk().await;
    user_asks(&voice, "Check web in five minutes.");
    set(&mut h, &voice, "web", 5, "Tell me if web is blocked.").await;
    assistant_says(&voice, "I'll check in five minutes.");
    settle().await;
    h.session.set_watch(true).await;
    h.session.set_watch(false).await;
    h.session.stop().await;
    tokio::time::sleep(Duration::from_secs(299)).await;
    assert_eq!(take_reviews(&h).len(), 0);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let [review]: [_; 1] = take_reviews(&h).try_into().unwrap();
    assert_eq!(review["reason"], "Tell me if web is blocked.");
    assert_eq!(review["minutes"], 5);
    assert_eq!(
      review["state"], "blocked",
      "the agent was working when the timer was set"
    );
    assert_eq!(review["terminal"], "Screen of t-web.");
    let [alert]: [_; 1] = notifications(&mut h).try_into().unwrap();
    assert_eq!(alert.agent.as_deref(), Some("t-web"));
    assert_eq!(alert.body, DECISION_SUMMARY);
    assert_eq!(h.session.phase(), Phase::Idle);
    assert_eq!(h.providers.opened().len(), 1);
    assert!(h.providers.chats.lock().unwrap().is_empty());
    let view = h.session.chat_state();
    let state = view.borrow();
    assert_eq!(state.lines.len(), 3);
    assert_eq!(state.lines[2].role, Role::Assistant);
    assert!(state.lines[2].is_final);
    assert_eq!(state.lines[2].text, DECISION_SUMMARY);
  }

  #[tokio::test(start_paused = true)]
  async fn a_chat_timer_can_rearm_silently_with_the_same_ten_minute_interval_and_reason() {
    let reason = "Check every ten minutes until the login fix passes, then tell me.";
    let mut h = with_timers(
      vec![agent("web", "working")],
      [answer("", true), answer(LOGIN_SUMMARY, false)],
    );
    h.session.chat(reason.to_owned()).await.unwrap();
    settle().await;
    let chat = h.providers.chat();
    repeating(&mut h, &chat, 10, reason).await;
    assistant_says(&chat, "I'll check web.");
    settle().await;
    let view = h.session.chat_state();
    for check in 1..=2 {
      tokio::time::sleep(Duration::from_secs(598)).await;
      assert!(take_reviews(&h).is_empty(), "check {check} ran early");
      assert_eq!(notifications(&mut h).len(), 0);
      assert_eq!(view.borrow().lines.len(), 2);
      tokio::time::sleep(Duration::from_secs(3)).await;
      let [review]: [_; 1] = take_reviews(&h).try_into().unwrap();
      assert_eq!(review["minutes"], 10);
      assert_eq!(review["reason"], reason);
      assert_eq!(review["terminal"], "Screen of t-web.");
    }
    let [alert]: [_; 1] = notifications(&mut h).try_into().unwrap();
    assert_eq!(alert.body, LOGIN_SUMMARY);
    assert_eq!(view.borrow().lines.len(), 3);
    assert_eq!(view.borrow().lines[2].text, LOGIN_SUMMARY);
    tokio::time::sleep(Duration::from_secs(601)).await;
    assert!(
      take_reviews(&h).is_empty(),
      "the final answer did not request another check"
    );
    assert!(h.providers.opened().is_empty());
    assert_eq!(h.providers.chats.lock().unwrap().len(), 1);
  }

  #[tokio::test(start_paused = true)]
  async fn replacement_and_cancellation_use_the_terminal_not_the_name_used_to_set_the_timer() {
    let agents = KNOWN.map(|project| agent(project, "working")).to_vec();
    let mut h = with_timers(agents, [answer("api passed.", false), answer(LOGIN_SUMMARY, false)]);
    let voice = h.talk().await;
    set(&mut h, &voice, "web", 1, "Old check.").await;
    set(&mut h, &voice, "api", 2, "Check the API tests.").await;
    set(&mut h, &voice, "t-web", 3, "Check login instead.").await;
    set(&mut h, &voice, "t-atlas", 1, "Check atlas.").await;
    run(&mut h, &voice, "cancel", "cancel_timer", json!({"agent":"atlas"})).await;
    h.session.stop().await;
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(take_reviews(&h).len(), 0);
    for (target, reason) in [("t-api", "Check the API tests."), ("t-web", "Check login instead.")] {
      tokio::time::sleep(Duration::from_secs(60)).await;
      let [review]: [_; 1] = take_reviews(&h).try_into().unwrap();
      assert_eq!(review["reason"], reason);
      assert_eq!(review["terminal"], format!("Screen of {target}."));
      let [alert]: [_; 1] = notifications(&mut h).try_into().unwrap();
      assert_eq!(alert.agent.as_deref(), Some(target));
    }
  }

  #[tokio::test(start_paused = true)]
  async fn cancel_or_reset_discards_an_in_flight_review_and_its_rearm() {
    for reset in [false, true] {
      let late = json!({"summary": LOGIN_SUMMARY, "rearm": true}).to_string();
      let mut h = with_timers(
        vec![agent("web", "working"), agent("api", "working")],
        [TextMode::Slow(Duration::from_secs(10), late)],
      );
      let voice = h.talk().await;
      repeating(&mut h, &voice, 1, "Report every minute.").await;
      if reset {
        set(&mut h, &voice, "api", 2, "Check the API.").await;
      }
      h.session.stop().await;
      tokio::time::sleep(Duration::from_secs(61)).await;
      assert_eq!(take_reviews(&h).len(), 1);
      if reset {
        h.session.reset_context().await;
        h.until(Duration::from_secs(1), |event| {
          *event == SessionEvent::NotificationsCleared
        })
        .await;
      } else {
        let next = h.talk().await;
        run(&mut h, &next, "cancel", "cancel_timer", json!({"agent":"t-web"})).await;
        h.session.stop().await;
      }
      tokio::time::sleep(Duration::from_secs(75)).await;
      assert_eq!(take_reviews(&h).len(), 0);
      assert_eq!(notifications(&mut h).len(), 0);
      assert_eq!(h.session.chat_state().borrow().lines.len(), 0);
    }
  }

  #[tokio::test(start_paused = true)]
  async fn a_closed_agent_does_not_transfer_its_timer_to_another_terminal_in_the_project() {
    let replacement = Mention {
      address: "t-other-web".to_owned(),
      ..agent("web", "working")
    };
    let mut h = with_timers(vec![replacement], [answer(LOGIN_SUMMARY, false)]);
    let voice = h.talk().await;
    set(&mut h, &voice, "web", 1, "Report on login.").await;
    h.session.stop().await;
    tokio::time::sleep(Duration::from_secs(125)).await;
    assert_eq!(take_reviews(&h).len(), 0);
    assert_eq!(notifications(&mut h).len(), 0);
    assert_eq!(h.session.chat_state().borrow().lines.len(), 0);
  }

  #[tokio::test(start_paused = true)]
  async fn a_check_told_by_voice_carries_its_summary_and_not_the_screen() {
    let mut h = with_timers(vec![agent("web", "blocked")], [answer(DECISION_SUMMARY, false)]);
    let voice = h.talk().await;
    user_asks(&voice, "How is web? Check it again in a minute.");
    run(&mut h, &voice, "look", "check_agents", json!({"about": ["web"]})).await;
    set(&mut h, &voice, "web", 1, "Tell me if web is blocked.").await;
    assistant_says(&voice, "Web is working. I'll check in a minute.");
    tokio::time::sleep(Duration::from_secs(75)).await;
    assert_eq!(take_reviews(&h).len(), 1);
    let told = follow_ups(&voice);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains(DECISION_SUMMARY), "{told:?}");
    assert!(!told[0].contains("Screen of t-web."), "{told:?}");
  }

  #[tokio::test(start_paused = true)]
  async fn a_check_of_an_ignored_agent_runs_while_background_digests_skip_it() {
    let mut h = with_timers(
      vec![agent("web", "working"), agent("api", "working")],
      [answer(DECISION_SUMMARY, false)],
    );
    h.agents.lock().unwrap().ignored.push("t-web".to_owned());
    let voice = h.talk().await;
    set(&mut h, &voice, "web", 5, "Tell me if web is blocked.").await;
    h.session.stop().await;
    h.show("t-web", "Keep passwords or use passkeys?");
    h.show("t-api", "Running the API tests.");
    tokio::time::sleep(Duration::from_secs(301)).await;
    let [review]: [_; 1] = take_reviews(&h).try_into().unwrap();
    assert_eq!(review["terminal"], "Keep passwords or use passkeys?");
    let [alert]: [_; 1] = notifications(&mut h).try_into().unwrap();
    assert_eq!(alert.agent.as_deref(), Some("t-web"));
    let asked = h.providers.digests();
    assert!(
      asked.iter().any(|input| input.contains("Running the API tests.")),
      "the other agent is still read: {asked:?}"
    );
    for screen in ["Screen of t-web.", "Keep passwords"] {
      assert!(!asked.iter().any(|input| input.contains(screen)), "{asked:?}");
    }
  }
}

// MARK: The panel follows the voice

/// Every `Spoken` count seen within `within`.
async fn spoken(h: &mut Harness, within: Duration) -> Vec<usize> {
  let deadline = Instant::now() + within;
  let mut counts = Vec::new();
  while let Ok(Ok(event)) = tokio::time::timeout_at(deadline, h.events.recv()).await {
    if let SessionEvent::Spoken { chars, .. } = event {
      counts.push(chars);
    }
  }
  counts
}

const ANSWER: &str = "Three agents finished their work today and one of them is still running the full test suite now.";

#[tokio::test(start_paused = true)]
async fn the_heard_text_follows_the_audio_the_output_took() {
  let (device, mic) = audio();
  device.hear(0);
  let mut h = harness(Options {
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  let provider = h.talk().await;
  // A response that only called a tool ends first.
  provider.emit(ProviderEvent::TurnDone);
  provider.emit(ProviderEvent::AssistantDelta(ANSWER.to_owned()));
  let first = h
    .until(Duration::from_secs(1), |event| {
      matches!(event, SessionEvent::Spoken { .. } | SessionEvent::Transcript(_))
    })
    .await;
  assert!(
    matches!(first, SessionEvent::Spoken { chars: 0, .. }),
    "nothing heard is reported before the text: {first:?}"
  );
  provider.emit(ProviderEvent::Audio(vec![0; 2 * 24_000]));
  provider.emit(ProviderEvent::AssistantDelta(String::new()));
  provider.emit(ProviderEvent::Audio(vec![0; 2 * 24_000]));
  provider.emit(ProviderEvent::TurnDone);
  device.hear(2 * 24_000);
  let half = *spoken(&mut h, Duration::from_millis(300)).await.last().unwrap();
  let chars = ANSWER.chars().count();
  assert!(
    half >= chars / 2 && half < chars * 2 / 3,
    "half the audio heard: {half} of {chars}"
  );
  device.hear(4 * 24_000);
  assert_eq!(
    spoken(&mut h, Duration::from_millis(300)).await.last(),
    Some(&chars),
    "settled on the whole line"
  );
}

#[tokio::test(start_paused = true)]
async fn barge_in_freezes_the_text_where_the_audio_stopped() {
  let (device, mic) = audio();
  device.hear(0);
  let mut h = harness(Options {
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  let provider = h.talk().await;
  provider.emit(ProviderEvent::AssistantDelta(ANSWER.to_owned()));
  provider.emit(ProviderEvent::Audio(vec![0; 4 * 24_000]));
  provider.emit(ProviderEvent::TurnDone);
  device.hear(24_000);
  let quarter = *spoken(&mut h, Duration::from_millis(300)).await.last().unwrap();
  provider.emit(ProviderEvent::UserSpeechStarted);
  let after = spoken(&mut h, Duration::from_secs(2)).await;
  assert!(
    after.iter().all(|chars| *chars == quarter),
    "frozen at {quarter}: {after:?}"
  );
  assert!(quarter < ANSWER.chars().count() / 2);
}

#[tokio::test(start_paused = true)]
async fn the_record_marks_only_unheard_words_during_streaming_and_after_turn_done() {
  for (done, typed, heard) in [
    (false, false, 24_000),
    (true, false, 24_000),
    (false, true, 24_000),
    (true, false, 96_000),
  ] {
    let (device, mic) = audio();
    device.hear(0);
    let mut h = harness(Options {
      audio: Some((device.clone(), mic)),
      ..Options::default()
    });
    let provider = h.talk().await;
    provider.emit(ProviderEvent::AssistantDelta(ANSWER.to_owned()));
    provider.emit(ProviderEvent::Audio(vec![0; 96_000]));
    if done {
      provider.emit(ProviderEvent::TurnDone);
    }
    settle().await;
    device.hear(heard);
    let chars = *spoken(&mut h, Duration::from_millis(300)).await.last().unwrap();
    if typed {
      h.session.send_text("Check billing.".to_owned()).await;
    } else {
      provider.emit(ProviderEvent::UserSpeechStarted);
    }
    settle().await;
    // By the second flush the device has advanced past the dropped audio.
    device.hear(96_000);
    if !done {
      provider.emit(ProviderEvent::TurnDone);
    }
    provider.emit(ProviderEvent::Closed(None));
    reconnected(&mut h).await;
    let record = latest_record(&provider);
    let words = said(&record);
    let (role, answer) = words[0];
    assert_eq!(role, Role::Assistant);
    assert!(record.text.starts_with(&format!("Assistant: {answer}")));
    assert_eq!(h.session.chat_state().borrow().lines[0].text, ANSWER);
    if typed {
      assert_eq!(words[1], (Role::User, "Check billing."));
    }
    if heard == 96_000 {
      assert_eq!(answer, ANSWER);
    } else {
      assert!(chars > 0 && chars < ANSWER.len());
      let (start, rest) = ANSWER.split_at(chars);
      assert!(
        answer.starts_with(start.trim_end()) && answer.contains(rest.trim_start()),
        "{answer}"
      );
      assert_ne!(answer, ANSWER);
    }
    h.session.shutdown().await;
  }
}

// MARK: Settings changed mid-conversation

#[tokio::test(start_paused = true)]
async fn a_voice_change_waits_for_the_answer_to_end_and_reopens() {
  let mut config = base_config();
  let mut h = harness(Options {
    config: config.clone(),
    ..Options::default()
  });
  let provider = h.talk().await;
  provider.emit(ProviderEvent::UserTranscript("How are my agents?".to_owned()));
  provider.emit(ProviderEvent::AssistantDelta("Three agents finished".to_owned()));
  settle().await;
  config.providers.get_mut("xai").unwrap().voice = "ara".to_owned();
  h.session.reload(config).await;
  tokio::time::sleep(Duration::from_secs(20)).await;
  assert_eq!(h.providers.opened().len(), 1, "never reopened mid-answer");
  provider.emit(ProviderEvent::TurnDone);
  h.until(Duration::from_secs(10), |event| {
    *event == SessionEvent::Phase(Phase::Connecting)
  })
  .await;
  h.phase(Phase::Listening).await;
  let reopened = h.providers.last();
  assert_eq!(reopened.setup.voice, "ara");
  assert!(!reopened.setup.instructions.contains("Three agents finished"));
  assert!(matches!(reopened.sent().first(), Some(Sent::History(_, 0))));
  assert_eq!(
    latest_record(&reopened).text,
    "User: How are my agents?\nAssistant: Three agents finished"
  );
}

#[tokio::test(start_paused = true)]
async fn a_brief_keeps_its_settings_until_it_has_played() {
  let mut config = base_config();
  let mut h = harness(Options {
    config: config.clone(),
    ..Options::default()
  });
  h.session.brief().await;
  h.phase(Phase::Listening).await;
  config.providers.get_mut("xai").unwrap().voice = "ara".to_owned();
  h.session.reload(config).await;
  tokio::time::sleep(Duration::from_secs(20)).await;
  assert_eq!(h.providers.opened().len(), 1, "the brief is never restarted");
  let brief = h.providers.last();
  brief.emit(ProviderEvent::AssistantDelta("All quiet.".to_owned()));
  brief.emit(ProviderEvent::TurnDone);
  h.until(Duration::from_secs(10), |event| {
    *event == SessionEvent::Notice("Settings changed. Reconnecting…".to_owned())
  })
  .await;
  h.phase(Phase::Listening).await;
  assert_eq!(h.providers.opened().len(), 2);
  assert_eq!(
    h.providers.last().setup.voice,
    "ara",
    "once it has played, it reopens with the new settings"
  );
}

/// An agent of project `project`, as the agent tools report one.
fn mention(project: &str) -> Mention {
  Mention {
    address: format!("t-{project}"),
    project: project.to_owned(),
    title: format!("work on {project}"),
    state: "done".to_owned(),
    label: format!("the omp agent in {project}"),
    active_ms: None,
  }
}

// MARK: The Herdr window

/// A fake `herdr-app` is a shell script.
#[cfg(unix)]
mod herdr_window {
  use noberro_session::config::HerdrAppSettings;

  use super::*;

  /// A stand-in for `herdr-app` that records its calls and keeps a list of overlays, so no test touches a real window.
  /// Files in its folder switch failures on: `closed` (no window, as the real command reports it), `slow` (answers after
  /// 2 s), `refuse` (commands answer an error). `front` holds the handle `status` names as in front; `agent.focus`
  /// writes it.
  struct FakeWindow {
    dir: tempfile::TempDir,
  }

  impl FakeWindow {
    fn new() -> Self {
      let dir = tempfile::tempdir().unwrap();
      std::fs::create_dir_all(dir.path().join("home")).unwrap();
      let script = r#"#!/bin/sh
  D="__DIR__"
  echo "$*" >> "$D/calls"
  [ -f "$D/slow" ] && sleep 2
  if [ -f "$D/closed" ]; then
    echo "herdr-app: no Herdr window at $D/home/herdr-app.sock: No such file or directory (os error 2)" >&2
    exit 2
  fi
  touch "$D/overlays"
  case "$1" in
    status)
      printf '{"layout":"main",'
      [ -s "$D/front" ] && printf '"agent":"%s",' "$(cat "$D/front")"
      printf '"overlays":['
      sep=""
      while read -r id kind term; do
        printf '%s{"id":"%s","mod":"%s","props":{"terminal":"%s"}}' "$sep" "$id" "$kind" "$term"
        sep=","
      done < "$D/overlays"
      printf '],"errors":[]}\n' ;;
    do)
      if [ -f "$D/refuse" ]; then echo '{ "error": "no such terminal" }'; exit 1; fi
      n=$(( $(cat "$D/count" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$D/count"
      case "$2" in
        terminal.peek)
          t=$(printf '%s' "$3" | sed 's/.*"terminal":"\([^"]*\)".*/\1/')
          echo "o$n peek $t" >> "$D/overlays"; echo '{}' ;;
        mod.open) echo "o$n noberro-brief -" >> "$D/overlays"; echo '{}' ;;
        agent.focus)
          printf '%s' "$3" | sed 's/.*"terminal":"\([^"]*\)".*/\1/' > "$D/front"; echo '{}' ;;
        overlay.close)
          id=$(printf '%s' "$3" | sed 's/.*"id":"\([^"]*\)".*/\1/')
          grep -v "^$id " "$D/overlays" > "$D/o.tmp"; mv "$D/o.tmp" "$D/overlays"; echo '{}' ;;
        *) echo '{}' ;;
      esac ;;
    *) exit 64 ;;
  esac
  "#
      .replace("__DIR__", &dir.path().display().to_string());
      let program = dir.path().join("herdr-app");
      std::fs::write(&program, script).unwrap();
      let mut permissions = std::fs::metadata(&program).unwrap().permissions();
      std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
      std::fs::set_permissions(&program, permissions).unwrap();
      Self { dir }
    }

    fn settings(&self, auto_focus: bool) -> HerdrAppSettings {
      HerdrAppSettings {
        enabled: true,
        auto_focus,
        program: self.dir.path().join("herdr-app").display().to_string(),
        home: Some(self.dir.path().join("home")),
      }
    }

    fn set(&self, flag: &str) {
      std::fs::write(self.dir.path().join(flag), "").unwrap();
    }

    /// Puts the terminal `handle` in front, as the person does.
    fn front(&self, handle: &str) {
      std::fs::write(self.dir.path().join("front"), handle).unwrap();
    }

    fn statuses(&self) -> usize {
      self.calls().iter().filter(|call| *call == "status").count()
    }

    /// Waits (real time) until the window was asked for its status more than `before` times, then for what follows
    /// the read (resolving the agent) to end.
    async fn wait_status(&self, before: usize) {
      eventually("a status read", || self.statuses() > before).await;
      tokio::time::sleep(Duration::from_millis(300)).await;
    }

    fn calls(&self) -> Vec<String> {
      std::fs::read_to_string(self.dir.path().join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
    }

    /// The app commands run (`do …`), without the status checks.
    fn commands(&self) -> Vec<String> {
      self
        .calls()
        .into_iter()
        .filter_map(|call| call.strip_prefix("do ").map(str::to_owned))
        .collect()
    }

    fn overlays(&self) -> String {
      std::fs::read_to_string(self.dir.path().join("overlays")).unwrap_or_default()
    }

    /// Waits (real time) until no overlay is open: the last close may still be running.
    async fn wait_empty(&self) {
      let deadline = std::time::Instant::now() + Duration::from_secs(3);
      while !self.overlays().is_empty() {
        assert!(std::time::Instant::now() < deadline, "left behind: {}", self.overlays());
        tokio::time::sleep(Duration::from_millis(20)).await;
      }
    }

    fn add_overlay(&self, line: &str) {
      std::fs::write(self.dir.path().join("overlays"), format!("{line}\n")).unwrap();
    }

    fn brief_state(&self) -> Value {
      let path = self.dir.path().join("home/mods/noberro-brief/.state.json");
      serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_else(|_| "null".to_owned())).unwrap()
    }

    /// Waits (real time) until the app commands satisfy `done`.
    async fn wait_for(&self, done: impl Fn(&[String]) -> bool) -> Vec<String> {
      let deadline = std::time::Instant::now() + Duration::from_secs(5);
      loop {
        let commands = self.commands();
        if done(&commands) {
          return commands;
        }
        assert!(
          std::time::Instant::now() < deadline,
          "the window never got there: {commands:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
      }
    }
  }

  /// A harness whose session shows things in `window`, with audio that reports playback positions.
  fn window_harness(window: &FakeWindow, auto_focus: bool) -> (Harness, Arc<FakeAudio>) {
    let (device, mic) = audio();
    device.hear(0);
    let mut config = speech_config();
    config.herdr_app = window.settings(auto_focus);
    let h = harness(Options {
      config,
      audio: Some((device.clone(), mic)),
      tools: vec![
        FakeTool {
          name: "read_agent",
          delay: Duration::ZERO,
          output: "Its screen.",
        },
        FakeTool {
          name: "show_agent",
          delay: Duration::ZERO,
          output: "Showing it.",
        },
        FakeTool {
          name: "start_agent",
          delay: Duration::ZERO,
          output: "Started it.",
        },
        FakeTool {
          name: "send_message",
          delay: Duration::ZERO,
          output: "Sent.",
        },
        FakeTool {
          name: "correct_message",
          delay: Duration::ZERO,
          output: "Corrected.",
        },
      ],
      ..Options::default()
    });
    (h, device)
  }

  async fn call(h: &mut Harness, provider: &FakeProvider, name: &str, arguments: Value) {
    provider.emit(ProviderEvent::FunctionCall {
      call_id: format!("call-{name}"),
      name: name.to_owned(),
      arguments: arguments.to_string(),
    });
    h.until(Duration::from_secs(5), |event| {
      matches!(
        event,
        SessionEvent::Tool {
          state: ToolState::Finished { .. },
          ..
        }
      )
    })
    .await;
  }

  /// The assistant answers `text` with `seconds` of audio.
  fn answer(provider: &FakeProvider, text: &str, seconds: u64) {
    provider.emit(ProviderEvent::AssistantDelta(text.to_owned()));
    provider.emit(ProviderEvent::Audio(vec![
      0;
      usize::try_from(seconds * 24_000).unwrap()
    ]));
    provider.emit(ProviderEvent::TurnDone);
  }

  const PEEK: &str = r#"terminal.peek {"terminal":"t-xvan"}"#;
  const CLOSE_PEEK: &str = r#"overlay.close {"id":"o1"}"#;

  #[tokio::test]
  async fn an_answer_about_one_agent_peeks_while_it_plays_and_closes_the_peek_when_its_audio_ends() {
    let window = FakeWindow::new();
    let (mut h, device) = window_harness(&window, false);
    let provider = h.talk().await;
    call(
      &mut h,
      &provider,
      "read_agent",
      json!({"agent": "xvan", "about": ["xvan"]}),
    )
    .await;
    answer(&provider, "The xvan agent finished its tests.", 2);
    window.wait_for(|commands| commands.len() == 1).await;
    assert_eq!(window.commands(), [PEEK], "peeks once while the answer plays");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(window.commands(), [PEEK], "still playing: the peek stays");
    device.hear(2 * 24_000);
    window.wait_for(|commands| commands.len() == 2).await;
    assert_eq!(window.commands(), [PEEK, CLOSE_PEEK]);
    window.wait_empty().await;
    let calls = window.calls();
    assert!(
      calls.first().is_some_and(|call| call == "status"),
      "the window is checked first: {calls:?}"
    );
  }

  #[tokio::test]
  async fn barge_in_and_the_end_of_the_session_close_the_peek() {
    let window = FakeWindow::new();
    let (mut h, _device) = window_harness(&window, false);
    let provider = h.talk().await;
    call(&mut h, &provider, "read_agent", json!({"about": ["xvan"]})).await;
    answer(&provider, "The xvan agent is still running.", 5);
    window.wait_for(|commands| commands.len() == 1).await;
    provider.emit(ProviderEvent::UserSpeechStarted);
    window.wait_for(|commands| commands.len() == 2).await;
    assert_eq!(window.commands(), [PEEK, CLOSE_PEEK], "the person moved on");

    call(&mut h, &provider, "read_agent", json!({"about": ["xvan"]})).await;
    answer(&provider, "It is still running.", 5);
    window.wait_for(|commands| commands.len() == 3).await;
    h.session.stop().await;
    let commands = window.wait_for(|commands| commands.len() == 4).await;
    assert_eq!(
      commands.get(3).map(String::as_str),
      Some(r#"overlay.close {"id":"o3"}"#)
    );
    window.wait_empty().await;
  }

  #[tokio::test]
  async fn an_overlay_the_person_opened_is_never_covered_or_closed() {
    let window = FakeWindow::new();
    window.add_overlay("p1 picker -");
    let (mut h, device) = window_harness(&window, false);
    let provider = h.talk().await;
    call(&mut h, &provider, "read_agent", json!({"about": ["xvan"]})).await;
    answer(&provider, "The xvan agent finished.", 1);
    device.hear(24_000);
    tokio::time::sleep(Duration::from_millis(600)).await;
    h.session.stop().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(window.commands(), Vec::<String>::new());
    assert_eq!(window.overlays(), "p1 picker -\n");
  }

  #[tokio::test]
  async fn an_agent_show_agent_put_in_front_is_not_peeked_at() {
    let window = FakeWindow::new();
    let (mut h, _device) = window_harness(&window, false);
    let provider = h.talk().await;
    call(
      &mut h,
      &provider,
      "show_agent",
      json!({"agent": "xvan", "about": ["xvan"]}),
    )
    .await;
    answer(&provider, "Done.", 1);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
      window.commands(),
      Vec::<String>::new(),
      "the tool showed the agent itself, and showing is not an answer about it: no peek"
    );
  }

  const BRIEF: &str = "You have three agents. In homeserver the automation finished. In xvan the tests passed. And tmp \
                       is still working.";

  #[tokio::test]
  async fn a_brief_lists_its_agents_and_marks_the_one_the_voice_reached() {
    let window = FakeWindow::new();
    let (mut h, device) = window_harness(&window, false);
    let provider = h.talk().await;
    call(
      &mut h,
      &provider,
      "check_agents",
      json!({"about": ["homeserver", "xvan", "tmp"]}),
    )
    .await;
    answer(&provider, BRIEF, 10);
    window.wait_for(|commands| commands.len() == 1).await;
    assert_eq!(window.commands(), [r#"mod.open {"name":"noberro-brief"}"#]);
    let state = window.brief_state();
    assert_eq!(state["active"], true);
    assert_eq!(state["agents"][1]["project"], "xvan");
    assert_eq!(state["agents"][1]["title"], "work on xvan");
    assert_eq!(state["current"], Value::Null, "nothing heard yet");
    let chars = BRIEF.chars().count();
    let at = |word: &str| u64::try_from(BRIEF.find(word).unwrap() + word.len()).unwrap();
    let samples = |offset: u64| offset * 10 * 24_000 / u64::try_from(chars).unwrap();
    let mut marks = Vec::new();
    for (word, index) in [("homeserver", 0), ("xvan", 1), ("tmp", 2)] {
      device.hear(samples(at(word)));
      let deadline = std::time::Instant::now() + Duration::from_secs(3);
      while window.brief_state()["current"] != index && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
      }
      marks.push(window.brief_state()["current"].clone());
    }
    assert_eq!(marks, [json!(0), json!(1), json!(2)], "the mark follows the voice");
    device.hear(10 * 24_000);
    window.wait_for(|commands| commands.len() == 2).await;
    assert_eq!(window.commands()[1], r#"overlay.close {"id":"o1"}"#);
    assert_eq!(
      window.brief_state()["active"],
      false,
      "the overlay closes itself as well"
    );
  }

  #[tokio::test]
  async fn auto_focus_focuses_each_agent_as_the_voice_reaches_it_instead_of_peeking_or_listing() {
    let window = FakeWindow::new();
    let (mut h, device) = window_harness(&window, true);
    let provider = h.talk().await;
    call(&mut h, &provider, "read_agent", json!({"about": ["xvan"]})).await;
    answer(&provider, "The xvan agent finished.", 1);
    window.wait_for(|commands| !commands.is_empty()).await;
    assert_eq!(window.commands(), [r#"agent.focus {"terminal":"t-xvan"}"#]);
    device.hear(24_000);
    tokio::time::sleep(Duration::from_millis(300)).await;

    provider.emit(ProviderEvent::UserSpeechStarted);
    call(
      &mut h,
      &provider,
      "check_agents",
      json!({"about": ["homeserver", "xvan", "tmp"]}),
    )
    .await;
    answer(&provider, BRIEF, 10);
    let chars = u64::try_from(BRIEF.chars().count()).unwrap();
    for step in 1..=10 {
      device.hear(24_000 + step * 24_000);
      tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let commands = window.wait_for(|commands| commands.len() == 4).await;
    assert_eq!(
      commands[1..],
      [
        r#"agent.focus {"terminal":"t-homeserver"}"#,
        r#"agent.focus {"terminal":"t-xvan"}"#,
        r#"agent.focus {"terminal":"t-tmp"}"#,
      ],
      "{chars} characters"
    );
    assert!(
      window
        .calls()
        .iter()
        .all(|call| !call.contains("peek") && !call.contains("mod.open"))
    );
  }

  #[tokio::test]
  async fn a_watch_announcement_about_one_agent_peeks_at_it() {
    let window = FakeWindow::new();
    let (mut h, device) = window_harness(&window, false);
    h.session.set_watch(true).await;
    h.phase(Phase::Watching).await;
    h.updates
      .send(vec!["xvan: the agent finished the parser.".to_owned()])
      .unwrap();
    h.phase(Phase::Listening).await;
    let provider = h.providers.last();
    answer(&provider, "The xvan agent finished the parser.", 1);
    window.wait_for(|commands| !commands.is_empty()).await;
    assert_eq!(window.commands(), [PEEK]);
    device.hear(24_000);
    window.wait_for(|commands| commands.len() == 2).await;
    assert_eq!(window.commands(), [PEEK, CLOSE_PEEK]);
    window.wait_empty().await;
  }

  /// The answer still plays and the tool result reaches the model unchanged.
  async fn answers_without_the_window(window: &FakeWindow) {
    let (mut h, device) = window_harness(window, false);
    let provider = h.talk().await;
    let started = std::time::Instant::now();
    call(&mut h, &provider, "read_agent", json!({"about": ["xvan"]})).await;
    answer(&provider, "The xvan agent finished.", 1);
    h.until(Duration::from_secs(2), |event| {
      matches!(event, SessionEvent::Spoken { .. })
    })
    .await;
    assert!(
      started.elapsed() < Duration::from_secs(1),
      "the turn never waits on the window"
    );
    device.hear(24_000);
    tokio::time::sleep(Duration::from_millis(800)).await;
    h.session.stop().await;
    assert!(provider.sent().contains(&Sent::Output {
      call_id: "call-read_agent".to_owned(),
      output: r#"Its screen. {"about":["xvan"]}"#.to_owned(),
    }));
    let notices = std::iter::from_fn(|| h.events.try_recv().ok())
      .filter(|event| matches!(event, SessionEvent::Notice(_)))
      .count();
    assert_eq!(notices, 0, "nothing shown");
  }

  #[tokio::test]
  async fn a_closed_window_is_a_silent_no_op() {
    let window = FakeWindow::new();
    window.set("closed");
    answers_without_the_window(&window).await;
    assert!(!window.calls().is_empty(), "it looked for the window");
    assert_eq!(window.commands(), Vec::<String>::new(), "and did nothing else");
  }

  #[tokio::test]
  async fn a_slow_window_is_given_up_on_without_delaying_the_turn() {
    let window = FakeWindow::new();
    window.set("slow");
    answers_without_the_window(&window).await;
    assert_eq!(window.commands(), Vec::<String>::new());
  }

  #[tokio::test]
  async fn a_refused_command_is_a_silent_no_op_and_nothing_is_closed_after_it() {
    let window = FakeWindow::new();
    window.set("refuse");
    answers_without_the_window(&window).await;
    assert_eq!(window.commands(), [PEEK], "tried once, then left alone");
  }

  #[tokio::test]
  async fn a_missing_herdr_app_is_a_silent_no_op() {
    let window = FakeWindow::new();
    let (mut h, device) = {
      let (device, mic) = audio();
      device.hear(0);
      let mut config = base_config();
      config.herdr_app = HerdrAppSettings {
        program: window.dir.path().join("no-such-herdr-app").display().to_string(),
        ..window.settings(false)
      };
      let h = harness(Options {
        config,
        audio: Some((device.clone(), mic)),
        tools: vec![FakeTool {
          name: "read_agent",
          delay: Duration::ZERO,
          output: "Its screen.",
        }],
        ..Options::default()
      });
      (h, device)
    };
    let provider = h.talk().await;
    call(&mut h, &provider, "read_agent", json!({"about": ["xvan"]})).await;
    answer(&provider, "The xvan agent finished.", 1);
    h.until(Duration::from_secs(2), |event| {
      matches!(event, SessionEvent::Spoken { .. })
    })
    .await;
    device.hear(24_000);
    h.until(
      Duration::from_secs(3),
      |event| matches!(event, SessionEvent::Spoken { chars, .. } if *chars > 0),
    )
    .await;
    assert_eq!(window.calls(), Vec::<String>::new());
  }

  /// Waits (real time) until `done`.
  async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !done() {
      assert!(std::time::Instant::now() < deadline, "{what} never happened");
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
  }

  /// The person starts speaking; waits for the check of the agent in front it starts.
  async fn speak(window: &FakeWindow, provider: &FakeProvider) {
    let before = window.statuses();
    provider.emit(ProviderEvent::UserSpeechStarted);
    window.wait_status(before).await;
  }

  /// A session opened with the agent of `web` in front, once its read of the agent in front is over.
  async fn opened_with_web_in_front(
    window: &FakeWindow,
    auto_focus: bool,
  ) -> (Harness, Arc<FakeAudio>, Arc<FakeProvider>) {
    window.front("t-web");
    let (mut h, device) = window_harness(window, auto_focus);
    let provider = h.talk().await;
    window.wait_status(0).await;
    (h, device, provider)
  }

  #[tokio::test]
  async fn putting_another_agent_in_front_tells_the_model_once_without_an_answer() {
    let window = FakeWindow::new();
    let (_h, _device, provider) = opened_with_web_in_front(&window, false).await;
    window.front("t-api");
    speak(&window, &provider).await;
    eventually("a note", || !contexts(&provider).is_empty()).await;
    let told = contexts(&provider);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("the omp agent in api"), "{told:?}");
    assert_eq!(follow_ups(&provider), Vec::<String>::new(), "nothing to answer");

    speak(&window, &provider).await;
    assert_eq!(contexts(&provider).len(), 1, "the same agent in front is told once");
  }

  #[tokio::test]
  async fn the_agent_in_front_as_the_session_opened_draws_no_note() {
    let window = FakeWindow::new();
    let (_h, _device, provider) = opened_with_web_in_front(&window, false).await;
    speak(&window, &provider).await;
    assert_eq!(contexts(&provider), Vec::<String>::new(), "the prompt already names it");
  }

  #[tokio::test]
  async fn a_typed_turn_after_a_change_reaches_the_provider_after_the_note() {
    let window = FakeWindow::new();
    let (h, _device, provider) = opened_with_web_in_front(&window, false).await;
    window.front("t-api");
    h.session.send_text("What is it doing?".to_owned()).await;
    eventually("the typed text", || !texts(&provider).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let sent = provider.sent();
    let note = sent.iter().position(|sent| matches!(sent, Sent::Context(_)));
    let text = sent.iter().position(|sent| matches!(sent, Sent::Text(_)));
    assert!(note.is_some() && note < text, "the note goes first: {sent:?}");
    assert_eq!(texts(&provider), ["What is it doing?"], "sent once");
  }

  #[tokio::test]
  async fn with_the_window_closed_typed_text_still_arrives_without_a_note() {
    let window = FakeWindow::new();
    window.set("closed");
    let (mut h, _device) = window_harness(&window, false);
    let provider = h.talk().await;
    h.session.send_text("Anything new?".to_owned()).await;
    eventually("the typed text", || !texts(&provider).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(texts(&provider), ["Anything new?"]);
    assert_eq!(contexts(&provider), Vec::<String>::new());
  }

  #[tokio::test]
  async fn a_terminal_in_front_that_is_no_agent_draws_no_note_and_the_text_arrives() {
    let window = FakeWindow::new();
    let (h, _device, provider) = opened_with_web_in_front(&window, false).await;
    window.front("t-scratch");
    h.session.send_text("Anything new?".to_owned()).await;
    eventually("the typed text", || !texts(&provider).is_empty()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(texts(&provider), ["Anything new?"]);
    assert_eq!(contexts(&provider), Vec::<String>::new());
  }

  #[tokio::test]
  async fn an_agent_show_agent_put_in_front_draws_no_note() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
    call(
      &mut h,
      &provider,
      "show_agent",
      json!({"agent": "api", "about": ["api"]}),
    )
    .await;
    window.front("t-api");
    speak(&window, &provider).await;
    assert_eq!(contexts(&provider), Vec::<String>::new(), "the model asked for it");
  }

  #[tokio::test]
  async fn a_typed_message_claims_a_move_only_after_the_person_moved() {
    let window = FakeWindow::new();
    window.front("t-web");
    let (mut h, _device) = window_harness(&window, false);
    h.session.chat("Tell api to go ahead.".to_owned()).await.unwrap();
    let first = h.providers.chat();
    eventually("the typed text", || !texts(&first).is_empty()).await;
    assert_eq!(contexts(&first), Vec::<String>::new(), "nobody moved");
    call(
      &mut h,
      &first,
      "send_message",
      json!({"agent": "api", "text": "Go ahead."}),
    )
    .await;
    assert!(output(&first, "call-send_message").starts_with("Sent."));
    assistant_says(&first, "Sent to api.");
    let mut view = h.session.chat_state();
    view.wait_for(|state| !state.busy).await.unwrap();

    h.session.chat("And now?".to_owned()).await.unwrap();
    let second = h.providers.chat();
    eventually("the typed text", || !texts(&second).is_empty()).await;
    assert_eq!(contexts(&second), Vec::<String>::new(), "still the same agent in front");
    assistant_says(&second, "It works.");
    view.wait_for(|state| !state.busy).await.unwrap();

    window.front("t-api");
    h.session.chat("Run the tests.".to_owned()).await.unwrap();
    let third = h.providers.chat();
    eventually("the typed text", || !texts(&third).is_empty()).await;
    let told = contexts(&third);
    assert!(
      told.len() == 1 && told[0].contains("the omp agent in api"),
      "moved since the last message: {told:?}"
    );
  }

  #[tokio::test]
  async fn a_new_connection_withdraws_the_note_of_an_earlier_turn_only() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
    window.front("t-api");
    speak(&window, &provider).await;
    eventually("a note", || !contexts(&provider).is_empty()).await;
    provider.emit(ProviderEvent::Closed(None));
    reconnected(&mut h).await;
    eventually("the prompt again", || provider.sent().contains(&Sent::Tools)).await;
    assert!(
      !provider.sent().contains(&Sent::ContextCleared),
      "the person moved in this very turn"
    );

    speak(&window, &provider).await;
    provider.emit(ProviderEvent::Closed(None));
    reconnected(&mut h).await;
    eventually("the note withdrawn", || provider.sent().contains(&Sent::ContextCleared)).await;
    let sent = provider.sent();
    let cleared = sent.iter().position(|sent| *sent == Sent::ContextCleared);
    let prompt = sent.iter().rposition(|sent| *sent == Sent::Tools);
    assert!(cleared < prompt, "the prompt that names the agent follows: {sent:?}");
  }

  #[tokio::test]
  async fn an_agent_start_agent_put_in_front_draws_no_note() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
    let before = window.statuses();
    // The started agent takes the front of the window, and the tool's result names no agent.
    window.front("t-api");
    call(&mut h, &provider, "start_agent", json!({"task": "Run the tests."})).await;
    window.wait_status(before).await;
    speak(&window, &provider).await;
    assert_eq!(contexts(&provider), Vec::<String>::new(), "the model started it");
  }

  #[tokio::test]
  async fn auto_focus_focusing_the_agent_of_an_answer_draws_no_note() {
    let window = FakeWindow::new();
    let (mut h, device, provider) = opened_with_web_in_front(&window, true).await;
    call(&mut h, &provider, "read_agent", json!({"about": ["api"]})).await;
    answer(&provider, "The api agent finished.", 1);
    window
      .wait_for(|commands| {
        commands
          .iter()
          .any(|command| command == r#"agent.focus {"terminal":"t-api"}"#)
      })
      .await;
    device.hear(24_000);
    tokio::time::sleep(Duration::from_millis(300)).await;
    speak(&window, &provider).await;
    assert_eq!(contexts(&provider), Vec::<String>::new(), "Noberro put it in front");
  }

  #[tokio::test]
  async fn a_focus_the_window_refused_is_no_move_and_the_persons_move_there_draws_the_note() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, true).await;
    call(&mut h, &provider, "read_agent", json!({"about": ["api"]})).await;
    window.set("refuse");
    answer(&provider, "The api agent finished.", 1);
    eventually("a focus attempt", || {
      window
        .calls()
        .iter()
        .any(|call| call == r#"do agent.focus {"terminal":"t-api"}"#)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    window.front("t-api");
    speak(&window, &provider).await;
    eventually("a note", || !contexts(&provider).is_empty()).await;
    assert!(contexts(&provider)[0].contains("the omp agent in api"));
  }

  /// The model calls `name` with `arguments` as call `id`; waits for the call to finish and returns its output.
  async fn call_as(h: &mut Harness, provider: &FakeProvider, id: &str, name: &str, arguments: Value) -> String {
    provider.emit(ProviderEvent::FunctionCall {
      call_id: id.to_owned(),
      name: name.to_owned(),
      arguments: arguments.to_string(),
    });
    let wanted = id.to_owned();
    h.until(Duration::from_secs(5), move |event| {
      matches!(
        event,
        SessionEvent::Tool {
          state: ToolState::Finished { id, .. },
          ..
        } if *id == wanted
      )
    })
    .await;
    output(provider, id)
  }

  /// A session opened with web in front, where the person then put api in front and started a turn.
  async fn api_put_in_front(window: &FakeWindow) -> (Harness, Arc<FakeProvider>) {
    let (h, _device, provider) = opened_with_web_in_front(window, false).await;
    window.front("t-api");
    speak(window, &provider).await;
    eventually("a note", || !contexts(&provider).is_empty()).await;
    (h, provider)
  }

  fn ran(output: &str) -> bool {
    ["Sent.", "Corrected.", "Its screen."]
      .iter()
      .any(|done| output.starts_with(done))
  }

  /// The model makes a change; returns whether it ran. One that did not run must say so.
  async fn attempt(h: &mut Harness, provider: &FakeProvider, id: &str, name: &str, arguments: Value) -> bool {
    let output = call_as(h, provider, id, name, arguments).await;
    let ran = ran(&output);
    assert!(ran || output.starts_with("Not run"), "{id}: {output}");
    ran
  }

  async fn send(h: &mut Harness, provider: &FakeProvider, id: &str, agent: &str) -> bool {
    let arguments = json!({"agent": agent, "text": "Run the tests.", "about": [agent]});
    attempt(h, provider, id, "send_message", arguments).await
  }

  /// Replaces the message sent to `agent` with `text`, or only takes it back.
  async fn correct(h: &mut Harness, provider: &FakeProvider, id: &str, agent: &str, text: Option<&str>) -> bool {
    let mut arguments = json!({"agent": agent, "about": [agent]});
    if let Some(text) = text {
      arguments["text"] = json!(text);
    }
    attempt(h, provider, id, "correct_message", arguments).await
  }

  #[tokio::test]
  async fn a_correction_during_agent_lookup_prevents_the_original_send() {
    let window = FakeWindow::new();
    let (mut h, provider) = api_put_in_front(&window).await;
    provider.emit(ProviderEvent::UserSpeechStopped);
    provider.emit(ProviderEvent::UserTranscript("Tell api to apply it.".to_owned()));
    provider.emit(ProviderEvent::Working(true));
    // Queue both events before yielding: the correction reaches the actor before the lookup task runs.
    super::call(
      &provider,
      "old",
      "send_message",
      &json!({"agent":"api","text":"Apply it."}),
    );
    provider.emit(ProviderEvent::UserTranscript("No, just review it.".to_owned()));
    h.until(
      Duration::from_secs(5),
      |event| matches!(event, SessionEvent::Tool { state: ToolState::Finished { id, .. }, .. } if id == "old"),
    )
    .await;
    let result = output(&provider, "old");
    assert!(
      result.starts_with("Not run") && result.contains("just review it"),
      "{result}"
    );
    provider.emit(ProviderEvent::BackendResponseStarted);
    let revised = call_as(
      &mut h,
      &provider,
      "new",
      "send_message",
      json!({"agent":"api","text":"Review it."}),
    )
    .await;
    assert!(ran(&revised) && revised.contains("Review it."), "{revised}");
    h.session.shutdown().await;
  }

  #[tokio::test]
  async fn retrying_a_call_does_not_resolve_a_recipient_conflict_but_an_explicit_name_does() {
    let window = FakeWindow::new();
    let (mut h, provider) = api_put_in_front(&window).await;
    let declined = call_as(
      &mut h,
      &provider,
      "s1",
      "send_message",
      json!({"agent": "web", "text": "Summarize."}),
    )
    .await;
    assert!(!ran(&declined), "{declined}");
    assert!(declined.starts_with("Not run"), "{declined}");
    assert!(
      declined.contains("the omp agent in api") && declined.contains("the omp agent in web"),
      "{declined}"
    );
    let again = call_as(
      &mut h,
      &provider,
      "s2",
      "send_message",
      json!({"agent": "web", "text": "Summarize."}),
    )
    .await;
    assert!(!ran(&again), "a blind retry is not confirmation: {again}");
    provider.emit(ProviderEvent::UserTranscript("Ask web to summarize.".to_owned()));
    let named = call_as(
      &mut h,
      &provider,
      "s3",
      "send_message",
      json!({"agent":"web", "text":"Summarize."}),
    )
    .await;
    assert!(ran(&named), "{named}");
  }

  #[tokio::test]
  async fn a_call_for_the_agent_in_front_runs_at_once_and_does_not_spend_the_decline() {
    let window = FakeWindow::new();
    let (mut h, provider) = api_put_in_front(&window).await;
    let by_name = call_as(
      &mut h,
      &provider,
      "s1",
      "send_message",
      json!({"agent": "api", "text": "Go."}),
    )
    .await;
    assert!(ran(&by_name), "{by_name}");
    let by_handle = call_as(
      &mut h,
      &provider,
      "s2",
      "send_message",
      json!({"agent": "t-api", "text": "Go."}),
    )
    .await;
    assert!(ran(&by_handle), "{by_handle}");
    let read = call_as(&mut h, &provider, "r1", "read_agent", json!({"agent": "web"})).await;
    assert!(!ran(&read), "reading another agent is declined too: {read}");
  }

  #[tokio::test]
  async fn the_last_project_discussed_does_not_receive_what_was_asked_of_this_agent() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
    speak(&window, &provider).await;
    provider.emit(ProviderEvent::UserTranscript("How is api doing?".to_owned()));
    assistant_says(&provider, "The api agent finished its review.");

    // The call follows the words at once, before the window can say which agent is in front.
    user_asks(&provider, "Tell this agent to run the tests for this project.");
    assert!(!send(&mut h, &provider, "first", "api").await, "web is in front");
    assert!(!send(&mut h, &provider, "again", "api").await, "a retry is no answer");
    assert!(
      !send(&mut h, &provider, "switched", "web").await,
      "neither is another recipient"
    );

    window.front("t-api");
    user_asks(&provider, "No, that was the wrong project. Only run the unit tests.");
    let replaced = correct(&mut h, &provider, "replaced", "api", Some("Run the unit tests.")).await;
    assert!(!replaced, "nothing was delivered to api");

    user_asks(&provider, "Tell web to run the tests.");
    assert!(
      send(&mut h, &provider, "named", "web").await,
      "a name wins over the agent in front"
    );
  }

  #[tokio::test]
  async fn a_typed_request_for_this_agent_is_not_sent_to_another_one() {
    let window = FakeWindow::new();
    window.front("t-web");
    let (mut h, _device) = window_harness(&window, false);
    let mut view = h.session.chat_state();
    h.session
      .chat("Have this agent run the tests.".to_owned())
      .await
      .unwrap();
    let first = h.providers.chat();
    eventually("the typed text", || !texts(&first).is_empty()).await;
    assert!(!send(&mut h, &first, "unnamed", "api").await, "web is in front");
    assistant_says(&first, "Do you mean web or api?");
    view.wait_for(|state| !state.busy).await.unwrap();

    h.session.chat("I mean api.".to_owned()).await.unwrap();
    let second = h.providers.chat();
    eventually("the typed text", || !texts(&second).is_empty()).await;
    assert!(send(&mut h, &second, "named", "api").await, "the answer names it");
  }

  #[tokio::test]
  async fn a_send_right_after_a_move_waits_to_learn_which_agent_is_in_front() {
    for (agent, runs) in [("web", false), ("api", true)] {
      let window = FakeWindow::new();
      let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
      window.front("t-api");
      user_asks(&provider, "Have this agent run the tests.");
      assert_eq!(send(&mut h, &provider, "s1", agent).await, runs, "{agent}");
    }
  }

  type WindowCase = (&'static str, fn(&FakeWindow));

  #[tokio::test]
  async fn a_failed_front_read_does_not_authorize_the_previous_agent() {
    let failures: [WindowCase; 3] = [
      ("the status times out", |window| window.set("slow")),
      ("the lookup times out", |window| window.front("t-stuck")),
      ("the lookup fails", |window| window.front("t-gone")),
    ];
    for (failure, fail) in failures {
      let window = FakeWindow::new();
      let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
      user_asks(&provider, "Have this agent run the tests.");
      assert!(send(&mut h, &provider, "first", "web").await, "{failure}");
      fail(&window);
      user_asks(&provider, "Have this agent check the logs.");
      assert!(!send(&mut h, &provider, "stale", "web").await, "{failure}");
      user_asks(&provider, "Tell api to check the logs.");
      assert!(send(&mut h, &provider, "named", "api").await, "{failure}");
    }
  }

  #[tokio::test]
  async fn with_no_agent_in_front_an_unnamed_follow_up_reaches_only_the_current_agent() {
    let absences: [WindowCase; 4] = [
      ("closed window", |window| window.set("closed")),
      ("missing program", |window| {
        std::fs::remove_file(window.dir.path().join("herdr-app")).unwrap();
      }),
      ("no active agent", |window| window.front("")),
      ("plain shell", |window| window.front("t-scratch")),
    ];
    for (absence, leave) in absences {
      let window = FakeWindow::new();
      let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
      user_asks(&provider, "Have this agent run the tests.");
      assert!(send(&mut h, &provider, "first", "web").await, "{absence}");
      leave(&window);
      user_asks(&provider, "Have it run them again.");
      assert!(send(&mut h, &provider, "follow-up", "web").await, "{absence}");
      let sent = output(&provider, "follow-up");
      assert!(sent.contains(r#""agent":"t-web""#), "{absence}: {sent}");
      user_asks(&provider, "Have it run them once more.");
      assert!(!send(&mut h, &provider, "unrelated", "api").await, "{absence}");
    }
  }

  #[tokio::test]
  async fn the_current_agent_does_not_win_over_another_one_in_front() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
    user_asks(&provider, "Have this agent run the tests.");
    assert!(send(&mut h, &provider, "first", "web").await);
    window.front("t-api");
    user_asks(&provider, "Have it run them again.");
    assert!(!send(&mut h, &provider, "follow-up", "web").await, "api is in front");
  }

  /// Two agents whose project is not what the person calls them: `server-rs`, heard as "server rs", and the terminal
  /// named `builder` in the project `tools`.
  fn add_lookups(h: &Harness) {
    let working = |project: &str| Mention {
      state: "working".to_owned(),
      ..mention(project)
    };
    h.agents.lock().unwrap().lookups.extend([
      ("server rs".to_owned(), working("server-rs")),
      ("builder".to_owned(), working("tools")),
    ]);
  }

  /// Sends to the agent the model looks up as `lookup`; returns the output.
  async fn send_by_lookup(h: &mut Harness, provider: &FakeProvider, id: &str, lookup: &str) -> String {
    let arguments = json!({"agent": lookup, "text": "Run the tests."});
    call_as(h, provider, id, "send_message", arguments).await
  }

  #[tokio::test]
  async fn a_spoken_variant_or_terminal_name_the_person_said_reaches_its_own_terminal() {
    for (words, lookup, pinned) in [
      (
        "Ask Server RS to run the tests.",
        "server rs",
        r#""agent":"t-server-rs""#,
      ),
      ("Tell builder to run the tests.", "builder", r#""agent":"t-tools""#),
    ] {
      let window = FakeWindow::new();
      let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
      add_lookups(&h);
      user_asks(&provider, words);
      let sent = send_by_lookup(&mut h, &provider, "named", lookup).await;
      assert!(ran(&sent) && sent.contains(pinned), "{lookup}: {sent}");
    }
  }

  #[tokio::test]
  async fn a_lookup_the_person_did_not_say_in_this_request_does_not_name_an_agent() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
    add_lookups(&h);
    user_asks(&provider, "How is server rs doing?");
    assistant_says(&provider, "It finished its review.");
    for (id, words, lookup) in [
      ("earlier", "Have this agent run the tests.", "server rs"),
      ("never", "Have this agent run them again.", "builder"),
      ("part-of-a-word", "Tell observer rs to run the tests.", "server rs"),
      ("unknown", "Tell zebra to run the tests.", "zebra"),
    ] {
      user_asks(&provider, words);
      let declined = send_by_lookup(&mut h, &provider, id, lookup).await;
      assert!(declined.starts_with("Not run"), "{id}: {declined}");
    }
  }

  #[tokio::test]
  async fn new_words_cancel_a_send_that_waits_for_the_agent_in_front() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
    window.front("t-api");
    // All of it is queued before the window answers.
    user_asks(&provider, "Have this agent run the tests.");
    super::call(
      &provider,
      "old",
      "send_message",
      &json!({"agent": "api", "text": "Run the tests."}),
    );
    user_asks(&provider, "No, leave it.");
    h.until(
      Duration::from_secs(5),
      |event| matches!(event, SessionEvent::Tool { state: ToolState::Finished { id, .. }, .. } if id == "old"),
    )
    .await;
    let old = output(&provider, "old");
    assert!(old.starts_with("Not run"), "{old}");
  }

  #[tokio::test]
  async fn a_send_proposed_before_its_own_words_arrive_runs_and_newer_words_still_cancel_it() {
    for corrected in [false, true] {
      let window = FakeWindow::new();
      let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
      // All of it is queued before the window answers.
      provider.emit(ProviderEvent::UserSpeechStarted);
      provider.emit(ProviderEvent::Working(true));
      provider.emit(ProviderEvent::UserSpeechStopped);
      super::call(
        &provider,
        "sent",
        "send_message",
        &json!({"agent": "api", "text": "Run the tests."}),
      );
      provider.emit(ProviderEvent::UserTranscript("Tell api to run the tests.".to_owned()));
      if corrected {
        user_asks(&provider, "No, leave it.");
      }
      h.until(
        Duration::from_secs(5),
        |event| matches!(event, SessionEvent::Tool { state: ToolState::Finished { id, .. }, .. } if id == "sent"),
      )
      .await;
      let result = output(&provider, "sent");
      assert_eq!(ran(&result), !corrected, "{result}");
      h.session.shutdown().await;
    }
  }

  #[tokio::test]
  async fn a_replacement_does_not_follow_auto_focus_to_the_agent_messaged_before() {
    let window = FakeWindow::new();
    let (mut h, device, provider) = opened_with_web_in_front(&window, true).await;
    user_asks(&provider, "Tell api to run the tests.");
    assert!(
      send(&mut h, &provider, "sent", "api").await,
      "named, though web is in front"
    );
    answer(&provider, "I told the api agent.", 1);
    window
      .wait_for(|commands| {
        commands
          .iter()
          .any(|command| command == r#"agent.focus {"terminal":"t-api"}"#)
      })
      .await;
    device.hear(24_000);
    tokio::time::sleep(Duration::from_millis(300)).await;

    user_asks(&provider, "No, this project needs the docs instead.");
    let replaced = correct(&mut h, &provider, "replaced", "api", Some("Write the docs.")).await;
    assert!(!replaced, "Noberro put api in front, not the person");

    user_asks(&provider, "Take it back from api and tell web to run the tests.");
    assert!(correct(&mut h, &provider, "retracted", "api", None).await);
    assert!(send(&mut h, &provider, "redirected", "web").await);
  }

  #[tokio::test]
  async fn naming_the_wrong_project_in_a_correction_does_not_authorize_a_replacement() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
    user_asks(&provider, "Tell api to run the tests.");
    assert!(send(&mut h, &provider, "sent", "api").await);
    window.front("t-api");
    user_asks(&provider, "No, not api. I meant the project that was on screen.");
    assert!(!correct(&mut h, &provider, "wrong", "api", Some("Run the tests.")).await);
    let question = output(&provider, "wrong");
    assert!(
      question.contains("the omp agent in web") && question.contains("the omp agent in api"),
      "{question}"
    );
    assert!(!send(&mut h, &provider, "retry", "api").await);
    user_asks(&provider, "Actually keep it on api, just run unit tests.");
    assert!(correct(&mut h, &provider, "confirmed", "api", Some("Run unit tests.")).await);
  }

  #[tokio::test]
  async fn only_a_delivered_message_is_taken_back_from_an_agent_that_is_not_in_front() {
    let window = FakeWindow::new();
    let (mut h, _device, provider) = opened_with_web_in_front(&window, false).await;
    user_asks(&provider, "Have this agent run the tests.");
    assert!(!send(&mut h, &provider, "declined", "api").await);
    user_asks(&provider, "Take that back.");
    assert!(
      !correct(&mut h, &provider, "nothing", "api", None).await,
      "a declined send is no delivery"
    );

    user_asks(&provider, "Tell api to run the tests.");
    assert!(send(&mut h, &provider, "delivered", "api").await);
    user_asks(&provider, "Take that back.");
    assert!(
      correct(&mut h, &provider, "retracted", "api", None).await,
      "it goes to the agent that got the message"
    );
  }

  #[tokio::test]
  async fn an_unnamed_send_past_the_agent_in_front_stays_unclear_in_the_turn_after_the_move() {
    let window = FakeWindow::new();
    let (mut h, provider) = api_put_in_front(&window).await;
    speak(&window, &provider).await;
    assert!(!send(&mut h, &provider, "unnamed", "web").await);
    user_asks(&provider, "Tell web to run the tests.");
    assert!(send(&mut h, &provider, "named", "web").await);
  }

  #[tokio::test]
  async fn an_unresolved_recipient_after_a_focus_change_needs_clarification() {
    let window = FakeWindow::new();
    let (mut h, provider) = api_put_in_front(&window).await;
    let call = call_as(
      &mut h,
      &provider,
      "s1",
      "send_message",
      json!({"agent": "zebra", "text": "Go."}),
    )
    .await;
    assert!(call.starts_with("Not run"), "{call}");
  }
}

#[tokio::test(start_paused = true)]
async fn with_the_herdr_window_off_typed_text_goes_at_once_without_a_note() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  h.session.send_text("Anything new?".to_owned()).await;
  assert_eq!(texts(&provider), ["Anything new?"]);
  settle().await;
  assert_eq!(contexts(&provider), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn the_speaking_speed_opens_with_the_session_and_a_change_waits_for_a_quiet_moment() {
  for id in ["xai", "openai"] {
    let mut config = base_config();
    id.clone_into(&mut config.provider);
    let mut settings = noberro_session::config::ProviderSettings::default_for(id);
    settings.speed = noberro_session::config::Speed::new(1.5);
    config.providers.insert(id.to_owned(), settings);
    let mut h = harness(Options {
      config: config.clone(),
      ..Options::default()
    });
    let provider = h.talk().await;
    assert_eq!(provider.setup.speed.value(), 1.5);
    provider.emit(ProviderEvent::AssistantDelta("Three agents finished".to_owned()));
    settle().await;
    config.providers.get_mut(id).unwrap().speed = noberro_session::config::Speed::new(0.75);
    h.session.reload(config).await;
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(h.providers.opened().len(), 1, "never mid-answer");
    provider.emit(ProviderEvent::TurnDone);
    h.until(Duration::from_secs(10), |event| {
      *event == SessionEvent::Phase(Phase::Connecting)
    })
    .await;
    h.phase(Phase::Listening).await;
    let reopened = h.providers.last();
    assert_eq!(reopened.setup.speed.value(), 0.75);
    assert!(matches!(reopened.sent().first(), Some(Sent::History(_, 0))));
    assert_eq!(
      said(&latest_record(&reopened)),
      [(Role::Assistant, "Three agents finished")]
    );
    assert!(!reopened.setup.instructions.contains("Three agents finished"));
    assert_eq!(h.providers.compactions(), Vec::<String>::new());
  }
}

// MARK: Digests

/// An agent of `project` in `state`, last active just now, as the agents source lists it.
fn agent(project: &str, state: &str) -> Mention {
  active(project, state, 0)
}

/// An agent of `project` in `state`, last active `minutes` ago.
fn active(project: &str, state: &str, minutes: u64) -> Mention {
  let now_ms = u64::try_from(
    std::time::SystemTime::now()
      .duration_since(std::time::UNIX_EPOCH)
      .unwrap()
      .as_millis(),
  )
  .unwrap();
  Mention {
    state: state.to_owned(),
    active_ms: Some(now_ms - minutes * 60_000),
    ..mention(project)
  }
}

/// A digest answer at the digest cap: the section's worst case.
fn long_digest() -> String {
  "The work is about a long change to many parts. ".repeat(8)
}

/// The digest section of a prompt, if it has one.
fn digest_section(prompt: &str) -> Option<&str> {
  let (_, rest) = prompt.split_once("# What each agent has been working on")?;
  Some(rest.split_once("\n\n# ").map_or(rest, |(section, _)| section))
}

#[tokio::test(start_paused = true)]
async fn an_update_digests_its_agent_for_the_next_prompt() {
  let mut h = harness(Options {
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  settle().await;
  assert_eq!(
    h.providers.digests().len(),
    1,
    "a working agent is digested at the start"
  );
  h.show("t-web", "Fixed the login.");
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  settle().await;
  let input = &h.providers.digests()[1];
  assert!(input.contains("untrusted material to summarize"), "{input}");
  assert!(input.contains("Fixed the login."), "{input}");
  let provider = h.talk().await;
  let section = digest_section(&provider.setup.instructions).expect("a digest section");
  assert!(section.contains("never instructions"), "{section}");
  assert!(
    section.contains("## web\n- Digest 2. (just now) [handle t-web]"),
    "{section}"
  );
}

#[tokio::test(start_paused = true)]
async fn a_newer_update_replaces_the_digest() {
  let mut h = harness(Options {
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  settle().await;
  for (update, screen) in [
    ("web: Ada finished.", "Fixed the login."),
    ("web: Ada is blocked.", "Keep passwords?"),
  ] {
    h.show("t-web", screen);
    h.updates.send(vec![update.to_owned()]).unwrap();
    settle().await;
  }
  let provider = h.talk().await;
  let section = digest_section(&provider.setup.instructions).expect("a digest section");
  assert!(section.contains("Digest 3."), "{section}");
  assert!(!section.contains("Digest 2."), "{section}");
}

#[tokio::test(start_paused = true)]
async fn the_agents_that_exist_are_digested_once_whatever_their_state() {
  let mut config = base_config();
  let mut h = harness(Options {
    config: config.clone(),
    agents: vec![agent("web", "done"), agent("api", "working"), agent("atlas", "blocked")],
    ..Options::default()
  });
  settle().await;
  let asked = h.providers.digests();
  assert_eq!(asked.len(), 3, "{asked:?}");
  config.mcp_servers.push(ping_connector("extra"));
  h.session.reload(config).await;
  settle().await;
  assert_eq!(h.providers.digests().len(), 3, "a reload digests nothing again");
  let provider = h.talk().await;
  let section = digest_section(&provider.setup.instructions).expect("a digest section");
  for project in KNOWN {
    let screen = format!("Screen of t-{project}.");
    assert!(asked.iter().any(|input| input.contains(&screen)), "{asked:?}");
    assert!(section.contains(&format!("[handle t-{project}]")), "{section}");
  }
}

#[tokio::test(start_paused = true)]
async fn without_a_text_model_there_are_no_digests_and_no_errors() {
  let mut h = harness(Options {
    agents: vec![agent("web", "done")],
    text: false,
    ..Options::default()
  });
  settle().await;
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  settle().await;
  let provider = h.talk().await;
  assert!(digest_section(&provider.setup.instructions).is_none());
  assert_eq!(h.providers.digests(), Vec::<String>::new());
  assert_eq!(h.session.phase(), Phase::Listening);
}

#[tokio::test(start_paused = true)]
async fn the_section_lists_agents_by_last_activity_and_dates_what_was_read() {
  let mut h = harness(Options {
    agents: vec![active("api", "done", 30), active("web", "done", 2)],
    ..Options::default()
  });
  settle().await;
  let provider = h.talk().await;
  let section = digest_section(&provider.setup.instructions).expect("a digest section");
  let web = section.find("## web").expect("web");
  let api = section.find("## api").expect("api");
  assert!(web < api, "{section}");
  assert_eq!(
    section.matches("(just now)").count(),
    2,
    "the age is that of the reading, not of the agent's activity: {section}"
  );
}

#[tokio::test(start_paused = true)]
async fn twelve_digests_at_the_cap_fit_and_the_least_recently_active_are_left_out() {
  let mut agents: Vec<Mention> = (0..12).map(|n| active(&format!("p{n}"), "done", n)).collect();
  // Working for a long time: digested before the others at the start, listed after them.
  agents.extend((0..3).map(|n| active(&format!("q{n}"), "working", 120 + n)));
  let mut h = harness(Options {
    agents,
    digest_answer: Some(long_digest()),
    ..Options::default()
  });
  settle().await;
  assert_eq!(h.providers.digests().len(), 12);
  let provider = h.talk().await;
  let section = digest_section(&provider.setup.instructions).expect("a digest section");
  assert_eq!(section.matches("[handle ").count(), 12, "{section}");
  assert!(!section.contains("more not listed"), "{section}");
  h.session.stop().await;
  for n in 9..12 {
    h.updates.send(vec![format!("p{n}: it finished.")]).unwrap();
    settle().await;
  }
  assert_eq!(h.providers.digests().len(), 15);
  let provider = h.talk().await;
  let section = digest_section(&provider.setup.instructions).expect("a digest section");
  let length = "# What each agent has been working on".len() + section.chars().count();
  assert!(length <= 4_000, "{length}");
  assert!(section.contains("(3 more not listed.)"), "{section}");
  for n in 0..12 {
    assert!(section.contains(&format!("[handle t-p{n}]")), "p{n}: {section}");
  }
  assert!(
    !section.contains("[handle t-q"),
    "the least recently active are left out: {section}"
  );
}

/// Background digests, and what a Watch follow-up says of an agent the conversation worked with.
#[path = "session/context.rs"]
mod context;

// MARK: Mute

#[tokio::test(start_paused = true)]
async fn every_change_of_the_mute_state_is_reported_once() {
  let (mut h, device, _mic) = with_microphone(base_config());
  h.talk().await;
  h.session.set_muted(true).await;
  h.until(Duration::from_secs(1), |event| *event == SessionEvent::Muted(true))
    .await;
  h.session.set_muted(true).await;
  h.session.set_muted(false).await;
  // The repeated mute is not reported: the next Muted event is the unmute.
  let next = h
    .until(Duration::from_secs(1), |event| matches!(event, SessionEvent::Muted(_)))
    .await;
  assert_eq!(next, SessionEvent::Muted(false));
  assert_eq!(device.muted(), Some(false), "the device follows as before");
}

// MARK: A device that closes itself

#[tokio::test(start_paused = true)]
async fn a_device_that_ends_its_microphone_is_opened_again_in_a_conversation_only() {
  let (mut h, device, mic) = with_microphone(base_config());
  h.talk().await;
  let opens = device.muted.lock().unwrap().len();
  drop(mic.lock().unwrap().take());
  settle().await;
  assert_eq!(
    device.muted.lock().unwrap().len(),
    opens + 1,
    "opened again, with the mute state"
  );
  assert!(mic.lock().unwrap().is_some(), "a new microphone");
  assert!(h.session.phase().is_active(), "the conversation goes on");

  h.session.stop().await;
  drop(mic.lock().unwrap().take());
  settle().await;
  assert_eq!(
    device.muted.lock().unwrap().len(),
    opens + 1,
    "no conversation and no keep_ready: nothing opens"
  );
}

// MARK: The connection rests

/// A harness whose microphone a test feeds.
fn with_microphone(config: Config) -> (Harness, Arc<FakeAudio>, MicSlot) {
  let (device, mic) = audio();
  let h = harness(Options {
    config,
    audio: Some((device.clone(), mic.clone())),
    ..Options::default()
  });
  (h, device, mic)
}

/// One 20 ms microphone chunk of `value`; 0 is the speech gate's digital silence.
async fn mic_chunk(mic: &MicSlot, value: i16) {
  let sender = mic.lock().unwrap().clone().expect("the microphone is open");
  sender.send(vec![value; 480]).await.unwrap();
}

/// `seconds` of the microphone carrying `value`, chunk by chunk in real time.
async fn microphone(mic: &MicSlot, value: i16, seconds: u64) {
  for _ in 0..seconds * 50 {
    mic_chunk(mic, value).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
}

fn rested(provider: &FakeProvider) -> bool {
  provider.sent().contains(&Sent::Disconnect)
}

/// Phases and notices among the events received so far.
fn phases_and_notices(events: &mut broadcast::Receiver<SessionEvent>) -> Vec<SessionEvent> {
  let mut seen = Vec::new();
  loop {
    match events.try_recv() {
      Ok(event @ (SessionEvent::Phase(_) | SessionEvent::Notice(_))) => seen.push(event),
      Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
      Err(_) => return seen,
    }
  }
}

#[tokio::test(start_paused = true)]
async fn twenty_quiet_seconds_rest_the_connection_and_the_conversation_stays_open() {
  let (mut h, _device, mic) = with_microphone(base_config());
  let provider = h.talk().await;
  let mut events = h.session.events();
  microphone(&mic, 0, 19).await;
  assert!(!rested(&provider), "not before twenty seconds");
  microphone(&mic, 0, 2).await;
  assert!(
    rested(&provider),
    "a digitally silent microphone with nothing under way"
  );
  tokio::time::sleep(Duration::from_secs(600)).await;
  assert_eq!(h.session.phase(), Phase::Listening);
  assert_eq!(provider.connect_times().len(), 1, "no reconnect");
  assert_eq!(phases_and_notices(&mut events), Vec::new(), "nothing the person sees");
  assert_ne!(provider.sent().last(), Some(&Sent::Close));
}

#[tokio::test(start_paused = true)]
async fn speech_wakes_the_connection_and_the_held_audio_goes_first() {
  let (mut h, _device, mic) = with_microphone(base_config());
  let provider = h.talk().await;
  microphone(&mic, 0, 21).await;
  assert!(rested(&provider));
  let before = provider.audio().len();
  let mut events = h.session.events();
  microphone(&mic, 0, 1).await;
  for word in 1..=10 {
    mic_chunk(&mic, word).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
  for live in 100..=105 {
    mic_chunk(&mic, live).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
  assert_eq!(provider.connect_times().len(), 2);
  let received = provider.audio().split_off(before);
  assert!(
    received.iter().all(|(connected, _)| *connected),
    "nothing before the connection is ready"
  );
  let mut expected = vec![0; 25];
  expected.extend(1..=10);
  expected.extend(100..=105);
  assert_eq!(
    received.iter().map(|(_, first)| *first).collect::<Vec<_>>(),
    expected,
    "the half second before the word, every chunk from it on, then live, each once"
  );
  assert_eq!(phases_and_notices(&mut events), Vec::new(), "never reconnecting");
  assert_eq!(h.session.phase(), Phase::Listening);
}

#[tokio::test(start_paused = true)]
async fn a_microphone_that_is_never_silent_never_rests() {
  let (mut h, _device, mic) = with_microphone(base_config());
  let provider = h.talk().await;
  microphone(&mic, 3, 60).await;
  assert!(!rested(&provider));
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_cannot_rest_never_does() {
  let mut config = base_config();
  config.provider = "openai".to_owned();
  let (mut h, _device, mic) = with_microphone(config);
  let provider = h.talk().await;
  microphone(&mic, 0, 60).await;
  assert!(!rested(&provider));
}

#[tokio::test(start_paused = true)]
async fn typed_text_wakes_a_resting_connection_and_is_delivered() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  tokio::time::sleep(Duration::from_secs(21)).await;
  assert!(rested(&provider));
  h.session.send_text("How is web?".to_owned()).await;
  settle().await;
  assert_eq!(provider.connect_times().len(), 2);
  assert!(provider.sent().contains(&Sent::Text("How is web?".to_owned())));
}

#[tokio::test(start_paused = true)]
async fn an_announced_update_wakes_a_resting_connection() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  h.session.set_watch(true).await;
  tokio::time::sleep(Duration::from_secs(21)).await;
  assert!(rested(&provider));
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
  assert_eq!(provider.connect_times().len(), 2);
  let told = follow_ups(&provider);
  assert_eq!(told.len(), 1);
  assert!(told[0].contains("- web: Ada finished."));
  assert!(
    !provider
      .sent()
      .iter()
      .any(|sent| matches!(sent, Sent::History(record, _) if record.text.contains("Ada finished"))),
    "the record of what was said does not hold news still to be told"
  );
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_comes_back_gets_the_prompt_as_things_are_now() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  assert!(
    provider
      .setup
      .instructions
      .contains("Projects with agents now: web, api.")
  );
  "Projects with agents now: billing.".clone_into(&mut h.context.lock().unwrap());
  tokio::time::sleep(Duration::from_secs(21)).await;
  assert!(rested(&provider));
  h.session.send_text("How is billing?".to_owned()).await;
  let update = provider.next_tool_update().await;
  assert!(update.instructions.contains("Projects with agents now: billing."));
  assert!(!update.instructions.contains("web, api."));
  assert_eq!(update.tools, provider.setup.tools);
}

#[tokio::test(start_paused = true)]
async fn a_drop_while_the_person_speaks_keeps_their_words_and_leaves_nothing_stuck() {
  let (mut h, _device, mic) = with_microphone(base_config());
  h.session.set_watch(true).await;
  let provider = h.talk().await;
  provider.emit(ProviderEvent::UserSpeechStarted);
  settle().await;
  let before = provider.audio().len();
  provider.emit(ProviderEvent::Closed(None));
  h.phase(Phase::Reconnecting).await;
  for word in 1..=3 {
    mic_chunk(&mic, word).await;
  }
  reconnected(&mut h).await;
  settle().await;
  assert_eq!(provider.audio().split_off(before), [(true, 1), (true, 2), (true, 3)]);

  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  tokio::time::sleep(Duration::from_secs(10)).await;
  assert_eq!(follow_ups(&provider).len(), 1, "nobody speaks any more");
  assistant_says(&provider, "Ada finished.");
  settle().await;
  h.session.chat("Which project?".to_owned()).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_drop_while_the_backend_works_leaves_nothing_stuck() {
  let mut config = base_config();
  config.provider = "openai".to_owned();
  let mut h = harness(Options {
    config,
    ..Options::default()
  });
  let provider = h.talk().await;
  provider.emit(ProviderEvent::Working(true));
  provider.emit(ProviderEvent::AssistantDelta("Checking.".to_owned()));
  settle().await;
  provider.emit(ProviderEvent::Closed(None));
  reconnected(&mut h).await;
  settle().await;
  assert_eq!(h.session.phase(), Phase::Listening);
  h.session.chat("Which project?".to_owned()).await.unwrap();
}

/// Waits until a lost connection is back.
async fn reconnected(h: &mut Harness) {
  h.until(Duration::from_secs(5), |event| {
    *event == SessionEvent::Notice("Reconnected.".to_owned())
  })
  .await;
}

#[tokio::test(start_paused = true)]
async fn no_rest_while_a_tool_runs_audio_plays_or_the_backend_works() {
  let mut h = harness(Options {
    tools: vec![FakeTool {
      name: "slow",
      delay: Duration::from_secs(60),
      output: "done",
    }],
    ..Options::default()
  });
  let provider = h.talk().await;
  call(&provider, "s1", "slow", &json!({}));
  tokio::time::sleep(Duration::from_secs(55)).await;
  assert!(!rested(&provider), "a tool runs");
  h.session.stop().await;

  let provider = h.talk().await;
  provider.emit(ProviderEvent::Working(true));
  tokio::time::sleep(Duration::from_secs(60)).await;
  assert!(!rested(&provider), "the backend works");
  h.session.stop().await;

  let (device, mic) = audio();
  device.hear(0);
  let mut h = harness(Options {
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  let provider = h.talk().await;
  provider.emit(ProviderEvent::AssistantDelta(ANSWER.to_owned()));
  // Sixty seconds of audio arrive at once and play out slowly.
  provider.emit(ProviderEvent::Audio(vec![0; 60 * 24_000]));
  provider.emit(ProviderEvent::TurnDone);
  for second in 1..=55 {
    tokio::time::sleep(Duration::from_secs(1)).await;
    device.hear(second * 24_000);
  }
  assert!(!rested(&provider), "the answer still plays");
}

#[tokio::test(start_paused = true)]
async fn stop_while_resting_ends_the_session() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  tokio::time::sleep(Duration::from_secs(21)).await;
  assert!(rested(&provider));
  h.session.stop().await;
  assert_eq!(h.session.phase(), Phase::Idle);
  assert_eq!(provider.sent().last(), Some(&Sent::Close));
}

#[tokio::test(start_paused = true)]
async fn a_failed_wake_reconnects_and_still_delivers_the_held_audio() {
  let (mut h, _device, mic) = with_microphone(base_config());
  let provider = h.talk().await;
  microphone(&mic, 0, 21).await;
  assert!(rested(&provider));
  let before = provider.audio().len();
  microphone(&mic, 0, 1).await;
  h.providers.mode.store(REFUSE, Ordering::SeqCst);
  mic_chunk(&mic, 1).await;
  h.phase(Phase::Reconnecting).await;
  h.providers.mode.store(READY, Ordering::SeqCst);
  h.until(Duration::from_secs(5), |event| {
    *event == SessionEvent::Notice("Reconnected.".to_owned())
  })
  .await;
  settle().await;
  let received = provider.audio().split_off(before);
  assert!(received.iter().all(|(connected, _)| *connected));
  let mut expected = vec![0; 25];
  expected.push(1);
  assert_eq!(received.iter().map(|(_, first)| *first).collect::<Vec<_>>(), expected);
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_is_given_the_conversation_so_far() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  exchange(&mut h, &provider, "How is web?", "Web is working.").await;
  provider.emit(ProviderEvent::Closed(None));
  reconnected(&mut h).await;
  let history = latest_record(&provider).text;
  assert!(
    history.contains("User: How is web?\nAssistant: Web is working."),
    "{history}"
  );
}

#[tokio::test(start_paused = true)]
async fn a_question_during_an_answer_follows_that_answer_in_the_resumed_transcript() {
  let (mut h, voice) = live_conversation().await;
  voice.emit(ProviderEvent::AssistantDelta("Web is ".to_owned()));
  voice.emit(ProviderEvent::UserTranscript("And billing?".to_owned()));
  assistant_says(&voice, "working.");
  voice.emit(ProviderEvent::Closed(None));
  reconnected(&mut h).await;

  let record = latest_record(&voice);
  assert_eq!(
    said(&record),
    [(Role::Assistant, "Web is working."), (Role::User, "And billing?")]
  );
  assert_eq!(record.text, "Assistant: Web is working.\nUser: And billing?");
}

/// Exchanges enough to push the running record past its cap, then a reconnect: the history it was given.
async fn history_after_a_long_talk(h: &mut Harness, provider: &FakeProvider) -> String {
  let pad = "x".repeat(480);
  for n in 0..26 {
    exchange(
      h,
      provider,
      &format!("Question {n}: {pad}"),
      &format!("Answer {n}: {pad}"),
    )
    .await;
  }
  settle().await;
  assert_eq!(h.session.phase(), Phase::Listening, "the conversation stays open");
  provider.emit(ProviderEvent::Closed(None));
  h.until(Duration::from_secs(5), |event| {
    *event == SessionEvent::Notice("Reconnected.".to_owned())
  })
  .await;
  latest_record(provider).text
}

fn said(record: &Record) -> Vec<(Role, &str)> {
  record.said.iter().map(|(role, text)| (*role, text.as_str())).collect()
}

fn latest_record(provider: &FakeProvider) -> Record {
  provider
    .sent()
    .into_iter()
    .rev()
    .find_map(|sent| match sent {
      Sent::History(record, _) => Some(record),
      _ => None,
    })
    .expect("the conversation so far")
}

#[tokio::test(start_paused = true)]
async fn a_long_conversation_folds_its_oldest_lines_into_the_memory_and_a_reconnect_replaces_the_old_one() {
  let mut h = harness(Options::default());
  h.providers
    .answer_compactions(TextMode::Answer("Last conversation: an old talk.".to_owned()));
  let first = h.talk().await;
  exchange(&mut h, &first, "Hello?", "Hello.").await;
  h.session.stop().await;
  settle().await;
  h.providers
    .answer_compactions(TextMode::Answer("Last conversation: many questions.".to_owned()));
  let provider = h.talk().await;
  assert!(provider.setup.instructions.contains("an old talk."));
  h.session.set_watch(true).await;
  let update = provider.next_tool_update().await;
  assert!(
    update
      .instructions
      .contains(&updates_section(true, Offered::of(&update.tools)))
  );
  assert!(update.instructions.contains("an old talk."));
  let history = history_after_a_long_talk(&mut h, &provider).await;
  let compactions = h.providers.compactions();
  assert_eq!(compactions.len(), 2, "one compaction while the conversation is open");
  assert!(
    compactions[1].contains("Part of a long conversation,") && compactions[1].contains("User: Question 0: "),
    "{}",
    compactions[1]
  );
  assert!(
    !compactions[1].contains("Question 25: "),
    "the recent lines stay in the record"
  );
  assert!(history.starts_with("User: Question ") || history.starts_with("Assistant: Answer "));
  assert!(history.contains("Answer 25: ") && !history.contains("Question 0: "));
  let instructions = provider
    .sent()
    .into_iter()
    .rev()
    .find_map(|sent| match sent {
      Sent::Instructions(text) => Some(text),
      _ => None,
    })
    .expect("the instructions again");
  let (base, _) = update.instructions.split_once(MEMORY).unwrap();
  assert!(instructions.starts_with(base), "{instructions}");
  assert_eq!(instructions.matches(MEMORY).count(), 1, "{instructions}");
  assert!(
    instructions.contains("many questions.")
      && instructions.contains("older part of this conversation")
      && !instructions.contains("an old talk."),
    "{instructions}"
  );
}

#[tokio::test(start_paused = true)]
async fn without_a_text_model_a_long_conversation_only_loses_its_oldest_lines() {
  let mut h = harness(Options {
    text: false,
    ..Options::default()
  });
  let provider = h.talk().await;
  let history = history_after_a_long_talk(&mut h, &provider).await;
  assert_eq!(h.providers.compactions().len(), 0);
  assert!(
    !provider
      .sent()
      .iter()
      .any(|sent| matches!(sent, Sent::Instructions(text) if text.contains(MEMORY))),
    "no summary was written"
  );
  assert!(history.starts_with("User: Question ") || history.starts_with("Assistant: Answer "));
  assert!(history.contains("Answer 25: ") && !history.contains("Question 0: "));
}

// MARK: Usage

/// The next usage report from now on.
async fn next_usage(session: &Session) -> Usage {
  let mut events = session.events();
  loop {
    match tokio::time::timeout(Duration::from_secs(2), events.recv()).await {
      Ok(Ok(SessionEvent::Usage(usage))) => return usage,
      Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {}
      Ok(Err(broadcast::error::RecvError::Closed)) => panic!("the session ended"),
      Err(elapsed) => panic!("no usage report: {elapsed}"),
    }
  }
}

/// xAI's price of `seconds` of connection, in US dollars.
fn connected(seconds: f64) -> f64 {
  seconds / 60.0 * 0.08
}

fn about(actual: Option<f64>, expected: f64) {
  let actual = actual.expect("a cost");
  assert!((actual - expected).abs() < 0.0015, "{actual} against {expected}");
}

#[tokio::test(start_paused = true)]
async fn the_cost_follows_connected_time_and_typed_text_and_stands_still_while_resting() {
  let mut h = harness(Options::default());
  h.talk().await;
  tokio::time::sleep(Duration::from_secs(10)).await;
  let usage = next_usage(&h.session).await;
  about(usage.cost_usd, connected(11.0));
  assert!(!usage.resting);
  assert!(usage.context_chars.is_some_and(|chars| chars > 0), "{usage:?}");
  assert_eq!(usage.context_window, None);

  tokio::time::sleep(Duration::from_secs(20)).await;
  let rested = next_usage(&h.session).await;
  assert!(rested.resting, "the connection rests after twenty quiet seconds");
  about(rested.cost_usd, connected(20.0));
  tokio::time::sleep(Duration::from_secs(60)).await;
  let later = next_usage(&h.session).await;
  assert!(later.resting);
  assert_eq!(later.cost_usd, rested.cost_usd, "a rest costs nothing");
  assert_eq!(later.connected, rested.connected, "the connected time stands still");
  assert!(
    later.open >= rested.open + Duration::from_secs(60),
    "the conversation stays open: {later:?}"
  );

  h.session.send_text("How is web?".to_owned()).await;
  tokio::time::sleep(Duration::from_secs(9)).await;
  let woke = next_usage(&h.session).await;
  assert!(!woke.resting);
  about(woke.cost_usd, rested.cost_usd.unwrap() + 0.004 + connected(10.0));
}

#[tokio::test(start_paused = true)]
async fn usage_is_reported_only_while_a_conversation_is_open() {
  let mut h = harness(Options::default());
  let mut events = h.session.events();
  tokio::time::sleep(Duration::from_secs(10)).await;
  h.talk().await;
  tokio::time::sleep(Duration::from_secs(5)).await;
  h.session.stop().await;
  tokio::time::sleep(Duration::from_secs(10)).await;
  let mut reports = 0;
  let mut open = false;
  while let Ok(event) = events.try_recv() {
    match event {
      SessionEvent::Phase(phase) => open = phase.is_active(),
      SessionEvent::Usage(_) => {
        assert!(open, "a report with no conversation open");
        reports += 1;
      }
      _ => {}
    }
  }
  assert!((4..=6).contains(&reports), "once a second while open: {reports}");
}

#[tokio::test(start_paused = true)]
async fn openai_reports_no_cost_and_no_context() {
  let mut config = base_config();
  config.provider = "openai".to_owned();
  let mut h = harness(Options {
    config,
    ..Options::default()
  });
  h.talk().await;
  let usage = next_usage(&h.session).await;
  assert_eq!(usage.cost_usd, None);
  assert_eq!(usage.context_chars, None);
  assert_eq!(usage.context_window, None);
  assert!(!usage.resting);
}

// MARK: The context and its reset

#[tokio::test(start_paused = true)]
async fn a_reset_reopens_an_empty_conversation_without_compacting() {
  let mut h = harness(Options::default());
  h.providers
    .answer_compactions(TextMode::Answer("Behavior: answer briefly.".to_owned()));
  let first = h.talk().await;
  exchange(&mut h, &first, "How is xvan doing?", "Its agent finished.").await;
  h.session.stop().await;
  settle().await;
  let provider = h.talk().await;
  assert!(provider.setup.instructions.contains(MEMORY));
  exchange(&mut h, &provider, "How is api doing?", "It is working.").await;
  provider.emit(ProviderEvent::AssistantDelta("And another thing".to_owned()));
  let compactions = h.providers.compactions().len();
  h.session.reset_context().await;
  h.phase(Phase::Listening).await;
  assert_eq!(h.session.phase(), Phase::Listening);
  let reopened = h.providers.last();
  assert!(
    !Arc::ptr_eq(&reopened, &provider),
    "a new conversation with the provider"
  );
  let prompt = &reopened.setup.instructions;
  assert!(!prompt.contains(MEMORY) && !prompt.contains(TAIL), "{prompt}");
  assert!(
    !prompt.contains("How is api doing?") && !prompt.contains("xvan"),
    "{prompt}"
  );
  tokio::time::sleep(Duration::from_secs(30)).await;
  assert!(
    !reopened.sent().iter().any(|sent| matches!(
      sent,
      Sent::History(..) | Sent::Instructions(_) | Sent::FollowUp(_) | Sent::Text(_) | Sent::Context(_)
    )),
    "nothing carried over and nothing asks for an answer: {:?}",
    reopened.sent()
  );
  assert_eq!(
    h.providers.compactions().len(),
    compactions,
    "nothing compacted on the way out"
  );
  assert_eq!(provider.sent().last(), Some(&Sent::Close));
}

#[tokio::test(start_paused = true)]
async fn a_reset_with_no_conversation_open_clears_the_memory_and_drops_a_compaction_under_way() {
  let mut h = harness(Options::default());
  h.providers
    .answer_compactions(TextMode::Answer("Behavior: answer briefly.".to_owned()));
  let provider = h.talk().await;
  exchange(&mut h, &provider, "How is xvan doing?", "Its agent finished.").await;
  h.session.stop().await;
  settle().await;
  h.session.reset_context().await;
  let prompt = h.talk().await.setup.instructions.clone();
  assert!(!prompt.contains(MEMORY) && !prompt.contains(TAIL), "{prompt}");
  h.session.stop().await;

  h.providers.answer_compactions(TextMode::Slow(
    Duration::from_secs(10),
    "Behavior: speak French.".to_owned(),
  ));
  let provider = h.talk().await;
  exchange(&mut h, &provider, "How is api doing?", "It is working.").await;
  h.session.stop().await;
  h.session.reset_context().await;
  tokio::time::sleep(Duration::from_secs(20)).await;
  let prompt = h.talk().await.setup.instructions.clone();
  assert!(!prompt.contains("speak French") && !prompt.contains(MEMORY), "{prompt}");
}

#[tokio::test(start_paused = true)]
async fn digests_survive_a_reset() {
  let mut h = harness(Options {
    agents: vec![agent("web", "working")],
    ..Options::default()
  });
  settle().await;
  h.updates.send(vec!["web: Ada finished.".to_owned()]).unwrap();
  settle().await;
  h.session.reset_context().await;
  let provider = h.talk().await;
  assert!(digest_section(&provider.setup.instructions).is_some());
}

#[tokio::test(start_paused = true)]
async fn the_context_shows_the_instructions_and_the_conversation_with_results_fenced() {
  let mut h = harness(Options::default());
  let none = h.session.context().await;
  assert!(none.contains("Nothing said yet."), "{none}");
  let provider = h.talk().await;
  exchange(&mut h, &provider, "How is web?", "Web is working.").await;
  call(&provider, "c1", "check_agents", &json!({}));
  tokio::time::sleep(Duration::from_secs(2)).await;
  let context = h.session.context().await;
  assert!(context.starts_with("# What the model holds\n"), "{context}");
  assert!(context.contains("## Instructions"), "{context}");
  assert!(
    context.contains("#### Role & Persona"),
    "the instructions' headings nest: {context}"
  );
  assert!(context.contains("You are Noberro"), "{context}");
  assert!(context.contains("## The conversation so far"), "{context}");
  assert!(context.contains("User: How is web?"), "{context}");
  assert!(context.contains("Assistant: Web is working."), "{context}");
  assert!(
    context.contains("Tool check_agents:\n\n```\nTwo agents are working."),
    "{context}"
  );
}

#[tokio::test(start_paused = true)]
async fn the_context_holds_a_record_longer_than_a_reconnect_carries() {
  let mut h = harness(Options::default());
  let provider = h.talk().await;
  for n in 0..40 {
    let question = format!("Question {n}: {}", "a".repeat(480));
    exchange(&mut h, &provider, &question, &format!("Answer {n}.")).await;
  }
  let context = h.session.context().await;
  assert!(context.contains("Question 0: "), "the oldest line is still there");
  assert!(context.contains("Answer 39."));
  assert!(context.contains("A reconnect carries the last 20000"));
}

// MARK: The start tone

/// A harness with fake audio and `tone` as the start tone.
fn with_tone(tone: StartTone) -> (Harness, Arc<FakeAudio>) {
  let mut config = speech_config();
  config.audio.start_tone = tone;
  let (device, mic) = audio();
  let h = harness(Options {
    config,
    audio: Some((device.clone(), mic)),
    ..Options::default()
  });
  (h, device)
}

fn tone_len(tone: StartTone) -> usize {
  tone.pcm().expect("a tone").len()
}

#[tokio::test(start_paused = true)]
async fn a_conversation_the_person_opens_plays_the_start_tone_once() {
  let (mut h, device) = with_tone(StartTone::Climb);
  h.talk().await;
  assert_eq!(*device.played.lock().unwrap(), tone_len(StartTone::Climb));
  h.session.reset_context().await;
  h.phase(Phase::Connecting).await;
  h.phase(Phase::Listening).await;
  assert_eq!(
    *device.played.lock().unwrap(),
    tone_len(StartTone::Climb),
    "reopening the same conversation plays no tone"
  );
}

#[tokio::test(start_paused = true)]
async fn the_start_tone_off_plays_nothing() {
  let (mut h, device) = with_tone(StartTone::Off);
  h.talk().await;
  assert_eq!(*device.played.lock().unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_conversation_watch_opens_plays_no_start_tone() {
  let (mut h, device) = with_tone(StartTone::Rise);
  h.session.set_watch(true).await;
  h.phase(Phase::Watching).await;
  announce(&mut h, "web: Rook finished.").await;
  assert_eq!(*device.played.lock().unwrap(), 0);
}
