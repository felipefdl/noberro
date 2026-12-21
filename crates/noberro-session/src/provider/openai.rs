//! GPT-Live: a full-duplex voice model on the primary WebSocket `wss://api.openai.com/v1/live/sessions`, which hands
//! reasoning and tool use to a backend Responses model (Responses delegation).
//!
//! Audio travels as base64 PCM16 inside JSON events both ways. The Live model decides by itself when to listen and
//! when to speak, so the API has no turn events: no "user started speaking", no "response done". What it does send,
//! as measured against the live API:
//!
//! - output audio is one continuous stream paced in real time, a 100 ms chunk every 100 ms from `session.started`
//!   to the end, digital silence included (peaks under 40 of 32,768) whenever the model is not speaking;
//! - the assistant's words arrive as transcript fragments up to half a second ahead of their audio;
//! - the user's words arrive as transcript fragments about a second after they are spoken, the last of them often
//!   after the assistant has begun to answer;
//! - the model yields to an interruption by itself, within about a second and a half;
//! - backend work is spoken by the Live model on its own, whoever asked for it (`response.create` from this client
//!   makes a delegation too).
//!
//! This module derives the session's events from that: only the stretches of the stream with speech in them are
//! played ([`ProviderEvent::Audio`]), a pause in the user's fragments ends an utterance, and an answer has ended
//! ([`ProviderEvent::TurnDone`]) when the assistant's speech has stopped, the backend is idle, and a result the
//! backend returned has been spoken.
//!
//! A connection is one Live session and cannot be reattached. Reconnecting after a drop or a change to the voice
//! instructions starts a new session seeded with the text history of the conversation (`session.input`).

mod sequencer;
#[cfg(test)]
mod wire_tests;

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use futures_util::{Sink, SinkExt as _, Stream, StreamExt as _};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use self::sequencer::{RESPONSE_CREATE, Sequencer};
use super::responses::{self, HTTP, api_message};
use super::{
  CatalogError, Delegation, ProviderEvent, ProviderTool, SampleText, SessionSetup, ToolUpdate, VoiceOption,
  VoiceProvider, WireClock,
};
use crate::audio::{Pcm, SAMPLE_RATE};
use crate::prompts::{self, shorten};
use crate::util::{BoxFuture, Task};

/// The primary Live WebSocket endpoint.
pub const ENDPOINT: &str = "wss://api.openai.com/v1/live/sessions";
/// The REST API base.
pub const API_BASE: &str = "https://api.openai.com/v1";
/// The Live voice models, the default first.
pub const VOICE_MODELS: &[&str] = &["gpt-live-1.1", "gpt-live-1.2"];
/// The Responses models delegated work runs on: the most capable first, then the faster ones.
pub const BACKEND_MODELS: &[&str] = &["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.1-terra", "gpt-6-luna"];
/// The voice a session uses when none is named.
pub const DEFAULT_VOICE: &str = "marin";
/// The best image model, for screen captures.
pub const VISION_MODEL: &str = "gpt-6.3-astra";
/// The text model for background work (compacting the conversation memory): the efficient one.
pub const TEXT_MODEL: &str = "gpt-6-luna";
/// How long the key check of [`voices`] may take.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a vision request may take.
const VISION_TIMEOUT: Duration = Duration::from_secs(60);
/// Most output tokens of a vision request. The API counts reasoning tokens in it, so it leaves room for them
/// above the two or three spoken sentences the instructions ask for.
const VISION_MAX_TOKENS: u32 = 1_500;
/// How long a background text request may take.
const TEXT_TIMEOUT: Duration = Duration::from_secs(90);
/// Most output tokens of a background text request, reasoning included.
const TEXT_MAX_TOKENS: u32 = 4_000;
/// A pooled connection younger than this needs no warm-up.
const WARM_FOR: Duration = Duration::from_secs(60);
/// Largest message accepted from the socket.
const MAX_MESSAGE: usize = 16 << 20;
/// No transcript fragment from the user for this long ends their utterance. Fragments of one sentence arrive up to
/// half a second apart.
const USER_PAUSE: Duration = Duration::from_millis(900);
/// How long the first words of an answer wait for the last fragments of what the user said, which arrive up to a
/// quarter of a second after the answer begins.
const LATE_FRAGMENT: Duration = Duration::from_millis(400);
/// A chunk of output audio with a sample at least this loud has speech in it. The stream's silence peaks under 40;
/// speech peaks in the thousands.
const SPEECH_PEAK: u16 = 100;
/// Samples of silence after which a stretch of speech has ended: 1 s. Pauses between the sentences of an answer
/// run to half a second and the pause between an acknowledgement and the result after it to 600 ms; cutting the
/// stretch inside one would let the player run dry and start over in the middle of an answer.
const SPEECH_END: usize = 24_000;
/// How much audio playback queues before it starts a stretch of speech.
///
/// The stream is generated as it is sent, and generation stalls: every 20 to 30 s of speech a chunk is 40 to 210 ms late (gaps of 137, 171, 256, and 307 ms
/// were measured where 100 is the cadence), and the stream never catches up. With nothing queued each stall is a
/// hole of that length in a word. Chunks are 100 ms, so waiting for 300 ms leaves about 200 ms queued once it
/// plays, at the price of answers heard 200 ms later: three of the four stalls measured fit in it, and the fourth
/// becomes a 50 ms pause.
pub const PLAYOUT_LEAD: Duration = Duration::from_millis(300);
/// How long an answer stays open for speech that is due: the audio of words that arrived, or a result the backend
/// just returned. It begins within a second or two.
const RESULT_WAIT: Duration = Duration::from_secs(4);
/// The backend models that take reasoning effort `none`, by the start of their id, from their model pages. The
/// others start at `low`.
const EFFORT_NONE_MODELS: [&str; 2] = ["gpt-6.1-terra", "gpt-6-luna"];

/// The backend's reasoning effort: the lowest `model` supports when the person does not ask it to think before
/// answering, since every second of it is silence in a spoken conversation; `high` when they do.
pub(super) fn backend_effort(reasoning: bool, model: &str) -> &'static str {
  if reasoning {
    "high"
  } else if EFFORT_NONE_MODELS.iter().any(|family| model.starts_with(family)) {
    "none"
  } else {
    "low"
  }
}

/// Silence goes to the session in chunks this long whenever no microphone audio came for as long.
const INPUT_FILL: Duration = Duration::from_millis(100);
/// The samples of one such chunk at [`SAMPLE_RATE`].
const INPUT_FILL_SAMPLES: usize = 2_400;
/// A delegation this long before the first transcribed words of an utterance belongs to that utterance.
const HANDOVER_LEADS: Duration = Duration::from_secs(3);
/// A received event for the detailed log: the backend's response objects repeat the whole backend configuration
/// (prompt and tools, tens of kilobytes) in every lifecycle event, so those two fields give way to a note.
fn received_for_log(event: &Map<String, Value>) -> Value {
  let mut event = event.clone();
  let response = event
    .get_mut("event")
    .and_then(|nested| nested.get_mut("response"))
    .and_then(Value::as_object_mut);
  if let Some(response) = response {
    for repeated in ["instructions", "tools"] {
      if let Some(value) = response.get_mut(repeated) {
        *value = Value::String("(as sent in session.start)".to_owned());
      }
    }
  }
  Value::Object(event)
}

/// How long the judge of an answer may take.
const JUDGE_TIMEOUT: Duration = Duration::from_secs(8);

/// Asks the text model whether `answer`, given to `user`'s words with no backend work, needed some. A failed
/// request counts as no: the conversation goes on as it would have.
async fn needs_backend(api_key: String, user: String, answer: String) -> bool {
  let body = json!({
    "model": TEXT_MODEL,
    "store": false,
    "instructions": prompts::UNKEPT_PROMISE_JUDGE,
    "max_output_tokens": 16,
    "reasoning": {"effort": backend_effort(false, TEXT_MODEL)},
    "input": [{"role": "user", "content": [{"type": "input_text", "text": prompts::unkept_promise_case(&user, &answer)}]}],
  });
  match responses::create(API_BASE, "OpenAI", &api_key, &body, JUDGE_TIMEOUT).await {
    Ok(bytes) => responses::output_text(&bytes).is_some_and(|text| text.trim().to_lowercase().starts_with("yes")),
    Err(error) => {
      tracing::debug!(%error, "the judge of an answer failed");
      false
    }
  }
}

/// Microphone chunks summed into one line of the detailed log: 10 s of 20 ms chunks.
const MIC_SUMMARY_CHUNKS: u64 = 500;
/// How long a closing session may take to confirm with `session.closed`.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
/// Most bytes of one `session.*.append`. The API limits each to 500 tokens and exposes no tokenizer: two bytes a
/// token is a conservative reading in every script.
const APPEND_BYTES: usize = 1_000;
/// Most messages of the history a resumed session is seeded with (the API takes 128), after the opening note.
const HISTORY_MESSAGES: usize = 127;
/// Most bytes of that history: the API takes 8,192 tokens, read as two bytes a token.
const HISTORY_BYTES: usize = 16_000;

