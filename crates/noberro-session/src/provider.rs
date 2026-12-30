//! Provider-neutral events for voice conversations and typed turns.
//!
//! A [`ProviderFactory`] opens a [`VoiceProvider`]. [`VoiceProvider::connect`] returns its [`ProviderEvent`]s.
//! Realtime providers can reconnect. A chat provider handles one turn, including all its tool calls, without
//! opening a realtime connection. The session supplies the conversation memory for each turn.

mod chat;
mod context_usage;
pub mod meta;
pub mod openai;
mod responses;
mod sample;
mod writer;
pub mod xai;

pub use sample::{ENGLISH, SampleText, VoiceSamples, sample_text};

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::mpsc;

use crate::audio::Pcm;
use crate::session::Role;
use crate::util::BoxFuture;

/// Times a provider's wire events for the detailed log ([`crate::logging`]): since the connection opened and since
/// the event before.
#[derive(Debug, Default)]
pub(crate) struct WireClock {
  opened: std::cell::Cell<Option<std::time::Instant>>,
  last: std::cell::Cell<Option<std::time::Instant>>,
}

impl WireClock {
  /// A connection opens: both times count from now.
  pub(crate) fn open(&self) {
    let now = std::time::Instant::now();
    self.opened.set(Some(now));
    self.last.set(Some(now));
  }

  /// Milliseconds since the connection opened and since the previous event.
  pub(crate) fn stamp(&self) -> (u128, u128) {
    let now = std::time::Instant::now();
    let since = |at: Option<std::time::Instant>| at.map_or(0, |at| now.duration_since(at).as_millis());
    let stamp = (since(self.opened.get()), since(self.last.get()));
    self.last.set(Some(now));
    stamp
  }

  /// Whether the detailed log is on: what [`WireClock::log`] writes is only built when it is.
  pub(crate) fn on() -> bool {
    tracing::enabled!(tracing::Level::DEBUG)
  }

  /// Logs a wire event at DEBUG with its times, credentials replaced; `direction` is `sent` or `received`.
  pub(crate) fn log(&self, direction: &'static str, event: &Value) {
    if tracing::enabled!(tracing::Level::DEBUG) {
      let (t_ms, dt_ms) = self.stamp();
      tracing::debug!(t_ms, dt_ms, event = %crate::logging::redacted(event), "{direction}");
    }
  }
}

/// A function the model may call; the session runs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionSpec {
  /// The name the model calls.
  pub name: String,
  /// What it does.
  pub description: String,
  /// JSON Schema object of its arguments.
  pub parameters: Value,
}

/// A tool offered to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderTool {
  /// A function the session runs.
  Function(FunctionSpec),
  /// An MCP server the provider connects to from its own cloud.
  RemoteMcp {
    /// Its label.
    label: String,
    /// Its Streamable HTTP address.
    url: String,
    /// Headers for every request (an `Authorization` header included).
    headers: BTreeMap<String, String>,
    /// The nonempty list of server tool names explicitly approved for automatic execution.
    allowed_tools: Vec<String>,
  },
  /// The provider's own web search.
  WebSearch,
  /// The provider's own X search.
  XSearch,
}

/// A replacement tool list and the prompts written for it.
#[derive(Clone, PartialEq, Eq)]
pub struct ToolUpdate {
  /// Every tool still on offer, including credentials for remote MCP servers.
  pub tools: Vec<ProviderTool>,
  /// The complete prompt for the model that does the work, as in [`SessionSetup::instructions`].
  pub instructions: String,
  /// The delegating voice model's prompt for the next connection, or `None` when it does the work itself.
  pub voice_instructions: Option<String>,
}

/// What a conversation is set up with.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionSetup {
  /// Suppress conversation and wire logs, including in detailed logging mode.
  pub private: bool,
  /// The API key.
  pub api_key: String,
  /// The realtime model.
  pub model: String,
  /// The voice.
  pub voice: String,
  /// The system prompt of the model that does the work: the voice model itself, or the backend of a
  /// [`Delegation`].
  pub instructions: String,
  /// A BCP-47 language code that biases transcription.
  pub language_hint: Option<String>,
  /// Let the model reason before answering. xAI defaults to high effort regardless of this switch.
  pub reasoning: bool,
  /// Explicit effort for the model doing the work. Otherwise use the role's reasoning setting.
  pub effort: Option<String>,
  /// The tools.
  pub tools: Vec<ProviderTool>,
  /// How fast the voice speaks; normal is left out of the provider's settings.
  pub speed: crate::config::Speed,
  /// For a provider whose voice model hands its work to a backend model
  /// ([`ProviderInfo::backend_models`]); `None` when the voice model does the work itself.
  pub delegation: Option<Delegation>,
}

