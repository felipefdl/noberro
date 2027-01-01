//! One conversation behind a cheap [`Session`] handle. Voice connections come and go; [`ChatState`] follows the
//! conversation across typed and spoken turns.
//!
//! It moves microphone audio to the provider and assistant audio to the speakers, runs tool calls (answering the
//! model with a placeholder after 6 s and following up with the late result), and reconnects with backoff. It follows
//! every agent the conversation gives work to and every agent the person asks it to follow, and tells the person
//! when one of them ends a turn, saying only what is new. Watch does the same for all agents. News reaches an open
//! conversation at a pause. When voice is closed, it uses the configured delivery mode. With `[audio] keep_ready`
//! audio stays up.

mod actor;
mod digests;
mod history;
mod memory;
mod rest;
mod speech;
mod usage;

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::audio::{self, AudioFactory, AudioOpener, Levels};
use crate::config::ResolvedProfile;
use crate::provider::{BuiltinProviders, ProviderFactory};
use crate::secrets::Secrets;
use crate::tools::{DefaultSources, SourceFactory};

pub use history::{CHAT_LINES, CHAT_TEXT_BYTES, ChatState};

/// What the session is doing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Phase {
  /// No session. Updates are still collected, and with `[audio] keep_ready` audio stays up.
  #[default]
  Idle,
  /// Voice is closed and notifications for all agents are on.
  Watching,
  /// Opening a session.
  Connecting,
  /// The connection dropped; audio stays up while it comes back.
  Reconnecting,
  /// Waiting for the user.
  Listening,
  /// The model or a tool is working.
  Thinking,
  /// The assistant is speaking.
  Speaking,
  /// The session failed; the text says why.
  Error(String),
}

impl Phase {
  /// A session is open (connecting, reconnecting, or running).
  pub const fn is_active(&self) -> bool {
    !matches!(self, Self::Idle | Self::Watching | Self::Error(_))
  }
}

/// Who said a transcript line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
  /// The person.
  User,
  /// The assistant.
  Assistant,
}

/// One line of the conversation. Assistant lines stream: the same `id` comes again with more text until `is_final`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TranscriptLine {
  /// Stable while the line streams.
  pub id: u64,
  /// Who said it.
  pub role: Role,
  /// The text so far.
  pub text: String,
  /// No more text will come.
  pub is_final: bool,
}

/// Where a tool call is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolState {
  /// The session started the call.
  Started {
    /// The call id.
    id: String,
    /// Compact JSON arguments, when there are any.
    arguments: Option<String>,
  },
  /// Still running at the deadline: the model was told, the result follows up later.
  Deferred {
    /// The call id.
    id: String,
  },
  /// The call ended.
  Finished {
    /// The call id.
    id: String,
    /// The start of its output.
    output: String,
    /// It failed.
    is_error: bool,
  },
  /// A tool the provider runs itself finished.
  HostedDone,
  /// A tool the provider runs itself started (search, remote MCP).
  Hosted,
}

/// A report ready for display outside a voice conversation. The body never contains the tool's raw report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentNotification {
  /// Identifies the update for actions. In notifications-only mode this is also its chat line.
  pub id: u64,
  /// The terminal to show, when the source identifies one. Not display text.
  pub agent: Option<String>,
  /// A short description of the event.
  pub title: String,
  /// The summary for the person.
  pub body: String,
}

/// What the session reports to its observers.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
  /// The phase changed.
  Phase(Phase),
  /// A transcript line was added or grew.
  Transcript(TranscriptLine),
  /// A tool call moved; `name` is the function name (see [`crate::prompts::display_name`]).
  Tool {
    /// The function name.
    name: String,
    /// Where it is.
    state: ToolState,
  },
  /// How much of an assistant line has been heard: its first `chars` characters, following the audio the output
  /// device has taken. Sent while the line plays, starting at 0 before its text, when the audio can tell; the
  /// transcript line itself always carries the full text.
  Spoken {
    /// The transcript line.
    line: u64,
    /// Characters heard.
    chars: usize,
  },
  /// Audio levels, about 20 times a second while audio runs.
  Levels(Levels),
  /// Something worth showing, such as an unavailable server or a reconnect.
  Notice(String),
  /// Agent notifications turned on or off, by voice or [`Session::set_watch`].
  Watch(bool),
  /// Deliver a new alert, replacing any previous alert for the same terminal.
  AgentNotification(AgentNotification),
  /// The conversation was reset. Discard old alerts and their actions.
  NotificationsCleared,
  /// What the open conversation has taken so far; once a second while one is open.
  Usage(Usage),
  /// The microphone was muted (`true`) or unmuted, whoever changed it ([`Session::set_muted`] from the app, the
  /// CLI, or a paired device). Sent only when the state changes.
  Muted(bool),
}

