//! A computer-only writing session. Discussion runs on a private voice actor. A recording has no voice connection.
//! Both serialize the person's edits and the model's replacements on one queue.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::audio::{AudioOpener, Levels, Pcm, SAMPLE_RATE};
use crate::config::ProviderSettings;
use crate::draft::{Draft, DraftTools, Replacement};
use crate::provider::ProviderFactory;
use crate::secrets::keys;
use crate::tools::CallResult;
use crate::{
  Author, Config, Phase, Preset, ProfileConfig, Secrets, Session, SessionEvent, Surface, WriterConfig, WriterId,
  WriterMode,
};

/// Plain text copied before a writer opened. Clones share the same bounded snapshot.
#[derive(Clone, Default)]
pub struct WriterClipboard {
  text: Arc<str>,
  shortened: bool,
}

impl std::fmt::Debug for WriterClipboard {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("WriterClipboard")
      .field("shortened", &self.shortened)
      .finish_non_exhaustive()
  }
}

impl WriterClipboard {
  /// Bound the added prompt to 16 KiB, roughly a few thousand English words, without splitting UTF-8.
  pub fn capture(text: &str) -> Self {
    const LIMIT: usize = 16 * 1024;
    if text.trim().is_empty() {
      return Self::default();
    }
    let (prefix, rest) = text.split_at(text.floor_char_boundary(LIMIT));
    Self {
      text: Arc::from(prefix),
      shortened: !rest.is_empty(),
    }
  }

  /// The retained text, empty when no plain text was available.
  pub fn text(&self) -> &str {
    &self.text
  }

  /// Whether part of the copied text exceeded the prompt limit.
  pub const fn shortened(&self) -> bool {
    self.shortened
  }
}

/// Everything needed to open a writer on this computer.
pub struct WriterStart {
  /// Snapshot captured once by the host, absent when the option is off.
  pub clipboard: Option<WriterClipboard>,
  /// Current settings, including the microphone and provider defaults.
  pub config: Config,
  /// The writer the person chose.
  pub writer: WriterConfig,
  /// Initial mode, independent of the saved definition.
  pub mode: WriterMode,
  /// Provider keys.
  pub secrets: Arc<dyn Secrets>,
  /// Local audio only, never the paired-device switch.
  pub audio: AudioOpener,
  /// Opens voice, transcription and writing models.
  pub providers: Arc<dyn ProviderFactory>,
}

/// The writer's current activity.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WriterPhase {
  /// Opening audio or connecting to voice.
  #[default]
  Connecting,
  /// Waiting for speech in a discussion.
  Listening,
  /// The voice model or its backend is working.
  Thinking,
  /// The voice model is speaking.
  Speaking,
  /// Collecting a single recording.
  Recording,
  /// Converting the recording to text.
  Transcribing,
  /// Writing from the transcript.
  Writing,
  /// The finished one-shot draft is ready to copy.
  Written,
  /// Close the writer, copying only if requested.
  Done,
  /// The writer stopped with an error.
  Error(String),
}

/// The editor's versioned text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WriterDraft {
  /// Version of the text shown in the editor.
  pub revision: u64,
  /// Full draft, including manual edits.
  pub text: String,
  /// Who last changed the text.
  pub author: Author,
}

/// Commands addressed to one writer run. Start opens a new run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriterCommand {
  /// Open a new run for this writer.
  Start {
    /// Stable id of the open writer.
    writer: WriterId,
    /// Current interaction mode.
    mode: WriterMode,
  },
  /// Continue with the same draft in another mode.
  Switch(WriterMode),
  /// Discard the displayed take and begin again in the current mode.
  StartOver(u64),
  /// Drop the clipboard snapshot and start the displayed take over.
  RemoveClipboard(u64),
  /// Replace text only if the editor is current.
  Edit {
    /// Version of the text shown in the editor.
    revision: u64,
    /// Full draft, including manual edits.
    text: String,
  },
  /// Complete the current mode and request a copy.
  Finish,
  /// Stop without copying.
  Cancel,
  /// Retry with retained audio or transcript.
  Retry,
  /// Undo the last model write or reverse that undo.
  Undo,
  /// Set the microphone mute state.
  Mute(bool),
}

