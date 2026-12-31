//! The tokio side: the session, the key check, the optional MCP endpoint, and the listener paired devices talk to.
//! Every call returns at once; results come back to the main thread as [`UiEvent`]s.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub use self::voice::{Control, WriterEvent};
use self::voice::{Request, Voice};
use global_hotkey::GlobalHotKeyEvent;
use noberro_remote::{
  ActiveConversation, Device, Listener, ListenerOptions, OfferState, PairingCode, ProfileChoice, ProfileError,
  ProfileState, RemoteError, SpeedError, SpeedSetting, SpeedState, Store, TailcatStatus, offer_hosts,
};

mod endpoint;
mod profiles;
pub use profiles::route_info;
mod voice;

use noberro_session::audio::{self, system_audio};
use noberro_session::config::{HerdrAppSettings, RemoteSettings, Speed};
use noberro_session::provider::{PROVIDERS, VoiceSamples};
use noberro_session::secrets::keys;
use noberro_session::{
  AgentNotification, BoxFuture, Config, ProfileId, Secrets, Session, SessionEvent, WriterId, WriterMode, herdr_app,
};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tray_icon::TrayIconEvent;
use tray_icon::menu::MenuEvent;

use crate::platform::{NotificationAction, Notifications};

/// How long Quit waits for the session to close audio and connections.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// Something for the main thread.
#[derive(Debug)]
pub enum UiEvent {
  /// A live profile reported something. A delayed event still belongs to the original profile.
  ProfileEvent {
    profile: Arc<str>,
    event: SessionEvent,
  },
  #[cfg(debug_assertions)]
  Session(SessionEvent),
  /// A native banner was opened or one of its actions was chosen.
  Notification(NotificationAction, u64),
  /// The tray item was clicked.
  Tray(TrayIconEvent),
  /// A menu item was chosen.
  Menu(MenuEvent),
  /// A global shortcut was pressed or released.
  Hotkey(GlobalHotKeyEvent),
  /// A writer's shortcut or menu item was chosen.
  Writer(WriterId, WriterMode),
  /// The menu selects a profile; its global shortcut also toggles voice.
  Profile {
    id: ProfileId,
    talk: bool,
  },
  /// A writer opened, changed its state or levels, or ended.
  Writing(WriterEvent),
  /// A session was asked for, but the provider has no API key.
  NeedsKey(String),
  /// The built-in providers with an API key in the secrets store.
  Keys(Vec<&'static str>),
  /// Something to show in the menu.
  Notice(String),
  Endpoint {
    bind: SocketAddr,
    listening: Result<SocketAddr, String>,
  },
  TokenAccess {
    id: ProfileId,
    ok: bool,
  },
  EndpointStopped(SocketAddr),
  /// Where the app's own update stands now.
  #[cfg(target_os = "macos")]
  Update(crate::state::Update),
  /// The listener of paired devices started by [`Controller::serve_remote`] call `generation` listens: the address
  /// devices reach (`Ok`), or why it could not listen.
  Remote {
    generation: u64,
    listening: Result<String, String>,
  },
  /// The optional Tailcat route for this start of the listener.
  Tailcat {
    generation: u64,
    status: TailcatStatus,
  },
  /// A paired device lists assistants or chooses the computer's active profile.
  Profiles {
    choice: Option<ProfileId>,
    reply: ProfileReply,
  },
  /// A paired device reads the speaking speed (`change` is `None`) or sets it, as the Settings menu's speed row
  /// does. `reply` gets the speed in effect once the change has been applied, or why it was not.
  Speed {
    change: Option<(ProfileId, String, Speed)>,
    reply: oneshot::Sender<Result<SpeedState, SpeedError>>,
  },
}

/// Sends [`UiEvent`]s to the main thread.
pub type UiSender = mpsc::UnboundedSender<UiEvent>;
pub type ProfileReply = oneshot::Sender<Result<ProfileState, ProfileError>>;

type Remote = Option<(u64, RemoteSettings)>;
type CodeReply = oneshot::Sender<Result<PairingCode, String>>;

/// The session and its helpers, driven from the main thread.
#[derive(Clone)]
pub struct Controller {
  runtime: Handle,
  selected: watch::Receiver<Option<Session>>,
  voice: mpsc::UnboundedSender<Request>,
  sharing: endpoint::Sharing,
  secrets: Arc<dyn Secrets>,
  ui: UiSender,
  remote: watch::Sender<Remote>,
  codes: mpsc::Sender<CodeReply>,
  samples: Arc<VoiceSamples>,
  /// The text Show context shows instead of the session's, while a panel demo plays.
  #[cfg(debug_assertions)]
  demo_context: Option<&'static str>,
}

impl Controller {
  /// Dispatch both ways of choosing a writer through the same event.
  pub fn choose_writer(&self, id: WriterId, mode: WriterMode) {
    let _ = self.ui.send(UiEvent::Writer(id, mode));
  }

