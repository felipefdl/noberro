//! The session task. Every state change happens here, one message at a time; timers and slow work run as tasks
//! that report back with the generation they belong to, so late reports from an ended session are dropped.

mod chat;
mod follows;
mod notifications;
mod resolve;
mod timers;
mod updates;
mod workspace;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;

use super::{Command, Phase, Role, SessionBuilder, SessionEvent, Surface, ToolState, TranscriptLine, Usage};
use crate::audio::{AudioDevice, AudioOpener, Pcm};
use crate::config::ResolvedProfile;
use crate::herdr_app::{self, HerdrApp};
use crate::prompts::{self, shorten};
use crate::provider::{
  Delegation, FunctionSpec, ProviderEvent, ProviderFactory, ProviderTool, SessionSetup, TextProvider, ToolUpdate,
  VoiceProvider,
};
use crate::secrets::{Secrets, keys};
use crate::tools::{CallResult, Mention, Registry, SourceFactory, SourceStatus, ToolSource, Update, hosted_tools};
use crate::util::Task;

use super::digests::{self, Digests};
use super::history::History;
use super::memory::{HISTORY_CHARS, Memory};
use super::rest::{self, Feed};
use super::speech::Speech;
use super::usage::Meter;
use chat::ChatTurn;

/// How often an open conversation reports what it has taken ([`SessionEvent::Usage`]).
const USAGE_EVERY: Duration = Duration::from_secs(1);
/// How long a function call may run before the model gets the deferred placeholder.
const TOOL_DEADLINE: Duration = Duration::from_secs(6);
/// The screen look answers a direct question, so its first reply should be the real one: a "still looking"
/// placeholder followed by the answer reads as a bad first answer. It gets longer before it is deferred.
const LOOK_DEADLINE: Duration = Duration::from_secs(25);
/// How long reconnecting may take before the session gives up.
const RECONNECT_WINDOW: Duration = Duration::from_secs(90);
/// Waits between reconnect attempts; the last repeats.
const RECONNECT_DELAYS: [Duration; 5] = [
  Duration::from_secs(1),
  Duration::from_secs(2),
  Duration::from_secs(4),
  Duration::from_secs(8),
  Duration::from_secs(15),
];
/// How long a voice connection may take to become ready.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one watch call holds.
const WATCH_WAIT: Duration = Duration::from_secs(25);
/// How long one watch call may take in all.
const WATCH_TIMEOUT: Duration = Duration::from_secs(40);
const WATCH_BACKOFF_START: Duration = Duration::from_secs(5);
const WATCH_BACKOFF_MAX: Duration = Duration::from_secs(60);
/// Most characters of one tool output sent to the model.
/// How often the heard part of an answer is reported while it plays.
const SPEECH_TICK: Duration = Duration::from_millis(100);
/// How often that position is logged (debug).
const SPEECH_LOG_EVERY: Duration = Duration::from_millis(500);
/// How long the conversation must have been silent before it reopens for changed voice settings.
const REOPEN_QUIET: Duration = Duration::from_secs(3);
const MAX_OUTPUT: usize = 16_000;
const LEVELS_EVERY: Duration = Duration::from_millis(50);
/// Longest wait for a farewell to finish playing before the conversation ends.
const FAREWELL_DRAIN: Duration = Duration::from_secs(6);
/// Longest wait for `end_conversation`'s turn to finish before the conversation ends anyway.
const FAREWELL_LIMIT: Duration = Duration::from_secs(10);
/// Longest wait for an unsolicited reply to finish playing.
const REPLY_DRAIN: Duration = Duration::from_secs(60);
/// How much longer than its limit a wait for playback lasts while queued audio is still unheard (a stalled output).
const PLAYOUT_CAP: Duration = Duration::from_secs(180);
/// Playback counts as finished after this long below `QUIET_LEVEL`.
const QUIET_FOR: Duration = Duration::from_millis(700);
const QUIET_LEVEL: f32 = 0.02;
/// While the backend works, the phase becomes thinking after the output has been quiet this long.
const WORK_QUIET: Duration = Duration::from_millis(400);
const DRAIN_POLL: Duration = Duration::from_millis(50);
/// An update waits for this long without speech from either side before it is told in an open session.
const UPDATE_PAUSE: Duration = Duration::from_secs(6);
/// While watching, how long an error stays shown before the phase goes back to watching.
const WATCH_ERROR_HOLD: Duration = Duration::from_secs(5);
/// How often waiting news looks again while the conversation is busy.
const UPDATE_POLL: Duration = Duration::from_millis(500);
/// Longest wait, as a session opens, for the agents that exist (to drop the digests of agents that are gone).
const LIVE_AGENTS_WAIT: Duration = Duration::from_secs(2);
/// Longest wait for the agent in front to resolve when a turn starts; past it nothing changes and the next turn tries
/// again.
const FRONT_RESOLVE_WAIT: Duration = Duration::from_secs(1);
/// How long an open conversation must have been quiet before its connection rests.
const REST_AFTER: Duration = Duration::from_secs(20);
/// How often a conversation that is busy is looked at again before its connection rests.
const REST_POLL: Duration = Duration::from_secs(1);

enum Internal {
  Prepared {
    revision: u64,
    prepared: Prepared,
  },
  Provider {
    connection: u64,
    event: ProviderEvent,
  },
  ToolDone {
    generation: u64,
    call_id: String,
    result: CallResult,
  },
  ToolDeadline {
    generation: u64,
    call_id: String,
  },
  ChatTimeout {
    generation: u64,
  },
  ReconnectDue {
    generation: u64,
  },
  ConnectTimeout {
    connection: u64,
  },
  ErrorShown {
    generation: u64,
  },
  /// What the assistant said on its own (a button, Watch's announcement) has played.
  Played {
    generation: u64,
  },
  EndNow {
    generation: u64,
  },
  UpdatesDue {
    generation: u64,
  },
  Updates {
    source: Arc<str>,
    updates: Vec<Update>,
  },
  Timer(timers::Event),
  Follow(follows::Event),
  SpeechTick,
  WorkTick,
  /// Time to report what the open conversation has taken.
  UsageTick {
    generation: u64,
  },
  ReopenCheck {
    generation: u64,
  },
  Compacted {
    token: u64,
    result: Result<String, String>,
    covered: usize,
  },
  /// Report reads and reviews belong to the shared conversation, not a voice connection.
  Workspace(workspace::Event),
  /// The microphone carried sound (a non-zero sample), reported at most once a second.
  Heard,
  /// The microphone of the audio opened `audio`-th ended: the device closed itself (the opener switched to another).
  AudioEnded {
    audio: u64,
  },
  /// The quiet before a rest may be over.
  RestCheck {
    generation: u64,
  },
  /// The window focused this agent for the app (`auto_focus`).
  Focused(String),
  /// What the prompt states as current was read again, for the tool list of `revision`.
  Refreshed {
    generation: u64,
    revision: u64,
    facts: Facts,
  },
  /// A step of the check of the agent in front ended.
  Front {
    generation: u64,
    step: FrontStep,
  },
}

/// A step of the check of the agent in front.
enum FrontStep {
  /// What the window answered (`Err` when it did not, which says nothing about what is in front). A baseline is
  /// already in the prompt or is the agent the model just started.
  Read {
    front: Result<Option<String>, oneshot::error::RecvError>,
    baseline: bool,
  },
  /// The agent in front resolved, or `None` when it took longer than [`FRONT_RESOLVE_WAIT`].
  Resolved {
    handle: String,
    result: Option<Result<Mention, String>>,
  },
}

struct Prepared {
  registry: Registry,
  facts: Facts,
  statuses: Vec<SourceStatus>,
}

/// What the prompt states as current.
#[derive(Default)]
struct Facts {
  /// The sources' guidance, with the projects that have agents and the agent in front.
  guidance: String,
  /// Agents whose report context may be kept, excluding ignored agents.
  live: Option<Vec<Mention>>,
  /// An explicit timer can still target an agent excluded from automatic checks.
  timed: Option<Vec<Mention>>,
}

impl Facts {
  async fn read(registry: &Registry, prune: bool, timers: bool) -> Self {
    let live = async {
      if !prune || !registry.offers("check_agents") {
        return None;
      }
      tokio::time::timeout(LIVE_AGENTS_WAIT, registry.agents_for_reports())
        .await
        .ok()
        .flatten()?
        .ok()
    };
    let timed = async {
      if !timers || !registry.offers("check_agents") {
        return None;
      }
      let agents = tokio::time::timeout(LIVE_AGENTS_WAIT, registry.agents_now()).await;
      agents.ok().flatten()?.ok()
    };
    let (guidance, live, timed) = tokio::join!(registry.guidance(), live, timed);
    Self { guidance, live, timed }
  }
}

struct ToolRun {
  name: String,
  arguments: String,
  /// Answered with the placeholder; the result goes out as a follow-up.
  background: bool,
  _task: Task,
  deadline: Option<Task>,
}

/// The provider connection resting while nobody speaks ([`crate::provider::ProviderInfo::rests`]).
#[derive(Default)]
struct Rest {
  /// When the conversation was last not quiet.
  stirred: Option<Instant>,
  /// Looks again once the quiet may have lasted [`REST_AFTER`].
  check: Option<Task>,
  state: RestState,
}

#[derive(Default)]
enum RestState {
  #[default]
  Awake,
  /// Disconnected for quiet; the microphone is held.
  Resting,
  /// Connecting again.
  Waking,
}

struct Reconnect {
  started: Instant,
  reason: String,
  attempt: usize,
  /// The backoff sleep.
  timer: Option<Task>,
}

/// Who opened the session.
#[derive(PartialEq, Eq)]
enum Opener {
  /// The person (talk, toggle).
  Person,
  /// The same conversation opened again with the provider (changed voice settings, a reset context).
  Reopen,
  /// Watch, to announce updates.
  Watch,
  /// An accepted button request, including while waiting for a typed turn.
  Button(String),
}

/// News ready to tell the person: one entry per agent for a followed agent's turn end, and one for a timer's answer.
struct Held {
  /// The watcher that supplied it. A removed source's news cannot pass to a different set of tools.
  source: Arc<str>,
  agent: Option<Mention>,
  /// The whole account: the chat line, the notification body and the item the voice model relays.
  text: String,
  /// The answer to a scheduled check.
  timer: bool,
  /// Its agent had a follow of its own when the review landed, so the news does not depend on Watch.
  own: bool,
}

impl Held {
  fn address(&self) -> Option<&str> {
    self.agent.as_ref().map(|agent| agent.address.as_str())
  }
}

/// What the open session is for and what happened in it so far. Reset by every start and teardown.
#[derive(Default)]
#[expect(
  clippy::struct_excessive_bools,
  reason = "independent facts about one session, each read on its own"
)]
struct Turns {
  opened_by_watch: bool,
  /// Used only until the provider opens, even when a reload replaces the first listing.
  opening_key: String,
  /// The installed tool set, not a pending reload. Watch can change without listing the sources again.
  offered: prompts::Offered,
  guidance: String,
  hosted: Vec<ProviderTool>,
  /// Voice settings belong to the open provider until a scheduled reopen actually happens.
  default_backend: Option<&'static str>,
  language_hint: Option<String>,
  own_instructions: Option<String>,
  /// The delegating voice prompt sent at the last connect, and its replacement for the next connect, if different.
  connected_voice: Option<String>,
  pending_voice: Option<String>,
  /// A settings change needs a new provider, even if a reconnect picks up the pending voice prompt first.
  reopen_settings: bool,
  /// The memory was compacted since the provider's instructions last carried it.
  memory_changed: bool,
  /// The assistant said something.
  assistant_spoke: bool,
  /// A button reply is in progress, so the connection cannot rest.
  button_pending: bool,
  /// Instruction accepted before the provider was ready.
  button_queued: Option<String>,
  /// The assistant speaks on its own (a button, Watch's announcement), until that has played or the person joins in.
  /// The microphone stays open throughout.
  speaking_alone: bool,
  /// Updates sent in Watch's announcement and not yet told: back to the queue if the session fails first.
  announcing: Vec<Held>,
  /// `end_conversation` was called.
  ending: bool,
  /// Waits for playback to finish, or for the end after a button reply.
  finish: Option<Task>,
  /// Ends the conversation if `end_conversation`'s turn never finishes.
  end_fallback: Option<Task>,
  /// Speech was detected or an utterance admitted, and it has not ended, been ignored or been cut off by mute.
  user_speaking: bool,
  /// Speech detection stopped the playback, and nothing has played since.
  output_cut: bool,
  /// The assistant's response is streaming.
  assistant_turn_open: bool,
  /// Delivers waiting news at the next pause.
  update_timer: Option<Task>,
  /// The handle of the agent the model was last told is in front in the Herdr window, or that Noberro put in front.
  front_told: Option<String>,
  /// Only a change the person made warrants a note to the model.
  front_moved: bool,
  /// Speech was detected and is neither accepted nor ignored yet; whether the model was told of a move since then.
  onset_moved: Option<bool>,
  /// The check of the agent in front in flight (reading it, then resolving it), if any.
  front_check: Option<Task>,
  /// A new request arrived during an earlier read. Refresh the hint when that read finishes.
  front_again: bool,
  /// Reading the prompt's facts again after the connection came back ([`Actor::refresh_facts`]).
  refresh: Option<Task>,
  /// The deadline of a voice connection that is not ready yet, whatever the phase shows meanwhile.
  handshake: Option<Task>,
  /// The connection resting while nobody speaks.
  rest: Rest,
  /// What the conversation has taken so far.
  meter: Meter,
  /// The session's instructions without the memory sections.
  base: String,
  /// Line reserved for speech whose words can arrive after the answer or its calls.
  awaited_line: Option<u64>,
}

/// What the Herdr window shows for an answer line.
struct Showing {
  line: u64,
  /// An answer about several agents: how the voice names them. The window follows it to each.
  names: Option<herdr_app::Names>,
  reached: Option<herdr_app::Reach>,
}

struct Audio {
  /// Which opening of audio this is, so the end of an earlier one's microphone is told apart.
  id: u64,
  device: Arc<dyn AudioDevice>,
  _mic: Task,
  _levels: Task,
}

struct Watch {
  _task: Task,
}

/// What a model behind the voice model is doing ([`ProviderEvent::Working`]), for a provider whose voice delegates.
#[derive(Default)]
struct BackendWork {
  /// It is at work.
  working: bool,
  /// Ticks while the work lasts, to show it once the voice goes quiet.
  tick: Option<Task>,
  /// Since when the output has been quiet during the work.
  quiet: Option<Instant>,
}

struct OpenLine {
  id: u64,
  text: String,
  /// Playback was cut while the words were still arriving.
  heard: Option<usize>,
}

/// Only the conversation in front owns audio. Monitoring is independent of that ownership.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Presence {
  Foreground,
  Background,
}

impl Presence {
  const fn new(foreground: bool) -> Self {
    if foreground { Self::Foreground } else { Self::Background }
  }
}

