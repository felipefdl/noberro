//! A deterministic conversation behind the [`Conversation`] seam, for the tests and the `loopback` example: no voice
//! provider, audio opened through the same opener a session gets.
//!
//! On `talk` it opens audio (the device hears `muted`) and listens. Every full second of microphone audio it has
//! received (counted in decoded samples) runs one turn: `thinking`, the tool "Checking agents" starting and
//! finishing, the user's line, `speaking`, a streaming assistant line, and the answer's audio ([`Answer`]: one second
//! of a 440 Hz tone by default); once the device reports all of it played, it listens again. A button starts with the speaking part at once. [`Scripted::goodbye`] ends the conversation as a spoken
//! farewell would, after what is playing has played. A typed turn uses the same answer without opening audio.

use std::f64::consts::TAU;
use std::ops::Add as _;
use std::sync::Arc;
use std::time::Duration;

use noberro_remote::Conversation;
use noberro_session::audio::{AudioConfig, AudioDevice, AudioOpener, Pcm, SAMPLE_RATE};
use noberro_session::{
  BoxFuture, CHAT_LINES, CHAT_TEXT_BYTES, ChatState, Phase, Role, SessionEvent, Surface, ToolState, TranscriptLine,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

/// The default profile used by the loopback listener and the paired test rig.
pub fn agents() -> noberro_session::RouteInfo {
  noberro_session::RouteInfo {
    profile: "coding".into(),
    name: "Coding".into(),
    buttons: vec![noberro_session::ButtonInfo {
      id: "summary".into(),
      name: "Summary".into(),
    }],
    generation: 1,
  }
}

/// Samples in a second.
const SECOND: usize = 24_000;
const _: () = assert!(SAMPLE_RATE == 24_000);

/// What a turn's spoken part sounds like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voice {
  /// A 440 Hz tone at a third of full scale.
  Tone,
  /// A synthetic voice: a gliding pitch with harmonics shaped by moving formants, in syllables with pauses, so the
  /// encoder spends what it spends on speech.
  Speech,
}

/// The spoken part of every turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
  /// How long it lasts.
  pub seconds: u32,
  /// What it sounds like.
  pub voice: Voice,
}

impl Default for Answer {
  fn default() -> Self {
    Self {
      seconds: 1,
      voice: Voice::Tone,
    }
  }
}

enum Command {
  Text(String),
  Reset,
  Talk,
  Button,
  Stop,
  Muted(bool),
  Goodbye,
}

/// The scripted conversation.
pub struct Scripted {
  commands: mpsc::UnboundedSender<(Command, oneshot::Sender<()>)>,
  events: broadcast::Sender<SessionEvent>,
  phase: watch::Receiver<Phase>,
  chat: watch::Receiver<ChatState>,
  /// Surface of the most recent accepted request.
  pub surface: watch::Sender<Option<Surface>>,
}

impl Scripted {
  /// Starts the script's task with the default [`Answer`]; audio opens through `opener`. Needs a tokio runtime.
  pub fn spawn(opener: AudioOpener) -> Arc<Self> {
    Self::spawn_with(opener, Answer::default())
  }

  /// Starts the script's task, each turn speaking `answer`.
  pub fn spawn_with(opener: AudioOpener, answer: Answer) -> Arc<Self> {
    let (commands, receiver) = mpsc::unbounded_channel();
    let (events, _) = broadcast::channel(1_024);
    let (phase_tx, phase) = watch::channel(Phase::Idle);
    let (chat_tx, chat) = watch::channel(ChatState::default());
    let script = Script {
      opener,
      events: events.clone(),
      phase: phase_tx,
      chat: chat_tx,
      audio: None,
      muted: false,
      heard: 0,
      turns: 0,
      speaking: false,
      ending: false,
      line: 0,
      answer,
    };
    tokio::spawn(script.run(receiver));
    Arc::new(Self {
      commands,
      events,
      phase,
      chat,
      surface: watch::Sender::new(None),
    })
  }

  async fn request(&self, command: Command) {
    let (ack, done) = oneshot::channel();
    if self.commands.send((command, ack)).is_ok() {
      let _ = done.await;
    }
  }

  /// Ends the open conversation as a spoken farewell does: once what is playing has played.
  pub async fn goodbye(&self) {
    self.request(Command::Goodbye).await;
  }
}

impl Conversation for Scripted {
  fn chat_state(&self) -> watch::Receiver<ChatState> {
    self.chat.clone()
  }

