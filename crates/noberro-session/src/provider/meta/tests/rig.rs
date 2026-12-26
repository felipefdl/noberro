//! A whole Muse conversation without Meta: the voice socket, the backend's HTTP call, the reviewer, and the session
//! actor are scripted here. Whatever leaves the client lands in one log, so a test can assert what came before what.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

use super::super::audio::FRAME;
use super::super::{Command, Incoming};
use super::setup;
use crate::provider::chat::{Api, Chat};
use crate::provider::{ProviderEvent, Record, TextProvider};
use crate::session::Role;
use crate::util::{BoxFuture, Task};

/// Longer than every wait the client itself has on these paths.
const WAIT: Duration = Duration::from_secs(10);
/// Longer than a loopback round trip, for a point where nothing more is due.
const QUIET: Duration = Duration::from_millis(300);

type Backend = Result<Vec<u8>, String>;

/// Something the client did that the outside can see.
#[derive(Debug)]
pub(super) enum Seen {
  Event(ProviderEvent),
  Opened {
    id: usize,
    hello: Value,
    say: mpsc::UnboundedSender<Option<Value>>,
  },
  /// A control message on a speaker's socket. Audio is not one.
  Sent(usize, Value),
  /// Microphone audio with sound in it reached a socket.
  Loud(usize),
  Post {
    body: Value,
    reply: Option<oneshot::Sender<Backend>>,
  },
  /// The reviewer was asked whether an answer promised work.
  Asked {
    reply: Option<oneshot::Sender<String>>,
  },
}

type Log = mpsc::UnboundedSender<Seen>;

/// The record the session actor keeps. It alone knows what a tool returned and how much of an answer was heard.
#[derive(Default)]
struct Memory {
  lines: Vec<(Option<Role>, String)>,
  /// The line of the answer being spoken.
  open: Option<usize>,
  /// What to keep of the open answer once the person cuts it short.
  heard: Option<String>,
}

impl Memory {
  fn record(&self) -> Record {
    let line = |(role, text): &(Option<Role>, String)| match role {
      Some(Role::User) => format!("User: {text}"),
      Some(Role::Assistant) => format!("Assistant: {text}"),
      None => format!("Tool: {text}"),
    };
    Record {
      text: self.lines.iter().map(line).collect::<Vec<_>>().join("\n"),
      said: self
        .lines
        .iter()
        .filter_map(|(role, text)| Some(((*role)?, text.clone())))
        .collect(),
    }
  }

  fn person(&mut self, words: String) {
    self.cut();
    self.lines.push((Some(Role::User), words));
  }

  fn cut(&mut self) {
    if let Some(open) = self.open.take()
      && let Some(heard) = self.heard.take()
    {
      self.lines[open].1 = heard;
    }
  }

  fn take_in(&mut self, event: &ProviderEvent) {
    match event {
      ProviderEvent::UserSpeechStarted => self.cut(),
      ProviderEvent::UserTranscript(words) => self.person(words.clone()),
      ProviderEvent::AssistantDelta(delta) => {
        if let Some(open) = self.open {
          self.lines[open].1.push_str(delta);
        } else {
          self.open = Some(self.lines.len());
          self.lines.push((Some(Role::Assistant), delta.clone()));
        }
      }
      ProviderEvent::TurnDone | ProviderEvent::Closed(_) => self.open = None,
      _ => (),
    }
  }
}

struct Reviewer(Log);

impl TextProvider for Reviewer {
  fn complete<'a>(&'a self, _: &'a str, _: &'a str) -> BoxFuture<'a, Result<String, String>> {
    let (reply, verdict) = oneshot::channel();
    let _ = self.0.send(Seen::Asked { reply: Some(reply) });
    Box::pin(async move { verdict.await.map_err(|_| "no verdict".to_owned()) })
  }
}

/// Meta's side of the voice socket.
struct Server {
  url: String,
  refuse_next: Arc<AtomicBool>,
  _task: Task,
}

