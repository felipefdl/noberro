//! One-shot requests to the Muse text models over Meta's Responses API: background text work and questions about an
//! image. Errors never quote what Meta answered, since its message can repeat the request.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};

use super::super::context_usage::Meter;
use super::super::responses::{self, HTTP, META_API_BASE};
use super::super::{TextProvider, VisionImage, VisionProvider};
use crate::util::BoxFuture;

const TEXT_TIMEOUT: Duration = Duration::from_secs(90);
/// Reasoning counts toward these limits, and no Muse model can turn it off.
const TEXT_MAX_TOKENS: u32 = 4_000;
const VISION_TIMEOUT: Duration = Duration::from_secs(60);
const VISION_MAX_TOKENS: u32 = 1_500;
/// A pooled connection younger than this needs no warm-up.
const WARM_FOR: Duration = Duration::from_secs(60);

/// One-shot text requests to a Muse model, at minimal reasoning effort.
pub struct MetaText {
  api_key: String,
  model: String,
}

impl MetaText {
  /// `model` with `api_key`.
  pub const fn new(api_key: String, model: String) -> Self {
    Self { api_key, model }
  }

  async fn ask(&self, base: &str, instructions: &str, input: &str) -> Result<String, String> {
    let body = text_request(&self.model, instructions, input);
    let meter = Meter::start("Meta", &body);
    let result = responses::fetch(
      base,
      "Meta",
      "text",
      &self.api_key,
      body.to_string().into_bytes(),
      TEXT_TIMEOUT,
    )
    .await;
    if let Some(meter) = meter {
      meter.finish(&result);
    }
    responses::output_text(&result?).ok_or_else(|| "The text model gave no complete answer.".to_owned())
  }
}

impl TextProvider for MetaText {
  fn complete<'a>(&'a self, instructions: &'a str, input: &'a str) -> BoxFuture<'a, Result<String, String>> {
    Box::pin(self.ask(META_API_BASE, instructions, input))
  }
}

/// Answers questions about an image with a Muse model.
pub struct MetaVision {
  api_key: String,
  model: String,
  /// When a request last went out, for skipping warm-ups while the pooled connection is fresh.
  last_used: Mutex<Option<Instant>>,
}

impl MetaVision {
  /// `model` with `api_key`.
  pub const fn new(api_key: String, model: String) -> Self {
    Self {
      api_key,
      model,
      last_used: Mutex::new(None),
    }
  }

  fn touch(&self) -> bool {
    let mut last = self.last_used.lock().unwrap_or_else(PoisonError::into_inner);
    let warm = last.is_some_and(|at| at.elapsed() < WARM_FOR);
    *last = Some(Instant::now());
    warm
  }

  async fn ask(
    &self,
    base: &str,
    image: VisionImage<'_>,
    instructions: &str,
    question: &str,
  ) -> Result<String, String> {
    self.touch();
    let body = vision_request(&self.model, image, instructions, question)
      .to_string()
      .into_bytes();
    let bytes = responses::fetch(base, "Meta", "vision", &self.api_key, body, VISION_TIMEOUT).await?;
    responses::output_text(&bytes)
      .filter(|text| !text.is_empty())
      .ok_or_else(|| "The image model returned no text.".to_owned())
  }

  /// Opens a pooled connection with a cheap request, unless one was used within [`WARM_FOR`].
  async fn warm(&self) {
    if self.touch() {
      return;
    }
    let _ = HTTP
      .head(format!("{META_API_BASE}/models"))
      .timeout(Duration::from_secs(5))
      .send()
      .await;
  }
}

impl VisionProvider for MetaVision {
  fn describe<'a>(
    &'a self,
    image: VisionImage<'a>,
    instructions: &'a str,
    question: &'a str,
  ) -> BoxFuture<'a, Result<String, String>> {
    Box::pin(self.ask(META_API_BASE, image, instructions, question))
  }

  fn warm_up(&self) -> BoxFuture<'_, ()> {
    Box::pin(self.warm())
  }
}

/// The request for text work: `input` as the user turn, and a strict format when the app decodes the answer.
fn text_request(model: &str, instructions: &str, input: &str) -> Value {
  let mut request = json!({
    "model": model,
    "store": false,
    "instructions": instructions,
    "max_output_tokens": TEXT_MAX_TOKENS,
    "reasoning": {"effort": "minimal"},
    "input": [{"role": "user", "content": [{"type": "input_text", "text": input}]}],
  });
  if let (Some(format), Some(fields)) = (responses::format_for(instructions), request.as_object_mut()) {
    fields.insert("text".to_owned(), format);
  }
  request
}

/// The image as a data URL, then the question.
fn vision_request(model: &str, image: VisionImage<'_>, instructions: &str, question: &str) -> Value {
  let data = base64::engine::general_purpose::STANDARD.encode(image.bytes);
  json!({
    "model": model,
    "store": false,
    "instructions": instructions,
    "max_output_tokens": VISION_MAX_TOKENS,
    "reasoning": {"effort": "low"},
    "input": [{
      "role": "user",
      "content": [
        {"type": "input_image", "image_url": format!("data:{};base64,{data}", image.mime), "detail": "high"},
        {"type": "input_text", "text": question},
      ],
    }],
  })
}

#[cfg(test)]
mod tests;
