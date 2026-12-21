//! The seam the listener drives the session through. [`Session`] implements it; tests and the `loopback` example
//! implement it with a scripted conversation, so they run the listener without a voice provider.

use noberro_session::{BoxFuture, ChatState, Phase, Session, SessionEvent};
use tokio::sync::{broadcast, watch};

/// What the listener needs of a session.
///
/// Each call returns once the session has acted on it, as [`Session`]'s do. Audio goes through the [`crate::AudioSwitch`] whose opener the session was given, never through this seam.
pub trait Conversation: Send + Sync {
  /// The shared transcript and status, including the snapshot at subscription.
  fn chat_state(&self) -> watch::Receiver<ChatState>;
  /// Submits a typed turn, returning when the session accepts or refuses it.
  fn chat(&self, text: String) -> BoxFuture<'_, Result<(), String>>;
  /// Starts a new conversation for everyone.
  fn reset_context(&self) -> BoxFuture<'_, ()>;
  /// Opens voice, or joins an open voice connection ([`Session::talk`]).
  fn talk(&self) -> BoxFuture<'_, ()>;
  /// Asks for a spoken catch-up, opening a conversation for it when none is open ([`Session::brief`]).
  fn brief(&self) -> BoxFuture<'_, ()>;
  /// Ends voice without clearing the conversation ([`Session::stop`]).
  fn stop(&self) -> BoxFuture<'_, ()>;
  /// Mutes or unmutes the microphone ([`Session::set_muted`]); the device hears of it through its audio device.
  fn set_muted(&self, muted: bool) -> BoxFuture<'_, ()>;
  /// Every event from now on.
  fn events(&self) -> broadcast::Receiver<SessionEvent>;
  /// The current phase.
  fn phase(&self) -> Phase;
}

impl Conversation for Session {
  fn chat_state(&self) -> watch::Receiver<ChatState> {
    Self::chat_state(self)
  }

  fn chat(&self, text: String) -> BoxFuture<'_, Result<(), String>> {
    Box::pin(Self::chat(self, text))
  }

  fn reset_context(&self) -> BoxFuture<'_, ()> {
    Box::pin(Self::reset_context(self))
  }

  fn talk(&self) -> BoxFuture<'_, ()> {
    Box::pin(Self::talk(self))
  }

  fn brief(&self) -> BoxFuture<'_, ()> {
    Box::pin(Self::brief(self))
  }

  fn stop(&self) -> BoxFuture<'_, ()> {
    Box::pin(Self::stop(self))
  }

  fn set_muted(&self, muted: bool) -> BoxFuture<'_, ()> {
    Box::pin(Self::set_muted(self, muted))
  }

  fn events(&self) -> broadcast::Receiver<SessionEvent> {
    Self::events(self)
  }

  fn phase(&self) -> Phase {
    Self::phase(self)
  }
}