impl Server {
  async fn start(log: Log) -> Self {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let refuse_next = Arc::new(AtomicBool::new(false));
    let refused = Arc::clone(&refuse_next);
    let task = Task::spawn(async move {
      let ids = AtomicUsize::new(0);
      let mut peers = JoinSet::new();
      loop {
        let (stream, _) = listener.accept().await.unwrap();
        if !refused.swap(false, Ordering::Relaxed) {
          peers.spawn(peer(ids.fetch_add(1, Ordering::Relaxed), stream, log.clone()));
        }
      }
    });
    Self {
      url,
      refuse_next,
      _task: task,
    }
  }
}

/// One accepted connection. `None` from the test drops it without a goodbye.
async fn peer(id: usize, stream: TcpStream, log: Log) {
  let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
  let hello = socket.next().await.unwrap().unwrap();
  let hello = serde_json::from_str(hello.to_text().unwrap()).unwrap();
  let (say, mut script) = mpsc::unbounded_channel();
  // In the log before the client can know the connection is up, so also before anything it does with it.
  let _ = log.send(Seen::Opened { id, hello, say });
  let greeting = envelope(&json!({"type": "session.created", "session": {}}));
  socket.send(greeting).await.unwrap();
  loop {
    let answers = tokio::select! {
      frame = socket.next() => match frame {
        Some(Ok(frame)) => receive(id, &frame, &log),
        _ => return,
      },
      line = script.recv() => match line.flatten() {
        Some(line) => vec![envelope(&line)],
        None => return,
      },
    };
    for answer in answers {
      // The client may have moved on to another connection.
      let _ = socket.send(answer).await;
    }
  }
}

fn envelope(message: &Value) -> Message {
  Message::text(json!({"type": message["type"], "message": message}).to_string())
}

/// Logs one frame, and returns what Meta answers it with unasked.
fn receive(id: usize, frame: &Message, log: &Log) -> Vec<Message> {
  let Message::Text(text) = frame else {
    return Vec::new();
  };
  let mut event: Value = serde_json::from_str(text).unwrap();
  let message = event["message"].take();
  if message["type"] == "input_audio_buffer.append" {
    // Base64 of silence is all `A`.
    if message["audio"].as_str().unwrap().bytes().any(|byte| byte != b'A') {
      let _ = log.send(Seen::Loud(id));
    }
    return Vec::new();
  }
  let answers = match message["type"].as_str().unwrap() {
    "response.create" => vec![envelope(&created())],
    // Words already on their way when the cancellation arrives still reach the client.
    "response.cancel" => vec![envelope(&delta(LATE)), envelope(&done("cancelled"))],
    _ => Vec::new(),
  };
  let _ = log.send(Seen::Sent(id, message));
  answers
}

/// What a speaker still says after its response was cancelled.
pub(super) const LATE: &str = " words after the cancellation";

pub(super) fn created() -> Value {
  json!({"type": "response.created", "response": {"status": "incomplete"}})
}

/// How Muse ends a reply somebody spoke over.
pub(super) fn cut() -> Value {
  json!({"type": "response.done", "response": {
    "status": "cancelled",
    "status_details": {"type": "cancelled", "reason": "turn_detected"},
  }})
}

pub(super) fn delta(words: &str) -> Value {
  json!({"type": "response.output_audio_transcript.delta", "delta": words})
}

pub(super) fn done(status: &str) -> Value {
  json!({"type": "response.done", "response": {"status": status}})
}

pub(super) fn message(text: &str) -> Value {
  json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]})
}

pub(super) fn call(id: &str) -> Value {
  json!({"type": "function_call", "call_id": id, "name": "read_agent", "arguments": "{}"})
}

/// The message a backend request asks to act on.
pub(super) fn request(body: &Value) -> &str {
  let input = body["input"].as_array().unwrap();
  let current = input.iter().rfind(|item| item["role"] == "user").unwrap();
  current["content"][0]["text"].as_str().unwrap()
}

/// The past exchanges a backend request carries.
pub(super) fn exchanges(body: &Value) -> Vec<(&str, &str)> {
  let input = body["input"].as_array().unwrap();
  input
    .iter()
    .filter_map(|item| Some((item["role"].as_str()?, item["content"].as_str()?)))
    .filter(|(_, text)| !text.starts_with("[App data"))
    .collect()
}

