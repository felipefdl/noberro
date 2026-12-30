use serde_json::Value;

use super::*;
use crate::prompts;
use crate::provider::{BuiltinProviders, ProviderFactory as _, efforts};

#[test]
fn a_long_recording_has_time_to_upload_on_a_slow_connection() {
  assert!(upload_timeout(100) >= Duration::from_secs(90));
  assert!(upload_timeout(28_800_000) >= Duration::from_secs(231));
}

/// Read the multipart stream in memory instead of sending it to a server.
async fn upload(api: Api, hint: Option<&str>, url: &str) -> (String, Vec<i16>, u32) {
  let recording = Recording {
    api,
    api_key: "test-key".to_owned(),
  };
  let mut request = recording.request(&[8_000; 2_401], hint).unwrap().build().unwrap();
  assert_eq!(request.method(), http::Method::POST);
  assert_eq!(request.url().as_str(), url);
  assert_eq!(request.headers()[http::header::AUTHORIZATION], "Bearer test-key");
  let boundary = request.headers()[http::header::CONTENT_TYPE]
    .to_str()
    .unwrap()
    .strip_prefix("multipart/form-data; boundary=")
    .unwrap()
    .to_owned();
  let response = reqwest::Response::from(http::Response::new(request.body_mut().take().unwrap()));
  let body = response.bytes().await.unwrap();
  let start = body.windows(4).position(|bytes| bytes == b"RIFF").unwrap();
  let (fields, file) = body.split_at(start);
  let fields = String::from_utf8(fields.to_vec()).unwrap();
  assert!(fields.ends_with("Content-Type: audio/wav\r\n\r\n"));
  let file = file.strip_suffix(format!("\r\n--{boundary}--\r\n").as_bytes()).unwrap();
  let mut reader = hound::WavReader::new(file).unwrap();
  let spec = reader.spec();
  assert_eq!(spec.channels, 1);
  assert_eq!(spec.bits_per_sample, 16);
  let samples = reader.samples::<i16>().collect::<Result<_, _>>().unwrap();
  (fields, samples, spec.sample_rate)
}