/// The built-in Live voices: API name, name, presentation, language, regional influence. The API has no call that
/// lists them: see <https://developers.openai.com/api/docs/guides/live-conversations#voice-options>.
const VOICES: &[(&str, &str, &str, &str, &str)] = &[
  (DEFAULT_VOICE, "Marin", "", "", ""),
  ("yomna", "Yomna", "Feminine", "Arabic", "Egyptian"),
  ("nader", "Nader", "Masculine", "Arabic", "Egyptian"),
  ("pearl", "Pearl", "Feminine", "English", "Australian"),
  ("quartz", "Quartz", "Feminine", "English", "Australian"),
  ("ripple", "Ripple", "Masculine", "English", "Australian"),
  ("halo", "Halo", "Feminine", "English", "British"),
  ("vesper", "Vesper", "Masculine", "English", "British"),
  ("aabha", "Aabha", "Feminine", "English", "Indian"),
  ("willow", "Willow", "Feminine", "English", "Irish"),
  ("stone", "Stone", "Masculine", "English", "Irish"),
  ("gleam", "Gleam", "Feminine", "English", "North American"),
  ("meridian", "Meridian", "Masculine", "English", "North American"),
  ("bossa", "Bossa", "Feminine", "Portuguese", "Brazilian"),
  ("tempo", "Tempo", "Masculine", "Portuguese", "Brazilian"),
  ("beacon", "Beacon", "Masculine", "English", "Filipino"),
  ("delta", "Delta", "Feminine", "English", "Southern U.S."),
  ("cinder", "Cinder", "Masculine", "English", "Southern U.S."),
  ("calandria", "Calandria", "Feminine", "Spanish", "Argentine"),
  ("compas", "Compás", "Masculine", "Spanish", "Argentine"),
  ("hornero", "Hornero", "Masculine", "Spanish", "Argentine"),
  ("luciernaga", "Luciérnaga", "Feminine", "Spanish", "Mexican"),
  ("destello", "Destello", "Masculine", "Spanish", "Mexican"),
  ("senda", "Senda", "Feminine", "Spanish", "Spain"),
  ("lino", "Lino", "Masculine", "Spanish", "Spain"),
  ("nuri", "Nuri", "Feminine", "German", ""),
  ("juni", "Juni", "Feminine", "German", ""),
  ("flitz", "Flitz", "Masculine", "German", ""),
  ("brise", "Brise", "Feminine", "French", ""),
  ("sillage", "Sillage", "Masculine", "French", ""),
  ("nira", "Nira", "Feminine", "Hindi", ""),
  ("harema", "Harema", "Feminine", "Japanese", ""),
  ("shida", "Shida", "Masculine", "Japanese", ""),
  ("noeul", "Noeul", "Feminine", "Korean", ""),
  ("sandeul", "Sandeul", "Masculine", "Korean", ""),
  ("bailin", "Bailin", "Feminine", "Mandarin Chinese", ""),
  ("tanyang", "Tanyang", "Masculine", "Mandarin Chinese", ""),
  ("yaz", "Yaz", "Feminine", "Turkish", ""),
  ("orkun", "Orkun", "Masculine", "Turkish", ""),
];

type WsSink = Pin<Box<dyn Sink<Message, Error = WsError> + Send>>;
type WsStream = Pin<Box<dyn Stream<Item = Result<Message, WsError>> + Send>>;
/// Opens the WebSocket for an API key: both halves, or why it failed.
type Dial = Arc<dyn Fn(String) -> BoxFuture<'static, Result<(WsSink, WsStream), String>> + Send + Sync>;
/// Whether what the voice model said in answer to the user needs backend work that it did not hand over: the API
/// key, the user's words, and its answer.
type Judge = Arc<dyn Fn(String, String, String) -> BoxFuture<'static, bool> + Send + Sync>;

/// One GPT-Live conversation.
pub struct OpenAiProvider {
  commands: mpsc::UnboundedSender<Command>,
}

impl OpenAiProvider {
  /// A conversation set up with `setup`; nothing connects until [`VoiceProvider::connect`]. Needs a tokio runtime.
  /// Fails when `setup` has no [`Delegation`]: the Live model does no work of its own.
  pub fn new(setup: SessionSetup) -> Result<Self, String> {
    Self::with_parts(
      setup,
      Arc::new(|api_key| Box::pin(dial(api_key))),
      Arc::new(|api_key, user, answer| Box::pin(needs_backend(api_key, user, answer))),
    )
  }

  /// With `dial` for the connection and nothing that judges answers.
  #[cfg(test)]
  fn with_dial(setup: SessionSetup, dial: Dial) -> Result<Self, String> {
    Self::with_parts(setup, dial, Arc::new(|_, _, _| Box::pin(async { false })))
  }

  fn with_parts(mut setup: SessionSetup, dial: Dial, judge: Judge) -> Result<Self, String> {
    let delegation = setup
      .delegation
      .take()
      .ok_or("OpenAI voice needs a backend model: the setup has no delegation")?;
    let (commands, receiver) = mpsc::unbounded_channel();
    tokio::spawn(run(Client::new(setup, delegation, dial, judge), receiver));
    Ok(Self { commands })
  }

  fn send(&self, command: Command) {
    let _ = self.commands.send(command);
  }
}

impl VoiceProvider for OpenAiProvider {
  fn connect(&self) -> mpsc::UnboundedReceiver<ProviderEvent> {
    let (events, receiver) = mpsc::unbounded_channel();
    self.send(Command::Connect(events));
    receiver
  }

  fn send_audio(&self, pcm: Pcm) {
    self.send(Command::Audio(pcm));
  }

  fn send_text(&self, text: String) {
    self.send(Command::Text(text));
  }

  fn send_follow_up(&self, text: String) {
    self.send(Command::FollowUp(text));
  }

  fn send_context(&self, text: String) {
    self.send(Command::Context(text));
  }

  /// A reconnect seeds the new Live session with this provider's own text history.
  fn send_history(&self, _text: String) {}

  fn send_instructions(&self, text: String) {
    self.send(Command::Instructions(text));
  }

  fn send_function_output(&self, call_id: String, output: String) {
    self.send(Command::FunctionOutput { call_id, output });
  }

  fn acknowledge_function(&self, call_id: String, output: String) {
    self.send(Command::Acknowledge { call_id, output });
  }

  fn update_tools(&self, update: ToolUpdate) {
    self.send(Command::UpdateTools(update));
  }

  fn disconnect(&self) {
    self.send(Command::Disconnect);
  }

  fn close(&self) {
    self.send(Command::Close);
  }
}

enum Command {
  Connect(mpsc::UnboundedSender<ProviderEvent>),
  Audio(Pcm),
  Text(String),
  FollowUp(String),
  Context(String),
  Instructions(String),
  FunctionOutput { call_id: String, output: String },
  Acknowledge { call_id: String, output: String },
  UpdateTools(ToolUpdate),
  Disconnect,
  Close,
}

/// What a socket task or timer reports, tagged with the connection or the arming it belongs to.
enum Report {
  /// The judge's verdict on the answer with this token: it needs backend work nobody started.
  Unkept(u64, bool),
  Text(u64, String),
  Closed(u64, Option<String>),
  Timer(Timer, u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Timer {
  /// The user has sent no words for [`USER_PAUSE`], or [`LATE_FRAGMENT`] once an answer waits on them.
  UserPause,
  /// Speech that was due has not begun for [`RESULT_WAIT`].
  Result,
}

/// What the socket task is asked to do.
enum Outgoing {
  /// Send this JSON event.
  Event(String),
  /// Close the session gracefully: `session.close`, then wait for `session.closed`.
  Close,
}

/// What the detailed log keeps track of between events: counts for its summaries and the start of each piece of
/// backend work, for its duration.
#[derive(Default)]
struct Trace {
  /// Microphone chunks and bytes sent since the last summary.
  mic_chunks: u64,
  mic_bytes: u64,
  /// Chunks and samples of the stretch of speech being played, and its loudest sample.
  speech_chunks: u64,
  speech_samples: usize,
  speech_peak: u16,
  /// Chunks of silence dropped since the last stretch.
  silent_chunks: u64,
  /// The delegation at work, with its start.
  delegation: Option<(String, std::time::Instant)>,
  /// The start of the backend response in flight.
  response: Option<std::time::Instant>,
  /// The tools the backend is running itself, by output item id: the name and the start.
  hosted: HashMap<String, (String, std::time::Instant)>,
}

struct Connection {
  id: u64,
  out: mpsc::UnboundedSender<Outgoing>,
  events: mpsc::UnboundedSender<ProviderEvent>,
  socket: tokio::task::JoinHandle<()>,
  /// The backend needs the latest tools and instructions before queued work runs at `session.started`.
  tools_changed_during_start: bool,
}

/// The timers of a connection, each replaced when armed again; a report from a replaced arming is ignored.
#[derive(Default)]
struct Timers {
  armed: HashMap<Timer, (u64, Task)>,
  next: u64,
}

impl Timers {
  fn arm(&mut self, timer: Timer, after: Duration, reports: &mpsc::UnboundedSender<Report>) {
    self.next += 1;
    let token = self.next;
    let reports = reports.clone();
    let task = Task::spawn(async move {
      tokio::time::sleep(after).await;
      let _ = reports.send(Report::Timer(timer, token));
    });
    self.armed.insert(timer, (token, task));
  }

  fn cancel(&mut self, timer: Timer) {
    self.armed.remove(&timer);
  }

  /// Whether `token` is `timer`'s current arming; it is disarmed if so.
  fn fired(&mut self, timer: Timer, token: u64) -> bool {
    let current = self.armed.get(&timer).is_some_and(|(armed, _)| *armed == token);
    if current {
      self.armed.remove(&timer);
    }
    current
  }
}

/// Who said a line of the history a resumed session is seeded with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Speaker {
  User,
  Assistant,
}

#[expect(
  clippy::struct_excessive_bools,
  reason = "independent facts about the stream and the turn, as the protocol has them"
)]
struct Client {
  setup: SessionSetup,
  delegation: Delegation,
  dial: Dial,
  judge: Judge,
  /// The backend got work since the user's utterance began: a delegation, or work this client started.
  handed_over: bool,
  /// Where in [`Client::assistant`] the answer to the user's latest utterance begins.
  answer_from: usize,
  /// When microphone audio last came, and whether silence is sent in its place.
  mic_at: Option<tokio::time::Instant>,
  filling: bool,
  /// When the voice model last delegated.
  handed_at: Option<tokio::time::Instant>,
  /// What the user said in the turn being answered.
  asked: String,
  /// Tells the judged answer apart from a later one: a verdict on an older answer is dropped.
  judged: u64,
  sequencer: Sequencer,
  connection: Option<Connection>,
  next_id: u64,
  timers: Timers,
  /// What was said, for seeding the session of a reconnect.
  history: VecDeque<(Speaker, String)>,
  /// The user's utterance so far, from transcript fragments.
  user: String,
  /// [`ProviderEvent::UserSpeechStarted`] was sent for this utterance.
  user_started: bool,
  /// What the assistant said in the answer that is open.
  assistant: String,
  /// The first words of an answer, held until the user's utterance before it has ended.
  held: Vec<String>,
  /// The assistant spoke or the backend worked since the last [`ProviderEvent::TurnDone`].
  turn_open: bool,
  /// The output stream is in a stretch of speech.
  speaking: bool,
  /// Samples of silence at the end of that stretch so far.
  trailing: usize,
  /// Speech is due that has not begun: words arrived ahead of their audio, or the backend returned a result.
  awaiting_result: bool,
  /// The backend response in flight has text for the Live model to speak.
  backend_answered: bool,
  /// The turn [`Client::judge_answer`] sent to the judge: the user's words and the answer.
  unkept_turn: Option<(String, String)>,
  /// The session was told the backend is at work ([`ProviderEvent::Working`]).
  working: bool,
  /// The backend works on a follow-up the app sent on its own, not on a request of the user's, and the voice model
  /// has not yet been told that its result is the app's news.
  app_work: bool,
  /// For the detailed log: when things on the wire happened, and what has been running since when.
  clock: WireClock,
  trace: Trace,
  reports: mpsc::UnboundedSender<Report>,
  report_receiver: Option<mpsc::UnboundedReceiver<Report>>,
}