/// The complete view of a writer, including the unabridged draft.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[expect(
  clippy::struct_excessive_bools,
  reason = "Live editor actions, capture and copy intent can vary independently"
)]
pub struct WriterState {
  /// Stable id of the open writer.
  pub writer: WriterId,
  /// Current interaction mode.
  pub mode: WriterMode,
  /// Advances on every mode change and restart.
  pub generation: u64,
  /// Identifies the take across mode changes. Restart requests target this number.
  pub take: u64,
  /// Current activity or failure.
  pub phase: WriterPhase,
  /// Shared text across both modes.
  pub draft: WriterDraft,
  /// Whether the microphone is muted.
  pub muted: bool,
  /// Copy this revision when finishing, never during a mode change.
  pub copy: bool,
  /// Status detail separate from the spoken caption.
  pub note: String,
  /// Whether there is an agent write to undo.
  pub can_undo: bool,
  /// Whether the last undo can be reversed.
  pub can_redo: bool,
  /// Whether the failed recording or writing step can be tried again.
  pub can_retry: bool,
  /// Latest spoken line, or the transcript of a recording.
  pub caption: String,
}

pub struct WriterRole {
  pub(crate) instruction: String,
  pub(crate) initial: String,
  pub(crate) clipboard: Option<WriterClipboard>,
  pub(crate) effort: Option<String>,
}

pub enum Command {
  Edit { revision: u64, text: String },
  Switch(WriterMode),
  StartOver(u64, Result<(), String>),
  RemoveClipboard(u64, Result<(), String>),
  Mute(bool),
  Undo,
  Tool(u64, Option<Replacement>, oneshot::Sender<CallResult>),
  Finish,
  Retry,
  End,
}

/// A handle to a side conversation. Dropping the last handle stops it.
#[derive(Clone)]
pub struct WriterSession {
  commands: mpsc::UnboundedSender<Command>,
  state: watch::Receiver<WriterState>,
  levels: watch::Receiver<Levels>,
}

impl WriterSession {
  /// Opens audio and the provider on the current Tokio runtime. Failures arrive in [`WriterState::phase`].
  pub fn start(mut start: WriterStart) -> Self {
    let (commands, receiver) = mpsc::unbounded_channel();
    let (state_tx, state) = watch::channel(WriterState {
      writer: start.writer.id.clone(),
      mode: start.mode,
      ..WriterState::default()
    });
    let (levels_tx, levels) = watch::channel(Levels::default());
    let run = Run {
      commands: receiver,
      sender: commands.downgrade(),
      state: state_tx,
      levels: levels_tx,
      draft: Draft::default(),
      clipboard: start.clipboard.take().filter(|snapshot| !snapshot.text().is_empty()),
    };
    tokio::spawn(crate::logging::session_task(true, run.drive(start)));
    Self {
      commands,
      state,
      levels,
    }
  }

  /// Current state and subsequent changes.
  pub fn state(&self) -> watch::Receiver<WriterState> {
    self.state.clone()
  }

  /// Microphone and speaker levels for the wave.
  pub fn levels(&self) -> watch::Receiver<Levels> {
    self.levels.clone()
  }

  /// Replace the draft with the person's text.
  pub fn edit(&self, revision: u64, text: String) {
    let _ = self.commands.send(Command::Edit { revision, text });
  }

  /// Continue this draft in another mode.
  pub fn switch(&self, mode: WriterMode) {
    let _ = self.commands.send(Command::Switch(mode));
  }

  /// Discard this take without copying. The host checks microphone ownership on its voice queue.
  pub fn start_over(&self, take: u64, ready: Result<(), String>) {
    let _ = self.commands.send(Command::StartOver(take, ready));
  }

  /// Forget the snapshot for the rest of the run and discard the current take.
  pub fn remove_clipboard(&self, take: u64, ready: Result<(), String>) {
    let _ = self.commands.send(Command::RemoveClipboard(take, ready));
  }

  /// Mute or unmute local capture.
  pub fn set_muted(&self, muted: bool) {
    let _ = self.commands.send(Command::Mute(muted));
  }

  /// Cancel without requesting a copy.
  pub fn cancel(&self) {
    let _ = self.commands.send(Command::End);
  }

  /// Undo the latest agent write or reverse that undo.
  pub fn undo(&self) {
    let _ = self.commands.send(Command::Undo);
  }

  /// Finish the current mode and request a copy of the final draft.
  pub fn finish(&self) {
    let _ = self.commands.send(Command::Finish);
  }

