//! Forward admitted Tailcat streams to one local listener, without terminating its TLS.

#[rustversion::not(stable)]
compile_error!("Build Tailcat with stable Rust (RUSTSEC-2026-0620).");

use std::collections::BTreeSet;
use std::io::IsTerminal;
use std::net::{IpAddr, SocketAddr};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use tailcat_rust::{Admission, Identity, PeerKey, Server, ServerConfig, Stream, TcpBufferSize};
use tokio::io::{self, AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::runtime::Builder;
use tokio::task::JoinSet;
use tokio::time::{MissedTickBehavior, interval, timeout};
use zeroize::{ZeroizeOnDrop, Zeroizing};

const COMMAND_LIMIT: u64 = 1024 * 1024;
const SHUTDOWN: Duration = Duration::from_secs(1);
const NETWORK_CHECK: Duration = Duration::from_secs(5);
type Peers = BTreeSet<PeerKey>;

#[derive(Deserialize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
struct Start {
  #[zeroize(skip)]
  target: SocketAddr,
  key: [u8; 32],
  psk: [u8; 32],
  region: i64,
  peers: Vec<[u8; 32]>,
}

// This form can only create a fresh, PSK-protected endpoint. It cannot reuse the
// permanent server identity or change admission on the paired-device endpoint.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pairing {
  target: SocketAddr,
  pairing_port: u16,
}

struct Endpoint {
  target: SocketAddr,
  port: u16,
  config: ServerConfig,
  peers: Peers,
}

#[derive(Serialize, ZeroizeOnDrop)]
struct Ready {
  address: String,
  region: i64,
}

fn main() -> ExitCode {
  // Diagnostics from parsers or dependencies could include secrets. The parent observes only exit status and replies.
  std::panic::set_hook(Box::new(|_| std::process::abort()));
  if std::io::stdin().is_terminal() || std::io::stdout().is_terminal() {
    return ExitCode::FAILURE;
  }
  let Ok(runtime) = Builder::new_current_thread().enable_all().build() else {
    return ExitCode::FAILURE;
  };
  let result = runtime.block_on(run());
  // Tokio's stdin reader can still be blocked in a synchronous pipe read if the server failed first.
  runtime.shutdown_timeout(SHUTDOWN);
  if result.is_ok() {
    ExitCode::SUCCESS
  } else {
    ExitCode::FAILURE
  }
}

async fn command(input: &mut (impl AsyncBufRead + Unpin)) -> Result<Option<Zeroizing<Vec<u8>>>> {
  let mut bytes = Zeroizing::new(Vec::new());
  if input.take(COMMAND_LIMIT).read_until(b'\n', &mut bytes).await? == 0 {
    return Ok(None);
  }
  ensure!(bytes.last() == Some(&b'\n'), "incomplete or oversized command");
  Ok(Some(bytes))
}

fn admission(keys: &[[u8; 32]]) -> Result<Peers> {
  let peers = keys
    .iter()
    .copied()
    .map(PeerKey::from_bytes)
    .collect::<tailcat_rust::Result<Peers>>()?;
  ensure!(peers.len() == keys.len(), "duplicate peer");
  Ok(peers)
}

