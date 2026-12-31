//! A QR invitation can be seen by anyone holding the code. It must never reveal the paired
//! server's secret or provide a path to chat, voice, or another code's pairing endpoint.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::net::TcpListener;
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{interval, timeout};
use tokio_rustls::TlsAcceptor;

use super::{Pipes, TailcatStatus, UPDATE_WAIT, child_command, helper};
use crate::RemoteError;
use crate::listener::{Listener, Shared, pairing_connection};
use crate::offer::{Offer, OfferState, OfferTarget, encode, offer_hosts};

/// A single scannable offer. Keep this alive while displaying it. Dropping it retires the
/// pending offer and any temporary Tailcat server, without affecting a completed pairing.
pub struct PairingCode {
  /// The same token and CA pin work on either path.
  pub offer: Offer,
  _lifetime: oneshot::Sender<()>,
  uses_tailcat: bool,
}

impl PairingCode {
  /// Whether this code includes a temporary Tailcat invitation in addition to the direct path.
  pub const fn uses_tailcat(&self) -> bool {
    self.uses_tailcat
  }
}

#[derive(Serialize)]
struct Start {
  target: SocketAddr,
  pairing_port: u16,
}

struct Gateway {
  tcp: TcpListener,
  child: Child,
  // Keep stdin open. EOF tells a helper to quit even if the parent exits unexpectedly.
  _pipes: Pipes,
  status: watch::Receiver<TailcatStatus>,
}

impl Listener {
  /// Makes the code for the Pair button. If Tailcat is enabled but not ready, returns
  /// [`RemoteError::TailcatUnavailable`] rather than issuing a direct-only code.
  pub async fn pairing_code(&self) -> Result<PairingCode, RemoteError> {
    if self.shared.tailcat.is_none() {
      return self.direct_pairing_code();
    }
    let (gateway, invitation) = Gateway::open(self.tailcat_status(), self.shared.port, helper())
      .await
      .map_err(|()| RemoteError::TailcatUnavailable)?;
    self.gateway_code(gateway, &invitation)
  }

  /// Makes a direct-only code for the Pair button, even when Tailcat is enabled.
  ///
  /// # Panics
  /// Must be called in a Tokio runtime, which retires the offer when the code is dropped.
  pub fn direct_pairing_code(&self) -> Result<PairingCode, RemoteError> {
    let offer = self.offer(&[])?;
    let store = self.shared.store.clone();
    let id = offer.id.clone();
    let (lifetime, closed) = oneshot::channel();
    tokio::spawn(async move {
      let _ = closed.await;
      let _ = store.revoke_offer(&id);
    });
    Ok(PairingCode {
      offer,
      _lifetime: lifetime,
      uses_tailcat: false,
    })
  }

  fn gateway_code(&self, gateway: Gateway, invitation: &str) -> Result<PairingCode, RemoteError> {
    let shared = &self.shared;
    let mut offer = shared.store.create_tailcat_offer(&OfferTarget {
      name: shared.name.clone(),
      port: shared.port,
      hosts: offer_hosts(shared.bind, &shared.hosts),
    })?;
    offer.uri.push_str("&tc=");
    offer.uri.push_str(&encode(invitation));
    let (lifetime, closed) = oneshot::channel();
    tokio::spawn(gateway.serve(
      shared.clone(),
      self.acceptor.clone(),
      Arc::from(offer.id.as_str()),
      closed,
    ));
    Ok(PairingCode {
      offer,
      _lifetime: lifetime,
      uses_tailcat: true,
    })
  }
}

impl Gateway {
  async fn open(
    mut status: watch::Receiver<TailcatStatus>,
    port: u16,
    command: std::io::Result<Command>,
  ) -> Result<(Self, String), ()> {
    if *status.borrow_and_update() != TailcatStatus::Ready {
      return Err(());
    }
    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map_err(|_| ())?;
    let start = Start {
      target: tcp.local_addr().map_err(|_| ())?,
      pairing_port: port,
    };
    let mut child = child_command(command.map_err(|_| ())?).spawn().map_err(|_| ())?;
    let (pipes, ready) = tokio::select! {
      result = Pipes::start(&mut child, &start) => result?,
      _ = status.changed() => return Err(()),
    };
    Ok((
      Self {
        tcp,
        child,
        _pipes: pipes,
        status,
      },
      ready.address,
    ))
  }