pub(super) struct Actor {
  config: ResolvedProfile,
  presence: Presence,
  writer: Option<crate::writer::WriterRole>,
  secrets: Arc<dyn Secrets>,
  audio_opener: Option<AudioOpener>,
  providers: Arc<dyn ProviderFactory>,
  sources: Arc<dyn SourceFactory>,
  registry: Registry,
  events: broadcast::Sender<SessionEvent>,
  phase_tx: watch::Sender<Phase>,
  internal: mpsc::UnboundedSender<Internal>,
  internal_rx: Option<mpsc::UnboundedReceiver<Internal>>,
  /// Bumped on every start and teardown so late reports from an old session are dropped.
  generation: u64,
  /// Bumped on every connect so events from a replaced connection are dropped.
  connection: u64,
  /// Independent of a typed turn borrowing the provider slot while voice rests.
  voice_surface: Surface,
  provider: Option<Arc<dyn VoiceProvider>>,
  /// Where the microphone goes.
  feed: watch::Sender<Feed>,
  audio: Option<Audio>,
  /// Audio opened so far; the id of the latest [`Audio`].
  audio_opened: u64,
  muted: bool,
  forwarder: Option<Task>,
  /// One listing at a time for startup, idle watchers, and live settings changes.
  tool_revision: u64,
  tool_sync: Option<Task>,
  tools: HashMap<String, ToolRun>,
  reconnect: Option<Reconnect>,
  watches: HashMap<Arc<str>, Watch>,
  /// Checks belong to the conversation, not to the connection or the current turn.
  timers: timers::Timers,
  /// News ready to tell, until it is delivered.
  pending: Vec<Held>,
  /// The agents this conversation follows and what the person was told about each.
  follows: follows::Follows,
  /// Include all agents in announcements and idle alerts. Never saved.
  watch: bool,
  /// Returns an error shown while watching to the watching phase.
  error_hold: Option<Task>,
  /// The Herdr window, while `[herdr_app]` is enabled.
  herdr: Option<HerdrApp>,
  /// The agents this turn's tool results were about, in order, without repeats.
  turn_about: Vec<Mention>,
  /// What the window shows for an answer line.
  showing: Option<Showing>,
  /// Waits for a quiet moment to apply voice settings or a start-only voice prompt.
  reopen: Option<Task>,
  /// Samples of assistant audio received since the last response ended, for the log.
  answer_samples: u64,
  /// The speaking speed of the open conversation, which paces the captions while its audio arrives.
  speed: crate::config::Speed,
  /// The answer being spoken, for the panel's text.
  speech: Speech,
  /// Reports how much of `speech` has been heard while it plays.
  speech_tick: Option<Task>,
  speech_logged: Option<Instant>,
  /// The work of a model behind the voice model.
  work: BackendWork,
  /// The memory of earlier conversations and the running session's transcript.
  memory: Memory,
  history: History,
  /// A single silent turn, with the voice provider parked until the answer is complete.
  chat: Option<ChatTurn>,
  /// Compacts ended transcripts into the memory; dropped (cancelled) when a session starts first.
  compaction: Option<Task>,
  compaction_token: u64,
  /// The assistant line still streaming.
  open_line: Option<OpenLine>,
  next_line: u64,
  turns: Turns,
  /// When either side last spoke (or the session became ready).
  last_speech: Instant,
  /// The shared workspace snapshot and the tasks refreshing it, even while voice is off.
  digests: Digests,
  background: workspace::Background,
}

impl Actor {
  pub(super) fn new(
    builder: SessionBuilder,
    events: broadcast::Sender<SessionEvent>,
    phase_tx: watch::Sender<Phase>,
    history: History,
  ) -> Self {
    let (internal, internal_rx) = mpsc::unbounded_channel();
    let (feed, _) = watch::channel(Feed::default());
    let sources = builder.source_factory();
    Self {
      config: builder.config,
      presence: Presence::new(builder.foreground),
      writer: builder.writer,
      secrets: builder.secrets,
      audio_opener: builder.audio,
      providers: builder.providers,
      sources,
      registry: Registry::new(),
      events,
      phase_tx,
      internal,
      internal_rx: Some(internal_rx),
      generation: 0,
      connection: 0,
      voice_surface: Surface::Computer,
      provider: None,
      feed,
      audio: None,
      audio_opened: 0,
      muted: false,
      forwarder: None,
      tool_revision: 0,
      tool_sync: None,
      tools: HashMap::new(),
      reconnect: None,
      watches: HashMap::new(),
      timers: timers::Timers::default(),
      pending: Vec::new(),
      follows: follows::Follows::default(),
      watch: false,
      error_hold: None,
      reopen: None,
      herdr: None,
      turn_about: Vec::new(),
      showing: None,
      speech: Speech::default(),
      speed: crate::config::Speed::NORMAL,
      answer_samples: 0,
      speech_tick: None,
      speech_logged: None,
      work: BackendWork::default(),
      memory: Memory::default(),
      history,
      chat: None,
      compaction: None,
      compaction_token: 0,
      open_line: None,
      next_line: 0,
      turns: Turns::default(),
      last_speech: Instant::now(),
      digests: Digests::default(),
      background: workspace::Background::default(),
    }
  }

  pub(super) async fn run(mut self, mut commands: mpsc::UnboundedReceiver<(Command, oneshot::Sender<()>)>) {
    let Some(mut internal) = self.internal_rx.take() else {
      return;
    };
    self.next_line = self.history.restore(&mut self.memory).await;
    self.sync_tools();
    self.keep_ready();
    loop {
      tokio::select! {
        command = commands.recv() => match command {
          Some((Command::Shutdown, ack)) => {
            self.shutdown().await;
            let _ = ack.send(());
            return;
          }
          Some((Command::ResetContext, ack)) => {
            self.reset_context();
            self.history.flush().await;
            let _ = ack.send(());
          }
          Some((command, ack)) => {
            self.command(command);
            self.roll_record();
            let _ = ack.send(());
          }
          None => {
            self.shutdown().await;
            return;
          }
        },
        Some(message) = internal.recv() => {
          self.internal(message);
          self.roll_record();
        }
      }
    }
  }

  fn command(&mut self, command: Command) {
    match command {
      Command::Talk(surface) => {
        if self.phase().is_active() {
          self.change_surface(surface);
          self.join_in();
        } else {
          self.start(Opener::Person, surface);
        }
      }
      Command::TalkAbout(update) => self.talk_about(&update),
      Command::Stop => self.stop(),
      Command::Toggle => {
        if self.phase().is_active() {
          self.stop();
        } else {
          self.start(Opener::Person, Surface::Computer);
        }
      }
      Command::Button(id, surface, reply) => {
        let _ = reply.send(self.run_button(&id, surface));
      }
      Command::Watch(on) if self.config.profile.herdr.enabled => self.set_watch(on),
      Command::Foreground(foreground) => self.set_foreground(foreground),
      Command::Muted(muted) => {
        if self.muted != muted {
          self.emit(SessionEvent::Muted(muted));
          if muted && std::mem::take(&mut self.turns.user_speaking) {
            // Without more audio the provider may never report the end of this speech.
            self.last_speech = Instant::now();
          }
          if let Some(provider) = &self.provider {
            provider.set_muted(muted);
          }
        }
        self.muted = muted;
        if !muted && self.turns.speaking_alone {
          self.join_in();
        }
        self.apply_mute();
      }
      Command::Text(text) => self.send_text(&text),
      Command::Chat(text, surface, reply, answer) => {
        let _ = reply.send(self.begin_chat(text, surface, answer));
      }
      Command::Context(reply) => {
        let _ = reply.send(self.context());
      }
      Command::Reload(config) => self.reload(*config),
      Command::RefreshTools => self.sync_tools(),
      Command::Watch(_) | Command::ResetContext | Command::Shutdown => {}
    }
  }

  fn internal(&mut self, message: Internal) {
    match message {
      Internal::Prepared { revision, prepared } => self.prepared(revision, prepared),
      Internal::Provider { connection, event } => {
        if connection == self.connection && self.provider.is_some() {
          self.provider_event(event);
        }
      }
      Internal::Heard => self.heard(),
      Internal::AudioEnded { audio } => self.audio_ended(audio),
      Internal::RestCheck { generation } => self.rest_check(generation),
      Internal::ToolDone {
        generation,
        call_id,
        result,
      } => {
        if generation == self.generation {
          self.complete_tool(&call_id, &result);
        }
      }
      Internal::ToolDeadline { generation, call_id } => {
        if generation == self.generation {
          self.defer_tool(&call_id);
        }
      }
      Internal::ChatTimeout { generation } => {
        if generation == self.generation {
          self.finish_chat(Some(
            "The reply took too long. Check the agent before repeating a request.".to_owned(),
          ));
        }
      }
      Internal::ReconnectDue { generation } => {
        if generation == self.generation {
          self.attempt_reconnect();
        }
      }
      Internal::ConnectTimeout { connection } => {
        if connection == self.connection && self.turns.handshake.is_some() {
          // The provider may never report the end of a connection that hangs.
          self.drop_connection();
          self.connection_lost(Some(format!(
            "the voice connection was not ready within {} seconds",
            CONNECT_TIMEOUT.as_secs()
          )));
        }
      }
      Internal::ErrorShown { generation } => self.error_shown(generation),
      Internal::Played { generation } => {
        if generation == self.generation {
          self.played();
        }
      }
      Internal::EndNow { generation } => {
        if generation == self.generation && self.turns.ending {
          tracing::info!("conversation ended by the model");
          self.stop();
        }
      }
      Internal::UpdatesDue { generation } => {
        if generation == self.generation {
          self.turns.update_timer = None;
          self.updates_due();
        }
      }
      Internal::Timer(event) => self.timer_event(event),
      Internal::Follow(event) => self.follow_event(event),
      Internal::Updates { source, updates } => {
        if self.current_watch(&source) {
          self.receive_updates(&source, updates);
        }
      }
      Internal::Focused(address) => self.turns.front_told = Some(address),
      Internal::Workspace(event) => self.workspace_event(event),
      Internal::Compacted { token, result, covered } => self.compacted(token, result, covered),
      Internal::SpeechTick => self.speech_tick(),
      Internal::WorkTick => self.work_tick(),
      Internal::ReopenCheck { generation } if generation == self.generation && self.reopen.take().is_some() => {
        self.reopen_when_quiet();
      }
      Internal::ReopenCheck { .. } => {}
      Internal::UsageTick { generation } => {
        if generation == self.generation {
          self.report_usage();
          self.publish_context();
        }
      }
      Internal::Front { generation, step } => self.front_step(generation, step),
      Internal::Refreshed {
        generation,
        revision,
        facts,
      } => {
        if generation == self.generation {
          self.refreshed(revision, facts);
        }
      }
    }
  }

  // MARK: Output

  fn phase(&self) -> Phase {
    self.phase_tx.borrow().clone()
  }

  fn set_phase(&self, phase: Phase) {
    if *self.phase_tx.borrow() == phase {
      return;
    }
    tracing::debug!(?phase, from = ?*self.phase_tx.borrow(), "phase");
    self.phase_tx.send_replace(phase.clone());
    self.emit(SessionEvent::Phase(phase));
  }

  fn emit(&self, event: SessionEvent) {
    if let SessionEvent::Transcript(line) = &event {
      self.history.record(line);
    }
    let _ = self.events.send(event);
  }

  fn notice(&self, text: impl Into<String>) {
    self.emit(SessionEvent::Notice(text.into()));
  }

  fn line(&mut self, role: Role, text: String, is_final: bool) -> u64 {
    self.next_line += 1;
    let id = self.next_line;
    self.emit(SessionEvent::Transcript(TranscriptLine {
      id,
      role,
      text,
      is_final,
    }));
    id
  }

  /// The id of a transcript line about to begin.
  const fn new_line(&mut self) -> u64 {
    self.next_line += 1;
    self.next_line
  }

  /// Records a finished user line in the transcript and the log.
  fn record_user(&mut self, line: u64, text: String) {
    tracing::info!(text, "user");
    if let Some(log) = self.memory.log() {
      log.user(line, &text);
    }
    self.emit(SessionEvent::Transcript(TranscriptLine {
      id: line,
      role: Role::User,
      text,
      is_final: true,
    }));
  }

  /// Finalizes the streaming assistant line (interrupted ones too), records it in the transcript, and returns its
  /// text.
  fn close_open_line(&mut self) -> Option<String> {
    let OpenLine { id, text, heard } = self.open_line.take()?;
    let heard = heard.or_else(|| {
      if self.speech.line != Some(id) {
        return None;
      }
      let leading = text.chars().take_while(|c| c.is_whitespace()).count();
      self.speech.cut_chars().map(|chars| chars.saturating_sub(leading))
    });
    let text = text.trim().to_owned();
    self.emit(SessionEvent::Transcript(TranscriptLine {
      id,
      role: Role::Assistant,
      text: text.clone(),
      is_final: true,
    }));
    if text.is_empty() {
      return None;
    }
    tracing::info!(text, "assistant");
    if let Some(log) = self.memory.log() {
      log.assistant(id, &text);
      if let Some(heard) = heard {
        log.interrupt(id, heard);
      }
    }
    Some(text)
  }

  fn flush_playback(&mut self) {
    self.turns.output_cut = false;
    let Some(device) = self.audio.as_ref().map(|audio| audio.device.clone()) else {
      return;
    };
    // Where the audio stops, the text stops: read the position before the flush moves it past the dropped audio.
    if let Some(playback) = device.playback()
      && !self.speech.finished(playback.played)
    {
      self.speech.cut(playback.played);
      if let Some(id) = self.speech.line {
        let leading = self.speech.text.chars().take_while(|c| c.is_whitespace()).count();
        let heard = self.speech.revealed(playback.played).saturating_sub(leading);
        if let Some(line) = self.open_line.as_mut().filter(|line| line.id == id) {
          line.heard = Some(heard);
        } else if let Some(log) = self.memory.log() {
          log.interrupt(id, heard);
        }
      }
    }
    device.flush();
    self.speech_tick();
    self.end_showing();
  }

  /// Whether assistant audio is still playing: queued audio not yet heard, or sound at the output.
  fn playing(&self) -> bool {
    self.audio.as_ref().is_some_and(|audio| {
      audio.device.levels().output > QUIET_LEVEL
        || audio
          .device
          .playback()
          .is_some_and(|playback| playback.played < playback.queued)
    })
  }

  /// Where playback is, when the audio can tell.
  fn playback(&self) -> Option<crate::audio::Playback> {
    self.audio.as_ref().and_then(|audio| audio.device.playback())
  }

  /// Starts following a new answer when the last one is over.
  fn next_speech(&mut self) {
    if self.speech.over() || (self.speech.line.is_none() && self.speech.text.is_empty() && !self.speech.has_audio()) {
      self.speech = Speech::paced(self.speed);
    }
  }

  /// Reports how much of the answer has been heard, and keeps ticking until it is all heard or cut.
  fn speech_tick(&mut self) {
    let Some(playback) = self.playback() else {
      self.speech_tick = None;
      return;
    };
    if let Some(line) = self.speech.line {
      self.report_spoken(line, playback.played);
    } else if !self.speech.has_audio() {
      return;
    }
    if self.speech.finished(playback.played) {
      // The provider can finish well before the device plays the last word, even without a transcript.
      if self.speech_tick.take().is_some() && self.speech.has_audio() {
        self.last_speech = Instant::now();
      }
      if self
        .showing
        .as_ref()
        .is_some_and(|showing| Some(showing.line) == self.speech.line)
      {
        self.end_showing();
      }
      return;
    }
    if self.speech_tick.is_none() {
      let internal = self.internal.clone();
      self.speech_tick = Some(Task::spawn(async move {
        let mut every = tokio::time::interval(SPEECH_TICK);
        loop {
          every.tick().await;
          if internal.send(Internal::SpeechTick).is_err() {
            return;
          }
        }
      }));
    }
  }

