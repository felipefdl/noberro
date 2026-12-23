//! What the computer keeps about paired devices, in one folder (`<config>/noberro/remote/` by default): the CA and
//! the listener's key and certificate, the paired devices, and the pending pairing offers (a hash of each token, never
//! the token). Every file is private to its owner where the system has file modes, written atomically, and read on
//! every use, so other processes (`noberro pair`, the menu bar app) work against a running listener.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::RemoteError;
use crate::apns::DeviceToken;
use crate::offer::{Offer, OfferState, OfferTarget, uri};
use crate::pki;

/// How long an offer's token works.
pub const OFFER_LIFETIME: SignedDuration = SignedDuration::from_mins(5);
/// Random bytes in a pairing token.
const TOKEN_BYTES: usize = 32;

const CA_CERT: &str = "ca.der";
const CA_KEY: &str = "ca.key";
const LISTENER_CERT: &str = "listener.der";
const LISTENER_KEY: &str = "listener.key";
const LISTENER_META: &str = "listener.json";
const DEVICES: &str = "devices.json";
const OFFERS: &str = "offers.json";
const TAILCAT: &str = "tailcat.json";
const LOCK: &str = "lock";

/// A device's platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
  /// iPhone (and its `CarPlay` scene).
  Ios,
  /// Apple Watch.
  Watchos,
}

impl Platform {
  /// The name a person reads.
  pub const fn label(self) -> &'static str {
    match self {
      Self::Ios => "iPhone",
      Self::Watchos => "Apple Watch",
    }
  }
}

/// A paired device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
  /// Its id, the common name of its certificate.
  pub id: String,
  /// The name it gave, such as "Jordan's iPhone".
  pub name: String,
  /// What it is.
  pub platform: Platform,
  /// SHA-256 of its certificate (DER), base64url without padding: how it is recognized.
  pub certificate_sha256: String,
  /// When it paired.
  pub paired_at: Timestamp,
}

/// What a successful pairing hands back to the device.
#[derive(Debug, Clone)]
pub struct Pairing {
  /// The new device.
  pub device: Device,
  /// Its client certificate, DER.
  pub certificate: Vec<u8>,
  /// The CA certificate, DER.
  pub ca: Vec<u8>,
}

/// The listener's TLS identity and the CA it trusts devices under.
pub struct Identity {
  pub ca_cert: Vec<u8>,
  pub cert: Vec<u8>,
  pub key: Vec<u8>,
}

pub type TailcatPeers = BTreeMap<String, [u8; 32]>;

#[derive(Default, Serialize, Deserialize)]
struct Pairings {
  devices: Vec<Device>,
  // Keep admission and unpairing in the same atomic write, outside the public Device record.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  tailcat: TailcatPeers,
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  notifications: BTreeMap<String, DeviceToken>,
}

impl Pairings {
  fn paired_phone(&self, id: &str) -> bool {
    self
      .devices
      .iter()
      .any(|phone| phone.id == id && phone.platform == Platform::Ios)
  }

  fn can_admit(&self, device: &Device, key: &[u8; 32]) -> bool {
    device.platform == Platform::Ios
      && *key != [0; 32]
      && !self
        .tailcat
        .iter()
        .any(|(other, value)| other != &device.id && value == key)
  }
}

/// A direct connection may redeem any eligible offer. A bootstrap connection is bound to its own offer.
pub struct TailcatGrant<'a> {
  pub key: [u8; 32],
  pub offer_id: Option<&'a str>,
}

#[derive(Serialize, Deserialize)]
pub struct TailcatIdentity {
  pub key: [u8; 32],
  pub psk: [u8; 32],
  pub region: i64,
}

pub enum Admission {
  Accepted(TailcatPeers),
  Unpaired,
  Conflict,
}

#[derive(Default, Serialize, Deserialize)]
struct Offers {
  offers: Vec<StoredOffer>,
}