/// What an open conversation has taken so far, for a person watching it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Usage {
  /// How long the conversation has been open.
  pub open: std::time::Duration,
  /// How long its connections have been up, the time the cost counts: it stands still while the connection rests
  /// or is down.
  pub connected: std::time::Duration,
  /// What it has cost so far in US dollars by the provider's published prices, with the audio a separate
  /// transcription service was sent: an estimate, never the bill. `None` when the provider's prices are not known.
  pub cost_usd: Option<f64>,
  /// How many characters of this conversation the model holds, counted from the text the session gave it. `None`
  /// when the session cannot see what the model holds.
  pub context_chars: Option<u32>,
  /// The most characters the model can hold, when the provider publishes a limit.
  pub context_window: Option<u32>,
  /// The connection rests ([`crate::provider::ProviderInfo::rests`]): nothing is billed until someone speaks.
  pub resting: bool,
}

/// Where the person is speaking or typing from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
  /// At the computer that hosts the conversation.
  Computer,
  /// Using an iPhone.
  Iphone,
  /// Using an iPad.
  Ipad,
  /// Using an Apple Watch.
  Watch,
  /// In the car using `CarPlay`.
  CarPlay,
}

type ChatReply = oneshot::Sender<Result<String, String>>;

enum Command {
  Talk(Surface),
  TalkAbout(AgentNotification),
  Stop,
  Toggle,
  Button(String, Surface, oneshot::Sender<bool>),
  Foreground(bool),
  Watch(bool),
  Muted(bool),
  Text(String),
  Chat(
    String,
    Option<Surface>,
    oneshot::Sender<Result<(), String>>,
    Option<ChatReply>,
  ),
  Context(oneshot::Sender<String>),
  ResetContext,
  Reload(Box<ResolvedProfile>),
  RefreshTools,
  Shutdown,
}

/// A handle to the running session. Cloning is cheap; the session ends with [`Session::shutdown`] or when every
/// handle is dropped.
#[derive(Clone)]
pub struct Session {
  commands: mpsc::UnboundedSender<(Command, oneshot::Sender<()>)>,
  events: broadcast::Sender<SessionEvent>,
  phase: watch::Receiver<Phase>,
  chat: watch::Receiver<ChatState>,
}

impl Session {
  /// Starts the session task with the built-in providers and tool sources; audio opens through `audio` when a
  /// session needs it (at once with `[audio] keep_ready`), and the tools that report updates are watched from the
  /// start. Needs a tokio runtime.
  pub fn spawn(config: ResolvedProfile, secrets: Arc<dyn Secrets>, audio: AudioFactory) -> Self {
    SessionBuilder::new(config, secrets).audio(audio).spawn()
  }

  /// A builder for other providers, tool sources, or no audio.
  pub fn builder(config: ResolvedProfile, secrets: Arc<dyn Secrets>) -> SessionBuilder {
    SessionBuilder::new(config, secrets)
  }

  /// Every event from now on.
  pub fn events(&self) -> broadcast::Receiver<SessionEvent> {
    self.events.subscribe()
  }

  /// The current phase.
  pub fn phase(&self) -> Phase {
    self.phase.borrow().clone()
  }

  /// Waits for the phase to change and returns the new one, or `None` once the session task ended.
  pub async fn phase_changed(&mut self) -> Option<Phase> {
    self.phase.changed().await.ok()?;
    Some(self.phase())
  }