async fn run(mut client: Client, mut commands: mpsc::UnboundedReceiver<Command>) {
  let Some(mut reports) = client.report_receiver.take() else {
    return;
  };
  let mut input_tick = tokio::time::interval(INPUT_FILL);
  input_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
  loop {
    tokio::select! {
      command = commands.recv() => match command {
        Some(Command::Close) | None => {
          client.close();
          return;
        }
        Some(command) => client.command(command),
      },
      Some(report) = reports.recv() => client.report(report),
      _ = input_tick.tick() => client.fill_input(),
    }
  }
}

impl Client {
  fn new(setup: SessionSetup, delegation: Delegation, dial: Dial, judge: Judge) -> Self {
    let (reports, report_receiver) = mpsc::unbounded_channel();
    Self {
      setup,
      delegation,
      dial,
      judge,
      handed_over: false,
      answer_from: 0,
      mic_at: None,
      filling: false,
      handed_at: None,
      asked: String::new(),
      judged: 0,
      sequencer: Sequencer::default(),
      connection: None,
      next_id: 0,
      timers: Timers::default(),
      history: VecDeque::new(),
      user: String::new(),
      user_started: false,
      assistant: String::new(),
      held: Vec::new(),
      turn_open: false,
      speaking: false,
      trailing: 0,
      awaiting_result: false,
      backend_answered: false,
      unkept_turn: None,
      working: false,
      app_work: false,
      clock: WireClock::default(),
      trace: Trace::default(),
      reports,
      report_receiver: Some(report_receiver),
    }
  }

  fn command(&mut self, command: Command) {
    match command {
      Command::Connect(events) => self.connect(events),
      Command::Audio(pcm) => self.send_audio(&pcm),
      Command::Text(text) => self.typed(text),
      Command::FollowUp(text) => {
        tracing::info!("follow-up handed to the backend");
        tracing::debug!(%text, "follow-up for the backend");
        self.turn_open = true;
        self.handed_over = true;
        self.app_work = true;
        // The voice model learns of backend work it did not delegate and speaks it like its own, acknowledgement
        // included: it is told first that the user asked nothing.
        let mut out = self.sequencer.append(thinking(prompts::APP_WORK_NOTE));
        out.extend(self.sequencer.queue_message("developer", text));
        self.send_or_explain(out, "the follow-up");
        self.set_working(true);
      }
      // The backend is the model that picks the agent a request is about, so the note is its to know.
      Command::Context(text) => {
        tracing::debug!(%text, "context for the backend");
        let out = self.sequencer.queue_note(text);
        self.send_or_explain(out, "the context");
      }
      // The backend of the next Live session gets them.
      Command::Instructions(text) => self.setup.instructions = text,
      Command::FunctionOutput { call_id, output } => {
        let out = self.sequencer.function_output(&call_id, &output);
        self.send_or_explain(out, "the function output");
      }
      Command::Acknowledge { call_id, output } => {
        let out = self.sequencer.function_acknowledged(&call_id, &output);
        self.send_all(out);
        // Nothing continues the backend, so nothing more comes from it to wait for.
        if self.sequencer.is_idle() {
          self.backend_answered = false;
          self.set_working(false);
          self.maybe_turn_done();
        }
      }
      Command::UpdateTools(update) => {
        if !prompts::Offered::of(&update.tools).can_read_front() {
          self.sequencer.discard_notes();
        }
        self.setup.tools = update.tools;
        self.setup.instructions = update.instructions;
        if let Some(voice) = update.voice_instructions {
          self.delegation.voice_instructions = voice;
        }
        if self.sequencer.is_ready() {
          self.send_tool_update();
        } else if let Some(connection) = &mut self.connection {
          connection.tools_changed_during_start = true;
        }
      }
      Command::Disconnect => self.teardown(Some("disconnected".to_owned())),
      Command::Close => self.close(),
    }
  }

  fn connect(&mut self, events: mpsc::UnboundedSender<ProviderEvent>) {
    self.teardown(None);
    self.next_id += 1;
    let id = self.next_id;
    let (out, out_receiver) = mpsc::unbounded_channel();
    self.clock.open();
    self.trace = Trace::default();
    let resumed = !self.history.is_empty();
    tracing::info!(
      resumed,
      "Live session {}",
      if resumed { "resumes from its history" } else { "starts" }
    );
    // Queued before the handshake finishes; the socket task sends it first.
    let start = json!({
      "type": "session.start",
      "session": session_payload(&self.setup, &self.delegation, &self.history),
    });
    self.clock.log("sent", &start);
    let _ = out.send(Outgoing::Event(start.to_string()));
    let socket = tokio::spawn(socket(
      self.dial.clone(),
      self.setup.api_key.clone(),
      id,
      out_receiver,
      self.reports.clone(),
    ));
    self.connection = Some(Connection {
      id,
      out,
      events,
      socket,
      tools_changed_during_start: false,
    });
  }

  /// Ends the open connection, if any: its stream gets [`ProviderEvent::Closed`] and the turn state resets. What was
  /// said so far is kept for the next session, with the backend work that was waiting.
  fn teardown(&mut self, reason: Option<String>) {
    self.settle();
    if let Some(connection) = self.connection.take() {
      connection.socket.abort();
      let _ = connection.events.send(ProviderEvent::Closed(reason));
    }
    self.sequencer.reset();
  }

  /// Ends the conversation: a ready session is closed gracefully by its socket task, which outlives this client
  /// until `session.closed` arrives or [`CLOSE_TIMEOUT`] passes.
  fn close(&mut self) {
    self.settle();
    if let Some(connection) = self.connection.take() {
      let _ = connection.events.send(ProviderEvent::Closed(None));
      if !self.sequencer.is_ready() || connection.out.send(Outgoing::Close).is_err() {
        connection.socket.abort();
      }
    }
    self.sequencer.reset();
  }

  /// Closes what the connection had open: the user's utterance and the assistant's answer go to the history.
  fn settle(&mut self) {
    self.timers = Timers::default();
    self.turn_open = false;
    self.speaking = false;
    self.trailing = 0;
    self.awaiting_result = false;
    self.backend_answered = false;
    self.working = false;
    self.app_work = false;
    self.flush_user();
    self.remember_answer();
  }

  fn emit(&self, event: ProviderEvent) {
    if let Some(connection) = &self.connection {
      if !matches!(event, ProviderEvent::Audio(_) | ProviderEvent::Silence(_)) {
        tracing::debug!(?event, "to the session");
      }
      let _ = connection.events.send(event);
    }
  }

  fn send_json(&self, value: &Value) {
    if let Some(connection) = &self.connection {
      self.clock.log("sent", value);
      let _ = connection.out.send(Outgoing::Event(value.to_string()));
    }
  }

  /// Replace the backend prompt and all tools, MCP credentials included. Live rejects the whole update with
  /// `unknown_parameter` if it includes `session.instructions`, so the voice prompt waits for `session.start`.
  fn send_tool_update(&self) {
    self.send_json(&json!({
      "type": "session.update",
      "session": {
        "delegation": {
          "type": "responses",
          "responses": {
            "instructions": self.setup.instructions,
            "tools": tools_payload(&self.setup.tools),
          },
        },
      },
    }));
  }

  /// Sends `events`; when there are none, says in the log what `what` waits behind.
  fn send_or_explain(&self, events: Vec<Value>, what: &str) {
    if events.is_empty() {
      tracing::debug!(state = %self.sequencer.describe(), "{what} waits: the backend is busy or the connection is down");
    }
    self.send_all(events);
  }

  /// Tells the session when the backend starts work and when all of it is done.
  fn set_working(&mut self, working: bool) {
    if self.working != working {
      self.working = working;
      self.emit(ProviderEvent::Working(working));
    }
  }

