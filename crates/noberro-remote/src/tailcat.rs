//! The permanent helper admits only paired phones. A separate, disposable helper serves a pairing
//! code, with its own key, preshared secret and pairing-only TLS endpoint.

mod bootstrap;

pub use bootstrap::PairingCode;

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::process::Stdio;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, interval_at, sleep, timeout};

use crate::store::{Admission, TailcatIdentity};
use crate::switch::lock;
use crate::{RemoteError, Store};

const START_WAIT: Duration = Duration::from_secs(30);
const UPDATE_WAIT: Duration = Duration::from_secs(3);
const CHECK_PEERS: Duration = Duration::from_secs(1);
const REPLY_WINDOW: Duration = Duration::from_millis(250);
const INITIAL_RETRY: Duration = Duration::from_secs(1);
const MAX_RETRY: Duration = Duration::from_secs(10);
const STABLE_RUN: Duration = Duration::from_secs(60);

/// Availability of the optional Tailcat path, independent of the ordinary TLS listener.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TailcatStatus {
  /// Direct connections only.
  Off,
  /// Starting the helper or waiting to retry after a failure.
  Starting,
  /// The helper is listening and can enroll paired phones.
  Ready,
  /// The helper could not be located or executed.
  Failed,
}

pub enum Rejection {
  Conflict,
  Unpaired,
  Unavailable,
}

enum Request {
  Enroll {
    id: String,
    key: [u8; 32],
    reply: oneshot::Sender<Result<String, Rejection>>,
  },
  Refresh(oneshot::Sender<()>),
}

struct Publication {
  status: watch::Sender<TailcatStatus>,
  address: Arc<Mutex<String>>,
}

// The store revokes the certificate and peer together. Only a phone unpairing itself needs
// its existing tunnel long enough for the listener's 204 to clear the helper's send queue.
#[derive(Default)]
struct UnpairReplies(Mutex<BTreeMap<[u8; 32], Instant>>);

impl UnpairReplies {
  fn remove(&self, store: &Store, id: &str) -> Result<(), RemoteError> {
    let mut pending = lock(&self.0);
    if let Some(peer) = store.unpair(id)? {
      pending.insert(peer, Instant::now() + REPLY_WINDOW);
    }
    drop(pending);
    Ok(())
  }

  fn preserve(&self, active: &[[u8; 32]], next: &mut Vec<[u8; 32]>) -> Option<Instant> {
    let now = Instant::now();
    let mut pending = lock(&self.0);
    pending.retain(|peer, until| *until > now && active.contains(peer));
    // A peer snapshot can predate a simultaneous delete. Keep its deadline for the next update.
    for peer in pending.keys() {
      if !next.contains(peer) {
        next.push(*peer);
      }
    }
    pending.values().copied().min()
  }
}

pub struct Tailcat {
  pub status: watch::Receiver<TailcatStatus>,
  address: Arc<Mutex<String>>,
  requests: mpsc::Sender<Request>,
  replies: Arc<UnpairReplies>,
  task: JoinHandle<()>,
}

impl Drop for Tailcat {
  fn drop(&mut self) {
    self.task.abort();
  }
}

impl Tailcat {
  pub fn start(store: Store, mut target: SocketAddr) -> Arc<Self> {
    if target.ip().is_unspecified() {
      target.set_ip(match target.ip() {
        IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
      });
    }
    Self::start_with(store, target, helper())
  }

  fn start_with(store: Store, target: SocketAddr, command: io::Result<Command>) -> Arc<Self> {
    let (sender, status) = watch::channel(TailcatStatus::Starting);
    let address = Arc::new(Mutex::new(String::new()));
    let state = Publication {
      status: sender,
      address: Arc::clone(&address),
    };
    let (requests, receiver) = mpsc::channel(1);
    let replies = Arc::new(UnpairReplies::default());
    let pending = Arc::clone(&replies);
    let task = tokio::spawn(async move {
      if supervise(&store, target, &state, receiver, command, &pending)
        .await
        .is_err()
      {
        state.status.send_replace(TailcatStatus::Failed);
        tracing::warn!("Tailcat is unavailable; direct connections are still enabled");
      }
    });
    Arc::new(Self {
      status,
      address,
      requests,
      replies,
      task,
    })
  }

