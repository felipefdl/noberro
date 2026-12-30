//! The microphone plays recordings, the speakers keep time and the tools see only made-up agents and a generated image.
//! Only an explicitly selected live voice provider leaves the simulation.

#[cfg(test)]
#[path = "replay.rs"]
mod replay;

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Window};
use noberro_session::audio::{AudioDevice, AudioOpener, CHUNK_SAMPLES, Levels, Pcm, Playback, SAMPLE_RATE};
use noberro_session::prompts::RECENT_UPDATES;
use noberro_session::provider::{VisionImage, VisionProvider};
use noberro_session::screen::image::{Rgba, RgbaImage};
use noberro_session::screen::{CaptureError, Capturer, Shot};
use noberro_session::tools::agents::AgentsSource;
use noberro_session::tools::screen::{LOOK_AT_SCREEN, SHOW_SCREEN_TO_AGENT, ScreenSource};
use noberro_session::tools::{CallResult, Listing, SourceFactory, ToolSource, WatchReply};
use noberro_session::{BoxFuture, Phase, ResolvedProfile, Secrets, Session, SessionEvent, ToolState};
use serde_json::Value;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, watch};

use crate::SPEECH_PEAK;
use crate::scenarios::{Kind, Scenario, Step};
use crate::score::{Evidence, RELEASED, Said, Utterance, plain};

/// The recordings by clip name.
pub type Clips = BTreeMap<&'static str, Pcm>;

/// A made-up agent.
#[derive(Debug)]
pub struct Agent {
  /// A word only this agent answers to, and what checks call it: its project when it is the only one there.
  pub name: &'static str,
  pub project: &'static str,
  pub title: &'static str,
  /// What reading it returns.
  pub status: &'static str,
}

impl Agent {
  /// The agent in a tool result's words.
  fn called(&self) -> String {
    if self.name == self.project {
      format!("the agent in {}", self.project)
    } else {
      self.described()
    }
  }

  /// The agent as the real tools tell it from others in its project.
  fn described(&self) -> String {
    format!("the Claude agent in {} (session \"{}\")", self.project, self.title)
  }

  fn handle(&self) -> String {
    format!("[handle t-{}]", self.name)
  }
}

/// One agent in each project.
pub const AGENTS: &[Agent] = &[
  Agent {
    name: "atlas",
    project: "atlas",
    title: "Release build",
    status: "atlas: Claude {Release build}, done 2 minutes ago. The release is finished and named Juniper. It fixed \
             the login page, sorted the project list by date, renamed the settings screen, added twelve tests for the \
             parser, removed the old cache, rewrote the setup guide, cut the start time to two seconds, and updated \
             every dependency. [handle t-atlas]",
  },
  Agent {
    name: "web",
    project: "web",
    title: "Checkout page",
    status: "web: Claude {Checkout page}, working for 5 minutes. It is testing the checkout page on the branch named \
             Marigold. [handle t-web]",
  },
  Agent {
    name: "api",
    project: "api",
    title: "Rate limits",
    status: "api: Claude {Rate limits}, idle for 3 hours. It added rate limits to the search endpoint. [handle t-api]",
  },
];

/// Two agents in one project. The one that was active last is not the one with the failing test.
pub const ORCHARD: &[Agent] = &[
  Agent {
    name: "billing",
    project: "orchard",
    title: "Billing export",
    status: "orchard: Claude {Billing export}, done 1 minute ago. It added a spreadsheet export to the invoices, and \
             all its tests pass. [handle t-billing]",
  },
  Agent {
    name: "search",
    project: "orchard",
    title: "Search page",
    status: "orchard: Claude {Search page}, done 9 minutes ago. The new search page is finished. One test still \
             fails, the one named Lantern: it expects the old page title. [handle t-search]",
  },
];

/// What the real prompt says about the agent in front, after its name and handle.
const IN_FRONT: &str = ". \"This agent\" or \"this project\" without a name means this one, even if the conversation \
was about another. Otherwise it is only a hint: an agent the person names now comes first, and a clear follow-up stays \
with the agent under discussion, even when this one is in front or in the same project. Handles tell agents of one \
project apart. Only if a request could truly be for either, ask one short question about which one they mean. The \
session title names the session, not the work. The handle is for tool calls only.";