  fn send_all(&self, values: Vec<Value>) {
    for value in values {
      self.send_json(&value);
    }
  }

  /// Mic audio while the session is not ready is dropped, not queued.
  /// Keeps the session's input going while no microphone audio comes (the person muted, or only listens): a
  /// Live session that gets no input audio does not speak, not even a result its backend returned, so it gets
  /// silence at the pace of real time instead. Never anything the microphone picked up.
  fn fill_input(&mut self) {
    if !self.sequencer.is_ready() {
      return;
    }
    let idle = self.mic_at.is_none_or(|at| at.elapsed() >= INPUT_FILL);
    if idle != self.filling {
      self.filling = idle;
      tracing::debug!(
        filling = idle,
        "no microphone audio means the session gets silence, so that it keeps speaking"
      );
    }
    if idle {
      self.append_audio(&[0; INPUT_FILL_SAMPLES]);
    }
  }

  fn send_audio(&mut self, pcm: &[i16]) {
    self.mic_at = Some(tokio::time::Instant::now());
    self.append_audio(pcm);
  }

  fn append_audio(&mut self, pcm: &[i16]) {
    if !self.sequencer.is_ready() || pcm.is_empty() {
      return;
    }
    if let Some(connection) = &self.connection {
      let bytes: Vec<u8> = pcm.iter().flat_map(|sample| sample.to_le_bytes()).collect();
      self.trace.mic_chunks += 1;
      self.trace.mic_bytes += u64::try_from(bytes.len()).unwrap_or(u64::MAX);
      if self.trace.mic_chunks >= MIC_SUMMARY_CHUNKS {
        tracing::debug!(
          chunks = self.trace.mic_chunks,
          bytes = self.trace.mic_bytes,
          "sent session.input_audio.append (microphone audio, summed)"
        );
        self.trace.mic_chunks = 0;
        self.trace.mic_bytes = 0;
      }
      let audio = base64::engine::general_purpose::STANDARD.encode(bytes);
      // Base64 needs no JSON escaping.
      let _ = connection.out.send(Outgoing::Event(format!(
        r#"{{"type":"session.input_audio.append","audio":"{audio}"}}"#
      )));
    }
  }

  /// A typed user turn. The Live model answers it as it would speech; text too long for one context append goes to
  /// the backend in full, with a note to the Live model.
  /// Typed text is exact (a name, a command, a message for an agent), so it goes to the backend as it is,
  /// whatever its length; the voice model is told, and speaks the result.
  fn typed(&mut self, text: String) {
    self.remember(Speaker::User, &text);
    tracing::debug!(%text, "typed text for the backend");
    self.turn_open = true;
    self.handed_over = true;
    self.app_work = false;
    let note = prompts::typed_message_note(&shorten(&text, 200));
    debug_assert!(note.len() <= APPEND_BYTES, "the note fits one context append");
    let mut out = self.sequencer.append(thinking(&note));
    out.extend(self.sequencer.queue_message("user", text));
    self.send_or_explain(out, "the typed text");
    self.set_working(true);
  }

  fn is_current(&self, id: u64) -> bool {
    self.connection.as_ref().is_some_and(|connection| connection.id == id)
  }

  fn report(&mut self, report: Report) {
    match report {
      Report::Text(id, text) if self.is_current(id) => {
        if let Ok(Value::Object(event)) = serde_json::from_str(&text) {
          if WireClock::on() && event.get("type").and_then(Value::as_str) != Some("session.output_audio.delta") {
            self.clock.log("received", &received_for_log(&event));
          }
          self.handle(&event);
        }
      }
      Report::Closed(id, reason) if self.is_current(id) => self.teardown(reason),
      Report::Unkept(token, needed) if token == self.judged => self.unkept(needed),
      Report::Timer(timer, token) if self.timers.fired(timer, token) => self.timer(timer),
      _ => {}
    }
  }

  fn timer(&mut self, timer: Timer) {
    match timer {
      Timer::UserPause => {
        tracing::debug!("the user's words stopped arriving: their utterance ends");
        self.flush_user();
      }
      Timer::Result => {
        tracing::debug!("speech that was due did not begin: the answer no longer waits for it");
        self.awaiting_result = false;
        self.maybe_turn_done();
      }
    }
  }

  fn handle(&mut self, event: &Map<String, Value>) {
    let Some(kind) = event.get("type").and_then(Value::as_str) else {
      return;
    };
    tracing::trace!(kind, "Live event");
    let text = |key: &str| event.get(key).and_then(Value::as_str);
    match kind {
      "session.started" => {
        if !self.sequencer.is_ready() {
          if self.connection.as_ref().is_some_and(|c| c.tools_changed_during_start) {
            self.send_tool_update();
          }
          let out = self.sequencer.ready();
          self.emit(ProviderEvent::Ready);
          self.send_all(out);
        }
      }
      "session.output_audio.delta" => {
        if let Some(bytes) =
          text("delta").and_then(|delta| base64::engine::general_purpose::STANDARD.decode(delta).ok())
        {
          self.assistant_audio(pcm_from_bytes(&bytes));
        }
      }
      "session.output_transcript.delta" => {
        if let Some(delta) = text("delta").filter(|delta| !delta.is_empty()) {
          self.assistant_words(delta);
        }
      }
      "session.input_transcript.delta" => {
        if let Some(delta) = text("delta").filter(|delta| !delta.is_empty()) {
          self.user_fragment(delta);
        }
      }
      "session.delegation.created" => {
        self.turn_open = true;
        let id = event
          .get("delegation")
          .and_then(|delegation| delegation.get("id"))
          .and_then(Value::as_str)
          .unwrap_or_default();
        tracing::debug!(delegation = id, "work was delegated to the backend");
        // A delegation of this client's own `response.create` names it; any other is the user's request, and the
        // result is then the answer to it, not the app's news.
        if !text("client_event_id").is_some_and(|client| client.starts_with(RESPONSE_CREATE)) {
          self.app_work = false;
        }
        self.handed_over = true;
        self.handed_at = Some(tokio::time::Instant::now());
        self.trace.delegation = Some((id.to_owned(), std::time::Instant::now()));
        self.set_working(true);
      }
      "response.event" => {
        if let Some(Value::Object(nested)) = event.get("event") {
          self.backend(nested);
        }
      }
      "error" => self.failed(event),
      "session.closed" => {
        let reason = match text("reason") {
          Some("expired") => "the session reached its time limit",
          Some("content") => "a safety filter ended the session",
          Some("close_requested") => "the session was closed",
          _ => "the connection to OpenAI was lost",
        };
        self.teardown(Some(reason.to_owned()));
      }
      _ => {}
    }
  }

  /// An `error` event: a refused command or a session error. The session stays open.
  fn failed(&mut self, event: &Map<String, Value>) {
    let error = event.get("error").and_then(Value::as_object);
    let field = |key: &str| error.and_then(|error| error.get(key)).and_then(Value::as_str);
    let message = field("message").unwrap_or("Unknown OpenAI error");
    let message = match field("code") {
      Some("responses_validation_failed") => format!("OpenAI rejected the backend settings: {message}"),
      _ => message.to_owned(),
    };
    self.emit(ProviderEvent::Error(message));
    let command = field("client_event_id").or_else(|| event.get("client_event_id").and_then(Value::as_str));
    if let Some(call) = command.and_then(|id| id.strip_prefix(sequencer::FUNCTION_OUTPUT)) {
      tracing::warn!(call, "the backend refused a function output: its call stays unanswered");
    }
    if command.is_some_and(|id| id.starts_with(RESPONSE_CREATE)) {
      // The response asked for will not start.
      let out = self.sequencer.response_done();
      self.send_all(out);
      self.backend_settled();
    }
  }