  fn report_spoken(&mut self, line: u64, played: u64) {
    let chars = self.speech.revealed(played);
    if self.speech.shown != Some(chars) {
      self.speech.shown = Some(chars);
      self.emit(SessionEvent::Spoken { line, chars });
      self.advance_showing(line, chars);
    }
    if self.speech_logged.is_none_or(|at| at.elapsed() >= SPEECH_LOG_EVERY) {
      self.speech_logged = Some(Instant::now());
      let (heard_ms, audio_ms) = self.speech.timing_ms(played);
      tracing::debug!(
        heard_ms,
        audio_ms,
        chars,
        of = self.speech.text.chars().count(),
        "spoken position"
      );
    }
  }

  /// The backend, or the model itself, calls a function.
  fn function_call(&mut self, call_id: String, name: String, arguments: String) {
    self.close_open_line();
    if self.writer.is_none() {
      tracing::info!(%name, arguments = prompts::compact_arguments(&arguments).as_deref().unwrap_or(""), "function call");
      tracing::debug!(%name, %call_id, %arguments, "function call in full");
    }
    if name == prompts::END_CONVERSATION && self.chat.is_some() {
      self.send_output(call_id, format!("Error: unknown tool {name}."));
    } else if name == prompts::END_CONVERSATION {
      self.end_conversation(call_id, &arguments);
    } else if self.writer.is_some() {
      // Only the draft registry is reachable here, even if the provider invents a session control.
      self.execute_function(call_id, name, arguments);
    } else if !self.turns.offered.watch && matches!(name.as_str(), prompts::TURN_ON_WATCH | prompts::TURN_OFF_WATCH) {
      // The provider may finish a request made before the last watcher was removed.
      self.send_output(call_id, format!("Error: unknown tool {name}."));
    } else if name == prompts::TURN_ON_WATCH {
      self.watch_tool(call_id, &arguments, true);
    } else if name == prompts::TURN_OFF_WATCH {
      self.watch_tool(call_id, &arguments, false);
    } else if matches!(name.as_str(), prompts::SET_TIMER | prompts::CANCEL_TIMER) {
      self.timer_tool(resolve::Asked {
        call_id,
        name,
        arguments,
      });
    } else if matches!(name.as_str(), prompts::FOLLOW_AGENT | prompts::UNFOLLOW_AGENT) {
      self.follow_tool(resolve::Asked {
        call_id,
        name,
        arguments,
      });
    } else {
      self.execute_function(call_id, name, arguments);
    }
  }

  /// A late transcript fills the line reserved at speech onset without starting another turn.
  fn user_transcript(&mut self, text: &str) {
    let text = text.trim();
    if text.is_empty() {
      return;
    }
    let line = self.turns.awaited_line.take().unwrap_or_else(|| {
      self.join_in();
      self.last_speech = Instant::now();
      self.new_line()
    });
    self.record_user(line, text.to_owned());
  }

  /// The backend started or finished work. While it works and the voice is quiet the session shows it as
  /// thinking: the voice model may say one line and then nothing until the result.
  fn backend_work(&mut self, working: bool) {
    self.work.working = working;
    self.work.quiet = None;
    tracing::debug!(working, phase = ?self.phase(), "backend work");
    if !working {
      self.work.tick = None;
      return;
    }
    if self.phase() == Phase::Listening {
      self.set_phase(Phase::Thinking);
    }
    if self.work.tick.is_none() {
      let internal = self.internal.clone();
      self.work.tick = Some(Task::spawn(async move {
        let mut every = tokio::time::interval(SPEECH_TICK);
        loop {
          every.tick().await;
          if internal.send(Internal::WorkTick).is_err() {
            return;
          }
        }
      }));
    }
  }

  /// While the backend works: once nothing has been heard from the output for [`WORK_QUIET`], the phase is
  /// thinking, not speaking or listening.
  fn work_tick(&mut self) {
    if !self.work.working {
      self.work.tick = None;
      return;
    }
    // The device's meter when there is one; else the turn state.
    let sounding = self
      .audio
      .as_ref()
      .is_some_and(|audio| audio.device.levels().output > QUIET_LEVEL);
    if sounding {
      self.work.quiet = None;
      return;
    }
    let quiet_for = self.work.quiet.get_or_insert_with(Instant::now).elapsed();
    if quiet_for >= WORK_QUIET
      && matches!(self.phase(), Phase::Speaking | Phase::Listening)
      && !self.turns.user_speaking
    {
      tracing::debug!(from = ?self.phase(), "the voice is quiet and the backend is at work: thinking");
      self.set_phase(Phase::Thinking);
    }
  }

  // MARK: Lifecycle

  fn api_key(&self) -> Option<String> {
    self
      .secrets
      .get(&keys::api_key(&self.config.profile.provider))
      .map(|key| key.trim().to_owned())
      .filter(|key| !key.is_empty())
  }

  fn start(&mut self, opener: Opener, surface: Surface) {
    if self.presence == Presence::Background || self.phase().is_active() {
      return;
    }
    tracing::info!(?surface, "voice starts");
    self.voice_surface = surface;
    if self.chat.is_some() {
      self.queue_voice(opener);
      return;
    }
    self.begin_voice(opener);
  }

  fn begin_record(&mut self) {
    self.renew_record();
    if self.memory.log().is_none() {
      self.memory.begin();
    }
  }

  /// A running conversation nobody added to for long ([`Memory::lapsed`]) ends, and another begins: its old lines
  /// leave the prompt. Work the person assigned can still be running, so its requests stay.
  fn renew_record(&mut self) {
    if !self.memory.lapsed() {
      return;
    }
    tracing::info!("the conversation was quiet for long; its old lines leave the prompt");
    self.digests.forget_conversation();
    if self.memory.end() && self.compaction.is_none() {
      self.compact();
    }
    self.memory.begin();
  }

  fn begin_voice(&mut self, opener: Opener) {
    let Some(api_key) = self.api_key() else {
      let provider = &self.config.profile.provider;
      self.feed.send_modify(Feed::detach);
      if !self.config.audio.keep_ready {
        self.audio = None;
      }
      self.show_error(format!(
        "Add your {provider} API key with `noberro key set {provider}`."
      ));
      return;
    };
    self.generation += 1;
    self.error_hold = None;
    self.sync_herdr_app();
    if opener == Opener::Reopen {
      self.begin_record();
    } else {
      if self.compaction.take().is_some() {
        tracing::info!("a session started before the memory was compacted; compacting after this one");
      }
      // Typed turns and silent updates since the last hangup now belong in the opening prompt.
      self.memory.end();
      self.memory.begin();
    }
    // The start cue invites speech. Hold the mic even through tool discovery and the first handshake.
    self.feed.send_modify(|feed| feed.hold = true);
    self.set_phase(Phase::Connecting);
    self.open_line = None;
    let play_tone = opener == Opener::Person;
    self.turns = Turns {
      opened_by_watch: opener == Opener::Watch,
      opening_key: api_key,
      speaking_alone: matches!(opener, Opener::Button(_) | Opener::Watch),
      button_queued: match opener {
        Opener::Button(instruction) => Some(instruction),
        _ => None,
      },
      ..Turns::default()
    };
    self.check_front(true);
    self.open_meter();
    if let Err(error) = self.ensure_audio() {
      self.teardown(Phase::Error(format!("Audio unavailable: {error}")));
      return;
    }
    if play_tone {
      self.play_start_tone();
    }
    self.sync_tools();
  }

  fn note_unavailable(&self, statuses: &[SourceStatus]) {
    for status in statuses {
      if let Err(error) = &status.result {
        self.notice(format!("{} unavailable: {error}", status.label));
      }
    }
  }

  fn prepared(&mut self, revision: u64, prepared: Prepared) {
    if revision != self.tool_revision {
      return;
    }
    self.tool_sync = None;
    let previous = self.registry.source("check_agents");
    let removed = self.registry.install(&prepared.registry);
    self.refresh_watches();
    if self
      .registry
      .source("check_agents")
      .is_none_or(|source| previous.as_ref().is_some_and(|old| old.key() != source.key()))
    {
      self.background.reset();
      self.digests = Digests::default();
      self.follows.clear();
    }
    if !removed.is_empty() {
      tokio::spawn(async move {
        for source in removed {
          source.close().await;
        }
      });
    }
    if self.chat.is_none() && !self.phase().is_active() {
      return;
    }
    self.note_unavailable(&prepared.statuses);
    if self.provider.is_none() {
      self.turns.default_backend = crate::provider::info(&self.config.profile.provider)
        .and_then(|info| info.backend_models.first())
        .copied();
      self.turns.language_hint = self.config.profile.provider_settings().language_hint;
      self.turns.own_instructions = self.config.profile.own_instructions().map(str::to_owned);
    }
    self.install_facts(prepared.facts);
    self.turns.hosted = hosted_tools(&self.config, self.secrets.as_ref());
    let update = self.tool_update();
    if let Some(provider) = &self.provider {
      provider.update_tools(update);
      return;
    }
    self.open_provider(update);
  }

  fn session_setup(&mut self, update: ToolUpdate) -> SessionSetup {
    let settings = self.config.profile.provider_settings();
    let delegation = self
      .turns
      .default_backend
      .zip(
        update
          .voice_instructions
          .or_else(|| self.chat.as_ref().map(|_| String::new())),
      )
      .map(|(default, voice_instructions)| Delegation {
        backend_model: if settings.backend_model.trim().is_empty() {
          default.to_owned()
        } else {
          settings.backend_model
        },
        voice_instructions,
      });
    SessionSetup {
      private: self.writer.is_some(),
      api_key: std::mem::take(&mut self.turns.opening_key),
      model: settings.model,
      voice: settings.voice,
      instructions: update.instructions,
      language_hint: settings.language_hint.filter(|hint| !hint.is_empty()),
      reasoning: settings.reasoning.unwrap_or(true),
      effort: self.writer.as_ref().and_then(|writer| writer.effort.clone()),
      tools: update.tools,
      speed: settings.speed,
      delegation,
    }
  }

  fn open_provider(&mut self, update: ToolUpdate) {
    let setup = self.session_setup(update);
    if let Some(chat) = &mut self.chat {
      let mut previous = std::mem::take(&mut chat.previous);
      let digests = self
        .turns
        .offered
        .check_agents
        .then(|| self.digests.context())
        .flatten();
      for section in [
        self.memory.prompt_sections_for(self.config.profile.herdr.enabled),
        digests,
        chat.surface.map(prompts::surface_note),
      ]
      .into_iter()
      .flatten()
      {
        if !previous.text.is_empty() {
          previous.text.push_str("\n\n");
        }
        previous.text.push_str(&section);
      }
      match self.providers.open_chat(&self.config.profile.provider, setup) {
        Ok(provider) => {
          if !previous.text.is_empty() || !previous.said.is_empty() {
            provider.send_history(previous);
          }
          self.attach(provider.connect());
          self.provider = Some(provider);
        }
        Err(error) => self.finish_chat(Some(error)),
      }
      return;
    }
    self.speed = setup.speed;
    tracing::info!(
      tools = setup.tools.len(),
      prompt_chars = setup.instructions.chars().count(),
      "opening a voice session"
    );
    tracing::debug!(
      provider = %self.config.profile.provider,
      model = %setup.model,
      voice = %setup.voice,
      tools = ?setup.tools.iter().map(tool_name).collect::<Vec<_>>(),
      prompt = %crate::logging::model_text(&setup.instructions),
      voice_prompt = setup.delegation.as_ref().map_or("", |delegation| delegation.voice_instructions.as_str()),
      backend_model = setup.delegation.as_ref().map_or("", |delegation| delegation.backend_model.as_str()),
      "session opens with"
    );
    let provider = match self.providers.open(&self.config.profile.provider, setup) {
      Ok(provider) => provider,
      Err(error) => {
        self.teardown(Phase::Error(error));
        return;
      }
    };
    if let Some(record) = self.memory.running_history() {
      provider.send_history(record);
    }
    self.provider = Some(provider.clone());
    self.feed.send_modify(|feed| feed.provider = Some(provider.clone()));
    if let Some(audio) = &self.audio {
      // Audio kept open between sessions may have served another provider.
      audio.device.set_playout_lead(self.playout_lead());
    }
    self.last_speech = Instant::now();
    if self.turns.opened_by_watch {
      self.announce();
    } else {
      self.schedule_updates();
    }
    if let Some(instruction) = self.turns.button_queued.take() {
      self.ask_button(&instruction);
    }
    self.attach(provider.connect());
  }

  /// The language an automatic message asks the model to speak ([`prompts::language_rule`]).
  fn language_rule(&self) -> String {
    prompts::language_rule(self.turns.language_hint.as_deref())
  }

  /// The same tool list and prompts open a conversation and replace its capabilities in place.
  fn tool_update(&mut self) -> ToolUpdate {
    let tools = self.provider_tools();
    let offered = prompts::Offered::of(&tools);
    self.turns.offered = offered;
    if let Some(writer) = &self.writer {
      let (instructions, voice_instructions) = prompts::writer::discussion(
        &writer.instruction,
        &writer.initial,
        writer.clipboard.as_ref(),
        self.turns.language_hint.as_deref(),
        self.turns.default_backend.is_some(),
      );
      self.turns.base.clone_from(&instructions);
      self.turns.pending_voice.clone_from(&voice_instructions);
      self.turns.meter.instructions(&instructions);
      return ToolUpdate {
        tools,
        instructions,
        voice_instructions,
      };
    }
    if !offered.can_read_front() {
      self.turns.front_moved = false;
      self.turns.front_told = None;
      self.drop_front_note();
    }
    let own = self.turns.own_instructions.as_deref();
    let policy = prompts::Policy::new(&self.config.profile, offered, own);
    let voice_instructions = self.turns.default_backend.filter(|_| self.chat.is_none()).map(|_| {
      let mut services = self.registry.services();
      for tool in &tools {
        if let ProviderTool::RemoteMcp { label, .. } = tool {
          services.push(label.clone());
        }
      }
      policy.speaker(&services, &self.language_rule())
    });
    // Each role keeps its own fixed policy even when the person has added preferences.
    let mut instructions = if self.chat.is_some() {
      policy.chat()
    } else if voice_instructions.is_some() {
      policy.backend()
    } else {
      policy.single_voice()
    };
    if !self.turns.guidance.is_empty() {
      instructions.push_str("\n\n");
      instructions.push_str(&prompts::tool_guidance_section(&self.turns.guidance));
    }
    if self.config.profile.herdr.enabled {
      instructions.push_str("\n\n");
      instructions.push_str(&prompts::updates_section(self.watch, offered));
    }
    if let Some(language) = self.turns.language_hint.as_deref().filter(|hint| !hint.is_empty()) {
      // Without this a session that opens by speaking first (an announcement, a button reply) starts in English.
      instructions.push_str("\n\n");
      instructions.push_str(&prompts::language_for_profile(
        language,
        self.config.profile.herdr.enabled,
      ));
    }
    if self.chat.is_some() {
      return ToolUpdate {
        tools,
        instructions,
        voice_instructions: None,
      };
    }
    self.turns.base = instructions;
    self.digests.published();
    let instructions = self.with_memory(&self.turns.base);
    self.turns.memory_changed = false;
    self.turns.meter.instructions(&instructions);
    if voice_instructions == self.turns.connected_voice {
      self.turns.pending_voice = None;
    } else if voice_instructions != self.turns.pending_voice {
      self.turns.pending_voice.clone_from(&voice_instructions);
      if self.provider.is_some() && self.reopen.is_none() {
        self.schedule_reopen();
      }
    }
    ToolUpdate {
      tools,
      instructions,
      voice_instructions,
    }
  }

