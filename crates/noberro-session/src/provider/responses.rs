//! The Responses HTTP API as the providers that speak it share it: one request, the text of its answer, and the
//! message of an error body.

use serde_json::{Value, json};

use super::context_usage::Meter;
use crate::prompts::{self, shorten};

/// Meta's API, for every Muse text model.
pub(super) const META_API_BASE: &str = "https://api.meta.ai/v1";
/// The most [`fetch`] reads of an answer.
const MAX_ANSWER_BYTES: usize = 16 << 20;

/// One HTTP client for every REST call, so connections are kept alive and reused.
pub(super) static HTTP: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
  reqwest::Client::builder()
    .pool_idle_timeout(std::time::Duration::from_secs(90))
    .tcp_keepalive(std::time::Duration::from_secs(30))
    .build()
    .unwrap_or_default()
});

/// Build a serialized Responses request. The caller chooses whether to read an error body: one for a chat
/// request can echo a tool credential or the person's message.
pub(super) fn post(base: &str, api_key: &str, body: Vec<u8>, timeout: std::time::Duration) -> reqwest::RequestBuilder {
  HTTP
    .post(format!("{base}/responses"))
    .bearer_auth(api_key)
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(body)
    .timeout(timeout)
}

/// The answer's bytes, or a failure in the app's own words that names `provider` and the `task` (`chat`): an error
/// body is never read, and an answer over [`MAX_ANSWER_BYTES`] is refused.
pub(super) async fn fetch(
  base: &str,
  provider: &str,
  task: &str,
  api_key: &str,
  body: Vec<u8>,
  timeout: std::time::Duration,
) -> Result<Vec<u8>, String> {
  let mut response = post(base, api_key, body, timeout).send().await.map_err(|error| {
    if error.is_timeout() {
      format!("The {task} request to {provider} timed out.")
    } else {
      format!("Could not reach {provider} for {task}.")
    }
  })?;
  let status = response.status();
  if !status.is_success() {
    return Err(format!(
      "{provider} rejected the {task} request (HTTP {}).",
      status.as_u16()
    ));
  }
  let too_large = || format!("The {task} response from {provider} was too large.");
  if response
    .content_length()
    .is_some_and(|length| usize::try_from(length).map_or(true, |length| length > MAX_ANSWER_BYTES))
  {
    return Err(too_large());
  }
  let mut bytes = Vec::new();
  while let Some(chunk) = response
    .chunk()
    .await
    .map_err(|_| format!("The {task} model returned an unreadable response."))?
  {
    if chunk.len() > MAX_ANSWER_BYTES - bytes.len() {
      return Err(too_large());
    }
    bytes.extend_from_slice(&chunk);
  }
  Ok(bytes)
}

/// The answer's bytes or why the request failed, naming `provider`. A background context request logs its usage
/// ([`super::context_usage`]).
pub(super) async fn create(
  base: &str,
  provider: &str,
  api_key: &str,
  body: &Value,
  timeout: std::time::Duration,
) -> Result<Vec<u8>, String> {
  let meter = Meter::start(provider, body);
  let request = post(base, api_key, body.to_string().into_bytes(), timeout);
  let result = send(request, provider, api_key).await;
  if let Some(meter) = meter {
    meter.finish(&result);
  }
  result
}

pub(super) async fn send(request: reqwest::RequestBuilder, provider: &str, api_key: &str) -> Result<Vec<u8>, String> {
  let response = request.send().await.map_err(|error| error.to_string())?;
  answer(response, provider, api_key).await
}

/// A provider can repeat a rejected bearer token even in a JSON error message.
pub(super) async fn answer(response: reqwest::Response, provider: &str, api_key: &str) -> Result<Vec<u8>, String> {
  let status = response.status();
  let bytes = response.bytes().await.map_err(|error| error.to_string())?;
  if !status.is_success() {
    let mut message = api_message(&bytes);
    if !api_key.is_empty() && message.contains(api_key) {
      message = message.replace(api_key, "[redacted]");
    }
    return Err(format!("{provider} {}: {message}", status.as_u16()));
  }
  Ok(bytes.to_vec())
}

/// The value of a request's `text` field for the background tasks whose answer the app decodes; `None` for a task
/// that answers in prose.
pub(super) fn format_for(instructions: &str) -> Option<Value> {
  let (name, properties) = match instructions {
    prompts::UPDATE_INSTRUCTIONS | prompts::NOTIFICATION_INSTRUCTIONS => (
      "agent_report",
      json!({
        "digest": {"type": "string"},
        "kind": {"type": "string", "enum": ["routine", "decision", "blocked", "completed"]},
        "summary": {"type": "string"},
      }),
    ),
    prompts::TIMER_INSTRUCTIONS => (
      "timer_review",
      json!({"summary": {"type": "string"}, "rearm": {"type": "boolean"}}),
    ),
    prompts::UNKEPT_PROMISE_JUDGE => ("backend_needed", json!({"needed": {"type": "boolean"}})),
    _ => return None,
  };
  // Strict formats require every property to be listed.
  let required: Value = properties
    .as_object()
    .into_iter()
    .flat_map(|fields| fields.keys().map(String::as_str))
    .collect();
  Some(json!({
    "format": {
      "type": "json_schema",
      "name": name,
      "strict": true,
      "schema": {
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
      },
    },
  }))
}

