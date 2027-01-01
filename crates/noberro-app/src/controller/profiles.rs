//! The local voice queue serializes profile changes with microphone handoffs. A live session owns its
//! audio switch even when it is not selected, so an old device stream cannot release the new call.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use noberro_agents::memory::MemoryFile;
use noberro_remote::{ActiveConversation, AudioSwitch, ProfileEntry, ProfileState, Route};
use noberro_session::audio::AudioOpener;
use noberro_session::provider::{BuiltinProviders, ProviderFactory};
use noberro_session::tools::{DefaultSources, SourceFactory};
use noberro_session::{ChatState, Config, ProfileId, ResolvedProfile, RouteInfo, Secrets, Session};
use tokio::sync::{broadcast, watch};

use super::{UiEvent, UiSender};

pub(super) struct Live {
  id: Arc<str>,
  pub session: Session,
  pub switch: AudioSwitch,
}

struct Factory {
  history: PathBuf,
  memory: MemoryFile,
  secrets: Arc<dyn Secrets>,
  audio: AudioOpener,
  ui: UiSender,
  providers: Arc<dyn ProviderFactory>,
  sources: Arc<dyn SourceFactory>,
}

impl Live {
  fn route(&self, info: RouteInfo) -> Route {
    Route::new(info, Arc::new(self.session.clone()), self.switch.clone())
  }
}

impl Factory {
  #[cfg(debug_assertions)]
  fn demo_profile(mut config: ResolvedProfile) -> ResolvedProfile {
    // Sample rows belong to Settings, not to real tool discovery.
    if crate::demo::active() {
      config.profile.herdr.enabled = false;
      config.profile.connectors.clear();
      config.profile.screen = false;
    }
    config
  }

  fn open(&self, config: ResolvedProfile, foreground: bool) -> Live {
    #[cfg(debug_assertions)]
    let config = Self::demo_profile(config);
    let id: Arc<str> = config.profile.id.as_str().into();
    let history = self
      .history
      .with_file_name(Config::history_file_name(&config.profile.id));
    let switch = AudioSwitch::new(self.audio.clone());
    let builder = Session::builder(config, self.secrets.clone())
      .providers(self.providers.clone())
      .sources(self.sources.clone())
      .foreground(foreground)
      .audio_opener(switch.opener());
    #[cfg(debug_assertions)]
    let builder = if crate::demo::active() {
      builder
    } else {
      builder.history(history)
    };
    #[cfg(not(debug_assertions))]
    let builder = builder.history(history);
    let session = builder.spawn();
    let mut events = session.events();
    let ui = self.ui.clone();
    let profile = id.clone();
    tokio::spawn(async move {
      loop {
        match events.recv().await {
          Ok(event) => {
            if ui
              .send(UiEvent::ProfileEvent {
                profile: profile.clone(),
                event,
              })
              .is_err()
            {
              return;
            }
          }
          Err(broadcast::error::RecvError::Lagged(skipped)) => tracing::debug!(skipped, "session events lagged"),
          Err(broadcast::error::RecvError::Closed) => return,
        }
      }
    });
    Live { id, session, switch }
  }
}

pub(super) struct Profiles {
  pub active: Option<Live>,
  info: Option<RouteInfo>,
  generation: u64,
  background: HashMap<Arc<str>, Live>,
  factory: Factory,
  pub devices: ActiveConversation,
  pub selected: watch::Sender<Option<Session>>,
  config: Arc<Config>,
}

impl Profiles {
  pub fn new(
    config: Arc<Config>,
    history: PathBuf,
    secrets: Arc<dyn Secrets>,
    audio: AudioOpener,
    ui: UiSender,
  ) -> Self {
    let providers = Arc::new(BuiltinProviders);
    let factory = Factory {
      history,
      memory: MemoryFile::default_location(),
      secrets,
      audio,
      ui,
      sources: Arc::new(DefaultSources::new(providers.clone())),
      providers,
    };
    Self::start(config, factory)
  }

  fn start(config: Arc<Config>, factory: Factory) -> Self {
    let info = route_info(&config, 0);
    let active = info
      .as_ref()
      .and_then(|route| config.resolve(&route.profile))
      .map(|config| factory.open(config, true));
    let devices = ActiveConversation::new(active.as_ref().zip(info.clone()).map(|(live, route)| live.route(route)));
    let selected = watch::channel(active.as_ref().map(|live| live.session.clone())).0;
    Self {
      active,
      info,
      generation: 0,
      background: HashMap::new(),
      factory,
      devices,
      selected,
      config,
    }
  }

