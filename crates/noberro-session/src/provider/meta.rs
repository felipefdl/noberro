//! [Muse Realtime Voice](https://dev.meta.ai/docs/muse-realtime-voice) with client-side delegation.
//!
//! The same Meta Responses loop runs typed turns and work handed over by the speaker.
//!
//! Live probes: speech cancels the reply in progress, reported as a `turn_detected` cancellation just before
//! `speech_started`. Every utterance with words got a reply, created in the same moment as its transcript. A
//! `response.create` sent while an utterance waits is queued behind the reply to it. A delegation still takes its
//! result after a newer utterance. Muse rejects typed user messages, so a typed turn needs a new session with the
//! turn in its history. A developer read-back produced audio without a user turn in three of three sessions.

mod audio;
mod catalog;
mod models;
#[cfg(test)]
mod tests;
mod turns;
mod wire;

use std::collections::{HashMap, VecDeque};
use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};

use self::audio::{Microphone, PERIOD};
pub(super) use self::catalog::{voice_sample, voices};
pub(super) use self::models::{MetaText, MetaVision};
use self::turns::{Heard, history, spoken_items};
use self::wire::Voice;
use super::chat::{Api, Chat};
use super::{ProviderEvent, Record, SessionSetup, TextProvider, ToolUpdate, VoiceProvider};
use crate::audio::Pcm;
use crate::prompts;
#[cfg(test)]
use crate::session::Role;
use crate::util::{BoxFuture, Task};

/// Meta's speech-to-speech model.
pub const VOICE_MODEL: &str = "muse-realtime-voice-1.0";
/// Realtime models offered in Settings.
pub const VOICE_MODELS: &[&str] = &[VOICE_MODEL];
/// Default voice in Meta's catalog.
pub const DEFAULT_VOICE: &str = "jade";
/// Models used for reasoning and tools. <https://dev.meta.ai/docs/models>
pub const BACKEND_MODELS: &[&str] = &["muse-spark-1.3", "muse-ember-1.1", "muse-wonder-1.0"];
/// Screen descriptions use Spark's image input.
pub const VISION_MODEL: &str = "muse-spark-1.3";
/// Background work and the promise check use Ember.
pub const TEXT_MODEL: &str = "muse-ember-1.1";
/// The stream arrives at playback speed. Buffer three 40 ms frames before starting playback.
pub const PLAYOUT_LEAD: Duration = Duration::from_millis(120);

/// Muse reasoning cannot be disabled. <https://dev.meta.ai/docs/reasoning>
pub const fn backend_effort(reasoning: bool) -> &'static str {
  if reasoning { "high" } else { "low" }
}

/// How long Muse may stay silent when it owes an event.
const STALLED: Duration = Duration::from_secs(30);
/// How long an utterance waits for a reply to begin. Muse needs about 200 ms.
const UNANSWERED: Duration = Duration::from_secs(5);

type Events = mpsc::UnboundedSender<ProviderEvent>;
type Incoming = mpsc::UnboundedReceiver<ProviderEvent>;

/// One voice conversation. The actor owns its durable history across rests and reconnects.
pub struct MetaProvider {
  commands: mpsc::UnboundedSender<Command>,
  _task: Task,
}

impl MetaProvider {
  /// Set up a speaker and backend. Opening the socket waits for [`VoiceProvider::connect`].
  pub fn new(setup: SessionSetup) -> Result<Self, String> {
    let private = setup.private;
    let client = Client::new(setup)?;
    let (commands, rx) = mpsc::unbounded_channel();
    Ok(Self {
      commands,
      _task: Task::spawn(crate::logging::session_task(private, client.run(rx))),
    })
  }

  fn send(&self, command: Command) {
    let _ = self.commands.send(command);
  }
}

