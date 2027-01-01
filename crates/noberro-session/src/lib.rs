//! Noberro's shared conversation: spoken and typed turns with the same herdr-core agent tools and MCP servers.
//! The host keeps the transcript and follows agent updates independently of the device holding the microphone.
//!
//! - [`session`]: the [`Session`] handle and the task behind it (phases, transcript, tool calls, reconnects, updates,
//!   Watch).
//! - [`provider`]: the provider seam ([`provider::VoiceProvider`]) and the built-in providers.
//! - [`tools`]: the tool registry over the built-in agent tools and MCP servers, and MCP JSON import.
//! - [`config`] and [`secrets`]: the settings file and the API keys and header values kept in the OS keychain.
//! - [`audio`]: the audio seam the session drives.
//! - [`herdr_app`]: showing the agents the assistant talks about in the Herdr app window.
//! - [`logging`]: what the log holds, and the redaction of credentials.

pub mod audio;
pub mod config;
mod draft;
pub mod herdr_app;
pub mod logging;
pub mod profile;
pub mod prompts;
pub mod provider;
pub mod screen;
pub mod secrets;
pub mod session;
pub mod tone;
pub mod tools;
mod util;
mod writer;

pub use config::{
  ButtonConfig, ButtonInfo, Config, ConfigError, ConfigLoad, Confirmation, EditError, LoadKind, MAX_BUTTONS,
  PROFILE_TEMPLATES, Preset, ProfileConfig, ProfileId, ResolvedProfile, RouteInfo, ShortcutTarget, WRITER_TEMPLATES,
  WriterConfig, WriterId, WriterMode, WriterResolved, WriterTemplate,
};
pub use draft::Author;
pub use secrets::{KeyringSecrets, LayeredSecrets, MemorySecrets, Secrets, SecretsError};
pub use session::{
  AgentNotification, CHAT_LINES, CHAT_TEXT_BYTES, ChatState, Phase, Role, Session, SessionBuilder, SessionEvent,
  Surface, ToolState, TranscriptLine, Usage,
};
pub use util::BoxFuture;
pub use writer::{WriterClipboard, WriterCommand, WriterDraft, WriterPhase, WriterSession, WriterStart, WriterState};
