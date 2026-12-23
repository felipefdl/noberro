//! Harness identity comes from the current OSC 7501 report, never a launch command or a terminal title.

use crate::hc::Terminal;

pub fn live_app(terminal: &Terminal) -> Option<&str> {
  if terminal.state != "live" {
    return None;
  }
  terminal.status.as_ref()?.app.as_deref()
}

/// How to stop the current program.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StopMethod {
  Interrupt,
  InterruptAndClear,
  CtrlC,
}

pub fn stop_method(terminal: &Terminal) -> StopMethod {
  match live_app(terminal) {
    Some("grok") if terminal.status.as_ref().is_some_and(|status| status.state == "working") => StopMethod::CtrlC,
    Some("claude" | "claude-code") => StopMethod::InterruptAndClear,
    _ => StopMethod::Interrupt,
  }
}