  /// `base` (the session's instructions) with the memory sections as they are now.
  fn with_memory(&self, base: &str) -> String {
    let mut instructions = base.to_owned();
    if self.writer.is_some() {
      return instructions;
    }
    if self.turns.offered.check_agents
      && let Some(context) = self.digests.context()
    {
      instructions.push_str("\n\n");
      instructions.push_str(&context);
    }
    if let Some(memory) = self.memory.prompt_sections_for(self.config.profile.herdr.enabled) {
      let (memory_chars, tail_chars) = self.memory.sizes();
      tracing::info!(
        memory_chars,
        tail_chars,
        section_chars = memory.chars().count(),
        "session prompt includes the memory and recent transcript"
      );
      tracing::debug!(%memory, "memory in the prompt");
      instructions.push_str("\n\n");
      instructions.push_str(&memory);
    }
    // Last, so the memory and transcript, which may name an earlier device, never have the final word.
    instructions.push_str("\n\n");
    instructions.push_str(&prompts::surface_note(self.voice_surface));
    instructions
  }

  /// The registry's functions, hosted tools, and the session controls appropriate to this connection.
  fn provider_tools(&self) -> Vec<ProviderTool> {
    let mut tools = Vec::new();
    if self.chat.is_none() {
      tools.push(ProviderTool::Function(FunctionSpec {
        name: prompts::END_CONVERSATION.to_owned(),
        description: prompts::END_CONVERSATION_DESCRIPTION.to_owned(),
        parameters: serde_json::json!({
          "type": "object",
          "properties": {"reason": {"type": "string", "description": "A few words on why, such as \"the person said goodbye\"."}},
        }),
      }));
    }
    let agents = self.config.profile.herdr.enabled && self.registry.offers("check_agents");
    if self.config.profile.herdr.enabled && !self.watches.is_empty() {
      for (name, description) in [
        (prompts::TURN_ON_WATCH, prompts::turn_on_watch_description(agents)),
        (prompts::TURN_OFF_WATCH, prompts::turn_off_watch_description(agents)),
      ] {
        tools.push(ProviderTool::Function(FunctionSpec {
          name: name.to_owned(),
          description: description.to_owned(),
          parameters: serde_json::json!({"type": "object", "properties": {}, "additionalProperties": false}),
        }));
      }
    }
    if agents {
      tools.extend(follows::tools());
      tools.extend(timers::tools());
    }
    let builtin = [
      prompts::END_CONVERSATION,
      prompts::FOLLOW_AGENT,
      prompts::UNFOLLOW_AGENT,
      prompts::TURN_ON_WATCH,
      prompts::TURN_OFF_WATCH,
      prompts::SET_TIMER,
      prompts::CANCEL_TIMER,
    ];
    tools.extend(
      self
        .registry
        .specs()
        .into_iter()
        .filter(|spec| !builtin.contains(&spec.name.as_str()))
        .map(|mut spec| {
          if !self.config.profile.herdr.enabled
            && let Some(text) = prompts::profile::tool_description(&spec.name)
          {
            text.clone_into(&mut spec.description);
          }
          ProviderTool::Function(spec)
        }),
    );
    tools.extend_from_slice(&self.turns.hosted);
    tools
  }

  /// Ends the session at the user's request: back to watching or idle.
  fn stop(&mut self) {
    if matches!(self.phase(), Phase::Idle | Phase::Watching) {
      return;
    }
    if self.chat.is_some() {
      self.detach_voice(self.rest_phase());
      return;
    }
    self.teardown(Phase::Idle);
    // A hangup must never immediately reopen the microphone for a queued check.
    if self.config.profile.herdr.delivery == crate::config::AgentDelivery::Notifications {
      self.deliver_idle_updates();
    }
  }

  /// Where the app rests without a session: watching or idle.
  const fn rest_phase(&self) -> Phase {
    if self.watch && matches!(self.presence, Presence::Foreground) {
      Phase::Watching
    } else {
      Phase::Idle
    }
  }

  /// Shows an error. While watching it goes back to watching after a moment: an error never ends Watch.
  fn show_error(&mut self, message: String) {
    self.set_phase(Phase::Error(message));
    if !self.watch {
      return;
    }
    let generation = self.generation;
    let internal = self.internal.clone();
    self.error_hold = Some(Task::spawn(async move {
      tokio::time::sleep(WATCH_ERROR_HOLD).await;
      let _ = internal.send(Internal::ErrorShown { generation });
    }));
  }

  /// Ends the session: [`Phase::Idle`] means the rest phase (watching or idle).
  fn teardown(&mut self, phase: Phase) {
    self.end_session(phase, false);
  }

  /// Ends the session. The tool connections and the watch loops stay up (updates are always collected); audio stays
  /// up with `[audio] keep_ready`, or for `restart`, a session that opens again at once.
  fn end_session(&mut self, phase: Phase, restart: bool) {
    if let Some(mut chat) = self.chat.take() {
      chat.stop_voice();
      self.history.status(false, None);
    }
    // With audio kept up, queued assistant audio would keep playing.
    self.flush_playback();
    self.end_showing();
    self.new_turn();
    self.generation += 1;
    self.tools.clear();
    self.work = BackendWork::default();
    let turns = std::mem::take(&mut self.turns);
    self.requeue(turns.announcing);
    self.reopen = None;
    self.forwarder = None;
    self.reconnect = None;
    self.close_open_line();
    if let Some(provider) = self.provider.take() {
      provider.close();
    }
    self.feed.send_modify(Feed::detach);
    if !restart && self.memory.end() && self.compaction.is_none() {
      self.compact();
    }
    if !(restart || self.config.audio.keep_ready) {
      self.audio = None;
    }
    if !restart {
      self.digests.end_conversation();
    }
    match phase {
      Phase::Idle => {
        let rest = self.rest_phase();
        tracing::info!(?rest, "session closed");
        self.set_phase(rest);
      }
      Phase::Error(message) => self.show_error(message),
      other => self.set_phase(other),
    }
  }

  async fn shutdown(&mut self) {
    self.config.audio.keep_ready = false;
    self.compaction = None;
    self.watch = false;
    self.error_hold = None;
    if self.phase() != Phase::Idle || self.provider.is_some() || self.chat.is_some() {
      self.teardown(Phase::Idle);
    }
    self.tool_sync = None;
    self.watches.clear();
    self.background = workspace::Background::default();
    self.audio = None;
    self.registry.close_all().await;
    self.history.flush().await;
  }

  fn set_foreground(&mut self, foreground: bool) {
    if self.presence == Presence::new(foreground) {
      return;
    }
    self.presence = Presence::new(foreground);
    if !foreground {
      self.stop();
      self.audio = None;
      self.background.reset();
    }
    self.refresh_watches();
    if !self.phase().is_active() {
      self.set_phase(self.rest_phase());
    }
    if foreground {
      self.keep_ready();
    } else {
      self.deliver_idle_updates();
    }
  }

  fn reload(&mut self, config: ResolvedProfile) {
    let tools_changed = self.config.profile != config.profile;
    if self.config.profile.herdr.enabled && !config.profile.herdr.enabled {
      self.reconcile_watches(Vec::new());
      self.timers.clear();
      self.change_watch(false);
    }
    let old = std::mem::replace(&mut self.config, config);
    let provider_changed = old.profile.provider != self.config.profile.provider
      || old.profile.provider_settings() != self.config.profile.provider_settings()
      || old.profile.own_instructions() != self.config.profile.own_instructions();
    if old.profile.herdr != self.config.profile.herdr
      && (self.herdr.is_some() || self.phase().is_active() || self.chat.is_some())
    {
      self.sync_herdr_app();
    }
    if old.audio.io != self.config.audio.io && self.audio.is_some() {
      self.audio = None;
      if let Err(error) = self.ensure_audio() {
        self.notice(format!("Audio unavailable: {error}"));
      }
    }
    if old.audio.keep_ready != self.config.audio.keep_ready && !self.phase().is_active() {
      if self.config.audio.keep_ready {
        self.keep_ready();
      } else {
        self.audio = None;
      }
    }
    if self.chat.is_some() {
      // Never replay a submitted request. A suspended voice connection picks up new settings on return.
      self.turns.reopen_settings |= provider_changed;
      if provider_changed && self.provider.is_none() {
        let Some(key) = self.api_key() else {
          self.finish_chat(Some(format!(
            "Add your {} API key before sending a message.",
            self.config.profile.provider
          )));
          return;
        };
        self.turns.opening_key = key;
        self.sync_tools();
      } else if tools_changed {
        self.sync_tools();
      }
      return;
    }
    if provider_changed && self.phase().is_active() && self.provider.is_none() {
      // No connection to reopen yet. The first one must use the latest provider and key.
      let Some(key) = self.api_key() else {
        let provider = &self.config.profile.provider;
        self.teardown(Phase::Error(format!(
          "Add your {provider} API key with `noberro key set {provider}`."
        )));
        return;
      };
      self.turns.opening_key = key;
      self.sync_tools();
    } else if provider_changed && self.provider.is_some() {
      let changed = changed_voice_settings(&old, &self.config).join(", ");
      tracing::info!(
        changed,
        "voice settings changed; they apply once the conversation is quiet"
      );
      if tools_changed {
        self.sync_tools();
      }
      self.turns.reopen_settings = true;
      self.reopen_when_quiet();
    } else if tools_changed {
      self.sync_tools();
    }
  }

  // MARK: The Herdr window

  /// Starts, restarts, or stops the window calls to match `[herdr_app]`.
  fn sync_herdr_app(&mut self) {
    let settings = &self.config.herdr_app();
    if !settings.enabled {
      if self.herdr.take().is_some() {
        self.showing = None;
      }
      return;
    }
    if self.herdr.as_ref().is_none_or(|herdr| herdr.settings() != settings) {
      // Dropping the old one closes what it opened.
      self.showing = None;
      let internal = self.internal.clone();
      self.herdr = Some(HerdrApp::start(settings.clone(), move |address| {
        let _ = internal.send(Internal::Focused(address));
      }));
    }
  }

  /// A new turn: the person spoke or typed, or an announcement starts.
  fn new_turn(&mut self) {
    self.turn_about.clear();
  }

  /// The provider's voice model hands its work to a backend model.
  fn delegates(&self) -> bool {
    crate::provider::info(&self.config.profile.provider).is_some_and(|info| !info.backend_models.is_empty())
  }

  /// A tool result the model answers.
  fn send_output(&mut self, call_id: String, output: String) {
    if self.chat.is_none() {
      self.wake("a tool result");
      self.stir();
    }
    if let Some(provider) = &self.provider {
      provider.send_function_output(call_id, output);
    }
  }

  /// App context the model answers: a turn of its own.
  fn send_follow_up(&mut self, text: String) {
    self.wake("a message from the app");
    self.stir();
    if let Some(provider) = &self.provider {
      provider.send_follow_up(text);
      self.turns.meter.text();
    }
  }

  /// The assistant said something.
  const fn assistant_said(&mut self) {
    self.turns.assistant_spoke = true;
  }

  fn mention(&mut self, agent: Mention) {
    if !self.turn_about.iter().any(|known| known.address == agent.address) {
      self.turn_about.push(agent);
    }
  }

  /// Takes note of the agents a tool result was about; an agent `show_agent` put in front is not peeked at.
  fn note_about(&mut self, run: &ToolRun, result: &CallResult) {
    if result.is_error {
      return;
    }
    let tool = run.name.as_str();
    if matches!(tool, "ignore_agents" | "unignore_agents") {
      self.refresh_facts();
    }
    // A started agent takes the front of the window by the model's doing, not the person's.
    if tool == "start_agent" {
      self.check_front(true);
    }
    if result.about.is_empty() {
      return;
    }
    if result.show {
      if let Some(herdr) = &self.herdr {
        herdr.shown();
      }
      if let Some(agent) = result.about.first() {
        self.digests.discuss(agent, None, false);
      }
      // The person asked for it: the window shows what the model already knows.
      self.turns.front_told = result.about.first().map(|agent| agent.address.clone());
      return;
    }
    // An overview of several agents is no work with any of them.
    let overview = matches!(tool, "check_agents" | "list_agents") && result.about.len() > 1;
    let mut assignment = updates::assignment(tool, &run.arguments);
    for agent in result.about.clone() {
      if !overview && !matches!(tool, "ignore_agents" | "unignore_agents") {
        let replaced = assignment.is_some();
        if let Some(assigned) = assignment.take() {
          self.follows.assign(&agent.address, assigned);
          // The work changed: what is being read answers the old request.
          self.background.cancel(&agent.address);
        }
        self
          .digests
          .discuss(&agent, self.follows.request(&agent.address), replaced);
        if tool == "read_agent" {
          self.digests.answer(
            &agent,
            Some(Arc::from(digests::tail(&result.text, digests::DETAIL_CHARS))),
          );
        }
      }
      // The model just answered from this result, so a review of an older report must not announce it again. The
      // terminal read still refreshes the agent's context.
      self.background.demote(&agent.address);
      self.mention(agent);
    }
    // A tool result supersedes watch news, not the answer to a separate scheduled check.
    self.pending.retain(|held| {
      held.timer
        || !result
          .about
          .iter()
          .any(|agent| held.address() == Some(agent.address.as_str()))
    });
  }

  /// An assistant line starts: show the agent it is about, or follow the voice through the agents of an answer about
  /// several.
  fn show_for_line(&mut self, line: u64) {
    let Some(herdr) = &self.herdr else {
      return;
    };
    let names = match self.turn_about.as_slice() {
      [] => return,
      [agent] => {
        herdr.answer(agent.clone());
        None
      }
      agents => {
        herdr.brief(agents.to_vec());
        Some(herdr_app::Names::of(agents))
      }
    };
    tracing::debug!(
      line,
      brief = names.is_some(),
      agents = self.turn_about.len(),
      "showing the agents of an answer"
    );
    self.showing = Some(Showing {
      line,
      names,
      reached: None,
    });
  }

  /// The voice moved on in `line`: mark (or focus) the agent it reached in an answer about several.
  fn advance_showing(&mut self, line: u64, chars: usize) {
    let Some(showing) = self.showing.as_mut().filter(|showing| showing.line == line) else {
      return;
    };
    let Some(reach) = showing
      .names
      .as_ref()
      .and_then(|names| names.reached(&self.speech.text, chars))
    else {
      return;
    };
    if showing.reached != Some(reach) {
      showing.reached = Some(reach);
      if let Some(herdr) = &self.herdr {
        herdr.reached(reach);
      }
    }
  }

  /// The answer ended or was cut: close what the window opened for it.
  fn end_showing(&mut self) {
    if self.showing.take().is_some()
      && let Some(herdr) = &self.herdr
    {
      herdr.end();
    }
  }