  /// Retry the failed step using the recording or transcript already in memory.
  pub fn retry(&self) {
    let _ = self.commands.send(Command::Retry);
  }

  /// Cancel any work, close audio and return the final draft. Safe to call more than once.
  pub async fn end(&self) -> String {
    let _ = self.commands.send(Command::End);
    self.commands.closed().await;
    self.state.borrow().draft.text.clone()
  }
}

/// Each step owns its retry input. An in-flight operation is polled once, even across a switch.
enum Step {
  Start(Result<(), String>),
  Record,
  Transcribe(Pcm),
  Write(String),
  Discuss(Option<String>),
  Written,
  Closed,
}

struct Run {
  commands: mpsc::UnboundedReceiver<Command>,
  sender: mpsc::WeakUnboundedSender<Command>,
  state: watch::Sender<WriterState>,
  levels: watch::Sender<Levels>,
  draft: Draft,
  clipboard: Option<WriterClipboard>,
}

impl Run {
  async fn drive(mut self, start: WriterStart) {
    let mut step = Step::Start(Ok(()));
    loop {
      step = match step {
        Step::Start(ready) => self.begin(&start, ready).await,
        Step::Record => self.record(&start).await,
        Step::Transcribe(audio) => self.transcribe(&start, audio).await,
        Step::Write(transcript) => self.write(&start, transcript).await,
        Step::Discuss(first) => self.discuss(&start, first).await,
        Step::Written => self.wait_for_action(None).await,
        Step::Closed => return,
      };
    }
  }

  async fn begin(&mut self, start: &WriterStart, ready: Result<(), String>) -> Step {
    let ready = ready.and_then(|()| {
      if start.writer.instruction.trim().is_empty() {
        Err("Give the writer an instruction.".to_owned())
      } else {
        Ok(())
      }
    });
    if let Err(error) = ready {
      self.fail(error, false);
      loop {
        match self.command().await {
          Command::StartOver(_, ready) => return self.restart(ready),
          Command::End => return Step::Closed,
          Command::Finish => return self.done(),
          _ => {}
        }
      }
    }
    let mode = self.state.borrow().mode;
    match mode {
      WriterMode::OneShot => Step::Record,
      WriterMode::Discuss => Step::Discuss(None),
    }
  }

  fn restart(&mut self, ready: Result<(), String>) -> Step {
    if !self.state.borrow().draft.text.is_empty() {
      self.draft.agent_write(String::new());
    }
    self.state.send_modify(|state| {
      self.draft.publish(state);
      state.take += 1;
      state.generation += 1;
      state.phase = WriterPhase::Connecting;
      state.copy = false;
      state.can_retry = false;
      state.caption.clear();
      state.note.clear();
    });
    Step::Start(ready)
  }

  fn phase(&self, phase: WriterPhase) {
    self.state.send_modify(|state| {
      state.phase = phase;
      state.can_retry = false;
      state.copy = false;
      state.note.clear();
    });
  }

  fn fail(&self, error: String, retry: bool) {
    self.state.send_modify(|state| {
      state.phase = WriterPhase::Error(error);
      state.can_retry = retry;
      state.copy = false;
    });
  }

  fn switch(&self, mode: WriterMode) {
    self.state.send_modify(|state| {
      state.mode = mode;
      state.generation += 1;
      state.copy = false;
      state.can_retry = false;
      state.phase = WriterPhase::Connecting;
      state.caption.clear();
      state.note.clear();
    });
  }

  fn no_speech(&self) -> Step {
    if self.state.borrow().mode == WriterMode::Discuss {
      Step::Discuss(None)
    } else if self.state.borrow().draft.text.is_empty() {
      self.phase(WriterPhase::Done);
      Step::Closed
    } else {
      self.phase(WriterPhase::Written);
      Step::Written
    }
  }

  fn done(&self) -> Step {
    self.state.send_modify(|state| {
      state.phase = WriterPhase::Done;
      state.copy = !state.draft.text.is_empty();
    });
    Step::Closed
  }

