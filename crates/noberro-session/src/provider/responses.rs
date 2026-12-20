//! The Responses HTTP API as the providers that speak it share it: one request, the text of its answer, and the
//! message of an error body.

use serde_json::Value;

use crate::prompts::shorten;

/// One HTTP client for every REST call, so connections are kept alive and reused.
pub(super) static HTTP: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
  reqwest::Client::builder()
    .pool_idle_timeout(std::time::Duration::from_secs(90))
    .tcp_keepalive(std::time::Duration::from_secs(30))
    .build()
    .unwrap_or_default()
});

/// `POST {base}/responses` with `body` on the shared client; the answer's bytes, or why it failed, naming
/// `provider`.
pub(super) async fn create(
  base: &str,
  provider: &str,
  api_key: &str,
  body: &Value,
  timeout: std::time::Duration,
) -> Result<Vec<u8>, String> {
  let response = HTTP
    .post(format!("{base}/responses"))
    .bearer_auth(api_key)
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(body.to_string())
    .timeout(timeout)
    .send()
    .await
    .map_err(|error| error.to_string())?;
  let status = response.status();
  let bytes = response.bytes().await.map_err(|error| error.to_string())?;
  if !status.is_success() {
    return Err(format!("{provider} {}: {}", status.as_u16(), api_message(&bytes)));
  }
  Ok(bytes.to_vec())
}

/// The `output_text` of every `message` in a Responses API answer, joined.
pub(super) fn output_text(body: &[u8]) -> Option<String> {
  let value: Value = serde_json::from_slice(body).ok()?;
  let text: String = value
    .get("output")?
    .as_array()?
    .iter()
    .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
    .filter_map(|item| item.get("content").and_then(Value::as_array))
    .flatten()
    .filter(|part| part.get("type").and_then(Value::as_str) == Some("output_text"))
    .filter_map(|part| part.get("text").and_then(Value::as_str))
    .collect();
  let text = text.trim();
  (!text.is_empty()).then(|| text.to_owned())
}

/// The `error.message`, `error`, or `message` of an API error body, else the start of the body.
pub(super) fn api_message(body: &[u8]) -> String {
  if let Ok(value) = serde_json::from_slice::<Value>(body) {
    let message = value
      .get("error")
      .and_then(|error| error.get("message").or(Some(error)))
      .and_then(Value::as_str)
      .or_else(|| value.get("message").and_then(Value::as_str));
    if let Some(message) = message {
      return message.to_owned();
    }
  }
  shorten(&String::from_utf8_lossy(body), 300)
}