fn configure(bytes: &[u8]) -> Result<Endpoint> {
  ensure!(
    bytes.trim_ascii_start().first() == Some(&b'{'),
    "expected startup object"
  );
  if let Ok(pairing) = serde_json::from_slice::<Pairing>(bytes) {
    ensure!(
      pairing.target.ip().is_loopback() && pairing.target.port() != 0 && pairing.pairing_port != 0,
      "invalid pairing endpoint"
    );
    return Ok(Endpoint {
      target: pairing.target,
      port: pairing.pairing_port,
      config: ServerConfig {
        admission: Admission::Any,
        block_local_probes: true,
        tcp_buffer_size: TcpBufferSize::KiB128,
        ..ServerConfig::default()
      },
      peers: Peers::new(),
    });
  }
  let start: Start = serde_json::from_slice(bytes)?;
  let ip = start.target.ip().to_canonical();
  ensure!(start.target.port() != 0 && !ip.is_unspecified(), "invalid target");
  ensure!(
    ip.is_loopback() || if_addrs::get_if_addrs()?.iter().any(|iface| iface.ip() == ip),
    "nonlocal target"
  );
  ensure!(start.region >= 0 && start.psk != [0; 32], "invalid startup state");
  let peers = admission(&start.peers)?;
  let config = ServerConfig {
    key: Some(Identity::from_secret(start.key)?),
    preshared_key: Some(start.psk.into()),
    region_id: start.region,
    admission: Admission::Only(peers.clone()),
    block_local_probes: true,
    tcp_buffer_size: TcpBufferSize::KiB128,
    ..ServerConfig::default()
  };
  Ok(Endpoint {
    target: start.target,
    port: start.target.port(),
    config,
    peers,
  })
}

async fn run() -> Result<()> {
  rustls::crypto::aws_lc_rs::default_provider()
    .install_default()
    .map_err(|_| anyhow::anyhow!("crypto provider"))?;
  let mut input = BufReader::new(io::stdin());
  let Endpoint {
    target,
    port,
    config,
    peers,
  } = configure(&command(&mut input).await?.context("missing startup command")?)?;
  // Relay discovery can outlive the parent. No further commands are valid until the ready reply.
  let server = tokio::select! {
    result = Server::start(config) => result?,
    pending = input.fill_buf() => {
      ensure!(pending?.is_empty(), "unexpected command before ready");
      return Ok(());
    }
  };
  let result = serve(&server, target, port, peers, &mut input).await;
  timeout(SHUTDOWN, server.close()).await?.map_err(Into::into).and(result)
}

async fn announce(server: &Server) -> Result<()> {
  let address = server.address();
  ensure!(
    address.has_psk() && address.embedded_region().is_none(),
    "invalid invitation"
  );
  let ready = Ready {
    region: address.region_id().context("missing region")?,
    address: address.encode(),
  };
  let mut line = Zeroizing::new(serde_json::to_vec(&ready)?);
  line.push(b'\n');
  let mut output = io::stdout();
  output.write_all(&line).await?;
  output.flush().await?;
  Ok(())
}

async fn serve(
  server: &Server,
  target: SocketAddr,
  port: u16,
  peers: Peers,
  input: &mut (impl AsyncBufRead + Unpin),
) -> Result<()> {
  let incoming = bridge(server.listen(port).await?, target);
  announce(server).await?;
  tokio::select! {
    result = update_peers(server, peers, input) => result,
    result = watch_network(server) => result,
    result = incoming => result,
  }
}

fn addresses() -> io::Result<BTreeSet<(Option<u32>, IpAddr)>> {
  Ok(
    if_addrs::get_if_addrs()?
      .into_iter()
      .filter(|iface| !iface.is_loopback() && iface.oper_status != if_addrs::IfOperStatus::Down)
      .map(|iface| (iface.index, iface.ip()))
      .filter(|(_, ip)| match ip {
        IpAddr::V4(ip) => !ip.is_link_local(),
        IpAddr::V6(ip) => !ip.is_unicast_link_local(),
      })
      .collect(),
  )
}

async fn watch_network(server: &Server) -> Result<()> {
  let mut previous = None;
  let mut last = SystemTime::now();
  let mut ticks = interval(NETWORK_CHECK);
  ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
  loop {
    ticks.tick().await;
    // The monotonic clock can stop in sleep. A wake can invalidate routes even on the same Wi-Fi.
    let now = SystemTime::now();
    let woke = now
      .duration_since(last)
      .is_ok_and(|elapsed| elapsed > NETWORK_CHECK * 2);
    last = now;
    let changed = tokio::task::spawn_blocking(addresses).await?.is_ok_and(|current| {
      let changed = previous.as_ref().is_some_and(|old| *old != current);
      previous = Some(current);
      changed
    });
    if woke || changed {
      server.network_changed().await?;
    }
  }
}

