//! Pairing and the routes that need a paired device, against a real listener over TLS.
#![allow(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap, panic, and index too"
)]

#[allow(dead_code, reason = "each test file uses part of the support")]
mod support;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use http::{Method, StatusCode};
use noberro_remote::{OfferState, Platform, TailcatStatus};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use support::device::{self, Talk, call, connect, token, try_pair};
use support::rig::rig;

#[tokio::test(flavor = "multi_thread")]
async fn a_device_pairs_with_an_offer_then_makes_offers_and_unpairs_with_its_certificate() {
  let rig = rig().await;
  let mut anonymous = connect(rig.port, &rig.ca, None).await.unwrap();
  let offer = rig.offer();
  let (status, body) = call(&mut anonymous, Method::HEAD, "/v1/pair", None).await;
  assert_eq!(status, StatusCode::NO_CONTENT);
  assert!(body.is_null());
  assert_eq!(rig.store.offer_state(&offer.id).unwrap(), OfferState::Pending);
  assert_eq!(rig.store.devices().unwrap(), Vec::<noberro_remote::Device>::new());
  let ca_in_offer = offer.uri.split("&ca=").nth(1).unwrap().split('&').next().unwrap();
  assert_eq!(URL_SAFE_NO_PAD.encode(Sha256::digest(&rig.ca)), ca_in_offer);

  let (status, answer, paired) = try_pair(rig.port, &rig.ca, &token(&offer.uri), "Jordan's iPhone").await;
  assert_eq!(status, StatusCode::OK);
  let paired = paired.unwrap();
  assert_eq!(answer["server"], "Studio");
  assert!(answer.get("tailcat_address").is_none());
  let ca = base64::engine::general_purpose::STANDARD
    .decode(answer["ca"].as_str().unwrap())
    .unwrap();
  assert_eq!(ca, rig.ca, "the CA the offer named");
  assert_eq!(
    rig.store.offer_state(&offer.id).unwrap(),
    OfferState::Paired {
      device_id: paired.id.clone(),
      name: "Jordan's iPhone".to_owned()
    }
  );
  let devices = rig.store.devices().unwrap();
  assert_eq!(devices.len(), 1);
  assert_eq!(devices[0].platform, Platform::Ios);

  let mut send = rig.connect(&paired).await;
  let (status, answer) = call(&mut send, Method::POST, "/v1/pairings", None).await;
  assert_eq!(status, StatusCode::OK);
  let companion = answer["uri"].as_str().unwrap();
  assert!(companion.starts_with("noberro://pair?v=3&n=Studio&p="));
  assert!(!companion.contains("&tc="));
  device::pair(rig.port, &rig.ca, &token(companion), "Jordan's Watch").await;

  let (status, _) = call(&mut send, Method::DELETE, "/v1/device", None).await;
  assert_eq!(status, StatusCode::NO_CONTENT);
  let (status, answer) = call(&mut send, Method::POST, "/v1/pairings", None).await;
  assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
  assert_eq!(rig.store.devices().unwrap().len(), 1, "the watch stays paired");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_spent_and_expired_tokens_are_refused() {
  let rig = rig().await;
  let (status, answer, _) = try_pair(rig.port, &rig.ca, "not-a-token", "Jordan's iPhone").await;
  assert_eq!(status, StatusCode::FORBIDDEN);
  assert!(answer["error"].as_str().unwrap().contains("pairing code"));

  let offer = rig.offer();
  device::pair(rig.port, &rig.ca, &token(&offer.uri), "Jordan's iPhone").await;
  let (status, _, _) = try_pair(rig.port, &rig.ca, &token(&offer.uri), "Jordan's iPad").await;
  assert_eq!(status, StatusCode::FORBIDDEN, "spent");

  let offer = rig.offer();
  let path = rig.store.dir().join("offers.json");
  let mut offers: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
  for stored in offers["offers"].as_array_mut().unwrap() {
    stored["expires_at"] = json!("2026-01-01T00:00:00Z");
  }
  std::fs::write(&path, offers.to_string()).unwrap();
  let (status, _, _) = try_pair(rig.port, &rig.ca, &token(&offer.uri), "Jordan's iPad").await;
  assert_eq!(status, StatusCode::FORBIDDEN, "expired");
  assert_eq!(rig.store.offer_state(&offer.id).unwrap(), OfferState::Expired);
}

#[tokio::test(flavor = "multi_thread")]
async fn malformed_pairing_requests_are_bad_requests_and_spend_nothing() {
  let rig = rig().await;
  let offer = rig.offer();
  let mut send = connect(rig.port, &rig.ca, None).await.unwrap();
  for request in [
    json!({ "token": token(&offer.uri), "name": "Jordan's iPhone" }),
    json!({ "token": token(&offer.uri), "name": "Jordan's iPhone", "platform": "android", "public_key": "BA==" }),
    json!({ "token": token(&offer.uri), "name": "Jordan's iPhone", "platform": "ios", "public_key": "BA==" }),
    json!({ "token": token(&offer.uri), "name": "Jordan's iPhone", "platform": "ios", "public_key": "%%" }),
  ] {
    let (status, answer) = call(&mut send, Method::POST, "/v1/pair", Some(request)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
  }
  device::pair(rig.port, &rig.ca, &token(&offer.uri), "Jordan's iPhone").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_tailcat_key_or_disabled_worker_does_not_consume_the_offer() {
  let rig = rig().await;
  let offer = rig.offer();
  let mut send = connect(rig.port, &rig.ca, None).await.unwrap();
  let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
  let mut request = json!({
    "token": token(&offer.uri),
    "name": "Jordan's iPhone",
    "platform": "ios",
    "public_key": STANDARD.encode(key.public_key_raw()),
  });
  for invalid in [
    json!(null),
    json!("%%"),
    json!(STANDARD.encode([1; 31])),
    json!(STANDARD.encode([0; 32])),
    json!(STANDARD.encode([1; 33])),
  ] {
    request["tailcat_public_key"] = invalid;
    let (status, answer) = call(&mut send, Method::POST, "/v1/pair", Some(request.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(answer.get("tailcat_address").is_none());
  }
  request["tailcat_public_key"] = json!(STANDARD.encode([1; 32]));
  let (status, answer) = call(&mut send, Method::POST, "/v1/pair", Some(request)).await;
  assert_eq!(status, StatusCode::CONFLICT);
  assert!(answer.get("tailcat_address").is_none());
  assert_eq!(rig.store.devices().unwrap(), Vec::<noberro_remote::Device>::new());
  device::pair(rig.port, &rig.ca, &token(&offer.uri), "Jordan's iPhone").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn routes_past_pairing_need_a_paired_certificate() {
  let rig = rig().await;
  let mut anonymous = connect(rig.port, &rig.ca, None).await.unwrap();
  let (status, _) = call(&mut anonymous, Method::POST, "/v1/pairings", None).await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  let (status, _) = call(&mut anonymous, Method::PUT, "/v1/tailcat", None).await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  assert_eq!(Talk::open(&mut anonymous).await.err(), Some(StatusCode::UNAUTHORIZED));
  let (status, _) = call(&mut anonymous, Method::GET, "/v1/pair", None).await;
  assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
  let (status, _) = call(&mut anonymous, Method::GET, "/", None).await;
  assert_eq!(status, StatusCode::NOT_FOUND);

  // A certificate the CA signed for a device that is no longer paired.
  let removed = rig.device("Jordan's iPhone").await;
  rig.store.remove_device(&removed.id).unwrap();
  let mut send = rig.connect(&removed).await;
  let (status, _) = call(&mut send, Method::DELETE, "/v1/device", None).await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  let (status, _) = call(&mut send, Method::PUT, "/v1/tailcat", None).await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  assert_eq!(Talk::open(&mut send).await.err(), Some(StatusCode::UNAUTHORIZED));
}

#[tokio::test(flavor = "multi_thread")]
async fn tailcat_requires_a_valid_node_key_and_an_opted_in_listener() {
  let rig = rig().await;
  assert_eq!(*rig.listener.tailcat_status().borrow(), TailcatStatus::Off);
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;
  for request in [
    json!({}),
    json!({"public_key": "%%"}),
    json!({"public_key": STANDARD.encode([1; 31])}),
    json!({"public_key": STANDARD.encode([0; 32])}),
    json!({"public_key": STANDARD.encode([1; 33])}),
    json!({"public_key": STANDARD.encode([1; 32]), "device_id": "someone else"}),
  ] {
    let (status, _) = call(&mut send, Method::PUT, "/v1/tailcat", Some(request)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
  }
  let request = json!({"public_key": STANDARD.encode([1; 32])});
  let (status, answer) = call(&mut send, Method::PUT, "/v1/tailcat", Some(request)).await;
  assert_eq!(status, StatusCode::CONFLICT);
  assert!(answer.get("address").is_none());
  assert!(!rig.store.dir().join("tailcat.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_certificate_from_another_ca_is_refused() {
  let rig = rig().await;
  let elsewhere = support::rig::rig().await;
  let stranger = elsewhere.device("Jordan's iPhone").await;
  // The stranger trusts this listener's CA, but its own certificate chains to another CA. TLS 1.3 reports a refused
  // client certificate after the client's side of the handshake, so the refusal shows at connect or first request.
  let refused = match connect(rig.port, &rig.ca, Some(&stranger)).await {
    Err(_) => true,
    Ok(mut send) => {
      let request = http::Request::builder()
        .method(Method::POST)
        .uri("https://noberro/v1/pairings")
        .body(http_body_util::BodyExt::boxed(http_body_util::Full::new(
          bytes::Bytes::new(),
        )))
        .unwrap();
      send.send_request(request).await.is_err()
    }
  };
  assert!(refused);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_device_ends_its_open_stream_within_seconds() {
  let rig = rig().await;
  let paired = rig.device("Jordan's iPhone").await;
  let mut send = rig.connect(&paired).await;
  let mut talk = Talk::open(&mut send).await.unwrap();
  talk.hello("talk");
  talk.until("ready").await;
  assert!(rig.switch.is_remote());
  let removed_at = std::time::Instant::now();
  rig.store.remove_device("Jordan's iPhone").unwrap();
  let ended = talk.until("ended").await;
  assert_eq!(ended["reason"], "removed");
  assert!(removed_at.elapsed() < std::time::Duration::from_secs(3));
  assert_eq!(talk.next().await, None, "the stream closes after ended");
  assert!(!noberro_remote::Conversation::phase(rig.conversation.as_ref()).is_active());
  assert!(!rig.switch.is_remote(), "the audio is the computer's again");
}