/// How a voice model that only converses is paired with the backend model that reasons and calls the tools.
#[derive(Clone, PartialEq, Eq)]
pub struct Delegation {
  /// The backend model; it gets [`SessionSetup::instructions`] and the tools.
  pub backend_model: String,
  /// The voice model's own short prompt: how to speak and when to delegate
  /// ([`crate::prompts::voice_instructions`]).
  pub voice_instructions: String,
}

// Prompts can contain private drafts and clipboard text. Tools and setup also carry credentials.
impl std::fmt::Debug for ToolUpdate {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("ToolUpdate").finish_non_exhaustive()
  }
}

impl std::fmt::Debug for SessionSetup {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("SessionSetup")
      .field("model", &self.model)
      .field("voice", &self.voice)
      .finish_non_exhaustive()
  }
}

impl std::fmt::Debug for Delegation {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("Delegation")
      .field("backend_model", &self.backend_model)
      .finish_non_exhaustive()
  }
}

/// What a connection reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderEvent {
  /// The provider is ready for input.
  Ready,
  /// Assistant audio.
  Audio(Pcm),
  /// The pause inside or after assistant speech, from a provider that streams it: played, so the stream stays
  /// continuous, but nobody speaks in it.
  Silence(Pcm),
  /// Speech detected: stop output immediately. No words have been accepted.
  SpeechOnset,
  /// Voice activity ended without an answer or an accepted turn.
  SpeechIgnored,
  /// The provider accepted an utterance.
  UserSpeechStarted,
  /// The user stopped speaking.
  UserSpeechStopped,
  /// The final words of an accepted utterance.
  UserTranscript(String),
  /// Words the person said that begin no request: speech the model did not answer, or a transcript that came after a
  /// newer request was accepted. They go in the chat and the record, and change nothing else.
  UserRecord(String),
  /// More of what the assistant is saying.
  AssistantDelta(String),
  /// The assistant's response ended.
  TurnDone,
  /// The model called a function the session runs.
  FunctionCall {
    /// Pass back with the output.
    call_id: String,
    /// The function.
    name: String,
    /// JSON arguments.
    arguments: String,
  },
  /// The provider runs a tool itself (search, remote MCP); for display.
  HostedTool(String),
  /// That tool finished. Only a provider that can tell sends it.
  HostedToolDone(String),
  /// A model behind the voice model started work on a request (`true`), or all the work it had is done (`false`).
  /// Sent by a provider whose voice model delegates ([`Delegation`]): the voice may say nothing while it lasts.
  Working(bool),
  /// Refresh the snapshot for a stateless backend from the actor's running record, including tool results.
  RefreshHistory,
  /// A provider error that did not end the connection.
  Error(String),
  /// The connection ended; the last event of its stream.
  Closed(Option<String>),
}

/// The close reason of a connection task that panicked: reported like any other close, since a task that dies
/// without a word leaves the session waiting for a connection that never comes.
pub(crate) const CRASHED: &str = "the connection crashed";

/// Handshake failures reach the log and the transcript. A rejection body can quote the key, even on HTTP 400.
fn connect_error(provider: &str, error: &tokio_tungstenite::tungstenite::Error) -> String {
  if let tokio_tungstenite::tungstenite::Error::Http(response) = error {
    let status = response.status();
    tracing::info!(provider, status = status.as_u16(), "voice handshake rejected");
    return format!("{provider} {status}");
  }
  error.to_string()
}

/// The running conversation before a new connection.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Record {
  /// Recent speech, typed turns, tool calls with shortened results, and app messages.
  pub text: String,
  /// Spoken and typed entries from the same log, including any interruption marks.
  pub said: Vec<(Role, String)>,
}