  pub fn invitation(worker: &Weak<Self>) -> Option<String> {
    let active = worker.upgrade()?;
    let status = active.status.borrow();
    (*status == TailcatStatus::Ready).then(|| lock(&active.address).clone())
  }

  // Pairing already committed the key under the store lock. Get it to the helper before the
  // first connection, without writing it back if someone has since removed the phone.
  pub async fn refresh(worker: &Weak<Self>) {
    let (reply, result) = oneshot::channel();
    if Self::request(worker, Request::Refresh(reply)).is_ok() {
      let _ = result.await;
    }
  }

  pub fn unpair(worker: Option<&Weak<Self>>, store: &Store, id: &str) -> Result<(), RemoteError> {
    if let Some(active) = worker.and_then(Weak::upgrade)
      && *active.status.borrow() == TailcatStatus::Ready
    {
      return active.replies.remove(store, id);
    }
    store.unpair(id).map(|_| ())
  }

  // A long-lived HTTP/2 connection must not keep a previous listener or its helper alive.
  pub async fn enroll(worker: &Weak<Self>, id: String, key: [u8; 32]) -> Result<String, Rejection> {
    let (reply, result) = oneshot::channel();
    Self::request(worker, Request::Enroll { id, key, reply })?;
    result.await.map_err(|_| Rejection::Unavailable)?
  }

  fn request(worker: &Weak<Self>, request: Request) -> Result<(), Rejection> {
    let active = worker.upgrade().ok_or(Rejection::Unavailable)?;
    // Hold the watch read lock through enqueue so a restart can discard all old requests.
    let status = active.status.borrow();
    if *status != TailcatStatus::Ready {
      return Err(Rejection::Unavailable);
    }
    let sent = active.requests.try_send(request).map_err(|_| Rejection::Unavailable);
    drop(status);
    sent
  }
}

#[derive(Serialize)]
struct Start<'a> {
  target: SocketAddr,
  #[serde(flatten)]
  identity: &'a TailcatIdentity,
  peers: &'a [[u8; 32]],
}

#[derive(Deserialize)]
struct Ready {
  address: String,
  region: i64,
}

struct Pipes {
  input: ChildStdin,
  output: BufReader<ChildStdout>,
}

impl Pipes {
  async fn start(child: &mut Child, start: &(impl Serialize + Sync)) -> Result<(Self, Ready), ()> {
    let mut pipes = Self {
      input: child.stdin.take().ok_or(())?,
      output: BufReader::new(child.stdout.take().ok_or(())?),
    };
    let line = pipes.exchange(start, START_WAIT).await?;
    let ready: Ready = serde_json::from_str(&line).map_err(|_| ())?;
    if ready.region <= 0 || !ready.address.starts_with("tc") {
      return Err(());
    }
    Ok((pipes, ready))
  }

  // The protocol carries secrets. Neither helper output nor serialization errors go to the log.
  async fn exchange(&mut self, command: &(impl Serialize + Sync), wait: Duration) -> Result<String, ()> {
    timeout(wait, async {
      let mut line = serde_json::to_vec(command).map_err(|_| ())?;
      line.push(b'\n');
      self.input.write_all(&line).await.map_err(|_| ())?;
      let mut response = String::new();
      (&mut self.output)
        .take(4096)
        .read_line(&mut response)
        .await
        .map_err(|_| ())?;
      if response.pop() != Some('\n') {
        return Err(());
      }
      Ok(response)
    })
    .await
    .map_err(|_| ())?
  }

  async fn update(&mut self, peers: &[[u8; 32]]) -> Result<(), ()> {
    if self.exchange(&peers, UPDATE_WAIT).await? != "ok" {
      return Err(());
    }
    Ok(())
  }
}

fn helper() -> io::Result<Command> {
  let mut path = std::env::current_exe()?;
  path.set_file_name(format!("noberro-tailcat{}", std::env::consts::EXE_SUFFIX));
  Ok(Command::new(path))
}

fn child_command(mut command: Command) -> Command {
  command
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
  command
}

