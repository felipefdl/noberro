//! The private certificate authority and what it signs, by the contract's Trust section: the listener's certificate
//! (for the name `noberro`, server authentication, 397 days) and one client certificate per paired device (its id as
//! the common name, client authentication), all P-256.

use rcgen::{
  BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
  KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, PublicKeyData, SerialNumber, SignatureAlgorithm,
};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};

use crate::RemoteError;

/// The one name the listener's certificate carries; a device verifies the listener for it whatever it dialed.
pub const LISTENER_NAME: &str = "noberro";
/// How long the listener's certificate is valid.
const LISTENER_DAYS: i64 = 397;
/// The listener's certificate is reissued at start when it has less than this left.
pub const RENEW_DAYS: i64 = 30;
/// How long the CA is valid.
const CA_DAYS: i64 = 20 * 365;
/// How long a device's certificate is valid: until it is removed, in practice.
const DEVICE_DAYS: i64 = 10 * 365;
/// How far back a new certificate starts, against clocks a little behind.
const BACKDATE: Duration = Duration::hours(1);
/// The uncompressed P-256 point a device sends: `04 || X || Y`.
pub const POINT_LEN: usize = 65;

/// A key pair and its certificate.
pub struct Issued {
  /// The private key, PKCS #8 DER.
  pub key: Vec<u8>,
  /// The certificate, DER.
  pub cert: Vec<u8>,
  /// When the certificate stops being valid.
  pub not_after: OffsetDateTime,
}

/// The SHA-256 of a DER certificate.
pub fn fingerprint(der: &[u8]) -> [u8; 32] {
  Sha256::digest(der).into()
}

/// A new CA: self-signed, allowed to sign certificates and nothing in between.
pub fn new_ca() -> Result<Issued, RemoteError> {
  let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
  let mut params = ca_params();
  let not_after = valid(&mut params, CA_DAYS)?;
  let cert = params.self_signed(&key)?;
  Ok(Issued {
    key: key.serialize_der(),
    cert: cert.der().to_vec(),
    not_after,
  })
}

/// A new listener certificate signed by the CA.
pub fn new_listener(ca_key: &[u8]) -> Result<Issued, RemoteError> {
  let ca_key = load_key(ca_key)?;
  let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
  let mut params = CertificateParams::new(vec![LISTENER_NAME.to_owned()])?;
  params.distinguished_name = name(LISTENER_NAME);
  params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
  params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
  params.use_authority_key_identifier_extension = true;
  let not_after = valid(&mut params, LISTENER_DAYS)?;
  let cert = params.signed_by(&key, &Issuer::new(ca_params(), &ca_key))?;
  Ok(Issued {
    key: key.serialize_der(),
    cert: cert.der().to_vec(),
    not_after,
  })
}

/// A client certificate for a device's own key (the uncompressed P-256 point it sent), with `device_id` as its
/// common name.
pub fn device_certificate(ca_key: &[u8], device_id: &str, point: &[u8]) -> Result<Vec<u8>, RemoteError> {
  if point.len() != POINT_LEN || point.first() != Some(&4) {
    return Err(RemoteError::Malformed(
      "public_key must be a 65-byte uncompressed P-256 point".to_owned(),
    ));
  }
  let ca_key = load_key(ca_key)?;
  let mut params = CertificateParams::default();
  params.distinguished_name = name(device_id);
  params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
  params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
  params.use_authority_key_identifier_extension = true;
  valid(&mut params, DEVICE_DAYS)?;
  let cert = params.signed_by(&DevicePoint(point), &Issuer::new(ca_params(), &ca_key))?;
  Ok(cert.der().to_vec())
}

/// The rustls form of a stored certificate and key.
pub fn rustls_identity(cert: &[u8], key: &[u8]) -> (CertificateDer<'static>, PrivatePkcs8KeyDer<'static>) {
  (
    CertificateDer::from(cert.to_vec()),
    PrivatePkcs8KeyDer::from(key.to_vec()),
  )
}

/// The CA's name and powers. Its certificate is made once; signing rebuilds the issuer from these and the key, which
/// gives the same issuer name and key identifier the certificate carries.
fn ca_params() -> CertificateParams {
  let mut params = CertificateParams::default();
  params.distinguished_name = name("Noberro");
  params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
  params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
  params
}

fn name(common_name: &str) -> DistinguishedName {
  let mut name = DistinguishedName::new();
  name.push(DnType::CommonName, common_name);
  name
}

/// Sets a random serial and a validity from a little before now for `days`; returns the end.
fn valid(params: &mut CertificateParams, days: i64) -> Result<OffsetDateTime, RemoteError> {
  let now = OffsetDateTime::now_utc();
  params.not_before = now - BACKDATE;
  params.not_after = now - BACKDATE + Duration::days(days);
  let mut serial = [0_u8; 16];
  getrandom::fill(&mut serial).map_err(|error| RemoteError::Crypto(error.to_string()))?;
  // Positive and of full length.
  if let Some(first) = serial.first_mut() {
    *first = (*first & 0x7f) | 0x40;
  }
  params.serial_number = Some(SerialNumber::from_slice(&serial));
  Ok(params.not_after)
}

fn load_key(der: &[u8]) -> Result<KeyPair, RemoteError> {
  Ok(KeyPair::from_pkcs8_der_and_sign_algo(
    &PrivatePkcs8KeyDer::from(der),
    &PKCS_ECDSA_P256_SHA256,
  )?)
}

/// A device's public key as the raw point it sent.
struct DevicePoint<'a>(&'a [u8]);

impl PublicKeyData for DevicePoint<'_> {
  fn der_bytes(&self) -> &[u8] {
    self.0
  }

  fn algorithm(&self) -> &'static SignatureAlgorithm {
    &PKCS_ECDSA_P256_SHA256
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_device_key_must_be_an_uncompressed_point() {
    let ca = new_ca().unwrap();
    let device = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
    assert!(device_certificate(&ca.key, "id", device.public_key_raw()).is_ok());
    assert!(device_certificate(&ca.key, "id", &[4; 33]).is_err());
    let mut compressed = device.public_key_raw().to_vec();
    compressed[0] = 2;
    assert!(device_certificate(&ca.key, "id", &compressed).is_err());
  }

  #[test]
  fn the_listener_is_valid_397_days_and_fingerprints_differ() {
    let ca = new_ca().unwrap();
    let listener = new_listener(&ca.key).unwrap();
    let days = (listener.not_after - OffsetDateTime::now_utc()).whole_days();
    assert!((396..=397).contains(&days), "{days} days");
    assert_ne!(fingerprint(&ca.cert), fingerprint(&listener.cert));
  }
}
