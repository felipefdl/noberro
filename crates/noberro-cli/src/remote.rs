//! The paired-device commands: `pair`, `devices`, and the listener `talk` serves while `[remote] enabled`.

use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jiff::tz::TimeZone;
use noberro_remote::{
  AudioSwitch, Listener, ListenerOptions, OfferState, OfferTarget, SpeedError, SpeedSetting, SpeedState, Store,
  computer_name, offer_hosts,
};
use noberro_session::config::{ProviderSettings, Speed};
use noberro_session::{BoxFuture, Config, ConfigError, Session};
use tokio::sync::Mutex;

/// How often `pair` looks for the device.
const PAIR_POLL: Duration = Duration::from_millis(500);

/// Makes a pairing offer, prints its QR code, turns `[remote] enabled` on when it is off, and waits until a device
/// pairs with it or it expires.
pub async fn pair(hosts: &[String]) -> io::Result<()> {
  let mut config = Config::load().map_err(io::Error::other)?;
  let store = Store::default_location()?;
  let wanted: Vec<String> = hosts.iter().chain(&config.remote.hosts).cloned().collect();
  let port = config.remote.bind.port();
  let offer = store
    .create_offer(&OfferTarget {
      name: computer_name(),
      port,
      hosts: offer_hosts(config.remote.bind.ip(), &wanted),
    })
    .map_err(io::Error::other)?;
  let qr = offer.qr().map_err(io::Error::other)?;
  let until = offer.expires_at.to_zoned_datetime(TimeZone::system()).strftime("%H:%M");
  {
    let mut out = io::stdout().lock();
    writeln!(out, "{}", qr.terminal_text())?;
    writeln!(
      out,
      "Scan this code with Noberro on your iPhone. It works once, until {until}."
    )?;
    if !config.remote.enabled {
      config.remote.enabled = true;
      config.save().map_err(io::Error::other)?;
      writeln!(
        out,
        "Turned on paired devices ([remote] enabled) in {}.",
        Config::path().display()
      )?;
    }
    if !listening(port) {
      writeln!(
        out,
        "Nothing listens on port {port} yet: start `noberro talk` or the menu bar app so the device can reach this \
         computer."
      )?;
    }
    out.flush()?;
  }
  loop {
    match store.offer_state(&offer.id).map_err(io::Error::other)? {
      OfferState::Paired { name, .. } => {
        return writeln!(io::stdout().lock(), "Paired with {name}.");
      }
      OfferState::Expired => {
        return Err(io::Error::other(
          "the code expired before a device paired; run `noberro pair` again",
        ));
      }
      OfferState::Pending => {
        tokio::select! {
          () = tokio::time::sleep(PAIR_POLL) => {}
          _ = tokio::signal::ctrl_c() => return Ok(()),
        }
      }
    }
  }
}

/// Whether something accepts connections on `port` on this computer.
fn listening(port: u16) -> bool {
  TcpStream::connect_timeout(
    &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
    Duration::from_millis(300),
  )
  .is_ok()
}

/// Lists the paired devices.
pub fn devices() -> io::Result<()> {
  let devices = Store::default_location()?.devices().map_err(io::Error::other)?;
  let mut out = io::stdout().lock();
  if devices.is_empty() {
    return writeln!(out, "No devices are paired. Pair one with `noberro pair`.");
  }
  for device in devices {
    let paired = device
      .paired_at
      .to_zoned_datetime(TimeZone::system())
      .strftime("%Y-%m-%d");
    writeln!(
      out,
      "{}  ({}, paired {paired})  {}",
      device.name,
      device.platform.label(),
      device.id
    )?;
  }
  Ok(())
}

/// Removes a paired device by id or name.
pub fn remove_device(device: &str) -> io::Result<()> {
  let removed = Store::default_location()?
    .remove_device(device)
    .map_err(io::Error::other)?
    .ok_or_else(|| io::Error::other(format!("no paired device is named {device} or has that id")))?;
  writeln!(
    io::stdout().lock(),
    "Removed {}. It can no longer connect, and a conversation it holds ends within seconds.",
    removed.name
  )
}