  /// Consume edits at every stage, including while a model is working. Only a live voice generation can use tools.
  async fn command(&mut self) -> Command {
    loop {
      match self.commands.recv().await {
        None => return Command::End,
        Some(Command::Switch(mode)) if self.state.borrow().mode == mode => continue,
        Some(Command::StartOver(take, _)) if take != self.state.borrow().take => continue,
        Some(Command::RemoveClipboard(take, ready)) => {
          if take == self.state.borrow().take && self.clipboard.take().is_some() {
            return Command::StartOver(take, ready);
          }
          continue;
        }
        Some(Command::Tool(generation, change, reply)) => {
          let current = self.state.borrow().generation == generation && self.state.borrow().mode == WriterMode::Discuss;
          let result = if current {
            self.draft.call(change)
          } else {
            CallResult::error("The discussion ended.")
          };
          let _ = reply.send(result);
        }
        Some(Command::Edit { revision, text }) => {
          if revision != self.state.borrow().draft.revision {
            self
              .state
              .send_modify(|state| "The draft changed. Review it before editing again.".clone_into(&mut state.note));
            continue;
          }
          self.draft.edit(text);
        }
        Some(Command::Undo) => self.draft.undo(),
        Some(Command::Mute(muted)) => {
          self.state.send_modify(|state| state.muted = muted);
          return Command::Mute(muted);
        }
        Some(other) => return other,
      }
      self.state.send_if_modified(|state| {
        if !self.draft.publish(state) {
          return false;
        }
        state.copy = false;
        state.note.clear();
        true
      });
    }
  }

  async fn wait_for_action(&mut self, retry: Option<Step>) -> Step {
    loop {
      match self.command().await {
        Command::Retry => {
          if let Some(step) = retry {
            return step;
          }
        }
        Command::Switch(mode) => {
          self.switch(mode);
          return match (mode, retry) {
            (WriterMode::Discuss, Some(Step::Transcribe(audio))) => Step::Transcribe(audio),
            (WriterMode::Discuss, _) => Step::Discuss(None),
            (WriterMode::OneShot, _) => Step::Record,
          };
        }
        Command::Finish => return self.done(),
        Command::StartOver(_, ready) => return self.restart(ready),
        Command::End => return Step::Closed,
        _ => {}
      }
    }
  }

  async fn record(&mut self, start: &WriterStart) -> Step {
    if let Err(error) = key(start) {
      self.fail(error, false);
      return self.wait_for_action(None).await;
    }
    let capture = self.capture(start).await;
    self.levels.send_replace(Levels::default());
    match capture {
      Err(error) => {
        self.fail(error, true);
        self.wait_for_action(Some(Step::Record)).await
      }
      Ok(step) => step,
    }
  }

  async fn capture(&mut self, start: &WriterStart) -> Result<Step, String> {
    const LIMIT: Duration = Duration::from_mins(10);
    let (device, mut mic) = (start.audio)(start.config.audio.io.clone())?;
    let mut muted = self.state.borrow().muted;
    device.set_muted(muted);
    self.phase(WriterPhase::Recording);
    let deadline = tokio::time::sleep(LIMIT);
    tokio::pin!(deadline);
    let limit = usize::try_from(LIMIT.as_secs() * u64::from(SAMPLE_RATE)).unwrap_or(usize::MAX);
    let mut recording = Pcm::new();
    while recording.len() < limit {
      tokio::select! {
        biased;
        command = self.command() => match command {
          Command::Switch(mode) => { self.switch(mode); break; }
          Command::Finish => break,
          Command::StartOver(_, ready) => return Ok(self.restart(ready)),
          Command::End => return Ok(Step::Closed),
          Command::Mute(value) => {
            muted = value;
            device.set_muted(value);
          }
          _ => {}
        },
        () = &mut deadline => break,
        chunk = mic.recv() => {
          let chunk = chunk.ok_or_else(|| "The microphone closed while recording.".to_owned())?;
          if !muted { recording.extend(chunk.into_iter().take(limit - recording.len())); }
          self.levels.send_replace(device.levels());
        }
      }
    }
    mic.close();
    if !muted {
      while let Ok(chunk) = mic.try_recv() {
        recording.extend(chunk.into_iter().take(limit - recording.len()));
      }
    }
    if recording.iter().all(|sample| *sample == 0) {
      Ok(self.no_speech())
    } else {
      Ok(Step::Transcribe(recording))
    }
  }

