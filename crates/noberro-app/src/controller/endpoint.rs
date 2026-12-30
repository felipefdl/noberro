//! One HTTP listener. A credential selects an assistant independently of the microphone and device route.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;

use noberro_mcp_server::McpServer;
use noberro_mcp_server::auth::constant_time_eq;
use noberro_mcp_server::server::{self, Endpoints};
use noberro_session::config::{EndpointSettings, HerdrSettings};
use noberro_session::secrets::EndpointToken;
use noberro_session::{Config, ProfileId, Secrets};
use tokio::sync::{Mutex, mpsc, oneshot, watch};

use super::{Request, UiEvent, UiSender};

type Snapshot = Option<(SocketAddr, Endpoints)>;

#[derive(Clone)]
pub(super) struct Sharing {
  settings: watch::Sender<Option<Arc<Config>>>,
  pub credentials: Arc<Mutex<()>>,
}

impl Sharing {
  pub fn start(voice: &mpsc::UnboundedSender<Request>, secrets: Arc<dyn Secrets>, ui: UiSender) -> Self {
    let (settings, changes) = watch::channel(None);
    let (snapshots, updates) = watch::channel(None);
    let credentials = Arc::default();
    tokio::spawn(serve_endpoints(updates, ui.clone()));
    tokio::spawn(configure(
      changes,
      snapshots,
      voice.downgrade(),
      secrets,
      Arc::clone(&credentials),
      ui,
    ));
    Self { settings, credentials }
  }

  pub fn update(&self, config: Arc<Config>) {
    self.settings.send_if_modified(|current| {
      if !config.profiles.iter().any(|profile| profile.endpoint.enabled) {
        return current.take().is_some();
      }
      if current
        .as_ref()
        .is_some_and(|old| old.endpoint == config.endpoint && grants(old).eq(grants(&config)))
      {
        return false;
      }
      *current = Some(config);
      true
    });
  }

  pub fn stop(&self) {
    self.settings.send_replace(None);
  }
}

fn grants(config: &Config) -> impl Iterator<Item = (&ProfileId, &HerdrSettings, &EndpointSettings)> {
  config
    .profiles
    .iter()
    .filter(|profile| profile.endpoint.enabled)
    .map(|profile| (&profile.id, &profile.herdr, &profile.endpoint))
}

async fn configure(
  mut changes: watch::Receiver<Option<Arc<Config>>>,
  snapshots: watch::Sender<Snapshot>,
  voice: mpsc::WeakUnboundedSender<Request>,
  secrets: Arc<dyn Secrets>,
  credentials: Arc<Mutex<()>>,
  ui: UiSender,
) {
  let mut provisioned = HashSet::new();
  while changes.changed().await.is_ok() {
    let Some(config) = changes.borrow_and_update().clone() else {
      provisioned.clear();
      snapshots.send_replace(None);
      continue;
    };
    provisioned.retain(|id| config.profile(id).is_some_and(|p| p.endpoint.enabled));
    let missing = config
      .profiles
      .iter()
      .filter(|p| p.endpoint.enabled && !provisioned.contains(&p.id))
      .map(|p| p.id.clone())
      .collect::<Vec<_>>();
    if !missing.is_empty() {
      // A deletion may have committed while waiting for a token action. Never recreate a revoked token.
      let guard = credentials.clone().lock_owned().await;
      if !matches!(changes.has_changed(), Ok(false)) {
        continue;
      }
      let store = secrets.clone();
      let work = tokio::task::spawn_blocking(move || {
        let _guard = guard;
        missing
          .into_iter()
          .map(|id| {
            let ok = EndpointToken::load_or_create(store.as_ref(), &id).is_ok();
            (id, ok)
          })
          .collect::<Vec<_>>()
      });
      let Ok(results) = work.await else {
        let _ = ui.send(UiEvent::Endpoint {
          bind: config.endpoint.bind,
          listening: Err("Could not prepare external app access.".into()),
        });
        snapshots.send_replace(None);
        continue;
      };
      if !matches!(changes.has_changed(), Ok(false)) {
        continue;
      }
      for (id, ok) in results {
        if ok {
          provisioned.insert(id.clone());
        }
        let _ = ui.send(UiEvent::TokenAccess { id, ok });
      }
    }
    let bind = config.endpoint.bind;
    let endpoints = endpoints(config, changes.clone(), &voice, secrets.clone());
    snapshots.send_replace(Some((bind, endpoints)));
  }
}

fn endpoints(
  config: Arc<Config>,
  settings: watch::Receiver<Option<Arc<Config>>>,
  voice: &mpsc::WeakUnboundedSender<Request>,
  secrets: Arc<dyn Secrets>,
) -> Endpoints {
  let mut servers = HashMap::new();
  for profile in config.profiles.iter().filter(|profile| profile.endpoint.enabled) {
    let voice = voice.clone();
    let id = profile.id.clone();
    let tools = profile.external_tools(move |text| {
      let voice = voice.upgrade();
      let id = id.clone();
      async move {
        let (reply, result) = oneshot::channel();
        let unavailable = || "This assistant is unavailable.".to_owned();
        voice
          .ok_or_else(unavailable)?
          .send(Request::Ask(id, reply))
          .map_err(|_| unavailable())?;
        // Only session admission runs on the voice queue. A slow text turn must never block a handoff.
        let session = result.await.map_err(|_| unavailable())??;
        session.ask(text).await
      }
    });
    servers.insert(profile.id.clone(), McpServer::new(tools));
  }
  Endpoints::new(move |presented| {
    let profile = config.endpoint_for(secrets.as_ref(), |expected| {
      constant_time_eq(presented.as_bytes(), expected.as_bytes())
    })?;
    // Fail closed if a grant changed while this request was reading Keychain.
    if !matches!(settings.has_changed(), Ok(false)) {
      return None;
    }
    servers.get(&profile.id).cloned()
  })
}

/// The same task owns the socket through every rebind. Same-address updates replace only the authorization snapshot.
async fn serve_endpoints(mut changes: watch::Receiver<Snapshot>, ui: UiSender) {
  while changes.changed().await.is_ok() {
    let Some(bind) = changes.borrow_and_update().as_ref().map(|(bind, _)| *bind) else {
      continue;
    };
    if let Err(error) = serve(bind, changes.clone(), &ui).await {
      let _ = ui.send(UiEvent::Endpoint {
        bind,
        listening: Err(error.to_string()),
      });
      let _ = ui.send(UiEvent::Notice(format!("The MCP server on {bind} stopped: {error}")));
    } else {
      let _ = ui.send(UiEvent::EndpointStopped(bind));
    }
  }
}

async fn serve(bind: SocketAddr, changes: watch::Receiver<Snapshot>, ui: &UiSender) -> std::io::Result<()> {
  let listener = tokio::net::TcpListener::bind(bind).await?;
  let address = listener.local_addr()?;
  let _ = ui.send(UiEvent::Endpoint {
    bind,
    listening: Ok(address),
  });
  tracing::info!("MCP endpoint at http://{address}/mcp");
  server::serve_live(listener, bind, changes).await
}
