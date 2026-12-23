//! Optional alerts from the computer directly to Apple. A registration belongs to a pairing, never a chat stream.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::Path;
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::stream::{FuturesUnordered, StreamExt as _};
use http::{HeaderValue, StatusCode, header};
use jiff::Timestamp;
use noberro_session::{AgentNotification, SessionEvent};
use reqwest::{Client, RequestBuilder, redirect};
use rustls_pki_types::{PrivatePkcs8KeyDer, pem::PemObject as _};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use tokio::sync::broadcast::{Receiver, error::RecvError};

use crate::Store;

const TOPIC: &str = "git.felipefdl.noberro";
const MAX_PAYLOAD: usize = 4096;
const MAX_IN_FLIGHT: usize = 32;
// Apple requires a refresh every 20 to 60 minutes on the same connection.
const REFRESH_SECONDS: i64 = 50 * 60;

// The externally tagged enum requires the key. An absent token must never turn off notifications.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Registration {
  Token(Option<DeviceToken>),
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct DeviceToken(String);

impl TryFrom<String> for DeviceToken {
  type Error = &'static str;

  fn try_from(mut token: String) -> Result<Self, Self::Error> {
    // Apple doesn't guarantee a fixed token length. Validate even when loading from disk: this goes in a URL.
    if token.is_empty()
      || token.len() > 1024
      || !token.len().is_multiple_of(2)
      || !token.bytes().all(|b| b.is_ascii_hexdigit())
    {
      return Err("expected a hexadecimal device token");
    }
    token.make_ascii_lowercase();
    Ok(Self(token))
  }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
  team_id: String,
  key_id: String,
  sandbox: bool,
}

struct Authorization {
  issued: i64,
  bearer: HeaderValue,
}

pub struct Apns {
  client: Client,
  config: Config,
  key: EcdsaKeyPair,
}

impl Apns {
  pub(crate) fn load(dir: &Path) -> Option<Self> {
    let file = match File::open(dir.join("apns.json")) {
      Ok(file) => file,
      Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
      Err(_) => {
        tracing::warn!("could not open apns.json; iPhone notifications are off");
        return None;
      }
    };
    let provider = Self::configure(file, dir);
    if provider.is_none() {
      tracing::warn!("could not configure iPhone notifications; check apns.json and apns.p8");
    }
    provider
  }