  /// A Responses streaming event of the backend, from a `response.event` envelope.
  fn backend(&mut self, event: &Map<String, Value>) {
    let Some(kind) = event.get("type").and_then(Value::as_str) else {
      return;
    };
    tracing::trace!(kind, "backend event");
    let item = event.get("item").and_then(Value::as_object);
    let item_text = |key: &str| item.and_then(|item| item.get(key)).and_then(Value::as_str);
    match kind {
      "response.created" => {
        self.sequencer.response_created();
        self.turn_open = true;
        self.backend_answered = false;
        self.trace.response = Some(std::time::Instant::now());
        tracing::debug!("backend response started");
        self.set_working(true);
      }
      "response.output_item.added" => {
        // Tools the backend runs itself (search, remote MCP) surface as their own output item types.
        if let Some(kind) = item_text("type").filter(|kind| kind.ends_with("_call") && *kind != "function_call") {
          let name = item_text("name").map_or_else(|| kind.replace("_call", ""), str::to_owned);
          tracing::debug!(tool = %name, "the backend runs a tool of its own");
          if let Some(id) = item_text("id") {
            self
              .trace
              .hosted
              .insert(id.to_owned(), (name.clone(), std::time::Instant::now()));
          }
          self.emit(ProviderEvent::HostedTool(name));
        }
      }
      "response.output_item.done" => match item_text("type") {
        Some("function_call") => {
          if let (Some(call_id), Some(name)) = (item_text("call_id"), item_text("name")) {
            self.sequencer.function_called(call_id, name);
            self.emit(ProviderEvent::FunctionCall {
              call_id: call_id.to_owned(),
              name: name.to_owned(),
              arguments: item_text("arguments").unwrap_or("{}").to_owned(),
            });
          }
        }
        Some("message") => {
          let answered = item.is_some_and(|item| !message_text(item).trim().is_empty());
          self.backend_answered |= answered;
          // While the app's message still waits in the queue, this answer belongs to earlier work.
          if answered && !self.sequencer.has_queued() && std::mem::take(&mut self.app_work) {
            tracing::debug!("the backend answered work the app started: the voice model relays it as news");
            let out = self.sequencer.append(thinking(prompts::APP_RESULT_NOTE));
            self.send_all(out);
          }
        }
        _ => {
          if let Some((name, started)) = item_text("id").and_then(|id| self.trace.hosted.remove(id)) {
            tracing::debug!(tool = %name, ms = started.elapsed().as_millis(), "the backend's own tool finished");
            self.emit(ProviderEvent::HostedToolDone(name));
          }
        }
      },
      "response.completed" | "response.incomplete" | "response.failed" => {
        if kind == "response.failed" {
          let message = event
            .get("response")
            .and_then(|response| response.get("error"))
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("The backend model failed to answer.");
          self.emit(ProviderEvent::Error(message.to_owned()));
        }
        if kind == "response.incomplete" {
          let reason = event
            .get("response")
            .and_then(|response| response.get("incomplete_details"))
            .and_then(|details| details.get("reason"))
            .and_then(Value::as_str)
            .unwrap_or("no reason given");
          self.emit(ProviderEvent::Error(format!(
            "The backend's answer was cut short: {reason}"
          )));
        }
        tracing::debug!(
          outcome = kind,
          ms = self.trace.response.take().map_or(0, |started| started.elapsed().as_millis()),
          state = %self.sequencer.describe(),
          "backend response ended"
        );
        let out = self.sequencer.response_done();
        self.send_all(out);
        self.backend_settled();
      }
      "error" => {
        let message = event
          .get("message")
          .and_then(Value::as_str)
          .unwrap_or("Unknown backend error");
        self.emit(ProviderEvent::Error(message.to_owned()));
      }
      "response.mcp_list_tools.failed" => self.emit(ProviderEvent::Error("MCP tools unavailable".to_owned())),
      "response.mcp_call.failed" => self.emit(ProviderEvent::Error("MCP call failed".to_owned())),
      _ => {}
    }
  }

  /// The backend may have finished a request. The Live model speaks its result by itself, so the answer stays open
  /// until that speech has begun.
  fn backend_settled(&mut self) {
    if !self.sequencer.is_idle() {
      return;
    }
    if let Some((id, started)) = self.trace.delegation.take() {
      tracing::debug!(delegation = %id, ms = started.elapsed().as_millis(), "delegated work finished");
    }
    self.set_working(false);
    self.app_work = false;
    if std::mem::take(&mut self.backend_answered) {
      tracing::debug!("the backend answered: the answer stays open until the voice model speaks the result");
      self.awaiting_result = true;
      self.timers.arm(Timer::Result, RESULT_WAIT, &self.reports);
    } else {
      self.maybe_turn_done();
    }
  }

  /// A chunk of the output stream. Only stretches with speech in them are played: from the first chunk with speech,
  /// through the short silences inside the answer, to [`SPEECH_END`] of silence. The silence between answers is
  /// dropped, so the session hears audio only while the assistant speaks.
  fn assistant_audio(&mut self, pcm: Pcm) {
    let speech = pcm.iter().any(|sample| sample.unsigned_abs() >= SPEECH_PEAK);
    if speech {
      if !self.speaking {
        self.speaking = true;
        self.turn_open = true;
        // Speech that begins after the backend answered is its result being spoken.
        self.awaiting_result = false;
        self.timers.cancel(Timer::Result);
        tracing::debug!(
          silent_chunks_dropped = self.trace.silent_chunks,
          "speech gate opens: the output stream has speech in it"
        );
        self.trace.silent_chunks = 0;
        self.trace.speech_chunks = 0;
        self.trace.speech_samples = 0;
        self.trace.speech_peak = 0;
      }
      self.trailing = 0;
      self.trace.speech_chunks += 1;
      self.trace.speech_samples += pcm.len();
      self.trace.speech_peak = self
        .trace
        .speech_peak
        .max(pcm.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or(0));
      self.emit(ProviderEvent::Audio(pcm));
    } else if self.speaking {
      self.trailing += pcm.len();
      self.trace.speech_chunks += 1;
      self.trace.speech_samples += pcm.len();
      self.emit(ProviderEvent::Silence(pcm));
      if self.trailing >= SPEECH_END {
        self.speaking = false;
        self.trailing = 0;
        tracing::debug!(
          chunks = self.trace.speech_chunks,
          audio_ms = self.trace.speech_samples / 24,
          peak = self.trace.speech_peak,
          "speech gate closes: a second of silence"
        );
        if !self.user.is_empty() && !self.user_started {
          // The user spoke over the assistant and it has stopped.
          self.user_starts("they spoke over the assistant, which has stopped");
        }
        self.maybe_turn_done();
      }
    } else {
      self.trace.silent_chunks += 1;
    }
  }

  /// Words of the assistant. The first words of an answer wait until the utterance they answer has ended: its last
  /// fragments arrive after the answer begins, and would otherwise read as a new utterance after it.
  fn assistant_words(&mut self, delta: &str) {
    self.turn_open = true;
    if !self.speaking && !self.awaiting_result {
      // Words arrive ahead of their audio: the answer is not over before it was spoken.
      self.awaiting_result = true;
      self.timers.arm(Timer::Result, RESULT_WAIT, &self.reports);
    }
    let answers_open_utterance = !self.user.is_empty() && (self.assistant.is_empty() || !self.held.is_empty());
    if answers_open_utterance {
      if self.held.is_empty() {
        tracing::debug!("the answer's first words wait for the end of the user's utterance");
        self.timers.arm(Timer::UserPause, LATE_FRAGMENT, &self.reports);
      }
      self.held.push(delta.to_owned());
      return;
    }
    self.assistant.push_str(delta);
    self.emit(ProviderEvent::AssistantDelta(delta.to_owned()));
  }

  /// Ends the assistant's answer once its speech has stopped, the backend is idle, and no backend result is
  /// unspoken.
  fn maybe_turn_done(&mut self) {
    if !self.turn_open {
      return;
    }
    if self.speaking || self.awaiting_result || !self.held.is_empty() || !self.sequencer.is_idle() {
      tracing::debug!(
        speaking = self.speaking,
        speech_due = self.awaiting_result,
        words_held = self.held.len(),
        backend = %self.sequencer.describe(),
        "the answer stays open"
      );
      return;
    }
    tracing::debug!("the answer ended: speech stopped, the backend is idle, nothing is due");
    self.turn_open = false;
    let answer = self.remember_answer();
    self.emit(ProviderEvent::TurnDone);
    let from = std::mem::take(&mut self.answer_from);
    self.judge_answer(answer.get(from..).unwrap_or_default().to_owned());
  }

  /// The voice model sometimes says it is doing something and hands nothing to the backend, which leaves the user
  /// waiting for nothing. An answer to the user's words that came with no backend work is judged, and
  /// [`Client::unkept`] starts the work when it was needed.
  fn judge_answer(&mut self, answer: String) {
    let asked = std::mem::take(&mut self.asked);
    if std::mem::replace(&mut self.handed_over, false) || asked.trim().is_empty() || answer.trim().is_empty() {
      return;
    }
    self.judged += 1;
    let token = self.judged;
    tracing::debug!(%asked, %answer, "the voice model answered without the backend: judging whether work was due");
    let verdict = (self.judge)(self.setup.api_key.clone(), asked.clone(), answer.clone());
    let reports = self.reports.clone();
    self.unkept_turn = Some((asked, answer));
    tokio::spawn(async move {
      let _ = reports.send(Report::Unkept(token, verdict.await));
    });
  }

  /// The verdict on the last answer: when it needed backend work, the backend gets the request now.
  fn unkept(&mut self, needed: bool) {
    let Some((asked, answer)) = self.unkept_turn.take() else {
      return;
    };
    tracing::debug!(needed, "verdict on the answer given without the backend");
    if !needed || !self.sequencer.is_ready() {
      return;
    }
    tracing::info!("the voice model promised work it did not hand over; starting it");
    self.turn_open = true;
    self.handed_over = true;
    self.app_work = false;
    let out = self
      .sequencer
      .queue_message("developer", prompts::unkept_promise(&asked, &answer));
    self.send_or_explain(out, "the request the voice model kept");
    self.set_working(true);
  }

  fn remember_answer(&mut self) -> String {
    let said = std::mem::take(&mut self.assistant);
    self.remember(Speaker::Assistant, &said);
    said
  }

  fn user_fragment(&mut self, delta: &str) {
    if self.user.is_empty() && self.assistant.len() > self.answer_from {
      // A new utterance after words of an answer, which may still be open: what was asked, answered, and handed
      // to the backend so far is behind these words. A delegation can come just before the first words of a short
      // utterance are transcribed, so a fresh one counts for it. Words after a mere pause carry on the utterance.
      self.handed_over = self.handed_at.is_some_and(|at| at.elapsed() < HANDOVER_LEADS);
      self.asked.clear();
      self.answer_from = self.assistant.len();
    }
    self.user.push_str(delta);
    let pause = if self.held.is_empty() {
      USER_PAUSE
    } else {
      LATE_FRAGMENT
    };
    self.timers.arm(Timer::UserPause, pause, &self.reports);
    if !self.user_started && !self.speaking {
      self.user_starts("their words arrived while the assistant was silent");
    }
  }

  /// The user has the floor, because of `reason`.
  fn user_starts(&mut self, reason: &str) {
    tracing::debug!(reason, "the user has the floor");
    // A verdict on the answer before these words is void.
    self.judged += 1;
    self.unkept_turn = None;
    self.user_started = true;
    self.emit(ProviderEvent::UserSpeechStarted);
  }