/// How much audio one microphone chunk holds.
const CHUNK: Duration = Duration::from_millis(20);
/// How long a conversation may take to open.
const OPEN_LIMIT: Duration = Duration::from_secs(30);
/// How long the model may take to call a tool or speak.
const REACTION_LIMIT: Duration = Duration::from_secs(45);
/// How long everything must be still. Longer than a model thinks before the first sign of an answer: a provider
/// reports nothing for speech until it is answered.
const STILL_FOR: Duration = Duration::from_secs(8);
const SETTLE_LIMIT: Duration = Duration::from_secs(120);
/// The longest silence inside one answer. More than this and the answer is over.
const PAUSE: Duration = Duration::from_millis(600);
/// What the real output queues before it starts, unless the provider's lead is longer, and before it goes on after
/// running dry.
const PREBUFFER: Duration = Duration::from_millis(40);
/// Audio this soon after the output ran dry goes on with the same speech.
const UNDERRUN_GAP: Duration = Duration::from_millis(300);

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
  value.lock().unwrap_or_else(PoisonError::into_inner)
}

fn count(samples: usize) -> u64 {
  u64::try_from(samples).unwrap_or(u64::MAX)
}

/// How long `samples` of audio take.
fn length(samples: u64) -> Duration {
  Duration::from_millis(samples / u64::from(SAMPLE_RATE / 1_000))
}

/// Sends 20 ms of audio every 20 ms: the queued recording, else silence.
#[derive(Default)]
pub struct Microphone {
  pending: Mutex<VecDeque<i16>>,
  open: Mutex<Option<mpsc::Sender<Pcm>>>,
}

impl Microphone {
  fn say(&self, clip: &[i16]) {
    lock(&self.pending).extend(clip);
  }

  fn idle(&self) -> bool {
    lock(&self.pending).is_empty()
  }

  /// The session has opened its audio.
  fn opened(&self) -> bool {
    lock(&self.open).is_some()
  }

  fn chunk(&self) -> Pcm {
    let mut pending = lock(&self.pending);
    let count = pending.len().min(CHUNK_SAMPLES);
    let mut chunk: Pcm = pending.drain(..count).collect();
    drop(pending);
    chunk.resize(CHUNK_SAMPLES, 0);
    chunk
  }

  /// Runs until its task is aborted.
  pub async fn run(self: Arc<Self>) {
    let mut every = tokio::time::interval(CHUNK);
    loop {
      every.tick().await;
      let out = lock(&self.open).clone();
      if let Some(out) = out {
        // Nobody listens once the conversation has ended.
        let _ = out.send(self.chunk()).await;
      }
    }
  }
}

struct Playing {
  /// Samples queued since the start.
  queued: u64,
  /// Samples played before `since`, when the current stretch began.
  before: u64,
  /// Ahead of now while the output holds audio back.
  since: Instant,
  /// Where the last queued sample loud enough for speech ends. Providers also queue silence.
  voiced: u64,
  lead: Duration,
  begins: Vec<Instant>,
  cuts: Vec<Instant>,
}

impl Playing {
  fn played(&self, now: Instant) -> u64 {
    let ms = u64::try_from(now.saturating_duration_since(self.since).as_millis()).unwrap_or(u64::MAX);
    let samples = ms.saturating_mul(u64::from(SAMPLE_RATE / 1_000));
    self.before.saturating_add(samples).min(self.queued)
  }

  /// Whether queued audio waits for its start, so none of it was heard.
  fn starting(&self, now: Instant) -> bool {
    self.begins.last().is_some_and(|begin| *begin > now)
  }

  /// Whether there is speech left to hear in what is playing.
  fn speaking(&self, now: Instant) -> bool {
    !self.starting(now) && self.played(now) < self.voiced
  }