impl VoiceProvider for MetaProvider {
  fn connect(&self) -> Incoming {
    let (tx, rx) = mpsc::unbounded_channel();
    self.send(Command::Connect(tx));
    rx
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
    self.send(Command::Context(Some(text)));
  }
  fn clear_context(&self) {
    self.send(Command::Context(None));
  }
  fn send_history(&self, record: Record) {
    self.send(Command::History(record));
  }
  fn send_instructions(&self, text: String) {
    self.send(Command::Instructions(text));
  }
  fn send_function_output(&self, call_id: String, output: String) {
    self.send(Command::Output(call_id, output));
  }
  fn acknowledge_function(&self, call_id: String, output: String) {
    self.send(Command::End(call_id, output));
  }
  fn update_tools(&self, update: ToolUpdate) {
    self.send(Command::Update(update));
  }
  fn disconnect(&self) {
    self.send(Command::Disconnect);
  }
  fn close(&self) {
    self.send(Command::Close);
  }
}

enum Command {
  Connect(Events),
  Audio(Pcm),
  Text(String),
  FollowUp(String),
  Context(Option<String>),
  History(Record),
  Instructions(String),
  Output(String, String),
  End(String, String),
  Update(ToolUpdate),
  Disconnect,
  Close,
}

struct Options {
  key: String,
  model: String,
  voice: String,
  speed: crate::config::Speed,
  policy: String,
  capabilities: String,
}

impl Options {
  fn session(&self, record: &Record) -> Value {
    let format = json!({"type":"audio/pcm","rate":24_000});
    let instructions = prompts::paced_voice_instructions(&self.policy, self.speed);
    json!({
      "instructions":instructions, "delegation":{"type":"CLIENT"}, "delegation_instructions":self.capabilities,
      "audio":{"input":{"format":format,"turn_detection":{"create_response":true,"vad_settings":{"type":"native_vad","endpointing_delay_ms":400}}},"output":{"format":format,"voice":self.voice}},
      "preseeded_history":history(record),
    })
  }

  async fn open(&self, url: &str, record: &Record) -> Result<Voice, String> {
    Voice::connect_at(url, &self.key, &self.model, self.session(record)).await
  }
}

struct Client {
  options: Options,
  voice_url: String,
  reviewer: Arc<dyn TextProvider>,
  backend: Chat,
  // A snapshot supplied by the actor, never extended locally.
  record: Record,
  queue: VecDeque<Request>,
  calls: HashMap<String, Call>,
  /// Calls of this backend turn answered with the placeholder. They still run, and the record does not show them.
  deferred: Vec<Call>,
  /// What a newer request stopped before it was finished, until a backend turn has dealt with it.
  unfinished: Unfinished,
  orphans: HashMap<String, Call>,
}

struct Call {
  name: String,
  arguments: String,
}

#[derive(Default)]
struct Unfinished {
  requests: Vec<String>,
  /// Calls made for them whose results had not come. The actor's record has the others.
  calls: Vec<Call>,
}

impl Unfinished {
  /// `answered` is what the speaker already said to the newer words.
  fn note(&self, answered: Option<&str>) -> Option<String> {
    let calls: Vec<(&str, &str)> = self
      .calls
      .iter()
      .map(|c| (c.name.as_str(), c.arguments.as_str()))
      .collect();
    (!self.requests.is_empty() || !calls.is_empty())
      .then(|| prompts::interrupted_work(&self.requests, &calls, answered))
  }
}

enum Request {
  Person(String),
  App(String),
  /// The result of a call from a lost connection, valid only until the person supersedes it.
  Resume(String),
  /// Goes on with [`Client::unfinished`]. The text says how, when it is only a promise the speaker just made.
  Unfinished(Option<String>),
  Delegated(String, String),
}

impl Client {
  fn new(mut setup: SessionSetup) -> Result<Self, String> {
    let speaker = setup.delegation.as_mut().ok_or("Muse voice needs a backend model.")?;
    let reviewer = Arc::new(MetaText::new(setup.api_key.clone(), TEXT_MODEL.to_owned()));
    let options = Options {
      key: setup.api_key.clone(),
      model: std::mem::take(&mut setup.model),
      voice: std::mem::take(&mut setup.voice),
      speed: setup.speed,
      policy: std::mem::take(&mut speaker.voice_instructions),
      capabilities: prompts::muse_delegation(&setup.tools),
    };
    Ok(Self {
      options,
      voice_url: wire::VOICE_URL.to_owned(),
      reviewer,
      backend: Chat::new(Api::Meta, setup),
      record: Record::default(),
      queue: VecDeque::new(),
      calls: HashMap::new(),
      deferred: Vec::new(),
      unfinished: Unfinished::default(),
      orphans: HashMap::new(),
    })
  }