  fn configure(file: File, dir: &Path) -> Option<Self> {
    let config: Config = serde_json::from_reader(file.take(4096)).ok()?;
    for id in [&config.team_id, &config.key_id] {
      if id.len() != 10 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
      }
    }
    let pem = File::open(dir.join("apns.p8")).ok()?;
    let der = PrivatePkcs8KeyDer::from_pem_reader(pem.take(4096)).ok()?;
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der.secret_pkcs8_der()).ok()?;
    let client = Client::builder()
      .http2_prior_knowledge()
      .redirect(redirect::Policy::none())
      .timeout(Duration::from_secs(10))
      .build()
      .ok()?;
    Some(Self { client, config, key })
  }

  fn authorization(&self, cached: &mut Option<Authorization>, now: i64) -> Option<HeaderValue> {
    if let Some(auth) = cached
      && (0..REFRESH_SECONDS).contains(&(now - auth.issued))
    {
      return Some(auth.bearer.clone());
    }
    let header = json!({"alg": "ES256", "kid": self.config.key_id});
    let claims = json!({"iss": self.config.team_id, "iat": now});
    let mut jwt = URL_SAFE_NO_PAD.encode(header.to_string());
    jwt.push('.');
    URL_SAFE_NO_PAD.encode_string(claims.to_string(), &mut jwt);
    let signature = self.key.sign(&SystemRandom::new(), jwt.as_bytes()).ok()?;
    jwt.push('.');
    URL_SAFE_NO_PAD.encode_string(signature.as_ref(), &mut jwt);
    let mut bearer = HeaderValue::from_str(&format!("bearer {jwt}")).ok()?;
    bearer.set_sensitive(true);
    *cached = Some(Authorization {
      issued: now,
      bearer: bearer.clone(),
    });
    Some(bearer)
  }

  pub(crate) async fn run(&self, store: &Store, mut events: Receiver<SessionEvent>) {
    let mut cached = None;
    let mut sending = FuturesUnordered::new();
    loop {
      tokio::select! {
        event = events.recv() => match event {
          Ok(SessionEvent::AgentNotification(update)) => {
            if sending.len() >= MAX_IN_FLIGHT {
              tracing::warn!("too many pending iPhone notifications; skipping an alert");
              continue;
            }
            let Ok(ids) = store.notification_devices() else {
              tracing::warn!("could not read iPhone notification registrations");
              continue;
            };
            if ids.is_empty() {
              continue;
            }
            let Some(bearer) = self.authorization(&mut cached, Timestamp::now().as_second()) else {
              tracing::warn!("could not sign an iPhone notification");
              continue;
            };
            sending.push(self.send(store, ids, update, bearer));
          }
          // If we missed events, we may also have missed a reset.
          Ok(SessionEvent::NotificationsCleared) | Err(RecvError::Lagged(_)) => sending.clear(),
          Err(RecvError::Closed) => return,
          Ok(_) => {}
        },
        Some(()) = sending.next(), if !sending.is_empty() => {}
      }
    }
  }

  async fn send(&self, store: &Store, ids: Vec<String>, update: AgentNotification, bearer: HeaderValue) {
    for id in ids {
      let token = match store.notification_token(&id) {
        Ok(Some(token)) => token,
        Ok(None) => continue,
        Err(_) => {
          tracing::warn!("could not check an iPhone notification registration");
          continue;
        }
      };
      // Never log a request or reqwest error: the URL contains the recipient's token.
      match self.request(&update, &id, &token, bearer.clone()).send().await {
        Ok(response) if response.status() == StatusCode::OK => {}
        Ok(response) if response.status() == StatusCode::GONE => {
          if store.retire_notification_token(&id, &token).is_err() {
            tracing::warn!("could not remove an inactive iPhone notification registration");
          }
        }
        Ok(response) => tracing::warn!(
          status = response.status().as_u16(),
          "Apple rejected an iPhone notification"
        ),
        Err(_) => tracing::warn!("could not send an iPhone notification to Apple"),
      }
    }
  }

  fn request(&self, update: &AgentNotification, id: &str, token: &DeviceToken, bearer: HeaderValue) -> RequestBuilder {
    let host = if self.config.sandbox {
      "api.sandbox.push.apple.com"
    } else {
      "api.push.apple.com"
    };
    let mut request = self
      .client
      .post(format!("https://{host}/3/device/{}", token.0))
      .header(header::AUTHORIZATION, bearer)
      .header(header::CONTENT_TYPE, "application/json")
      .header("apns-topic", TOPIC)
      .header("apns-push-type", "alert")
      .header("apns-priority", "10")
      .header("apns-expiration", "0");
    if let Some(agent) = &update.agent {
      // One phone may pair with several computers that use the same terminal addresses.
      let digest = Sha256::new().chain_update(id).chain_update(agent).finalize();
      request = request.header("apns-collapse-id", URL_SAFE_NO_PAD.encode(digest));
    }
    request.body(payload(update, id))
  }
}

fn payload(update: &AgentNotification, id: &str) -> String {
  // Account for JSON escaping, not just the number of UTF-8 bytes in the alert.
  const fn prefix(text: &str, limit: usize) -> &str {
    text.split_at(text.floor_char_boundary(limit)).0
  }

  let mut limit = MAX_PAYLOAD;
  loop {
    let data = json!({
      "aps": {"alert": {"title": prefix(&update.title, limit), "body": prefix(&update.body, limit)}, "sound": "default"},
      "noberro": "agent",
      "device_id": id,
    }).to_string();
    if data.len() <= MAX_PAYLOAD {
      return data;
    }
    limit /= 2;
  }
}

