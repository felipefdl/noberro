//! The session task. Every state change happens here, one message at a time; timers and slow work run as tasks
//! that report back with the generation they belong to, so late reports from an ended session are dropped.

mod admission;
mod chat;
mod notifications;
mod permissions;
mod timers;
mod updates;
mod workspace;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;

use super::{Command, Phase, Role, SessionBuilder, SessionEvent, ToolState, TranscriptLine, Usage};
use crate::audio::{AudioDevice, AudioOpener, Pcm};
use crate::config::Config;
use crate::herdr_app::{self, Front, HerdrApp};
use crate::prompts::{self, shorten};
use crate::provider::{
  Delegation, FunctionSpec, ProviderEvent, ProviderFactory, ProviderTool, SessionSetup, SpeechCheck, TextProvider,
  ToolUpdate, VoiceProvider,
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
use updates::{News, Report};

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
/// How long a reconnect attempt may take to become ready.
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
/// Longest wait for a catch-up to finish playing.
const CATCH_UP_DRAIN: Duration = Duration::from_secs(60);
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
/// How often a held update looks again while the conversation is busy.
const UPDATE_POLL: Duration = Duration::from_millis(500);
/// Longest wait, as a session opens, for the agents that exist (to drop the digests of agents that are gone).
const LIVE_AGENTS_WAIT: Duration = Duration::from_secs(2);
/// Longest wait for the agent in front to resolve when a turn starts; past it nothing changes and the next turn tries
/// again.
const FRONT_RESOLVE_WAIT: Duration = Duration::from_secs(1);
/// How many characters longer than what the person said a text for an agent may be before it is sent back once. In 130
/// logged handovers by voice, 63 of the 68 texts past it asked for things the person never named.
const PADDING_ALLOWED: usize = 40;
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
    generation: u64,
    connection: u64,
  },
  ErrorShown {
    generation: u64,
  },
  /// What the assistant said on its own (a brief, Watch's announcement) has played.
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
  SpeechTick,
  WorkTick,
  SpeechReviewed(admission::Reviewed),
  ScreenReviewed(permissions::Reviewed),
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
  /// The monitor belongs to the installed tools and shared conversation, not a voice connection.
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
  /// The proposed recipient resolved, possibly before the window answered.
  CallTarget(CallTarget),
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
  /// A baseline is already in the prompt or is the agent the model just started.
  Read { front: Front, baseline: bool },
  /// The agent in front resolved, or `None` when it took longer than [`FRONT_RESOLVE_WAIT`].
  Resolved {
    handle: String,
    result: Option<Result<Mention, String>>,
  },
}

/// A closed window leaves the conversation as the only context. A timeout proves no such thing.
#[derive(Default)]
enum Foreground {
  #[default]
  Unknown,
  Absent,
  Agent(Arc<Mention>),
}

impl Foreground {
  const fn agent(&self) -> Option<&Arc<Mention>> {
    match self {
      Self::Agent(agent) => Some(agent),
      Self::Absent | Self::Unknown => None,
    }
  }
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
  /// Only the agents eligible for background reads.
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
      tokio::time::timeout(LIVE_AGENTS_WAIT, registry.agents_to_digest())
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
  /// [`workspace::Background::now`] when the call was made.
  launched: u64,
  /// The window at dispatch, before a reply can focus the recipient.
  front: Option<Arc<Mention>>,
  _task: Task,
  deadline: Option<Task>,
}

impl ToolRun {
  /// Its target or permission is still being resolved. In a voice conversation a call that runs has a deadline until
  /// it is answered with the placeholder.
  const fn unstarted(&self) -> bool {
    !self.background && self.deadline.is_none()
  }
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
  /// Connecting again, with the connect timeout.
  Waking { _timeout: Task },
}

struct Reconnect {
  started: Instant,
  reason: String,
  attempt: usize,
  /// A connect is open and waiting for the session to become ready.
  in_flight: bool,
  /// The backoff sleep, or the timeout of the attempt in flight.
  timer: Option<Task>,
}

/// Who opened the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Opener {
  /// The person (talk, toggle).
  #[default]
  Person,
  /// The same conversation opened again with the provider (changed voice settings, a reset context).
  Reopen,
  /// Watch, to announce updates.
  Watch,
  /// [`super::Session::brief`].
  Brief,
}

/// A catch-up asked for in this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CatchUp {
  /// A brief that opened the session.
  Brief,
  /// Asked for in a session already open; nothing follows.
  InSession,
}

/// An update held for the person, one per agent.
struct Held {
  /// The watcher that supplied it. A removed source's news cannot pass to a different set of tools.
  source: Arc<str>,
  update: Update,
  /// Whether this arrived while notifications for all agents were enabled.
  watch: bool,
  news: News,
  /// Captured for this report only. Not part of the persisted notification or transcript.
  detail: Option<digests::Evidence>,
}

/// What resolving a call's `agent` argument came to, for the call it belongs to. `None`: not in time.
struct CallTarget {
  generation: u64,
  request_line: u64,
  call_id: String,
  result: Option<Result<Mention, String>>,
}

/// Grok can stop playback and start the next answer before it admits the new turn.
#[derive(Default)]
enum EarlyPlayback {
  #[default]
  None,
  Cut,
  /// Samples already sent to the speaker. Never replay or flush them on admission.
  Preview(u64),
  /// A second onset cut this preview before the first verdict and transcript arrived.
  CutPreview,
}

/// What the open session is for and what happened in it so far. Reset by every start and teardown.
#[derive(Default)]
#[expect(
  clippy::struct_excessive_bools,
  reason = "independent facts about one session, each read on its own"
)]
struct Turns {
  opener: Opener,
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
  /// The assistant said something.
  assistant_spoke: bool,
  /// The catch-up waiting for its end, if any.
  catch_up: Option<CatchUp>,
  /// A catch-up to ask for once the provider exists.
  catch_up_queued: Option<CatchUp>,
  /// The assistant speaks on its own (a brief, Watch's announcement), until that has played or the person joins in.
  /// The microphone stays open throughout.
  speaking_alone: bool,
  /// Updates sent in Watch's announcement and not yet told: back to the queue if the session fails first.
  announcing: Vec<Held>,
  /// `end_conversation` was called.
  ending: bool,
  /// Waits for playback to finish, or for the end after a catch-up.
  finish: Option<Task>,
  /// Ends the conversation if `end_conversation`'s turn never finishes.
  end_fallback: Option<Task>,
  /// The provider has admitted an utterance and its end has not arrived.
  user_speaking: bool,
  early_playback: EarlyPlayback,
  /// The assistant's response is streaming.
  assistant_turn_open: bool,
  /// Delivers held updates at the next pause.
  update_timer: Option<Task>,
  /// The handle of the agent the model was last told is in front in the Herdr window, or that Noberro put in front.
  front_told: Option<String>,
  /// The actual front agent for this request, including an unchanged opening baseline.
  front: Foreground,
  /// Only a change the person made warrants a note to the model.
  front_moved: bool,
  /// The check of the agent in front in flight (reading it, then resolving it), if any.
  front_check: Option<Task>,
  /// A new request arrived during an earlier read. Sample again before releasing its calls.
  front_again: bool,
  /// Resolved calls still in `tools` so an interruption can cancel them before dispatch.
  awaiting_front: Vec<CallTarget>,
  /// Reading the prompt's facts again after the connection came back ([`Actor::refresh_facts`]).
  refresh: Option<Task>,
  /// Typed texts held until that check is over, in order, so a note about the agent in front reaches the provider
  /// first.
  held_texts: Vec<String>,
  /// The connection resting while nobody speaks.
  rest: Rest,
  /// What the conversation has taken so far.
  meter: Meter,
  /// The session's instructions without the memory sections.
  base: String,
  /// The latest accepted request. App messages and prior turns do not authorize screen access.
  asked: String,
  request_line: u64,
  padding_checked: bool,
}

