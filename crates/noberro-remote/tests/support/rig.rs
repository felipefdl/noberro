//! A listener on 127.0.0.1 over the scripted conversation and a speaking speed in memory, with a store in a
//! temporary folder.

use std::sync::Arc;
use std::time::Duration;

use noberro_remote::{AudioSwitch, Listener, ListenerOptions, Offer, Store};
use noberro_session::audio::AudioOpener;

use super::device::{self, Paired};
use super::scripted::Scripted;
use super::speed::MemorySpeed;

/// The resume window of the tests' listeners.
pub const WINDOW: Duration = Duration::from_millis(800);

pub struct Rig {
  pub port: u16,
  pub ca: Vec<u8>,
  pub store: Store,
  pub listener: Listener,
  pub conversation: Arc<Scripted>,
  pub active: noberro_remote::ActiveConversation,
  pub speed: Arc<MemorySpeed>,
  pub switch: AudioSwitch,
  _dir: tempfile::TempDir,
}

pub async fn rig() -> Rig {
  let dir = tempfile::tempdir().unwrap();
  let store = Store::new(dir.path().join("remote"));
  let local: AudioOpener = Arc::new(|_config| Err("no audio on this computer".to_owned()));
  let switch = AudioSwitch::new(local);
  let conversation = Scripted::spawn(switch.opener());
  let speed = Arc::new(MemorySpeed::default());
  let mut options = ListenerOptions::new(([127, 0, 0, 1], 0).into());
  "Studio".clone_into(&mut options.name);
  options.hosts = vec!["127.0.0.1".to_owned()];
  options.resume_window = WINDOW;
  let active = noberro_remote::ActiveConversation::new(Some(noberro_remote::Route::new(
    super::scripted::agents(),
    conversation.clone(),
    switch.clone(),
  )));
  let listener = Listener::bind_active(store.clone(), options, active.clone(), speed.clone())
    .await
    .unwrap();
  tokio::spawn(listener.clone().serve());
  let port = listener.local_addr().unwrap().port();
  let ca = std::fs::read(store.dir().join("ca.der")).unwrap();
  Rig {
    port,
    ca,
    store,
    listener,
    conversation,
    active,
    speed,
    switch,
    _dir: dir,
  }
}

impl Rig {
  pub fn offer(&self) -> Offer {
    self.listener.offer(&[]).unwrap()
  }

  /// A newly paired device.
  pub async fn device(&self, name: &str) -> Paired {
    device::pair(self.port, &self.ca, &device::token(&self.offer().uri), name).await
  }

  /// A connection as `paired`.
  pub async fn connect(&self, paired: &Paired) -> hyper::client::conn::http2::SendRequest<device::Body> {
    device::connect(self.port, &self.ca, Some(paired)).await.unwrap()
  }
}