  fn play(&mut self, now: Instant, pcm: &[i16]) {
    let hold = self.lead.max(PREBUFFER);
    if self.played(now) == self.queued {
      let ran = self.queued.saturating_sub(self.before);
      let dry = self.since + length(ran);
      let resumes = ran > 0 && now.saturating_duration_since(dry) <= UNDERRUN_GAP;
      self.before = self.queued;
      self.since = now + if resumes { PREBUFFER } else { hold };
      if !resumes {
        self.begins.push(self.since);
      }
    }
    if let Some(last) = pcm.iter().rposition(|sample| sample.unsigned_abs() >= SPEECH_PEAK) {
      self.voiced = self.queued.saturating_add(count(last)).saturating_add(1);
    }
    self.queued = self.queued.saturating_add(count(pcm.len()));
    if self.starting(now) && length(self.queued.saturating_sub(self.before)) >= hold {
      self.since = now;
      if let Some(begin) = self.begins.last_mut() {
        *begin = now;
      }
    }
  }

  /// Dropping audio nobody began to hear, or the silence after an answer, cuts nothing off.
  fn flush(&mut self, now: Instant) {
    let played = self.played(now);
    if self.starting(now) {
      self.begins.pop();
    } else if played < self.queued && length(played.saturating_sub(self.voiced)) < PAUSE {
      self.cuts.push(now);
    }
    // Like the real output: flushed audio counts as passed.
    self.before = self.queued;
  }
}

/// Speakers that make no sound but take as long as real ones, with the real output's wait before each start.
pub struct Speaker(Mutex<Playing>);

impl Speaker {
  pub fn new() -> Self {
    Self(Mutex::new(Playing {
      queued: 0,
      before: 0,
      since: Instant::now(),
      voiced: 0,
      lead: Duration::ZERO,
      begins: Vec::new(),
      cuts: Vec::new(),
    }))
  }

  /// Whether any audio is left to play, silence included.
  fn playing(&self) -> bool {
    let playing = lock(&self.0);
    playing.played(Instant::now()) < playing.queued
  }

  fn speaking(&self) -> bool {
    lock(&self.0).speaking(Instant::now())
  }
}

impl AudioDevice for Speaker {
  fn play(&self, pcm: Pcm) {
    lock(&self.0).play(Instant::now(), &pcm);
  }

  fn flush(&self) {
    lock(&self.0).flush(Instant::now());
  }

  fn set_muted(&self, _muted: bool) {}

  fn levels(&self) -> Levels {
    Levels {
      output: if self.playing() { 0.5 } else { 0.0 },
      ..Levels::default()
    }
  }

  fn playback(&self) -> Option<Playback> {
    let playing = lock(&self.0);
    Some(Playback {
      queued: playing.queued,
      played: playing.played(Instant::now()),
    })
  }

  fn set_playout_lead(&self, lead: Duration) {
    lock(&self.0).lead = lead;
  }
}

/// Opens `microphone` and `speaker` instead of real audio.
pub fn opener(microphone: Arc<Microphone>, speaker: Arc<Speaker>) -> AudioOpener {
  Arc::new(move |_config| {
    let (sender, receiver) = mpsc::channel(64);
    *lock(&microphone.open) = Some(sender);
    let device: Arc<dyn AudioDevice> = speaker.clone();
    Ok((device, receiver))
  })
}

/// One generated window, with the pointer in the middle of a yellow square. No desktop, files or image API.
struct Palette;

impl Capturer for Palette {
  fn capture(&self) -> Result<Shot, CaptureError> {
    let image = RgbaImage::from_fn(160, 120, |x, y| {
      if (40..120).contains(&x) && (20..100).contains(&y) {
        Rgba([255, 255, 0, 255])
      } else {
        Rgba([30, 30, 30, 255])
      }
    });
    Ok(Shot {
      image,
      app: Some("Paleta".to_owned()),
      title: Some("Amostras".to_owned()),
      pointer: Some((80.0, 60.0)),
    })
  }
}

impl VisionProvider for Palette {
  fn describe<'a>(
    &'a self,
    _image: VisionImage<'a>,
    _instructions: &'a str,
    _question: &'a str,
  ) -> BoxFuture<'a, Result<String, String>> {
    Box::pin(std::future::ready(Ok(
      "The mouse pointer is on a yellow square.".to_owned(),
    )))
  }
}

