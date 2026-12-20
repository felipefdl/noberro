//! The Noberro voice session: a realtime speech-to-speech conversation with a voice model that uses the herdr-core
//! agent tools and MCP servers. It tells the person when an agent the conversation worked with finishes, becomes
//! blocked, or fails, and collects the rest quietly until asked; Watch speaks every update as it happens.
//!
//! - [`session`]: the [`Session`] handle and the task behind it (phases, transcript, tool calls, reconnects, updates,
//!   Watch).
//! - [`provider`]: the provider seam ([`provider::VoiceProvider`]) and the xAI realtime implementation.
//! - [`tools`]: the tool registry over the built-in agent tools and MCP servers, and MCP JSON import.
//! - [`config`] and [`secrets`]: the settings file and the API keys and header values kept in the OS keychain.
//! - [`audio`]: the audio seam the session drives.
//! - [`herdr_app`]: showing the agents the assistant talks about in the Herdr app window.
//! - [`logging`]: what the log holds, and the redaction of credentials.

pub mod audio;
pub mod config;
pub mod herdr_app;
pub mod logging;
pub mod prompts;
pub mod provider;
pub mod screen;
pub mod secrets;
pub mod session;
pub mod tone;
pub mod tools;
mod util;

pub use config::{Config, ConfigError};
pub use secrets::{KeyringSecrets, LayeredSecrets, MemorySecrets, Secrets, SecretsError};
pub use session::{Phase, Role, Session, SessionBuilder, SessionEvent, ToolState, TranscriptLine, Usage};
pub use util::BoxFuture;
