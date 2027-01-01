//! Serialize local microphone handoffs. The writer always opens the local device directly, never a remote slot.

use std::sync::Arc;

use noberro_session::audio::{AudioOpener, Levels};
use noberro_session::config::AgentDelivery;
use noberro_session::provider::ProviderFactory;
use noberro_session::tools::clipboard::Clipboard;
use noberro_session::{
  AgentNotification, Config, ProfileId, Secrets, Session, Surface, WriterClipboard, WriterId, WriterMode, WriterPhase,
  WriterSession, WriterStart, WriterState,
};
use tokio::sync::{mpsc, oneshot, watch};

use super::profiles::Profiles;
use super::{UiEvent, UiSender, has_key};

pub(super) enum Request {
  Talk(String, Option<AgentNotification>),
  Toggle(String),
  Button(ProfileId, String),
  Stop,
  Reload(Arc<Config>),
  Profiles(super::ProfileReply),
  RefreshTools(ProfileId),
  Ask(ProfileId, oneshot::Sender<Result<Session, String>>),
  DeleteHistory(ProfileId),
  Watch(bool),
  Mute(bool),
  Reset,
  Chat(String, oneshot::Sender<Result<(), String>>),
  Context(oneshot::Sender<String>),
  Writer(WriterId, WriterMode, Box<Config>),
  Control(u64, Control),
  Shutdown(oneshot::Sender<()>),
}

/// Each control is scoped to the panel that sent it, including clicks already queued when writers switch.
#[derive(Debug)]
pub enum Control {
  /// Replace the draft with the person's text.
  Edit(u64, String),
  Switch(WriterMode),
  StartOver(u64),
  RemoveClipboard(u64),
  Retry,
  /// Undo an agent write.
  Undo,
  /// Finish recording, or copy the current draft and close.
  Finish,
  /// Leave without copying.
  Close,
}

impl Control {
  /// Both shortcuts follow the panel button, including after a failed revision.
  pub fn primary(state: &WriterState) -> Self {
    if state.can_retry && (state.mode == WriterMode::Discuss || state.draft.text.is_empty()) {
      Self::Retry
    } else {
      Self::Finish
    }
  }
}

/// Changes to the writer panel. Audio ticks never carry another copy of the draft.
#[derive(Debug)]
pub enum WriterEvent {
  /// The named writer owns the panel until Closed.
  Opened(u64, WriterId, String, WriterMode, Option<WriterClipboard>),
  /// The session published a snapshot.
  State(u64, WriterState),
  /// The latest microphone and speaker readings.
  Levels(u64, Levels),
  /// Release the panel. Copy intent belongs to the final state only.
  Closed(u64),
}

const REMOTE_BUSY: &str = "End voice on the paired device before starting a writer.";

struct Running {
  id: u64,
  definition: WriterId,
  provider: String,
  writer: WriterSession,
  state: watch::Receiver<WriterState>,
  levels: watch::Receiver<Levels>,
}

impl Running {
  async fn next(&mut self) -> WriterEvent {
    tokio::select! {
      Ok(()) = self.state.changed() => {
        let state = self.state.borrow_and_update();
        WriterEvent::State(self.id, state.clone())
      }
      Ok(()) = self.levels.changed() => WriterEvent::Levels(self.id, *self.levels.borrow_and_update()),
      // The provider may already have closed after an error. Keep the panel until the person dismisses it.
      else => std::future::pending().await,
    }
  }
}

pub(super) struct Voice {
  profiles: Profiles,
  secrets: Arc<dyn Secrets>,
  audio: AudioOpener,
  providers: Arc<dyn ProviderFactory>,
  clipboard: Arc<dyn Clipboard>,
  ui: UiSender,
  /// The main session must not keep a second local microphone open between calls.
  restore: Option<Arc<Config>>,
  writer: Option<Running>,
  generation: u64,
}

impl Voice {
  pub(super) const fn new(
    profiles: Profiles,
    secrets: Arc<dyn Secrets>,
    audio: AudioOpener,
    providers: Arc<dyn ProviderFactory>,
    clipboard: Arc<dyn Clipboard>,
    ui: UiSender,
  ) -> Self {
    Self {
      profiles,
      secrets,
      audio,
      providers,
      clipboard,
      ui,
      restore: None,
      writer: None,
      generation: 0,
    }
  }