/// Only an explicit, well-formed verdict can start work the speaker did not hand over.
pub(super) fn promise_verdict(text: &str) -> Option<bool> {
  #[derive(serde::Deserialize)]
  #[serde(deny_unknown_fields)]
  struct Verdict {
    needed: bool,
  }
  serde_json::from_str::<Verdict>(text).ok().map(|verdict| verdict.needed)
}

/// The `output_text` of every `message` in a Responses API answer, joined, and empty when a complete answer has none.
/// `None` when the answer was cut short or refused: part of one must not replace the memory or pass for a whole report.
pub(super) fn output_text(body: &[u8]) -> Option<String> {
  let value: Value = serde_json::from_slice(body).ok()?;
  let output = value.get("output")?.as_array()?;
  if unfinished(&value)
    || output
      .iter()
      .any(|item| is_message(item) && (unfinished(item) || refuses(item)))
  {
    tracing::info!("a model's answer was cut short or refused");
    return None;
  }
  Some(text_from_output(output).unwrap_or_default())
}

fn is_message(item: &Value) -> bool {
  item.get("type").and_then(Value::as_str) == Some("message")
}

/// Whether a response or one of its items says it is anything but complete.
fn unfinished(item: &Value) -> bool {
  item
    .get("status")
    .and_then(Value::as_str)
    .is_some_and(|status| status != "completed")
}

fn refuses(message: &Value) -> bool {
  message.get("content").and_then(Value::as_array).is_some_and(|parts| {
    parts
      .iter()
      .any(|part| part.get("type").and_then(Value::as_str) == Some("refusal"))
  })
}

/// The visible answer, excluding reasoning and tool items. Commentary, such as a line said before a web search,
/// counts only when there is nothing else.
pub(super) fn text_from_output(output: &[Value]) -> Option<String> {
  let said = |commentary: bool| {
    let text: String = output
      .iter()
      .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
      .filter(|item| (item.get("phase").and_then(Value::as_str) == Some("commentary")) == commentary)
      .filter_map(|item| item.get("content").and_then(Value::as_array))
      .flatten()
      .filter(|part| part.get("type").and_then(Value::as_str) == Some("output_text"))
      .filter_map(|part| part.get("text").and_then(Value::as_str))
      .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
  };
  said(false).or_else(|| said(true))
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

#[cfg(test)]
mod tests {
  use super::*;

  fn answer(status: &str, item_status: &str, part: &Value) -> Vec<u8> {
    json!({
      "status": status,
      "output": [
        {"type": "reasoning", "summary": []},
        {"type": "message", "status": item_status, "content": [{"type": "output_text", "text": "Behavior: "}, part]},
      ],
    })
    .to_string()
    .into_bytes()
  }

  #[test]
  fn a_cut_or_refused_answer_gives_no_text() {
    let text = json!({"type": "output_text", "text": "be brief."});
    assert_eq!(
      output_text(&answer("completed", "completed", &text)).as_deref(),
      Some("Behavior: be brief.")
    );
    assert_eq!(output_text(&answer("incomplete", "completed", &text)), None);
    assert_eq!(output_text(&answer("failed", "completed", &text)), None);
    assert_eq!(output_text(&answer("completed", "incomplete", &text)), None);
    let refusal = json!({"type": "refusal", "refusal": "I can't help with that."});
    assert_eq!(output_text(&answer("completed", "completed", &refusal)), None);
    let nothing = json!({"status": "completed", "output": [{"type": "reasoning", "summary": []}]});
    assert_eq!(
      output_text(nothing.to_string().as_bytes()).as_deref(),
      Some(""),
      "a complete answer with nothing to say is no failure"
    );
  }

  #[test]
  fn decoded_tasks_get_a_strict_format_and_prose_tasks_none() {
    for (instructions, fields) in [
      (prompts::UPDATE_INSTRUCTIONS, vec!["digest", "kind", "summary"]),
      (prompts::NOTIFICATION_INSTRUCTIONS, vec!["digest", "kind", "summary"]),
      (prompts::TIMER_INSTRUCTIONS, vec!["rearm", "summary"]),
      (prompts::UNKEPT_PROMISE_JUDGE, vec!["needed"]),
    ] {
      let text = format_for(instructions).unwrap();
      let format = &text["format"];
      assert_eq!(format["type"], "json_schema");
      assert_eq!(format["strict"], true);
      assert_eq!(format["schema"]["additionalProperties"], false);
      let mut required: Vec<_> = format["schema"]["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field.as_str().unwrap())
        .collect();
      required.sort_unstable();
      assert_eq!(required, fields);
    }
    assert_eq!(format_for(prompts::COMPACT_INSTRUCTIONS), None);
  }

  #[test]
  fn commentary_is_dropped_once_there_is_an_answer() {
    let message = |phase: Value, text: &str| json!({"type": "message", "phase": phase, "content": [{"type": "output_text", "text": text}]});
    let search = json!({"type": "web_search_call", "status": "completed"});
    let preamble = message(json!("commentary"), "Let me look.");
    let answer = message(Value::Null, "Leclerc won.");
    assert_eq!(
      text_from_output(&[preamble.clone(), search.clone(), answer]).as_deref(),
      Some("Leclerc won.")
    );
    assert_eq!(text_from_output(&[preamble, search]).as_deref(), Some("Let me look."));
  }
}
