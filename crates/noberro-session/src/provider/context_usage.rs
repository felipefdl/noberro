//! What the background context about agents takes at a provider: the digests and the reviews of agent updates,
//! apart from voice, chat, and every other text task.
//!
//! Each request leaves exactly one INFO event, [`EVENT`], so its fields add up over a log:
//!
//! - `provider`, `model`, and `task` (`digest`, `update_review`, or `notification_review`).
//! - `outcome`: `answered` (a response came, a cut or refused one included), `failed`, or `cancelled` (dropped before
//!   its response). The last two may still be billed, so their usage is unknown, not zero.
//! - `usage`: `reported` when the provider gave the input and output tokens, else `unknown`.
//! - `input_tokens`, of which `cached_input_tokens` and `cache_write_tokens`; `output_tokens`; and `reasoning_tokens`,
//!   as the provider's own breakdown of the output. A count it did not give is left out.
//! - `cost`: `charged` (the provider's own figure), `estimated` (from its published prices), or `unknown`.
//! - `cost_usd_ticks`: that cost, 10,000,000,000 to the US dollar; left out when it is unknown.
//!
//! No event holds an instruction, an input, an answer, an error, an agent, or a key.

use serde_json::Value;

use crate::prompts;

/// The message of the event.
const EVENT: &str = "background context usage";

/// One request's usage, logged when this is dropped.
pub(super) struct Meter<'a> {
  provider: &'a str,
  model: &'a str,
  task: &'static str,
  outcome: &'static str,
  tokens: Tokens,
  cost: Cost,
}

#[derive(Default)]
struct Tokens {
  input: Option<u64>,
  cached: Option<u64>,
  cache_write: Option<u64>,
  output: Option<u64>,
  reasoning: Option<u64>,
}

/// In ticks, 10,000,000,000 to the US dollar.
#[derive(Debug, PartialEq, Eq)]
enum Cost {
  Charged(u64),
  Estimated(u64),
  Unknown,
}

impl<'a> Meter<'a> {
  /// The meter of a Responses request about to be sent, or `None` for one that is not background context.
  pub(super) fn start(provider: &'a str, request: &'a Value) -> Option<Self> {
    Some(Self {
      provider,
      model: request.get("model").and_then(Value::as_str).unwrap_or_default(),
      task: task(request.get("instructions")?.as_str()?)?,
      outcome: "cancelled",
      tokens: Tokens::default(),
      cost: Cost::Unknown,
    })
  }

  /// Logs the request with what its response says it took.
  pub(super) fn finish(mut self, result: &Result<Vec<u8>, String>) {
    let Ok(body) = result else {
      self.outcome = "failed";
      return;
    };
    self.outcome = "answered";
    if let Ok(response) = serde_json::from_slice::<Value>(body) {
      self.tokens = Tokens::of(&response);
      self.cost = cost(self.model, &response, &self.tokens);
    }
  }
}

impl Drop for Meter<'_> {
  fn drop(&mut self) {
    let usage = if self.tokens.input.is_some() && self.tokens.output.is_some() {
      "reported"
    } else {
      "unknown"
    };
    let (cost, cost_usd_ticks) = match self.cost {
      Cost::Charged(ticks) => ("charged", Some(ticks)),
      Cost::Estimated(ticks) => ("estimated", Some(ticks)),
      Cost::Unknown => ("unknown", None),
    };
    tracing::info!(
      provider = self.provider,
      model = self.model,
      task = self.task,
      outcome = self.outcome,
      usage,
      input_tokens = self.tokens.input,
      cached_input_tokens = self.tokens.cached,
      cache_write_tokens = self.tokens.cache_write,
      output_tokens = self.tokens.output,
      reasoning_tokens = self.tokens.reasoning,
      cost,
      cost_usd_ticks,
      "{EVENT}"
    );
  }
}

impl Tokens {
  fn of(response: &Value) -> Self {
    let count = |field: &str| response.pointer(field).and_then(Value::as_u64);
    Self {
      input: count("/usage/input_tokens"),
      cached: count("/usage/input_tokens_details/cached_tokens"),
      cache_write: count("/usage/input_tokens_details/cache_write_tokens"),
      output: count("/usage/output_tokens"),
      reasoning: count("/usage/output_tokens_details/reasoning_tokens"),
    }
  }
}

/// The background context task `instructions` are for. Timer checks, speech and screen reviews, the judge of an
/// answer, and memory compaction are other work.
fn task(instructions: &str) -> Option<&'static str> {
  match instructions {
    prompts::DIGEST_INSTRUCTIONS => Some("digest"),
    prompts::UPDATE_INSTRUCTIONS => Some("update_review"),
    prompts::NOTIFICATION_INSTRUCTIONS => Some("notification_review"),
    _ => None,
  }
}