  pub(super) async fn run(mut self, mut requests: mpsc::UnboundedReceiver<Request>) {
    loop {
      let request = self.next_request(&mut requests).await;
      match request {
        Some(Request::Writer(id, mode, config)) => self.start(id, mode, *config).await,
        Some(Request::Control(id, action)) => self.control(id, action).await,
        Some(Request::DeleteHistory(id)) => self.profiles.delete_history(id).await,
        Some(Request::Reload(config)) => self.reload(config, self.writer.is_some()).await,
        Some(Request::Profiles(reply)) => {
          let _ = reply.send(Ok(self.profiles.device_profiles()));
        }
        Some(Request::RefreshTools(id)) => self.profiles.refresh_tools(&id).await,
        Some(Request::Ask(id, reply)) => {
          let _ = reply.send(self.profiles.shared_session(&id));
        }
        Some(Request::Mute(muted)) => {
          if let Some(running) = &self.writer {
            running.writer.set_muted(muted);
          } else if let Some(live) = &self.profiles.active {
            live.session.set_muted(muted).await;
          }
        }
        Some(Request::Stop) => {
          if let Some(live) = &self.profiles.active {
            live.session.stop().await;
          }
        }
        Some(Request::Watch(on)) => {
          if self.profiles.herdr_enabled()
            && let Some(live) = &self.profiles.active
          {
            live.session.set_watch(on).await;
          }
        }
        Some(Request::Reset) => {
          if let Some(live) = &self.profiles.active {
            live.session.reset_context().await;
            let _ = self.ui.send(UiEvent::Notice("Started a new conversation.".to_owned()));
          }
        }
        Some(Request::Chat(text, reply)) => {
          let result = match &self.profiles.active {
            Some(live) => live.session.chat(text, Surface::Computer).await,
            None => Err("Add an assistant profile to start a conversation.".to_owned()),
          };
          let _ = reply.send(result);
        }
        Some(Request::Context(reply)) => {
          if let Some(live) = &self.profiles.active {
            let _ = reply.send(live.session.context().await);
          }
        }
        Some(Request::Talk(provider, update)) => {
          if self.ready(provider).await
            && let Some(live) = &self.profiles.active
          {
            if let Some(update) = update {
              live.session.talk_about(update).await;
            } else {
              live.session.talk(Surface::Computer).await;
            }
          }
        }
        Some(Request::Toggle(provider)) => {
          if (self
            .profiles
            .active
            .as_ref()
            .is_some_and(|live| live.session.phase().is_active())
            || self.ready(provider).await)
            && let Some(live) = &self.profiles.active
          {
            live.session.toggle().await;
          }
        }
        Some(Request::Button(profile, id)) => {
          if let Some(provider) = self.profiles.button_provider(&profile, &id)
            && self.ready(provider).await
            && let Some(live) = &self.profiles.active
          {
            live.session.run_button(&id, Surface::Computer).await;
          }
        }
        Some(Request::Shutdown(done)) => {
          self.end().await;
          self.profiles.shutdown().await;
          let _ = done.send(());
          return;
        }
        None => {
          self.end().await;
          return;
        }
      }
    }
  }

  async fn next_request(&mut self, requests: &mut mpsc::UnboundedReceiver<Request>) -> Option<Request> {
    while let Some(writer) = &mut self.writer {
      tokio::select! {
        request = requests.recv() => return request,
        event = writer.next() => {
          let done = matches!(&event, WriterEvent::State(_, state) if state.phase == WriterPhase::Done);
          self.send(event);
          if done {
            self.end().await;
          }
        }
      }
    }
    requests.recv().await
  }

  fn send(&self, event: WriterEvent) {
    let _ = self.ui.send(UiEvent::Writing(event));
  }

  async fn has_provider(&self, provider: &str) -> bool {
    if has_key(self.secrets.clone(), noberro_session::secrets::keys::api_key(provider)).await {
      return true;
    }
    let _ = self.ui.send(UiEvent::NeedsKey(provider.to_owned()));
    false
  }