#[derive(Serialize, Deserialize)]
struct StoredOffer {
  id: String,
  /// SHA-256 of the token, base64url.
  token_sha256: String,
  expires_at: Timestamp,
  #[serde(default)]
  tailcat: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  paired: Option<PairedWith>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PairedWith {
  device_id: String,
  name: String,
}

#[derive(Serialize, Deserialize)]
struct ListenerMeta {
  not_after: Timestamp,
  /// The CA that signed it, so a new CA gets a new listener certificate.
  ca_sha256: String,
}

/// The folder of paired devices, the CA, and pending offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
  dir: PathBuf,
}

impl Store {
  /// The store in `dir`, created on first use.
  pub fn new(dir: impl Into<PathBuf>) -> Self {
    Self { dir: dir.into() }
  }

  /// `<config>/noberro/remote` in the per-user configuration folder.
  pub fn default_location() -> io::Result<Self> {
    let config = dirs::config_dir().ok_or_else(|| {
      io::Error::new(
        io::ErrorKind::NotFound,
        "this system has no per-user configuration folder",
      )
    })?;
    Ok(Self::new(config.join("noberro").join("remote")))
  }

  /// The folder.
  pub fn dir(&self) -> &Path {
    &self.dir
  }

  /// The paired devices, oldest first.
  pub fn devices(&self) -> Result<Vec<Device>, RemoteError> {
    Ok(self.read::<Pairings>(DEVICES)?.devices)
  }

  /// The paired device whose certificate hashes to `fingerprint`.
  pub fn device_by_fingerprint(&self, fingerprint: &[u8; 32]) -> Result<Option<Device>, RemoteError> {
    let wanted = URL_SAFE_NO_PAD.encode(fingerprint);
    Ok(
      self
        .devices()?
        .into_iter()
        .find(|device| device.certificate_sha256 == wanted),
    )
  }

  /// Removes the device with id `id_or_name`, or else the one named so (ignoring case); `None` when there is none.
  /// A name that several devices share removes none and says so.
  pub fn remove_device(&self, id_or_name: &str) -> Result<Option<Device>, RemoteError> {
    self.remove(id_or_name, true)
  }

  /// A request from a device may only remove its own id, never a matching name after concurrent removal.
  pub(crate) fn unpair(&self, id: &str) -> Result<(), RemoteError> {
    self.remove(id, false).map(|_| ())
  }

  fn remove(&self, id_or_name: &str, by_name: bool) -> Result<Option<Device>, RemoteError> {
    self.locked(|| {
      let mut devices = self.read::<Pairings>(DEVICES)?;
      let index = if let Some(index) = devices.devices.iter().position(|device| device.id == id_or_name) {
        index
      } else if !by_name {
        return Ok(None);
      } else {
        let named: Vec<usize> = devices
          .devices
          .iter()
          .enumerate()
          .filter(|(_, device)| device.name.eq_ignore_ascii_case(id_or_name.trim()))
          .map(|(index, _)| index)
          .collect();
        match named.as_slice() {
          [] => return Ok(None),
          [index] => *index,
          _ => {
            return Err(RemoteError::Ambiguous(format!(
              "{} devices are named {id_or_name}; remove one by its id",
              named.len()
            )));
          }
        }
      };
      let removed = devices.devices.remove(index);
      devices.tailcat.remove(&removed.id);
      devices.notifications.remove(&removed.id);
      self.write(DEVICES, &devices)?;
      tracing::info!(device = %removed.id, "device removed");
      Ok(Some(removed))
    })
  }

  pub(crate) fn tailcat_identity(&self) -> Result<TailcatIdentity, RemoteError> {
    self.locked(|| {
      if let Some(identity) = self.read_optional(TAILCAT)? {
        return Ok(identity);
      }
      let identity = TailcatIdentity {
        key: random_bytes()?,
        psk: random_bytes()?,
        region: 0,
      };
      self.write(TAILCAT, &identity)?;
      Ok(identity)
    })
  }

  pub(crate) fn save_tailcat_region(&self, identity: &TailcatIdentity, region: i64) -> Result<(), RemoteError> {
    self.locked(|| {
      let Some(mut current) = self.read_optional::<TailcatIdentity>(TAILCAT)? else {
        return Err(RemoteError::Data("Tailcat identity missing".to_owned()));
      };
      if current.key != identity.key || current.psk != identity.psk || (current.region != 0 && current.region != region)
      {
        return Err(RemoteError::Data("Tailcat identity or region changed".to_owned()));
      }
      if current.region == 0 {
        current.region = region;
        self.write(TAILCAT, &current)?;
      }
      Ok(())
    })
  }