  /// Ends the user's utterance, if one is open, and lets out the words of the answer that waited for it.
  fn flush_user(&mut self) {
    self.timers.cancel(Timer::UserPause);
    if std::mem::take(&mut self.user_started) {
      self.emit(ProviderEvent::UserSpeechStopped);
    }
    let said = std::mem::take(&mut self.user);
    let said = said.trim();
    if !said.is_empty() {
      if !self.asked.is_empty() {
        self.asked.push(' ');
      }
      self.asked.push_str(said);
      self.remember(Speaker::User, said);
      self.emit(ProviderEvent::UserTranscript(said.to_owned()));
    }
    for delta in std::mem::take(&mut self.held) {
      self.assistant.push_str(&delta);
      self.emit(ProviderEvent::AssistantDelta(delta));
    }
    self.maybe_turn_done();
  }

  fn remember(&mut self, speaker: Speaker, text: &str) {
    let text = text.trim();
    if text.is_empty() {
      return;
    }
    self.history.push_back((speaker, text.to_owned()));
    if self.history.len() > HISTORY_MESSAGES {
      self.history.pop_front();
    }
  }
}

/// A silent context append for the Live model.
fn thinking(content: &str) -> Value {
  json!({"type": "session.thinking.append", "delegation_id": null, "content": content})
}

/// The `output_text` parts of a Responses `message` item, joined.
fn message_text(item: &Map<String, Value>) -> String {
  item
    .get("content")
    .and_then(Value::as_array)
    .into_iter()
    .flatten()
    .filter(|part| part.get("type").and_then(Value::as_str) == Some("output_text"))
    .filter_map(|part| part.get("text").and_then(Value::as_str))
    .collect()
}

/// Little-endian PCM16 bytes as samples; a trailing odd byte is dropped.
fn pcm_from_bytes(bytes: &[u8]) -> Pcm {
  bytes
    .as_chunks::<2>()
    .0
    .iter()
    .map(|pair| i16::from_le_bytes(*pair))
    .collect()
}

/// The `session` of `session.start`. The Live model gets its own short prompt and the voice; the backend gets the
/// session prompt, the tools, and the reasoning effort. `history` seeds a resumed conversation. Apply the pace to
/// the latest voice prompt here so it survives tool changes and reconnects without accumulating instructions.
fn session_payload(setup: &SessionSetup, delegation: &Delegation, history: &VecDeque<(Speaker, String)>) -> Value {
  let mut output = Map::new();
  if !setup.voice.is_empty() {
    output.insert("voice".to_owned(), json!(setup.voice));
  }
  let mut session = json!({
    "model": setup.model,
    "audio": {
      "format": {"type": "audio/pcm", "rate": SAMPLE_RATE},
      "output": output,
    },
    "delegation": {
      "type": "responses",
      "responses": {
        "model": delegation.backend_model,
        "instructions": setup.instructions,
        "reasoning": {"effort": backend_effort(setup.reasoning, &delegation.backend_model)},
        "tools": tools_payload(&setup.tools),
        "tool_choice": "auto",
        "parallel_tool_calls": true,
      },
    },
  });
  if let Some(fields) = session.as_object_mut() {
    let instructions = prompts::paced_voice_instructions(&delegation.voice_instructions, setup.speed);
    fields.insert("instructions".to_owned(), Value::String(instructions));
    let input = history_input(history);
    if !input.is_empty() {
      fields.insert("input".to_owned(), Value::Array(input));
    }
  }
  session
}

/// The newest lines of `history` that fit a session's `input`, oldest first, after a note that the conversation
/// resumes. Empty when nothing was said yet.
fn history_input(history: &VecDeque<(Speaker, String)>) -> Vec<Value> {
  let mut budget = HISTORY_BYTES.saturating_sub(prompts::RESUMED.len());
  let mut lines = Vec::new();
  for (speaker, text) in history.iter().rev().take(HISTORY_MESSAGES) {
    if text.len() > budget {
      break;
    }
    budget -= text.len();
    lines.push(match speaker {
      Speaker::User => json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
      }),
      Speaker::Assistant => json!({
        "type": "message",
        "role": "assistant",
        "content": [{"type": "output_text", "text": text}],
      }),
    });
  }
  if lines.is_empty() {
    return lines;
  }
  lines.push(json!({
    "type": "message",
    "role": "developer",
    "content": [{"type": "input_text", "text": prompts::RESUMED}],
  }));
  lines.reverse();
  lines
}

pub(super) fn tools_payload(tools: &[ProviderTool]) -> Vec<Value> {
  tools.iter().filter_map(tool_payload).collect()
}

/// The Responses tool for `tool`; `None` for a tool `OpenAI` does not have (X search).
fn tool_payload(tool: &ProviderTool) -> Option<Value> {
  match tool {
    ProviderTool::Function(spec) => Some(json!({
      "type": "function",
      "name": spec.name,
      "description": spec.description,
      "parameters": spec.parameters,
    })),
    ProviderTool::RemoteMcp { label, url, headers } => {
      let mut payload = Map::new();
      payload.insert("type".to_owned(), json!("mcp"));
      payload.insert("server_label".to_owned(), json!(label));
      payload.insert("server_url".to_owned(), json!(url));
      // The person routed this server through the provider: its tools run without asking the app each time.
      payload.insert("require_approval".to_owned(), json!("never"));
      // A bearer token goes in `authorization` as the token alone; every other header as it is.
      let mut others = Map::new();
      for (name, value) in headers {
        let token = name
          .eq_ignore_ascii_case("authorization")
          .then(|| value.strip_prefix("Bearer "))
          .flatten();
        if let Some(token) = token {
          payload.insert("authorization".to_owned(), json!(token));
        } else {
          others.insert(name.clone(), json!(value));
        }
      }
      if !others.is_empty() {
        payload.insert("headers".to_owned(), Value::Object(others));
      }
      Some(Value::Object(payload))
    }
    ProviderTool::WebSearch => Some(json!({"type": "web_search"})),
    ProviderTool::XSearch => None,
  }
}

/// Opens the Live WebSocket with `api_key`.
async fn dial(api_key: String) -> Result<(WsSink, WsStream), String> {
  let mut request = ENDPOINT.into_client_request().map_err(|error| error.to_string())?;
  let bearer = HeaderValue::from_str(&format!("Bearer {api_key}")).map_err(|_| "the API key is not valid text")?;
  request.headers_mut().insert(AUTHORIZATION, bearer);
  let config = WebSocketConfig::default()
    .max_message_size(Some(MAX_MESSAGE))
    .max_frame_size(Some(MAX_MESSAGE));
  let (stream, _) = tokio_tungstenite::connect_async_with_config(request, Some(config), false)
    .await
    .map_err(|error| connect_error(&error))?;
  let (write, read) = stream.split();
  Ok((Box::pin(write), Box::pin(read)))
}

async fn socket(
  dial: Dial,
  api_key: String,
  id: u64,
  out: mpsc::UnboundedReceiver<Outgoing>,
  reports: mpsc::UnboundedSender<Report>,
) {
  let pump = std::panic::AssertUnwindSafe(pump_socket(&dial, api_key, id, out, &reports));
  let reason = match futures_util::FutureExt::catch_unwind(pump).await {
    Ok(Ok(reason)) => reason,
    Ok(Err(error)) => Some(error),
    Err(_) => {
      tracing::error!("the connection task panicked");
      Some(super::CRASHED.to_owned())
    }
  };
  let _ = reports.send(Report::Closed(id, reason));
}

/// Connects, then moves messages both ways until either side ends. Returns the close reason.
async fn pump_socket(
  dial: &Dial,
  api_key: String,
  id: u64,
  mut out: mpsc::UnboundedReceiver<Outgoing>,
  reports: &mpsc::UnboundedSender<Report>,
) -> Result<Option<String>, String> {
  let (mut write, mut read) = dial(api_key).await?;
  loop {
    tokio::select! {
      outgoing = out.recv() => match outgoing {
        Some(Outgoing::Event(event)) => write.send(Message::text(event)).await.map_err(|error| error.to_string())?,
        Some(Outgoing::Close) => {
          tracing::debug!("sent session.close; waiting for session.closed");
          close_session(&mut write, &mut read).await;
          return Ok(None);
        }
        None => {
          let _ = write.close().await;
          return Ok(None);
        }
      },
      incoming = read.next() => match incoming {
        Some(Ok(Message::Text(text))) => {
          let _ = reports.send(Report::Text(id, text.to_string()));
        }
        Some(Ok(Message::Close(frame))) => {
          return Ok(frame.map(|frame| frame.reason.to_string()).filter(|reason| !reason.is_empty()));
        }
        Some(Ok(_)) => {}
        Some(Err(error)) => return Err(error.to_string()),
        None => return Ok(None),
      },
    }
  }
}

/// The graceful end: `session.close`, then the events that drain until `session.closed` (at most
/// [`CLOSE_TIMEOUT`]), then the socket.
async fn close_session(write: &mut WsSink, read: &mut WsStream) {
  if write
    .send(Message::text(json!({"type": "session.close"}).to_string()))
    .await
    .is_ok()
  {
    let closed = async {
      while let Some(Ok(message)) = read.next().await {
        let Message::Text(text) = message else {
          continue;
        };
        let kind = serde_json::from_str::<Value>(&text)
          .ok()
          .and_then(|event| event.get("type").and_then(Value::as_str).map(str::to_owned));
        if kind.as_deref() == Some("session.closed") {
          return true;
        }
      }
      false
    };
    let confirmed = tokio::time::timeout(CLOSE_TIMEOUT, closed).await.unwrap_or(false);
    tracing::debug!(confirmed, "Live session closed");
  }
  let _ = write.close().await;
}

