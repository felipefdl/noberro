//! A finished turn is not necessarily finished work. Review it with the same read and model call that
//! refresh the agent's digest. Only the short account for the person can become a chat message.

use serde::Deserialize;

use super::{Actor, Held, Mention, ToolRun};
use crate::prompts;

/// The text a call gives an agent as work, unlike looking at an agent or asking for a status report. A correction is
/// not one: it repeats what still holds of an earlier text.
pub(super) fn assigned_text(tool: &str, arguments: &str) -> Option<String> {
  let key = match tool {
    "send_message" => "text",
    "start_agent" => "task",
    crate::tools::screen::SHOW_SCREEN_TO_AGENT => "message",
    _ => return None,
  };
  let args: serde_json::Value = serde_json::from_str(arguments).ok()?;
  let text = args.get(key)?.as_str()?.trim();
  (!text.is_empty()).then(|| text.to_owned())
}

/// What a finished call assigned, shortened for the review of the agent's reports.
pub(super) fn assignment(run: &ToolRun) -> Option<String> {
  assigned_text(&run.name, &run.arguments).map(|text| prompts::shorten(&text, 2_000))
}

pub(super) enum News {
  OnRequest,
  /// The digest token, not the voice connection: a decision can arrive after a hangup.
  Reviewing(u64),
  Ready(String),
  /// The report is already a summary of a check requested by the person.
  Timer,
}

impl Held {
  pub(super) const fn is_timer(&self) -> bool {
    matches!(self.news, News::Timer)
  }

  pub(super) const fn alerts(&self) -> bool {
    self.watch || self.is_timer()
  }

  pub(super) const fn ready(&self) -> bool {
    self.alerts() || matches!(self.news, News::Ready(_))
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
  Routine,
  Decision,
  Blocked,
  Completed,
}

#[derive(Deserialize)]
pub(super) struct Report {
  pub(super) digest: String,
  kind: Kind,
  summary: String,
}

impl Report {
  /// Text providers may wrap the object in Markdown or an introduction. Decode one complete
  /// object, rejecting multiple or incomplete answers rather than guessing which one to show.
  pub(super) fn parse(text: &str) -> Option<Self> {
    let object = text.get(text.find('{')?..=text.rfind('}')?)?;
    serde_json::from_str(object).ok()
  }

  fn message(&self, agent: &Mention, assigned: bool, watch: bool) -> Option<String> {
    if !watch {
      match self.kind {
        Kind::Routine => return None,
        Kind::Completed if !assigned || agent.state != "done" => return None,
        Kind::Completed | Kind::Decision | Kind::Blocked => {}
      }
    }
    let text = self.summary.trim();
    valid_summary(agent, text).then(|| text.to_owned())
  }
}

/// A model must produce a single short message, never a pasted terminal report or internal identifier.
pub(super) fn valid_summary(agent: &Mention, text: &str) -> bool {
  if text.is_empty() || text.chars().count() > 320 || text.contains(['\n', '\r']) {
    return false;
  }
  let lower = text.to_ascii_lowercase();
  !["[handle ", "visible terminal text:", "finished its latest turn", "```"]
    .iter()
    .any(|marker| lower.contains(marker))
    && !text
      .split(|c: char| !c.is_alphanumeric() && c != '-')
      .any(|word| word == agent.address)
}

/// Only a known blocker or error justifies interrupting when the model cannot give a reliable account.
pub(super) fn fallback(agent: &Mention) -> News {
  match agent.state.as_str() {
    "blocked" => News::Ready(format!("{} needs your input.", agent.project)),
    "error" => News::Ready(format!("{} stopped on an error.", agent.project)),
    _ => News::OnRequest,
  }
}

impl Actor {
  pub(super) fn reviewed(&mut self, agent: &Mention, token: u64, report: Option<&Report>) {
    // A newer update, a direct check, a catch-up or a reset may already have consumed this report.
    let Some(held) = self
      .pending
      .iter_mut()
      .find(|held| matches!(held.news, News::Reviewing(id) if id == token))
    else {
      return;
    };
    let request = self.touched.get_mut(&agent.address);
    if !held.watch && request.is_none() {
      held.news = News::OnRequest;
      return;
    }
    let summary = report.and_then(|report| {
      let message = report.message(agent, request.as_ref().is_some_and(|task| task.is_some()), held.watch)?;
      if matches!(report.kind, Kind::Completed)
        && let Some(request) = request
      {
        *request = None;
      }
      Some(message)
    });
    held.news = summary.map_or_else(|| fallback(agent), News::Ready);
    if held.ready() {
      self.dispatch_updates();
    }
  }
}