async fn supervise(
  store: &Store,
  target: SocketAddr,
  state: &Publication,
  mut requests: mpsc::Receiver<Request>,
  command: io::Result<Command>,
  replies: &UnpairReplies,
) -> io::Result<()> {
  let mut command = child_command(command?);
  let mut delay = INITIAL_RETRY;
  loop {
    let started = Instant::now();
    match command.spawn() {
      Ok(child) => {
        if run(store, target, state, &mut requests, child, replies).await.is_ok() {
          return Ok(());
        }
      }
      Err(error) => match error.kind() {
        io::ErrorKind::Interrupted
        | io::ErrorKind::WouldBlock
        | io::ErrorKind::OutOfMemory
        | io::ErrorKind::ResourceBusy
        | io::ErrorKind::ExecutableFileBusy => {}
        _ => return Err(error),
      },
    }
    // A helper that keeps crashing just after Ready still backs off.
    if started.elapsed() >= STABLE_RUN {
      delay = INITIAL_RETRY;
    }
    state.status.send_replace(TailcatStatus::Starting);
    lock(&state.address).clear();
    while requests.try_recv().is_ok() {}
    tracing::debug!(?delay, "Tailcat disconnected; retrying");
    sleep(delay).await;
    delay = (delay * 2).min(MAX_RETRY);
  }
}

async fn run(
  store: &Store,
  target: SocketAddr,
  state: &Publication,
  requests: &mut mpsc::Receiver<Request>,
  mut child: Child,
  replies: &UnpairReplies,
) -> Result<(), ()> {
  let identity = store.tailcat_identity().map_err(|_| ())?;
  let mut peers = store.tailcat_peers().map_err(|_| ())?;
  let start = Start {
    target,
    identity: &identity,
    peers: &peers,
  };
  let (mut pipes, ready) = Pipes::start(&mut child, &start).await?;
  store.save_tailcat_region(&identity, ready.region).map_err(|_| ())?;
  // A phone may have been removed while the helper was connecting to a relay.
  let current = store.tailcat_peers().map_err(|_| ())?;
  if current != peers {
    pipes.update(&current).await?;
    peers = current;
  }
  let mut check = interval_at(Instant::now() + CHECK_PEERS, CHECK_PEERS);
  lock(&state.address).clone_from(&ready.address);
  state.status.send_replace(TailcatStatus::Ready);
  loop {
    let request = tokio::select! {
      _ = child.wait() => return Err(()),
      _ = check.tick() => None,
      request = requests.recv() => Some(request.ok_or(())?),
    };
    let mut current = if let Some(Request::Enroll { id, key, .. }) = &request {
      match store.admit_tailcat(id, *key).map_err(|_| ())? {
        Admission::Accepted(peers) => peers,
        rejection => {
          let error = if matches!(rejection, Admission::Conflict) {
            Rejection::Conflict
          } else {
            Rejection::Unpaired
          };
          if let Some(Request::Enroll { reply, .. }) = request {
            let _ = reply.send(Err(error));
          }
          continue;
        }
      }
    } else {
      store.tailcat_peers().map_err(|_| ())?
    };
    if let Some(until) = replies.preserve(&peers, &mut current) {
      check.reset_at(until);
    }
    if current != peers {
      pipes.update(&current).await?;
      peers = current;
    }
    match request {
      Some(Request::Enroll { reply, .. }) => {
        let _ = reply.send(Ok(ready.address.clone()));
      }
      Some(Request::Refresh(reply)) => {
        let _ = reply.send(());
      }
      None => {}
    }
  }
}

#[cfg(test)]
mod tests {
  use rcgen::{KeyPair, PKCS_ECDSA_P256_SHA256};

  use super::*;
  use crate::{OfferTarget, Platform};

  #[cfg(unix)]
  fn launch(store: &Store, script: &str) -> Arc<Tailcat> {
    let mut command = Command::new("/bin/sh");
    command.current_dir(store.dir()).args(["-c", script]);
    Tailcat::start_with(store.clone(), "127.0.0.1:3440".parse().unwrap(), Ok(command))
  }

  async fn next(status: &mut watch::Receiver<TailcatStatus>, expected: TailcatStatus) {
    timeout(Duration::from_secs(5), status.changed())
      .await
      .unwrap()
      .unwrap();
    assert_eq!(*status.borrow_and_update(), expected);
  }