/// A realtime conversation or one text-only turn.
pub trait VoiceProvider: Send + Sync {
  /// Opens the connection (closing any open one) and returns its events, which end with [`ProviderEvent::Closed`].
  /// Reconnecting a realtime provider resumes the same conversation.
  fn connect(&self) -> mpsc::UnboundedReceiver<ProviderEvent>;
  /// Microphone audio; dropped while the connection is not ready.
  fn send_audio(&self, pcm: Pcm);
  /// The device stops producing chunks while muted. Providers that depend on a final chunk to end speech
  /// need this signal; those that supply their own silence do not.
  fn set_muted(&self, _muted: bool) {}
  /// Work still waiting for a reply on the wire, including the gap before the first output. Providers without
  /// a separate response queue rely on the session's speech and tool events alone.
  fn waiting_for_reply(&self) -> bool {
    false
  }
  /// A typed user turn.
  fn send_text(&self, text: String);
  /// App context (a late tool result, a button request, agent updates) the model should answer.
  fn send_follow_up(&self, text: String);
  /// App context the model takes in without answering it (the agent the person put in front): nothing is spoken for
  /// it, and the answers that follow have it.
  fn send_context(&self, text: String);
  /// The instructions now state the latest [`VoiceProvider::send_context`]. A provider that keeps the note in its
  /// instructions forgets it. One that added it to the conversation cannot take it back.
  fn clear_context(&self) {}
  /// Supplies the conversation so far before connecting. An empty record clears the old one.
  fn send_history(&self, record: Record);
  /// Replaces [`SessionSetup::instructions`] before every connection after the first, with the memory's dates
  /// as they are then.
  fn send_instructions(&self, text: String);
  /// The output of a function call.
  fn send_function_output(&self, call_id: String, output: String);
  /// Replaces the tools and matching work prompt on this connection and those that follow. A delegating voice
  /// model gets its own updated prompt on the next [`VoiceProvider::connect`].
  fn update_tools(&self, update: ToolUpdate);
  /// The output of a function call, without asking the model to answer it (the call ends the conversation).
  fn acknowledge_function(&self, call_id: String, output: String);
  /// Drops the connection as a network failure would; [`VoiceProvider::connect`] resumes.
  fn disconnect(&self);
  /// Ends the conversation.
  fn close(&self);
}

/// Answers questions about an image with a provider's image model.
pub trait VisionProvider: Send + Sync {
  /// Describes `image` following `instructions`, answering `question`.
  fn describe<'a>(
    &'a self,
    image: VisionImage<'a>,
    instructions: &'a str,
    question: &'a str,
  ) -> BoxFuture<'a, Result<String, String>>;

  /// Opens the connection ahead of a request (while a capture is being taken), when one is not already open.
  fn warm_up(&self) -> BoxFuture<'_, ()> {
    Box::pin(std::future::ready(()))
  }
}

/// One-shot text work with a provider's text model, such as compacting the conversation memory.
pub trait TextProvider: Send + Sync {
  /// The model's answer to `input` following `instructions`.
  fn complete<'a>(&'a self, instructions: &'a str, input: &'a str) -> BoxFuture<'a, Result<String, String>>;
}

/// Speech-to-text for a finished recording.
pub trait Transcriber: Send + Sync {
  /// The words in `audio` (24 kHz mono PCM), with an optional BCP-47 hint.
  fn transcribe<'a>(
    &'a self,
    audio: &'a [i16],
    language_hint: Option<&'a str>,
  ) -> BoxFuture<'a, Result<String, String>>;
}

/// An encoded image for [`VisionProvider::describe`].
#[derive(Debug, Clone, Copy)]
pub struct VisionImage<'a> {
  /// The encoded bytes.
  pub bytes: &'a [u8],
  /// Their media type, such as `image/jpeg`.
  pub mime: &'a str,
}

