//! One-shot writers upload one finished recording, then make a free-text Responses request.

use std::io::Cursor;
use std::time::Duration;

use hound::{SampleFormat, WavSpec, WavWriter};
use noberro_audio::{PullResampler, SAMPLE_RATE, sample_from_i16, sample_to_i16};
use reqwest::multipart::{Form, Part};
use serde_json::json;

use super::chat::Api;
use super::{TextProvider, Transcriber, responses};
use crate::util::BoxFuture;

const fn upload_timeout(bytes: u64) -> Duration {
  // At 1 Mbit/s allow time for the transfer as well as the provider's response.
  Duration::from_secs(90 + bytes.div_ceil(125_000))
}

pub(super) struct WriterText {
  pub api: Api,
  pub api_key: String,
  pub model: String,
  pub effort: Option<String>,
}

impl WriterText {
  fn request(&self, instructions: &str, input: &str) -> reqwest::RequestBuilder {
    // No background-task schema, even if the writer's instruction happens to match one.
    let mut body = json!({
      "model": self.model,
      "store": false,
      "instructions": instructions,
      "input": [{"role": "user", "content": [{"type": "input_text", "text": input}]}],
      "max_output_tokens": 32_768,
    });
    if let (Some(effort), Some(fields)) = (&self.effort, body.as_object_mut()) {
      fields.insert("reasoning".to_owned(), json!({"effort": effort}));
    }
    responses::post(
      self.api.endpoint().0,
      &self.api_key,
      body.to_string().into_bytes(),
      Duration::from_mins(5),
    )
  }
}

impl TextProvider for WriterText {
  fn complete<'a>(&'a self, instructions: &'a str, input: &'a str) -> BoxFuture<'a, Result<String, String>> {
    Box::pin(async move {
      let request = self.request(instructions, input);
      let bytes = responses::send(request, self.api.endpoint().1, &self.api_key).await?;
      responses::output_text(&bytes).ok_or_else(|| "The text model gave no complete answer.".to_owned())
    })
  }
}

pub(super) struct Recording {
  pub api: Api,
  pub api_key: String,
}

impl Recording {
  fn request(&self, audio: &[i16], hint: Option<&str>) -> Result<reqwest::RequestBuilder, String> {
    let (base, _) = self.api.endpoint();
    let hint = hint.map(str::trim).filter(|code| !code.is_empty());
    let language = hint.and_then(|tag| tag.split('-').next()).map(str::to_ascii_lowercase);
    let mut form = Form::new();
    let (path, field) = match self.api {
      // <https://docs.x.ai/developers/model-capabilities/audio/speech-to-text>
      // xAI ignores options after the file. Most languages take just the primary subtag.
      Api::Xai => {
        form = form.text("model", "grok-voice-transcribe-2.0");
        if let Some(code) = language {
          let regional = ["pt-BR", "pt-PT", "es-MX", "es-ES", "ar-AE", "ar-SA", "ar-EG"]
            .into_iter()
            .find(|region| hint.is_some_and(|tag| region.eq_ignore_ascii_case(tag)));
          form = form.text("language", regional.map_or(code, str::to_owned));
        }
        ("stt", "file")
      }
      // <https://developers.openai.com/api/docs/guides/speech-to-text#add-transcription-context>
      Api::OpenAi => {
        form = form.text("model", "gpt-transcribe");
        if let Some(code) = language {
          let regional = ["zh-cn", "zh-tw", "zh-hk"]
            .into_iter()
            .find(|region| hint.is_some_and(|tag| region.eq_ignore_ascii_case(tag)));
          form = form.text("languages[]", regional.map_or(code, str::to_owned));
        }
        ("audio/transcriptions", "file")
      }
      // <https://dev.meta.ai/docs/api-reference/voice/transcribe>
      Api::Meta => {
        let mut options = json!({
          "model": "muse-voice-transcribe-1.0",
          "audioEncoding": "WAV",
          "mode": "PUSH_TO_TALK",
        });
        if let (Some(name), Some(fields)) = (language.as_deref().and_then(muse_language), options.as_object_mut()) {
          fields.insert("languageBias".to_owned(), json!([name]));
        }
        let request = Part::text(options.to_string())
          .mime_str("application/json")
          .map_err(|error| error.to_string())?;
        form = form.part("request", request);
        ("asr/transcribe", "audio")
      }
    };
    let bytes = wav(self.api, audio)?;
    let timeout = upload_timeout(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
    let file = Part::bytes(bytes)
      .file_name("recording.wav")
      .mime_str("audio/wav")
      .map_err(|error| error.to_string())?;
    Ok(
      responses::HTTP
        .post(format!("{base}/{path}"))
        .bearer_auth(&self.api_key)
        .multipart(form.part(field, file))
        .timeout(timeout),
    )
  }
}

impl Transcriber for Recording {
  fn transcribe<'a>(
    &'a self,
    audio: &'a [i16],
    language_hint: Option<&'a str>,
  ) -> BoxFuture<'a, Result<String, String>> {
    Box::pin(async move {
      let request = self.request(audio, language_hint)?;
      let (_, name) = self.api.endpoint();
      let bytes = responses::send(request, name, &self.api_key).await?;
      transcript(&bytes).ok_or_else(|| format!("{name} returned an unreadable transcript."))
    })
  }
}

