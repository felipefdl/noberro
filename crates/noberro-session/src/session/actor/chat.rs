//! A typed request borrows the actor's tool runner for one turn. An attached voice connection rests with
//! its microphone held, exactly as it does through silence. Only the voice provider ever receives that audio.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::super::ChatReply;
use super::{Actor, Internal, Opener, Phase, ProviderEvent, RestState, Surface, Task, Turns, VoiceProvider};

/// Includes listing tools, connecting, and the model's tool calls. A stalled turn must eventually release voice.
const TURN_TIMEOUT: Duration = Duration::from_secs(180);

enum Voice {
  Off,
  /// Voice was requested after the typed turn started.
  Start(Opener),
  /// The provider is disconnected, but still owns the voice session and its usage meter.
  Resume(Arc<dyn VoiceProvider>),
}

pub(super) struct ChatTurn {
  /// Taken exactly once, on Ready.
  request: Option<String>,
  pub(super) reply: Option<ChatReply>,
  pub(super) surface: Option<Surface>,
  /// Prior dialogue, before the current request is recorded. Never part of the instructions.
  pub(super) previous: crate::provider::Record,
  voice: Voice,
  _deadline: Task,
}

impl ChatTurn {
  pub(super) fn stop_voice(&mut self) {
    if let Voice::Resume(provider) = std::mem::replace(&mut self.voice, Voice::Off) {
      provider.close();
    }
  }
}

impl Actor {
  pub(super) fn begin_chat(
    &mut self,
    text: String,
    surface: Option<Surface>,
    reply: Option<ChatReply>,
  ) -> Result<(), String> {
    // An authenticated external turn has a reply channel and does not need the foreground.
    if self.presence == super::Presence::Background && reply.is_none() {
      return Err("This assistant is no longer active.".to_owned());
    }
    if self.chat.is_some() {
      return Err("Wait for the current reply before sending another message.".to_owned());
    }
    let active = self.phase().is_active();
    if active && (self.turn_in_progress() || matches!(self.turns.rest.state, RestState::Waking)) {
      return Err("Wait for a pause in the voice conversation before sending a message.".to_owned());
    }
    let Some(key) = self.api_key() else {
      return Err(format!(
        "Add your {} API key before sending a message.",
        self.config.profile.provider
      ));
    };
    if active && matches!(self.turns.rest.state, RestState::Awake) {
      self.rest();
    }
    self.reopen = None;
    self.turns.update_timer = None;
    self.turns.rest.check = None;
    self.turns.meter.tick = None;
    self.error_hold = None;
    self.generation += 1;
    let generation = self.generation;
    let internal = self.internal.clone();
    self.begin_record();
    self.chat = Some(ChatTurn {
      surface,
      request: Some(text.clone()),
      reply,
      previous: self.memory.running_history().unwrap_or_default(),
      voice: self.provider.take().map_or(Voice::Off, Voice::Resume),
      _deadline: Task::spawn(async move {
        tokio::time::sleep(TURN_TIMEOUT).await;
        let _ = internal.send(Internal::ChatTimeout { generation });
      }),
    });
    self.history.status(true, None);
    self.sync_herdr_app();
    self.new_turn();
    self.turns.front_moved = false;
    if self.turns.front_told.is_none() {
      // As voice opens: the prompt names the agent in front, and nobody just moved.
      self.check_front(true);
    }
    self.turns.opening_key = key;
    let line = self.new_line();
    self.record_user(line, text);
    self.sync_tools();
    Ok(())
  }

  /// Opening voice while a typed request is in flight attaches audio now, but waits for its answer to connect.
  pub(super) fn queue_voice(&mut self, opener: Opener) {
    self.feed.send_modify(|feed| feed.hold = true);
    if let Err(error) = self.ensure_audio() {
      self.feed.send_modify(super::Feed::detach);
      self.show_error(format!("Audio unavailable: {error}"));
      return;
    }
    self.set_phase(Phase::Connecting);
    if let Some(chat) = &mut self.chat {
      chat.voice = Voice::Start(opener);
    }
  }