  /// A switch into discussion adopts this exact job. Switching back invalidates it rather than starting a second copy.
  async fn work(&mut self, job: impl Future<Output = Result<String, String>>) -> Result<Result<String, String>, Step> {
    tokio::pin!(job);
    loop {
      tokio::select! {
        biased;
        command = self.command() => match command {
          Command::End => return Err(Step::Closed),
          Command::StartOver(_, ready) => return Err(self.restart(ready)),
          Command::Switch(WriterMode::OneShot) => {
            self.switch(WriterMode::OneShot);
            return Err(Step::Record);
          }
          Command::Switch(WriterMode::Discuss) => {
            self.state.send_modify(|state| {
              state.mode = WriterMode::Discuss;
              state.generation += 1;
              state.copy = false;
            });
          }
          Command::Finish if self.state.borrow().mode == WriterMode::Discuss => return Err(self.done()),
          _ => {}
        },
        result = &mut job => return Ok(result),
      }
    }
  }

  async fn transcribe(&mut self, start: &WriterStart, audio: Pcm) -> Step {
    self.phase(WriterPhase::Transcribing);
    let result = self
      .work(async {
        let provider = &start.writer.provider;
        let transcriber = start
          .providers
          .transcriber(provider, key(start)?)
          .ok_or_else(|| format!("{provider} does not support transcription."))?;
        transcriber.transcribe(&audio, start.writer.spoken_language()).await
      })
      .await;
    let result = match result {
      Err(next) => return next,
      Ok(Ok(text)) if text.trim().is_empty() => return self.no_speech(),
      Ok(Ok(text)) if self.state.borrow().mode == WriterMode::Discuss => return Step::Discuss(Some(text)),
      Ok(Ok(text)) => {
        self.state.send_modify(|state| state.caption.clone_from(&text));
        return Step::Write(text);
      }
      Ok(Err(error)) => error,
    };
    self.fail(result, true);
    self.wait_for_action(Some(Step::Transcribe(audio))).await
  }

  async fn write(&mut self, start: &WriterStart, transcript: String) -> Step {
    self.phase(WriterPhase::Writing);
    let (revision, draft) = self.draft.read();
    let input = crate::prompts::writer::dictation(draft, &transcript, self.clipboard.as_ref());
    let result = self
      .work(async {
        let resolved = start.writer.resolve();
        let provider = &resolved.provider;
        let model = start
          .providers
          .writer_text(provider, key(start)?, resolved.text_model, resolved.effort)
          .ok_or_else(|| format!("{provider} does not support writing from a recording."))?;
        model.complete(&start.writer.instruction, &input).await
      })
      .await;
    match result {
      Err(next) => next,
      Ok(Err(error)) => {
        self.fail(error, true);
        self.wait_for_action(Some(Step::Write(transcript))).await
      }
      Ok(Ok(text)) => {
        let applied = self.draft.write(revision, text).is_ok();
        let discuss = self.state.borrow().mode == WriterMode::Discuss;
        self.state.send_modify(|state| {
          self.draft.publish(state);
          if !applied {
            "The draft changed while writing. Your edits were kept.".clone_into(&mut state.note);
          }
          state.copy = applied && !discuss && !state.draft.text.is_empty();
          state.phase = if discuss {
            WriterPhase::Connecting
          } else {
            WriterPhase::Written
          };
        });
        if discuss { Step::Discuss(None) } else { Step::Written }
      }
    }
  }

  async fn discuss(&mut self, start: &WriterStart, mut first: Option<String>) -> Step {
    self.phase(WriterPhase::Connecting);
    let generation = self.state.borrow().generation;
    let tools = DraftTools(self.sender.clone(), generation);
    let session = discussion(start, tools, self.draft.read(), self.clipboard.clone());
    let result = self.listen(&session, &mut first).await;
    session.shutdown().await;
    self.levels.send_replace(Levels::default());
    match result {
      Ok(step) => step,
      Err(error) => {
        self.fail(error, true);
        self.wait_for_action(Some(Step::Discuss(first))).await
      }
    }
  }

