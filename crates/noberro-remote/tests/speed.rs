//! `/v1/speed`: paired devices read and change the computer's speaking speed, against a real listener over TLS.
#![allow(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap, panic, and index too"
)]

#[allow(dead_code, reason = "each test file uses part of the support")]
mod support;

use bytes::Bytes;
use http::{Method, StatusCode};
use noberro_session::config::Speed;
use serde_json::json;
use support::device::{call, call_raw, connect};
use support::rig::rig;

#[tokio::test(flavor = "multi_thread")]
async fn a_device_reads_the_speed_with_the_presets_and_whether_it_can_change() {
  let rig = rig().await;
  let paired = rig.device("Jordan's Watch").await;
  let mut send = rig.connect(&paired).await;
  let (status, answer) = call(&mut send, Method::GET, "/v1/speed", None).await;
  assert_eq!(status, StatusCode::OK, "{answer}");
  assert_eq!(
    answer,
    json!({ "profile": "coding", "provider": "xai", "speed": 1.0, "presets": [0.75, 1.0, 1.25, 1.5], "adjustable": true })
  );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_is_what_reads_return_and_stays_within_the_range() {
  let rig = rig().await;
  let paired = rig.device("Jordan's Watch").await;
  let mut send = rig.connect(&paired).await;
  for (asked, in_effect) in [
    (json!(1.25), 1.25),
    (json!(3), 1.5),
    (json!(0.1), 0.7),
    (json!(1.234), 1.23),
  ] {
    let (status, answer) = call(
      &mut send,
      Method::PUT,
      "/v1/speed",
      Some(json!({ "profile": "coding", "provider": "xai", "speed": asked })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["speed"], json!(in_effect), "asked {asked}");
    assert_eq!(answer["presets"], json!([0.75, 1.0, 1.25, 1.5]));
    assert_eq!(answer["adjustable"], true);
    assert_eq!(rig.speed.current(), Speed::new(in_effect));
    let (_, read) = call(&mut send, Method::GET, "/v1/speed", None).await;
    assert_eq!(read, answer);
  }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_speed_write_cannot_cross_profiles_or_providers() {
  let rig = rig().await;
  let paired = rig.device("Jordan's Watch").await;
  let mut send = rig.connect(&paired).await;
  let (_, mut request) = call(&mut send, Method::GET, "/v1/speed", None).await;
  request["speed"] = json!(1.5);
  for (profile, provider) in [("home", "xai"), ("coding", "openai")] {
    rig.speed.select(profile, provider);
    let (status, answer) = call(&mut send, Method::PUT, "/v1/speed", Some(request.clone())).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(answer["code"], "stale_route");
    assert_eq!(rig.speed.current(), Speed::NORMAL);
  }
  // During a switch the listener may already have retired the route while the host still reports its speed.
  rig.speed.select("coding", "xai");
  let mut info = support::scripted::agents();
  info.profile = "home".into();
  rig
    .active
    .select(Some(noberro_remote::Route::new(
      info,
      rig.conversation.clone(),
      rig.switch.clone(),
    )))
    .await;
  let (status, answer) = call(&mut send, Method::PUT, "/v1/speed", Some(request)).await;
  assert_eq!(status, StatusCode::CONFLICT);
  assert_eq!(answer["code"], "stale_route");
  assert_eq!(rig.speed.current(), Speed::NORMAL);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_malformed_change_is_a_bad_request_and_changes_nothing() {
  let rig = rig().await;
  let paired = rig.device("Jordan's Watch").await;
  let mut send = rig.connect(&paired).await;
  for body in [
    json!({}),
    json!({ "speed": 1.25 }),
    json!({ "profile": "coding", "provider": "xai", "speed": "1.25" }),
    json!({ "speed": null }),
    json!([1.25]),
    json!(["coding", "xai", 1.25]),
    json!(1.25),
  ] {
    let (status, answer) = call(&mut send, Method::PUT, "/v1/speed", Some(body.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
    assert!(answer["error"].is_string());
  }
  for body in ["", "speed=1.25", "{\"speed\": 1.25"] {
    let (status, _) = call_raw(&mut send, Method::PUT, "/v1/speed", Bytes::from(body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body:?}");
  }
  assert_eq!(rig.speed.current(), Speed::NORMAL);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_voice_that_cannot_change_its_speed_says_so_and_refuses_a_change() {
  let rig = rig().await;
  rig.speed.set_adjustable(false);
  let paired = rig.device("Jordan's Watch").await;
  let mut send = rig.connect(&paired).await;
  let (status, answer) = call(&mut send, Method::GET, "/v1/speed", None).await;
  assert_eq!(status, StatusCode::OK);
  assert_eq!(answer["adjustable"], false);
  let (status, answer) = call(
    &mut send,
    Method::PUT,
    "/v1/speed",
    Some(json!({ "profile": "coding", "provider": "xai", "speed": 1.25 })),
  )
  .await;
  assert_eq!(status, StatusCode::CONFLICT, "{answer}");
  assert!(answer["error"].is_string());
  assert_eq!(rig.speed.current(), Speed::NORMAL);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_the_computer_cannot_save_is_a_server_error() {
  let rig = rig().await;
  rig.speed.fail_saves(true);
  let paired = rig.device("Jordan's Watch").await;
  let mut send = rig.connect(&paired).await;
  let (status, answer) = call(
    &mut send,
    Method::PUT,
    "/v1/speed",
    Some(json!({ "profile": "coding", "provider": "xai", "speed": 1.25 })),
  )
  .await;
  assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
  assert_eq!(answer["error"], "The computer could not save its speaking speed.");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_speed_needs_a_paired_certificate_and_takes_only_get_and_put() {
  let rig = rig().await;
  let mut anonymous = connect(rig.port, &rig.ca, None).await.unwrap();
  let (status, _) = call(&mut anonymous, Method::GET, "/v1/speed", None).await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  let (status, _) = call(
    &mut anonymous,
    Method::PUT,
    "/v1/speed",
    Some(json!({ "profile": "coding", "provider": "xai", "speed": 1.25 })),
  )
  .await;
  assert_eq!(status, StatusCode::UNAUTHORIZED);
  assert_eq!(rig.speed.current(), Speed::NORMAL);

  let paired = rig.device("Jordan's Watch").await;
  let mut send = rig.connect(&paired).await;
  for method in [Method::POST, Method::DELETE, Method::PATCH] {
    let (status, answer) = call(&mut send, method.clone(), "/v1/speed", None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    assert_eq!(answer["error"], "Use GET or PUT here.");
  }
}