  pub fn choose_profile(&self, id: ProfileId, talk: bool) {
    let _ = self.ui.send(UiEvent::Profile { id, talk });
  }

  /// Starts the profile sessions, their voice queue and the shared endpoints on `runtime`.
  pub fn start(runtime: Handle, config: &Config, secrets: Arc<dyn Secrets>, ui: UiSender, history: PathBuf) -> Self {
    let audio = audio::opener(system_audio());
    let (remote, changes) = watch::channel(None);
    let (codes, requests) = mpsc::channel(1);
    let (voice, commands) = mpsc::unbounded_channel();
    let config = Arc::new(config.clone());
    let (profiles, sharing) = {
      let _entered = runtime.enter();
      let sharing = endpoint::Sharing::start(&voice, secrets.clone(), ui.clone());
      sharing.update(config.clone());
      let profiles = profiles::Profiles::new(config, history, secrets.clone(), audio.clone(), ui.clone());
      (profiles, sharing)
    };
    let selected = profiles.selected.subscribe();
    runtime.spawn(serve_devices(changes, profiles.devices.clone(), ui.clone(), requests));
    runtime.spawn(
      Voice::new(
        profiles,
        secrets.clone(),
        audio,
        Arc::new(noberro_session::provider::BuiltinProviders),
        Arc::new(noberro_session::tools::clipboard::SystemClipboard::default()),
        ui.clone(),
      )
      .run(commands),
    );
    Self {
      runtime,
      selected,
      voice,
      sharing,
      secrets,
      ui,
      remote,
      codes,
      samples: Arc::default(),
      #[cfg(debug_assertions)]
      demo_context: None,
    }
  }

  /// Starts or joins voice without hanging up on a second click. Without an API key for `provider` it sends
  /// [`UiEvent::NeedsKey`] instead.
  pub fn talk(&self, provider: &str, update: Option<AgentNotification>) {
    let _ = self.voice.send(Request::Talk(provider.to_owned(), update));
  }

  /// Starts a session when none is open and stops the open one. Without an API key for `provider` it sends
  /// [`UiEvent::NeedsKey`] instead of failing.
  pub fn toggle(&self, provider: &str) {
    let _ = self.voice.send(Request::Toggle(provider.to_owned()));
  }

  pub fn delete_history(&self, id: ProfileId) {
    let _ = self.voice.send(Request::DeleteHistory(id));
  }

  /// Start the named writer or finish its current run.
  pub fn writer(&self, id: WriterId, mode: WriterMode, config: &Config) {
    let _ = self.voice.send(Request::Writer(id, mode, Box::new(config.clone())));
  }

  /// Apply a control only to the writer panel that sent it.
  pub fn control_writer(&self, id: u64, action: Control) {
    #[cfg(debug_assertions)]
    if id == 0 && matches!(action, Control::Close | Control::Finish) {
      let _ = self.ui.send(UiEvent::Writing(WriterEvent::Closed(id)));
      return;
    }
    let _ = self.voice.send(Request::Control(id, action));
  }

  /// The secrets store the session reads its keys from.
  pub fn secrets(&self) -> Arc<dyn Secrets> {
    self.secrets.clone()
  }

  /// The voice samples Settings plays, kept for the life of the app.
  pub fn voice_samples(&self) -> Arc<VoiceSamples> {
    self.samples.clone()
  }