  /// Apply settings with a new provider, or just refresh the voice prompt on the same provider. Both wait for
  /// the conversation to go quiet, including any words held while a connection is opening.
  fn reopen_when_quiet(&mut self) {
    self.reopen = None;
    let turns = &self.turns;
    if self.provider.is_none() || (!turns.reopen_settings && turns.pending_voice.is_none()) {
      return;
    }
    if self.busy()
      || matches!(turns.rest.state, RestState::Waking)
      || self.last_speech.elapsed() < REOPEN_QUIET
      || (!turns.reopen_settings && self.tool_sync.is_some())
    {
      self.schedule_reopen();
      return;
    }
    if turns.reopen_settings {
      tracing::info!("reopening the session with the new voice settings");
      self.notice("Settings changed. Reconnecting…");
      // Keep audio and tool connections through the restart.
      self.end_session(Phase::Idle, true);
      self.start(Opener::Reopen, self.voice_surface);
    } else {
      self.rest();
      self.wake("the voice prompt changed");
    }
  }

  fn schedule_reopen(&mut self) {
    let generation = self.generation;
    let internal = self.internal.clone();
    self.reopen = Some(Task::spawn(async move {
      tokio::time::sleep(UPDATE_POLL).await;
      let _ = internal.send(Internal::ReopenCheck { generation });
    }));
  }

  /// A newer reload supersedes both a listing still running and a completed one already in the actor's inbox.
  fn sync_tools(&mut self) {
    self.tool_revision += 1;
    let revision = self.tool_revision;
    let active = self.phase().is_active() || self.chat.is_some();
    let prune = active && !self.digests.is_empty();
    let timers = active && !(self.timers.is_empty() && self.follows.is_empty());
    let current = self.registry.clone();
    let wanted = self.sources.build(&self.config, self.secrets.as_ref());
    let internal = self.internal.clone();
    self.tool_sync = Some(Task::spawn(async move {
      let (registry, statuses) = current.listed(wanted).await;
      let facts = if active {
        Facts::read(&registry, prune, timers).await
      } else {
        Facts::default()
      };
      let _ = internal.send(Internal::Prepared {
        revision,
        prepared: Prepared {
          registry,
          facts,
          statuses,
        },
      });
    }));
  }

  fn send_text(&mut self, text: &str) {
    let text = text.trim();
    if text.is_empty() || !self.phase().is_active() || self.chat.is_some() || self.provider.is_none() {
      return;
    }
    self.wake("typed text");
    self.stir();
    self.flush_playback();
    self.close_open_line();
    self.new_turn();
    self.join_in();
    self.last_speech = Instant::now();
    let line = self.new_line();
    self.record_user(line, text.to_owned());
    self.set_phase(Phase::Thinking);
    self.turns.front_moved = false;
    self.check_front(false);
    if let Some(provider) = &self.provider {
      provider.send_text(text.to_owned());
    }
    self.turns.meter.text();
  }

  // MARK: The agent in front

  /// Reads the agent in front in the Herdr window, after what the window task has queued, unless a check is in
  /// flight. A `baseline` read (as the session opens) is taken as told: the prompt names that agent.
  fn check_front(&mut self, baseline: bool) {
    if self.turns.front_check.is_some() {
      self.turns.front_again |= !baseline;
      return;
    }
    if !baseline && !self.turns.offered.can_read_front() {
      return;
    }
    let Some(herdr) = &self.herdr else {
      return;
    };
    let reading = herdr.in_front();
    let generation = self.generation;
    let internal = self.internal.clone();
    self.turns.front_check = Some(Task::spawn(async move {
      let front = reading.await;
      let _ = internal.send(Internal::Front {
        generation,
        step: FrontStep::Read { front, baseline },
      });
    }));
  }

  /// A step of the check of the agent in front ended.
  fn front_step(&mut self, generation: u64, step: FrontStep) {
    if generation != self.generation {
      return;
    }
    if self.herdr.is_none() || (self.provider.is_some() && !self.turns.offered.can_read_front()) {
      self.front_checked();
      return;
    }
    match step {
      FrontStep::Read { front, baseline } => self.in_front(front, baseline),
      FrontStep::Resolved { handle, result } => self.front_resolved(handle, result),
    }
  }

  /// A change of focus is context for the model. Neither the request nor its tools wait for it.
  fn in_front(&mut self, front: Result<Option<String>, oneshot::error::RecvError>, baseline: bool) {
    tracing::debug!(?front, baseline, "read the agent in front");
    match front {
      Ok(Some(handle)) if baseline => self.turns.front_told = Some(handle),
      Ok(Some(handle)) if self.turns.front_told.as_ref() != Some(&handle) => {
        let registry = self.registry.clone();
        let internal = self.internal.clone();
        let generation = self.generation;
        // Replaces the read's own task, which has ended.
        self.turns.front_check = Some(Task::spawn(async move {
          let result = tokio::time::timeout(FRONT_RESOLVE_WAIT, registry.resolve(&handle))
            .await
            .ok();
          let _ = internal.send(Internal::Front {
            generation,
            step: FrontStep::Resolved { handle, result },
          });
        }));
        return;
      }
      Ok(None) if !baseline => self.front_lost(),
      _ => {}
    }
    self.front_checked();
  }

  /// Tell the model about an agent, not a shell. The same shell can start an agent later.
  fn front_resolved(&mut self, handle: String, result: Option<Result<Mention, String>>) {
    match result {
      Some(Ok(terminal)) if terminal.state.is_empty() => self.front_lost(),
      Some(Ok(agent)) => {
        if self.turns.front_told.as_ref() != Some(&handle) {
          tracing::debug!(handle, label = agent.label, "the agent in front changed");
          self.tell_front(Some(handle), prompts::in_front_note(&agent));
        }
      }
      Some(Err(error)) => {
        tracing::debug!(handle, %error, "could not identify the terminal in front");
      }
      None => tracing::debug!(
        handle,
        "resolving the agent in front took too long; the next turn tries again"
      ),
    }
    self.front_checked();
  }

  /// No agent is in front any more. Clearing the last note is not enough: the prompt can name an even older agent.
  fn front_lost(&mut self) {
    if self.turns.front_told.is_some() {
      self.tell_front(None, prompts::NO_FOCUS_NOTE.to_owned());
    }
  }

  fn tell_front(&mut self, front: Option<String>, note: String) {
    let Some(provider) = &self.provider else {
      return;
    };
    tracing::info!(agent = front.is_some(), "told the model what is in front changed");
    if self.chat.is_none() {
      self.turns.meter.note(&note);
    }
    provider.send_context(note);
    self.turns.front_told = front;
    self.turns.front_moved = true;
    if let Some(moved) = &mut self.turns.onset_moved {
      *moved = true;
    }
  }

  fn front_checked(&mut self) {
    self.turns.front_check = None;
    if std::mem::take(&mut self.turns.front_again) {
      self.check_front(false);
    }
  }

  // MARK: Audio

  /// Opens audio once; the microphone feeds the current provider and is dropped while there is none. When the
  /// device ends its microphone, it is dropped and audio opens again ([`Actor::audio_ended`]).
  fn ensure_audio(&mut self) -> Result<(), String> {
    if self.audio.is_some() {
      return Ok(());
    }
    let Some(opener) = &self.audio_opener else {
      return Ok(());
    };
    let (device, mic) = opener(self.config.audio.io.clone())?;
    device.set_muted(self.muted);
    device.set_playout_lead(self.playout_lead());
    self.audio_opened += 1;
    let id = self.audio_opened;
    let feed = self.feed.subscribe();
    let internal = self.internal.clone();
    let ended = self.internal.clone();
    let mic_task = Task::spawn(async move {
      rest::feed_microphone(mic, feed, move || {
        let _ = internal.send(Internal::Heard);
      })
      .await;
      let _ = ended.send(Internal::AudioEnded { audio: id });
    });
    let levels_device = device.clone();
    let events = self.events.clone();
    let levels = Task::spawn(async move {
      let mut every = tokio::time::interval(LEVELS_EVERY);
      loop {
        every.tick().await;
        if events.receiver_count() > 0 {
          let _ = events.send(SessionEvent::Levels(levels_device.levels()));
        }
      }
    });
    self.audio = Some(Audio {
      id,
      device,
      _mic: mic_task,
      _levels: levels,
    });
    Ok(())
  }

  /// The open device ended its microphone: it closed itself, as a switch to another device does (a paired phone
  /// taking the conversation, or giving it back). What it was playing is cut there, and audio opens again through
  /// the opener: at once in a conversation (failing it when that fails), else as `[audio] keep_ready` says.
  fn audio_ended(&mut self, audio: u64) {
    if self.audio.as_ref().is_none_or(|open| open.id != audio) {
      return;
    }
    tracing::info!("the audio device closed; opening audio again");
    self.flush_playback();
    self.audio = None;
    if !self.phase().is_active() {
      self.keep_ready();
    } else if let Err(error) = self.ensure_audio() {
      let phase = Phase::Error(format!("Audio unavailable: {error}"));
      if self.chat.is_some() {
        self.detach_voice(phase);
      } else {
        self.teardown(phase);
      }
    }
  }

  /// How much audio playback queues before a stretch of speech, for the provider in use.
  fn playout_lead(&self) -> Duration {
    crate::provider::info(&self.config.profile.provider).map_or(Duration::ZERO, |info| info.playout_lead)
  }

  fn play(&mut self, pcm: Pcm) {
    let Some(device) = self.audio.as_ref().map(|audio| audio.device.clone()) else {
      return;
    };
    if let Some(playback) = device.playback() {
      self.next_speech();
      self
        .speech
        .audio(playback.queued, u64::try_from(pcm.len()).unwrap_or(u64::MAX));
    }
    device.play(pcm);
    if self.speech_tick.is_none() {
      self.speech_tick();
    }
  }

  /// Plays a pause of the answer being spoken: it keeps the output stream continuous and counts for nothing said.
  fn play_pause(&mut self, pcm: Pcm) {
    let Some(device) = self.audio.as_ref().map(|audio| audio.device.clone()) else {
      return;
    };
    if let Some(playback) = device.playback() {
      self
        .speech
        .gap(playback.queued, u64::try_from(pcm.len()).unwrap_or(u64::MAX));
    }
    device.play(pcm);
  }

  /// Plays the start tone through the open audio, wherever it plays (this machine or a paired device), while the
  /// provider connects. It is no speech: nothing tracks it, so it neither reveals text nor holds a speaking phase.
  fn play_start_tone(&self) {
    let Some(audio) = &self.audio else {
      return;
    };
    if let Some(pcm) = self.config.audio.start_tone.pcm() {
      audio.device.play(pcm);
    }
  }

  /// With `[audio] keep_ready`, opens audio between sessions so a session starts at once. A failure is shown, and
  /// the next session tries again.
  fn keep_ready(&mut self) {
    if self.presence == Presence::Background || !self.config.audio.keep_ready || self.phase().is_active() {
      return;
    }
    if let Err(error) = self.ensure_audio() {
      self.show_error(format!("Audio unavailable: {error}"));
    }
  }

  // MARK: Updates

  // A key can be reused after returning to the same profile. Only accept the current loop's allocation.
  fn current_watch(&self, source: &Arc<str>) -> bool {
    self
      .watches
      .get_key_value(source)
      .is_some_and(|(key, _)| Arc::ptr_eq(key, source))
  }

  fn refresh_watches(&mut self) {
    let sources = if self.presence == Presence::Foreground && self.config.profile.herdr.enabled {
      self.registry.watchers()
    } else {
      Vec::new()
    };
    self.reconcile_watches(sources);
  }

  fn reconcile_watches(&mut self, sources: Vec<Arc<dyn ToolSource>>) {
    if !self.registry.offers("check_agents") {
      self.timers.clear();
    }
    self
      .watches
      .retain(|key, _| sources.iter().any(|source| source.key() == key.as_ref()));
    let retain = |held: &Held| {
      if held.timer {
        self
          .registry
          .source("check_agents")
          .is_some_and(|source| source.key() == held.source.as_ref())
      } else {
        self.watches.contains_key(&held.source)
      }
    };
    self.pending.retain(retain);
    self.turns.announcing.retain(retain);
    for source in sources {
      if self.watches.contains_key(source.key()) {
        continue;
      }
      tracing::info!(source = source.label(), "watching for updates");
      let key: Arc<str> = Arc::from(source.key());
      let internal = self.internal.clone();
      self.watches.insert(
        key.clone(),
        Watch {
          _task: Task::spawn(watch_loop(source, key, internal)),
        },
      );
    }
  }

  /// A followed agent's report is reviewed before anything is told. An agent that is only being discussed gets its
  /// terminal context refreshed. Every other update is news only while Watch is on, and nothing is held for later.
  fn receive_updates(&mut self, source: &Arc<str>, updates: Vec<Update>) {
    let from_agents = self
      .registry
      .source("check_agents")
      .is_some_and(|agents| agents.key() == source.as_ref());
    let mut queued = false;
    for update in updates {
      let Update { text, about, shared } = update;
      match about {
        Some(agent) if from_agents => {
          if self.followed(&agent.address) {
            log_report(Some(&agent), "review");
            let review = workspace::Review {
              source: source.clone(),
              report: text,
              shared,
              follow: None,
            };
            self.read_report(agent, Some(review));
          } else if self.digests.discussing(&agent.address) {
            log_report(Some(&agent), "context read");
            self.read_report(agent, None);
          } else {
            log_report(Some(&agent), "not followed");
          }
        }
        // A connector supplies its own display text.
        agent if self.watch => {
          log_report(agent.as_ref(), "queued");
          enqueue(
            &mut self.pending,
            Held {
              source: source.clone(),
              agent,
              text: shorten(&text, 320),
              timer: false,
              own: false,
            },
          );
          queued = true;
        }
        agent => log_report(agent.as_ref(), "watch off"),
      }
    }
    if queued {
      self.dispatch_updates();
    }
  }

  fn dispatch_updates(&mut self) {
    if self.provider.is_some() {
      self.schedule_updates();
    } else {
      self.deliver_idle_updates();
    }
    // While connecting, the session delivers them once its provider exists.
  }

  /// News waits to be told.
  const fn has_news(&self) -> bool {
    !self.pending.is_empty()
  }

  /// Takes the news for delivery. Each agent's next review learns what the person was told.
  fn take_news(&mut self) -> Vec<Held> {
    let news = std::mem::take(&mut self.pending);
    for held in &news {
      if let Some(address) = held.address() {
        self.follows.tell(address, &held.text);
      }
    }
    news
  }

  /// News waits for a pause: no speech from either side for [`UPDATE_PAUSE`].
  fn schedule_updates(&mut self) {
    if self.chat.is_some() || !self.has_news() || self.provider.is_none() || self.turns.update_timer.is_some() {
      return;
    }
    let generation = self.generation;
    let internal = self.internal.clone();
    let at = (self.last_speech + UPDATE_PAUSE).max(Instant::now());
    self.turns.update_timer = Some(Task::spawn(async move {
      tokio::time::sleep_until(at).await;
      let _ = internal.send(Internal::UpdatesDue { generation });
    }));
  }

  /// Tells the news if the conversation is at a pause, else looks again later.
  fn updates_due(&mut self) {
    if !self.has_news() || self.provider.is_none() {
      return;
    }
    if Instant::now() < self.last_speech + UPDATE_PAUSE {
      self.schedule_updates();
      return;
    }
    // Keep the news here, not in a provider queue: the answer it waits for starts a fresh pause.
    if self.turns.user_speaking
      || self.reconnect.is_some()
      || self.turns.handshake.is_some()
      || self.turns.assistant_turn_open
      || self.has_foreground_tools()
      || self.work.working
      || self.waiting_for_reply()
      || self.playing()
      || self.speech_tick.is_some() && self.speech.over()
    {
      let generation = self.generation;
      let internal = self.internal.clone();
      self.turns.update_timer = Some(Task::spawn(async move {
        tokio::time::sleep(UPDATE_POLL).await;
        let _ = internal.send(Internal::UpdatesDue { generation });
      }));
      return;
    }
    self.deliver_pending_updates();
  }