  /// A hangup, including a remote device leaving, ends only the audio attachment.
  pub(super) fn detach_voice(&mut self, phase: Phase) {
    if let Some(chat) = &mut self.chat {
      chat.stop_voice();
    }
    self.feed.send_modify(super::Feed::detach);
    self.turns.button_queued = None;
    if !self.config.audio.keep_ready {
      self.audio = None;
    }
    self.set_phase(phase);
  }

  pub(super) fn chat_event(&mut self, event: ProviderEvent) {
    match event {
      ProviderEvent::Ready => {
        let Some(text) = self.chat.as_mut().and_then(|chat| chat.request.take()) else {
          return;
        };
        self.check_front(false);
        if let Some(provider) = &self.provider {
          provider.send_text(text);
        }
      }
      ProviderEvent::AssistantDelta(delta) => self.assistant_delta(delta),
      ProviderEvent::FunctionCall {
        call_id,
        name,
        arguments,
      } => self.function_call(call_id, name, arguments),
      ProviderEvent::HostedTool(name) => self.hosted_tool(name, super::ToolState::Hosted),
      ProviderEvent::HostedToolDone(name) => self.hosted_tool(name, super::ToolState::HostedDone),
      ProviderEvent::TurnDone => self.finish_chat(None),
      ProviderEvent::Closed(Some(error)) | ProviderEvent::Error(error) => self.finish_chat(Some(error)),
      ProviderEvent::Closed(None) => {
        self.finish_chat(Some("The connection closed before the reply arrived.".to_owned()));
      }
      // A typed turn never plays audio or accepts a second user message from the provider.
      ProviderEvent::Audio(_)
      | ProviderEvent::Silence(_)
      | ProviderEvent::SpeechOnset
      | ProviderEvent::SpeechIgnored
      | ProviderEvent::UserSpeechStarted
      | ProviderEvent::UserSpeechStopped
      | ProviderEvent::UserTranscript(_)
      | ProviderEvent::UserRecord(_)
      | ProviderEvent::Working(_)
      | ProviderEvent::RefreshHistory => {}
    }
  }

  pub(super) fn finish_chat(&mut self, error: Option<String>) {
    let Some(chat) = self.chat.take() else {
      return;
    };
    self.generation += 1;
    self.forwarder = None;
    self.tools.clear();
    self.turns.front_check = None;
    self.turns.front_again = false;
    let answer = self.close_open_line();
    if self.presence == super::Presence::Background
      && let Some(body) = &answer
    {
      self.emit(super::SessionEvent::AgentNotification(crate::AgentNotification {
        id: self.next_line,
        agent: None,
        title: format!("{}: Reply", self.config.profile.name),
        body: body.clone(),
      }));
    }
    if let Some(provider) = self.provider.take() {
      provider.close();
    }
    if let Some(reply) = chat.reply {
      let result = error.map_or_else(
        || answer.ok_or_else(|| "The chat model returned no text.".to_owned()),
        Err,
      );
      self.history.status(false, result.as_ref().err().cloned());
      let _ = reply.send(result);
    } else {
      self.history.status(false, error);
    }
    self.new_turn();
    match chat.voice {
      Voice::Off => {
        self.digests.end_conversation();
        // The next message is told of another agent in front only when the person moved after this one.
        self.turns = Turns {
          front_told: self.turns.front_told.take(),
          ..Turns::default()
        };
        self.deliver_idle_updates();
      }
      Voice::Start(opener) => self.begin_voice(opener),
      Voice::Resume(provider) if self.turns.reopen_settings => {
        provider.close();
        self.begin_voice(Opener::Reopen);
      }
      Voice::Resume(provider) => {
        self.provider = Some(provider.clone());
        // The typed turn took the news of a move, and its prompt named the agent in front.
        self.turns.front_moved = false;
        self.drop_front_note();
        self.turns.assistant_turn_open = false;
        self.turns.assistant_spoke = false;
        self.last_speech = Instant::now();
        self.schedule_meter();
        // Watch and the available tools may have changed while voice was resting.
        provider.update_tools(self.tool_update());
        self.wake("the typed turn ended");
        self.schedule_updates();
        if let Some(instruction) = self.turns.button_queued.take() {
          self.ask_button(&instruction);
        }
      }
    }
  }
}
