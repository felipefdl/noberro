//! Small helpers shared by the modules.

use std::pin::Pin;

use tokio::task::JoinHandle;

/// A boxed, sendable future, for trait methods that must stay object-safe.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A spawned task that is aborted when this handle is dropped.
#[derive(Debug)]
pub struct Task(JoinHandle<()>);

impl Task {
  /// Spawns `future` on the current runtime.
  pub fn spawn(future: impl Future<Output = ()> + Send + 'static) -> Self {
    Self(tokio::spawn(future))
  }
}

impl Drop for Task {
  fn drop(&mut self) {
    self.0.abort();
  }
}