/// Serves paired devices in the background, driving `session`, which runs with `config` and whose audio comes from
/// `switch`. A device's change of the speaking speed is saved in the config file and applied to `session`.
pub async fn serve(config: &Config, session: &Session, switch: AudioSwitch) -> io::Result<()> {
  let mut options = ListenerOptions::new(config.remote.bind);
  options.tailcat = config.remote.tailcat;
  options.hosts.clone_from(&config.remote.hosts);
  let speed = TalkSpeed {
    session: session.clone(),
    config: Mutex::new(config.clone()),
    path: Config::path(),
  };
  let listener = Listener::bind(
    Store::default_location()?,
    options,
    Arc::new(session.clone()),
    Arc::new(speed),
    switch,
  )
  .await
  .map_err(io::Error::other)?;
  tracing::info!("paired devices connect on {}", listener.local_addr()?);
  tokio::spawn(listener.serve());
  Ok(())
}

/// The speaking speed of `talk`'s session. A change is saved in the config file, which keeps whatever else it holds,
/// and the session reloads with the settings it started with and the new speed, so edits made to the file since
/// then are not applied along with it.
struct TalkSpeed {
  session: Session,
  /// The settings the session runs with.
  config: Mutex<Config>,
  /// The config file.
  path: PathBuf,
}

impl SpeedSetting for TalkSpeed {
  fn speed(&self) -> BoxFuture<'_, Result<SpeedState, SpeedError>> {
    Box::pin(async { Ok(SpeedState::of(&*self.config.lock().await)) })
  }

  fn set_speed(&self, speed: Speed) -> BoxFuture<'_, Result<SpeedState, SpeedError>> {
    Box::pin(async move {
      let mut config = self.config.lock().await;
      if !SpeedState::of(&config).adjustable {
        return Err(SpeedError::NotAdjustable);
      }
      let (path, provider) = (self.path.clone(), config.provider.clone());
      tokio::task::spawn_blocking(move || save_speed(&path, &provider, speed))
        .await
        .map_err(|error| SpeedError::Failed(error.to_string()))?
        .map_err(|error| SpeedError::Failed(error.to_string()))?;
      let provider = config.provider.clone();
      set_speed(&mut config, &provider, speed);
      // Held until the session has it, so the session ends with the change saved last.
      self.session.reload(config.clone()).await;
      let state = SpeedState::of(&config);
      drop(config);
      Ok(state)
    })
  }
}

/// Sets `provider`'s speed in the config file at `path`, leaving everything else in it as it is.
fn save_speed(path: &Path, provider: &str, speed: Speed) -> Result<(), ConfigError> {
  let mut file = Config::load_from(path)?;
  set_speed(&mut file, provider, speed);
  file.save_to(path)
}

/// Sets `provider`'s speed in `config`, making its settings block from its defaults when there is none.
fn set_speed(config: &mut Config, provider: &str, speed: Speed) {
  config
    .providers
    .entry(provider.to_owned())
    .or_insert_with_key(|id| ProviderSettings::default_for(id))
    .speed = speed;
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_saved_speed_changes_only_that_provider_s_speed_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut file = Config::default();
    "openai".clone_into(&mut file.provider);
    file.instructions = Some("Answer briefly.".to_owned());
    let mut xai = ProviderSettings::default_for("xai");
    "Rex".clone_into(&mut xai.voice);
    file.providers.insert("xai".to_owned(), xai);
    file.save_to(&path).unwrap();

    save_speed(&path, "xai", Speed::new(1.25)).unwrap();
    let mut expected = file.clone();
    expected.providers.get_mut("xai").unwrap().speed = Speed::new(1.25);
    assert_eq!(Config::load_from(&path).unwrap(), expected);

    save_speed(&path, "openai", Speed::new(0.75)).unwrap();
    let openai = &Config::load_from(&path).unwrap().providers["openai"];
    assert_eq!(openai, &{
      let mut defaults = ProviderSettings::default_for("openai");
      defaults.speed = Speed::new(0.75);
      defaults
    });
  }

  #[test]
  fn a_file_that_does_not_parse_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "provider = [").unwrap();
    assert!(save_speed(&path, "xai", Speed::new(1.25)).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "provider = [");
  }
}