fn transcript(bytes: &[u8]) -> Option<String> {
  #[derive(serde::Deserialize)]
  struct Answer {
    transcript: Option<String>,
    text: Option<String>,
  }
  let answer: Answer = serde_json::from_slice(bytes).ok()?;
  match answer.transcript {
    Some(text) if !text.is_empty() => Some(text),
    other => answer.text.or(other),
  }
}

/// Muse accepts language names, not codes. Omit the bias for unsupported languages.
/// <https://dev.meta.ai/docs/speech-to-text#language-biasing>
fn muse_language(code: &str) -> Option<&'static str> {
  Some(match code {
    "ar" => "Arabic",
    "bn" => "Bengali",
    "nl" => "Dutch",
    "en" => "English",
    "fr" => "French",
    "de" => "German",
    "he" => "Hebrew",
    "hi" => "Hindi",
    "id" => "Indonesian",
    "it" => "Italian",
    "ja" => "Japanese",
    "kn" => "Kannada",
    "ko" => "Korean",
    "ms" => "Malay",
    "zh" | "cmn" => "Mandarin Chinese",
    "mr" => "Marathi",
    "pl" => "Polish",
    "pt" => "Portuguese",
    "es" => "Spanish",
    "tl" | "fil" => "Tagalog",
    "ta" => "Tamil",
    "te" => "Telugu",
    "th" => "Thai",
    "tr" => "Turkish",
    "vi" => "Vietnamese",
    _ => return None,
  })
}

fn wav(api: Api, audio: &[i16]) -> Result<Vec<u8>, String> {
  // The ten-minute cap fits Meta's 32 MB at 24 kHz. OpenAI limits files to 25 MB, so send
  // 16 kHz throughout (19.2 MB at ten minutes). <https://developers.openai.com/api/docs/guides/speech-to-text>
  let (sample_rate, frames) = match api {
    Api::OpenAi => (16_000, (audio.len() * 2).div_ceil(3)),
    Api::Meta | Api::Xai => (SAMPLE_RATE, audio.len()),
  };
  let mut bytes = Vec::with_capacity(44 + frames * 2);
  let spec = WavSpec {
    channels: 1,
    sample_rate,
    bits_per_sample: 16,
    sample_format: SampleFormat::Int,
  };
  let mut writer = WavWriter::new(Cursor::new(&mut bytes), spec).map_err(|error| error.to_string())?;
  if sample_rate == SAMPLE_RATE {
    for &sample in audio {
      writer.write_sample(sample).map_err(|error| error.to_string())?;
    }
  } else {
    let mut block = [0.0; 320];
    let mut converter = PullResampler::new(SAMPLE_RATE, sample_rate, block.len()).map_err(|error| error.to_string())?;
    let mut samples = audio.iter().copied().map(sample_from_i16);
    for start in (0..frames).step_by(block.len()) {
      converter.pull(&mut block, |input| {
        input.fill_with(|| samples.next().unwrap_or_default());
      });
      for &sample in block.iter().take(frames - start) {
        writer
          .write_sample(sample_to_i16(sample))
          .map_err(|error| error.to_string())?;
      }
    }
  }
  writer.finalize().map_err(|error| error.to_string())?;
  Ok(bytes)
}

#[cfg(test)]
mod tests;