  fn chat(&self, text: String, surface: Surface) -> BoxFuture<'_, Result<(), String>> {
    Box::pin(async move {
      if text.trim().is_empty() {
        return Err("Enter a message.".to_owned());
      }
      if text.len() > CHAT_TEXT_BYTES {
        return Err(format!("Messages can contain up to {CHAT_TEXT_BYTES} bytes."));
      }
      self.surface.send_replace(Some(surface));
      self.request(Command::Text(text)).await;
      Ok(())
    })
  }

  fn reset_context(&self) -> BoxFuture<'_, ()> {
    Box::pin(self.request(Command::Reset))
  }

  fn talk(&self, surface: Surface) -> BoxFuture<'_, ()> {
    self.surface.send_replace(Some(surface));
    Box::pin(self.request(Command::Talk))
  }

  fn run_button<'a>(&'a self, id: &'a str, surface: Surface) -> BoxFuture<'a, bool> {
    Box::pin(async move {
      if id != "summary" {
        return false;
      }
      self.surface.send_replace(Some(surface));
      self.request(Command::Button).await;
      true
    })
  }

  fn stop(&self) -> BoxFuture<'_, ()> {
    Box::pin(self.request(Command::Stop))
  }

  fn set_muted(&self, muted: bool) -> BoxFuture<'_, ()> {
    Box::pin(self.request(Command::Muted(muted)))
  }

  fn events(&self) -> broadcast::Receiver<SessionEvent> {
    self.events.subscribe()
  }

  fn phase(&self) -> Phase {
    self.phase.borrow().clone()
  }
}

struct Script {
  opener: AudioOpener,
  events: broadcast::Sender<SessionEvent>,
  phase: watch::Sender<Phase>,
  chat: watch::Sender<ChatState>,
  audio: Option<(Arc<dyn AudioDevice>, mpsc::Receiver<Pcm>)>,
  muted: bool,
  /// Microphone samples received in this conversation.
  heard: usize,
  /// Turns run for them.
  turns: usize,
  speaking: bool,
  ending: bool,
  line: u64,
  answer: Answer,
}

impl Script {
  async fn run(mut self, mut commands: mpsc::UnboundedReceiver<(Command, oneshot::Sender<()>)>) {
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    loop {
      tokio::select! {
        command = commands.recv() => {
          let Some((command, ack)) = command else { return };
          self.command(command);
          let _ = ack.send(());
        }
        chunk = next_chunk(&mut self.audio) => {
          if let Some(chunk) = chunk {
            self.heard += chunk.len();
          } else {
            // The device closed itself (the switch moved the audio): open it again, as the session does.
            self.audio = None;
            if self.phase.borrow().is_active() {
              self.open();
            }
          }
        }
        _ = tick.tick() => self.tick(),
      }
    }
  }

  fn command(&mut self, command: Command) {
    match command {
      Command::Text(text) => {
        self.chat.send_modify(|state| state.busy = true);
        self.say(Role::User, &[&text]);
        self.answer_line();
        self.chat.send_modify(|state| state.busy = false);
      }
      Command::Reset => {
        self.chat.send_replace(ChatState::default());
      }
      Command::Talk => {
        if !self.phase.borrow().is_active() {
          self.open();
          self.set_phase(Phase::Listening);
        }
      }
      Command::Button => {
        if !self.phase.borrow().is_active() {
          self.open();
        }
        if !self.speaking {
          self.speak();
        }
      }
      Command::Stop => self.stop(),
      Command::Muted(muted) => {
        self.muted = muted;
        if let Some((device, _)) = &self.audio {
          device.set_muted(muted);
        }
      }
      Command::Goodbye => {
        if self.speaking {
          self.ending = true;
        } else {
          self.stop();
        }
      }
    }
  }

  fn open(&mut self) {
    let config = AudioConfig {
      speech_gate: false,
      ..AudioConfig::default()
    };
    match (self.opener)(config) {
      Ok((device, mic)) => {
        device.set_muted(self.muted);
        self.audio = Some((device, mic));
      }
      Err(error) => self.set_phase(Phase::Error(format!("Audio unavailable: {error}"))),
    }
  }

  fn stop(&mut self) {
    if let Some((device, _)) = self.audio.take() {
      device.flush();
    }
    self.heard = 0;
    self.turns = 0;
    self.speaking = false;
    self.ending = false;
    if self.phase.borrow().is_active() {
      self.set_phase(Phase::Idle);
    }
  }

  fn tick(&mut self) {
    if self.speaking {
      let played = self
        .audio
        .as_ref()
        .and_then(|(device, _)| device.playback())
        .is_none_or(|playback| playback.played >= playback.queued);
      if !played {
        return;
      }
      self.speaking = false;
      if self.ending {
        self.stop();
        return;
      }
      self.set_phase(Phase::Listening);
    }
    if self.phase.borrow().is_active() && self.heard / SECOND > self.turns {
      self.turns += 1;
      self.turn();
    }
  }

  /// The listening part of a turn, then the speaking part.
  fn turn(&mut self) {
    self.set_phase(Phase::Thinking);
    let id = format!("call-{}", self.turns);
    self.emit(SessionEvent::Tool {
      name: "checking_agents".to_owned(),
      state: ToolState::Started {
        id: id.clone(),
        arguments: None,
      },
    });
    self.emit(SessionEvent::Tool {
      name: "checking_agents".to_owned(),
      state: ToolState::Finished {
        id,
        output: "Two agents are working.".to_owned(),
        is_error: false,
      },
    });
    self.say(Role::User, &["What are my agents doing?"]);
    self.speak();
  }