  pub(crate) fn notification_devices(&self) -> Result<Vec<String>, RemoteError> {
    Ok(self.read::<Pairings>(DEVICES)?.notifications.into_keys().collect())
  }

  /// Recheck the pairing and registration together immediately before a send.
  pub(crate) fn notification_token(&self, id: &str) -> Result<Option<DeviceToken>, RemoteError> {
    let mut devices = self.read::<Pairings>(DEVICES)?;
    if !devices.paired_phone(id) {
      return Ok(None);
    }
    Ok(devices.notifications.remove(id))
  }

  pub(crate) fn set_notification_token(&self, id: &str, token: Option<DeviceToken>) -> Result<bool, RemoteError> {
    self.locked(|| {
      let mut devices = self.read::<Pairings>(DEVICES)?;
      if !devices.paired_phone(id) {
        return Ok(false);
      }
      if devices.notifications.get(id) != token.as_ref() {
        if let Some(token) = token {
          devices.notifications.insert(id.to_owned(), token);
        } else {
          devices.notifications.remove(id);
        }
        self.write(DEVICES, &devices)?;
      }
      Ok(true)
    })
  }

  /// A phone may have replaced its token while the request to Apple was in flight.
  pub(crate) fn retire_notification_token(&self, id: &str, rejected: &DeviceToken) -> Result<(), RemoteError> {
    self.locked(|| {
      let mut devices = self.read::<Pairings>(DEVICES)?;
      if devices.notifications.get(id) == Some(rejected) {
        devices.notifications.remove(id);
        self.write(DEVICES, &devices)?;
      }
      Ok(())
    })
  }

  pub(crate) fn tailcat_peers(&self) -> Result<TailcatPeers, RemoteError> {
    Ok(self.read::<Pairings>(DEVICES)?.tailcat)
  }

  pub(crate) fn admit_tailcat(&self, id: &str, key: [u8; 32]) -> Result<Admission, RemoteError> {
    self.locked(|| {
      let mut devices = self.read::<Pairings>(DEVICES)?;
      let Some(device) = devices.devices.iter().find(|device| device.id == id) else {
        return Ok(Admission::Unpaired);
      };
      if !devices.can_admit(device, &key) {
        return Ok(Admission::Conflict);
      }
      if devices.tailcat.get(id) != Some(&key) {
        devices.tailcat.insert(id.to_owned(), key);
        self.write(DEVICES, &devices)?;
      }
      Ok(Admission::Accepted(devices.tailcat))
    })
  }

  /// SHA-256 of the CA certificate, base64url without padding: an offer's `ca`. Creates the CA on first use.
  pub fn ca_fingerprint(&self) -> Result<String, RemoteError> {
    self.locked(|| {
      let (cert, _) = self.ca()?;
      Ok(URL_SAFE_NO_PAD.encode(pki::fingerprint(&cert)))
    })
  }

  /// Makes a pairing offer for `target`, good for [`OFFER_LIFETIME`].
  pub fn create_offer(&self, target: &OfferTarget) -> Result<Offer, RemoteError> {
    self.issue_offer(target, false)
  }

  pub(crate) fn create_tailcat_offer(&self, target: &OfferTarget) -> Result<Offer, RemoteError> {
    self.issue_offer(target, true)
  }

  fn issue_offer(&self, target: &OfferTarget, tailcat: bool) -> Result<Offer, RemoteError> {
    self.locked(|| {
      let (ca, _) = self.ca()?;
      let token = URL_SAFE_NO_PAD.encode(random_bytes::<TOKEN_BYTES>()?);
      let expires_at = Timestamp::now()
        .checked_add(OFFER_LIFETIME)
        .map_err(|error| RemoteError::Crypto(error.to_string()))?;
      let id = uuid::Uuid::new_v4().to_string();
      let mut offers = self.offers()?;
      offers.offers.push(StoredOffer {
        id: id.clone(),
        token_sha256: token_hash(&token),
        expires_at,
        tailcat,
        paired: None,
      });
      self.write(OFFERS, &offers)?;
      Ok(Offer {
        id,
        uri: uri(target, &URL_SAFE_NO_PAD.encode(pki::fingerprint(&ca)), &token),
        expires_at,
      })
    })
  }