/// xAI puts what it charged in every response, in ticks (<https://docs.x.ai/developers/cost-tracking>); `OpenAI`
/// gives tokens only.
fn cost(model: &str, response: &Value, tokens: &Tokens) -> Cost {
  response
    .pointer("/usage/cost_in_usd_ticks")
    .and_then(Value::as_u64)
    .map(Cost::Charged)
    .or_else(|| estimate(model, response, tokens).map(Cost::Estimated))
    .unwrap_or(Cost::Unknown)
}

/// The most input tokens the short-context prices cover.
const SHORT_CONTEXT_TOKENS: u64 = 272_000;

/// `OpenAI`'s standard short-context prices from <https://developers.openai.com/api/docs/pricing>. Per million tokens,
/// `gpt-6-luna` costs $0.10 for input, $0.01 for cached input, $0.125 for a 30-minute cache write (the default
/// lifetime, which no request here changes), and $0.50 for output. `None` when the response does not establish that
/// those prices apply, or leaves out a count they need.
fn estimate(model: &str, response: &Value, tokens: &Tokens) -> Option<u64> {
  let standard = response.get("service_tier").and_then(Value::as_str) == Some("default");
  let input = tokens.input?;
  if model != "gpt-6-luna" || !standard || input > SHORT_CONTEXT_TOKENS {
    return None;
  }
  let (cached, written) = (tokens.cached?, tokens.cache_write?);
  let uncached = input.checked_sub(cached)?.checked_sub(written)?;
  let output = tokens.output?.checked_mul(5_000)?;
  (uncached * 1_000 + cached * 100 + written * 1_250).checked_add(output)
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeMap;
  use std::sync::{Arc, Mutex};
  use std::time::Duration;

  use serde_json::json;
  use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
  use tokio::net::TcpListener;
  use tracing::field::{Field, Visit};
  use tracing::span;

  use super::*;
  use crate::provider::responses;

  type Fields = BTreeMap<String, String>;

  /// Collects this module's events.
  #[derive(Clone, Default)]
  struct Log(Arc<Mutex<Vec<Fields>>>);

  impl Log {
    fn take(&self) -> Vec<Fields> {
      std::mem::take(&mut self.0.lock().unwrap())
    }
  }

  impl tracing::Subscriber for Log {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
      metadata.target().ends_with("::context_usage")
    }

    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
      span::Id::from_u64(1)
    }

    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}

    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
      let mut fields = Collected::default();
      event.record(&mut fields);
      self.0.lock().unwrap().push(fields.0);
    }

    fn enter(&self, _: &span::Id) {}

    fn exit(&self, _: &span::Id) {}
  }

  #[derive(Default)]
  struct Collected(Fields);

  impl Visit for Collected {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
      self.0.insert(field.name().to_owned(), format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
      self.0.insert(field.name().to_owned(), value.to_owned());
    }
  }

  fn fields(expected: &[(&str, &str)]) -> Fields {
    expected
      .iter()
      .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
      .collect()
  }

  fn request(model: &str, instructions: &str) -> Value {
    json!({"model": model, "instructions": instructions, "input": "Jordan Park's screen"})
  }

  /// A local server that answers one request with `status` and `body`.
  async fn answering(status: &'static str, body: Value) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
      let (mut socket, _) = listener.accept().await.unwrap();
      let mut received = Vec::new();
      loop {
        socket.read_buf(&mut received).await.unwrap();
        let text = String::from_utf8_lossy(&received);
        if let Some((_, sent)) = text.split_once("\r\n\r\n")
          && serde_json::from_str::<Value>(sent).is_ok()
        {
          break;
        }
      }
      let body = body.to_string();
      let head = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
      );
      socket.write_all((head + &body).as_bytes()).await.unwrap();
    });
    base
  }

  async fn send(base: &str, provider: &str, body: &Value) -> Result<Vec<u8>, String> {
    responses::create(base, provider, "secret-key", body, Duration::from_secs(5)).await
  }

  fn openai_response() -> Value {
    json!({
      "status": "incomplete",
      "service_tier": "default",
      "output": [],
      "usage": {
        "input_tokens": 2_000,
        "input_tokens_details": {"cached_tokens": 500, "cache_write_tokens": 1_000},
        "output_tokens": 100,
        "output_tokens_details": {"reasoning_tokens": 40},
      },
    })
  }

  fn cost_of(model: &str, response: &Value) -> Cost {
    cost(model, response, &Tokens::of(response))
  }

  #[tokio::test]
  async fn a_cut_openai_answer_is_logged_once_with_its_estimate() {
    let log = Log::default();
    let _guard = tracing::subscriber::set_default(log.clone());
    let base = answering("200 OK", openai_response()).await;
    let body = request("gpt-6-luna", prompts::DIGEST_INSTRUCTIONS);
    send(&base, "OpenAI", &body).await.unwrap();
    // The whole event: nothing else about the request may reach the log.
    assert_eq!(
      log.take(),
      [fields(&[
        ("message", EVENT),
        ("provider", "OpenAI"),
        ("model", "gpt-6-luna"),
        ("task", "digest"),
        ("outcome", "answered"),
        ("usage", "reported"),
        ("input_tokens", "2000"),
        ("cached_input_tokens", "500"),
        ("cache_write_tokens", "1000"),
        ("output_tokens", "100"),
        ("reasoning_tokens", "40"),
        ("cost", "estimated"),
        // 500 uncached, 500 cached, 1,000 written, and 100 output tokens.
        ("cost_usd_ticks", "2300000"),
      ])]
    );
  }

  #[tokio::test]
  async fn an_xai_review_is_logged_with_what_it_was_charged() {
    let log = Log::default();
    let _guard = tracing::subscriber::set_default(log.clone());
    let response = json!({"usage": {
      "input_tokens": 199,
      "input_tokens_details": {"cached_tokens": 0},
      "output_tokens": 1,
      "cost_in_usd_ticks": 158_500,
    }});
    let base = answering("200 OK", response).await;
    let body = request("grok-4.5", prompts::UPDATE_INSTRUCTIONS);
    send(&base, "xAI", &body).await.unwrap();
    assert_eq!(
      log.take(),
      [fields(&[
        ("message", EVENT),
        ("provider", "xAI"),
        ("model", "grok-4.5"),
        ("task", "update_review"),
        ("outcome", "answered"),
        ("usage", "reported"),
        ("input_tokens", "199"),
        ("cached_input_tokens", "0"),
        ("output_tokens", "1"),
        ("cost", "charged"),
        ("cost_usd_ticks", "158500"),
      ])]
    );
  }

  #[tokio::test]
  async fn a_request_without_a_response_is_unknown_and_logged_once() {
    let log = Log::default();
    let _guard = tracing::subscriber::set_default(log.clone());
    let body = request("grok-4.5", prompts::NOTIFICATION_INSTRUCTIONS);
    let unknown = |outcome| {
      fields(&[
        ("message", EVENT),
        ("provider", "xAI"),
        ("model", "grok-4.5"),
        ("task", "notification_review"),
        ("outcome", outcome),
        ("usage", "unknown"),
        ("cost", "unknown"),
      ])
    };

    let base = answering("500 Internal Server Error", json!({"error": "Jordan Park"})).await;
    send(&base, "xAI", &body).await.unwrap_err();
    assert_eq!(log.take(), [unknown("failed")]);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::select! {
      biased;
      _ = send(&base, "xAI", &body) => panic!("nothing answers"),
      () = tokio::task::yield_now() => {}
    }
    assert_eq!(log.take(), [unknown("cancelled")]);
  }

  #[test]
  fn other_text_work_is_not_background_context() {
    for instructions in [
      prompts::COMPACT_INSTRUCTIONS,
      prompts::TIMER_INSTRUCTIONS,
      prompts::UNKEPT_PROMISE_JUDGE,
      prompts::SPEECH_REVIEW,
      prompts::VOICE_ADDRESS,
      prompts::SCREEN_REVIEW,
      prompts::VISION_INSTRUCTIONS,
    ] {
      assert!(Meter::start("xAI", &request("grok-4.5", instructions)).is_none());
    }
  }

  #[test]
  fn a_cost_without_a_verified_price_is_unknown() {
    let response = openai_response();
    assert_eq!(cost_of("gpt-6-luna", &response), Cost::Estimated(2_300_000));
    assert_eq!(cost_of("gpt-6.1-terra", &response), Cost::Unknown);
    // An xAI response without its charge has no price to fall back on.
    assert_eq!(cost_of("grok-4.5", &response), Cost::Unknown);
    for (field, value) in [
      ("/service_tier", json!("priority")),
      ("/service_tier", Value::Null),
      ("/usage", Value::Null),
      ("/usage/input_tokens", json!(272_001)),
      ("/usage/input_tokens", json!(1_000)),
      ("/usage/output_tokens", Value::Null),
      ("/usage/input_tokens_details/cached_tokens", Value::Null),
      ("/usage/input_tokens_details/cache_write_tokens", Value::Null),
    ] {
      let mut response = openai_response();
      *response.pointer_mut(field).unwrap() = value;
      assert_eq!(cost_of("gpt-6-luna", &response), Cost::Unknown, "{field}");
    }
  }
}