  fn deliver_pending_updates(&mut self) {
    self.say_updates(false);
  }

  // MARK: Memory

  /// The provider's text model, when there is one and its API key.
  fn text_model(&self) -> Option<Arc<dyn TextProvider>> {
    if self.writer.is_some() {
      return None;
    }
    let provider = &self.config.profile.provider;
    let api_key = self.api_key()?;
    self.providers.text(provider, api_key)
  }

  /// Takes the oldest lines out of a running record past its cap, after everything that may have added to it: into
  /// the memory through a compaction in the background, or dropped with no text model to write it.
  fn roll_record(&mut self) {
    if !self.memory.overflowing() {
      return;
    }
    let queue = self.text_model().is_some();
    if !queue {
      tracing::info!("no text model to compact the memory with; the oldest lines of the record are dropped");
    }
    if self.memory.roll(queue) && self.compaction.is_none() {
      self.compact();
    }
  }

  /// Compacts the memory and the queued transcripts in the background with the provider's text model.
  fn compact(&mut self) {
    let Some(text) = self.text_model() else {
      tracing::info!("no text model to compact the memory with; the transcripts stay queued");
      return;
    };
    let (input, covered) = self.memory.compaction_input();
    self.compaction_token += 1;
    let token = self.compaction_token;
    let internal = self.internal.clone();
    tracing::info!(
      entries = covered,
      input_chars = input.chars().count(),
      "compacting the memory"
    );
    let instructions = if self.config.profile.herdr.enabled {
      prompts::COMPACT_INSTRUCTIONS
    } else {
      prompts::PROFILE_MEMORY
    };
    self.compaction = Some(Task::spawn(async move {
      let started = std::time::Instant::now();
      let result = text.complete(instructions, &input).await;
      tracing::info!(
        ms = started.elapsed().as_millis(),
        ok = result.is_ok(),
        error = result.as_ref().err().map(String::as_str),
        "compaction answered"
      );
      let _ = internal.send(Internal::Compacted { token, result, covered });
    }));
  }

  fn compacted(&mut self, token: u64, result: Result<String, String>, covered: usize) {
    if token != self.compaction_token || self.compaction.take().is_none() {
      return;
    }
    match result {
      Ok(text) if !text.trim().is_empty() => {
        self.memory.compacted(&text, covered);
        self.turns.memory_changed = self.memory.rewritten();
        tracing::info!(memory = %text.trim(), "memory compacted");
        if self.memory.queued() {
          // The record rolled again while this one was answered.
          self.compact();
        }
      }
      Ok(_) => tracing::warn!("the compaction came back empty; the transcripts stay queued"),
      Err(error) => tracing::warn!(%error, "compaction failed; the transcripts stay queued"),
    }
  }

  // MARK: Watch

  /// Watch changes what the person hears, never whether their microphone is open.
  fn set_watch(&mut self, on: bool) {
    if self.change_watch(on) {
      self.refresh_watch_prompt();
    }
  }

  /// Watch changes the instructions, not the installed sources. An outstanding listing will read the new state too.
  fn refresh_watch_prompt(&mut self) {
    if self.turns.offered.watch
      && let Some(provider) = self.provider.clone()
    {
      provider.update_tools(self.tool_update());
    }
  }

  /// Turns Watch on or off and tells the observers; returns whether it changed. On announces only updates that
  /// arrive from now on; off drops the queued news of agents without a follow of their own, never a timer's answer.
  /// An open session runs on; without one, the rest phase follows.
  fn change_watch(&mut self, on: bool) -> bool {
    if on == self.watch {
      return false;
    }
    self.watch = on;
    tracing::info!(on, "watch");
    self.emit(SessionEvent::Watch(on));
    if !on {
      let stays = |held: &Held| held.timer || held.own;
      self.pending.retain(stays);
      self.turns.announcing.retain(stays);
    }
    if !self.phase().is_active() {
      self.error_hold = None;
      self.set_phase(self.rest_phase());
      if !on {
        self.deliver_idle_updates();
      }
    }
    true
  }

  /// A spoken alert while idle: all the news in one follow-up.
  fn announce(&mut self) {
    self.say_updates(true);
  }

  fn say_updates(&mut self, opening: bool) {
    if self.provider.is_none() {
      return;
    }
    let news = self.take_news();
    if news.is_empty() {
      if opening {
        self.turns.speaking_alone = false;
      }
      return;
    }
    // Wake first so the resumed conversation does not count this news as already told.
    self.wake("a message from the app");
    // The terminal context for follow-up questions reaches the conversation before the news does.
    self.publish_context();
    let items: Vec<&str> = news.iter().map(|held| held.text.as_str()).collect();
    let label = if opening { "announced" } else { "update" };
    tracing::info!(count = news.len(), opening, "delivering updates");
    if let Some(log) = self.memory.log() {
      for held in &news {
        log.app(&format!("{label}: {}", held.text));
      }
    }
    let message = prompts::update_follow_up(&items, &self.language_rule());
    self.send_follow_up(message);
    self.new_turn();
    for held in &news {
      if let Some(agent) = &held.agent {
        self.mention(agent.clone());
      }
    }
    if opening {
      self.turns.announcing = news;
    }
  }

  fn error_shown(&mut self, generation: u64) {
    self.error_hold = None;
    if generation == self.generation && self.watch && matches!(self.phase(), Phase::Error(_)) {
      self.set_phase(Phase::Watching);
    }
  }

  // MARK: Tools

  fn has_foreground_tools(&self) -> bool {
    self.tools.values().any(|run| !run.background)
  }

  fn thinking(&self) {
    if self.chat.is_none() {
      self.set_phase(Phase::Thinking);
    }
  }

  fn execute_function(&mut self, call_id: String, name: String, arguments: String) {
    let generation = self.generation;
    self.emit(SessionEvent::Tool {
      name: name.clone(),
      state: ToolState::Started {
        id: call_id.clone(),
        arguments: prompts::compact_arguments(&arguments),
      },
    });
    self.thinking();
    let registry = self.registry.clone();
    let internal = self.internal.clone();
    let (task_name, task_arguments, task_id) = (name.clone(), arguments.clone(), call_id.clone());
    let task = Task::spawn(async move {
      let result = registry.call(&task_name, &task_arguments).await;
      let _ = internal.send(Internal::ToolDone {
        generation,
        call_id: task_id,
        result,
      });
    });
    let deadline = self.chat.is_none().then(|| {
      // Only voice needs a spoken placeholder. A typed turn can wait for the actual result.
      let internal = self.internal.clone();
      let deadline_id = call_id.clone();
      let patience = if name == crate::tools::screen::LOOK_AT_SCREEN {
        LOOK_DEADLINE
      } else {
        TOOL_DEADLINE
      };
      Task::spawn(async move {
        tokio::time::sleep(patience).await;
        let _ = internal.send(Internal::ToolDeadline {
          generation,
          call_id: deadline_id,
        });
      })
    });
    self.tools.insert(
      call_id,
      ToolRun {
        name,
        arguments,
        background: false,
        _task: task,
        deadline,
      },
    );
  }

  /// The call is still running at the deadline: answer it now and keep it in the background.
  fn defer_tool(&mut self, call_id: &str) {
    if self.provider.is_none() {
      return;
    }
    let Some(run) = self.tools.get_mut(call_id) else {
      return;
    };
    if run.background {
      return;
    }
    run.background = true;
    run.deadline.take();
    tracing::info!(tool = %run.name, "tool still running at the deadline; answered with the placeholder");
    let name = run.name.clone();
    self.emit(SessionEvent::Tool {
      name,
      state: ToolState::Deferred { id: call_id.to_owned() },
    });
    self.send_output(call_id.to_owned(), prompts::DEFERRED_OUTPUT.to_owned());
  }

  fn complete_tool(&mut self, call_id: &str, result: &CallResult) {
    let Some(run) = self.tools.remove(call_id) else {
      return;
    };
    self.note_about(&run, result);
    if self.provider.is_none() {
      return;
    }
    let output = if result.is_error {
      format!("Error: {}", result.text)
    } else {
      result.text.clone()
    };
    if self.writer.is_some() {
      // The model needs the complete revision. Keep draft text out of the tool log and the reconnect record.
      self.send_output(call_id.to_owned(), output);
      return;
    }
    let output = cap(output);
    let arguments = prompts::compact_arguments(&run.arguments);
    tracing::debug!(
      tool = %run.name,
      %call_id,
      arguments = %run.arguments,
      result = %output,
      is_error = result.is_error,
      background = run.background,
      "tool result in full"
    );
    tracing::info!(
      tool = %run.name,
      arguments = arguments.as_deref().unwrap_or(""),
      result = %shorten(&output, 300),
      is_error = result.is_error,
      "tool result"
    );
    if let Some(log) = self.memory.log() {
      log.tool(&run.name, arguments.as_deref(), &output, result.is_error);
    }
    self.emit(SessionEvent::Tool {
      name: run.name.clone(),
      state: ToolState::Finished {
        id: call_id.to_owned(),
        output: shorten(&output, 160),
        is_error: result.is_error,
      },
    });
    if run.background {
      tracing::info!(tool = %run.name, "background tool finished; following up");
      self.send_follow_up(prompts::follow_up(
        &run.name,
        &run.arguments,
        &output,
        &self.language_rule(),
      ));
    } else {
      self.send_output(call_id.to_owned(), output);
    }
  }

  // MARK: Connection

  /// Makes `events` the live stream; a stream that ends while the session runs is a drop.
  fn attach(&mut self, mut events: mpsc::UnboundedReceiver<ProviderEvent>) {
    // A network reconnect also takes the latest prompt. Changes during the handshake belong to the next connect.
    if self.chat.is_none()
      && let Some(voice) = self.turns.pending_voice.take()
    {
      self.turns.connected_voice = Some(voice);
    }
    self.connection += 1;
    let connection = self.connection;
    let internal = self.internal.clone();
    self.forwarder = Some(Task::spawn(async move {
      while let Some(event) = events.recv().await {
        let closed = matches!(event, ProviderEvent::Closed(_));
        if internal.send(Internal::Provider { connection, event }).is_err() || closed {
          return;
        }
      }
      let _ = internal.send(Internal::Provider {
        connection,
        event: ProviderEvent::Closed(None),
      });
    }));
    // A typed turn has a deadline of its own.
    if self.chat.is_none() {
      let internal = self.internal.clone();
      self.turns.handshake = Some(Task::spawn(async move {
        tokio::time::sleep(CONNECT_TIMEOUT).await;
        let _ = internal.send(Internal::ConnectTimeout { connection });
      }));
    }
  }

  /// Disconnects the provider and stops listening: nothing that connection still reports counts, `Closed` included.
  fn drop_connection(&mut self) {
    self.forwarder = None;
    self.connection += 1;
    if let Some(provider) = &self.provider {
      provider.disconnect();
    }
  }

  fn connection_lost(&mut self, reason: Option<String>) {
    if !self.phase().is_active() || self.provider.is_none() {
      return;
    }
    let was_ready = self.turns.handshake.take().is_none();
    // A wake that failed goes on as a reconnect; the microphone stays held until a connection is ready.
    self.turns.rest.state = RestState::Awake;
    self.turns.meter.down();
    let reason = reason.unwrap_or_else(|| "stream ended".to_owned());
    if let Some(current) = &mut self.reconnect {
      tracing::info!(attempt = current.attempt, %reason, "reconnect attempt failed");
      current.reason = reason;
    } else {
      tracing::info!(%reason, "connection lost; reconnecting");
      self.reconnect = Some(Reconnect {
        started: Instant::now(),
        reason,
        attempt: 0,
        timer: None,
      });
      // Keep the first words through a failed handshake and subsequent reconnects alike.
      self.feed.send_modify(|feed| feed.hold = true);
      self.flush_playback();
      self.close_open_line();
      self.drop_turn(was_ready);
      self.set_phase(Phase::Reconnecting);
      self.notice("Connection lost. Reconnecting…");
    }
    self.schedule_reconnect();
  }

  /// The turn a lost connection was in ended with it: the events that would close it never come. What the
  /// assistant was saying on its own is over too if the connection `was_ready` to say it; before that the provider
  /// still holds the request and sends it on the next connection.
  fn drop_turn(&mut self, was_ready: bool) {
    if std::mem::take(&mut self.turns.user_speaking) {
      // They were speaking until now, however long ago it began.
      self.last_speech = Instant::now();
    }
    self.turns.assistant_turn_open = false;
    self.turns.awaited_line = None;
    self.turns.front_again = false;
    self.turns.onset_moved = None;
    self.work = BackendWork::default();
    if was_ready {
      self.turns.speaking_alone = false;
      self.turns.button_pending = false;
      let announcing = std::mem::take(&mut self.turns.announcing);
      self.requeue(announcing);
      self.schedule_updates();
    }
  }

  /// Puts an announcement that was not told to its end back before any newer news about the same agents.
  fn requeue(&mut self, announcing: Vec<Held>) {
    if announcing.is_empty() {
      return;
    }
    // It did not reach the person, so the next review must not count it as told.
    for held in &announcing {
      if let Some(address) = held.address() {
        self.follows.untell(address, &held.text);
      }
    }
    let held = std::mem::take(&mut self.pending);
    for entry in announcing.into_iter().chain(held) {
      enqueue(&mut self.pending, entry);
    }
  }

  fn schedule_reconnect(&mut self) {
    let Some(current) = &self.reconnect else {
      return;
    };
    let delay = RECONNECT_DELAYS
      .get(current.attempt)
      .or(RECONNECT_DELAYS.last())
      .copied()
      .unwrap_or(Duration::from_secs(1));
    if current.started.elapsed() + delay > RECONNECT_WINDOW {
      tracing::warn!(attempts = current.attempt, reason = %current.reason, "reconnect gave up");
      let reason = current.reason.clone();
      self.teardown(Phase::Error(format!("Connection lost: {reason}")));
      return;
    }
    let generation = self.generation;
    let internal = self.internal.clone();
    let timer = Task::spawn(async move {
      tokio::time::sleep(delay).await;
      let _ = internal.send(Internal::ReconnectDue { generation });
    });
    if let Some(current) = &mut self.reconnect {
      current.timer = Some(timer);
    }
  }

  /// Reopens the same provider, which resumes the conversation.
  fn attempt_reconnect(&mut self) {
    let Some(provider) = self.provider.clone() else {
      return;
    };
    let Some(current) = &mut self.reconnect else {
      return;
    };
    if self.turns.handshake.is_some() {
      return;
    }
    current.attempt += 1;
    tracing::info!(attempt = current.attempt, "reconnect attempt");
    self.renew_prompt(&provider);
    self.attach(provider.connect());
  }

  fn reconnected(&mut self) {
    self.turns.rest.state = RestState::Awake;
    self.turns.handshake = None;
    if self.feed.borrow().hold {
      tracing::debug!("the connection is ready: the held microphone audio goes first");
      self.feed.send_modify(|feed| feed.hold = false);
    }
    let Some(current) = self.reconnect.take() else {
      return;
    };
    tracing::info!(
      attempt = current.attempt,
      seconds = current.started.elapsed().as_secs(),
      "reconnected"
    );
    self.notice("Reconnected.");
  }

  // MARK: Resting