/// What the Herdr window shows for an answer line.
struct Showing {
  line: u64,
  agents: Vec<Mention>,
  /// A brief over several agents, marked as the voice reaches each.
  brief: bool,
  reached: Option<usize>,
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
  /// The user was mid-utterance when that work began: those words are the request it works on.
  request_open: bool,
  /// Provisional speech and the correction barrier across calls in the same response.
  admission: admission::Admission,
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

pub(super) struct Actor {
  config: Config,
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
  /// The latest report per agent, available on request even while its digest is being made.
  pending: Vec<Held>,
  /// Agents this conversation worked with and the outstanding request, if it sent one.
  touched: HashMap<String, Option<String>>,
  recipients: permissions::Recipients,
  /// Include all agents in announcements and idle alerts. Never saved.
  watch: bool,
  /// Returns an error shown while watching to the watching phase.
  error_hold: Option<Task>,
  /// The Herdr window, while `[herdr_app]` is enabled.
  herdr: Option<HerdrApp>,
  /// The agents this turn's tool results were about, in order, without repeats.
  turn_about: Vec<Mention>,
  /// They came from an overview (`check_agents` listing several, or an announcement): the answer is a brief.
  turn_overview: bool,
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
  /// Incremented for every speech review. A result may outlive its connection.
  review_token: u64,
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
      touched: HashMap::new(),
      recipients: permissions::Recipients::default(),
      watch: false,
      error_hold: None,
      reopen: None,
      herdr: None,
      turn_about: Vec::new(),
      turn_overview: false,
      showing: None,
      speech: Speech::default(),
      speed: crate::config::Speed::NORMAL,
      answer_samples: 0,
      speech_tick: None,
      speech_logged: None,
      work: BackendWork::default(),
      review_token: 0,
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
    // Updates are collected for as long as the session runs, so a catch-up always has them.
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
      Command::Talk => {
        if self.phase().is_active() {
          self.join_in();
        } else {
          self.start(Opener::Person);
        }
      }
      Command::TalkAbout(update) => self.talk_about(&update),
      Command::Stop => self.stop(),
      Command::Toggle => {
        if self.phase().is_active() {
          self.stop();
        } else {
          self.start(Opener::Person);
        }
      }
      Command::Brief => self.brief(),
      Command::Watch(on) => self.set_watch(on),
      Command::Muted(muted) => {
        if self.muted != muted {
          self.emit(SessionEvent::Muted(muted));
        }
        self.muted = muted;
        if !muted && self.turns.speaking_alone {
          self.join_in();
        }
        self.apply_mute();
      }
      Command::Text(text) => self.send_text(&text),
      Command::Chat(text, reply, answer) => {
        let _ = reply.send(self.begin_chat(text, answer));
      }
      Command::Context(reply) => {
        let _ = reply.send(self.context());
      }
      Command::Reload(config) => self.reload(*config),
      Command::ResetContext | Command::Shutdown => {}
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
      Internal::ConnectTimeout { generation, connection } => {
        let waking = matches!(self.turns.rest.state, RestState::Waking { .. });
        if generation == self.generation && connection == self.connection && (self.reconnect.is_some() || waking) {
          tracing::info!("connect attempt timed out");
          // Ends the stream, which counts as a failed attempt.
          if let Some(provider) = &self.provider {
            provider.disconnect();
          }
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
      Internal::Updates { source, updates } => {
        if self.watches.contains_key(&source) {
          self.receive_updates(&source, updates);
        }
      }
      Internal::Focused(address) => self.turns.front_told = Some(address),
      Internal::CallTarget(target) => self.call_target(target),
      Internal::Workspace(event) => self.workspace_event(event),
      Internal::Compacted { token, result, covered } => self.compacted(token, result, covered),
      Internal::SpeechTick => self.speech_tick(),
      Internal::WorkTick => self.work_tick(),
      Internal::SpeechReviewed(reviewed) => self.speech_reviewed(reviewed),
      Internal::ScreenReviewed(reviewed) => self.screen_reviewed(reviewed),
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

  /// Records a finished user line in the transcript and the log.
  fn user_said(&mut self, text: String) {
    self.new_words();
    tracing::info!(text, "user");
    if let Some(log) = self.memory.log() {
      log.user(self.next_line + 1, &text);
    }
    if std::mem::take(&mut self.turns.padding_checked) {
      self.turns.asked.clear();
    }
    if !self.turns.asked.is_empty() {
      self.turns.asked.push(' ');
    }
    self.turns.asked.push_str(&text);
    self.turns.request_line = self.line(Role::User, text, true);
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
    self.turns.early_playback = EarlyPlayback::None;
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
    let Some(line) = self.speech.line else {
      return;
    };
    let chars = self.speech.revealed(playback.played);
    if self.speech.shown != Some(chars) {
      self.speech.shown = Some(chars);
      self.emit(SessionEvent::Spoken { line, chars });
      self.advance_showing(line, chars);
    }
    if self.speech_logged.is_none_or(|at| at.elapsed() >= SPEECH_LOG_EVERY) {
      self.speech_logged = Some(Instant::now());
      let (heard_ms, audio_ms) = self.speech.timing_ms(playback.played);
      tracing::debug!(
        heard_ms,
        audio_ms,
        chars,
        of = self.speech.text.chars().count(),
        "spoken position"
      );
    }
    if self.speech.finished(playback.played) {
      self.speech_tick = None;
      if self.showing.as_ref().is_some_and(|showing| showing.line == line) {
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

  /// A single voice model pads what it passes on with points, steps, and limits of its own, whatever its prompt says.
  /// A text much longer than the current request is sent back once; the next call goes through.
  fn declined_as_padded(&mut self, call_id: &str, name: &str, arguments: &str) -> bool {
    let Some(text) = updates::assigned_text(name, arguments) else {
      return false;
    };
    let asked = &self.turns.asked;
    if self.chat.is_some()
      || self.delegates()
      || std::mem::replace(&mut self.turns.padding_checked, true)
      || asked.is_empty()
      || text.chars().count() <= asked.chars().count() + PADDING_ALLOWED
    {
      return false;
    }
    tracing::info!(%name, "function call not run: its text asks for much more than the person did");
    self.decline(call_id, name, prompts::more_than_asked(asked));
    true
  }

  /// Answers a call that is not run with `output`.
  fn decline(&mut self, call_id: &str, name: &str, output: String) {
    self.emit(SessionEvent::Tool {
      name: name.to_owned(),
      state: ToolState::Finished {
        id: call_id.to_owned(),
        output: output.clone(),
        is_error: false,
      },
    });
    self.send_output(call_id.to_owned(), output);
  }

  /// The backend, or the model itself, calls a function.
  fn function_call(&mut self, call_id: String, name: String, arguments: String) {
    self.close_open_line();
    tracing::info!(%name, arguments = prompts::compact_arguments(&arguments).as_deref().unwrap_or(""), "function call");
    tracing::debug!(%name, %call_id, %arguments, "function call in full");
    if let Some(held) = self.hold_for_review(&name) {
      tracing::info!(%name, "holding action for speech review");
      held.push(admission::Call::New {
        call_id,
        name,
        arguments,
      });
      return;
    }
    self.dispatch_call(call_id, name, arguments);
  }

  fn dispatch_call(&mut self, call_id: String, name: String, arguments: String) {
    if self.declined_after_correction(&call_id, &name)
      || self.screen_request_missing(&call_id, &name, &arguments)
      || self.declined_as_padded(&call_id, &name, &arguments)
    {
      return;
    }
    if name == prompts::END_CONVERSATION && self.chat.is_some() {
      self.send_output(call_id, format!("Error: unknown tool {name}."));
    } else if name == prompts::END_CONVERSATION {
      self.end_conversation(call_id, &arguments);
    } else if !self.turns.offered.watch
      && matches!(
        name.as_str(),
        prompts::RECENT_UPDATES | prompts::TURN_ON_WATCH | prompts::TURN_OFF_WATCH
      )
    {
      // The provider may finish a request made before the last watcher was removed.
      self.send_output(call_id, format!("Error: unknown tool {name}."));
    } else if name == prompts::RECENT_UPDATES {
      self.recent_updates(call_id);
    } else if name == prompts::TURN_ON_WATCH {
      self.watch_tool(call_id, &arguments, true);
    } else if name == prompts::TURN_OFF_WATCH {
      self.watch_tool(call_id, &arguments, false);
    } else if self.check_recipient(&name) {
      self.check_call_target(call_id, name, arguments);
    } else {
      self.run_function(call_id, name, arguments, None);
    }
  }

  /// Resolve in parallel with the window read. Neither result alone authorizes a send.
  fn check_call_target(&mut self, call_id: String, name: String, arguments: String) {
    let target = serde_json::from_str::<serde_json::Value>(&arguments)
      .ok()
      .and_then(|value| value.get("agent")?.as_str().map(str::to_owned));
    let Some(target) = target else {
      self.run_function(call_id, name, arguments, None);
      return;
    };
    let generation = self.generation;
    let request_line = self.turns.request_line;
    let registry = self.registry.clone();
    let internal = self.internal.clone();
    let task_id = call_id.clone();
    let task = Task::spawn(async move {
      let result = tokio::time::timeout(FRONT_RESOLVE_WAIT, registry.resolve(&target))
        .await
        .ok();
      let _ = internal.send(Internal::CallTarget(CallTarget {
        generation,
        request_line,
        call_id: task_id,
        result,
      }));
    });
    self.thinking();
    self.tools.insert(
      call_id,
      ToolRun {
        name,
        arguments,
        background: false,
        launched: self.background.now(),
        front: None,
        _task: task,
        deadline: None,
      },
    );
  }

  /// A voice provider can propose a tool in the same batch as the speech that starts the front check.
  fn call_target(&mut self, target: CallTarget) {
    if target.generation != self.generation || !self.tools.contains_key(&target.call_id) {
      return;
    }
    if self.turns.front_check.is_some() {
      self.turns.awaiting_front.push(target);
      return;
    }
    if self
      .tools
      .get(&target.call_id)
      .is_some_and(|run| self.changes(&run.name))
      && let Some(held) = self.work.admission.holding()
    {
      held.push(admission::Call::Resolved(target));
      return;
    }
    let CallTarget {
      request_line,
      call_id,
      result,
      ..
    } = target;
    let Some(mut run) = self.tools.remove(&call_id) else {
      return;
    };
    if self.declined_after_correction(&call_id, &run.name)
      || self.screen_request_missing(&call_id, &run.name, &run.arguments)
    {
      return;
    }
    if request_line != self.turns.request_line && self.changes(&run.name) {
      self.decline(&call_id, &run.name, admission::OUT_OF_DATE.to_owned());
      return;
    }
    let recipient = result.and_then(Result::ok);
    if let Err(output) = self.confirm_recipient(&mut run, recipient.as_ref()) {
      tracing::info!(tool = %run.name, "function call not run: unconfirmed agent");
      self.decline(&call_id, &run.name, output);
      return;
    }
    self.run_function(call_id, run.name, run.arguments, recipient.as_ref());
  }

  /// What the user said, once their utterance ended.
  fn user_transcript(&mut self, text: &str) {
    let text = text.trim();
    if text.is_empty() {
      return;
    }
    self.join_in();
    self.last_speech = Instant::now();
    self.user_said(text.to_owned());
    if self.work.working && !std::mem::take(&mut self.work.request_open) {
      self.work.admission.correct(text);
    }
  }

  /// The backend started or finished work. While it works and the voice is quiet the session shows it as
  /// thinking: the voice model may say one line and then nothing until the result.
  fn backend_work(&mut self, working: bool) {
    self.work.working = working;
    self.work.quiet = None;
    self.work.request_open = working && self.turns.user_speaking;
    tracing::debug!(working, phase = ?self.phase(), "backend work");
    if !working {
      self.work.admission.end_work();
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
      .get(&keys::api_key(&self.config.provider))
      .map(|key| key.trim().to_owned())
      .filter(|key| !key.is_empty())
  }

  fn start(&mut self, opener: Opener) {
    if self.phase().is_active() {
      return;
    }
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
    self.recipients = permissions::Recipients::default();
    if self.memory.end() && self.compaction.is_none() {
      self.compact();
    }
    self.memory.begin();
  }

  fn begin_voice(&mut self, opener: Opener) {
    let Some(api_key) = self.api_key() else {
      let provider = &self.config.provider;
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
    self.turns = Turns {
      opener,
      opening_key: api_key,
      speaking_alone: matches!(opener, Opener::Brief | Opener::Watch),
      catch_up_queued: (opener == Opener::Brief).then_some(CatchUp::Brief),
      ..Turns::default()
    };
    self.check_front(true);
    self.open_meter();
    if let Err(error) = self.ensure_audio() {
      self.teardown(Phase::Error(format!("Audio unavailable: {error}")));
      return;
    }
    if opener == Opener::Person {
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
    let removed = self.registry.install(&prepared.registry);
    self.reconcile_watches(self.registry.watchers());
    self.sync_monitor();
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
      self.turns.default_backend = crate::provider::info(&self.config.provider)
        .and_then(|info| info.backend_models.first())
        .copied();
      self.turns.language_hint = self.config.provider_settings().language_hint;
      self.turns.own_instructions = self.config.own_instructions().map(str::to_owned);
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

  fn open_provider(&mut self, update: ToolUpdate) {
    let settings = self.config.provider_settings();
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
    let setup = SessionSetup {
      api_key: std::mem::take(&mut self.turns.opening_key),
      model: settings.model,
      voice: settings.voice,
      instructions: update.instructions,
      language_hint: settings.language_hint.filter(|hint| !hint.is_empty()),
      reasoning: settings.reasoning.unwrap_or(true),
      tools: update.tools,
      speed: settings.speed,
      delegation,
    };
    if let Some(chat) = &mut self.chat {
      let mut previous = std::mem::take(&mut chat.previous);
      let digests = self
        .turns
        .offered
        .check_agents
        .then(|| self.digests.context())
        .flatten();
      for section in [self.memory.prompt_sections(), digests].into_iter().flatten() {
        if !previous.text.is_empty() {
          previous.text.push_str("\n\n");
        }
        previous.text.push_str(&section);
      }
      match self.providers.open_chat(&self.config.provider, setup) {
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
      provider = %self.config.provider,
      model = %setup.model,
      voice = %setup.voice,
      tools = ?setup.tools.iter().map(tool_name).collect::<Vec<_>>(),
      prompt = %crate::logging::model_text(&setup.instructions),
      voice_prompt = setup.delegation.as_ref().map_or("", |delegation| delegation.voice_instructions.as_str()),
      backend_model = setup.delegation.as_ref().map_or("", |delegation| delegation.backend_model.as_str()),
      "session opens with"
    );
    let provider = match self.providers.open(&self.config.provider, setup) {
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
    if self.turns.opener == Opener::Watch {
      self.announce();
    } else {
      self.schedule_updates();
    }
    if let Some(catch_up) = self.turns.catch_up_queued.take() {
      self.ask_catch_up(catch_up);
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
    if !offered.can_read_front() {
      self.turns.front_moved = false;
      self.turns.front = Foreground::Unknown;
      self.turns.front_told = None;
      self.drop_front_note();
    }
    let own = self.turns.own_instructions.as_deref();
    let voice_instructions = self.turns.default_backend.filter(|_| self.chat.is_none()).map(|_| {
      let mut services = self.registry.services();
      for tool in &tools {
        if let ProviderTool::RemoteMcp { label, .. } = tool {
          services.push(label.clone());
        }
      }
      prompts::voice_instructions(offered, &services, &self.language_rule(), own)
    });
    // Each role keeps its own fixed policy even when the person has added preferences.
    let mut instructions = if self.chat.is_some() {
      prompts::chat_instructions(offered, own)
    } else if voice_instructions.is_some() {
      prompts::backend_with_preferences(offered, own)
    } else {
      prompts::single_voice_instructions(offered, own)
    };
    if !self.turns.guidance.is_empty() {
      instructions.push_str("\n\n");
      instructions.push_str(&prompts::tool_guidance_section(&self.turns.guidance));
    }
    instructions.push_str("\n\n");
    instructions.push_str(&prompts::updates_section(self.watch, offered));
    if let Some(language) = self.turns.language_hint.as_deref().filter(|hint| !hint.is_empty()) {
      // Without this a session that opens by speaking first (an announcement, a catch-up) starts in English.
      instructions.push_str("\n\n");
      instructions.push_str(&prompts::language_section(language));
    }
    if self.chat.is_some() {
      return ToolUpdate {
        tools,
        instructions,
        voice_instructions: None,
      };
    }
    if voice_instructions.is_some() {
      instructions = format!("{}\n\n{instructions}", prompts::backend_context(offered));
    }
    self.turns.base = instructions;
    self.digests.published();
    let instructions = self.with_memory(&self.turns.base);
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
    if self.turns.offered.check_agents
      && let Some(context) = self.digests.context()
    {
      instructions.push_str("\n\n");
      instructions.push_str(&context);
    }
    let Some(memory) = self.memory.prompt_sections() else {
      return instructions;
    };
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
    if !self.watches.is_empty() {
      let check_agents = self.registry.offers("check_agents");
      for (name, description) in [
        (
          prompts::RECENT_UPDATES,
          prompts::recent_updates_description(check_agents),
        ),
        (prompts::TURN_ON_WATCH, prompts::TURN_ON_WATCH_DESCRIPTION),
        (prompts::TURN_OFF_WATCH, prompts::TURN_OFF_WATCH_DESCRIPTION),
      ] {
        tools.push(ProviderTool::Function(FunctionSpec {
          name: name.to_owned(),
          description: description.to_owned(),
          parameters: serde_json::json!({"type": "object", "properties": {}, "additionalProperties": false}),
        }));
      }
    }
    if self.registry.offers("check_agents") {
      tools.extend(timers::tools());
    }
    let builtin = [
      prompts::END_CONVERSATION,
      prompts::RECENT_UPDATES,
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
        .map(ProviderTool::Function),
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
    if self.config.app.agent_delivery == crate::config::AgentDelivery::Notifications {
      self.deliver_idle_updates();
    }
  }

  /// Where the app rests without a session: watching or idle.
  const fn rest_phase(&self) -> Phase {
    if self.watch { Phase::Watching } else { Phase::Idle }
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
    let admission = std::mem::take(&mut self.work).admission;
    if restart {
      self.work.admission = admission.carried();
    }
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

  fn reload(&mut self, config: Config) {
    let old = std::mem::replace(&mut self.config, config);
    let provider_changed = old.provider != self.config.provider
      || old.provider_settings() != self.config.provider_settings()
      || old.own_instructions() != self.config.own_instructions();
    let tools_changed = old.agents != self.config.agents
      || old.screen != self.config.screen
      || old.mcp_servers != self.config.mcp_servers
      || tools_window(&old) != tools_window(&self.config);
    if provider_changed && !tools_changed {
      self.sync_monitor();
    }
    if old.herdr_app != self.config.herdr_app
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
            self.config.provider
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
        let provider = &self.config.provider;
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
    let settings = &self.config.herdr_app;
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
    self.turns.asked.clear();
    self.turn_about.clear();
    self.turn_overview = false;
  }

  /// The provider's voice model hands its work to a backend model.
  fn delegates(&self) -> bool {
    crate::provider::info(&self.config.provider).is_some_and(|info| !info.backend_models.is_empty())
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
    self.turns.asked.clear();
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
    if overview {
      self.turn_overview = true;
    }
    let mut assignment = updates::assignment(run);
    for agent in result.about.clone() {
      if !overview && !matches!(tool, "ignore_agents" | "unignore_agents") {
        let request = self.touched.entry(agent.address.clone()).or_default();
        let replaced = assignment.is_some();
        if let Some(assigned) = assignment.take() {
          *request = match assigned {
            updates::Assignment::Request(text) => Some(text),
            updates::Assignment::Withdraw => None,
          };
        }
        if replaced {
          self.recipients.delivered(&agent, run, request.is_some());
          self.background.cancel(&agent.address);
        }
        self.digests.discuss(&agent, request.as_deref(), replaced);
        // The screen already shows the new task. Without a start it can still show the previous answer.
        if replaced && request.is_some() && self.background.started_since(&agent.address, run.launched) {
          self.read_for_context(agent.clone(), workspace::Read::Refresh);
        }
        if tool == "read_agent" {
          self.digests.answer(
            &agent,
            Some(Arc::from(digests::tail(&result.text, digests::DETAIL_CHARS))),
          );
        }
      }
      self.mention(agent);
    }
    // A tool result supersedes watch news, not the answer to a separate scheduled check.
    self.pending.retain(|held| {
      held.is_timer()
        || !result
          .about
          .iter()
          .any(|agent| held.update.address() == Some(agent.address.as_str()))
    });
  }

  /// An assistant line starts: show the agent it is about, or list the agents of a brief.
  fn show_for_line(&mut self, line: u64) {
    let Some(herdr) = &self.herdr else {
      return;
    };
    let agents = self.turn_about.clone();
    let brief = match agents.as_slice() {
      [] => return,
      [agent] => {
        herdr.answer(agent.clone());
        false
      }
      _ if self.turn_overview => {
        herdr.brief(agents.clone());
        true
      }
      _ => return,
    };
    tracing::debug!(line, brief, agents = agents.len(), "showing the agents of an answer");
    self.showing = Some(Showing {
      line,
      agents,
      brief,
      reached: None,
    });
  }

  /// The voice moved on in `line`: mark (or focus) the brief's agent it reached.
  fn advance_showing(&mut self, line: u64, chars: usize) {
    let Some(showing) = self
      .showing
      .as_mut()
      .filter(|showing| showing.line == line && showing.brief)
    else {
      return;
    };
    let Some(index) = herdr_app::reached(&self.speech.text, chars, &showing.agents) else {
      return;
    };
    if showing.reached != Some(index) {
      showing.reached = Some(index);
      if let Some(herdr) = &self.herdr {
        herdr.reached(index);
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
      || matches!(turns.rest.state, RestState::Waking { .. })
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
      self.start(Opener::Reopen);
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
    let timers = active && !self.timers.is_empty();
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
    self.user_said(text.to_owned());
    if self.work.working {
      self.work.admission.correct(text);
    }
    self.set_phase(Phase::Thinking);
    self.turns.front_moved = false;
    self.send_after_front_check(text.to_owned());
    self.turns.meter.text();
  }

  fn send_after_front_check(&mut self, text: String) {
    self.check_front(false);
    if self.turns.front_check.is_some() {
      self.turns.held_texts.push(text);
    } else if let Some(provider) = &self.provider {
      provider.send_text(text);
    }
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
      let front = reading.await.unwrap_or(Front::Unknown);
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
    if self.herdr.is_none()
      || (self.provider.is_some() && !self.turns.offered.can_read_front())
      || (self.turns.front_again && !matches!(&step, FrontStep::Read { baseline: true, .. }))
    {
      self.front_checked();
      return;
    }
    match step {
      FrontStep::Read { front, baseline } => self.in_front(front, baseline),
      FrontStep::Resolved { handle, result } => self.front_resolved(handle, result),
    }
  }

  /// Resolve even an unchanged handle once. Only a move needs a note, but every send needs the identity.
  fn in_front(&mut self, front: Front, baseline: bool) {
    tracing::debug!(?front, baseline, "read the agent in front");
    match front {
      Front::Terminal(handle) if baseline => {
        self.turns.front_told = Some(handle);
        self.turns.front = Foreground::Unknown;
      }
      Front::Terminal(handle)
        if self.turns.front_told.as_ref() != Some(&handle)
          || self.turns.front.agent().is_none_or(|front| front.address != handle) =>
      {
        self.turns.front = Foreground::Unknown;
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
      Front::Terminal(_) => {}
      Front::Absent => self.turns.front = Foreground::Absent,
      Front::Unknown => self.turns.front = Foreground::Unknown,
    }
    self.front_checked();
  }

  /// The agent in front resolved: tell the model it changed, or remember a terminal that is no agent.
  fn front_resolved(&mut self, handle: String, result: Option<Result<Mention, String>>) {
    match result {
      // A handle can resolve to a plain terminal. Only programs reporting status are agents.
      Some(Ok(terminal)) if terminal.state.is_empty() => {
        self.turns.front_told = Some(handle);
        self.turns.front = Foreground::Absent;
      }
      Some(Ok(agent)) => {
        if self.turns.front_told.as_ref() != Some(&handle)
          && let Some(provider) = &self.provider
        {
          tracing::info!("told the model the person put another agent in front");
          tracing::debug!(handle, label = agent.label, "the agent in front changed");
          let note = prompts::in_front_note(&agent);
          if self.chat.is_none() {
            self.turns.meter.note(&note);
          }
          provider.send_context(note);
          self.turns.front_told = Some(handle);
          self.turns.front_moved = true;
        }
        self.turns.front = Foreground::Agent(Arc::new(agent));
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

  /// Typed input waits for the note. Voice can already have a call waiting for the same information.
  fn front_checked(&mut self) {
    self.turns.front_check = None;
    if std::mem::take(&mut self.turns.front_again) {
      self.check_front(false);
      if self.turns.front_check.is_some() {
        return;
      }
    }
    for target in std::mem::take(&mut self.turns.awaiting_front) {
      self.call_target(target);
    }
    let held = std::mem::take(&mut self.turns.held_texts);
    if let Some(provider) = &self.provider {
      for text in held {
        provider.send_text(text);
      }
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
    crate::provider::info(&self.config.provider).map_or(Duration::ZERO, |info| info.playout_lead)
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
    if !self.config.audio.keep_ready || self.phase().is_active() {
      return;
    }
    if let Err(error) = self.ensure_audio() {
      self.show_error(format!("Audio unavailable: {error}"));
    }
  }

  // MARK: Updates

  fn reconcile_watches(&mut self, sources: Vec<Arc<dyn ToolSource>>) {
    if !self.registry.offers("check_agents") {
      self.timers.clear();
    }
    self
      .watches
      .retain(|key, _| sources.iter().any(|source| source.key() == key.as_ref()));
    self.pending.retain(|held| self.watches.contains_key(&held.source));
    self
      .turns
      .announcing
      .retain(|held| self.watches.contains_key(&held.source));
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

  /// Watch explicitly asks for every update. Otherwise the digest decides whether an agent this
  /// conversation touched needs to interrupt. Unrelated reports wait for a question or catch-up.
  fn receive_updates(&mut self, source: &Arc<str>, updates: Vec<Update>) {
    let mut ready = false;
    let notify = self.review_for_notification();
    for update in updates {
      let mut news = News::OnRequest;
      let mut detail = None;
      if let Some(agent) = &update.about
        && self
          .registry
          .source("check_agents")
          .is_some_and(|agents| agents.key() == source.as_ref())
      {
        detail = self.evidence_for(agent);
        let review = notify || self.touched.contains_key(&agent.address) || detail.is_some();
        if review || self.background.monitoring() {
          let token = self.read_for_context(agent.clone(), workspace::Read::Report { review });
          if detail.is_some() {
            news = News::Reading(token);
          } else if review {
            news = News::Reviewing(token);
          }
        }
      }
      let held = Held {
        source: source.clone(),
        update,
        watch: self.watch,
        news,
        detail,
      };
      ready |= held.ready();
      enqueue(&mut self.pending, held);
    }
    if ready {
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

  /// An update is held to be told without being asked.
  fn has_announced(&self) -> bool {
    self.pending.iter().any(Held::ready)
  }

  /// Takes the held updates marked to announce; the rest stay held. Their agents count as touched.
  fn take_announced(&mut self) -> Vec<Held> {
    self.take_ready(Held::ready)
  }

  fn take_ready(&mut self, ready: impl Fn(&Held) -> bool) -> Vec<Held> {
    let told: Vec<_> = self.pending.extract_if(.., |held| ready(held)).collect();
    for held in &told {
      if let Some(agent) = &held.update.about {
        self.touched.entry(agent.address.clone()).or_default();
      }
    }
    told
  }

  /// Held updates wait for a pause: no speech from either side for [`UPDATE_PAUSE`].
  fn schedule_updates(&mut self) {
    if self.chat.is_some() || !self.has_announced() || self.provider.is_none() || self.turns.update_timer.is_some() {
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

  /// Tells the held updates if the conversation is at a pause, else looks again later.
  fn updates_due(&mut self) {
    if !self.has_announced() || self.provider.is_none() {
      return;
    }
    if Instant::now() < self.last_speech + UPDATE_PAUSE {
      self.schedule_updates();
      return;
    }
    let playing = self
      .audio
      .as_ref()
      .is_some_and(|audio| audio.device.levels().output > QUIET_LEVEL);
    if self.turns.user_speaking || self.turns.assistant_turn_open || self.has_foreground_tools() || playing {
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

  /// Every held update for the person, drained.
  fn hand_over(&mut self) -> Vec<Update> {
    std::mem::take(&mut self.pending)
      .into_iter()
      .map(|held| held.update)
      .collect()
  }

  // MARK: Memory

  /// The provider's text model, when there is one and its API key.
  fn text_model(&self) -> Option<Arc<dyn TextProvider>> {
    let provider = &self.config.provider;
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
    self.compaction = Some(Task::spawn(async move {
      let started = std::time::Instant::now();
      let result = text.complete(prompts::COMPACT_INSTRUCTIONS, &input).await;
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
  /// arrive from now on; off leaves held updates to announce only for the agents the open conversation touched. An
  /// open session runs on; without one, the rest phase follows.
  fn change_watch(&mut self, on: bool) -> bool {
    if on == self.watch {
      return false;
    }
    self.watch = on;
    tracing::info!(on, "watch");
    self.emit(SessionEvent::Watch(on));
    if !on {
      for held in self.pending.iter_mut().chain(&mut self.turns.announcing) {
        held.watch = false;
      }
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
    let held = self.take_announced();
    if held.is_empty() {
      if opening {
        self.turns.speaking_alone = false;
      }
      return;
    }
    // Wake first so the resumed conversation does not count these reports as already told.
    self.wake("a message from the app");
    let (origins, updates): (Vec<_>, Vec<_>) = held
      .into_iter()
      .map(|held| ((held.source, held.watch, held.news, held.detail), held.update))
      .unzip();
    // Several answers can arrive together. Give each its newest lines without multiplying the
    // context budget by the number of terminals in the batch.
    let detailed = origins.iter().filter(|(_, _, _, detail)| detail.is_some()).count();
    let per_answer = digests::DETAIL_CHARS / detailed.max(1);
    let details: Vec<_> = updates
      .iter()
      .zip(&origins)
      .filter_map(|(update, (_, _, _, evidence))| {
        let mut detail = evidence.as_ref()?.detail(update.about.as_ref()?);
        detail.terminal = detail.terminal.map(|text| digests::tail(text, per_answer));
        Some(detail)
      })
      .collect();
    let label = if opening { "announced" } else { "update" };
    tracing::info!(
      count = updates.len(),
      detailed = details.len(),
      opening,
      "delivering updates"
    );
    if let Some(log) = self.memory.log() {
      for update in &updates {
        log.app(&format!("{label}: {}", update.text));
      }
    }
    self.send_follow_up(prompts::update_follow_up(&updates, &details, &self.language_rule()));
    self.new_turn();
    for update in &updates {
      if let Some(agent) = &update.about {
        self.mention(agent.clone());
      }
    }
    self.turn_overview = self.turn_about.len() > 1;
    if opening {
      self.turns.announcing = origins
        .into_iter()
        .zip(updates)
        .map(|((source, watch, news, detail), update)| Held {
          source,
          update,
          watch,
          news,
          detail,
        })
        .collect();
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
    self.tools.values().any(|run| !run.background) || self.work.admission.holds_calls()
  }

  fn thinking(&self) {
    if self.chat.is_none() {
      self.set_phase(Phase::Thinking);
    }
  }

  fn run_function(&mut self, call_id: String, name: String, arguments: String, recipient: Option<&Mention>) {
    if matches!(name.as_str(), prompts::SET_TIMER | prompts::CANCEL_TIMER) {
      self.timer_tool(call_id, name, arguments);
      return;
    }
    if matches!(
      name.as_str(),
      crate::tools::screen::LOOK_AT_SCREEN | crate::tools::screen::SHOW_SCREEN_TO_AGENT
    ) {
      self.review_screen(call_id, name, arguments, recipient);
      return;
    }
    self.execute_function(call_id, name, arguments);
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
        launched: self.background.now(),
        front: self.turns.front.agent().cloned(),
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
  }

  fn connection_lost(&mut self, reason: Option<String>) {
    if !self.phase().is_active() || self.provider.is_none() {
      return;
    }
    let was_ready = self.phase() != Phase::Connecting && !matches!(self.turns.rest.state, RestState::Waking { .. });
    // A wake that failed goes on as a reconnect; the microphone stays held until a connection is ready.
    self.turns.rest.state = RestState::Awake;
    self.turns.meter.down();
    let reason = reason.unwrap_or_else(|| "stream ended".to_owned());
    if let Some(current) = &mut self.reconnect {
      current.timer = None;
      current.in_flight = false;
      tracing::info!(attempt = current.attempt, %reason, "reconnect attempt failed");
      current.reason = reason;
    } else {
      tracing::info!(%reason, "connection lost; reconnecting");
      self.reconnect = Some(Reconnect {
        started: Instant::now(),
        reason,
        attempt: 0,
        in_flight: false,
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
    self.turns.user_speaking = false;
    self.turns.assistant_turn_open = false;
    self.turns.asked.clear();
    self.turns.awaiting_front.clear();
    self.turns.front_again = false;
    self.tools.retain(|_, run| !run.unstarted());
    if self.work.admission.checking() {
      // The verdict was due on the connection that is gone.
      self.speech_check(SpeechCheck::Unclear);
    }
    let admission = std::mem::take(&mut self.work).admission;
    self.work.admission = admission.carried();
    if was_ready {
      self.turns.speaking_alone = false;
      self.turns.catch_up = None;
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
    if current.in_flight {
      return;
    }
    current.attempt += 1;
    current.in_flight = true;
    tracing::info!(attempt = current.attempt, "reconnect attempt");
    self.renew_prompt(&provider);
    self.attach(provider.connect());
    let generation = self.generation;
    let connection = self.connection;
    let internal = self.internal.clone();
    let timeout = Task::spawn(async move {
      tokio::time::sleep(CONNECT_TIMEOUT).await;
      let _ = internal.send(Internal::ConnectTimeout { generation, connection });
    });
    if let Some(current) = &mut self.reconnect {
      current.timer = Some(timeout);
    }
  }

  fn reconnected(&mut self) {
    self.turns.rest.state = RestState::Awake;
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
    crate::provider::info(&self.config.provider).is_some_and(|info| info.rests)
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

  /// Something is under way or still to come: the conversation is not quiet.
  fn busy(&self) -> bool {
    self.chat.is_some() || self.has_announced() || self.turn_in_progress()
  }

  fn turn_in_progress(&self) -> bool {
    let turns = &self.turns;
    self.phase() != Phase::Listening
      || self.reconnect.is_some()
      || turns.user_speaking
      || turns.assistant_turn_open
      || turns.speaking_alone
      || turns.ending
      || turns.catch_up.is_some()
      || turns.finish.is_some()
      || turns.front_check.is_some()
      || !turns.held_texts.is_empty()
      || !self.tools.is_empty()
      || self.work.working
      || self.work.admission.checking()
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
      if !self.work.admission.checking() {
        // Speech still being checked may be the room's: it delays a rest and does not start the quiet over.
        self.turns.rest.stirred = Some(Instant::now());
      }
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
    let Some(provider) = self.provider.clone() else {
      return;
    };
    self.turns.rest.state = RestState::Resting;
    // The turn the person moved in is over: the prompt read again on the way back names that agent.
    self.turns.front_moved = false;
    self.feed.send_modify(|feed| feed.hold = true);
    // The disconnect's `Closed` belongs to a connection no longer listened to: no reconnect follows.
    self.forwarder = None;
    self.connection += 1;
    self.turns.meter.down();
    provider.disconnect();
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
    let prices = crate::provider::info(&self.config.provider).and_then(|info| info.voice_prices);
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
      let memory = self.memory.prompt_sections();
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
    let provider = crate::provider::info(&self.config.provider).map_or(self.config.provider.as_str(), |info| info.name);
    let model = self.config.provider_settings().model;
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
    self.touched.clear();
    self.recipients = permissions::Recipients::default();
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
    let generation = self.generation;
    let connection = self.connection;
    let internal = self.internal.clone();
    self.turns.rest.state = RestState::Waking {
      _timeout: Task::spawn(async move {
        tokio::time::sleep(CONNECT_TIMEOUT).await;
        let _ = internal.send(Internal::ConnectTimeout { generation, connection });
      }),
    };
  }

  /// Readies the provider for a connection after the first. The conversation so far goes along, as the service may
  /// not have kept it, and the memory is dated as of now. What the prompt says about the agents is read again
  /// meanwhile and follows as soon as it is known.
  fn renew_prompt(&mut self, provider: &Arc<dyn VoiceProvider>) {
    let instructions = self.with_memory(&self.turns.base);
    self.turns.meter.instructions(&instructions);
    provider.send_instructions(instructions);
    provider.send_history(self.memory.running_history().unwrap_or_default());
    self.refresh_facts();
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
    let timers = !self.timers.is_empty();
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
      self.refresh_agents(live, false);
    }
    if let Some(timed) = &facts.timed {
      self.timers.retain(timed);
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

  // MARK: Listening, catch-ups, and the end

  fn apply_mute(&self) {
    if let Some(audio) = &self.audio {
      audio.device.set_muted(self.muted);
    }
  }

  /// The person takes part (spoke, typed, or unmuted): a brief or an announcement becomes a normal session.
  fn join_in(&mut self) {
    if self.turns.speaking_alone || self.turns.catch_up == Some(CatchUp::Brief) {
      tracing::info!("the person joined in; this is a normal session now");
      self.turns.speaking_alone = false;
      self.turns.catch_up = None;
      self.turns.finish = None;
    }
  }
  fn brief(&mut self) {
    if !self.phase().is_active() {
      self.start(Opener::Brief);
      return;
    }
    if self.provider.is_some() && self.chat.is_none() {
      self.ask_catch_up(CatchUp::InSession);
    } else {
      self.turns.catch_up_queued = Some(CatchUp::InSession);
    }
  }
  fn ask_catch_up(&mut self, catch_up: CatchUp) {
    if self.provider.is_none() {
      return;
    }
    // First, so the record the connection opens with does not hold as said what is still to be told.
    self.wake("a message from the app");
    self.turns.catch_up = Some(catch_up);
    let updates = self.hand_over();
    if !updates.is_empty() {
      tracing::info!(count = updates.len(), "the catch-up carries the collected updates");
    }
    if let Some(log) = self.memory.log() {
      log.app("the person asked for a catch-up of their agents");
      for update in &updates {
        log.app(&format!("update: {}", update.text));
      }
    }
    self.send_follow_up(prompts::catch_up(
      &updates,
      &self.language_rule(),
      self.turns.offered.check_agents,
      self.config.own_catch_up(),
    ));
  }

  /// A response ended: an ending, or what the assistant says on its own, waits for its audio to play out once nothing
  /// else is running.
  fn turn_done(&mut self) {
    let settled = self.tools.is_empty() && !self.work.admission.holds_calls();
    if !self.work.working && settled {
      self.turns.asked.clear();
    }
    if self.turns.assistant_spoke {
      // Watch's announcement has been told.
      self.turns.announcing.clear();
    }
    if self.turns.finish.is_some() || !settled {
      return;
    }
    if self.turns.catch_up == Some(CatchUp::InSession) {
      self.turns.catch_up = None;
    }
    let generation = self.generation;
    if self.turns.ending {
      self.turns.finish = Some(self.after_playback(FAREWELL_DRAIN, Internal::EndNow { generation }));
    } else if self.turns.speaking_alone || self.turns.catch_up == Some(CatchUp::Brief) {
      self.turns.finish = Some(self.after_playback(CATCH_UP_DRAIN, Internal::Played { generation }));
    }
  }

  /// What the assistant said on its own has played: the conversation goes on as a normal one, open until the person
  /// ends it.
  fn played(&mut self) {
    self.turns.finish = None;
    self.turns.catch_up = None;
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
    self.turns.catch_up = None;
    self.turns.finish = None;
    let generation = self.generation;
    let internal = self.internal.clone();
    self.turns.end_fallback = Some(Task::spawn(async move {
      tokio::time::sleep(FAREWELL_LIMIT).await;
      let _ = internal.send(Internal::EndNow { generation });
    }));
  }

  /// Hands the collected updates to the model, once each.
  fn recent_updates(&mut self, call_id: String) {
    if self.provider.is_none() {
      return;
    }
    let updates = self.hand_over();
    let output = prompts::recent_updates(&updates);
    if let Some(log) = self.memory.log() {
      log.tool(prompts::RECENT_UPDATES, None, &output, false);
    }
    self.emit(SessionEvent::Tool {
      name: prompts::RECENT_UPDATES.to_owned(),
      state: ToolState::Started {
        id: call_id.clone(),
        arguments: None,
      },
    });
    self.emit(SessionEvent::Tool {
      name: prompts::RECENT_UPDATES.to_owned(),
      state: ToolState::Finished {
        id: call_id.clone(),
        output: shorten(&output, 160),
        is_error: false,
      },
    });
    self.send_output(call_id, output);
  }

  /// `turn_on_watch` and `turn_off_watch`: Watch on or off as the person asked by voice. The conversation stays
  /// open, and updates already held are never newly announced.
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
      // A preview may have been cut before its first word was admitted. Keep its frozen position.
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

  /// Stop at detection, not when transcription or a second model finishes. This does not admit
  /// words, create a new request, or grant permission to use the current foreground agent.
  fn interrupt_output(&mut self) {
    tracing::debug!(playing = self.playing(), "speech detected: playback is flushed");
    let cut_preview = matches!(
      self.turns.early_playback,
      EarlyPlayback::Preview(_) | EarlyPlayback::CutPreview
    );
    self.flush_playback();
    self.turns.early_playback = if cut_preview {
      EarlyPlayback::CutPreview
    } else {
      EarlyPlayback::Cut
    };
    self.set_phase(Phase::Listening);
  }

  fn preview_audio(&mut self, pcm: Pcm) {
    let samples = u64::try_from(pcm.len()).unwrap_or(u64::MAX);
    match &mut self.turns.early_playback {
      EarlyPlayback::Preview(played) => *played += samples,
      _ => self.turns.early_playback = EarlyPlayback::Preview(samples),
    }
    self.play(pcm);
    self.set_phase(Phase::Speaking);
  }

  fn discard_preview(&mut self) {
    if matches!(self.turns.early_playback, EarlyPlayback::Preview(_)) {
      self.flush_playback();
      self.turns.early_playback = EarlyPlayback::Cut;
      self.set_phase(Phase::Thinking);
    } else if matches!(self.turns.early_playback, EarlyPlayback::CutPreview) {
      self.turns.early_playback = EarlyPlayback::Cut;
    }
  }

  fn ignored_speech(&mut self) {
    self.discard_preview();
    self.turns.early_playback = EarlyPlayback::None;
    self.set_phase(
      if self.work.admission.checking() || self.has_foreground_tools() || self.work.working {
        Phase::Thinking
      } else {
        Phase::Listening
      },
    );
  }

  fn accepted_speech(&mut self) {
    self.new_turn();
    self.join_in();
    self.turns.user_speaking = true;
    self.last_speech = Instant::now();
    // An interruption can start the next turn before the previous TurnDone. Only audio
    // previewed for this request can already belong to the new answer.
    self.turns.assistant_turn_open = match std::mem::take(&mut self.turns.early_playback) {
      EarlyPlayback::None => {
        self.flush_playback();
        self.set_phase(Phase::Listening);
        false
      }
      EarlyPlayback::Cut => false,
      EarlyPlayback::CutPreview => {
        self.turns.early_playback = EarlyPlayback::Cut;
        true
      }
      EarlyPlayback::Preview(samples) => {
        self.answer_samples += samples;
        self.assistant_said();
        true
      }
    };
    self.turns.front_moved = false;
    self.check_front(false);
    self.close_open_line();
  }

  fn provider_event(&mut self, event: ProviderEvent) {
    if self.chat.is_some() {
      self.chat_event(event);
      return;
    }
    if !matches!(
      event,
      ProviderEvent::SpeechCheck(_)
        | ProviderEvent::SpeechOnset
        | ProviderEvent::SpeechIgnored
        | ProviderEvent::PreviewAudio(_)
        | ProviderEvent::DiscardPreview
    ) {
      self.stir();
    }
    match event {
      ProviderEvent::Ready => {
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
      ProviderEvent::PreviewAudio(pcm) => self.preview_audio(pcm),
      ProviderEvent::DiscardPreview => self.discard_preview(),
      ProviderEvent::Audio(pcm) => {
        self.answer_samples += u64::try_from(pcm.len()).unwrap_or(u64::MAX);
        self.assistant_said();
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
      ProviderEvent::ReviewSpeech(text) => self.review_speech(text),
      ProviderEvent::SpeechCheck(check) => {
        self.speech_check(check);
        match check {
          SpeechCheck::Pending => self.set_phase(Phase::Thinking),
          SpeechCheck::Room | SpeechCheck::Unclear => self.ignored_speech(),
          SpeechCheck::Directed => {}
        }
      }
      ProviderEvent::BackendResponseStarted => self.work.admission.response_started(),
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

/// Only a newer report of the same kind supersedes a pending report. An unsolicited update must not
/// swallow the answer to a scheduled check, or vice versa.
fn enqueue(queue: &mut Vec<Held>, held: Held) {
  if let Some(address) = held.update.address()
    && let Some(slot) = queue
      .iter_mut()
      .find(|queued| queued.update.address() == Some(address) && queued.is_timer() == held.is_timer())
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

/// Starting an agent uses the window program and home even with peeks off. Only the window task uses `auto_focus`.
fn tools_window(config: &Config) -> (bool, &str, Option<&std::path::Path>) {
  let settings = &config.herdr_app;
  (settings.enabled, &settings.program, settings.home.as_deref())
}

/// The voice settings that differ between `old` and `new`, by name, for the log.
fn changed_voice_settings(old: &Config, new: &Config) -> Vec<&'static str> {
  let (before, after) = (old.provider_settings(), new.provider_settings());
  [
    ("provider", old.provider != new.provider),
    ("model", before.model != after.model),
    ("voice", before.voice != after.voice),
    ("language", before.language_hint != after.language_hint),
    ("reasoning", before.reasoning != after.reasoning),
    ("web search", before.web_search != after.web_search),
    ("x search", before.x_search != after.x_search),
    ("speed", before.speed != after.speed),
    ("instructions", old.own_instructions() != new.own_instructions()),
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
