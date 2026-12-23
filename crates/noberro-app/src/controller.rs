//! The tokio side: the session, the key check, the optional MCP endpoint, and the listener paired devices talk to.
//! Every call returns at once; results come back to the main thread as [`UiEvent`]s.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use global_hotkey::GlobalHotKeyEvent;
use noberro_mcp_server::token::TokenFile;
use noberro_mcp_server::{McpServer, server};
use noberro_remote::{
  AudioSwitch, Device, Listener, ListenerOptions, OfferState, PairingCode, RemoteError, SpeedError, SpeedSetting,
  SpeedState, Store, TailcatStatus, offer_hosts,
};
use noberro_session::audio::{self, system_audio};
use noberro_session::config::{HerdrAppSettings, RemoteSettings, Speed};
use noberro_session::provider::{PROVIDERS, VoiceSamples};
use noberro_session::secrets::keys;
use noberro_session::{AgentNotification, BoxFuture, ChatState, Config, Secrets, Session, SessionEvent, herdr_app};
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tray_icon::TrayIconEvent;
use tray_icon::menu::MenuEvent;

use crate::platform::{NotificationAction, Notifications};

/// How long Quit waits for the session to close audio and connections.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// Something for the main thread.
#[derive(Debug)]
pub enum UiEvent {
  /// The session reported something.
  Session(SessionEvent),
  /// A native banner was opened or one of its actions was chosen.
  Notification(NotificationAction, u64),
  /// The tray item was clicked.
  Tray(TrayIconEvent),
  /// A menu item was chosen.
  Menu(MenuEvent),
  /// A global shortcut was pressed or released.
  Hotkey(GlobalHotKeyEvent),
  /// A session was asked for, but the provider has no API key.
  NeedsKey,
  /// The built-in providers with an API key in the secrets store.
  Keys(Vec<&'static str>),
  /// The person picked `provider` from the menu; `ready` says whether it has an API key.
  ProviderChosen { provider: &'static str, ready: bool },
  /// Something to show in the menu.
  Notice(String),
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
  Tailcat { generation: u64, status: TailcatStatus },
  /// A paired device reads the speaking speed (`change` is `None`) or sets it, as the Settings menu's speed row
  /// does. `reply` gets the speed in effect once the change has been applied, or why it was not.
  Speed {
    change: Option<Speed>,
    reply: oneshot::Sender<Result<SpeedState, SpeedError>>,
  },
}

/// Sends [`UiEvent`]s to the main thread.
pub type UiSender = mpsc::UnboundedSender<UiEvent>;

type Endpoint = Option<(SocketAddr, McpServer)>;
type Remote = Option<(u64, RemoteSettings)>;
type CodeReply = oneshot::Sender<Result<PairingCode, String>>;

/// The session and its helpers, driven from the main thread.
#[derive(Clone)]
pub struct Controller {
  runtime: Handle,
  session: Session,
  secrets: Arc<dyn Secrets>,
  ui: UiSender,
  endpoint: watch::Sender<Endpoint>,
  remote: watch::Sender<Remote>,
  codes: mpsc::Sender<CodeReply>,
  samples: Arc<VoiceSamples>,
  /// The text Show context shows instead of the session's, while a panel demo plays.
  #[cfg(debug_assertions)]
  demo_context: Option<&'static str>,
}

impl Controller {
  /// Starts the session on `runtime` with the system's audio, which a paired device takes while it holds the
  /// microphone, and forwards its events to `ui`. The shared conversation is saved at `history`.
  pub fn start(runtime: Handle, config: Config, secrets: Arc<dyn Secrets>, ui: UiSender, history: PathBuf) -> Self {
    let switch = AudioSwitch::new(audio::opener(system_audio()));
    let session = {
      let _entered = runtime.enter();
      Session::builder(config, secrets.clone())
        .history(history)
        .audio_opener(switch.opener())
        .spawn()
    };
    let mut events = session.events();
    let forward = ui.clone();
    runtime.spawn(async move {
      loop {
        match events.recv().await {
          Ok(event) => {
            if forward.send(UiEvent::Session(event)).is_err() {
              return;
            }
          }
          Err(broadcast::error::RecvError::Lagged(skipped)) => tracing::debug!(skipped, "session events lagged"),
          Err(broadcast::error::RecvError::Closed) => return,
        }
      }
    });
    let (endpoint, changes) = watch::channel(None);
    runtime.spawn(serve_endpoints(changes, ui.clone()));
    let (remote, changes) = watch::channel(None);
    let (codes, requests) = mpsc::channel(1);
    runtime.spawn(serve_devices(changes, session.clone(), switch, ui.clone(), requests));
    Self {
      runtime,
      session,
      secrets,
      ui,
      endpoint,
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
    let session = self.session.clone();
    let secrets = self.secrets.clone();
    let ui = self.ui.clone();
    let key = keys::api_key(provider);
    self.runtime.spawn(async move {
      if has_key(secrets, key).await {
        if let Some(update) = update {
          session.talk_about(update).await;
        } else {
          session.talk().await;
        }
      } else {
        let _ = ui.send(UiEvent::NeedsKey);
      }
    });
  }

  /// Starts a session when none is open and stops the open one. Without an API key for `provider` it sends
  /// [`UiEvent::NeedsKey`] instead of failing.
  pub fn toggle(&self, provider: &str) {
    let session = self.session.clone();
    let secrets = self.secrets.clone();
    let ui = self.ui.clone();
    let key = keys::api_key(provider);
    self.runtime.spawn(async move {
      if !session.phase().is_active() && !has_key(secrets, key).await {
        let _ = ui.send(UiEvent::NeedsKey);
        return;
      }
      session.toggle().await;
    });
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

  /// Asks for a spoken catch-up ([`Session::brief`]). Without an API key for `provider` it sends
  /// [`UiEvent::NeedsKey`] instead.
  pub fn brief(&self, provider: &str) {
    let session = self.session.clone();
    let secrets = self.secrets.clone();
    let ui = self.ui.clone();
    let key = keys::api_key(provider);
    self.runtime.spawn(async move {
      if has_key(secrets, key).await {
        session.brief().await;
      } else {
        let _ = ui.send(UiEvent::NeedsKey);
      }
    });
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
    let session = self.session.clone();
    self.runtime.spawn(async move { session.set_watch(on).await });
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

  /// Checks whether `provider`, picked from the menu, has an API key and reports it with
  /// [`UiEvent::ProviderChosen`].
  pub fn choose_provider(&self, provider: &'static str) {
    let secrets = self.secrets.clone();
    let ui = self.ui.clone();
    self.runtime.spawn(async move {
      let ready = has_key(secrets, keys::api_key(provider)).await;
      let _ = ui.send(UiEvent::ProviderChosen { provider, ready });
    });
  }

  /// Ends voice without touching the shared chat.
  pub fn stop(&self) {
    let session = self.session.clone();
    self.runtime.spawn(async move { session.stop().await });
  }

  /// Mutes or unmutes the microphone.
  pub fn set_muted(&self, muted: bool) {
    let session = self.session.clone();
    self.runtime.spawn(async move { session.set_muted(muted).await });
  }

  /// The latest shared transcript and turn status, including changes made on paired devices.
  pub fn chat_state(&self) -> watch::Receiver<ChatState> {
    self.session.chat_state()
  }

  /// Waits only for admission. The reply arrives through [`Self::chat_state`].
  pub fn chat(&self, text: String) -> JoinHandle<Result<(), String>> {
    let session = self.session.clone();
    self.runtime.spawn(async move { session.chat(text).await })
  }

  /// What the model holds of the conversation, as Markdown for a person ([`Session::context`]).
  pub fn context(&self) -> JoinHandle<String> {
    #[cfg(debug_assertions)]
    if let Some(text) = self.demo_context {
      return self.runtime.spawn(async move { text.to_owned() });
    }
    let session = self.session.clone();
    self.runtime.spawn(async move { session.context().await })
  }

  /// Starts the context over ([`Session::reset_context`]), then says so with a [`UiEvent::Notice`].
  pub fn reset_context(&self) {
    let session = self.session.clone();
    let ui = self.ui.clone();
    self.runtime.spawn(async move {
      session.reset_context().await;
      let _ = ui.send(UiEvent::Notice("Started a new conversation.".to_owned()));
    });
  }

  /// Shows `text` as the context while a panel demo plays, which has no real conversation.
  #[cfg(debug_assertions)]
  pub const fn with_demo_context(mut self, text: &'static str) -> Self {
    self.demo_context = Some(text);
    self
  }

  /// Applies changed settings to the session.
  pub fn reload(&self, config: Config) {
    let session = self.session.clone();
    self.runtime.spawn(async move { session.reload(config).await });
  }

  /// The listener stays on the same socket when only the available tools change.
  pub fn configure_endpoint(&self, config: &Config) {
    let endpoint = config.endpoint.enabled.then(|| {
      let agents = config.agents.tools(config.herdr_app.window());
      let tools = self.session.external_tools(agents, config.endpoint.tools);
      (config.endpoint.bind, McpServer::new(tools))
    });
    let _ = self.endpoint.send(endpoint);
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
    let _ = self.endpoint.send(None);
    let _ = self.remote.send(None);
    let session = self.session.clone();
    let done = self
      .runtime
      .spawn(async move { tokio::time::timeout(SHUTDOWN_TIMEOUT, session.shutdown()).await });
    if !matches!(done.await, Ok(Ok(()))) {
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
  session: Session,
  switch: AudioSwitch,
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
      result = listen(&remote, session.clone(), switch.clone(), ui.clone()) => result,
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
  session: Session,
  switch: AudioSwitch,
  ui: UiSender,
) -> Result<(Listener, String), String> {
  let mut options = ListenerOptions::new(remote.bind);
  options.tailcat = remote.tailcat;
  options.hosts.clone_from(&remote.hosts);
  let store = store()?;
  let listener = Listener::bind(store, options, Arc::new(session), Arc::new(DeviceSpeed { ui }), switch)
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
  fn ask(&self, change: Option<Speed>) -> BoxFuture<'_, Result<SpeedState, SpeedError>> {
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

  fn set_speed(&self, speed: Speed) -> BoxFuture<'_, Result<SpeedState, SpeedError>> {
    self.ask(Some(speed))
  }
}

/// One task owns the listener so a new bind can never race the previous one closing.
async fn serve_endpoints(mut changes: watch::Receiver<Endpoint>, ui: UiSender) {
  while changes.changed().await.is_ok() {
    let Some(bind) = changes.borrow_and_update().as_ref().map(|(bind, _)| *bind) else {
      continue;
    };
    if let Err(error) = serve(bind, changes.clone()).await {
      tracing::warn!(%error, "the MCP endpoint stopped");
      let _ = ui.send(UiEvent::Notice(format!("The MCP server on {bind} stopped: {error}")));
    }
  }
}

async fn serve(bind: SocketAddr, changes: watch::Receiver<Endpoint>) -> std::io::Result<()> {
  let token = TokenFile::default_location()?;
  token.load_or_create()?;
  let listener = tokio::net::TcpListener::bind(bind).await?;
  tracing::info!("MCP endpoint at http://{}/mcp", listener.local_addr()?);
  server::serve_live(listener, token, bind, changes).await
}
