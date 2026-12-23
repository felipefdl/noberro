//! Pairing offers: the `noberro://pair?...` URI a device scans, where it can reach this computer, and its QR code.

use std::net::IpAddr;

use jiff::Timestamp;
use qrcode::render::unicode::Dense1x2;
use qrcode::{Color, QrCode};

use crate::RemoteError;

/// The protocol version offers and hellos carry.
pub const PROTOCOL: u32 = 3;

/// What an offer points a device at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferTarget {
  /// The computer's name, for display ([`computer_name`]).
  pub name: String,
  /// The listener's port.
  pub port: u16,
  /// Addresses and host names in the order to try ([`offer_hosts`]).
  pub hosts: Vec<String>,
}

/// A pairing offer. Its URI carries a one-time token: never log it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
  /// Names the offer in the store, to ask whether a device paired with it ([`crate::Store::offer_state`]).
  pub id: String,
  /// `noberro://pair?...`, for a QR code.
  pub uri: String,
  /// When the token stops working.
  pub expires_at: Timestamp,
}

impl Offer {
  /// The offer's QR code.
  pub fn qr(&self) -> Result<QrMatrix, RemoteError> {
    QrMatrix::new(&self.uri)
  }
}

/// Where an offer stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferState {
  /// Waiting for a device.
  Pending,
  /// A device paired with it.
  Paired {
    /// The device's id.
    device_id: String,
    /// The device's name.
    name: String,
  },
  /// It expired unused (or is unknown).
  Expired,
}

/// A QR code as modules, for drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
  /// Modules per side, without a quiet zone (draw at least four light modules around it).
  pub size: usize,
  /// Row-major, `size * size` entries; `true` is a dark module.
  pub modules: Vec<bool>,
  terminal: String,
}

impl QrMatrix {
  /// The QR code of `text`.
  pub fn new(text: &str) -> Result<Self, RemoteError> {
    let code = QrCode::new(text.as_bytes()).map_err(|error| RemoteError::Qr(error.to_string()))?;
    // For a terminal with a dark background: light modules drawn, dark ones left as background.
    let terminal = code
      .render::<Dense1x2>()
      .dark_color(Dense1x2::Light)
      .light_color(Dense1x2::Dark)
      .quiet_zone(true)
      .build();
    Ok(Self {
      size: code.width(),
      modules: code.to_colors().into_iter().map(|color| color == Color::Dark).collect(),
      terminal,
    })
  }

  /// Whether the module at `x` (column) and `y` (row) is dark; outside the code is light.
  pub fn dark(&self, x: usize, y: usize) -> bool {
    x < self.size
      && y
        .checked_mul(self.size)
        .and_then(|row| self.modules.get(row + x))
        .copied()
        == Some(true)
  }

  /// The code as text for a terminal with a dark background: two rows of modules per line in half blocks, with a
  /// quiet zone.
  pub fn terminal_text(&self) -> &str {
    &self.terminal
  }
}

/// The name an offer shows: the first label of this computer's host name.
pub fn computer_name() -> String {
  let name = host_label();
  if name.is_empty() { "Noberro".to_owned() } else { name }
}

/// The first label of the host name: `studio` of `studio.local` or of `studio.example.lan`.
fn host_label() -> String {
  let host = gethostname::gethostname().to_string_lossy().into_owned();
  host.split('.').next().unwrap_or_default().trim().to_owned()
}