  /// The provider's connection may rest while nobody speaks.
  fn rests(&self) -> bool {
    crate::provider::info(&self.config.profile.provider).is_some_and(|info| info.rests)
  }

  /// The microphone carried sound: the person speaks, which wakes a resting connection.
  fn heard(&mut self) {
    if self.chat.is_none() && self.provider.is_some() {
      // Live reports speech only once the first words are transcribed. Do not refresh under those words.
      if self.turns.connected_voice.is_some() && self.config.audio.io.speech_gate {
        self.last_speech = Instant::now();
      }
      self.stir();
      self.wake("the person speaks");
    }
  }

  /// Something happened: the quiet before a rest starts again.
  fn stir(&mut self) {
    if !self.rests() {
      return;
    }
    self.turns.rest.stirred = Some(Instant::now());
    if self.turns.rest.check.is_none() && matches!(self.turns.rest.state, RestState::Awake) {
      self.schedule_rest_check(REST_AFTER);
    }
  }

  fn schedule_rest_check(&mut self, after: Duration) {
    let generation = self.generation;
    let internal = self.internal.clone();
    self.turns.rest.check = Some(Task::spawn(async move {
      tokio::time::sleep(after).await;
      let _ = internal.send(Internal::RestCheck { generation });
    }));
  }

  fn waiting_for_reply(&self) -> bool {
    self
      .provider
      .as_ref()
      .is_some_and(|provider| provider.waiting_for_reply())
  }

  /// Something is under way or still to come: the conversation is not quiet.
  fn busy(&self) -> bool {
    self.chat.is_some() || self.has_news() || self.turn_in_progress()
  }

  fn turn_in_progress(&self) -> bool {
    let turns = &self.turns;
    self.phase() != Phase::Listening
      || self.reconnect.is_some()
      || turns.user_speaking
      || self.waiting_for_reply()
      || turns.assistant_turn_open
      || turns.speaking_alone
      || turns.ending
      || turns.button_pending
      || turns.finish.is_some()
      || !self.tools.is_empty()
      || self.work.working
      || self.playing()
  }

  /// Rests the connection once the conversation has been quiet for [`REST_AFTER`]; looks again otherwise.
  fn rest_check(&mut self, generation: u64) {
    if generation != self.generation {
      return;
    }
    self.turns.rest.check = None;
    if !matches!(self.turns.rest.state, RestState::Awake) || self.provider.is_none() {
      return;
    }
    if self.busy() {
      self.turns.rest.stirred = Some(Instant::now());
      self.schedule_rest_check(REST_POLL);
      return;
    }
    let quiet = self.turns.rest.stirred.map_or(Duration::ZERO, |at| at.elapsed());
    if quiet < REST_AFTER {
      self.schedule_rest_check(REST_AFTER.saturating_sub(quiet));
      return;
    }
    tracing::info!(seconds = REST_AFTER.as_secs(), "nobody spoke; the connection rests");
    self.rest();
  }

  /// Drops the connection while nobody speaks; everything else stays as it is, and the microphone is held.
  fn rest(&mut self) {
    if self.provider.is_none() {
      return;
    }
    self.turns.rest.state = RestState::Resting;
    // The turn the person moved in is over: the prompt read again on the way back names that agent.
    self.turns.front_moved = false;
    // Words still due went with the connection.
    self.turns.awaited_line = None;
    self.feed.send_modify(|feed| feed.hold = true);
    // No reconnect follows: the microphone or new text wakes it.
    self.drop_connection();
    self.turns.meter.down();
  }

  // MARK: Usage

  /// Starts counting what the conversation takes, reported once a second while it is open.
  fn open_meter(&mut self) {
    self.turns.meter.open();
    self.schedule_meter();
  }

  fn schedule_meter(&mut self) {
    let generation = self.generation;
    let internal = self.internal.clone();
    self.turns.meter.tick = Some(Task::spawn(async move {
      let mut every = tokio::time::interval_at(Instant::now() + USAGE_EVERY, USAGE_EVERY);
      loop {
        every.tick().await;
        if internal.send(Internal::UsageTick { generation }).is_err() {
          return;
        }
      }
    }));
  }

  /// Reports what the open conversation has taken so far ([`SessionEvent::Usage`]).
  fn report_usage(&self) {
    if self.phase().is_active() {
      self.emit(SessionEvent::Usage(self.usage()));
    }
  }

  /// What the open conversation has taken so far.
  fn usage(&self) -> Usage {
    let prices = crate::provider::info(&self.config.profile.provider).and_then(|info| info.voice_prices);
    // A voice model that holds the conversation itself reports no token counts: the context is estimated from the
    // text it was given, the conversation record capped as it is after a rest. A delegating provider's backend holds
    // it in a way the session cannot see, so it gets no estimate.
    let record = (!self.delegates()).then(|| self.memory.running_len());
    let resting = !matches!(self.turns.rest.state, RestState::Awake);
    self.turns.meter.usage(prices, record, resting)
  }

  // MARK: Context

  /// What the model holds, as Markdown for a person to read ([`super::Session::context`]): built from what the
  /// session already has, never asked of the provider. Holds no secrets: the instructions carry none.
  fn context(&self) -> String {
    let mut doc = String::from("# What the model holds\n\n");
    if !self.phase().is_active() {
      doc.push_str("Voice is off.\n\n## Conversation memory\n\n");
      let memory = self.memory.prompt_sections_for(self.config.profile.herdr.enabled);
      if let Some(sections) = &memory {
        doc.push_str(&nested(sections, 2));
      }
      if let Some((record, _)) = self.memory.running_markdown() {
        doc.push_str("\n\n## The conversation so far\n\n");
        doc.push_str(&record);
      } else if memory.is_none() {
        doc.push_str("Nothing said yet.");
      }
      doc.push('\n');
      return doc;
    }
    let record = self.memory.running_markdown();
    let record_bytes = record.as_ref().map_or(0, |(_, bytes)| *bytes);
    let usage = self.usage();
    let provider = crate::provider::info(&self.config.profile.provider)
      .map_or(self.config.profile.provider.as_str(), |info| info.name);
    let model = self.config.profile.provider_settings().model;
    let open = usage.open.as_secs();
    let size = usage.context_chars.map_or_else(
      || "no character count".to_owned(),
      |chars| format!("{chars} characters"),
    );
    let connection = if usage.resting { "resting" } else { "connected" };
    let _ = writeln!(
      doc,
      "{provider}, {model} · open {}:{:02} · {size} · connection {connection}\n",
      open / 60,
      open % 60
    );
    let (instructions, note) = self.turns.meter.given();
    if let Some(voice) = &self.turns.connected_voice {
      doc.push_str("## Voice instructions\n\n");
      doc.push_str(&nested(&prompts::paced_voice_instructions(voice, self.speed), 2));
      doc.push_str("\n\n## Backend instructions\n\n");
    } else {
      doc.push_str("## Instructions\n\n");
    }
    if instructions.is_empty() {
      doc.push_str("Not given yet: the conversation is still opening.\n");
    } else {
      doc.push_str(&nested(instructions, 2));
      doc.push('\n');
    }
    if let Some(note) = note {
      doc.push_str("\n### Since this conversation opened\n\n");
      doc.push_str(note);
      doc.push('\n');
    }
    doc.push_str("\n## The conversation so far\n\n");
    match record {
      Some((record, _)) => {
        doc.push_str(&record);
        doc.push('\n');
      }
      None => doc.push_str("Nothing said yet.\n"),
    }
    if record_bytes > HISTORY_CHARS {
      let _ = writeln!(
        doc,
        "\nA reconnect carries the last {HISTORY_CHARS} of these {record_bytes} characters."
      );
    }
    doc
  }

  /// Starts over with nothing carried over ([`super::Session::reset_context`]): the memory and the running record
  /// go without being compacted, a compaction under way is dropped, and an open conversation reopens empty as a new
  /// one with the provider. Digests stay: they describe the agents.
  fn reset_context(&mut self) {
    tracing::info!("the conversation memory is reset");
    self.compaction = None;
    if let Some(reply) = self.chat.as_mut().and_then(|chat| chat.reply.take()) {
      let _ = reply.send(Err("The conversation was reset before the reply arrived.".to_owned()));
    }
    let open = self.phase().is_active();
    if open || self.chat.is_some() {
      // Keep audio and tool connections, as a reopen for changed voice settings does; nothing is said for it.
      self.end_session(if open { Phase::Connecting } else { Phase::Idle }, true);
    }
    self.memory.forget();
    self.history.clear();
    self.follows.clear();
    self.digests.forget_conversation();
    self.background.reset();
    self.pending.clear();
    self.timers.clear();
    self.emit(SessionEvent::NotificationsCleared);
    if open {
      self.begin_voice(Opener::Reopen);
    }
  }

  /// Connects a resting conversation again; `why` is for the log. The phase does not change.
  fn wake(&mut self, why: &str) {
    if !matches!(self.turns.rest.state, RestState::Resting) {
      return;
    }
    let Some(provider) = self.provider.clone() else {
      return;
    };
    tracing::info!(why, "the resting connection wakes");
    self.renew_record();
    self.renew_prompt(&provider);
    self.attach(provider.connect());
    self.turns.rest.state = RestState::Waking;
  }

  /// Readies the provider for a connection after the first. The conversation so far goes along, as the service may
  /// not have kept it, and the memory is dated as of now. What the prompt says about the agents is read again
  /// meanwhile and follows as soon as it is known.
  fn renew_prompt(&mut self, provider: &Arc<dyn VoiceProvider>) {
    self.renew_instructions(provider);
    provider.send_history(self.memory.running_history().unwrap_or_default());
    self.refresh_facts();
  }

  /// Gives the provider the session's instructions with the memory as it is now.
  fn renew_instructions(&mut self, provider: &Arc<dyn VoiceProvider>) {
    let instructions = self.with_memory(&self.turns.base);
    self.turns.memory_changed = false;
    self.turns.meter.instructions(&instructions);
    provider.send_instructions(instructions);
  }

  /// Reads again what the prompt states as current: it dates from when the conversation opened or its tools last
  /// changed.
  fn refresh_facts(&mut self) {
    if self.tool_sync.is_some() {
      // The listing under way reads them too.
      return;
    }
    let registry = self.registry.clone();
    let prune = !self.digests.is_empty();
    let timers = !(self.timers.is_empty() && self.follows.is_empty());
    let generation = self.generation;
    let revision = self.tool_revision;
    let internal = self.internal.clone();
    self.turns.refresh = Some(Task::spawn(async move {
      let facts = Facts::read(&registry, prune, timers).await;
      let _ = internal.send(Internal::Refreshed {
        generation,
        revision,
        facts,
      });
    }));
  }

  fn refreshed(&mut self, revision: u64, facts: Facts) {
    self.turns.refresh = None;
    if revision != self.tool_revision {
      // A newer listing brings its own.
      return;
    }
    self.install_facts(facts);
    if let Some(provider) = self.provider.clone() {
      provider.update_tools(self.tool_update());
    }
  }

  /// Takes facts just read into the prompt, for the next [`Self::tool_update`].
  fn install_facts(&mut self, facts: Facts) {
    if let Some(live) = facts.live {
      self.digests.retain(&live);
    }
    if let Some(timed) = &facts.timed {
      self.timers.retain(timed);
      self.follows.retain(timed);
    }
    self.turns.guidance = facts.guidance;
    self.drop_front_note();
  }

  /// Withdraws the last note about the agent in front, once the prompt names that agent itself. A note of this very
  /// turn stays: the person just moved, and the prompt cannot say so.
  fn drop_front_note(&mut self) {
    if self.turns.front_moved || (self.chat.is_none() && self.turns.meter.given().1.is_none()) {
      return;
    }
    self.turns.meter.clear_note();
    if let Some(provider) = &self.provider {
      provider.clear_context();
    }
  }

  // MARK: Listening, buttons, and the end

  fn apply_mute(&self) {
    if let Some(audio) = &self.audio {
      audio.device.set_muted(self.muted);
    }
  }

  /// The person takes part (spoke, typed, or unmuted): a button reply or an announcement becomes a normal session.
  fn join_in(&mut self) {
    if self.turns.speaking_alone {
      tracing::info!("the person joined in; this is a normal session now");
      self.turns.speaking_alone = false;
      self.turns.button_pending = false;
      self.turns.finish = None;
    }
  }

  fn change_surface(&mut self, surface: Surface) {
    if self.voice_surface == surface {
      return;
    }
    tracing::info!(?surface, "voice moved to another device");
    self.voice_surface = surface;
    if self.chat.is_none()
      && let Some(provider) = self.provider.clone()
    {
      // A later focus note can replace the live context. Keep the new fact in the instructions too.
      self.renew_instructions(&provider);
      provider.send_context(prompts::surface_note(surface));
    }
  }

  fn run_button(&mut self, id: &str, surface: Surface) -> bool {
    if self.presence == Presence::Background {
      return false;
    }
    let Some(button) = self.config.profile.buttons.iter().find(|button| button.id == id) else {
      return false;
    };
    if !self.phase().is_active() {
      self.start(Opener::Button(button.instruction.clone()), surface);
    } else if self.provider.is_some() && self.chat.is_none() {
      let request = prompts::button_request(&button.instruction, &self.language_rule());
      self.change_surface(surface);
      self.send_button(request);
    } else {
      self.turns.button_queued = Some(button.instruction.clone());
      self.change_surface(surface);
    }
    true
  }

  fn ask_button(&mut self, instruction: &str) {
    self.send_button(prompts::button_request(instruction, &self.language_rule()));
  }

  fn send_button(&mut self, request: String) {
    // Wake before recording the request so a reconnect doesn't treat it as already answered.
    self.wake("a message from the app");
    self.turns.button_pending = true;
    if let Some(log) = self.memory.log() {
      log.app("the person ran a button");
    }
    self.send_follow_up(request);
  }

  /// A response ended: an ending, or what the assistant says on its own, waits for its audio to play out once nothing
  /// else is running.
  fn turn_done(&mut self) {
    if self.turns.assistant_spoke {
      // Watch's announcement has been told.
      self.turns.announcing.clear();
    }
    if self.turns.finish.is_some() || !self.tools.is_empty() {
      return;
    }
    self.turns.button_pending = false;
    let generation = self.generation;
    if self.turns.ending {
      self.turns.finish = Some(self.after_playback(FAREWELL_DRAIN, Internal::EndNow { generation }));
    } else if self.turns.speaking_alone {
      self.turns.finish = Some(self.after_playback(REPLY_DRAIN, Internal::Played { generation }));
    }
  }

  /// What the assistant said on its own has played: the conversation goes on as a normal one, open until the person
  /// ends it.
  fn played(&mut self) {
    self.turns.finish = None;
    self.turns.button_pending = false;
    if std::mem::take(&mut self.turns.speaking_alone) {
      tracing::info!("the assistant has said its piece");
    }
  }