  #[tokio::test(start_paused = true)]
  async fn unpair_revokes_credentials_before_the_response_and_drains_only_the_calling_phone() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let pair = |name, peer| {
      let offer = store
        .create_offer(&OfferTarget {
          name: "Studio".to_owned(),
          port: 3440,
          hosts: vec!["studio.local".to_owned()],
        })
        .unwrap();
      let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
      let token = offer.uri.rsplit_once("&t=").unwrap().1;
      let id = store
        .pair(token, name, Platform::Ios, key.public_key_raw())
        .unwrap()
        .device
        .id;
      store.admit_tailcat(&id, peer).unwrap();
      id
    };
    let phone = pair("Phone", [1; 32]);
    let other = pair("Tablet", [2; 32]);
    let active = store.tailcat_peers().unwrap();
    let replies = UnpairReplies::default();
    replies.remove(&store, &phone).unwrap();
    store.remove_device(&other).unwrap();
    let mut stale = active.clone();
    assert!(replies.preserve(&active, &mut stale).is_some());
    assert_eq!(stale, active);
    assert_eq!(store.devices().unwrap(), []);
    assert!(matches!(store.admit_tailcat(&phone, [1; 32]), Ok(Admission::Unpaired)));
    let mut next = store.tailcat_peers().unwrap();
    assert_eq!(next, Vec::<[u8; 32]>::new());
    let deadline = replies.preserve(&active, &mut next).unwrap();
    assert_eq!(next, [[1; 32]]);
    tokio::time::sleep_until(deadline).await;
    let mut revoked = store.tailcat_peers().unwrap();
    assert!(replies.preserve(&next, &mut revoked).is_none());
    assert_eq!(revoked, Vec::<[u8; 32]>::new());
  }

  #[tokio::test]
  async fn missing_helper_fails_without_retrying() {
    let dir = tempfile::tempdir().unwrap();
    let command = Command::new(dir.path().join("missing"));
    let worker = Tailcat::start_with(Store::new(dir.path()), "127.0.0.1:3440".parse().unwrap(), Ok(command));
    let mut status = worker.status.clone();
    next(&mut status, TailcatStatus::Failed).await;
    assert!(status.changed().await.is_err());
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn retries_failed_startup_and_rejects_enrollment_during_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let worker = launch(
      &store,
      r#"
        read -r start
        if [ ! -f attempted ]; then
          : > attempted
          exit 1
        fi
        echo '{"address":"tc-test","region":3}'
        read -r update
      "#,
    );
    let mut status = worker.status.clone();
    next(&mut status, TailcatStatus::Starting).await;
    assert!(matches!(
      Tailcat::enroll(&Arc::downgrade(&worker), "phone".to_owned(), [1; 32]).await,
      Err(Rejection::Unavailable)
    ));
    next(&mut status, TailcatStatus::Ready).await;
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn restarts_after_ready_without_readmitting_removed_phones() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let offer = store
      .create_offer(&OfferTarget {
        name: "Studio".to_owned(),
        port: 3440,
        hosts: vec!["studio.local".to_owned()],
      })
      .unwrap();
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let token = offer.uri.rsplit_once("&t=").unwrap().1;
    let phone = store
      .pair(token, "Jordan's iPhone", Platform::Ios, key.public_key_raw())
      .unwrap()
      .device
      .id;
    let worker = launch(
      &store,
      r#"
        read -r start
        case "$start" in
          *'"peers":[]'*) ;;
          *) exit 1 ;;
        esac
        echo '{"address":"tc-test","region":3}'
        read -r update
        echo ok
        exit 1
      "#,
    );
    let mut status = worker.status.clone();
    let listener = Arc::downgrade(&worker);
    next(&mut status, TailcatStatus::Ready).await;
    assert!(Tailcat::enroll(&listener, phone.clone(), [1; 32]).await.is_ok());
    next(&mut status, TailcatStatus::Starting).await;
    Store::new(dir.path()).unpair(&phone).unwrap();
    next(&mut status, TailcatStatus::Ready).await;
    assert!(matches!(
      Tailcat::enroll(&listener, phone, [1; 32]).await,
      Err(Rejection::Unpaired)
    ));
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn dropping_listener_stops_retries_during_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let worker = launch(&Store::new(dir.path()), "read -r start; exit 1");
    let mut status = worker.status.clone();
    next(&mut status, TailcatStatus::Starting).await;
    drop(worker);
    assert!(timeout(INITIAL_RETRY, status.changed()).await.unwrap().is_err());
  }
}