  /// Closing a bootstrap early invalidates its token on both paths, but never removes a completed pairing.
  pub(crate) fn revoke_offer(&self, id: &str) -> Result<(), RemoteError> {
    self.locked(|| {
      let mut offers = self.read::<Offers>(OFFERS)?;
      if let Some(index) = offers
        .offers
        .iter()
        .position(|offer| offer.id == id && offer.paired.is_none())
      {
        offers.offers.swap_remove(index);
        self.write(OFFERS, &offers)?;
      }
      Ok(())
    })
  }

  /// Whether a device paired with the offer `id`.
  pub fn offer_state(&self, id: &str) -> Result<OfferState, RemoteError> {
    let offers = self.read::<Offers>(OFFERS)?;
    let now = Timestamp::now();
    Ok(match offers.offers.iter().find(|offer| offer.id == id) {
      Some(StoredOffer {
        paired: Some(paired), ..
      }) => OfferState::Paired {
        device_id: paired.device_id.clone(),
        name: paired.name.clone(),
      },
      Some(offer) if offer.expires_at > now => OfferState::Pending,
      _ => OfferState::Expired,
    })
  }

  /// Pairs a device with the token of a pending offer, which it spends; `point` is the device's public key as an
  /// uncompressed P-256 point. A wrong, spent, or expired token is [`RemoteError::Forbidden`]; a malformed key or
  /// name is [`RemoteError::Malformed`] and spends nothing.
  pub fn pair(&self, token: &str, name: &str, platform: Platform, point: &[u8]) -> Result<Pairing, RemoteError> {
    self.register(token, name, platform, point, None)
  }

