//! Harness identity comes from the current OSC 7501 report, never a launch command or a terminal title.

use crate::hc::Terminal;

pub(crate) fn live_app(terminal: &Terminal) -> Option<&str> {
  if terminal.state != "live" {
    return None;
  }
  terminal.status.as_ref()?.app.as_deref()
}

/// A program's stop keys are independent of whether we recognize its screen layout.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StopMethod {
  Interrupt,
  InterruptAndClear,
  CtrlC,
}

pub(crate) fn stop_method(terminal: &Terminal) -> StopMethod {
  match live_app(terminal) {
    Some("grok") if terminal.status.as_ref().is_some_and(|status| status.state == "working") => StopMethod::CtrlC,
    Some("claude" | "claude-code") => StopMethod::InterruptAndClear,
    _ => StopMethod::Interrupt,
  }
}

/// A running program with a recognized screen layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Harness {
  /// Oh My Pi.
  Omp,
  /// Claude Code.
  Claude,
  /// Codex CLI.
  Codex,
}

impl Harness {
  /// Only a live report identifies which program would receive input now.
  pub fn live(terminal: &Terminal) -> Option<Self> {
    match live_app(terminal)? {
      "omp" => Some(Self::Omp),
      "claude" | "claude-code" => Some(Self::Claude),
      "codex" | "codex-cli" => Some(Self::Codex),
      _ => None,
    }
  }
}