  async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Command>) {
    let mut next = None;
    loop {
      let command = if let Some(command) = next.take() {
        command
      } else if let Some(command) = rx.recv().await {
        command
      } else {
        break;
      };
      match command {
        Command::Connect(events) => {
          let result = self.serve(&events, &mut rx).await;
          self.backend.disconnect();
          // Only unstarted work stays in the queue. A delegation ID belongs to the old socket.
          if let Some(request) = self.queue.front_mut()
            && let Request::Delegated(text, _) = request
          {
            *request = Request::Person(std::mem::take(text));
          }
          self.orphans.extend(self.calls.drain());
          let error = match result {
            Ok(command) => {
              next = command;
              None
            }
            Err(error) => Some(error),
          };
          let _ = events.send(ProviderEvent::Closed(error));
        }
        Command::Close => break,
        command => self.update(command),
      }
    }
  }

  /// Unlike a lost socket, a correction revokes the request. Results still go into the actor's
  /// record but must never ask another model to carry on with the old work.
  /// The next request is told what was stopped, and may still finish it.
  fn supersede(&mut self) {
    let calls = self.calls.drain().chain(self.orphans.drain()).map(|(_, call)| call);
    self.unfinished.calls.extend(calls.chain(self.deferred.drain(..)));
    for request in std::mem::take(&mut self.queue) {
      match request {
        Request::Delegated(words, _) => self.unfinished.requests.push(words),
        Request::Resume(_) | Request::Unfinished(_) => (),
        request => self.queue.push_back(request),
      }
    }
  }

  fn update_tools(&mut self, mut update: ToolUpdate) -> bool {
    let capabilities = prompts::muse_delegation(&update.tools);
    let mut changed = capabilities != self.options.capabilities;
    self.options.capabilities = capabilities;
    if let Some(policy) = update.voice_instructions.take() {
      changed |= policy != self.options.policy;
      self.options.policy = policy;
    }
    self.backend.update_tools(update);
    changed
  }

  fn update(&mut self, command: Command) {
    match command {
      Command::Text(text) => {
        self.supersede();
        self.queue.push_back(Request::Person(text));
      }
      Command::FollowUp(text) => self.queue.push_back(Request::App(text)),
      Command::Context(Some(text)) => self.backend.send_context(text),
      Command::Context(None) => self.backend.clear_context(),
      Command::History(record) => self.record = record,
      Command::Instructions(text) => self.backend.send_instructions(text),
      Command::Update(update) => {
        self.update_tools(update);
      }
      Command::Output(id, output) => {
        if let Some(call) = self.calls.remove(&id) {
          if output == prompts::DEFERRED_OUTPUT {
            self.deferred.push(call);
          }
          self.backend.send_function_output(id, output);
        } else if let Some(call) = self.orphans.remove(&id) {
          self
            .queue
            .push_back(Request::Resume(prompts::orphaned_result(&call.name, &output)));
        }
      }
      Command::End(id, output) => {
        self.calls.remove(&id);
        self.backend.acknowledge_function(id, output);
      }
      Command::Audio(_) | Command::Disconnect | Command::Connect(_) | Command::Close => (),
    }
  }

  async fn serve(
    &mut self,
    events: &Events,
    rx: &mut mpsc::UnboundedReceiver<Command>,
  ) -> Result<Option<Command>, String> {
    // The session can give up before the socket's own deadline. Don't block its retry behind the old handshake.
    let voice = tokio::select! {
      () = events.closed() => return Ok(None),
      result = self.options.open(&self.voice_url, &self.record) => result?,
    };
    let mut live = Live::new(voice, events, self);
    live.emit(ProviderEvent::Ready);
    let mut audio = interval(PERIOD);
    audio.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // A snapshot is current only on the iteration that receives it. Even queued requests
    // wait for the actor to close the interrupted line and record any intervening tools.
    let mut fresh = false;
    loop {
      live.advance(std::mem::take(&mut fresh)).await?;
      tokio::select! {
        command=rx.recv()=>match command {
          Some(Command::Audio(pcm))=>live.mic.push(pcm)?,
          Some(Command::Text(text))=>{
            live.queue_person(text);
            live.interrupt().await?;
          }
          Some(Command::Update(update)) => {
            live.refresh_speaker |= live.client.update_tools(update);
          }
          Some(Command::History(record)) => {
            live.client.record = record;
            live.snapshots_due = live.snapshots_due.saturating_sub(1);
            fresh = live.snapshots_due == 0;
          }
          Some(Command::End(id,output))=>{
            live.client.update(Command::End(id,output));
            live.work=None;
            live.client.unfinished=Unfinished::default();
            live.emit(ProviderEvent::Working(false));
            if live.silent(){live.emit(ProviderEvent::TurnDone);}
          }
          Some(Command::Disconnect)|None=>return Ok(None),
          Some(command @ (Command::Close|Command::Connect(_)))=>return Ok(Some(command)),
          Some(command)=>live.client.update(command),
        },
        ()=events.closed()=>return Ok(None),
        _=audio.tick()=>live.pump().await?,
        event=live.voice.event()=>match event? {
          wire::VoiceEvent::Message(message) => live.speaker(&message).await?,
          wire::VoiceEvent::Rejected(error) => live.rejected(error),
        },
        event=async {match &mut live.work {Some(w)=>w.incoming.recv().await,None=>pending().await}}=>{
          live.backend(event.unwrap_or(ProviderEvent::Closed(None)));
        }
        Some(promise)=live.judges.next(), if !live.judges.is_empty()=>live.judged(promise),
      }
    }
  }
}