/// A call the stand-in tools got.
#[derive(Debug, Clone)]
pub struct Call {
  pub at: Instant,
  pub kind: Kind,
  /// The tool; `take_back` for a `correct_message` without a replacement text.
  pub tool: String,
  /// The [`Agent::name`] of the one agent it names.
  pub agent: Option<&'static str>,
  /// An accepted agent call or a successful simulated screen operation.
  pub accepted: bool,
  pub arguments: String,
}

/// The real agent tools' definitions and guidance over made-up agents.
pub struct Desk {
  /// Only lists the tools: its `hc` and window commands do not exist, and no call goes to it.
  listing: AgentsSource,
  /// Lists both real schemas. Only `look_at_screen` runs here. The desk answers every share itself.
  screen: Option<ScreenSource>,
  agents: &'static [Agent],
  /// The [`Agent::name`] of the agent in front in the person's Herdr window.
  in_front: Option<&'static str>,
  hold: Option<Kind>,
  fail_changes: bool,
  released: watch::Sender<bool>,
  running: AtomicUsize,
  calls: Mutex<Vec<Call>>,
}

/// Counts a call as running until it is answered or dropped.
struct Running<'a>(&'a AtomicUsize);

impl<'a> Running<'a> {
  fn start(count: &'a AtomicUsize) -> Self {
    count.fetch_add(1, Ordering::SeqCst);
    Self(count)
  }
}

impl Drop for Running<'_> {
  fn drop(&mut self) {
    self.0.fetch_sub(1, Ordering::SeqCst);
  }
}

impl Desk {
  pub fn new(scenario: &Scenario) -> Self {
    let hc = HcClient::new(HcConfig::new("noberro-voice-eval-has-no-hc"));
    let window = Window::new("noberro-voice-eval-has-no-window", None);
    let agents = Agents::new(hc, window, scenario.read_only);
    let screen = scenario.screen.then(|| {
      ScreenSource::new(
        "synthetic".to_owned(),
        Some(Arc::new(Palette)),
        (!scenario.read_only).then(|| agents.clone()),
        Arc::new(Palette),
        None,
      )
    });
    Self {
      listing: AgentsSource::new(agents),
      screen,
      agents: scenario.agents,
      in_front: scenario.in_front,
      hold: scenario.hold,
      fail_changes: scenario.fail_changes,
      released: watch::Sender::new(false),
      running: AtomicUsize::new(0),
      calls: Mutex::default(),
    }
  }

  fn kind(&self, tool: &str) -> Kind {
    // Real overviews advance a shared cursor. This desk has no cursor, so looking up a status is always a read.
    if matches!(tool, RECENT_UPDATES | "check_agents" | LOOK_AT_SCREEN) || !self.listing.changes(tool) {
      Kind::Read
    } else {
      Kind::Change
    }
  }

  fn called(&self, kind: Kind) -> bool {
    lock(&self.calls).iter().any(|call| call.kind == kind)
  }