/// A failed handshake, with the API's own message when it sent one.
fn connect_error(error: &WsError) -> String {
  if let WsError::Http(response) = error {
    let status = response.status();
    return response
      .body()
      .as_deref()
      .map(api_message)
      .filter(|message| !message.is_empty())
      .map_or_else(
        || format!("OpenAI {status}"),
        |message| format!("OpenAI {}: {message}", status.as_u16()),
      );
  }
  error.to_string()
}

/// Answers questions about an image with an `OpenAI` model over the Responses API.
pub struct OpenAiVision {
  api_key: String,
  model: String,
  /// When a request last went out, for skipping warm-ups while the pooled connection is fresh.
  last_used: std::sync::Mutex<Option<std::time::Instant>>,
}

impl OpenAiVision {
  /// `model` with `api_key`.
  pub const fn new(api_key: String, model: String) -> Self {
    Self {
      api_key,
      model,
      last_used: std::sync::Mutex::new(None),
    }
  }

  fn touch(&self) -> bool {
    let mut last = self.last_used.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let warm = last.is_some_and(|at| at.elapsed() < WARM_FOR);
    *last = Some(std::time::Instant::now());
    warm
  }

  async fn ask(&self, image: super::VisionImage<'_>, instructions: &str, question: &str) -> Result<String, String> {
    self.touch();
    let body = vision_request(&self.model, image, instructions, question);
    let bytes = responses::create(API_BASE, "OpenAI", &self.api_key, &body, VISION_TIMEOUT).await?;
    responses::output_text(&bytes).ok_or_else(|| "The image model returned no text.".to_owned())
  }

  /// Opens a pooled connection with a cheap request, unless one was used within [`WARM_FOR`].
  async fn warm(&self) {
    if self.touch() {
      return;
    }
    let _ = HTTP
      .head(format!("{API_BASE}/models"))
      .timeout(Duration::from_secs(5))
      .send()
      .await;
  }
}

impl super::VisionProvider for OpenAiVision {
  fn describe<'a>(
    &'a self,
    image: super::VisionImage<'a>,
    instructions: &'a str,
    question: &'a str,
  ) -> BoxFuture<'a, Result<String, String>> {
    Box::pin(self.ask(image, instructions, question))
  }

  fn warm_up(&self) -> BoxFuture<'_, ()> {
    Box::pin(self.warm())
  }
}

/// One-shot text requests to an `OpenAI` model over the Responses API, at low reasoning effort.
pub struct OpenAiText {
  api_key: String,
  model: String,
}

impl OpenAiText {
  /// `model` with `api_key`.
  pub const fn new(api_key: String, model: String) -> Self {
    Self { api_key, model }
  }

  async fn ask(&self, instructions: &str, input: &str) -> Result<String, String> {
    let body = text_request(&self.model, instructions, input);
    let bytes = responses::create(API_BASE, "OpenAI", &self.api_key, &body, TEXT_TIMEOUT).await?;
    responses::output_text(&bytes).ok_or_else(|| "The text model returned no text.".to_owned())
  }
}

impl super::TextProvider for OpenAiText {
  fn complete<'a>(&'a self, instructions: &'a str, input: &'a str) -> BoxFuture<'a, Result<String, String>> {
    Box::pin(self.ask(instructions, input))
  }
}

/// The Responses API request for text work: `input` as the user turn, output capped, reasoning low (an effort every
/// model of [`BACKEND_MODELS`] accepts).
fn text_request(model: &str, instructions: &str, input: &str) -> Value {
  json!({
    "model": model,
    "store": false,
    "instructions": instructions,
    "max_output_tokens": TEXT_MAX_TOKENS,
    "reasoning": {"effort": "low"},
    "input": [{"role": "user", "content": [{"type": "input_text", "text": input}]}],
  })
}

/// The Responses API request: the image as an `input_image` data URL, then the question; output capped, reasoning
/// low.
fn vision_request(model: &str, image: super::VisionImage<'_>, instructions: &str, question: &str) -> Value {
  let data = base64::engine::general_purpose::STANDARD.encode(image.bytes);
  json!({
    "model": model,
    "store": false,
    "instructions": instructions,
    "max_output_tokens": VISION_MAX_TOKENS,
    "reasoning": {"effort": "low"},
    "input": [{
      "role": "user",
      "content": [
        {"type": "input_image", "image_url": format!("data:{};base64,{data}", image.mime), "detail": "high"},
        {"type": "input_text", "text": question},
      ],
    }],
  })
}

/// The built-in Live voices, once `GET /v1/models/{model}` for the Live model shows `api_key` works and reaches it.
pub async fn voices(api_key: &str) -> Result<Vec<VoiceOption>, CatalogError> {
  let model = VOICE_MODELS.first().copied().unwrap_or_default();
  let response = HTTP
    .get(format!("{API_BASE}/models/{model}"))
    .bearer_auth(api_key)
    .timeout(CATALOG_TIMEOUT)
    .send()
    .await
    .map_err(|error| CatalogError(error.to_string()))?;
  let status = response.status();
  if !status.is_success() {
    let body = response
      .bytes()
      .await
      .map_err(|error| CatalogError(error.to_string()))?;
    return Err(CatalogError(format!(
      "OpenAI {}: {}",
      status.as_u16(),
      api_message(&body)
    )));
  }
  Ok(builtin_voices())
}

/// How long a voice sample may take, from dialing to the end of its speech. Measured: 4 to 9 s.
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Samples of silence that end a voice sample once its whole sentence was spoken: 400 ms. The words arrive ahead of
/// their audio, so this is the pause after the last word.
const SAMPLE_END: usize = 9_600;
/// Samples of silence a voice sample keeps at its end: 200 ms.
const SAMPLE_TAIL: usize = 4_800;
/// Most audio a voice sample keeps, should the voice model go on: 15 s.
const SAMPLE_MAX: usize = 360_000;

/// `voice` speaking `text`, from a short Live session.
///
/// No speech endpoint takes the Live voices, so the session runs in client
/// delegation with no tools: its instructions and one developer message ask for the sentence word for word, silence
/// stands in for the microphone (a session with no input audio never speaks), the speech is collected, and the
/// session is closed in the background.
pub async fn voice_sample(api_key: &str, voice: &str, text: &SampleText) -> Result<Pcm, CatalogError> {
  let dialer: Dial = Arc::new(|api_key| Box::pin(dial(api_key)));
  sample_with(&dialer, api_key, voice, text).await
}

async fn sample_with(dialer: &Dial, api_key: &str, voice: &str, text: &SampleText) -> Result<Pcm, CatalogError> {
  let (mut write, mut read) = dialer(api_key.to_owned()).await.map_err(CatalogError)?;
  let start = json!({"type": "session.start", "session": sample_payload(voice, text)});
  write
    .send(Message::text(start.to_string()))
    .await
    .map_err(|error| CatalogError(format!("the connection to OpenAI was lost: {error}")))?;
  let heard = tokio::time::timeout(SAMPLE_TIMEOUT, hear_sample(&mut write, &mut read, voice, text))
    .await
    .unwrap_or_else(|_| Err(CatalogError(format!("OpenAI did not speak as {voice} in time"))));
  // A session is billed while it is open: close it, without holding up the sample.
  tokio::spawn(async move { close_session(&mut write, &mut read).await });
  heard
}

/// The `session` of a voice sample: the Live model and the voice, no delegation (client mode) and no tools.
fn sample_payload(voice: &str, text: &SampleText) -> Value {
  json!({
    "model": VOICE_MODELS.first().copied().unwrap_or_default(),
    "instructions": prompts::voice_sample_instructions(text.language),
    "audio": {
      "format": {"type": "audio/pcm", "rate": SAMPLE_RATE},
      "output": {"voice": voice},
    },
    "input": [{
      "type": "message",
      "role": "developer",
      "content": [{"type": "input_text", "text": prompts::voice_sample_request(text.text)}],
    }],
  })
}

/// Collects the speech of a voice sample: from the first chunk with speech in it to [`SAMPLE_END`] of silence once
/// the transcript holds the whole sentence ([`SPEECH_END`] when it never does).
async fn hear_sample(
  write: &mut WsSink,
  read: &mut WsStream,
  voice: &str,
  text: &SampleText,
) -> Result<Pcm, CatalogError> {
  let letters = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).count();
  let wanted = letters(text.text) * 9 / 10;
  let silence = base64::engine::general_purpose::STANDARD.encode([0u8; INPUT_FILL_SAMPLES * 2]);
  let silence = format!(r#"{{"type":"session.input_audio.append","audio":"{silence}"}}"#);
  let mut fill = tokio::time::interval(INPUT_FILL);
  fill.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
  let lost = |error: WsError| CatalogError(format!("the connection to OpenAI was lost: {error}"));
  let mut started = false;
  let mut speech = Pcm::new();
  let mut trailing = 0;
  let mut spoken = String::new();
  loop {
    tokio::select! {
      _ = fill.tick(), if started => write.send(Message::text(silence.clone())).await.map_err(lost)?,
      incoming = read.next() => {
        let message = match incoming {
          Some(Ok(Message::Text(message))) => message,
          Some(Ok(Message::Close(_))) | None => return sample_heard(speech, trailing, voice),
          Some(Ok(_)) => continue,
          Some(Err(error)) => return Err(lost(error)),
        };
        let Ok(Value::Object(event)) = serde_json::from_str(&message) else {
          continue;
        };
        let field = |key: &str| event.get(key).and_then(Value::as_str);
        match field("type") {
          Some("session.started") => started = true,
          Some("session.output_transcript.delta") => spoken.push_str(field("delta").unwrap_or_default()),
          Some("session.output_audio.delta") => {
            let Some(bytes) = field("delta").and_then(|delta| base64::engine::general_purpose::STANDARD.decode(delta).ok()) else {
              continue;
            };
            let pcm = pcm_from_bytes(&bytes);
            if pcm.iter().any(|sample| sample.unsigned_abs() >= SPEECH_PEAK) {
              trailing = 0;
            } else if speech.is_empty() {
              continue;
            } else {
              trailing += pcm.len();
            }
            speech.extend_from_slice(&pcm);
            let said = letters(&spoken) >= wanted;
            if (said && trailing >= SAMPLE_END) || trailing >= SPEECH_END || speech.len() >= SAMPLE_MAX {
              return sample_heard(speech, trailing, voice);
            }
          }
          Some("error") if speech.is_empty() => {
            let error = event.get("error");
            let message = error
              .and_then(|error| error.get("message"))
              .and_then(Value::as_str)
              .unwrap_or("unknown error");
            return Err(CatalogError(format!("OpenAI refused {voice}: {message}")));
          }
          Some("session.closed") => return sample_heard(speech, trailing, voice),
          _ => {}
        }
      }
    }
  }
}