  pub(crate) fn register(
    &self,
    token: &str,
    name: &str,
    platform: Platform,
    point: &[u8],
    tailcat: Option<TailcatGrant<'_>>,
  ) -> Result<Pairing, RemoteError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 {
      return Err(RemoteError::Malformed("name must be 1 to 100 characters".to_owned()));
    }
    self.locked(|| {
      let mut offers = self.offers()?;
      let hash = token_hash(token);
      let now = Timestamp::now();
      let Some(offer) = offers.offers.iter_mut().find(|offer| {
        offer.token_sha256 == hash
          && offer.paired.is_none()
          && offer.expires_at > now
          && tailcat
            .as_ref()
            .is_none_or(|grant| offer.tailcat && grant.offer_id.is_none_or(|expected| expected == offer.id))
      }) else {
        return Err(RemoteError::Forbidden(
          "This pairing code is wrong, already used, or expired. Make a new one on the computer.".to_owned(),
        ));
      };
      let (ca, ca_key) = self.ca()?;
      let id = uuid::Uuid::new_v4().to_string();
      let certificate = pki::device_certificate(&ca_key, &id, point)?;
      let device = Device {
        id: id.clone(),
        name: name.to_owned(),
        platform,
        certificate_sha256: URL_SAFE_NO_PAD.encode(pki::fingerprint(&certificate)),
        paired_at: now,
      };
      let mut devices = self.read::<Pairings>(DEVICES)?;
      if let Some(grant) = tailcat {
        if !devices.can_admit(&device, &grant.key) {
          return Err(RemoteError::TailcatConflict);
        }
        devices.tailcat.insert(id.clone(), grant.key);
      }
      offer.paired = Some(PairedWith {
        device_id: id,
        name: device.name.clone(),
      });
      devices.devices.push(device.clone());
      // Fail closed: a write failure must not admit a peer while its offer is still redeemable.
      self.write(OFFERS, &offers)?;
      self.write(DEVICES, &devices)?;
      tracing::info!(device = %device.id, platform = ?platform, "device paired");
      Ok(Pairing {
        device,
        certificate,
        ca,
      })
    })
  }

  /// The listener's identity: the CA, made on first use, and the listener's certificate, made on first use and
  /// again when it has under 30 days left or another CA signed it.
  pub fn identity(&self) -> Result<Identity, RemoteError> {
    self.locked(|| {
      let (ca_cert, ca_key) = self.ca()?;
      let ca_sha256 = URL_SAFE_NO_PAD.encode(pki::fingerprint(&ca_cert));
      let renew_at = Timestamp::now()
        .checked_add(SignedDuration::from_hours(pki::RENEW_DAYS * 24))
        .map_err(|error| RemoteError::Crypto(error.to_string()))?;
      let current = match (
        self.read_optional::<ListenerMeta>(LISTENER_META)?,
        self.read_bytes(LISTENER_CERT)?,
        self.read_bytes(LISTENER_KEY)?,
      ) {
        (Some(meta), Some(cert), Some(key)) if meta.ca_sha256 == ca_sha256 && meta.not_after > renew_at => {
          Some((cert, key))
        }
        _ => None,
      };
      let (cert, key) = if let Some(identity) = current {
        identity
      } else {
        let issued = pki::new_listener(&ca_key)?;
        self.write_bytes(LISTENER_KEY, &issued.key)?;
        self.write_bytes(LISTENER_CERT, &issued.cert)?;
        let not_after = Timestamp::from_second(issued.not_after.unix_timestamp())
          .map_err(|error| RemoteError::Crypto(error.to_string()))?;
        self.write(LISTENER_META, &ListenerMeta { not_after, ca_sha256 })?;
        tracing::info!(%not_after, "issued a listener certificate");
        (issued.cert, issued.key)
      };
      Ok(Identity { ca_cert, cert, key })
    })
  }

  /// The CA certificate and key, made when missing. Call with the lock held.
  fn ca(&self) -> Result<(Vec<u8>, Vec<u8>), RemoteError> {
    if let (Some(cert), Some(key)) = (self.read_bytes(CA_CERT)?, self.read_bytes(CA_KEY)?) {
      return Ok((cert, key));
    }
    let issued = pki::new_ca()?;
    self.write_bytes(CA_KEY, &issued.key)?;
    self.write_bytes(CA_CERT, &issued.cert)?;
    tracing::info!("made the pairing certificate authority");
    Ok((issued.cert, issued.key))
  }

  /// The offers, without those expired unused.
  fn offers(&self) -> Result<Offers, RemoteError> {
    let mut offers = self.read::<Offers>(OFFERS)?;
    let now = Timestamp::now();
    offers.offers.retain(|offer| offer.expires_at > now);
    Ok(offers)
  }

  /// Runs `work` holding the store's lock file, so read-modify-write steps of several processes never interleave.
  fn locked<T>(&self, work: impl FnOnce() -> Result<T, RemoteError>) -> Result<T, RemoteError> {
    create_private_folder(&self.dir).map_err(|error| io_error(&self.dir, error))?;
    let path = self.dir.join(LOCK);
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(&path).map_err(|error| io_error(&path, error))?;
    file.lock().map_err(|error| io_error(&path, error))?;
    let result = work();
    let _ = file.unlock();
    result
  }

  fn read<T: DeserializeOwned + Default>(&self, name: &str) -> Result<T, RemoteError> {
    Ok(self.read_optional(name)?.unwrap_or_default())
  }

  fn read_optional<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, RemoteError> {
    let path = self.dir.join(name);
    let Some(bytes) = self.read_bytes(name)? else {
      return Ok(None);
    };
    serde_json::from_slice(&bytes)
      .map(Some)
      .map_err(|error| RemoteError::Data(format!("{}: {error}", path.display())))
  }

  fn read_bytes(&self, name: &str) -> Result<Option<Vec<u8>>, RemoteError> {
    let path = self.dir.join(name);
    match fs::read(&path) {
      Ok(bytes) => Ok(Some(bytes)),
      Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
      Err(error) => Err(io_error(&path, error)),
    }
  }

  fn write<T: Serialize>(&self, name: &str, value: &T) -> Result<(), RemoteError> {
    let mut text = serde_json::to_vec_pretty(value).map_err(|error| RemoteError::Data(error.to_string()))?;
    text.push(b'\n');
    self.write_bytes(name, &text)
  }

  /// Writes atomically: a reader sees the old file or the new one. tempfile creates it private to its owner.
  fn write_bytes(&self, name: &str, bytes: &[u8]) -> Result<(), RemoteError> {
    let path = self.dir.join(name);
    let io = |error| io_error(&path, error);
    create_private_folder(&self.dir).map_err(io)?;
    let mut file = tempfile::NamedTempFile::new_in(&self.dir).map_err(io)?;
    file.write_all(bytes).map_err(io)?;
    file.as_file().sync_all().map_err(io)?;
    file.persist(&path).map_err(|error| io(error.error))?;
    Ok(())
  }
}