  async fn request(&self, command: Command) {
    let (ack, done) = oneshot::channel();
    if self.commands.send((command, ack)).is_ok() {
      let _ = done.await;
    }
  }

  /// Opens a voice session (from idle or watching). It stays open, however long it is quiet, until the person ends it:
  /// [`Session::stop`], [`Session::toggle`], or a spoken farewell (the model's `end_conversation`). In a session that
  /// is already open (a button, Watch's announcement) the person joins in, which makes it theirs the same way.
  pub async fn talk(&self, surface: Surface) {
    self.request(Command::Talk(surface)).await;
  }

  /// Opens or joins voice with the selected report as context, not as a new user request.
  pub async fn talk_about(&self, update: AgentNotification) {
    self.request(Command::TalkAbout(update)).await;
  }

  /// Ends the session at once: back to watching or idle.
  pub async fn stop(&self) {
    self.request(Command::Stop).await;
  }

  /// Talks when no session is open, stops when one is.
  pub async fn toggle(&self) {
    self.request(Command::Toggle).await;
  }

  /// Run a button on the foreground profile, opening voice if necessary. The microphone stays open.
  /// Returns false if the id is stale, the profile is inactive or the actor has stopped.
  pub async fn run_button(&self, id: &str, surface: Surface) -> bool {
    let (reply, accepted) = oneshot::channel();
    self.request(Command::Button(id.to_owned(), surface, reply)).await;
    accepted.await.unwrap_or(false)
  }

  /// Turns notifications for all agents on or off, starting with the next update. With voice open, announcements
  /// wait for a pause. Otherwise the delivery setting applies. This never ends a call or changes a timer.
  /// Reported as [`SessionEvent::Watch`]. Watch always starts off.
  pub async fn set_watch(&self, on: bool) {
    self.request(Command::Watch(on)).await;
  }

  /// Mutes or unmutes the microphone.
  pub async fn set_muted(&self, muted: bool) {
    self.request(Command::Muted(muted)).await;
  }

  /// Sends a typed user turn to the open session.
  pub async fn send_text(&self, text: String) {
    self.request(Command::Text(text)).await;
  }

  /// Submits a silent turn without opening a microphone. Success means the actor accepted the turn, not that
  /// its work is done. Watch [`Self::chat_state`] for the answer or an error.
  pub async fn chat(&self, text: String, surface: Surface) -> Result<(), String> {
    self.submit_chat(text, Some(surface), None).await
  }

  /// Submits a silent turn like [`Self::chat`], but waits for that turn's final answer or error.
  pub async fn ask(&self, text: String) -> Result<String, String> {
    let (reply, result) = oneshot::channel();
    self.submit_chat(text, None, Some(reply)).await?;
    result.await.map_err(|_| "Noberro stopped.".to_owned())?
  }

  async fn submit_chat(&self, text: String, surface: Option<Surface>, answer: Option<ChatReply>) -> Result<(), String> {
    if text.trim().is_empty() {
      return Err("Enter a message.".to_owned());
    }
    if text.len() > CHAT_TEXT_BYTES {
      return Err(format!("Messages can contain up to {CHAT_TEXT_BYTES} bytes."));
    }
    let (reply, result) = oneshot::channel();
    self.request(Command::Chat(text, surface, reply, answer)).await;
    result.await.map_err(|_| "Noberro stopped.".to_owned())?
  }

  /// The shared transcript and typed turn status. A slow reader always gets the latest complete view.
  pub fn chat_state(&self) -> watch::Receiver<ChatState> {
    self.chat.clone()
  }

  /// What the model holds of the conversation, as Markdown for a person to read: the instructions as last given to
  /// the provider and the running record of what was said and done. With no conversation open, what a new one would
  /// carry over.
  pub async fn context(&self) -> String {
    let (reply, text) = oneshot::channel();
    self.request(Command::Context(reply)).await;
    text.await.unwrap_or_default()
  }

  /// Starts over with nothing carried over: drops the running record and the memory of earlier conversations
  /// without compacting anything. An open conversation reopens empty.
  pub async fn reset_context(&self) {
    self.request(Command::ResetContext).await;
  }