  /// Runs `future` on tokio; await the handle from any executor.
  pub fn spawn<T: Send + 'static>(&self, future: impl Future<Output = T> + Send + 'static) -> JoinHandle<T> {
    self.runtime.spawn(future)
  }

  /// Runs blocking `work` (the keychain, files, opening audio) off the main thread.
  pub fn spawn_blocking<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> JoinHandle<T> {
    self.runtime.spawn_blocking(work)
  }

  /// Settings transactions are synchronous. Keep Keychain calls on the blocking pool.
  pub fn finish_save<T>(&self, work: JoinHandle<Result<T, String>>) -> Result<T, String> {
    self
      .runtime
      .block_on(work)
      .map_err(|_| "Could not save the settings.".to_owned())?
  }

  /// Resolve the button on the voice queue so a stale menu item cannot take the microphone.
  pub fn run_button(&self, profile: ProfileId, id: String) {
    let _ = self.voice.send(Request::Button(profile, id));
  }

  /// Native callbacks share the same event queue as session and menu events.
  pub fn notifications(&self) -> Notifications {
    let ui = self.ui.clone();
    Notifications::new(move |action, id| {
      let _ = ui.send(UiEvent::Notification(action, id));
    })
  }

  /// Focus the exact terminal behind an alert, never a similarly named project.
  pub fn show_agent(&self, settings: HerdrAppSettings, address: String) {
    let ui = self.ui.clone();
    self.runtime.spawn(async move {
      if herdr_app::show(&settings, &address).await.is_err() {
        let _ = ui.send(UiEvent::Notice(
          "Could not show the agent. Check the Herdr window.".to_owned(),
        ));
      }
    });
  }

  /// Enabling agent notifications does not start voice or require a voice provider key.
  pub fn set_watch(&self, on: bool) {
    let _ = self.voice.send(Request::Watch(on));
  }

  /// Reads which built-in providers have an API key and reports them with [`UiEvent::Keys`].
  pub fn check_keys(&self) {
    let secrets = self.secrets.clone();
    let ui = self.ui.clone();
    self.runtime.spawn(async move {
      let mut keyed = Vec::new();
      for info in PROVIDERS {
        if has_key(secrets.clone(), keys::api_key(info.id)).await {
          keyed.push(info.id);
        }
      }
      let _ = ui.send(UiEvent::Keys(keyed));
    });
  }

  /// Ends voice without touching the shared chat.
  pub fn stop(&self) {
    let _ = self.voice.send(Request::Stop);
  }

  /// Mutes or unmutes the microphone.
  pub fn set_muted(&self, muted: bool) {
    let _ = self.voice.send(Request::Mute(muted));
  }

  /// The latest shared transcript and turn status, including changes made on paired devices.
  pub fn chat_state(&self) -> profiles::ChatFeed {
    profiles::ChatFeed::new(self.selected.clone())
  }

  /// Waits only for admission. The reply arrives through [`Self::chat_state`].
  pub fn chat(&self, text: String) -> JoinHandle<Result<(), String>> {
    let (reply, result) = oneshot::channel();
    let _ = self.voice.send(Request::Chat(text, reply));
    self
      .runtime
      .spawn(async move { result.await.map_err(|_| "The conversation ended.".to_owned())? })
  }

  /// What the model holds of the conversation, as Markdown for a person ([`Session::context`]).
  pub fn context(&self) -> JoinHandle<String> {
    #[cfg(debug_assertions)]
    if let Some(text) = self.demo_context {
      return self.runtime.spawn(async move { text.to_owned() });
    }
    let (reply, result) = oneshot::channel();
    let _ = self.voice.send(Request::Context(reply));
    self.runtime.spawn(async move { result.await.unwrap_or_default() })
  }

  /// Starts the context over ([`Session::reset_context`]), then says so with a [`UiEvent::Notice`].
  pub fn reset_context(&self) {
    let _ = self.voice.send(Request::Reset);
  }

  /// Shows `text` as the context while a panel demo plays, which has no real conversation.
  #[cfg(debug_assertions)]
  pub const fn with_demo_context(mut self, text: &'static str) -> Self {
    self.demo_context = Some(text);
    self
  }