  pub fn herdr_enabled(&self) -> bool {
    self.config.active().is_some_and(|profile| profile.herdr.enabled)
  }

  pub fn device_profiles(&self) -> ProfileState {
    ProfileState {
      active: self.info.as_ref().map(|route| route.profile.clone()),
      profiles: self
        .config
        .profiles
        .iter()
        .map(|profile| ProfileEntry {
          id: profile.id.clone(),
          name: profile.name.clone(),
        })
        .collect(),
    }
  }

  pub fn button_provider(&self, profile: &ProfileId, id: &str) -> Option<String> {
    let active = self.config.active()?;
    (&active.id == profile && active.buttons.iter().any(|button| button.id == id)).then(|| active.provider.clone())
  }

  /// Authorization and dispatch cross a queue. Recheck the grant before opening any conversation.
  pub fn shared_session(&mut self, id: &ProfileId) -> Result<Session, String> {
    let unavailable = || "This assistant is not shared.".to_owned();
    if !self
      .config
      .profile(id)
      .is_some_and(|p| p.endpoint.enabled && p.offers_ask())
    {
      return Err(unavailable());
    }
    if let Some(live) = self.live(id) {
      return Ok(live.session.clone());
    }
    let live = self
      .factory
      .open(self.config.resolve(id).ok_or_else(unavailable)?, false);
    let session = live.session.clone();
    self.background.insert(live.id.clone(), live);
    Ok(session)
  }

  fn live(&self, id: &ProfileId) -> Option<&Live> {
    self
      .active
      .as_ref()
      .filter(|live| live.id.as_ref() == id.as_str())
      .or_else(|| self.background.get(id.as_str()))
  }

  pub async fn refresh_tools(&self, id: &ProfileId) {
    if let Some(live) = self.live(id) {
      live.session.refresh_tools().await;
    }
  }

  pub async fn reload(&mut self, config: Arc<Config>) {
    let next = config.active().map(|profile| &profile.id);
    let switched = self.info.as_ref().map(|route| &route.profile) != next;
    if switched {
      self.generation += 1;
      if let Some(previous) = self.active.take() {
        previous.session.set_foreground(false).await;
        self.background.insert(previous.id.clone(), previous);
      }
    }
    if let Some(id) = next
      && let Some(resolved) = config.resolve(id)
    {
      #[cfg(debug_assertions)]
      let resolved = Factory::demo_profile(resolved);
      if let Some(current) = &self.active {
        current.session.reload(resolved).await;
      } else if let Some(live) = self.background.remove(id.as_str()) {
        live.session.reload(resolved).await;
        live.session.set_foreground(true).await;
        self.active = Some(live);
      } else {
        self.active = Some(self.factory.open(resolved, true));
      }
    }
    let info = route_info(&config, self.generation);
    if self.info != info {
      self
        .devices
        .select(
          self
            .active
            .as_ref()
            .zip(info.clone())
            .map(|(live, route)| live.route(route)),
        )
        .await;
    }
    if switched {
      self
        .selected
        .send_replace(self.active.as_ref().map(|live| live.session.clone()));
    }
    self.info = info;
    for (id, live) in &self.background {
      if let Some(resolved) = config.resolve(&ProfileId::from(id.as_ref())) {
        #[cfg(debug_assertions)]
        let resolved = Factory::demo_profile(resolved);
        live.session.reload(resolved).await;
      } else {
        live.session.shutdown().await;
      }
    }
    self
      .background
      .retain(|id, _| config.profiles.iter().any(|p| p.id.as_str() == id.as_ref()));
    self.config = config;
  }

  /// Serialized after reload so the old session has finished saving before removal.
  pub async fn delete_history(&self, id: ProfileId) {
    let history = self.factory.history.clone();
    let memory = self.factory.memory.clone();
    let result = tokio::task::spawn_blocking(move || Config::delete_profile_files(&history, &memory, &id)).await;
    if !matches!(result, Ok(Ok(()))) {
      let _ = self.factory.ui.send(UiEvent::Notice(
        "Could not delete the profile’s saved conversation.".into(),
      ));
    }
  }

  pub async fn shutdown(&self) {
    if let Some(active) = &self.active {
      active.session.shutdown().await;
    }
    for live in self.background.values() {
      live.session.shutdown().await;
    }
  }
}