#[cfg(test)]
mod tests {
  use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, KeyPair as _, UnparsedPublicKey};

  use super::*;

  #[test]
  fn alerts_fit_the_apns_limit_after_json_escaping_and_utf8_truncation() {
    let update = AgentNotification {
      id: 4,
      agent: None,
      title: "Review".to_owned(),
      body: "部署\n\"".repeat(1000),
    };
    let data = payload(&update, "phone");
    assert!(data.len() <= MAX_PAYLOAD);
    let parsed: serde_json::Value = serde_json::from_str(&data).unwrap();
    let alert = &parsed["aps"]["alert"];
    assert_eq!(alert["title"], update.title);
    let body = alert["body"].as_str().unwrap();
    assert!(!body.is_empty() && update.body.starts_with(body));
  }

  #[tokio::test]
  async fn signed_alerts_reuse_authorization_and_collapse_only_within_one_pairing_and_agent() {
    let apns = Apns {
      client: Client::builder().build().unwrap(),
      config: Config {
        team_id: "TESTTEAM12".to_owned(),
        key_id: "TESTKEY123".to_owned(),
        sandbox: true,
      },
      key: EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).unwrap(),
    };
    let mut cached = None;
    let now = 1_800_000_000;
    let auth = apns.authorization(&mut cached, now).unwrap();
    assert!(auth.is_sensitive());
    assert!(apns.authorization(&mut cached, now + 1199).unwrap() == auth);
    assert!(apns.authorization(&mut cached, now + 3600).unwrap() != auth);
    let jwt = auth.to_str().unwrap().strip_prefix("bearer ").unwrap();
    let (signed, signature) = jwt.rsplit_once('.').unwrap();
    let public = UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, apns.key.public_key().as_ref());
    public
      .verify(signed.as_bytes(), &URL_SAFE_NO_PAD.decode(signature).unwrap())
      .unwrap();
    let (header, claims) = signed.split_once('.').unwrap();
    let decode =
      |part: &str| serde_json::from_slice::<serde_json::Value>(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap();
    assert_eq!(decode(header), json!({"alg":"ES256", "kid":apns.config.key_id}));
    assert_eq!(decode(claims), json!({"iss":apns.config.team_id, "iat":now}));

    let token = DeviceToken::try_from("aa".repeat(32)).unwrap();
    let request = |id: &str, agent: &str| {
      let update = AgentNotification {
        id: 5,
        agent: Some(agent.to_owned()),
        title: "Review".to_owned(),
        body: "Tests passed".to_owned(),
      };
      apns.request(&update, id, &token, auth.clone()).build().unwrap()
    };
    let first = request("phone", "terminal-1");
    assert_eq!(first.url().host_str(), Some("api.sandbox.push.apple.com"));
    assert_eq!(first.headers()["apns-push-type"], "alert");
    assert_eq!(first.headers()["apns-topic"], "git.felipefdl.noberro");
    let collapse = &first.headers()["apns-collapse-id"];
    assert!(collapse.len() <= 64);
    assert_eq!(collapse, &request("phone", "terminal-1").headers()["apns-collapse-id"]);
    assert_ne!(collapse, &request("phone", "terminal-2").headers()["apns-collapse-id"]);
    assert_ne!(collapse, &request("other", "terminal-1").headers()["apns-collapse-id"]);
    let data = first.body().unwrap().as_bytes().unwrap();
    assert_eq!(
      serde_json::from_slice::<serde_json::Value>(data).unwrap(),
      json!({
        "aps": {"alert": {"title": "Review", "body": "Tests passed"}, "sound": "default"},
        "noberro": "agent",
        "device_id": "phone"
      })
    );
  }
}