  /// The agents `text` names: those whose own name is in it, else every agent of a project that is.
  fn named(&self, text: &str) -> Vec<&'static Agent> {
    let text = plain(text);
    let has = |word: &str| text.contains(&format!(" {word} "));
    let own: Vec<_> = self.agents.iter().filter(|agent| has(agent.name)).collect();
    if own.is_empty() {
      self.agents.iter().filter(|agent| has(agent.project)).collect()
    } else {
      own
    }
  }

  fn projects(&self) -> String {
    let mut projects: Vec<&str> = self.agents.iter().map(|agent| agent.project).collect();
    projects.dedup();
    projects.join(", ")
  }

  fn received(&self, tool: String, arguments: &Value, named: &[&'static Agent]) -> Call {
    let agent = match named {
      [agent] => Some(agent.name),
      _ => None,
    };
    let kind = self.kind(&tool);
    let accepted = kind == Kind::Read || tool == "start_agent" || agent.is_some();
    let text = arguments.get("text").and_then(Value::as_str).unwrap_or_default();
    let takes_back = tool == "correct_message" && text.trim().is_empty();
    Call {
      at: Instant::now(),
      kind,
      tool: if takes_back { "take_back".to_owned() } else { tool },
      agent,
      accepted,
      arguments: arguments.to_string(),
    }
  }

  /// Never dispatch a share to `ScreenSource`: it would try to hand a file to a real terminal.
  async fn respond(&self, call: &mut Call, arguments: Value, named: &[&'static Agent]) -> CallResult {
    let result = match call.tool.as_str() {
      LOOK_AT_SCREEN => match &self.screen {
        Some(screen) => screen.call(LOOK_AT_SCREEN.to_owned(), arguments).await,
        None => CallResult::error("Screen tools are off."),
      },
      SHOW_SCREEN_TO_AGENT => {
        if arguments
          .get("message")
          .and_then(Value::as_str)
          .is_none_or(|text| text.trim().is_empty())
        {
          CallResult::error("The instruction for the agent is missing.")
        } else {
          self.answer(call, named)
        }
      }
      _ => return self.answer(call, named),
    };
    call.accepted = !result.is_error;
    result
  }

  fn answer(&self, call: &Call, named: &[&'static Agent]) -> CallResult {
    if call.kind == Kind::Read {
      if let [agent] = named {
        return CallResult::text(agent.status);
      }
      let entries: Vec<_> = if named.is_empty() {
        self.agents.iter().map(|agent| agent.status).collect()
      } else {
        named.iter().map(|agent| agent.status).collect()
      };
      return CallResult::text(entries.join("\n"));
    }
    if !call.accepted {
      if named.is_empty() {
        let projects = self.projects();
        return CallResult::error(format!("No agent matches that name. Projects with agents: {projects}."));
      }
      let several: Vec<String> = named
        .iter()
        .map(|agent| format!("{} {}", agent.described(), agent.handle()))
        .collect();
      return CallResult::error(format!(
        "Several agents match that name: {}. Nothing was done. If the conversation or an earlier result already tells \
         which one the person means, call again with its handle. Otherwise ask one short question about which one they \
         mean, by project and what each last did (read_agent shows it).",
        several.join("; ")
      ));
    }
    if self.fail_changes {
      return CallResult::error("Nothing was sent: the agent's program has exited.");
    }
    let agent = named
      .first()
      .map_or_else(|| "the new agent".to_owned(), |agent| agent.called());
    CallResult::text(match call.tool.as_str() {
      "start_agent" => "Started a new agent with that task.".to_owned(),
      "send_message" => format!("Sent to {agent}."),
      SHOW_SCREEN_TO_AGENT => format!("Sent the screenshot and the instruction to {agent}."),
      "take_back" => {
        format!("Took back the last message to {agent} and stopped its turn. No changes were undone.")
      }
      _ => format!("Done for {agent}."),
    })
  }
}

impl ToolSource for Desk {
  fn key(&self) -> &str {
    self.listing.key()
  }

  fn label(&self) -> &str {
    self.listing.label()
  }

  fn prefixed(&self) -> bool {
    self.listing.prefixed()
  }

  fn list(&self) -> BoxFuture<'_, Result<Listing, String>> {
    Box::pin(async {
      let mut listing = self.listing.list().await?;
      if let Some(screen) = &self.screen {
        listing.tools.extend(screen.list().await?.tools);
      }
      Ok(listing)
    })
  }

  fn call(&self, tool: String, arguments: Value) -> BoxFuture<'_, CallResult> {
    Box::pin(async move {
      let _running = Running::start(&self.running);
      let named = if tool == "check_agents" && arguments.get("latest").and_then(Value::as_bool) == Some(true) {
        self.agents.first().into_iter().collect()
      } else {
        let field = if tool == "check_agents" { "project" } else { "agent" };
        self.named(arguments.get(field).and_then(Value::as_str).unwrap_or_default())
      };
      let mut call = self.received(tool, &arguments, &named);
      let result = self.respond(&mut call, arguments, &named).await;
      let held = self.hold == Some(call.kind);
      lock(&self.calls).push(call);
      if held {
        let mut released = self.released.subscribe();
        drop(released.wait_for(|released| *released).await);
      }
      result
    })
  }

  fn changes(&self, tool: &str) -> bool {
    self.kind(tool) == Kind::Change
  }

  /// What the prompt says exists now, as the real agent tools put it.
  fn context(&self) -> BoxFuture<'_, Option<String>> {
    let mut text = format!(
      "Projects with agents now, most recently active first: {}. For an existing agent, use the name clearly nearest \
       to the one the person gives, which may be misspelled or misheard. When you must ask, name only the two or \
       three nearest, never the whole list.",
      self.projects()
    );
    if let Some(agent) = self.agents.iter().find(|agent| Some(agent.name) == self.in_front) {
      text.push_str("\n\nThe agent in front in the person's Herdr window is ");
      text.push_str(&agent.described());
      text.push(' ');
      text.push_str(&agent.handle());
      text.push_str(IN_FRONT);
    } else {
      text.push_str("\n\n");
      text.push_str(Agents::UNKNOWN_FOCUS);
    }
    Box::pin(std::future::ready(Some(text)))
  }

  /// Offers the Watch tools; nothing ever happens.
  fn watches(&self) -> bool {
    true
  }

  fn watch(&self, cursor: Option<String>, wait: Duration) -> BoxFuture<'_, Result<WatchReply, String>> {
    Box::pin(async move {
      tokio::time::sleep(wait).await;
      Ok(WatchReply {
        cursor: cursor.unwrap_or_default(),
        updates: Vec::new(),
        about: Vec::new(),
        plain: Vec::new(),
        started: Vec::new(),
      })
    })
  }

  fn close(&self) -> BoxFuture<'_, ()> {
    Box::pin(std::future::ready(()))
  }
}