  fn speak(&mut self) {
    self.set_phase(Phase::Speaking);
    self.answer_line();
    if let Some((device, _)) = &self.audio {
      device.play(match self.answer.voice {
        Voice::Tone => tone(self.answer.seconds),
        Voice::Speech => speech(self.answer.seconds),
      });
    }
    self.speaking = true;
  }

  fn answer_line(&mut self) {
    self.say(
      Role::Assistant,
      &["Two agents", "Two agents are working", "Two agents are working."],
    );
  }

  /// A line, streamed in the steps given; the last one is final.
  fn say(&mut self, role: Role, steps: &[&str]) {
    self.line += 1;
    for (index, text) in steps.iter().enumerate() {
      let line = TranscriptLine {
        id: self.line,
        role,
        text: (*text).to_owned(),
        is_final: index + 1 == steps.len(),
      };
      self.chat.send_modify(|state| {
        let lines = &mut state.lines;
        if let Some(last) = lines.last_mut().filter(|last| last.id == line.id) {
          *last = Arc::new(line.clone());
        } else {
          if lines.len() == CHAT_LINES {
            lines.remove(0);
          }
          lines.push(Arc::new(line.clone()));
        }
      });
      self.emit(SessionEvent::Transcript(line));
    }
  }

  fn set_phase(&self, phase: Phase) {
    self.phase.send_replace(phase.clone());
    self.emit(SessionEvent::Phase(phase));
  }

  fn emit(&self, event: SessionEvent) {
    let _ = self.events.send(event);
  }
}

/// The next microphone chunk of the open audio; never ready without audio.
async fn next_chunk(audio: &mut Option<(Arc<dyn AudioDevice>, mpsc::Receiver<Pcm>)>) -> Option<Pcm> {
  match audio {
    Some((_, mic)) => mic.recv().await,
    None => std::future::pending().await,
  }
}

/// `seconds` of a 440 Hz tone at a third of full scale.
#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_precision_loss,
  reason = "samples of a tone well inside the i16 range"
)]
fn tone(seconds: u32) -> Pcm {
  (0..SECOND * seconds as usize)
    .map(|index| {
      let time = index as f64 / f64::from(SAMPLE_RATE);
      (f64::from(i16::MAX) / 3.0 * (TAU * 440.0 * time).sin()).round() as i16
    })
    .collect()
}

/// `seconds` of a synthetic voice: a pitch gliding around 130 Hz, harmonics up to 4 kHz weighted by three formants
/// that move between vowels, four syllables a second with short pauses, and a breath of noise at each onset. Not
/// speech, but it keeps an encoder as busy as speech does.
#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_precision_loss,
  reason = "samples of a signal kept inside the i16 range"
)]
fn speech(seconds: u32) -> Pcm {
  /// Formant frequencies of a few vowels (a, e, i, o, u), in Hz.
  const VOWELS: [[f64; 3]; 5] = [
    [730.0, 1_090.0, 2_440.0],
    [530.0, 1_840.0, 2_480.0],
    [270.0, 2_290.0, 3_010.0],
    [570.0, 840.0, 2_410.0],
    [300.0, 870.0, 2_240.0],
  ];
  let rate = f64::from(SAMPLE_RATE);
  let mut phase = 0.0_f64;
  let mut seed = 0x2545_f491_u32;
  (0..SECOND * seconds as usize)
    .map(|index| {
      let time = index as f64 / rate;
      let pitch = 10.0f64.mul_add(
        (TAU * 3.1 * time).sin(),
        25.0f64.mul_add((TAU * 0.6 * time).sin(), 130.0),
      );
      phase = (phase + TAU * pitch / rate) % TAU;
      let syllable = index / (SECOND / 4);
      let within = (index % (SECOND / 4)) as f64 / (SECOND / 4) as f64;
      // Each syllable sounds for its first 80% and fades in and out; every fifth one is a pause.
      let envelope = if syllable % 5 == 4 || within > 0.8 {
        0.0
      } else {
        (std::f64::consts::PI * within / 0.8).sin()
      };
      let formants = VOWELS.get(syllable % VOWELS.len()).copied().unwrap_or_default();
      let mut voiced = 0.0;
      // Harmonics below 4 kHz: the pitch stays above 95 Hz, so 42 cover them.
      for number in 1..=42_u32 {
        let harmonic = f64::from(number);
        let frequency = harmonic * pitch;
        if frequency >= 4_000.0 {
          break;
        }
        let weight: f64 = formants
          .iter()
          .map(|formant| 1.0 / ((frequency - formant) / 120.0).powi(2).add(1.0))
          .sum();
        voiced += weight * (phase * harmonic).sin() / harmonic.sqrt();
      }
      seed ^= seed << 13;
      seed ^= seed >> 17;
      seed ^= seed << 5;
      let noise = f64::from(seed % 2_000) / 1_000.0 - 1.0;
      let breath = if within < 0.08 { 0.3 * noise } else { 0.0 };
      let sample = envelope * 0.18f64.mul_add(voiced, breath) * f64::from(i16::MAX) / 2.0;
      sample.clamp(-32_000.0, 32_000.0).round() as i16
    })
    .collect()
}