fn io_error(path: &Path, source: io::Error) -> RemoteError {
  RemoteError::Io {
    path: path.to_owned(),
    source,
  }
}

fn random_bytes<const N: usize>() -> Result<[u8; N], RemoteError> {
  let mut bytes = [0; N];
  getrandom::fill(&mut bytes).map_err(|error| RemoteError::Crypto(error.to_string()))?;
  Ok(bytes)
}

fn token_hash(token: &str) -> String {
  URL_SAFE_NO_PAD.encode(Sha256::digest(token.trim().as_bytes()))
}

#[cfg(unix)]
fn create_private_folder(folder: &Path) -> io::Result<()> {
  use std::os::unix::fs::DirBuilderExt;
  fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)
}

#[cfg(not(unix))]
fn create_private_folder(folder: &Path) -> io::Result<()> {
  fs::create_dir_all(folder)
}

#[cfg(test)]
mod tests {
  use rcgen::{KeyPair, PKCS_ECDSA_P256_SHA256};

  use super::*;

  fn target() -> OfferTarget {
    OfferTarget {
      name: "Studio".to_owned(),
      port: 3440,
      hosts: vec!["studio.local".to_owned()],
    }
  }

  fn token(offer: &Offer) -> String {
    offer.uri.rsplit_once("&t=").unwrap().1.to_owned()
  }