/// A reply Muse gave without handing the request over, and whether that left work undone.
struct Promise {
  turn: u64,
  request: String,
  answer: String,
  broken: bool,
}

struct Work {
  /// The person's own words, unless the app asked.
  request: Option<String>,
  /// How many of [`Client::unfinished`]'s requests it was told of. Its end is the end of those and of the calls.
  /// A promise found broken meanwhile comes after them. `None`: it was told nothing.
  told: Option<usize>,
  incoming: Incoming,
  handoff: Option<String>,
  answer: String,
}

enum Reply {
  /// Muse's own reply to speech, with the words it is for. Only this one may hand work to the backend.
  Native(String),
  Acknowledgement,
  Report,
  Cancelled,
}

struct Live<'a> {
  voice: Voice,
  client: &'a mut Client,
  events: &'a Events,
  mic: Microphone,
  heard: Heard,
  refresh_speaker: bool,
  snapshots_due: usize,
  work: Option<Work>,
  /// The reply in progress.
  reply: Option<Reply>,
  /// A reply Noberro asked for that has not begun.
  asked: Option<Reply>,
  reports: VecDeque<Value>,
  spoken: String,
  confirmed: String,
  /// Checks go on after a newer request: only they can tell whether it stopped anything.
  judges: FuturesUnordered<BoxFuture<'static, Promise>>,
  /// How to make good on the newest reply, when that is all there is to do.
  recovery: Option<String>,
  /// What the speaker last said by itself.
  answered: String,
  /// Counts the requests, to tell an old reply's check from the newest one's.
  turn: u64,
  opened: Instant,
  last_progress: Instant,
}

impl<'a> Live<'a> {
  fn new(voice: Voice, events: &'a Events, client: &'a mut Client) -> Self {
    Self {
      voice,
      client,
      events,
      mic: Microphone::default(),
      heard: Heard::default(),
      refresh_speaker: false,
      snapshots_due: 0,
      work: None,
      reply: None,
      asked: None,
      reports: VecDeque::new(),
      spoken: String::new(),
      confirmed: String::new(),
      judges: FuturesUnordered::new(),
      recovery: None,
      answered: String::new(),
      turn: 0,
      opened: Instant::now(),
      last_progress: Instant::now(),
    }
  }

