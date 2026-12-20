//! The seam the listener drives the session through. [`Session`] implements it; tests and the `loopback` example
//! implement it with a scripted conversation, so they run the listener without a voice provider.

use noberro_session::{BoxFuture, Phase, Session, SessionEvent};
use tokio::sync::broadcast;

/// What the listener needs of a session.
///
/// Each call returns once the session has acted on it, as [`Session`]'s do. Audio goes through the [`crate::AudioSwitch`] whose opener the session was given, never through this seam.
pub trait Conversation: Send + Sync {
  /// Opens a conversation, or joins the open one ([`Session::talk`]).
  fn talk(&self) -> BoxFuture<'_, ()>;
  /// Asks for a spoken catch-up, opening a conversation for it when none is open ([`Session::brief`]).
  fn brief(&self) -> BoxFuture<'_, ()>;
  /// Ends the open conversation ([`Session::stop`]).
  fn stop(&self) -> BoxFuture<'_, ()>;
  /// Mutes or unmutes the microphone ([`Session::set_muted`]); the device hears of it through its audio device.
  fn set_muted(&self, muted: bool) -> BoxFuture<'_, ()>;
  /// Every event from now on.
  fn events(&self) -> broadcast::Receiver<SessionEvent>;
  /// The current phase.
  fn phase(&self) -> Phase;
}

impl Conversation for Session {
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