#[derive(Debug)]
struct Entry {
  seen: Seen,
  /// A wait already returned it.
  claimed: bool,
}

pub(super) struct Rig {
  commands: mpsc::UnboundedSender<Command>,
  log: Log,
  incoming: mpsc::UnboundedReceiver<Seen>,
  entries: Vec<Entry>,
  memory: Arc<Mutex<Memory>>,
  voice: Server,
  tasks: Vec<Task>,
}

impl Rig {
  /// A client that runs and has no connection yet.
  async fn start() -> Self {
    let (log, incoming) = mpsc::unbounded_channel();
    let voice = Server::start(log.clone()).await;
    let mut client = super::client();
    client.voice_url.clone_from(&voice.url);
    client.reviewer = Arc::new(Reviewer(log.clone()));
    let posts = log.clone();
    client.backend = Chat::with_post(Api::Meta, setup(), move |body| {
      let (reply, answer) = oneshot::channel();
      let _ = posts.send(Seen::Post {
        body: serde_json::from_slice(&body).unwrap(),
        reply: Some(reply),
      });
      Box::pin(async move { answer.await.unwrap_or_else(|_| Err("no answer".to_owned())) })
    });
    let (commands, receiver) = mpsc::unbounded_channel();
    Self {
      commands,
      log,
      incoming,
      entries: Vec::new(),
      memory: Arc::default(),
      voice,
      tasks: vec![Task::spawn(client.run(receiver))],
    }
  }

  /// A client with its first connection up.
  pub(super) async fn open() -> Self {
    let mut rig = Self::start().await;
    rig.connect().await;
    rig
  }

  /// Connects as the session does: the running history first, then the connection. Returns once it is ready.
  pub(super) async fn connect(&mut self) {
    self.command(Command::History(self.memory.lock().unwrap().record()));
    let (events, received) = mpsc::unbounded_channel();
    self.command(Command::Connect(events));
    self.tasks.push(Task::spawn(actor(
      received,
      Arc::clone(&self.memory),
      self.commands.clone(),
      self.log.clone(),
    )));
    self.event(ProviderEvent::Ready).await;
  }

  pub(super) fn command(&self, command: Command) {
    self.commands.send(command).ok().unwrap();
  }

  /// The person types.
  pub(super) fn typed(&self, words: &str) {
    self.memory.lock().unwrap().person(words.to_owned());
    self.command(Command::Text(words.to_owned()));
  }

  /// The session ran a tool.
  pub(super) fn output(&self, id: &str, result: &str) {
    self.memory.lock().unwrap().lines.push((None, result.to_owned()));
    self.command(Command::Output(id.to_owned(), result.to_owned()));
  }

  /// If the person cuts the answer being spoken short, the session's record keeps `heard` of it.
  pub(super) fn will_have_heard(&self, heard: &str) {
    self.memory.lock().unwrap().heard = Some(heard.to_owned());
  }

  /// Drops the next connection before its handshake.
  pub(super) fn refuse(&self) {
    self.voice.refuse_next.store(true, Ordering::Relaxed);
  }

  /// The first entry after `since` that `matches` and that no wait returned before.
  async fn until(&mut self, what: &str, since: usize, matches: impl Fn(&Seen) -> bool + Send + Sync) -> usize {
    let mut next = since;
    let found = timeout(WAIT, async {
      loop {
        while let Some(entry) = self.entries.get_mut(next) {
          if !entry.claimed && matches(&entry.seen) {
            entry.claimed = true;
            return next;
          }
          next += 1;
        }
        let seen = self.incoming.recv().await.unwrap();
        self.entries.push(Entry { seen, claimed: false });
      }
    })
    .await;
    found.unwrap_or_else(|_| panic!("no {what}; saw {:#?}", self.entries))
  }

  /// Waits until nothing more happens by itself.
  pub(super) async fn quiet(&mut self) {
    while let Ok(Some(seen)) = timeout(QUIET, self.incoming.recv()).await {
      self.entries.push(Entry { seen, claimed: false });
    }
  }