  const fn silent(&self) -> bool {
    self.reply.is_none() && self.asked.is_none()
  }

  fn emit(&self, event: ProviderEvent) {
    let _ = self.events.send(event);
  }

  fn refresh_history(&mut self) {
    self.snapshots_due += 1;
    self.emit(ProviderEvent::RefreshHistory);
  }

  fn queue_person(&mut self, text: String) {
    self.refresh_history();
    // Keep the request until both the actor's snapshot and a clean speaker have arrived.
    // Losing either socket after handing work to the backend is never grounds to send it again.
    self.refresh_speaker = true;
    self.client.queue.push_front(Request::Person(text));
  }

  async fn pump(&mut self) -> Result<(), String> {
    let stalled = self.last_progress.elapsed() > STALLED;
    if stalled && !self.silent() {
      return Err("Muse stopped sending voice events.".to_owned());
    }
    if (stalled && self.heard.speaking) || self.heard.ended.is_some_and(|ended| ended.elapsed() > UNANSWERED) {
      self.unanswered();
    }
    for _ in 0..self.mic.due() {
      let frame = self.mic.frame();
      self.voice.audio(&frame).await?;
    }
    Ok(())
  }

  async fn advance(&mut self, fresh: bool) -> Result<(), String> {
    let delegated = matches!(self.client.queue.front(), Some(Request::Delegated(..)));
    if self.asked.is_some() || (self.reply.is_some() && !delegated) || self.work.is_some() {
      return Ok(());
    }
    // New speech holds back an answer, never a request. The check of an older reply holds back neither.
    let listening = self.heard.listening();
    let answer = !self.reports.is_empty();
    let request = !answer && self.person_waits();
    if (listening && !request) || !(self.judges.is_empty() || answer || request) {
      return Ok(());
    }
    let reopen = !delegated
      && !listening
      && (self.refresh_speaker || (self.opened.elapsed() > Duration::from_mins(59) && self.reports.is_empty()));
    let dispatch = self.reports.is_empty() && !self.client.queue.is_empty();
    if (reopen || dispatch) && !fresh {
      if self.snapshots_due == 0 {
        self.refresh_history();
      }
      return Ok(());
    }
    if reopen {
      self.reseed().await?;
    }
    if let Some(item) = self.reports.pop_front() {
      self
        .voice
        .send("conversation.item.create", json!({"item":item}))
        .await?;
      self.speak(Reply::Report).await?;
    } else if let Some(request) = self.client.queue.pop_front() {
      self.start(request);
    }
    Ok(())
  }

  fn person_waits(&self) -> bool {
    matches!(
      self.client.queue.front(),
      Some(Request::Person(_) | Request::Delegated(..))
    )
  }

  async fn speak(&mut self, reply: Reply) -> Result<(), String> {
    self.asked = Some(reply);
    self.last_progress = Instant::now();
    self.voice.send("response.create", json!({})).await
  }

  async fn reseed(&mut self) -> Result<(), String> {
    self.voice = self
      .client
      .options
      .open(&self.client.voice_url, &self.client.record)
      .await?;
    self.spoken.clear();
    self.refresh_speaker = false;
    self.opened = Instant::now();
    // Delegation IDs only name turns on the old connection.
    if let Some(first) = self.reports.front_mut()
      && first.get("delegation_id").is_some()
    {
      let part = first
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .ok_or("Missing Muse report.")?;
      *first = turns::read_back(part);
    }
    Ok(())
  }

  /// A newer request replaces the work in progress and what was still to be said about it.
  fn abandon_work(&mut self) {
    if let Some(work) = self.work.take() {
      self.client.backend.disconnect();
      self.client.unfinished.requests.extend(work.request);
    }
    self.client.supersede();
    self.turn += 1;
    self.recovery = None;
    self.reports.clear();

    if let Some(asked) = &mut self.asked {
      *asked = Reply::Cancelled;
    }
    self.emit(ProviderEvent::Working(false));
  }

