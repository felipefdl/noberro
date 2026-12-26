//! The Muse voices and their samples: the documented voices once the key is known to reach the voice model, and one
//! voice speaking a sentence.

mod voices;

use std::time::Duration;

use serde_json::{Value, json};

use super::super::responses::HTTP;
use super::super::{CatalogError, SampleText, VoiceOption};
use super::{DEFAULT_VOICE, VOICE_MODEL, wire};
use crate::audio::{Pcm, SAMPLE_RATE};
use crate::prompts;

const MODELS_URL: &str = "https://api.meta.ai/v1/models";
/// How long the key check of [`voices`] may take.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(20);
/// Most bytes of the model list that are read.
const MAX_MODELS_BYTES: usize = 1 << 20;
/// How long a voice sample may take, from dialing to the end of its speech.
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Most audio a voice sample keeps, should the voice model go on: 15 s.
const SAMPLE_MAX: usize = 360_000;

/// The documented voices, the default one first, once `GET /v1/models` shows `api_key` works and reaches the voice
/// model.
pub async fn voices(api_key: &str) -> Result<Vec<VoiceOption>, CatalogError> {
  let unreachable = |error: reqwest::Error| CatalogError(format!("Meta could not be reached: {error}"));
  let mut response = HTTP
    .get(MODELS_URL)
    .bearer_auth(api_key)
    .timeout(CATALOG_TIMEOUT)
    .send()
    .await
    .map_err(unreachable)?;
  let status = response.status();
  if !status.is_success() {
    // The status alone: an error body can repeat part of the key.
    return Err(CatalogError(format!("Meta answered {status}")));
  }
  let mut body = Vec::new();
  while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
    if chunk.len() > MAX_MODELS_BYTES - body.len() {
      return Err(CatalogError("Meta's model list was too large".to_owned()));
    }
    body.extend_from_slice(&chunk);
  }
  check_voice_model(&body)?;
  Ok(documented_voices())
}

/// Whether the model list in `body` has the voice model.
fn check_voice_model(body: &[u8]) -> Result<(), CatalogError> {
  #[derive(serde::Deserialize)]
  struct Models {
    data: Vec<Model>,
  }
  #[derive(serde::Deserialize)]
  struct Model {
    id: String,
  }
  let models: Models =
    serde_json::from_slice(body).map_err(|_| CatalogError("Meta's model list could not be read".to_owned()))?;
  if models.data.iter().any(|model| model.id == VOICE_MODEL) {
    Ok(())
  } else {
    Err(CatalogError(format!("this Meta key has no access to {VOICE_MODEL}")))
  }
}

fn documented_voices() -> Vec<VoiceOption> {
  let mut options: Vec<_> = voices::GROUPS
    .iter()
    .flat_map(|group| {
      group.voices.iter().map(|&(id, presentation, tone)| VoiceOption {
        id: id.to_owned(),
        name: capitalize(id),
        summary: format!("{presentation} · {} · {tone}", group.language),
      })
    })
    .collect();
  // A stable sort: the others keep Meta's order.
  options.sort_by_key(|voice| voice.id != DEFAULT_VOICE);
  options
}

