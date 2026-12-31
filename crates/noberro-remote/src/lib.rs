//! Paired devices for Noberro: chat and voice on a phone (with its `CarPlay` scene), watch, or car through the
//! session on this computer, over the LAN, a VPN, or Tailcat. The wire contract is `docs/remote-protocol.md`.
//!
//! - [`Store`]: the private CA, the listener's certificate, the paired devices, and pending pairing offers, in a
//!   folder other processes share.
//! - [`Offer`] and [`QrMatrix`]: the `noberro://pair?...` URI a device scans, and its QR code.
//! - [`Listener`]: TLS 1.3 with ALPN `h2` only, a client certificate optional in the handshake and required per
//!   route; pairing, offers for companion devices, unpairing, the computer's speaking speed, and the `/v1/talk`
//!   chat and voice streams.
//! - [`Conversation`]: the seam the listener drives the session through ([`noberro_session::Session`] implements it).
//! - [`ProfileChoice`]: list assistants and change the active one for the computer and every device.
//! - [`SpeedSetting`]: the seam devices read and change the computer's speaking speed through, which each host
//!   implements over its own settings.
//! - [`AudioSwitch`]: the session's audio opener, the computer's own audio or a device's while it holds voice.

// The gateway's offline tests share the integration suite's TLS client and scripted computer.
#[cfg(all(test, unix))]
extern crate self as noberro_remote;

mod codec;
mod conversation;
mod frame;
mod listener;
mod offer;
mod pki;
mod profiles;
mod speed;
mod store;
mod switch;
mod tailcat;
mod talk;

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;

pub use conversation::Conversation;
pub use listener::{ActiveConversation, Listener, ListenerOptions, RESUME_WINDOW, Route};
pub use offer::{Offer, OfferState, OfferTarget, PROTOCOL, QrMatrix, computer_name, offer_hosts};
pub use profiles::{ProfileChoice, ProfileEntry, ProfileError, ProfileState};
pub use speed::{SpeedError, SpeedSetting, SpeedState};
pub use store::{Device, OFFER_LIFETIME, Pairing, Platform, Store};
pub use switch::AudioSwitch;
pub use tailcat::{PairingCode, TailcatStatus};

/// What can go wrong with pairing data, certificates, or the listener.
#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
  /// A file of the store could not be read or written.
  #[error("{}: {source}", path.display())]
  Io {
    /// The file or folder.
    path: PathBuf,
    /// The failure.
    source: io::Error,
  },
  /// A file of the store holds something unreadable.
  #[error("{0}")]
  Data(String),
  /// A request or a device's key is malformed.
  #[error("{0}")]
  Malformed(String),
  /// A pairing token is wrong, spent, or expired.
  #[error("{0}")]
  Forbidden(String),
  /// This phone cannot register the supplied Tailcat identity.
  #[error("This device cannot use that Tailcat key.")]
  TailcatConflict,
  /// A code that works over cellular could not be issued.
  #[error("Tailcat isn't ready. Try again when it's connected.")]
  TailcatUnavailable,
  /// A name matches several devices.
  #[error("{0}")]
  Ambiguous(String),
  /// A certificate could not be made.
  #[error("certificate: {0}")]
  Certificate(#[from] rcgen::Error),
  /// The TLS setup was refused.
  #[error("TLS: {0}")]
  Tls(#[from] rustls::Error),
  /// Random bytes or a time could not be had.
  #[error("{0}")]
  Crypto(String),
  /// The QR code could not be made.
  #[error("QR code: {0}")]
  Qr(String),
  /// The listener could not listen.
  #[error("could not listen on {address}: {source}")]
  Listen {
    /// Where.
    address: SocketAddr,
    /// The failure.
    source: io::Error,
  },
}