  async fn interrupt(&mut self) -> Result<(), String> {
    self.abandon_work();
    if self.reply.is_some() && !matches!(self.reply, Some(Reply::Cancelled)) {
      self.reply = Some(Reply::Cancelled);
      self.voice.send("response.cancel", json!({})).await?;
    }
    Ok(())
  }

  /// Someone speaks. Muse has already cancelled its reply; the work behind it goes on until a reply begins.
  fn onset(&mut self) {
    self.last_progress = Instant::now();
    if !std::mem::replace(&mut self.heard.speaking, true) {
      if let Some(reply) = &mut self.reply {
        *reply = Reply::Cancelled;
      }
      self.emit(ProviderEvent::SpeechOnset);
    }
  }

  /// Muse did not react to what it heard. What the sound cut short is over, and the rest goes on.
  fn unanswered(&mut self) {
    let words = std::mem::take(&mut self.heard).take_words();
    if let Some(words) = words {
      self.emit(ProviderEvent::UserRecord(words));
    }
    self.emit(ProviderEvent::SpeechIgnored);
    self.settle();
  }

  /// A reply begins. While an utterance waits it is Muse's own reply to that utterance.
  async fn created(&mut self) -> Result<(), String> {
    self.spoken.clear();
    if self.heard.ended.take().is_none()
      && let Some(asked) = self.asked.take()
    {
      let outdated = matches!(asked, Reply::Cancelled);
      self.reply = Some(asked);
      if outdated {
        self.voice.send("response.cancel", json!({})).await?;
      }
      return Ok(());
    }
    self.abandon_work();
    self.emit(ProviderEvent::UserSpeechStarted);
    self.emit(ProviderEvent::UserSpeechStopped);
    self.reply = Some(Reply::Native(String::new()));
    self.heard.delegation = None;
    let words = self.heard.take_words();
    self.heard.unnamed = words.is_none();
    if let Some(words) = words {
      self.named(words);
    }
    Ok(())
  }

  fn transcribed(&mut self, words: &str) {
    let words = words.trim();
    if std::mem::take(&mut self.heard.unnamed) {
      self.named(words.to_owned());
    } else if self.heard.listening() {
      self.heard.add(words);
    } else if !words.is_empty() {
      self.emit(ProviderEvent::UserRecord(words.to_owned()));
    }
  }

  /// The words of the utterance the latest native reply is for.
  fn named(&mut self, words: String) {
    let delegation = self.heard.delegation.take();
    if words.is_empty() {
      return;
    }
    self.emit(ProviderEvent::UserTranscript(words.clone()));
    self.refresh_history();
    if let Some(id) = delegation {
      self.client.queue.push_front(Request::Delegated(words, id));
    } else if let Some(Reply::Native(request)) = &mut self.reply {
      *request = words;
    }
  }

  fn start(&mut self, request: Request) {
    let client = &mut *self.client;
    let told = (!matches!(request, Request::App(_) | Request::Resume(_))).then_some(client.unfinished.requests.len());
    let mut record = client.record.clone();
    if let Request::Person(text) | Request::Delegated(text, _) = &request {
      turns::remove_request(&mut record, text.trim());
    }
    let (mut text, person, handoff) = match request {
      Request::Person(text) => (text, true, None),
      Request::Delegated(text, id) => (text, true, Some(id)),
      Request::App(text) | Request::Resume(text) | Request::Unfinished(Some(text)) => (text, false, None),
      Request::Unfinished(None) => (
        client.unfinished.note(Some(&self.answered)).unwrap_or_default(),
        false,
        None,
      ),
    };
    let request = person.then(|| text.clone());
    if person && let Some(note) = client.unfinished.note(None) {
      text.push_str("\n\n");
      text.push_str(&note);
    }

    client.backend.send_history(record);
    let incoming = client.backend.connect();
    client.backend.send_text(text);
    self.work = Some(Work {
      request,
      told,
      incoming,
      handoff,
      answer: String::new(),
    });
    self.emit(ProviderEvent::Working(true));
  }