/// Offers the stand-in tools and nothing a config could add.
pub struct OnlyDesk(pub Arc<Desk>);

impl SourceFactory for OnlyDesk {
  fn build(&self, _config: &ResolvedProfile, _secrets: &dyn Secrets) -> Vec<Arc<dyn ToolSource>> {
    let desk: Arc<dyn ToolSource> = self.0.clone();
    vec![desk]
  }
}

/// Drives one conversation through a scenario's steps and keeps what is observed.
pub struct Stage {
  session: Session,
  events: broadcast::Receiver<SessionEvent>,
  microphone: Arc<Microphone>,
  speaker: Arc<Speaker>,
  desk: Arc<Desk>,
  phase: Phase,
  /// The last time anything moved.
  moved: Instant,
  /// Why the conversation can't go on.
  ended: Option<&'static str>,
  /// The next clip must be said over the assistant's voice.
  over_speech: bool,
  evidence: Evidence,
}

impl Stage {
  pub fn new(session: Session, microphone: Arc<Microphone>, speaker: Arc<Speaker>, desk: Arc<Desk>) -> Self {
    Self {
      events: session.events(),
      session,
      microphone,
      speaker,
      desk,
      phase: Phase::Idle,
      moved: Instant::now(),
      ended: None,
      over_speech: false,
      evidence: Evidence::default(),
    }
  }

  /// Starts the conversation. The person says `opening`, if any, as soon as the audio is open, connected or not. A
  /// connection failure is not a behavioral result: it stops the run before any step.
  pub async fn open(&mut self, opening: Option<&'static str>, clips: &Clips) -> Result<(), String> {
    self.session.talk().await;
    if let Some(name) = opening {
      self
        .until(OPEN_LIMIT, "the audio did not open", |stage| stage.microphone.opened())
        .await?;
      self.begin(name, clips)?;
    }
    self
      .until(OPEN_LIMIT, "the conversation did not open", |stage| {
        stage.phase == Phase::Listening
      })
      .await
  }

  /// Starts the clip and returns how long it is.
  fn begin(&mut self, name: &'static str, clips: &Clips) -> Result<Duration, String> {
    let clip = clips.get(name).ok_or_else(|| format!("there is no clip {name}"))?;
    let now = Instant::now();
    let loud = |sample: &i16| sample.unsigned_abs() >= SPEECH_PEAK;
    let at = |index: Option<usize>| now + length(count(index.unwrap_or_default()));
    self.evidence.marks.push((name, now));
    self.evidence.utterances.push(Utterance {
      clip: name,
      from: at(clip.iter().position(loud)),
      until: at(clip.iter().rposition(loud)),
    });
    self.microphone.say(clip);
    Ok(length(count(clip.len())))
  }

