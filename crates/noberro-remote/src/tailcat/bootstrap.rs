//! A QR invitation can be seen by anyone holding the code. It must never reveal the paired
//! server's secret or provide a path to chat, voice, or another code's pairing endpoint.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::net::TcpListener;
use tokio::process::Child;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{interval, timeout};
use tokio_rustls::TlsAcceptor;

use super::{Pipes, TailcatStatus, UPDATE_WAIT, child_command, helper};
use crate::RemoteError;
use crate::listener::{Listener, Shared, pairing_connection};
use crate::offer::{Offer, OfferState, OfferTarget, encode, offer_hosts};

/// A single scannable offer. Keep this alive while displaying it. Replacing the code or closing
/// the window retires its temporary Tailcat server, without affecting any paired phone.
pub struct PairingCode {
  /// The same token and CA pin work on either path.
  pub offer: Offer,
  _lifetime: Option<oneshot::Sender<()>>,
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
  /// Makes the code for the Pair button. Companion offers always use the direct path instead.
  pub async fn pairing_code(&self) -> Result<PairingCode, RemoteError> {
    let shared = &self.shared;
    if shared.tailcat.is_none() {
      return Ok(PairingCode {
        offer: self.offer(&[])?,
        _lifetime: None,
      });
    }
    let (gateway, invitation) = Gateway::open(self.tailcat_status(), shared.port)
      .await
      .map_err(|()| RemoteError::TailcatUnavailable)?;
    let mut offer = shared.store.create_tailcat_offer(&OfferTarget {
      name: shared.name.clone(),
      port: shared.port,
      hosts: offer_hosts(shared.bind, &shared.hosts),
    })?;
    offer.uri.push_str("&tc=");
    offer.uri.push_str(&encode(&invitation));
    let (lifetime, closed) = oneshot::channel();
    tokio::spawn(gateway.serve(
      shared.clone(),
      self.acceptor.clone(),
      Arc::from(offer.id.as_str()),
      closed,
    ));
    Ok(PairingCode {
      offer,
      _lifetime: Some(lifetime),
    })
  }
}

impl Gateway {
  async fn open(mut status: watch::Receiver<TailcatStatus>, port: u16) -> Result<(Self, String), ()> {
    if *status.borrow_and_update() != TailcatStatus::Ready {
      return Err(());
    }
    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map_err(|_| ())?;
    let start = Start {
      target: tcp.local_addr().map_err(|_| ())?,
      pairing_port: port,
    };
    let mut child = child_command(helper().map_err(|_| ())?).spawn().map_err(|_| ())?;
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
    let _ = shared.store.revoke_offer(&id);
    if matches!(shared.store.offer_state(&id), Ok(OfferState::Paired { .. })) && !connections.is_empty() {
      let _ = timeout(UPDATE_WAIT + Duration::from_secs(2), async {
        while connections.join_next().await.is_some() {}
      })
      .await;
    }
  }
}