  async fn serve(mut self, shared: Arc<Shared>, acceptor: TlsAcceptor, id: Arc<str>, closed: oneshot::Receiver<()>) {
    let mut connections = JoinSet::new();
    let mut check = interval(Duration::from_secs(1));
    let accepting = async {
      loop {
        tokio::select! {
          _ = check.tick() => {
            if !matches!(shared.store.offer_state(&id), Ok(OfferState::Pending)) {
              break;
            }
          }
          stream = self.tcp.accept(), if connections.len() < 8 => {
            let Ok((stream, _)) = stream else { break };
            connections.spawn(pairing_connection(shared.clone(), acceptor.clone(), stream, id.clone()));
          }
          _ = connections.join_next(), if !connections.is_empty() => {}
        }
      }
    };
    tokio::select! {
      () = accepting => {}
      _ = closed => {}
      _ = self.status.changed() => {}
      _ = self.child.wait() => {}
    }
    // Revoke only unspent tokens. A pairing can commit just as a new code replaces it. Stop
    // accepting first, then let that phone receive the certificate on its existing stream.
    drop(self.tcp);
    let _ = shared.store.revoke_offer(&id);
    if matches!(shared.store.offer_state(&id), Ok(OfferState::Paired { .. })) && !connections.is_empty() {
      let _ = timeout(UPDATE_WAIT + Duration::from_secs(2), async {
        while connections.join_next().await.is_some() {}
      })
      .await;
    }
  }
}

#[cfg(all(test, unix))]
#[allow(
  dead_code,
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "the shared integration test helpers use test assertions and only a subset is needed here"
)]
#[path = "../../tests/support/mod.rs"]
mod support;

#[cfg(all(test, unix))]
mod tests {
  use base64::Engine as _;
  use base64::engine::general_purpose::STANDARD;
  use http::{Method, StatusCode};
  use rcgen::{KeyPair, PKCS_ECDSA_P256_SHA256};
  use serde_json::json;
  use tokio::net::TcpStream;
  use tokio::time::sleep;

  use super::support::{
    device,
    rig::rig,
    scripted::{self, Scripted},
    speed::MemorySpeed,
  };
  use super::*;
  use crate::tailcat::Tailcat;
  use crate::{AudioSwitch, ListenerOptions, Store};

  const WAIT: Duration = Duration::from_secs(5);
  const POLL: Duration = Duration::from_millis(10);

  fn scripted(store: &Store, after_ready: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.current_dir(store.dir()).arg("-c").arg(format!(
      r#"read -r start
         echo '{{"address":"tc-test","region":3}}'
         {after_ready}"#
    ));
    command
  }

  async fn issue(
    listener: &Listener,
    status: watch::Receiver<TailcatStatus>,
    script: &str,
  ) -> Result<(PairingCode, u16), Box<dyn std::error::Error>> {
    let command = scripted(&listener.shared.store, script);
    let (gateway, invitation) = Gateway::open(status, listener.shared.port, Ok(command))
      .await
      .map_err(|()| RemoteError::TailcatUnavailable)?;
    let port = gateway.tcp.local_addr()?.port();
    Ok((listener.gateway_code(gateway, &invitation)?, port))
  }

  async fn retired(store: &Store, id: &str) -> Result<(), RemoteError> {
    while store.offer_state(id)? != OfferState::Expired {
      sleep(POLL).await;
    }
    Ok(())
  }