  /// Applies changed settings to the session.
  pub fn reload(&self, config: Config) {
    let config = Arc::new(config);
    let _ = self.voice.send(Request::Reload(config.clone()));
    self.sharing.update(config);
  }

  /// Queue the answer behind any pending reload so the next device request sees the selected route.
  pub fn device_profiles(&self, reply: ProfileReply) {
    let _ = self.voice.send(Request::Profiles(reply));
  }

  pub fn refresh_tools(&self, id: ProfileId) {
    let _ = self.voice.send(Request::RefreshTools(id));
  }

  pub fn credentials(&self) -> Arc<tokio::sync::Mutex<()>> {
    self.sharing.credentials.clone()
  }

  /// Replaces the paired-device listener, tagging its reports with `generation`.
  pub fn serve_remote(&self, config: &Config, generation: u64) {
    let _ = self
      .remote
      .send(config.remote.enabled.then(|| (generation, config.remote.clone())));
  }

  /// Only the running listener can issue a code for its current transport and bound port.
  pub fn make_offer(&self) -> oneshot::Receiver<Result<PairingCode, String>> {
    let (reply, result) = oneshot::channel();
    let _ = self.codes.try_send(reply);
    result
  }

  /// Whether a device paired with the offer `id`.
  pub fn offer_state(&self, id: String) -> JoinHandle<Result<OfferState, String>> {
    self
      .runtime
      .spawn_blocking(move || store()?.offer_state(&id).map_err(|error| error.to_string()))
  }

  /// The paired devices.
  pub fn paired_devices(&self) -> JoinHandle<Result<Vec<Device>, String>> {
    self
      .runtime
      .spawn_blocking(|| store()?.devices().map_err(|error| error.to_string()))
  }

  /// Unpairs the device `id`: it can no longer connect, and a conversation it holds ends.
  pub fn remove_device(&self, id: String) -> JoinHandle<Result<(), String>> {
    self
      .runtime
      .spawn_blocking(move || store()?.remove_device(&id).map(drop).map_err(|error| error.to_string()))
  }

  /// Ends the session and waits for it to close, at most a few seconds.
  pub async fn shutdown(&self) {
    self.sharing.stop();
    let _ = self.remote.send(None);
    let (done, closed) = oneshot::channel();
    let _ = self.voice.send(Request::Shutdown(done));
    let wait = self
      .runtime
      .spawn(async move { tokio::time::timeout(SHUTDOWN_TIMEOUT, closed).await });
    if !matches!(wait.await, Ok(Ok(Ok(())))) {
      tracing::warn!("the session did not close in time");
    }
  }
}

/// Whether the secrets store has a non-blank `key`, read off the async threads.
async fn has_key(secrets: Arc<dyn Secrets>, key: String) -> bool {
  tokio::task::spawn_blocking(move || secrets.get(&key).is_some_and(|key| !key.trim().is_empty()))
    .await
    .unwrap_or(false)
}

/// The pairing store in the per-user configuration folder.
fn store() -> Result<Store, String> {
  Store::default_location().map_err(|error| error.to_string())
}

/// Drop the previous listener before binding the next, even when several edits arrive together.
async fn serve_devices(
  mut changes: watch::Receiver<Remote>,
  active: ActiveConversation,
  ui: UiSender,
  mut codes: mpsc::Receiver<CodeReply>,
) {
  while changes.changed().await.is_ok() {
    let Some((generation, remote)) = changes.borrow_and_update().clone() else {
      continue;
    };
    // Observe cancellation without marking the replacement seen by the outer loop.
    let mut stop = changes.clone();
    let result = tokio::select! {
      _ = stop.changed() => continue,
      result = listen(&remote, active.clone(), ui.clone()) => result,
    };
    match result {
      Ok((listener, address)) => {
        let _ = ui.send(UiEvent::Remote {
          generation,
          listening: Ok(address),
        });
        tokio::select! {
          _ = stop.changed() => {}
          () = serve_listener(listener, generation, &ui, &mut codes) => {}
        }
      }
      Err(error) => {
        tracing::warn!(%error, "the listener for paired devices stopped");
        let _ = ui.send(UiEvent::Remote {
          generation,
          listening: Err(error),
        });
      }
    }
  }
}