/// Opens conversations by provider id.
pub trait ProviderFactory: Send + Sync {
  /// A conversation with `provider` set up with `setup`, not yet connected.
  fn open(&self, provider: &str, setup: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String>;

  /// One text-only turn, with the prompt and tools from `setup`. Call [`VoiceProvider::connect`] for its events,
  /// then [`VoiceProvider::send_text`]. A failure closes the stream without retrying.
  fn open_chat(&self, provider: &str, _setup: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String> {
    Err(format!("{provider} does not support chat."))
  }

  /// `provider`'s image model `model`, when it has one.
  fn vision(&self, provider: &str, api_key: String, model: String) -> Option<Arc<dyn VisionProvider>> {
    let _ = (provider, api_key, model);
    None
  }

  /// `provider`'s text model ([`ProviderInfo::text_model`]), when it has one.
  fn text(&self, provider: &str, api_key: String) -> Option<Arc<dyn TextProvider>> {
    let _ = (provider, api_key);
    None
  }

  /// Transcribe one finished recording.
  fn transcriber(&self, provider: &str, api_key: String) -> Option<Arc<dyn Transcriber>> {
    let _ = (provider, api_key);
    None
  }

  /// Write a free-text draft with `model` at the chosen effort.
  fn writer_text(
    &self,
    provider: &str,
    api_key: String,
    model: String,
    effort: Option<String>,
  ) -> Option<Arc<dyn TextProvider>> {
    let _ = (provider, api_key, model, effort);
    None
  }
}

/// The efforts `model` of `provider` accepts, lowest first; empty when there is no choice.
pub fn efforts(provider: &str, model: &str) -> &'static [&'static str] {
  match provider {
    // <https://docs.x.ai/developers/model-capabilities/audio/voice-agent>
    "xai" if xai::VOICE_MODELS.contains(&model) => &["none", "high"],
    // <https://docs.x.ai/developers/model-capabilities/text/reasoning#summary-table>
    "xai" if model.contains("non-reasoning") => &[],
    "xai" if model.starts_with("grok-4.3") => &["none", "low", "medium"],
    "xai" if model.starts_with("grok-4.5") => &["low", "medium", "high"],
    "xai" => &["low", "medium", "high", "xhigh"],
    // <https://developers.openai.com/api/docs/guides/reasoning#reasoning-effort>
    // <https://developers.openai.com/api/docs/guides/deployment-checklist#set-up-reasoningeffort>
    "openai" if openai::backend_effort(false, model) == "none" => &["none", "low", "medium", "high", "xhigh", "max"],
    "openai" => &["low", "medium", "high", "xhigh", "max"],
    // <https://dev.meta.ai/docs/reasoning>
    "meta" if matches!(model, "muse-spark-1.0" | "muse-spark-1.1" | "muse-spark-1.2") => {
      &["minimal", "low", "medium", "high", "xhigh"]
    }
    "meta" => &["minimal", "low", "medium", "high", "xhigh", "max"],
    _ => &[],
  }
}

/// A voice provider the session can use, as settings list it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
  clippy::struct_excessive_bools,
  reason = "independent capabilities, each read on its own"
)]
pub struct ProviderInfo {
  /// The id in [`crate::ProfileConfig::provider`] and the key of its settings.
  pub id: &'static str,
  /// The name people see.
  pub name: &'static str,
  /// Its realtime voice models, the default first.
  pub voice_models: &'static [&'static str],
  /// It runs a web search tool of its own ([`crate::config::ProviderSettings::web_search`]).
  pub web_search: bool,
  /// It runs an X search tool of its own ([`crate::config::ProviderSettings::x_search`]).
  pub x_search: bool,
  /// It can change how fast its voice speaks ([`crate::config::ProviderSettings::speed`]).
  pub speed: bool,
  /// It connects to remote MCP servers from its own cloud ([`ProviderTool::RemoteMcp`]).
  remote_mcp: bool,
  /// Its best image model, for screen captures ([`crate::config::ProviderSettings::vision_model`]).
  pub vision_model: &'static str,
  /// Its text model for compacting memory and for chat when there is no configured backend model.
  pub text_model: &'static str,
  /// The models delegated work runs on, the default first ([`crate::config::ProviderSettings::backend_model`]); empty
  /// when the voice model does the work itself.
  pub backend_models: &'static [&'static str],
  /// How much audio playback keeps queued before it starts a stretch of speech. Zero for a provider that sends a
  /// reply faster than it plays; more for one that sends audio as it is generated, whose stalls would otherwise be
  /// holes in the speech.
  pub playout_lead: std::time::Duration,
  /// Its connection may rest while nobody speaks: a dropped connection resumes the conversation, and the service
  /// bills a connection for its whole duration.
  pub rests: bool,
  /// The published prices of its voice sessions, when known, for the session's cost estimate
  /// ([`crate::SessionEvent::Usage`]): the time its connections were up at the per-minute price, plus the per-text
  /// price for each text item the session had it create. Each entry of [`PROVIDERS`] cites its source. The estimate
  /// leaves out the provider's own search tools, voice samples, the text and vision models, and the backend model.
  pub voice_prices: Option<VoicePrices>,
}