  fn backend(&mut self, event: ProviderEvent) {
    let Some(work) = &mut self.work else {
      return;
    };
    match event {
      ProviderEvent::Ready => (),
      ProviderEvent::AssistantDelta(delta) => work.answer.push_str(&delta),
      ProviderEvent::TurnDone => {
        let mut answer = std::mem::take(&mut work.answer);
        self.reports = spoken_items(&answer, work.handoff.take());
        answer.truncate(answer.floor_char_boundary(4096));
        if work.request.is_some() {
          self.answered.clone_from(&answer);
        }
        self.confirmed = answer;
        self.end_work();
        self.settle();
      }
      ProviderEvent::Closed(error) => {
        // The person is told. Starting over by itself could fail the same way forever.
        self.end_work();
        self.emit(ProviderEvent::Error(
          error.unwrap_or_else(|| "The Muse backend disconnected.".to_owned()),
        ));
        self.settle();
      }
      ProviderEvent::FunctionCall {
        ref call_id,
        ref name,
        ref arguments,
      } => {
        let call = Call {
          name: name.clone(),
          arguments: arguments.clone(),
        };
        self.client.calls.insert(call_id.clone(), call);
        self.emit(event);
      }
      other => self.emit(other),
    }
  }

  fn end_work(&mut self) {
    self.client.deferred.clear();
    if let Some(told) = self.work.take().and_then(|work| work.told) {
      self.client.unfinished.requests.drain(..told);
      self.client.unfinished.calls.clear();
    }
  }

  fn rejected(&mut self, error: String) {
    self.emit(ProviderEvent::Error(error));
    let outstanding = !self.silent();
    self.asked = None;
    self.reply = None;
    if outstanding {
      // A response to a refused item would answer the wrong turn. Ignore its late events
      // and use the actor's record for the next reply. Never repeat backend work.
      self.reports.clear();
      self.refresh_speaker = true;
      if self.work.is_none() {
        self.done();
      }
    }
  }

  async fn speaker(&mut self, event: &Value) -> Result<(), String> {
    let kind = event.get("type").and_then(Value::as_str).unwrap_or_default();
    if kind.starts_with("response.")
      || kind.starts_with("conversation.item.input_audio_transcription.")
      || kind == "input_audio_buffer.speech_stopped"
    {
      self.last_progress = Instant::now();
    }
    match kind {
      "input_audio_buffer.speech_started" => self.onset(),
      "input_audio_buffer.speech_stopped" => {
        self.heard.speaking = false;
        self.heard.ended = Some(Instant::now());
      }
      "conversation.item.input_audio_transcription.completed" => {
        self.transcribed(event.get("transcript").and_then(Value::as_str).unwrap_or_default());
      }
      "response.created" => self.created().await?,
      "response.done" => self.finished(event),
      _ if matches!(self.reply, None | Some(Reply::Cancelled)) => (),
      "conversation.delegation.created" => {
        if let Some(Reply::Native(words)) = self.reply.take_if(|r| matches!(r, Reply::Native(_))) {
          let id = event
            .get("delegation_id")
            .and_then(Value::as_str)
            .ok_or("Muse omitted the delegation ID.")?;
          self.reply = Some(Reply::Acknowledgement);
          if words.is_empty() {
            self.heard.delegation = Some(id.to_owned());
          } else {
            self.client.queue.push_front(Request::Delegated(words, id.to_owned()));
          }
        }
      }
      "response.output_audio.delta" => self.emit(ProviderEvent::Audio(wire::decode_audio(event)?)),
      "response.output_audio_transcript.delta" => {
        if let Some(delta) = event.get("delta").and_then(Value::as_str) {
          self.spoken.push_str(delta);
          self.emit(ProviderEvent::AssistantDelta(delta.to_owned()));
        }
      }
      "response.output_audio_transcript.done" => {
        if let Some(transcript) = event.get("transcript").and_then(Value::as_str)
          && let Some(rest) = transcript.strip_prefix(&self.spoken)
          && !rest.is_empty()
        {
          self.emit(ProviderEvent::AssistantDelta(rest.to_owned()));
          self.spoken.push_str(rest);
        }
      }
      "safety_violation" => self.emit(ProviderEvent::Error("Meta blocked this turn.".to_owned())),
      _ => (),
    }
    Ok(())
  }