  async fn listen(&mut self, session: &Session, first: &mut Option<String>) -> Result<Step, String> {
    let mut events = session.events();
    let muted = self.state.borrow().muted;
    session.set_muted(muted).await;
    session.talk(Surface::Computer).await;
    loop {
      tokio::select! {
        biased;
        command = self.command() => match command {
          Command::Switch(mode) => { self.switch(mode); return Ok(Step::Record); }
          Command::StartOver(_, ready) => return Ok(self.restart(ready)),
          Command::Mute(value) => session.set_muted(value).await,
          Command::End => return Ok(Step::Closed),
          Command::Finish => return Ok(self.done()),
          _ => {}
        },
        event = events.recv() => {
          let event = match event {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Lagged(_)) => SessionEvent::Phase(session.phase()),
            Err(broadcast::error::RecvError::Closed) => return Err("The voice session closed.".to_owned()),
          };
          match event {
            SessionEvent::Phase(phase) => {
              let phase = match phase {
                Phase::Connecting | Phase::Reconnecting => WriterPhase::Connecting,
                Phase::Listening => WriterPhase::Listening,
                Phase::Thinking => WriterPhase::Thinking,
                Phase::Speaking => WriterPhase::Speaking,
                Phase::Idle | Phase::Watching => return Ok(self.done()),
                Phase::Error(error) => return Err(error),
              };
              self.state.send_modify(|state| state.phase = phase);
              if let Some(text) = first.take_if(|_| session.phase() == Phase::Listening) {
                session.send_text(text).await;
              }
            }
            SessionEvent::Transcript(line) => self.state.send_modify(|state| state.caption = line.text),
            SessionEvent::Levels(value) => { self.levels.send_replace(value); }
            _ => {}
          }
        }
      }
    }
  }
}

fn key(start: &WriterStart) -> Result<String, String> {
  let provider = &start.writer.provider;
  start
    .secrets
    .get(&keys::api_key(provider))
    .filter(|key| !key.trim().is_empty())
    .ok_or_else(|| format!("Add your {provider} API key in Settings > API keys."))
}

fn discussion(
  start: &WriterStart,
  tools: DraftTools,
  draft: (u64, &str),
  clipboard: Option<WriterClipboard>,
) -> Session {
  let resolved = start.writer.resolve();
  let mut profile = ProfileConfig::preset_defaults(Preset::General);
  profile.provider = resolved.provider;
  let mut settings = ProviderSettings::default_for(&profile.provider);
  settings.model = resolved.voice_model;
  settings.voice = resolved.voice;
  settings.language_hint = start.writer.spoken_language().map(str::to_owned);
  if let Some(speed) = start.writer.speed
    && crate::provider::info(&profile.provider).is_some_and(|info| info.speed)
  {
    settings.speed = speed;
  }
  settings.backend_model = resolved.text_model;
  settings.web_search = false;
  settings.x_search = false;
  profile.providers.insert(profile.provider.clone(), settings);
  profile.screen = false;
  let mut config = start.config.resolved_profile(&profile);
  config.audio.keep_ready = false;
  Session::builder(config, start.secrets.clone())
    .writer(WriterRole {
      instruction: start.writer.instruction.clone(),
      initial: crate::prompts::writer::initial_draft(draft),
      clipboard,
      effort: resolved.effort,
    })
    .sources(Arc::new(tools))
    .audio_opener(start.audio.clone())
    .providers(start.providers.clone())
    .spawn()
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::tools::ToolSource as _;

  #[tokio::test]
  async fn returning_to_discuss_rejects_a_tool_from_the_first_voice_connection_even_at_the_same_revision() {
    let (sender, commands) = mpsc::unbounded_channel();
    let state = WriterState {
      mode: WriterMode::Discuss,
      ..WriterState::default()
    };
    let mut run = Run {
      commands,
      sender: sender.downgrade(),
      state: watch::channel(state).0,
      levels: watch::channel(Levels::default()).0,
      draft: Draft::default(),
      clipboard: None,
    };
    let old = DraftTools(sender.downgrade(), 0);
    run.switch(WriterMode::OneShot);
    run.switch(WriterMode::Discuss);
    let current = DraftTools(sender.downgrade(), 2);
    let submit = async {
      for (tools, text, stale) in [(old, "late", true), (current, "current", false)] {
        let result = tools
          .call("write_draft".to_owned(), serde_json::json!({"revision":0, "text":text}))
          .await;
        assert_eq!(result.is_error, stale);
      }
      sender.send(Command::Finish).unwrap();
    };
    let (command, ()) = tokio::join!(run.command(), submit);
    assert!(matches!(command, Command::Finish));
    assert_eq!(run.draft.read(), (1, "current"));
  }
}