fn capitalize(id: &str) -> String {
  let mut chars = id.chars();
  chars
    .next()
    .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// `voice` speaking `text`, from a short voice session without delegation, as Meta's cookbook records speech: a
/// developer instruction asks for the sentence word for word, and `response.create` has it spoken. The session is
/// billed while it is open, and dropping it closes it.
pub async fn voice_sample(api_key: &str, voice: &str, text: &SampleText) -> Result<Pcm, CatalogError> {
  tokio::time::timeout(SAMPLE_TIMEOUT, speak(api_key, voice, text))
    .await
    .unwrap_or_else(|_| Err(CatalogError(format!("Muse did not speak as {voice} in time"))))
}

async fn speak(api_key: &str, voice: &str, text: &SampleText) -> Result<Pcm, CatalogError> {
  let mut session = wire::Voice::connect(api_key, VOICE_MODEL, sample_session(voice, text))
    .await
    .map_err(CatalogError)?;
  let instruction = json!({
    "item": {
      "type": "instruction",
      "role": "developer",
      "content": [{"type": "input_text", "text": prompts::voice_sample_request(text.text)}],
    },
  });
  session
    .send("conversation.item.create", instruction)
    .await
    .map_err(CatalogError)?;
  session.send("response.create", json!({})).await.map_err(CatalogError)?;
  let mut speech = Pcm::new();
  loop {
    let message = session.recv().await.map_err(CatalogError)?;
    if hear(&mut speech, &message, voice)? {
      return Ok(speech);
    }
  }
}

/// The `session` of a voice sample: the voice, no delegation and no tools.
fn sample_session(voice: &str, text: &SampleText) -> Value {
  let format = json!({"type": "audio/pcm", "rate": SAMPLE_RATE});
  json!({
    "instructions": prompts::voice_sample_instructions(text.language),
    "audio": {
      "input": {
        "format": format,
        "turn_detection": {
          "create_response": true,
          "vad_settings": {"type": "native_vad", "endpointing_delay_ms": 600},
        },
      },
      "output": {"format": format, "voice": voice},
    },
  })
}

/// Takes one server message into `speech`; `true` once the sample is whole.
fn hear(speech: &mut Pcm, message: &Value, voice: &str) -> Result<bool, CatalogError> {
  match message.get("type").and_then(Value::as_str) {
    Some("response.output_audio.delta") => {
      let pcm = wire::decode_audio(message).map_err(CatalogError)?;
      let room = SAMPLE_MAX - speech.len();
      speech.extend(pcm.into_iter().take(room));
      Ok(speech.len() == SAMPLE_MAX)
    }
    Some("response.done") => {
      let status = message.get("status").and_then(Value::as_str);
      if status.is_some_and(|status| status != "completed") {
        return Err(CatalogError(format!("Muse did not finish speaking as {voice}")));
      }
      if speech.is_empty() {
        return Err(CatalogError(format!("Muse sent no speech for {voice}")));
      }
      Ok(true)
    }
    Some("safety_violation") => Err(CatalogError(format!(
      "Meta's safety checks blocked the sample of {voice}"
    ))),
    _ => Ok(false),
  }
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeSet;

  use base64::Engine as _;

  use super::*;

  fn audio(samples: usize) -> Value {
    let bytes: Vec<u8> = std::iter::repeat_n(1000_i16.to_le_bytes(), samples).flatten().collect();
    json!({
      "type": "response.output_audio.delta",
      "delta": base64::engine::general_purpose::STANDARD.encode(bytes),
    })
  }

  fn done(status: &str) -> Value {
    json!({"type": "response.done", "status": status})
  }

  #[test]
  fn the_voices_start_with_the_default_and_none_is_listed_twice() {
    let voices = documented_voices();
    assert_eq!(voices.first().map(|voice| voice.id.as_str()), Some(DEFAULT_VOICE));
    let ids: BTreeSet<_> = voices.iter().map(|voice| voice.id.as_str()).collect();
    assert_eq!(ids.len(), voices.len());
  }

  #[test]
  fn a_voice_says_its_presentation_language_and_tone() {
    let voices = documented_voices();
    let shown = |id: &str| {
      let voice = voices.iter().find(|voice| voice.id == id).unwrap();
      (voice.name.as_str(), voice.summary.as_str())
    };
    assert_eq!(shown("jade"), ("Jade", "Feminine · English (US) · Rounded, smooth"));
    assert_eq!(shown("cedar"), ("Cedar", "Masculine · French (France) · Gentle, warm"));
  }

  #[test]
  fn every_documented_language_has_voices() {
    let languages: BTreeSet<_> = voices::GROUPS
      .iter()
      .filter(|group| !group.voices.is_empty())
      .map(|group| group.language)
      .collect();
    let documented = BTreeSet::from([
      "Chinese (China)",
      "English (US)",
      "French (France)",
      "German (Germany)",
      "Hindi (India)",
      "Italian (Italy)",
      "Japanese (Japan)",
      "Korean (South Korea)",
      "Malay (Malaysia)",
      "Portuguese (Brazil)",
      "Portuguese (Portugal)",
      "Spanish (Mexico)",
      "Spanish (Spain)",
    ]);
    assert_eq!(languages, documented);
  }

  #[test]
  fn a_key_works_only_when_it_reaches_the_voice_model() {
    let list = |id: &str| json!({"object": "list", "data": [{"id": "muse-spark-1.3"}, {"id": id}]}).to_string();
    assert!(check_voice_model(list(VOICE_MODEL).as_bytes()).is_ok());
    let error = check_voice_model(list("muse-realtime-voice-9").as_bytes()).unwrap_err();
    assert!(error.to_string().contains("no access"), "{error}");
    let error = check_voice_model(b"<html>private</html>").unwrap_err();
    assert!(!error.to_string().contains("private"), "{error}");
  }

  #[test]
  fn a_sample_is_every_chunk_up_to_the_end_of_the_reply() {
    let mut speech = Pcm::new();
    for message in [json!({"type": "response.created"}), audio(480), audio(240)] {
      assert!(!hear(&mut speech, &message, "jade").unwrap());
    }
    assert!(hear(&mut speech, &done("completed"), "jade").unwrap());
    assert_eq!(speech, [1000; 720]);
  }

  #[test]
  fn a_sample_that_goes_on_is_cut() {
    let mut speech = vec![1; SAMPLE_MAX - 10];
    assert!(hear(&mut speech, &audio(480), "jade").unwrap());
    assert_eq!(speech.len(), SAMPLE_MAX);
  }

  #[test]
  fn a_reply_that_failed_or_said_nothing_is_no_sample() {
    assert!(hear(&mut vec![1; 480], &done("failed"), "jade").is_err());
    assert!(hear(&mut Pcm::new(), &done("completed"), "jade").is_err());
  }
}