  /// How many things seen so far match.
  pub(super) fn count(&mut self, matches: impl Fn(&Seen) -> bool) -> usize {
    while let Ok(seen) = self.incoming.try_recv() {
      self.entries.push(Entry { seen, claimed: false });
    }
    self.entries.iter().filter(|entry| matches(&entry.seen)).count()
  }

  pub(super) fn posts(&mut self) -> usize {
    self.count(|seen| matches!(seen, Seen::Post { .. }))
  }

  pub(super) fn calls(&mut self) -> usize {
    self.count(|seen| matches!(seen, Seen::Event(ProviderEvent::FunctionCall { .. })))
  }

  pub(super) async fn event(&mut self, event: ProviderEvent) -> usize {
    let what = format!("{event:?}");
    self
      .until(&what, 0, |seen| matches!(seen, Seen::Event(e) if *e == event))
      .await
  }

  pub(super) async fn turn_done(&mut self, since: usize) -> usize {
    self
      .until("end of the turn", since, |seen| {
        matches!(seen, Seen::Event(ProviderEvent::TurnDone))
      })
      .await
  }

  /// The connection ended with an error.
  pub(super) async fn lost(&mut self) {
    self
      .until("lost connection", 0, |seen| {
        matches!(seen, Seen::Event(ProviderEvent::Closed(Some(_))))
      })
      .await;
  }

  /// The next error that names `field` and leaves the connection up.
  pub(super) async fn error(&mut self, field: &str) -> String {
    let error = self
      .until(
        "error",
        0,
        |seen| matches!(seen, Seen::Event(ProviderEvent::Error(text)) if text.contains(field)),
      )
      .await;
    let Seen::Event(ProviderEvent::Error(text)) = &self.entries[error].seen else {
      panic!("entry {error} is not a provider error");
    };
    text.clone()
  }

  pub(super) async fn called(&mut self, id: &str) {
    self
      .until(
        "function call",
        0,
        |seen| matches!(seen, Seen::Event(ProviderEvent::FunctionCall { call_id, .. }) if call_id == id),
      )
      .await;
  }

  /// The next speaker opened with `capability` among those of its backend.
  pub(super) async fn offered(&mut self, capability: &str) -> usize {
    self
      .until("speaker with the capability", 0, |seen| {
        matches!(seen, Seen::Opened { hello, .. }
          if hello["session"]["delegation_instructions"].as_str().unwrap().contains(capability))
      })
      .await
  }

  /// The next backend request about `words`, which must not also appear among the exchanges that are over: the
  /// backend is told those were handled.
  pub(super) async fn post(&mut self, words: &str) -> usize {
    let post = self
      .until(
        "backend request",
        0,
        |seen| matches!(seen, Seen::Post { body, .. } if request(body).contains(words)),
      )
      .await;
    let body = self.body(post);
    assert!(!exchanges(body).contains(&("user", request(body))), "{body:#}");
    post
  }

  pub(super) fn body(&self, post: usize) -> &Value {
    let Seen::Post { body, .. } = &self.entries[post].seen else {
      panic!("entry {post} is not a backend request");
    };
    body
  }

  fn reply(&mut self, post: usize) -> &mut Option<oneshot::Sender<Backend>> {
    let Seen::Post { reply, .. } = &mut self.entries[post].seen else {
      panic!("entry {post} is not a backend request");
    };
    reply
  }

  pub(super) fn answer(&mut self, post: usize, output: &Value) {
    let body = json!({"status": "completed", "output": output});
    let reply = self.reply(post).take().unwrap();
    reply.send(Ok(serde_json::to_vec(&body).unwrap())).unwrap();
  }

  /// Whether the client gave up on a backend request before its answer.
  pub(super) fn abandoned(&mut self, post: usize) -> bool {
    self.reply(post).as_ref().unwrap().is_closed()
  }

  /// The speaker connection in use at `entry`, as its place in the log.
  pub(super) fn opened_before(&self, entry: usize) -> usize {
    self.entries[..entry]
      .iter()
      .rposition(|entry| matches!(entry.seen, Seen::Opened { .. }))
      .unwrap()
  }

  /// The session a connection was opened with.
  pub(super) fn session(&self, opened: usize) -> &Value {
    let Seen::Opened { hello, .. } = &self.entries[opened].seen else {
      panic!("entry {opened} is not a connection");
    };
    &hello["session"]
  }