  /// Pause monitoring and release audio in the background. Accepted chat turns and timers continue.
  pub async fn set_foreground(&self, foreground: bool) {
    self.request(Command::Foreground(foreground)).await;
  }

  /// Provider changes reopen the session and audio changes reopen audio. Tools update in place. If the tools
  /// change the Live voice prompt, the connection also resumes with the new prompt at the next quiet pause.
  pub async fn reload(&self, config: ResolvedProfile) {
    self.request(Command::Reload(Box::new(config))).await;
  }

  /// Re-read connector credentials even when the saved definitions have not changed.
  pub async fn refresh_tools(&self) {
    self.request(Command::RefreshTools).await;
  }

  /// Ends everything: the session, Watch, audio, and tool connections. Returns once they are closed.
  pub async fn shutdown(&self) {
    self.request(Command::Shutdown).await;
  }
}

/// Builds a [`Session`].
pub struct SessionBuilder {
  config: ResolvedProfile,
  foreground: bool,
  writer: Option<crate::writer::WriterRole>,
  secrets: Arc<dyn Secrets>,
  audio: Option<AudioOpener>,
  providers: Arc<dyn ProviderFactory>,
  sources: Option<Arc<dyn SourceFactory>>,
  history: Option<PathBuf>,
}

impl SessionBuilder {
  fn new(config: ResolvedProfile, secrets: Arc<dyn Secrets>) -> Self {
    Self {
      config,
      foreground: true,
      writer: None,
      secrets,
      audio: None,
      providers: Arc::new(BuiltinProviders),
      sources: None,
      history: None,
    }
  }

  /// Start without opening even a keep-ready microphone for a background profile.
  #[must_use]
  pub const fn foreground(mut self, foreground: bool) -> Self {
    self.foreground = foreground;
    self
  }

  pub(crate) fn writer(mut self, role: crate::writer::WriterRole) -> Self {
    self.writer = Some(role);
    self
  }

  /// Restore recent turns at startup and save completed lines to this file. The desktop app owns the file;
  /// other sessions (including one-shot CLI commands) keep their own transcript in memory.
  #[must_use]
  pub fn history(mut self, path: PathBuf) -> Self {
    self.history = Some(path);
    self
  }

  /// Opens audio through the audio crate's factory. Without audio the session runs on typed turns only.
  #[must_use]
  pub fn audio(self, factory: AudioFactory) -> Self {
    self.audio_opener(audio::opener(factory))
  }

  /// Opens audio through any [`crate::audio::AudioDevice`].
  #[must_use]
  pub fn audio_opener(mut self, opener: AudioOpener) -> Self {
    self.audio = Some(opener);
    self
  }

  /// Opens conversations through `providers`.
  #[must_use]
  pub fn providers(mut self, providers: Arc<dyn ProviderFactory>) -> Self {
    self.providers = providers;
    self
  }

  /// Builds tool sources through `sources` instead of [`DefaultSources`] over the providers.
  #[must_use]
  pub fn sources(mut self, sources: Arc<dyn SourceFactory>) -> Self {
    self.sources = Some(sources);
    self
  }

  /// The tool sources: the ones given, else [`DefaultSources`] over the providers.
  fn source_factory(&self) -> Arc<dyn SourceFactory> {
    self
      .sources
      .clone()
      .unwrap_or_else(|| Arc::new(DefaultSources::new(self.providers.clone())))
  }

  /// Starts the session task. Needs a tokio runtime.
  pub fn spawn(mut self) -> Session {
    let (commands, receiver) = mpsc::unbounded_channel();
    let (events, _) = broadcast::channel(1_024);
    let (phase_tx, phase) = watch::channel(Phase::Idle);
    let (history, chat) = history::History::new(self.history.take());
    let private = self.writer.is_some();
    let actor = actor::Actor::new(self, events.clone(), phase_tx, history);
    tokio::spawn(crate::logging::session_task(private, actor.run(receiver)));
    Session {
      commands,
      events,
      phase,
      chat,
    }
  }
}