/// Where an offer says to find a listener bound to `bind`, in order: only addresses it answers on.
///
/// First `extra` (the `[remote] hosts` config and any given at the command line). Then, for a listener on every
/// interface (`0.0.0.0` or `::`), this computer's IPv4 addresses that are not loopback or link-local and its `.local`
/// name (the first label of its host name, as multicast DNS answers it); for a listener on one address, that address
/// alone. Duplicates keep their first place.
pub fn offer_hosts(bind: IpAddr, extra: &[String]) -> Vec<String> {
  let mut hosts: Vec<String> = Vec::new();
  let mut add = |host: String| {
    let host = host.trim().to_owned();
    if !host.is_empty() && !hosts.iter().any(|known| known.eq_ignore_ascii_case(&host)) {
      hosts.push(host);
    }
  };
  for host in extra {
    add(host.clone());
  }
  if !bind.is_unspecified() {
    add(bind.to_string());
    return hosts;
  }
  for interface in if_addrs::get_if_addrs().unwrap_or_default() {
    if let IpAddr::V4(address) = interface.ip()
      && !address.is_loopback()
      && !address.is_link_local()
      && !address.is_unspecified()
    {
      add(address.to_string());
    }
  }
  let label = host_label();
  if !label.is_empty() {
    add(format!("{label}.local"));
  }
  hosts
}

/// The offer URI. `ca` and `token` are already base64url.
pub fn uri(target: &OfferTarget, ca: &str, token: &str) -> String {
  let mut uri = format!(
    "noberro://pair?v={PROTOCOL}&n={}&p={}",
    encode(&target.name),
    target.port
  );
  for host in &target.hosts {
    uri.push_str("&h=");
    uri.push_str(&encode(host));
  }
  uri.push_str("&ca=");
  uri.push_str(ca);
  uri.push_str("&t=");
  uri.push_str(token);
  uri
}

/// Percent-encodes a query value: unreserved characters stay, every other byte is `%XX`.
pub fn encode(value: &str) -> String {
  const HEX: &[u8; 16] = b"0123456789ABCDEF";
  let mut out = String::with_capacity(value.len());
  for byte in value.bytes() {
    if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
      out.push(char::from(byte));
    } else {
      out.push('%');
      for nibble in [byte >> 4, byte & 0x0f] {
        if let Some(&digit) = HEX.get(usize::from(nibble)) {
          out.push(char::from(digit));
        }
      }
    }
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_uri_lists_hosts_in_order_and_encodes_the_name() {
    let target = OfferTarget {
      name: "Jordan's Studio".to_owned(),
      port: 3440,
      hosts: vec!["192.168.1.20".to_owned(), "studio.local".to_owned()],
    };
    assert_eq!(
      uri(&target, "Q0E", "VE9L"),
      "noberro://pair?v=3&n=Jordan%27s%20Studio&p=3440&h=192.168.1.20&h=studio.local&ca=Q0E&t=VE9L"
    );
  }

  #[test]
  fn extra_hosts_come_first_without_duplicates() {
    let hosts = offer_hosts(
      IpAddr::from([0, 0, 0, 0]),
      &[
        "studio.tail1234.ts.net".to_owned(),
        " ".to_owned(),
        "STUDIO.tail1234.ts.net".to_owned(),
      ],
    );
    assert_eq!(hosts.first().map(String::as_str), Some("studio.tail1234.ts.net"));
    assert_eq!(hosts.iter().filter(|host| host.contains("ts.net")).count(), 1);
    assert!(hosts.iter().all(|host| host != "127.0.0.1" && !host.is_empty()));
  }

  #[test]
  fn a_listener_on_one_address_is_offered_on_that_address_alone() {
    let bind = IpAddr::from([127, 0, 0, 1]);
    assert_eq!(offer_hosts(bind, &[]), ["127.0.0.1"]);
    assert_eq!(
      offer_hosts(bind, &["studio.tail1234.ts.net".to_owned(), "127.0.0.1".to_owned()]),
      ["studio.tail1234.ts.net", "127.0.0.1"]
    );
  }

  #[test]
  fn a_qr_matrix_is_square_and_has_finder_patterns() {
    let qr = QrMatrix::new("noberro://pair?v=3").unwrap();
    assert_eq!(qr.modules.len(), qr.size * qr.size);
    // The top-left finder pattern: a dark 7x7 ring.
    assert!(qr.dark(0, 0) && qr.dark(6, 0) && qr.dark(0, 6) && !qr.dark(1, 1) && qr.dark(3, 3));
    assert!(!qr.dark(qr.size, 0));
    assert!(qr.terminal_text().lines().count() > qr.size / 2);
  }
}