  async fn ready(&mut self, provider: String) -> bool {
    if self.profiles.active.is_none() || !self.has_provider(&provider).await {
      return false;
    }
    self.end().await;
    true
  }

  async fn reload(&mut self, mut config: Arc<Config>, writing: bool) {
    self.restore = writing.then(|| config.clone());
    if writing {
      let config = Arc::make_mut(&mut config);
      config.audio.keep_ready = false;
      for profile in &mut config.profiles {
        profile.herdr.delivery = AgentDelivery::Notifications;
      }
    }
    self.profiles.reload(config).await;
  }

  fn remote_busy(&self) -> bool {
    if self
      .profiles
      .active
      .as_ref()
      .is_some_and(|live| live.switch.is_remote())
    {
      let _ = self.ui.send(UiEvent::Notice(REMOTE_BUSY.to_owned()));
      return true;
    }
    false
  }

  async fn start(&mut self, definition: WriterId, mode: WriterMode, config: Config) {
    if let Some(running) = &self.writer
      && running.definition == definition
    {
      let action = Control::primary(&running.state.borrow());
      self.control(running.id, action).await;
      return;
    }
    let Some(writer) = config.writer(&definition).cloned() else {
      return;
    };
    if self.remote_busy() || !self.has_provider(&writer.provider).await {
      return;
    }
    let clipboard = if writer.clipboard_context {
      let clipboard = self.clipboard.clone();
      Some(
        tokio::task::spawn_blocking(move || {
          WriterClipboard::capture(clipboard.get_text().as_deref().unwrap_or_default())
        })
        .await
        .unwrap_or_default(),
      )
    } else {
      None
    };
    self.end().await;
    if let Some(live) = &self.profiles.active
      && live.session.phase().is_active()
      && !live.switch.is_remote()
    {
      live.session.stop().await;
    }
    if self.remote_busy() {
      return;
    }
    self.reload(Arc::new(config.clone()), true).await;
    self.generation += 1;
    let id = self.generation;
    let name = writer.name.clone();
    let provider = writer.provider.clone();
    let writer = WriterSession::start(WriterStart {
      clipboard: clipboard.clone(),
      config,
      mode,
      writer,
      secrets: self.secrets.clone(),
      audio: self.audio.clone(),
      providers: self.providers.clone(),
    });
    self.send(WriterEvent::Opened(id, definition.clone(), name, mode, clipboard));
    self.writer = Some(Running {
      id,
      definition,
      provider,
      state: writer.state(),
      levels: writer.levels(),
      writer,
    });
  }

  async fn control(&mut self, id: u64, action: Control) {
    let Some(running) = self.writer.as_mut().filter(|running| running.id == id) else {
      return;
    };
    match action {
      Control::StartOver(take) | Control::RemoveClipboard(take) => {
        let ready = if self
          .profiles
          .active
          .as_ref()
          .is_some_and(|live| live.switch.is_remote())
        {
          Err(REMOTE_BUSY.to_owned())
        } else if !has_key(
          self.secrets.clone(),
          noberro_session::secrets::keys::api_key(&running.provider),
        )
        .await
        {
          let _ = self.ui.send(UiEvent::NeedsKey(running.provider.clone()));
          Err(format!("Add your {} API key in Settings > API keys.", running.provider))
        } else {
          Ok(())
        };
        if matches!(action, Control::RemoveClipboard(_)) {
          running.writer.remove_clipboard(take, ready);
        } else {
          running.writer.start_over(take, ready);
        }
      }
      Control::Edit(revision, text) => running.writer.edit(revision, text),
      Control::Undo => running.writer.undo(),
      Control::Retry => running.writer.retry(),
      Control::Switch(mode) => running.writer.switch(mode),
      Control::Close => self.end().await,
      Control::Finish => running.writer.finish(),
    }
  }

  async fn end(&mut self) {
    if let Some(running) = self.writer.take() {
      running.writer.end().await;
      self.send(WriterEvent::Closed(running.id));
      if let Some(config) = self.restore.take() {
        self.profiles.reload(config).await;
      }
    }
  }
}