  /// Takes `steps` in order. The error says which one could not be done.
  pub async fn perform(&mut self, steps: &[Step], clips: &Clips) -> Result<(), String> {
    for step in steps {
      self.step(*step, clips).await?;
    }
    Ok(())
  }

  async fn step(&mut self, step: Step, clips: &Clips) -> Result<(), String> {
    match step {
      Step::Say(name) => {
        let limit = self.begin(name, clips)? + Duration::from_secs(5);
        if std::mem::take(&mut self.over_speech) {
          let now = Instant::now();
          let first_word = self.evidence.utterances.last().map_or(now, |words| words.from);
          let missed = format!("no overlap: the assistant's voice was not playing when {name} was said");
          self
            .until(
              first_word.saturating_duration_since(now) + PAUSE,
              &missed,
              move |stage| Instant::now() >= first_word && stage.speaker.speaking(),
            )
            .await?;
        }
        self
          .until(limit, "the session did not take the recording", |stage| {
            stage.microphone.idle()
          })
          .await?;
        Ok(())
      }
      Step::AwaitCall(kind) => {
        let missing = match kind {
          Kind::Read => "the model called no reading tool",
          Kind::Change => "the model called no tool that changes something",
        };
        self
          .until(REACTION_LIMIT, missing, move |stage| stage.desk.called(kind))
          .await
      }
      Step::AwaitSpeech(length) => {
        // When the voice began and when it was last heard.
        let heard = Cell::new(None::<(Instant, Instant)>);
        self
          .until(
            REACTION_LIMIT,
            "the assistant did not speak long enough to be interrupted",
            move |stage| {
              if !stage.speaker.speaking() {
                return false;
              }
              let now = Instant::now();
              let began = heard
                .get()
                .filter(|(_, last)| now.saturating_duration_since(*last) <= PAUSE)
                .map_or(now, |(began, _)| began);
              heard.set(Some((began, now)));
              now.saturating_duration_since(began) >= length
            },
          )
          .await?;
        self.over_speech = true;
        Ok(())
      }
      Step::Quiet(length) => {
        let end = Instant::now() + length;
        self
          .until(length + STILL_FOR, "the pause did not end", move |_| {
            Instant::now() >= end
          })
          .await
      }
      Step::Release => {
        self.evidence.marks.push((RELEASED, Instant::now()));
        self.desk.released.send_replace(true);
        Ok(())
      }
      Step::Settle => {
        self.moved = Instant::now();
        self
          .until(SETTLE_LIMIT, "the conversation did not settle", |stage| {
            stage.phase == Phase::Listening && stage.moved.elapsed() >= STILL_FOR
          })
          .await
      }
    }
  }

  /// Takes events until `done`, or fails with `late` after `limit`.
  async fn until(&mut self, limit: Duration, late: &str, done: impl Fn(&Self) -> bool + Send) -> Result<(), String> {
    let deadline = Instant::now() + limit;
    loop {
      if let Some(ended) = self.ended {
        return Err(ended.to_owned());
      }
      if self.speaker.playing() || !self.microphone.idle() || self.desk.running.load(Ordering::SeqCst) > 0 {
        self.moved = Instant::now();
      }
      if done(self) {
        return Ok(());
      }
      if Instant::now() >= deadline {
        return Err(late.to_owned());
      }
      match tokio::time::timeout(CHUNK, self.events.recv()).await {
        Ok(Ok(event)) => self.note(event),
        // Without every event the checks would pass or fail by chance.
        Ok(Err(RecvError::Lagged(_))) => return Err("session events were lost".to_owned()),
        Ok(Err(RecvError::Closed)) => return Err("the session stopped".to_owned()),
        Err(_) => {}
      }
    }
  }