async fn bridge(mut listener: tailcat_rust::Listener, target: SocketAddr) -> Result<()> {
  let mut streams = JoinSet::new();
  loop {
    tokio::select! {
      stream = listener.accept() => {
        streams.spawn(forward(stream?, target));
      }
      // A failed local connection or a revoked stream ends only that copy, not the listener.
      Some(result) = streams.join_next(), if !streams.is_empty() => { drop(result?); }
    }
  }
}

async fn update_peers(server: &Server, mut peers: Peers, input: &mut (impl AsyncBufRead + Unpin)) -> Result<()> {
  let mut output = io::stdout();
  while let Some(line) = command(input).await? {
    let next = admission(&serde_json::from_slice::<Vec<_>>(&line)?)?;
    // Revoke also invalidates existing streams and queued accepts before it returns.
    for &peer in peers.difference(&next) {
      server.revoke(peer).await?;
    }
    for &peer in next.difference(&peers) {
      server.allow(peer).await?;
    }
    peers = next;
    output.write_all(b"ok\n").await?;
    output.flush().await?;
  }
  Ok(())
}

async fn forward(mut stream: Stream, target: SocketAddr) -> io::Result<()> {
  let mut tcp = timeout(Duration::from_secs(3), TcpStream::connect(target)).await??;
  tcp.set_nodelay(true)?;
  io::copy_bidirectional(&mut stream, &mut tcp).await?;
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn only_complete_bounded_commands_are_applied() -> Result<()> {
    let mut input = b"[]\n[]".as_slice();
    assert!(command(&mut input).await?.is_some());
    assert!(command(&mut input).await.is_err());
    assert!(command(&mut input).await?.is_none());
    let mut oversized = io::repeat(b' ').take(COMMAND_LIMIT).chain(b"[]\n".as_slice());
    assert!(command(&mut BufReader::new(&mut oversized)).await.is_err());
    Ok(())
  }

  #[test]
  fn invalid_or_ambiguous_admission_fails_closed() {
    assert!(admission(&[[0; 32]]).is_err());
    assert!(admission(&[[1; 32]; 2]).is_err());
  }

  #[test]
  fn pairing_uses_a_fresh_identity_and_only_a_loopback_destination() -> Result<()> {
    let start = |target, port| serde_json::json!({ "target": target, "pairing_port": port });
    let mut pairing = start("127.0.0.1:41200", 3440);
    let endpoint = configure(&serde_json::to_vec(&pairing)?)?;
    assert_eq!(endpoint.port, 3440);
    assert_eq!(endpoint.target.port(), 41200);
    assert!(endpoint.config.key.is_none());
    assert!(endpoint.config.preshared_key.is_none() && !endpoint.config.disable_preshared_key);
    assert!(matches!(endpoint.config.admission, Admission::Any));
    pairing["key"] = serde_json::json!(([1; 32]));
    assert!(configure(&serde_json::to_vec(&pairing)?).is_err());
    for invalid in [
      start("192.0.2.1:41200", 3440),
      start("127.0.0.1:0", 3440),
      start("127.0.0.1:41200", 0),
    ] {
      assert!(configure(&serde_json::to_vec(&invalid)?).is_err());
    }
    Ok(())
  }

  #[test]
  fn only_a_fixed_local_target_can_start_with_no_peers() -> Result<()> {
    let request = |target: &str| {
      serde_json::json!({
        "target": target, "key": ([1; 32]), "psk": ([2; 32]), "peers": [], "region": 0
      })
    };
    let Endpoint { config, .. } = configure(&serde_json::to_vec(&request("127.0.0.1:3440"))?)?;
    assert!(matches!(config.admission, Admission::Only(keys) if keys.is_empty()));
    for target in ["127.0.0.1:0", "0.0.0.0:3440", "192.0.2.1:3440"] {
      assert!(configure(&serde_json::to_vec(&request(target))?).is_err());
    }
    Ok(())
  }
}