impl ProviderInfo {
  /// Whether it can run a connector on the provider route itself ([`crate::config::McpRoute::Provider`]). When it
  /// cannot, such a connector is left out; it never moves to the local route on its own.
  #[must_use]
  pub const fn supports_remote_mcp(&self) -> bool {
    self.remote_mcp
  }
}

/// What a provider charges for a voice session, in millionths of a US dollar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoicePrices {
  /// Per minute a connection is up.
  pub minute_micro_usd: u32,
  /// Per text item the session has the provider create in the conversation.
  pub text_micro_usd: u32,
}

/// Every built-in provider, in the order settings list them. [`BuiltinProviders`] opens each.
pub const PROVIDERS: &[ProviderInfo] = &[
  ProviderInfo {
    id: "xai",
    name: "xAI",
    voice_models: xai::VOICE_MODELS,
    web_search: true,
    x_search: true,
    speed: true,
    remote_mcp: true,
    vision_model: xai::VISION_MODEL,
    text_model: xai::TEXT_MODEL,
    backend_models: &[],
    playout_lead: std::time::Duration::ZERO,
    rests: true,
    // https://docs.x.ai/developers/pricing: $0.08 per minute of a realtime voice session and $0.004 per text input.
    // A session under server turn detection is billed for its whole duration, silence included.
    voice_prices: Some(VoicePrices {
      minute_micro_usd: 80_000,
      text_micro_usd: 4_000,
    }),
  },
  ProviderInfo {
    id: "openai",
    name: "OpenAI",
    voice_models: openai::VOICE_MODELS,
    web_search: true,
    x_search: false,
    speed: true,
    remote_mcp: true,
    vision_model: openai::VISION_MODEL,
    text_model: openai::TEXT_MODEL,
    backend_models: openai::BACKEND_MODELS,
    playout_lead: openai::PLAYOUT_LEAD,
    rests: false,
    voice_prices: None,
  },
  ProviderInfo {
    id: "meta",
    name: "Muse",
    voice_models: meta::VOICE_MODELS,
    web_search: true,
    x_search: false,
    speed: true,
    remote_mcp: false,
    vision_model: meta::VISION_MODEL,
    text_model: meta::TEXT_MODEL,
    backend_models: meta::BACKEND_MODELS,
    playout_lead: meta::PLAYOUT_LEAD,
    rests: true,
    // https://dev.meta.ai/docs/muse-realtime-voice#pricing: $0.02 per minute a session is connected, silence
    // included, and nothing per text item. Delegated work is billed apart, by the backend model's tokens.
    voice_prices: Some(VoicePrices {
      minute_micro_usd: 20_000,
      text_micro_usd: 0,
    }),
  },
];

/// The built-in provider with `id`.
pub fn info(id: &str) -> Option<&'static ProviderInfo> {
  PROVIDERS.iter().find(|provider| provider.id == id)
}

/// A voice a provider offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceOption {
  /// Pass this as the voice.
  pub id: String,
  /// Its name.
  pub name: String,
  /// Gender and language, such as `Female · En`.
  pub summary: String,
}

/// A catalog call failed; the text says why.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct CatalogError(String);

/// The voices `provider` offers to the holder of `api_key`. A successful answer also shows the key works.
pub async fn voices(provider: &str, api_key: &str) -> Result<Vec<VoiceOption>, CatalogError> {
  match provider {
    "xai" => xai::voices(api_key).await,
    "openai" => openai::voices(api_key).await,
    "meta" => meta::voices(api_key).await,
    other => Err(CatalogError(format!("unknown voice provider {other}"))),
  }
}

/// `voice` of `provider` speaking `text`, as 24 kHz mono PCM, for hearing a voice without a conversation.
/// [`VoiceSamples`] keeps them.
pub async fn voice_sample(provider: &str, api_key: &str, voice: &str, text: &SampleText) -> Result<Pcm, CatalogError> {
  match provider {
    "xai" => xai::voice_sample(api_key, voice, text).await,
    "openai" => openai::voice_sample(api_key, voice, text).await,
    "meta" => meta::voice_sample(api_key, voice, text).await,
    other => Err(CatalogError(format!("unknown voice provider {other}"))),
  }
}

/// The providers built in: every one in [`PROVIDERS`].
#[derive(Debug, Default, Clone, Copy)]
pub struct BuiltinProviders;