#[tokio::test]
async fn grok_options_precede_the_file_and_keep_supported_regions() {
  let (fields, samples, rate) = upload(Api::Xai, Some("pt-PT"), "https://api.x.ai/v1/stt").await;
  assert!(fields.contains("name=\"model\"\r\n\r\ngrok-voice-transcribe-2.0\r\n"));
  assert!(fields.contains("name=\"language\"\r\n\r\npt-PT\r\n"));
  assert!(fields.contains("name=\"file\"; filename=\"recording.wav\""));
  assert_eq!(rate, 24_000);
  assert_eq!(samples, vec![8_000; 2_401]);
  assert_eq!(transcript(br#"{"text":"Hello"}"#).as_deref(), Some("Hello"));
}

#[tokio::test]
async fn openai_uses_languages_and_preserves_duration_and_level_at_16_khz() {
  let url = "https://api.openai.com/v1/audio/transcriptions";
  let (fields, samples, rate) = upload(Api::OpenAi, Some("pt-BR"), url).await;
  assert!(fields.contains("name=\"model\"\r\n\r\ngpt-transcribe\r\n"));
  assert!(fields.contains("name=\"languages[]\"\r\n\r\npt\r\n"));
  assert!(fields.contains("name=\"file\"; filename=\"recording.wav\""));
  assert_eq!(rate, 16_000);
  assert_eq!(samples.len(), 1_601);
  assert!(
    samples
      .iter()
      .skip(100)
      .take(1_400)
      .all(|sample| sample.abs_diff(8_000) < 10)
  );
  let (automatic, _, _) = upload(Api::OpenAi, None, url).await;
  assert!(!automatic.contains("language"));
  assert_eq!(
    transcript(br#"{"text":"Hi","languages":[{"code":"en"}]}"#).as_deref(),
    Some("Hi")
  );
}

#[tokio::test]
async fn muse_uses_a_json_part_with_a_named_language_bias_and_an_audio_part() {
  let url = "https://api.meta.ai/v1/asr/transcribe";
  let (fields, samples, rate) = upload(Api::Meta, Some("pt-BR"), url).await;
  assert!(fields.contains("name=\"request\"\r\nContent-Type: application/json"));
  let json = fields.split_once("\r\n\r\n").unwrap().1.lines().next().unwrap();
  assert_eq!(
    serde_json::from_str::<Value>(json).unwrap(),
    json!({
      "model": "muse-voice-transcribe-1.0", "mode": "PUSH_TO_TALK", "audioEncoding": "WAV",
      "languageBias": ["Portuguese"]
    })
  );
  assert!(fields.contains("name=\"audio\"; filename=\"recording.wav\""));
  assert_eq!(rate, 24_000);
  assert_eq!(samples, vec![8_000; 2_401]);
  let (unsupported, _, _) = upload(Api::Meta, Some("fi"), url).await;
  assert!(!unsupported.contains("languageBias"));
  assert_eq!(
    transcript(br#"{"transcript":"Hello","turns":[]}"#).as_deref(),
    Some("Hello")
  );
}

#[tokio::test]
async fn rejection_keeps_the_provider_message_but_not_an_echoed_key() {
  for body in [
    r#"{"error":{"message":"Invalid model for test-key"}}"#,
    r#"{"message":"Invalid model"}"#,
    "Invalid model",
  ] {
    let response = http::Response::builder().status(400).body(body).unwrap();
    let error = responses::answer(response.into(), "Meta", "test-key")
      .await
      .unwrap_err();
    assert!(error.contains("Invalid model"));
    assert!(!error.contains("test-key"));
  }
}

#[test]
fn writers_send_free_text_with_the_selected_model_and_optional_effort() {
  for (provider, model, url) in [
    ("xai", "grok-4.5", "https://api.x.ai/v1/responses"),
    ("openai", "gpt-6.2-sol", "https://api.openai.com/v1/responses"),
    ("meta", "muse-spark-1.3", "https://api.meta.ai/v1/responses"),
  ] {
    assert!(BuiltinProviders.transcriber(provider, String::new()).is_some());
    assert!(
      BuiltinProviders
        .writer_text(provider, String::new(), model.to_owned(), None)
        .is_some()
    );
    let mut writer = WriterText {
      api: Api::for_provider(provider).unwrap(),
      api_key: "test-key".to_owned(),
      model: model.to_owned(),
      effort: Some("medium".to_owned()),
    };
    let request = |writer: &WriterText| {
      let request = writer
        .request(prompts::UPDATE_INSTRUCTIONS, "The transcript")
        .build()
        .unwrap();
      assert_eq!(request.url().as_str(), url);
      assert_eq!(request.timeout(), Some(&Duration::from_mins(5)));
      assert_eq!(request.method(), http::Method::POST);
      assert_eq!(request.headers()[http::header::AUTHORIZATION], "Bearer test-key");
      serde_json::from_slice::<Value>(request.body().unwrap().as_bytes().unwrap()).unwrap()
    };
    let body = request(&writer);
    assert_eq!(body["model"], model);
    assert_eq!(body["instructions"], prompts::UPDATE_INSTRUCTIONS);
    assert_eq!(body["input"][0]["content"][0]["text"], "The transcript");
    assert_eq!(body["store"], false);
    assert_eq!(body["reasoning"]["effort"], "medium");
    assert!(body["max_output_tokens"].as_u64().unwrap() >= 16_384);
    assert!(body.get("text").is_none() && body.get("tools").is_none());
    writer.effort = None;
    assert!(request(&writer).get("reasoning").is_none());
  }
}

#[test]
fn effort_ladders_distinguish_voice_text_and_unknown_models() {
  assert_eq!(efforts("xai", "grok-voice-latest"), ["none", "high"]);
  assert_eq!(efforts("xai", "grok-4.5"), ["low", "medium", "high"]);
  assert_eq!(efforts("xai", "future"), ["low", "medium", "high", "xhigh"]);
  assert_eq!(efforts("openai", "gpt-6-luna").first(), Some(&"none"));
  assert_eq!(efforts("openai", "future"), ["low", "medium", "high", "xhigh", "max"]);
  assert_eq!(
    efforts("meta", "muse-ember-1.1"),
    ["minimal", "low", "medium", "high", "xhigh", "max"]
  );
  assert_eq!(efforts("meta", "future"), efforts("meta", "muse-ember-1.1"));
  assert_eq!(efforts("unknown", "future"), <[&str; 0]>::default());
}