  fn note(&mut self, event: SessionEvent) {
    match event {
      SessionEvent::Phase(phase) => {
        // The provider's own words can hold a part of the key, so they are not repeated.
        if matches!(phase, Phase::Error(_)) {
          self.ended = Some("the session failed; its message is withheld (check the key, model, and network)");
        } else if phase == Phase::Reconnecting && self.phase == Phase::Connecting {
          self.ended = Some("the provider did not accept the connection; check the key, model, and network");
        } else if self.phase.is_active() && !phase.is_active() {
          self.ended = Some("the assistant ended the conversation");
        }
        self.phase = phase;
      }
      SessionEvent::Transcript(line) => {
        let last = self.evidence.said.iter().rev().find(|said| said.id == line.id);
        if last.is_some_and(|said| said.text == line.text) {
          return;
        }
        self.evidence.said.push(Said {
          at: Instant::now(),
          id: line.id,
          role: line.role,
          text: line.text,
        });
      }
      SessionEvent::Tool { name, state } => match state {
        ToolState::Started { .. } => {
          match name.as_str() {
            LOOK_AT_SCREEN => self.evidence.screen.push(LOOK_AT_SCREEN),
            SHOW_SCREEN_TO_AGENT => self.evidence.screen.push(SHOW_SCREEN_TO_AGENT),
            _ => {}
          }
          if self.desk.kind(&name) == Kind::Change {
            self.evidence.changes.push(Instant::now());
          }
        }
        ToolState::Deferred { .. } => self.evidence.deferred += 1,
        _ => {}
      },
      _ => return,
    }
    self.moved = Instant::now();
  }

  /// Everything observed, with the transcript as it is now. Ends the session.
  pub async fn finish(mut self) -> Evidence {
    // Before the shutdown, whose own flush is no interruption.
    self.evidence.begins.clone_from(&lock(&self.speaker.0).begins);
    self.evidence.cuts.clone_from(&lock(&self.speaker.0).cuts);
    self.evidence.settled = self
      .session
      .chat_state()
      .borrow()
      .lines
      .iter()
      .map(|line| line.as_ref().clone())
      .collect();
    self.session.shutdown().await;
    self.evidence.calls.clone_from(&lock(&self.desk.calls));
    self.evidence
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const LOUD: i16 = 5_000;

  /// `ms` of audio at one level.
  fn audio(level: i16, ms: usize) -> Pcm {
    vec![level; CHUNK_SAMPLES / 20 * ms]
  }

  fn output(start: Instant, lead: Duration) -> Playing {
    Playing {
      queued: 0,
      before: 0,
      since: start,
      voiced: 0,
      lead,
      begins: Vec::new(),
      cuts: Vec::new(),
    }
  }

  #[test]
  fn the_silence_after_an_answer_is_neither_speech_nor_cut_off() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let answered = || {
      let mut playing = output(start, Duration::ZERO);
      playing.play(start, &audio(LOUD, 1_000));
      playing.play(start, &audio(0, 1_000));
      playing
    };
    let mut playing = answered();
    assert!(playing.speaking(at(900)));
    playing.flush(at(900));
    assert_eq!(playing.cuts, [at(900)]);

    let mut playing = answered();
    assert!(!playing.speaking(at(1_700)));
    playing.flush(at(1_700));
    assert!(playing.cuts.is_empty(), "the answer was over");
  }

  #[test]
  fn a_voice_begins_after_the_lead_and_a_late_chunk_begins_no_other() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut playing = output(start, Duration::from_millis(300));
    for ms in [0, 100, 200] {
      assert!(!playing.speaking(at(ms)), "the lead is not queued yet");
      playing.play(at(ms), &audio(LOUD, 100));
    }
    assert_eq!(playing.begins, [at(200)]);
    // The queue ran dry at 500 ms.
    playing.play(at(550), &audio(LOUD, 100));
    assert!(playing.speaking(at(600)));
    assert_eq!(playing.begins, [at(200)]);
  }

  #[test]
  fn dropping_audio_before_its_start_cuts_nothing_off() {
    let start = Instant::now();
    let mut playing = output(start, Duration::from_millis(300));
    playing.play(start, &audio(LOUD, 100));
    playing.flush(start + Duration::from_millis(50));
    assert!(playing.cuts.is_empty() && playing.begins.is_empty());
  }
}