  #[tokio::test]
  async fn replacing_then_closing_a_code_retires_only_its_own_offer() {
    timeout(WAIT, async {
      let rig = rig().await;
      let (_status, ready) = watch::channel(TailcatStatus::Ready);
      let (first, _) = issue(&rig.listener, ready.clone(), "read -r update").await.unwrap();
      let (second, _) = issue(&rig.listener, ready, "read -r update").await.unwrap();
      assert!(first.uses_tailcat());
      let id = first.offer.id.clone();
      assert_eq!(rig.store.offer_state(&id).unwrap(), OfferState::Pending);
      drop(first);
      retired(&rig.store, &id).await.unwrap();
      let id = second.offer.id.clone();
      assert_eq!(rig.store.offer_state(&id).unwrap(), OfferState::Pending);
      drop(second);
      retired(&rig.store, &id).await.unwrap();
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn losing_the_helper_revokes_a_code_still_on_display() {
    timeout(WAIT, async {
      let rig = rig().await;
      let (_status, ready) = watch::channel(TailcatStatus::Ready);
      let (code, _) = issue(&rig.listener, ready, "exit 1").await.unwrap();
      retired(&rig.store, &code.offer.id).await.unwrap();
      drop(code);
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn closing_a_direct_code_does_not_revoke_an_independent_offer() {
    timeout(WAIT, async {
      let rig = rig().await;
      let other = rig.offer();
      let code = rig.listener.pairing_code().await.unwrap();
      assert!(!code.uses_tailcat());
      let id = code.offer.id.clone();
      drop(code);
      retired(&rig.store, &id).await.unwrap();
      assert_eq!(rig.store.offer_state(&other.id).unwrap(), OfferState::Pending);
    })
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn closing_after_commit_drains_the_pairing_response() {
    timeout(WAIT, async {
      let dir = tempfile::tempdir().unwrap();
      let store = Store::new(dir.path());
      let switch = AudioSwitch::new(Arc::new(|_| Err("no audio".to_owned())));
      let mut listener = Listener::bind(
        store.clone(),
        ListenerOptions::new((Ipv4Addr::LOCALHOST, 0).into()),
        crate::Route::new(scripted::agents(), Scripted::spawn(switch.opener()), switch),
        Arc::new(MemorySpeed::default()),
        Arc::new(crate::ProfileEntry {
          id: "coding".into(),
          name: "Coding".into(),
        }),
      )
      .await
      .unwrap();
      // Hold the permanent helper's admission acknowledgement between registration and the TLS response.
      let command = scripted(
        &store,
        r"read -r update
           while [ ! -f release ]; do sleep 0.01; done
           echo ok
           read -r update",
      );
      let worker = Tailcat::start_with(store.clone(), listener.local_addr().unwrap(), Ok(command));
      Arc::get_mut(&mut listener.shared).unwrap().tailcat = Some(Arc::downgrade(&worker));
      let mut ready = worker.status.clone();
      ready.wait_for(|state| *state == TailcatStatus::Ready).await.unwrap();
      let (code, port) = issue(&listener, ready, "read -r update").await.unwrap();
      let ca = std::fs::read(store.dir().join("ca.der")).unwrap();
      let mut client = device::connect(port, &ca, None).await.unwrap();
      let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
      let request = json!({
        "token": device::token(&code.offer.uri),
        "name": "Jordan's iPhone",
        "platform": "ios",
        "public_key": STANDARD.encode(key.public_key_raw()),
        "tailcat_public_key": STANDARD.encode([1; 32]),
      });
      let response = device::call(&mut client, Method::POST, "/v1/pair", Some(request));
      tokio::pin!(response);
      let id = code.offer.id.clone();
      tokio::select! {
        _ = &mut response => panic!("the response arrived before the helper admitted the phone"),
        () = async {
          while !matches!(store.offer_state(&id).unwrap(), OfferState::Paired { .. }) {
            sleep(POLL).await;
          }
          drop(code);
          // Wait for the gateway to stop accepting before letting the existing stream finish.
          while TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.is_ok() {
            sleep(POLL).await;
          }
        } => {}
      }
      std::fs::write(store.dir().join("release"), []).unwrap();
      let (status, body) = response.await;
      assert_eq!(status, StatusCode::OK);
      assert!(body["certificate"].as_str().is_some_and(|cert| !cert.is_empty()));
      assert!(matches!(store.offer_state(&id).unwrap(), OfferState::Paired { .. }));
    })
    .await
    .unwrap();
  }
}