pub fn route_info(config: &Config, generation: u64) -> Option<RouteInfo> {
  config.active().map(|profile| RouteInfo {
    profile: profile.id.clone(),
    name: profile.name.clone(),
    buttons: profile.button_info(),
    generation,
  })
}

/// Follows both in-session transcript updates and replacement of the whole conversation.
pub struct ChatFeed {
  selected: watch::Receiver<Option<Session>>,
  state: watch::Receiver<ChatState>,
}

impl ChatFeed {
  pub(super) fn new(mut selected: watch::Receiver<Option<Session>>) -> Self {
    let state = selected
      .borrow_and_update()
      .as_ref()
      .map_or_else(|| watch::channel(ChatState::default()).1, Session::chat_state);
    Self { selected, state }
  }

  pub fn borrow_and_update(&mut self) -> watch::Ref<'_, ChatState> {
    self.state.borrow_and_update()
  }

  pub async fn changed(&mut self) -> Result<bool, watch::error::RecvError> {
    tokio::select! {
      biased;
      changed = self.selected.changed() => {
        changed?;
        self.state = self.selected.borrow_and_update().as_ref().map_or_else(|| watch::channel(ChatState::default()).1, Session::chat_state);
        Ok(true)
      }
      changed = self.state.changed(), if self.selected.borrow().is_some() => changed.map(|()| false),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::controller::voice::{Control, Request, Voice, WriterEvent};
  use noberro_mcp_server::conversation::ask_host;
  use noberro_session::audio::{AudioDevice, Levels, Pcm};
  use noberro_session::provider::{ProviderEvent, Record, SessionSetup, ToolUpdate, VoiceProvider};
  use noberro_session::secrets::EndpointToken;
  use noberro_session::{AgentNotification, Surface, WriterMode, WriterPhase};
  use noberro_session::{MemorySecrets, Phase, Preset, ProfileConfig};
  use tokio::sync::mpsc;

  /// Keep the handshake open until the session closes it. No sound or network is involved.
  #[derive(Default)]
  struct Handshake(std::sync::Mutex<Option<mpsc::UnboundedSender<ProviderEvent>>>);

  impl VoiceProvider for Handshake {
    fn connect(&self) -> mpsc::UnboundedReceiver<ProviderEvent> {
      let (events, receiver) = mpsc::unbounded_channel();
      let _ = events.send(ProviderEvent::Ready);
      *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(events);
      receiver
    }
    fn close(&self) {
      self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    }
    fn disconnect(&self) {
      self.close();
    }
    fn send_audio(&self, _: Pcm) {}
    fn send_text(&self, text: String) {
      if let Some(events) = self.0.lock().unwrap().as_ref() {
        let _ = events.send(ProviderEvent::AssistantDelta(format!("Received: {text}")));
        let _ = events.send(ProviderEvent::TurnDone);
      }
    }
    fn send_follow_up(&self, _: String) {}
    fn send_context(&self, _: String) {}
    fn send_history(&self, _: Record) {}
    fn send_instructions(&self, _: String) {}
    fn send_function_output(&self, _: String, _: String) {}
    fn acknowledge_function(&self, _: String, _: String) {}
    fn update_tools(&self, _: ToolUpdate) {}
  }

  struct Offline;
  impl ProviderFactory for Offline {
    fn open(&self, _: &str, _: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String> {
      Ok(Arc::new(Handshake::default()))
    }

    fn open_chat(&self, _: &str, _: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String> {
      Ok(Arc::new(Handshake::default()))
    }
  }
  impl SourceFactory for Offline {
    fn build(&self, _: &ResolvedProfile, _: &dyn Secrets) -> Vec<Arc<dyn noberro_session::tools::ToolSource>> {
      Vec::new()
    }
  }

  #[tokio::test]
  async fn profile_switch_stops_the_old_call_retargets_chat_and_preserves_scheduled_work() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.profiles.first_mut().unwrap().herdr.previews = false;
    config.audio.keep_ready = false;
    config.profiles.first_mut().unwrap().endpoint.enabled = false;
    config.profiles.push(ProfileConfig::preset_defaults(Preset::Home));
    let keys = Arc::new(MemorySecrets::new());
    keys
      .set(
        &noberro_session::secrets::keys::api_key(&config.active().unwrap().provider),
        Some("test"),
      )
      .unwrap();
    let (ui, mut events) = mpsc::unbounded_channel();
    let factory = Factory {
      history: dir.path().join("config.toml"),
      memory: MemoryFile::new(dir.path().join("state.json")),
      secrets: keys,
      audio: Arc::new(|_| Err("No local device".into())),
      ui,
      providers: Arc::new(Offline),
      sources: Arc::new(Offline),
    };
    let mut profiles = Profiles::start(Arc::new(config.clone()), factory);
    let mut feed = ChatFeed::new(profiles.selected.subscribe());
    let home = config.profiles.last().unwrap().id.clone();
    assert!(!profiles.background.contains_key(home.as_str()));
    let old = profiles.active.as_ref().unwrap().session.clone();
    let _remote = profiles.active.as_ref().unwrap().switch.attach();
    old.talk(Surface::Computer).await;
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
      while let Some(event) = events.recv().await {
        if let UiEvent::ProfileEvent {
          profile,
          event: noberro_session::SessionEvent::Phase(Phase::Listening),
        } = event
        {
          assert_eq!(profile.as_ref(), "coding");
          break;
        }
      }
    })
    .await
    .unwrap();
    assert!(old.phase().is_active());
    config.profiles.first_mut().unwrap().name = "Studio".into();
    let coding = config.active().unwrap().id.clone();
    let button = config.add_button(&coding, "Next task", "Suggest a task.").unwrap();
    profiles.reload(Arc::new(config.clone())).await;
    let route = profiles.info.as_ref().unwrap();
    assert_eq!(route.generation, 0);
    assert_eq!(route.buttons.last().unwrap().id, button);
    assert!(profiles.button_provider(&coding, &button).is_some());
    assert_eq!(profiles.button_provider(&home, &button), None);
    config.delete_button(&coding, &button).unwrap();
    profiles.reload(Arc::new(config.clone())).await;
    assert_eq!(profiles.button_provider(&coding, &button), None);
    assert!(
      !profiles
        .info
        .as_ref()
        .unwrap()
        .buttons
        .iter()
        .any(|item| item.id == button)
    );
    assert!(old.phase().is_active());
    assert!(!feed.selected.has_changed().unwrap());
    config.activate(&home).unwrap();
    profiles.reload(Arc::new(config.clone())).await;
    assert!(feed.changed().await.unwrap());
    assert!(!old.phase().is_active());
    assert!(profiles.background.contains_key("coding"));
    old.talk(Surface::Computer).await;
    assert!(!old.phase().is_active());
    assert_eq!(profiles.active.as_ref().unwrap().id.as_ref(), home.as_str());
    let choices = profiles.device_profiles();
    assert_eq!(choices.active.as_ref(), Some(&home));
    let names: Vec<_> = choices.profiles.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["Studio", "Home"]);
    config.activate(&"coding".into()).unwrap();
    profiles.reload(Arc::new(config.clone())).await;
    assert_eq!(profiles.info.as_ref().unwrap().generation, 2);
    assert!(profiles.background.contains_key(home.as_str()));
    assert!(feed.changed().await.unwrap());
    let history = dir.path().join(Config::history_file_name(&home));
    std::fs::write(&history, "[]").unwrap();
    config.profiles.pop();
    profiles.reload(Arc::new(config.clone())).await;
    profiles.delete_history(home).await;
    config.profiles.clear();
    profiles.reload(Arc::new(config)).await;
    assert!(profiles.active.is_none());
    assert!(profiles.info.is_none());
    assert_eq!(profiles.generation, 3);
    assert!(feed.changed().await.unwrap());
    assert!(!history.exists());
    profiles.shutdown().await;
  }

  struct Mic {
    _input: mpsc::Sender<Pcm>,
    opened: mpsc::UnboundedSender<bool>,
  }

  impl AudioDevice for Mic {
    fn play(&self, _: Pcm) {}
    fn flush(&self) {}
    fn set_muted(&self, _: bool) {}
    fn levels(&self) -> Levels {
      Levels::default()
    }
  }

  impl Drop for Mic {
    fn drop(&mut self) {
      let _ = self.opened.send(false);
    }
  }

  async fn next_writer(events: &mut mpsc::UnboundedReceiver<UiEvent>) -> WriterEvent {
    loop {
      if let UiEvent::Writing(event) = events.recv().await.unwrap()
        && !matches!(event, WriterEvent::Levels(..))
      {
        return event;
      }
    }
  }

  #[derive(Default)]
  struct CopiedText(std::sync::atomic::AtomicUsize);

  impl noberro_session::tools::clipboard::Clipboard for CopiedText {
    fn get_text(&self) -> Option<String> {
      self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
      Some("Studio project notes".to_owned())
    }

    fn set_text(&self, _: &str) -> Result<(), String> {
      panic!("the writer controller must not copy")
    }
  }

  struct Handoff {
    clipboard: Arc<CopiedText>,
    _dir: tempfile::TempDir,
    config: Config,
    commands: mpsc::UnboundedSender<Request>,
    events: mpsc::UnboundedReceiver<UiEvent>,
    audio_events: mpsc::UnboundedReceiver<bool>,
    keys: Arc<MemorySecrets>,
    ui: UiSender,
    selected: watch::Receiver<Option<Session>>,
    session: Session,
    switch: AudioSwitch,
    task: tokio::task::JoinHandle<()>,
  }

  impl Handoff {
    fn new(keep_ready: bool) -> Self {
      Self::with_first_open_failure(keep_ready, false)
    }

    fn with_first_open_failure(keep_ready: bool, fail: bool) -> Self {
      let dir = tempfile::tempdir().unwrap();
      let mut config = Config::default();
      let profile = config.profiles.first_mut().unwrap();
      profile.herdr.previews = false;
      profile.herdr.enabled = false;
      profile.endpoint.enabled = false;
      config.audio.keep_ready = keep_ready;
      profile.herdr.delivery = noberro_session::config::AgentDelivery::Speech;
      let keys = Arc::new(MemorySecrets::new());
      let key = noberro_session::secrets::keys::api_key(&config.active().unwrap().provider);
      keys.set(&key, Some("test")).unwrap();
      let (ui, events) = mpsc::unbounded_channel();
      let (opened, audio_events) = mpsc::unbounded_channel();
      let fail = std::sync::atomic::AtomicBool::new(fail);
      let audio: AudioOpener = Arc::new(move |_| {
        if fail.swap(false, std::sync::atomic::Ordering::Relaxed) {
          return Err("Microphone unavailable".into());
        }
        let (input, receiver) = mpsc::channel(1);
        opened.send(true).unwrap();
        Ok((
          Arc::new(Mic {
            _input: input,
            opened: opened.clone(),
          }),
          receiver,
        ))
      });
      let factory = Factory {
        history: dir.path().join("config.toml"),
        memory: MemoryFile::new(dir.path().join("state.json")),
        secrets: keys.clone(),
        audio: audio.clone(),
        ui: ui.clone(),
        providers: Arc::new(Offline),
        sources: Arc::new(Offline),
      };
      let profiles = Profiles::start(Arc::new(config.clone()), factory);
      let selected = profiles.selected.subscribe();
      let session = profiles.active.as_ref().unwrap().session.clone();
      let switch = profiles.active.as_ref().unwrap().switch.clone();
      let (commands, requests) = mpsc::unbounded_channel();
      let clipboard = Arc::new(CopiedText::default());
      let task = tokio::spawn(
        Voice::new(
          profiles,
          keys.clone(),
          audio,
          Arc::new(Offline),
          clipboard.clone(),
          ui.clone(),
        )
        .run(requests),
      );
      Self {
        clipboard,
        _dir: dir,
        config,
        commands,
        events,
        keys,
        ui,
        selected,
        audio_events,
        session,
        switch,
        task,
      }
    }

    fn start(&self) {
      self.shortcut(WriterMode::Discuss);
    }

    fn shortcut(&self, mode: WriterMode) {
      let writer = self.config.writers.first().unwrap();
      self
        .commands
        .send(Request::Writer(writer.id.clone(), mode, Box::new(self.config.clone())))
        .unwrap();
    }

    async fn writer_phase(&mut self, mode: WriterMode, phase: WriterPhase) -> noberro_session::WriterState {
      loop {
        let WriterEvent::State(_, state) = next_writer(&mut self.events).await else {
          panic!("writer closed or reopened before {phase:?}");
        };
        assert_eq!(state.mode, mode);
        if state.phase == phase {
          return state;
        }
        assert!(!matches!(state.phase, WriterPhase::Error(_)));
      }
    }

    async fn shutdown(self) {
      let (done, closed) = tokio::sync::oneshot::channel();
      self.commands.send(Request::Shutdown(done)).unwrap();
      closed.await.unwrap();
      self.task.await.unwrap();
    }
  }

  #[tokio::test]
  async fn the_other_writer_shortcut_retries_and_finishes_in_the_current_mode() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
      for (mode, other, active) in [
        (WriterMode::Discuss, WriterMode::OneShot, WriterPhase::Listening),
        (WriterMode::OneShot, WriterMode::Discuss, WriterPhase::Recording),
      ] {
        let mut host = Handoff::with_first_open_failure(false, true);
        host.shortcut(mode);
        let WriterEvent::Opened(id, _, _, opened, _) = next_writer(&mut host.events).await else {
          panic!("writer did not open");
        };
        assert_eq!(opened, mode);
        loop {
          if let WriterEvent::State(_, state) = next_writer(&mut host.events).await
            && matches!(state.phase, WriterPhase::Error(_))
          {
            assert_eq!(state.mode, mode);
            assert!(state.can_retry);
            break;
          }
        }
        host.shortcut(other);
        host.writer_phase(mode, active.clone()).await;
        host
          .commands
          .send(Request::Control(id, Control::Edit(0, "Studio".into())))
          .unwrap();
        if mode == WriterMode::OneShot {
          host.shortcut(other);
          let written = host.writer_phase(mode, WriterPhase::Written).await;
          assert_eq!(written.draft.text, "Studio");
          assert!(!written.copy);
        }
        host.shortcut(other);
        let done = host.writer_phase(mode, WriterPhase::Done).await;
        assert_eq!(done.draft.text, "Studio");
        assert!(done.copy);
        assert!(matches!(next_writer(&mut host.events).await, WriterEvent::Closed(closed) if closed == id));
        host.shutdown().await;
      }
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn writer_panel_switches_modes_in_the_same_run_without_copying() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
      let mut host = Handoff::new(false);
      host.start();
      let WriterEvent::Opened(id, ..) = next_writer(&mut host.events).await else {
        panic!("writer did not open");
      };
      host.writer_phase(WriterMode::Discuss, WriterPhase::Listening).await;
      for (mode, phase) in [
        (WriterMode::OneShot, WriterPhase::Recording),
        (WriterMode::Discuss, WriterPhase::Listening),
      ] {
        host.commands.send(Request::Control(id, Control::Switch(mode))).unwrap();
        let state = host.writer_phase(mode, phase).await;
        assert!(!state.copy);
      }
      host.shutdown().await;
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn shared_tokens_route_to_separate_conversations_without_switching_or_opening_audio() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
      let mut host = Handoff::new(false);
      let sharing = crate::controller::endpoint::Sharing::start(&host.commands, host.keys.clone(), host.ui.clone());
      let active = host.config.active().unwrap().id.clone();
      let home = host.config.add_profile(Preset::Home).unwrap();
      host.config.endpoint.bind = ([127, 0, 0, 1], 0).into();
      for profile in &mut host.config.profiles {
        profile.herdr.enabled = false;
        profile.herdr.previews = false;
        profile.endpoint.enabled = true;
        profile.endpoint.tools = noberro_agents::ExternalTools::Ask;
      }
      let publish = |config: &Config| {
        let config = Arc::new(config.clone());
        host.commands.send(Request::Reload(config.clone())).unwrap();
        sharing.update(config);
      };
      publish(&host.config);
      let address = loop {
        if let UiEvent::Endpoint { listening, .. } = host.events.recv().await.unwrap() {
          break listening.unwrap();
        }
      };
      let token = |id| EndpointToken::load(host.keys.as_ref(), id).unwrap().unwrap();
      let first = token(&active);
      let before = host.session.chat_state().borrow().clone();
      let second = token(&home);
      let response = ask_host(address, None, second.expose(), "Studio lights".into())
        .await
        .unwrap();
      assert!(response.contains("Studio lights"));
      assert_eq!(*host.session.chat_state().borrow(), before);
      assert!(!host.selected.has_changed().unwrap());
      assert!(host.audio_events.try_recv().is_err());

      let (reply, result) = tokio::sync::oneshot::channel();
      host.commands.send(Request::Ask(home.clone(), reply)).unwrap();
      let background = result.await.unwrap().unwrap();
      assert!(
        background
          .chat_state()
          .borrow()
          .lines
          .iter()
          .any(|line| line.text.contains("Studio lights"))
      );
      assert!(
        background
          .chat("Not from an app".into(), Surface::Computer)
          .await
          .is_err()
      );
      EndpointToken::rotate(host.keys.as_ref(), &home).unwrap();
      assert!(
        ask_host(address, None, second.expose(), "Revoked".into())
          .await
          .is_err()
      );
      let response = ask_host(address, None, first.expose(), "Project list".into())
        .await
        .unwrap();
      assert!(response.contains("Project list"));
      assert!(
        host
          .session
          .chat_state()
          .borrow()
          .lines
          .iter()
          .any(|line| line.text.contains("Project list"))
      );
      assert!(!host.selected.has_changed().unwrap());

      host.config.profile_mut(&home).unwrap().endpoint.enabled = false;
      publish(&host.config);
      let (reply, result) = tokio::sync::oneshot::channel();
      host.commands.send(Request::Ask(home, reply)).unwrap();
      assert!(result.await.unwrap().is_err());
      assert!(tokio::net::TcpStream::connect(address).await.is_ok());
      host.config.profile_mut(&active).unwrap().endpoint.enabled = false;
      publish(&host.config);
      while !matches!(host.events.recv().await.unwrap(), UiEvent::EndpointStopped(_)) {}
      assert!(tokio::net::TcpStream::connect(address).await.is_err());
      assert!(host.audio_events.try_recv().is_err());
      host.shutdown().await;
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn mute_follows_capture_from_the_assistant_to_the_writer() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
      let mut handoff = Handoff::new(false);
      handoff.session.talk(Surface::Computer).await;
      while !matches!(
        handoff.events.recv().await.unwrap(),
        UiEvent::ProfileEvent {
          event: noberro_session::SessionEvent::Phase(Phase::Listening),
          ..
        }
      ) {}
      handoff.commands.send(Request::Mute(true)).unwrap();
      while !matches!(
        handoff.events.recv().await.unwrap(),
        UiEvent::ProfileEvent {
          event: noberro_session::SessionEvent::Muted(true),
          ..
        }
      ) {}
      handoff.start();
      loop {
        if let WriterEvent::State(_, state) = next_writer(&mut handoff.events).await
          && state.phase == WriterPhase::Listening
        {
          assert!(!state.muted);
          break;
        }
      }
      handoff.commands.send(Request::Mute(true)).unwrap();
      loop {
        if let WriterEvent::State(_, state) = next_writer(&mut handoff.events).await
          && state.muted
        {
          break;
        }
      }
      assert!(!handoff.session.phase().is_active());
      handoff.shutdown().await;
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn writer_handoff_releases_and_restores_audio_and_refuses_a_paired_mic() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
      let mut handoff = Handoff::new(true);
      assert_eq!(handoff.audio_events.recv().await, Some(true));
      handoff.start();
      assert_eq!(handoff.audio_events.recv().await, Some(false));
      assert_eq!(handoff.audio_events.recv().await, Some(true));
      let WriterEvent::Opened(id, ..) = next_writer(&mut handoff.events).await else {
        panic!("writer did not open")
      };
      handoff.commands.send(Request::Control(id, Control::Close)).unwrap();
      loop {
        if let WriterEvent::Closed(closed) = next_writer(&mut handoff.events).await {
          assert_eq!(closed, id);
          break;
        }
      }
      assert_eq!(handoff.audio_events.recv().await, Some(false));
      assert_eq!(handoff.audio_events.recv().await, Some(true));
      let _device = handoff.switch.attach();
      handoff.start();
      loop {
        match handoff.events.recv().await.unwrap() {
          UiEvent::Notice(message) => {
            assert!(message.contains("paired device"));
            break;
          }
          UiEvent::Writing(WriterEvent::Opened(..)) => panic!("writer took the paired microphone"),
          _ => {}
        }
      }
      handoff.shutdown().await;
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn writer_reads_clipboard_only_once_and_only_when_enabled() {
    for enabled in [false, true] {
      let mut host = Handoff::new(false);
      host.config.writers[0].clipboard_context = enabled;
      host.start();
      let WriterEvent::Opened(id, _, _, _, snapshot) = next_writer(&mut host.events).await else {
        panic!("writer did not open")
      };
      assert_eq!(
        snapshot.as_ref().map(noberro_session::WriterClipboard::text),
        enabled.then_some("Studio project notes")
      );
      host.commands.send(Request::Control(id, Control::StartOver(0))).unwrap();
      host
        .commands
        .send(Request::Control(id, Control::Switch(WriterMode::OneShot)))
        .unwrap();
      host
        .commands
        .send(Request::Control(id, Control::Switch(WriterMode::Discuss)))
        .unwrap();
      if enabled {
        host
          .commands
          .send(Request::Control(id, Control::RemoveClipboard(1)))
          .unwrap();
      }
      let (tx, rx) = tokio::sync::oneshot::channel();
      host.commands.send(Request::Context(tx)).unwrap();
      rx.await.unwrap();
      assert_eq!(
        host.clipboard.0.load(std::sync::atomic::Ordering::Relaxed),
        usize::from(enabled)
      );
      host.shutdown().await;
    }
  }

  #[tokio::test]
  async fn writer_restart_refuses_a_paired_microphone_and_can_recover_in_place() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
      let mut host = Handoff::new(false);
      host.start();
      let WriterEvent::Opened(id, ..) = next_writer(&mut host.events).await else {
        panic!("writer did not open")
      };
      assert_eq!(host.audio_events.recv().await, Some(true));
      let _device = host.switch.attach();
      host.commands.send(Request::Control(id, Control::StartOver(0))).unwrap();
      assert_eq!(host.audio_events.recv().await, Some(false));
      loop {
        if let WriterEvent::State(_, state) = next_writer(&mut host.events).await
          && let WriterPhase::Error(error) = state.phase
        {
          assert!(error.contains("paired device"));
          assert!(!state.copy);
          break;
        }
      }
      host.switch.detach();
      host.commands.send(Request::Control(id, Control::StartOver(1))).unwrap();
      assert_eq!(host.audio_events.recv().await, Some(true));
      host.shutdown().await;
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn writer_restart_rechecks_the_provider_key_before_reopening_audio() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
      let mut host = Handoff::new(false);
      host.start();
      let WriterEvent::Opened(id, ..) = next_writer(&mut host.events).await else {
        panic!("writer did not open")
      };
      assert_eq!(host.audio_events.recv().await, Some(true));
      let key = noberro_session::secrets::keys::api_key(&host.config.writers[0].provider);
      host.keys.set(&key, None).unwrap();
      host.commands.send(Request::Control(id, Control::StartOver(0))).unwrap();
      assert_eq!(host.audio_events.recv().await, Some(false));
      loop {
        if let WriterEvent::State(_, state) = next_writer(&mut host.events).await
          && let WriterPhase::Error(error) = state.phase
        {
          assert!(error.contains("API key"));
          assert!(!state.copy);
          break;
        }
      }
      assert!(host.audio_events.try_recv().is_err());
      host.shutdown().await;
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn writer_survives_an_agent_update_and_does_not_copy_on_voice_handoff() {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
      let mut handoff = Handoff::new(false);
      handoff.start();
      let events = &mut handoff.events;
      let commands = &handoff.commands;
      let session = &handoff.session;
      let switch = &handoff.switch;
      let WriterEvent::Opened(id, ..) = next_writer(events).await else {
        panic!("writer did not open")
      };
      loop {
        if let WriterEvent::State(_, state) = next_writer(events).await {
          assert!(!matches!(state.phase, WriterPhase::Error(_)));
          if state.phase == WriterPhase::Listening {
            break;
          }
        }
      }
      // A phase change originating outside the person's command queue must not dismiss the writer.
      let _device = switch.attach();
      session
        .talk_about(AgentNotification {
          id: 1,
          title: "Ready".into(),
          body: "Review complete.".into(),
          agent: None,
        })
        .await;
      assert!(session.phase().is_active());
      commands
        .send(Request::Control(id, Control::Edit(0, "Studio".into())))
        .unwrap();
      loop {
        match next_writer(events).await {
          WriterEvent::State(_, state) if state.draft.text == "Studio" => {
            assert!(!state.copy);
            break;
          }
          WriterEvent::Closed(..) => panic!("agent update dismissed writer"),
          _ => {}
        }
      }
      session.stop().await;
      switch.detach();
      commands
        .send(Request::Talk(handoff.config.active().unwrap().provider.clone(), None))
        .unwrap();
      loop {
        if let WriterEvent::Closed(closed) = next_writer(events).await {
          assert_eq!(closed, id);
          break;
        }
      }
      handoff.shutdown().await;
    })
    .await
    .unwrap();
  }
}