/// A stopped helper must not interrupt direct connections.
async fn serve_listener(listener: Listener, generation: u64, ui: &UiSender, codes: &mut mpsc::Receiver<CodeReply>) {
  let mut statuses = listener.tailcat_status();
  let publish = async {
    loop {
      let status = *statuses.borrow_and_update();
      let _ = ui.send(UiEvent::Tailcat { generation, status });
      if statuses.changed().await.is_err() {
        break;
      }
    }
  };
  let issue = async {
    while let Some(mut reply) = codes.recv().await {
      tokio::select! {
        () = reply.closed() => {}
        result = listener.pairing_code() => {
          let code = match result {
            Err(RemoteError::TailcatUnavailable) => listener.direct_pairing_code(),
            other => other,
          };
          let _ = reply.send(code.map_err(|error| error.to_string()));
        }
      }
    }
  };
  tokio::join!(listener.clone().serve(), publish, issue);
}

/// Binds the listener of paired devices; returns it with the address a device reaches it on: the first address a
/// pairing code names. Devices read and set the speaking speed through the main thread, over `ui`.
async fn listen(
  remote: &RemoteSettings,
  active: ActiveConversation,
  ui: UiSender,
) -> Result<(Listener, String), String> {
  let mut options = ListenerOptions::new(remote.bind);
  options.tailcat = remote.tailcat;
  options.hosts.clone_from(&remote.hosts);
  let store = store()?;
  let listener = Listener::bind_active(
    store,
    options,
    active,
    Arc::new(DeviceSpeed { ui: ui.clone() }),
    Arc::new(DeviceProfiles { ui }),
  )
  .await
  .map_err(|error| error.to_string())?;
  let port = listener.local_addr().map_err(|error| error.to_string())?.port();
  let (bind, hosts) = (remote.bind.ip(), remote.hosts.clone());
  let first = tokio::task::spawn_blocking(move || offer_hosts(bind, &hosts).into_iter().next())
    .await
    .ok()
    .flatten();
  let address = first.map_or_else(|| format!("port {port}"), |host| format!("{host}:{port}"));
  tracing::info!(%address, "paired devices connect");
  Ok((listener, address))
}

/// The speaking speed paired devices read and set: the main thread answers from the applied settings and makes a
/// change through [`crate::app::AppModel`], which saves, applies, and keeps Settings in step.
struct DeviceSpeed {
  ui: UiSender,
}

impl DeviceSpeed {
  fn ask(&self, change: Option<(ProfileId, String, Speed)>) -> BoxFuture<'_, Result<SpeedState, SpeedError>> {
    let (reply, answer) = oneshot::channel();
    // A send that fails drops `reply`, which the answer reports.
    let _ = self.ui.send(UiEvent::Speed { change, reply });
    Box::pin(async move {
      answer
        .await
        .unwrap_or_else(|_| Err(SpeedError::Failed("the app is closing".to_owned())))
    })
  }
}

impl SpeedSetting for DeviceSpeed {
  fn speed(&self) -> BoxFuture<'_, Result<SpeedState, SpeedError>> {
    self.ask(None)
  }

  fn set_speed(
    &self,
    profile: ProfileId,
    provider: String,
    speed: Speed,
  ) -> BoxFuture<'_, Result<SpeedState, SpeedError>> {
    self.ask(Some((profile, provider, speed)))
  }
}

struct DeviceProfiles {
  ui: UiSender,
}

impl DeviceProfiles {
  fn ask(&self, choice: Option<ProfileId>) -> BoxFuture<'_, Result<ProfileState, ProfileError>> {
    let (reply, answer) = oneshot::channel();
    let _ = self.ui.send(UiEvent::Profiles { choice, reply });
    Box::pin(async move {
      answer
        .await
        .unwrap_or_else(|_| Err(ProfileError::Failed("the app is closing".to_owned())))
    })
  }
}

impl ProfileChoice for DeviceProfiles {
  fn list(&self) -> BoxFuture<'_, Result<ProfileState, ProfileError>> {
    self.ask(None)
  }

  fn choose(&self, id: ProfileId) -> BoxFuture<'_, Result<ProfileState, ProfileError>> {
    self.ask(Some(id))
  }
}