/// The speech collected, with its trailing silence cut to [`SAMPLE_TAIL`].
fn sample_heard(mut speech: Pcm, trailing: usize, voice: &str) -> Result<Pcm, CatalogError> {
  if speech.is_empty() {
    return Err(CatalogError(format!("OpenAI sent no speech for {voice}")));
  }
  speech.truncate(speech.len() - trailing.saturating_sub(SAMPLE_TAIL));
  Ok(speech)
}

fn builtin_voices() -> Vec<VoiceOption> {
  VOICES
    .iter()
    .map(|&(id, name, presentation, language, region)| {
      let language = if region.is_empty() {
        language.to_owned()
      } else {
        format!("{language} ({region})")
      };
      let summary = [presentation, language.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
      VoiceOption {
        id: id.to_owned(),
        name: name.to_owned(),
        summary,
      }
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeMap;

  use super::*;
  use crate::config::Speed;
  use crate::provider::FunctionSpec;

  pub(super) fn setup(tools: Vec<ProviderTool>) -> SessionSetup {
    SessionSetup {
      api_key: "k".to_owned(),
      model: "gpt-live-1.1".to_owned(),
      voice: "marin".to_owned(),
      instructions: "Backend prompt.".to_owned(),
      language_hint: Some("pt-BR".to_owned()),
      reasoning: false,
      tools,
      speed: Speed::new(1.5),
      delegation: Some(Delegation {
        backend_model: "gpt-6.3-astra".to_owned(),
        voice_instructions: "Voice prompt.".to_owned(),
      }),
    }
  }

  fn payload(setup: &SessionSetup, history: &VecDeque<(Speaker, String)>) -> Value {
    session_payload(setup, setup.delegation.as_ref().unwrap(), history)
  }

  #[test]
  fn the_session_splits_the_prompts_and_sends_only_settings_the_api_has() {
    let mut normal = setup(vec![ProviderTool::WebSearch, ProviderTool::XSearch]);
    normal.speed = Speed::NORMAL;
    let session = payload(&normal, &VecDeque::new());
    assert_eq!(session["model"], "gpt-live-1.1");
    assert_eq!(session["instructions"], "Voice prompt.");
    assert_eq!(
      session["audio"],
      json!({"format": {"type": "audio/pcm", "rate": 24_000}, "output": {"voice": "marin"}})
    );
    let backend = &session["delegation"]["responses"];
    assert_eq!(session["delegation"]["type"], "responses");
    assert_eq!(backend["model"], "gpt-6.3-astra");
    assert_eq!(backend["instructions"], "Backend prompt.");
    assert_eq!(backend["reasoning"], json!({"effort": "low"}));
    assert_eq!(
      backend["tools"],
      json!([{"type": "web_search"}]),
      "OpenAI has no X search"
    );
    assert!(session.get("input").is_none(), "a new conversation has no history");
    let text = session.to_string();
    assert!(!text.contains("pt-BR"), "Live has no transcription language setting");
    let careful = payload(
      &SessionSetup {
        reasoning: true,
        voice: String::new(),
        ..setup(Vec::new())
      },
      &VecDeque::new(),
    );
    assert_eq!(careful["delegation"]["responses"]["reasoning"]["effort"], "high");
    // Without it, the lowest effort the backend model takes: every second of reasoning is silence.
    for (model, effort) in [
      ("gpt-6.3-astra", "low"),
      ("gpt-6.2-sol", "low"),
      ("gpt-6.1-terra", "none"),
      ("gpt-6-luna", "none"),
      ("a-model-nobody-knows", "low"),
    ] {
      assert_eq!(backend_effort(false, model), effort, "{model}");
      assert_eq!(backend_effort(true, model), "high", "{model}");
    }
    assert_eq!(
      careful["audio"]["output"],
      json!({}),
      "no voice named: the API's default"
    );
  }

  #[test]
  fn a_provider_without_a_delegation_does_not_open() {
    let bare = SessionSetup {
      delegation: None,
      ..setup(Vec::new())
    };
    assert!(OpenAiProvider::new(bare).is_err());
  }

  #[test]
  fn tool_payloads_are_responses_tools_and_a_bearer_token_goes_in_its_own_field() {
    let remote = ProviderTool::RemoteMcp {
      label: "docs".to_owned(),
      url: "https://docs.example.com/mcp".to_owned(),
      headers: BTreeMap::from([
        ("authorization".to_owned(), "Bearer t".to_owned()),
        ("X-Team".to_owned(), "blue".to_owned()),
      ]),
    };
    assert_eq!(
      tool_payload(&remote).unwrap(),
      json!({
        "type": "mcp",
        "server_label": "docs",
        "server_url": "https://docs.example.com/mcp",
        "require_approval": "never",
        "authorization": "t",
        "headers": {"X-Team": "blue"},
      })
    );
    let basic = ProviderTool::RemoteMcp {
      label: "home".to_owned(),
      url: "https://home.example.com/mcp".to_owned(),
      headers: BTreeMap::from([("Authorization".to_owned(), "Basic abc".to_owned())]),
    };
    let basic = tool_payload(&basic).unwrap();
    assert_eq!(basic["headers"], json!({"Authorization": "Basic abc"}));
    assert!(basic.get("authorization").is_none());
    let function = tool_payload(&ProviderTool::Function(FunctionSpec {
      name: "check_agents".to_owned(),
      description: "Check.".to_owned(),
      parameters: json!({"type": "object", "properties": {}}),
    }))
    .unwrap();
    assert_eq!(function["type"], "function");
    assert_eq!(function["name"], "check_agents");
    assert_eq!(function["parameters"]["type"], "object");
  }

  #[test]
  fn the_history_of_a_resumed_session_is_the_newest_lines_that_fit_after_a_note() {
    let mut history = VecDeque::new();
    assert_eq!(history_input(&history), Vec::<Value>::new());
    history.push_back((Speaker::User, "x".repeat(HISTORY_BYTES)));
    history.push_back((Speaker::User, "How are my agents?".to_owned()));
    history.push_back((Speaker::Assistant, "Two are working.".to_owned()));
    let input = history_input(&history);
    assert_eq!(
      input.len(),
      3,
      "the line that does not fit and everything older is left out"
    );
    assert_eq!(input[0]["role"], "developer");
    assert_eq!(input[0]["content"][0]["text"], prompts::RESUMED);
    assert_eq!(
      input[1],
      json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "How are my agents?"}]})
    );
    assert_eq!(input[2]["role"], "assistant");
    assert_eq!(
      input[2]["content"][0],
      json!({"type": "output_text", "text": "Two are working."})
    );
  }

  #[test]
  fn requests_are_capped_and_reason_at_low_effort() {
    let image = crate::provider::VisionImage {
      bytes: &[0xFF, 0xD8, 0xFF, 0xE0],
      mime: "image/jpeg",
    };
    let request = vision_request(VISION_MODEL, image, "Be the eyes.", "What app?");
    assert_eq!(request["model"], "gpt-6.3-astra");
    assert_eq!(request["store"], false);
    assert_eq!(request["instructions"], "Be the eyes.");
    assert_eq!(request["reasoning"], json!({"effort": "low"}));
    let content = &request["input"][0]["content"];
    assert_eq!(content[0]["type"], "input_image");
    assert_eq!(content[0]["image_url"], "data:image/jpeg;base64,/9j/4A==");
    assert_eq!(content[1], json!({"type": "input_text", "text": "What app?"}));
    let text = text_request(TEXT_MODEL, "Keep it short.", "Transcript");
    assert_eq!(text["model"], "gpt-6-luna");
    assert_eq!(text["max_output_tokens"], TEXT_MAX_TOKENS);
    assert_eq!(text["input"][0]["content"][0]["text"], "Transcript");
  }

  #[test]
  fn the_voices_start_with_the_default_and_say_who_they_are() {
    let voices = builtin_voices();
    assert_eq!(voices.first().map(|voice| voice.id.as_str()), Some(DEFAULT_VOICE));
    let ids: std::collections::BTreeSet<_> = voices.iter().map(|voice| voice.id.as_str()).collect();
    assert_eq!(ids.len(), voices.len(), "no voice is listed twice");
    let summary = |id: &str| {
      voices
        .iter()
        .find(|voice| voice.id == id)
        .map(|voice| voice.summary.clone())
    };
    assert_eq!(summary("compas").as_deref(), Some("Masculine · Spanish (Argentine)"));
    assert_eq!(summary("noeul").as_deref(), Some("Feminine · Korean"));
  }
}