  #[test]
  fn stale_push_responses_and_revocation_cannot_register_or_displace_a_phone() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let pair = |name, platform| {
      let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
      let offer = store.create_offer(&target()).unwrap();
      store
        .pair(&token(&offer), name, platform, key.public_key_raw())
        .unwrap()
        .device
        .id
    };
    let phone = pair("Jordan's iPhone", Platform::Ios);
    let watch = pair("Jordan's Watch", Platform::Watchos);
    let first = || DeviceToken::try_from("aa".repeat(32)).unwrap();
    let second = || DeviceToken::try_from("bb".repeat(40)).unwrap();
    assert!(!store.set_notification_token(&watch, Some(first())).unwrap());
    assert!(store.set_notification_token(&phone, Some(first())).unwrap());
    let reopened = Store::new(dir.path());
    assert!(reopened.notification_token(&phone).unwrap() == Some(first()));
    assert!(store.set_notification_token(&phone, Some(second())).unwrap());
    reopened.retire_notification_token(&phone, &first()).unwrap();
    assert!(store.notification_token(&phone).unwrap() == Some(second()));
    reopened.retire_notification_token(&phone, &second()).unwrap();
    assert_eq!(store.notification_devices().unwrap().len(), 0);
    assert!(store.set_notification_token(&phone, Some(first())).unwrap());
    reopened.remove_device("Jordan's iPhone").unwrap();
    assert!(store.notification_token(&phone).unwrap().is_none());
    assert_eq!(store.notification_devices().unwrap().len(), 0);
    assert!(!store.set_notification_token(&phone, Some(first())).unwrap());
  }

  #[test]
  fn a_direct_client_can_pair_from_a_tailcat_offer_without_enrolling() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let offer = store.create_tailcat_offer(&target()).unwrap();
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let phone = store
      .pair(&token(&offer), "Jordan's iPhone", Platform::Ios, key.public_key_raw())
      .unwrap();
    assert_eq!(store.devices().unwrap(), [phone.device]);
    assert!(store.tailcat_peers().unwrap().is_empty());
  }

  #[test]
  fn only_the_scoped_offer_can_admit_a_phone_and_a_key_belongs_to_one_phone() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let first = store.create_tailcat_offer(&target()).unwrap();
    let second = store.create_tailcat_offer(&target()).unwrap();
    let direct = store.create_offer(&target()).unwrap();
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let register = |offer: &Offer, offer_id: Option<&str>, platform, peer| {
      store.register(
        &token(offer),
        "Jordan's iPhone",
        platform,
        key.public_key_raw(),
        Some(TailcatGrant { key: peer, offer_id }),
      )
    };
    for offer in [&direct, &second] {
      assert!(matches!(
        register(offer, Some(&first.id), Platform::Ios, [1; 32]),
        Err(RemoteError::Forbidden(_))
      ));
    }
    assert!(matches!(
      register(&direct, None, Platform::Ios, [1; 32]),
      Err(RemoteError::Forbidden(_))
    ));
    assert!(matches!(
      register(&first, Some(&first.id), Platform::Watchos, [1; 32]),
      Err(RemoteError::TailcatConflict)
    ));
    assert_eq!(store.devices().unwrap(), Vec::<Device>::new());
    assert!(store.tailcat_peers().unwrap().is_empty());

    let phone = register(&first, Some(&first.id), Platform::Ios, [1; 32]).unwrap();
    store.revoke_offer(&first.id).unwrap();
    assert!(matches!(store.offer_state(&first.id), Ok(OfferState::Paired { .. })));
    assert!(matches!(
      register(&first, None, Platform::Ios, [2; 32]),
      Err(RemoteError::Forbidden(_))
    ));
    assert!(matches!(
      register(&second, None, Platform::Ios, [1; 32]),
      Err(RemoteError::TailcatConflict)
    ));
    let reopened = Store::new(dir.path());
    assert_eq!(reopened.devices().unwrap(), [phone.device]);
    assert!(reopened.tailcat_peers().unwrap().values().copied().eq([[1; 32]]));
    register(&second, None, Platform::Ios, [2; 32]).unwrap();
    assert_eq!(reopened.tailcat_peers().unwrap().len(), 2);
  }

  #[test]
  fn revoked_and_expired_tailcat_offers_do_not_admit_a_device_on_either_path() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let revoked = store.create_tailcat_offer(&target()).unwrap();
    let expired = store.create_tailcat_offer(&target()).unwrap();
    store.revoke_offer(&revoked.id).unwrap();
    let mut offers = store.read::<Offers>(OFFERS).unwrap();
    offers
      .offers
      .iter_mut()
      .find(|offer| offer.id == expired.id)
      .unwrap()
      .expires_at = Timestamp::now();
    store.write(OFFERS, &offers).unwrap();

    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    for offer in [&revoked, &expired] {
      let grant = TailcatGrant {
        key: [1; 32],
        offer_id: Some(&offer.id),
      };
      for attempt in [Some(grant), None] {
        assert!(matches!(
          store.register(
            &token(offer),
            "Jordan's iPhone",
            Platform::Ios,
            key.public_key_raw(),
            attempt
          ),
          Err(RemoteError::Forbidden(_))
        ));
      }
    }
    assert_eq!(store.devices().unwrap(), Vec::<Device>::new());
    assert!(store.tailcat_peers().unwrap().is_empty());
  }

  #[test]
  fn tailcat_admission_follows_the_pairing_across_restarts_and_removal() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let pair = |name, platform| {
      let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
      let offer = store.create_offer(&target()).unwrap();
      store
        .pair(&token(&offer), name, platform, key.public_key_raw())
        .unwrap()
        .device
        .id
    };
    let phone = pair("Jordan's iPhone", Platform::Ios);
    let other = pair("Jordan's iPad", Platform::Ios);
    let watch = pair("Jordan's Watch", Platform::Watchos);
    let identity = store.tailcat_identity().unwrap();
    store.save_tailcat_region(&identity, 3).unwrap();
    assert!(matches!(
      store.admit_tailcat(&phone, [1; 32]),
      Ok(Admission::Accepted(_))
    ));
    assert!(matches!(store.admit_tailcat(&other, [1; 32]), Ok(Admission::Conflict)));
    assert!(matches!(store.admit_tailcat(&watch, [2; 32]), Ok(Admission::Conflict)));
    let reopened = Store::new(dir.path());
    let saved = reopened.tailcat_identity().unwrap();
    assert!(identity.key == saved.key && identity.psk == saved.psk && saved.region == 3);
    assert_eq!(reopened.tailcat_peers().unwrap().get(&phone), Some(&[1; 32]));
    reopened.admit_tailcat(&phone, [2; 32]).unwrap();
    assert!(store.tailcat_peers().unwrap().values().copied().eq([[2; 32]]));
    store.remove_device("Jordan's iPhone").unwrap();
    assert!(reopened.tailcat_peers().unwrap().is_empty());
    assert!(matches!(store.admit_tailcat(&phone, [1; 32]), Ok(Admission::Unpaired)));
    reopened.admit_tailcat(&other, [2; 32]).unwrap();
    store.unpair(&other).unwrap();
    assert!(reopened.tailcat_peers().unwrap().is_empty());
  }

  #[test]
  fn an_offer_pairs_once_and_the_store_keeps_no_token() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("remote"));
    let offer = store.create_offer(&target()).unwrap();
    let ca = store.ca_fingerprint().unwrap();
    assert!(offer.uri.contains(&format!("&ca={ca}&t=")));
    let secret = token(&offer);
    for entry in fs::read_dir(store.dir()).unwrap() {
      let bytes = fs::read(entry.unwrap().path()).unwrap();
      assert!(
        !String::from_utf8_lossy(&bytes).contains(&secret),
        "the token is never written"
      );
    }
    assert_eq!(store.offer_state(&offer.id).unwrap(), OfferState::Pending);

    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let pairing = store
      .pair(&secret, "Jordan's iPhone", Platform::Ios, key.public_key_raw())
      .unwrap();
    assert_eq!(URL_SAFE_NO_PAD.encode(pki::fingerprint(&pairing.ca)), ca);
    assert_eq!(
      store
        .device_by_fingerprint(&pki::fingerprint(&pairing.certificate))
        .unwrap(),
      Some(pairing.device.clone())
    );
    assert_eq!(
      store.offer_state(&offer.id).unwrap(),
      OfferState::Paired {
        device_id: pairing.device.id,
        name: "Jordan's iPhone".to_owned()
      }
    );
    let spent = store.pair(&secret, "Again", Platform::Ios, key.public_key_raw());
    assert!(matches!(spent, Err(RemoteError::Forbidden(_))));
  }

  #[test]
  fn a_malformed_key_spends_nothing_and_devices_are_removed_by_id_or_name() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let offer = store.create_offer(&target()).unwrap();
    let bad = store.pair(&token(&offer), "Jordan's Watch", Platform::Watchos, &[4; 10]);
    assert!(matches!(bad, Err(RemoteError::Malformed(_))));
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    let watch = store
      .pair(
        &token(&offer),
        "Jordan's Watch",
        Platform::Watchos,
        key.public_key_raw(),
      )
      .unwrap();
    assert_eq!(store.remove_device("jordan's watch").unwrap(), Some(watch.device));
    assert_eq!(store.devices().unwrap(), []);
    assert_eq!(store.remove_device("Jordan's Watch").unwrap(), None);
  }

  #[cfg(unix)]
  #[test]
  fn files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("remote"));
    store.identity().unwrap();
    store.create_offer(&target()).unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(store.dir()), 0o700);
    for name in [CA_KEY, CA_CERT, LISTENER_KEY, LISTENER_CERT, OFFERS, LOCK] {
      assert_eq!(mode(&store.dir().join(name)), 0o600, "{name}");
    }
  }

  #[test]
  fn the_listener_certificate_is_kept_and_follows_its_ca() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path());
    let first = store.identity().unwrap();
    let again = store.identity().unwrap();
    assert_eq!(first.cert, again.cert, "kept while valid");
    fs::remove_file(dir.path().join(CA_CERT)).unwrap();
    let renewed = store.identity().unwrap();
    assert_ne!(renewed.ca_cert, first.ca_cert);
    assert_ne!(renewed.cert, first.cert, "a new CA signs a new listener certificate");
  }
}