  /// The model ended the conversation: acknowledge the call without asking for an answer, let the farewell play,
  /// then end as an idle return (watching or idle).
  fn end_conversation(&mut self, call_id: String, arguments: &str) {
    let Some(provider) = self.provider.clone() else {
      return;
    };
    let reason = serde_json::from_str::<serde_json::Value>(arguments)
      .ok()
      .and_then(|value| {
        value
          .get("reason")
          .and_then(serde_json::Value::as_str)
          .map(str::to_owned)
      });
    tracing::info!(
      reason = reason.as_deref().unwrap_or(""),
      "the model ends the conversation"
    );
    self.emit(SessionEvent::Tool {
      name: prompts::END_CONVERSATION.to_owned(),
      state: ToolState::Started {
        id: call_id.clone(),
        arguments: prompts::compact_arguments(arguments),
      },
    });
    provider.acknowledge_function(call_id.clone(), prompts::END_CONVERSATION_OUTPUT.to_owned());
    self.emit(SessionEvent::Tool {
      name: prompts::END_CONVERSATION.to_owned(),
      state: ToolState::Finished {
        id: call_id,
        output: prompts::END_CONVERSATION_OUTPUT.to_owned(),
        is_error: false,
      },
    });
    if self.turns.ending {
      return;
    }
    self.turns.ending = true;
    self.turns.button_pending = false;
    self.turns.finish = None;
    let generation = self.generation;
    let internal = self.internal.clone();
    self.turns.end_fallback = Some(Task::spawn(async move {
      tokio::time::sleep(FAREWELL_LIMIT).await;
      let _ = internal.send(Internal::EndNow { generation });
    }));
  }

  /// `turn_on_watch` and `turn_off_watch`: Watch on or off as the person asked by voice. The conversation stays
  /// open, and nothing that happened before is newly announced.
  fn watch_tool(&mut self, call_id: String, arguments: &str, on: bool) {
    let name = if on {
      prompts::TURN_ON_WATCH
    } else {
      prompts::TURN_OFF_WATCH
    };
    self.emit(SessionEvent::Tool {
      name: name.to_owned(),
      state: ToolState::Started {
        id: call_id.clone(),
        arguments: prompts::compact_arguments(arguments),
      },
    });
    let changed = self.change_watch(on);
    if changed {
      self.refresh_watch_prompt();
    }
    let output = match (on, changed) {
      (true, true) => prompts::WATCH_TURNED_ON,
      (true, false) => prompts::WATCH_ALREADY_ON,
      (false, true) => prompts::WATCH_TURNED_OFF,
      (false, false) => prompts::WATCH_ALREADY_OFF,
    };
    self.finish_builtin(name, call_id, arguments, output.to_owned());
  }

  /// Answers a session-built-in call that ran in the actor, as [`Self::complete_tool`] answers a source's.
  fn finish_builtin(&mut self, name: &str, call_id: String, arguments: &str, output: String) {
    let compact = prompts::compact_arguments(arguments);
    tracing::info!(
      tool = name,
      arguments = compact.as_deref().unwrap_or(""),
      result = %shorten(&output, 300),
      "tool result"
    );
    if let Some(log) = self.memory.log() {
      log.tool(name, compact.as_deref(), &output, false);
    }
    self.emit(SessionEvent::Tool {
      name: name.to_owned(),
      state: ToolState::Finished {
        id: call_id.clone(),
        output: shorten(&output, 160),
        is_error: false,
      },
    });
    self.send_output(call_id, output);
  }

  /// Sends `message` once playback has been quiet for a moment, or after `limit`.
  fn after_playback(&self, limit: Duration, message: Internal) -> Task {
    let device = self.audio.as_ref().map(|audio| audio.device.clone());
    let internal = self.internal.clone();
    Task::spawn(async move {
      let deadline = Instant::now() + limit;
      let mut quiet_since: Option<Instant> = None;
      loop {
        // Audio queued and not yet heard always plays out (a flush ends it); the limit covers devices that cannot
        // tell and sound that never settles.
        let queued = device
          .as_ref()
          .and_then(|device| device.playback())
          .is_some_and(|playback| playback.played < playback.queued);
        let now = Instant::now();
        if now >= deadline && (!queued || now >= deadline + PLAYOUT_CAP) {
          break;
        }
        let level = device.as_ref().map_or(0.0, |device| device.levels().output);
        if queued || level > QUIET_LEVEL {
          quiet_since = None;
        } else if quiet_since.get_or_insert_with(Instant::now).elapsed() >= QUIET_FOR {
          break;
        }
        tokio::time::sleep(DRAIN_POLL).await;
      }
      let _ = internal.send(message);
    })
  }

  // MARK: Provider events

  /// More of what the assistant is saying: the open line grows.
  fn assistant_delta(&mut self, delta: String) {
    self.assistant_said();
    let continuing = std::mem::replace(&mut self.turns.assistant_turn_open, true);
    self.last_speech = Instant::now();
    let line = if let Some(mut line) = self.open_line.take() {
      line.text.push_str(&delta);
      line
    } else {
      self.next_line += 1;
      // The audio may have been cut before its first word arrived. Keep its frozen position.
      if self.chat.is_none() && !continuing {
        self.next_speech();
      }
      if self.chat.is_none() && self.playback().is_some() {
        // Before the text, so the panel never shows words not yet heard.
        self.speech.line = Some(self.next_line);
        self.speech.shown = Some(0);
        self.emit(SessionEvent::Spoken {
          line: self.next_line,
          chars: 0,
        });
      }
      let line = self.next_line;
      if self.chat.is_none() {
        self.show_for_line(line);
      }
      OpenLine {
        id: line,
        text: delta,
        heard: None,
      }
    };
    if self.speech.line == Some(line.id) {
      self.speech.text.clone_from(&line.text);
    }
    self.emit(SessionEvent::Transcript(TranscriptLine {
      id: line.id,
      role: Role::Assistant,
      text: line.text.clone(),
      is_final: false,
    }));
    self.open_line = Some(line);
  }

  /// Logs how long the audio of the answer that ended is, against its text, at debug.
  fn log_answer_audio(&mut self) {
    let samples = std::mem::take(&mut self.answer_samples);
    if samples > 0 {
      let chars = self.open_line.as_ref().map_or(0, |line| line.text.chars().count());
      tracing::debug!(
        audio_ms = samples / 24,
        chars,
        speed = self.speed.value(),
        "answer audio"
      );
    }
  }

  fn hosted_tool(&self, name: String, state: ToolState) {
    self.emit(SessionEvent::Tool { name, state });
  }

  /// Stop at detection, not when a transcript or an answer arrives. This does not admit words, create a new
  /// request, or grant permission to use the current foreground agent.
  fn interrupt_output(&mut self) {
    tracing::debug!(playing = self.playing(), "speech detected: playback is flushed");
    self.flush_playback();
    self.turns.output_cut = true;
    self.turns.user_speaking = !self.muted;
    self.set_phase(Phase::Listening);
    if !self.muted {
      // The provider can accept the speech only as its words end, too late for the answer to know what is in front.
      self.turns.onset_moved = self.turns.onset_moved.or(Some(false));
      self.check_front(false);
    }
  }

  fn ignored_speech(&mut self) {
    self.turns.output_cut = false;
    self.turns.user_speaking = false;
    self.turns.onset_moved = None;
    self.last_speech = Instant::now();
    self.set_phase(if self.has_foreground_tools() || self.work.working {
      Phase::Thinking
    } else {
      Phase::Listening
    });
  }

  /// A new request begins. Its words, its answer and its calls follow in any order, so what is left of the earlier
  /// request ends here.
  fn accepted_speech(&mut self) {
    self.new_turn();
    self.join_in();
    self.turns.user_speaking = !self.muted;
    self.last_speech = Instant::now();
    if !std::mem::take(&mut self.turns.output_cut) {
      self.flush_playback();
      self.set_phase(Phase::Listening);
    }
    // An interruption can start the next turn before the previous TurnDone.
    self.turns.assistant_turn_open = false;
    // A move told since the speech was detected belongs to this request.
    self.turns.front_moved = self.turns.onset_moved.take() == Some(true);
    self.check_front(false);
    self.close_open_line();
    let line = self.new_line();
    self.turns.awaited_line = Some(line);
    if let Some(log) = self.memory.log() {
      log.expect_user(line);
    }
  }

  fn provider_event(&mut self, event: ProviderEvent) {
    if self.chat.is_some() {
      self.chat_event(event);
      return;
    }
    if !matches!(
      event,
      ProviderEvent::SpeechOnset | ProviderEvent::SpeechIgnored | ProviderEvent::RefreshHistory
    ) {
      self.stir();
    }
    match event {
      ProviderEvent::Ready => {
        if let Some(provider) = &self.provider {
          provider.set_muted(self.muted);
        }
        self.turns.meter.up();
        self.reconnected();
        if self.turns.connected_voice.is_some() {
          // Allow time for held microphone audio to reach the model before another refresh.
          self.last_speech = Instant::now();
          if self.phase() == Phase::Thinking {
            // Text sent during the handshake still awaits its answer.
            return;
          }
        }
        self.set_phase(if self.has_foreground_tools() {
          Phase::Thinking
        } else {
          Phase::Listening
        });
      }
      ProviderEvent::SpeechOnset => self.interrupt_output(),
      ProviderEvent::SpeechIgnored => self.ignored_speech(),
      ProviderEvent::Audio(pcm) => {
        self.answer_samples += u64::try_from(pcm.len()).unwrap_or(u64::MAX);
        self.assistant_said();
        self.turns.output_cut = false;
        self.turns.assistant_turn_open = true;
        self.last_speech = Instant::now();
        self.play(pcm);
        self.set_phase(Phase::Speaking);
      }
      ProviderEvent::Silence(pcm) => self.play_pause(pcm),
      ProviderEvent::UserSpeechStarted => self.accepted_speech(),
      ProviderEvent::UserSpeechStopped => {
        self.turns.user_speaking = false;
        self.last_speech = Instant::now();
      }
      ProviderEvent::UserTranscript(text) => self.user_transcript(&text),
      ProviderEvent::UserRecord(text) => {
        let line = self.new_line();
        self.record_user(line, text);
      }
      ProviderEvent::AssistantDelta(delta) => self.assistant_delta(delta),
      ProviderEvent::TurnDone => {
        self.log_answer_audio();
        self.close_open_line();
        self.speech.complete();
        self.speech_tick();
        if self.playback().is_none() {
          // Without playback positions the answer ends with its text.
          self.end_showing();
        }
        if std::mem::take(&mut self.turns.assistant_turn_open) {
          self.last_speech = Instant::now();
        }
        if !self.has_foreground_tools() {
          self.set_phase(Phase::Listening);
        }
        self.turn_done();
      }
      ProviderEvent::FunctionCall {
        call_id,
        name,
        arguments,
      } => self.function_call(call_id, name, arguments),
      ProviderEvent::Working(working) => self.backend_work(working),
      ProviderEvent::RefreshHistory => {
        if let Some(provider) = self.provider.clone() {
          if self.turns.memory_changed {
            // The lines that left the record are only in the memory now.
            self.renew_instructions(&provider);
          }
          provider.send_history(self.memory.running_history().unwrap_or_default());
        }
      }
      ProviderEvent::HostedToolDone(name) => self.hosted_tool(name, ToolState::HostedDone),
      ProviderEvent::HostedTool(name) => {
        tracing::debug!(tool = %name, "the provider runs a tool of its own");
        self.set_phase(Phase::Thinking);
        self.hosted_tool(name, ToolState::Hosted);
      }
      ProviderEvent::Error(message) => {
        tracing::warn!(%message, "provider error");
        self.notice(message);
      }
      ProviderEvent::Closed(reason) => self.connection_lost(reason),
    }
  }
}

/// `text` with its Markdown headings lowered by `levels`, so they nest under a section of a larger document.
fn nested(text: &str, levels: usize) -> String {
  let deeper = "#".repeat(levels);
  text
    .lines()
    .map(|line| {
      if line.starts_with('#') {
        format!("{deeper}{line}")
      } else {
        line.to_owned()
      }
    })
    .collect::<Vec<_>>()
    .join("\n")
}

/// Calls the source's watch, keeps the cursor, and repeats. Failures back off 5 s to 60 s without telling anyone.
async fn watch_loop(source: Arc<dyn ToolSource>, key: Arc<str>, internal: mpsc::UnboundedSender<Internal>) {
  let mut cursor: Option<String> = None;
  let mut backoff = WATCH_BACKOFF_START;
  loop {
    let error = match tokio::time::timeout(WATCH_TIMEOUT, source.watch(cursor.clone(), WATCH_WAIT)).await {
      Ok(Ok(mut reply)) => {
        cursor = Some(std::mem::take(&mut reply.cursor));
        if !reply.started.is_empty() {
          let event = workspace::Event::Started {
            source: key.clone(),
            agents: std::mem::take(&mut reply.started),
          };
          if internal.send(Internal::Workspace(event)).is_err() {
            return;
          }
        }
        backoff = WATCH_BACKOFF_START;
        if !reply.updates.is_empty() {
          tracing::info!(source = source.label(), count = reply.updates.len(), "watch updates");
          let message = Internal::Updates {
            source: key.clone(),
            updates: Update::of_reply(reply),
          };
          if internal.send(message).is_err() {
            return;
          }
        }
        continue;
      }
      Ok(Err(error)) => error,
      Err(_) => format!("no answer within {} s", WATCH_TIMEOUT.as_secs()),
    };
    tracing::info!(source = source.label(), %error, retry_seconds = backoff.as_secs(), "watch failed");
    tokio::time::sleep(backoff).await;
    backoff = (backoff * 2).min(WATCH_BACKOFF_MAX);
  }
}

/// One line of the everyday log per report: the agent it is about and what became of it.
fn log_report(agent: Option<&Mention>, outcome: &str) {
  tracing::info!(
    agent = agent.map(|agent| agent.address.as_str()),
    project = agent.map(|agent| agent.project.as_str()),
    state = agent.map(|agent| agent.state.as_str()),
    outcome,
    "agent report"
  );
}

/// Only newer news of the same kind supersedes queued news about an agent. A followed agent's news must not swallow
/// the answer to a scheduled check, or vice versa.
fn enqueue(queue: &mut Vec<Held>, held: Held) {
  if let Some(address) = held.address()
    && let Some(slot) = queue
      .iter_mut()
      .find(|queued| queued.address() == Some(address) && queued.timer == held.timer)
  {
    *slot = held;
    return;
  }
  queue.push(held);
}

fn cap(text: String) -> String {
  if text.chars().count() <= MAX_OUTPUT {
    return text;
  }
  let head: String = text.chars().take(MAX_OUTPUT).collect();
  format!("{head}\n…[truncated]")
}

/// The voice settings that differ between `old` and `new`, by name, for the log.
fn changed_voice_settings(old: &ResolvedProfile, new: &ResolvedProfile) -> Vec<&'static str> {
  let (before, after) = (old.profile.provider_settings(), new.profile.provider_settings());
  [
    ("provider", old.profile.provider != new.profile.provider),
    ("model", before.model != after.model),
    ("voice", before.voice != after.voice),
    ("language", before.language_hint != after.language_hint),
    ("reasoning", before.reasoning != after.reasoning),
    ("web search", before.web_search != after.web_search),
    ("x search", before.x_search != after.x_search),
    ("speed", before.speed != after.speed),
    (
      "instructions",
      old.profile.own_instructions() != new.profile.own_instructions(),
    ),
  ]
  .into_iter()
  .filter_map(|(name, changed)| changed.then_some(name))
  .collect()
}

/// A tool's name for the log.
fn tool_name(tool: &ProviderTool) -> String {
  match tool {
    ProviderTool::Function(spec) => spec.name.clone(),
    ProviderTool::RemoteMcp { label, .. } => format!("mcp:{label}"),
    ProviderTool::WebSearch => "web_search".to_owned(),
    ProviderTool::XSearch => "x_search".to_owned(),
  }
}
