//! Errors from herdr-core calls, worded for a reader who has never seen hc.

use std::time::Duration;

/// A failed herdr-core call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HcError {
  /// herdr-core answered with an error. `kind` is its stable error kind, such as `not_found` or `blocked`.
  #[error("{}", describe(kind, message))]
  Hc {
    /// herdr-core's stable error kind.
    kind: String,
    /// herdr-core's message.
    message: String,
  },
  /// `hc connect` could not be started or keeps exiting; calls fail at once until `retry_in` passes.
  #[error("herdr-core is not reachable ({reason}); trying again in {}s", whole_seconds(*retry_in))]
  Unavailable {
    /// What went wrong when it was last tried.
    reason: String,
    /// How long until the next attempt.
    retry_in: Duration,
  },
  /// `hc connect` exited during the call. The request may or may not have taken effect.
  #[error("lost the connection to herdr-core during the call ({reason}); it may or may not have taken effect")]
  Disconnected {
    /// What `hc connect` said, or how it ended.
    reason: String,
  },
  /// herdr-core did not answer in time. The request may still take effect.
  #[error("herdr-core did not answer {method} within {}s; it may still take effect", after.as_secs())]
  Timeout {
    /// The method called.
    method: String,
    /// How long it waited.
    after: Duration,
  },
  /// herdr-core's answer did not have the expected shape.
  #[error("unexpected answer from herdr-core to {method}: {detail}")]
  Protocol {
    /// The method called.
    method: String,
    /// What did not match.
    detail: String,
  },
}

impl HcError {
  /// herdr-core's error kind, for errors herdr-core reported.
  pub fn kind(&self) -> Option<&str> {
    match self {
      Self::Hc { kind, .. } => Some(kind),
      _ => None,
    }
  }

  /// Whether the call was refused before it did anything. After any other error it may have taken effect.
  pub(crate) fn is_refusal(&self) -> bool {
    match self {
      Self::Unavailable { .. } => true,
      Self::Hc { kind, .. } => matches!(
        kind.as_str(),
        "blocked"
          | "finished"
          | "invalid_params"
          | "machine_unknown"
          | "needs_target"
          | "not_found"
          | "status_mismatch"
          | "unknown_method"
      ),
      _ => false,
    }
  }
}

/// Seconds rounded up, at least one, so a wait is never announced as zero seconds.
fn whole_seconds(duration: Duration) -> u64 {
  (duration.as_secs() + u64::from(duration.subsec_nanos() > 0)).max(1)
}

/// herdr-core's message, with what it means for an agent when the kind alone does not say.
fn describe(kind: &str, message: &str) -> String {
  let advice = match kind {
    "not_found" | "machine_unknown" => "list the agents to see their handles",
    "blocked" => "it is waiting for a person to answer a prompt or a question; read its screen",
    "finished" => "it has already exited",
    "unavailable" => "herdr-core cannot reach it right now",
    _ => return message.to_owned(),
  };
  format!("{message}: {advice}")
}

#[cfg(test)]
mod tests {
  use super::*;

  fn hc(kind: &str, message: &str) -> HcError {
    HcError::Hc {
      kind: kind.into(),
      message: message.into(),
    }
  }

  #[test]
  fn known_kinds_add_advice_and_unknown_kinds_keep_the_message() {
    assert_eq!(
      hc("not_found", "no terminal \"x\"").to_string(),
      "no terminal \"x\": list the agents to see their handles"
    );
    assert!(
      hc("blocked", "t7 is blocked")
        .to_string()
        .contains("waiting for a person")
    );
    assert_eq!(
      hc("invalid_params", "missing field `terminal`").to_string(),
      "missing field `terminal`"
    );
    assert_eq!(hc("blocked", "m").kind(), Some("blocked"));
  }

  #[test]
  fn unavailable_never_says_zero_seconds() {
    let error = HcError::Unavailable {
      reason: "no hc".into(),
      retry_in: Duration::from_millis(200),
    };
    assert_eq!(
      error.to_string(),
      "herdr-core is not reachable (no hc); trying again in 1s"
    );
    assert_eq!(error.kind(), None);
  }
}