  /// The connection an entry is about.
  pub(super) fn connection(&self, entry: usize) -> usize {
    match self.entries[entry].seen {
      Seen::Opened { id, .. } | Seen::Sent(id, _) | Seen::Loud(id) => id,
      _ => panic!("entry {entry} is not about a connection"),
    }
  }

  fn line(&self, connection: usize) -> &mpsc::UnboundedSender<Option<Value>> {
    self
      .entries
      .iter()
      .find_map(|entry| match &entry.seen {
        Seen::Opened { id, say, .. } if *id == connection => Some(say),
        _ => None,
      })
      .unwrap()
  }

  /// The server says something on a connection, unless the client left it.
  pub(super) fn say(&self, connection: usize, event: Value) {
    let _ = self.line(connection).send(Some(event));
  }

  pub(super) fn hang_up(&self, connection: usize) {
    let _ = self.line(connection).send(None);
  }

  /// Someone speaks, over any reply in progress. Returns the connection that heard it.
  async fn starts(&mut self) -> usize {
    self.command(Command::Audio(vec![1; FRAME]));
    let heard = self
      .until("microphone audio", 0, |seen| matches!(seen, Seen::Loud(_)))
      .await;
    let speaker = self.connection(heard);
    self.say(speaker, json!({"type": "input_audio_buffer.speech_started"}));
    self.event(ProviderEvent::SpeechOnset).await;
    speaker
  }

  /// The person speaks, and Muse begins its reply. Returns the connection with that reply.
  pub(super) async fn speaks(&mut self, words: &str) -> usize {
    let speaker = self.starts().await;
    self.say(speaker, json!({"type": "input_audio_buffer.speech_stopped"}));
    self.say(speaker, created());
    self.say(
      speaker,
      json!({"type": "conversation.item.input_audio_transcription.completed", "transcript": words}),
    );
    self.event(ProviderEvent::UserTranscript(words.to_owned())).await;
    speaker
  }

  pub(super) fn verdict(&mut self, asked: usize, verdict: &Value) {
    let Seen::Asked { reply } = &mut self.entries[asked].seen else {
      panic!("entry {asked} is not a review");
    };
    reply.take().unwrap().send(verdict.to_string()).unwrap();
  }

  /// The next check of whether the speaker promised work it did not hand over.
  pub(super) async fn checking(&mut self) -> usize {
    self
      .until("promise check", 0, |seen| matches!(seen, Seen::Asked { .. }))
      .await
  }

  /// Answers that check.
  pub(super) async fn promise(&mut self, needed: bool) -> usize {
    let asked = self.checking().await;
    self.verdict(asked, &json!({"needed": needed}));
    asked
  }

  /// The speaker is given `words` to read out and told to start. Returns the place of the report in the log.
  pub(super) async fn reading(&mut self, words: &str) -> usize {
    let report = self
      .until("report", 0, |seen| {
        matches!(seen, Seen::Sent(_, message) if message["type"] == "conversation.item.create"
          && message.to_string().contains(words))
      })
      .await;
    let start = self
      .until(
        "start of the report",
        report,
        |seen| matches!(seen, Seen::Sent(_, message) if message["type"] == "response.create"),
      )
      .await;
    assert_eq!(self.connection(report), self.connection(start));
    report
  }

  /// The item a report was handed over in.
  pub(super) fn item(&self, report: usize) -> &Value {
    let Seen::Sent(_, message) = &self.entries[report].seen else {
      panic!("entry {report} is not a message to the speaker");
    };
    &message["item"]
  }
}

/// The session's side of a connection: it keeps the record and hands it over whenever the client asks.
async fn actor(mut events: Incoming, memory: Arc<Mutex<Memory>>, commands: mpsc::UnboundedSender<Command>, log: Log) {
  while let Some(event) = events.recv().await {
    memory.lock().unwrap().take_in(&event);
    if event == ProviderEvent::RefreshHistory {
      let record = memory.lock().unwrap().record();
      let _ = commands.send(Command::History(record));
    }
    let _ = log.send(Seen::Event(event));
  }
}