  fn finished(&mut self, event: &Value) {
    let Some(reply) = self.reply.take() else {
      return;
    };
    if matches!(reply, Reply::Cancelled) {
      return;
    }
    let answer = std::mem::take(&mut self.spoken);
    let response = event.get("response").unwrap_or(event);
    if response.pointer("/status_details/reason").and_then(Value::as_str) == Some("turn_detected") {
      // What was said so far may already be a promise.
      if let Reply::Native(request) = reply
        && !request.is_empty()
        && !answer.is_empty()
      {
        self.check_promise(request, answer);
      }
      self.onset();
      return;
    }
    if let Some("failed" | "incomplete" | "cancelled") = response.get("status").and_then(Value::as_str) {
      self.emit(ProviderEvent::Error("Muse did not finish its reply.".to_owned()));
    } else if let Reply::Native(request) = reply {
      self.answered.clone_from(&answer);
      // Unfinished work goes on now anyway, and reads this exchange.
      if !request.is_empty() && self.client.unfinished.requests.is_empty() {
        self.check_promise(request, answer);
        self.emit(ProviderEvent::Working(true));
      }
    }
    if self.work.is_some() && self.reports.is_empty() {
      self.emit(ProviderEvent::TurnDone);
      self.refresh_history();
    } else {
      self.settle();
    }
  }

  /// Nothing is being said or done. The turn ends, or goes on with what newer words had stopped.
  fn settle(&mut self) {
    if !self.silent() || self.work.is_some() || !self.reports.is_empty() || self.heard.listening() {
      return;
    }
    if matches!(self.client.queue.front(), Some(Request::Delegated(..))) {
      self.emit(ProviderEvent::TurnDone);
      self.refresh_history();
      return;
    }
    if !self.judges.is_empty() {
      return;
    }
    let recovery = self.recovery.take();
    match self.client.queue.front() {
      None if !self.client.unfinished.requests.is_empty() => {
        let unfinished = &self.client.unfinished;
        let recovery = recovery.filter(|_| unfinished.requests.len() == 1 && unfinished.calls.is_empty());
        if recovery.is_none() {
          self.done();
        }
        self.client.queue.push_back(Request::Unfinished(recovery));
      }
      _ => self.done(),
    }
  }

  fn judged(&mut self, promise: Promise) {
    if promise.broken {
      if promise.turn == self.turn {
        self.recovery = Some(prompts::unkept_promise(&promise.request, &promise.answer));
      }
      self.client.unfinished.requests.push(promise.request);
    }
    // What the person asked meanwhile ends the turn itself.
    if !self.person_waits() {
      self.settle();
    }
  }

  fn done(&mut self) {
    self.emit(ProviderEvent::Working(false));
    self.emit(ProviderEvent::TurnDone);
    self.refresh_history();
  }

  fn check_promise(&self, request: String, answer: String) {
    let model = Arc::clone(&self.client.reviewer);
    let input = prompts::unkept_promise_case(&request, &answer, &self.confirmed);
    let turn = self.turn;
    self.judges.push(Box::pin(async move {
      let check = model.complete(prompts::UNKEPT_PROMISE_JUDGE, &input);
      let verdict = match timeout(Duration::from_secs(5), check).await {
        Ok(Ok(reply)) => super::responses::promise_verdict(&reply),
        Ok(Err(error)) => {
          // An error body may quote the conversation. Only the numeric status is safe to keep.
          let status = http_status(&error);
          tracing::warn!(provider = "meta", status, "promise check request failed");
          None
        }
        Err(_) => None,
      };
      if verdict.is_none() {
        tracing::warn!(provider = "meta", "promise check gave no verdict");
      }
      Promise {
        turn,
        request,
        answer,
        broken: verdict.unwrap_or(false),
      }
    }));
  }
}

/// The status in a `Meta 429: message` error from the Responses API.
fn http_status(error: &str) -> Option<u16> {
  let (status, _) = error.strip_prefix("Meta ")?.split_once(':')?;
  status.parse().ok()
}