impl ProviderFactory for BuiltinProviders {
  fn open(&self, provider: &str, setup: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String> {
    match provider {
      "xai" => Ok(Arc::new(xai::XaiProvider::new(setup))),
      "openai" => Ok(Arc::new(openai::OpenAiProvider::new(setup)?)),
      "meta" => Ok(Arc::new(meta::MetaProvider::new(setup)?)),
      other => Err(format!("unknown voice provider {other}")),
    }
  }

  fn open_chat(&self, provider: &str, setup: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String> {
    let api = chat::Api::for_provider(provider).ok_or_else(|| format!("unknown chat provider {provider}"))?;
    Ok(Arc::new(chat::Chat::new(api, setup)))
  }

  fn vision(&self, provider: &str, api_key: String, model: String) -> Option<Arc<dyn VisionProvider>> {
    match provider {
      "xai" => Some(Arc::new(xai::XaiVision::new(api_key, model))),
      "openai" => Some(Arc::new(openai::OpenAiVision::new(api_key, model))),
      "meta" => Some(Arc::new(meta::MetaVision::new(api_key, model))),
      _ => None,
    }
  }

  fn text(&self, provider: &str, api_key: String) -> Option<Arc<dyn TextProvider>> {
    match provider {
      "xai" => Some(Arc::new(xai::XaiText::new(api_key, xai::TEXT_MODEL.to_owned()))),
      "openai" => Some(Arc::new(openai::OpenAiText::new(
        api_key,
        openai::TEXT_MODEL.to_owned(),
      ))),
      "meta" => Some(Arc::new(meta::MetaText::new(api_key, meta::TEXT_MODEL.to_owned()))),
      _ => None,
    }
  }

  fn transcriber(&self, provider: &str, api_key: String) -> Option<Arc<dyn Transcriber>> {
    Some(Arc::new(writer::Recording {
      api: chat::Api::for_provider(provider)?,
      api_key,
    }))
  }

  fn writer_text(
    &self,
    provider: &str,
    api_key: String,
    model: String,
    effort: Option<String>,
  ) -> Option<Arc<dyn TextProvider>> {
    Some(Arc::new(writer::WriterText {
      api: chat::Api::for_provider(provider)?,
      api_key,
      model,
      effort,
    }))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::config::ProviderSettings;

  #[test]
  fn a_rejected_handshake_reports_the_provider_and_status_without_echoing_the_key() {
    use tokio_tungstenite::tungstenite::{Error, http::Response};

    let mut response = Response::new(Some(b"Incorrect API key provided: example-secret".to_vec()));
    *response.status_mut() = reqwest::StatusCode::BAD_REQUEST;
    let message = connect_error("xAI", &Error::Http(Box::new(response)));
    assert!(message.contains("xAI") && message.contains("400"));
    assert!(!message.contains("example-secret"));
  }

  #[tokio::test]
  async fn every_listed_provider_opens_and_has_a_default_model() {
    for provider in PROVIDERS {
      let settings = ProviderSettings::default_for(provider.id);
      let setup = SessionSetup {
        private: false,
        api_key: String::new(),
        model: settings.model.clone(),
        voice: settings.voice,
        instructions: String::new(),
        language_hint: None,
        reasoning: false,
        effort: None,
        tools: Vec::new(),
        speed: crate::config::Speed::NORMAL,
        delegation: (!provider.backend_models.is_empty()).then(|| Delegation {
          backend_model: settings.backend_model.clone(),
          voice_instructions: String::new(),
        }),
      };
      assert!(
        BuiltinProviders.open(provider.id, setup).is_ok(),
        "{} opens",
        provider.id
      );
      assert!(
        BuiltinProviders
          .vision(provider.id, String::new(), provider.vision_model.to_owned())
          .is_some()
      );
      assert!(BuiltinProviders.text(provider.id, String::new()).is_some());
      assert_eq!(
        provider.voice_models.first().copied(),
        Some(settings.model.as_str()),
        "{} defaults to its first model",
        provider.id
      );
      assert_eq!(
        provider.backend_models.first().copied().unwrap_or_default(),
        settings.backend_model,
        "{} defaults to its first backend model",
        provider.id
      );
      assert_eq!(info(provider.id), Some(provider));
    }
    assert_eq!(info("nobody"), None);
  }
}
