//! A finished turn is not necessarily finished work. Review it with the same read and model call that
//! refresh the agent's digest. Only the short account for the person can become a chat message.

use serde::Deserialize;

use super::{Actor, Held, Mention, ToolRun};
use crate::prompts;

/// The text a call gives an agent as work, unlike looking at an agent or asking for a status report. A correction is
/// not one: it repeats what still holds of an earlier text, so its length says nothing about padding.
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

/// How a successful call changes the request used to review the agent's reports.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Assignment {
  Request(String),
  Withdraw,
}

pub(super) fn assignment(run: &ToolRun) -> Option<Assignment> {
  let text = if run.name == "correct_message" {
    let args: serde_json::Value = serde_json::from_str(&run.arguments).ok()?;
    args
      .get("text")
      .and_then(serde_json::Value::as_str)
      .map(str::trim)
      .filter(|text| !text.is_empty())
      .map(str::to_owned)
  } else {
    Some(assigned_text(&run.name, &run.arguments)?)
  };
  Some(text.map_or(Assignment::Withdraw, |text| {
    Assignment::Request(prompts::shorten(&text, 2_000))
  }))
}

pub(super) enum News {
  OnRequest,
  /// A report about current work waits only for the bounded local read before Watch can speak.
  Reading(u64),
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
    !matches!(self.news, News::Reading(_)) && (self.alerts() || matches!(self.news, News::Ready(_)))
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
#[serde(deny_unknown_fields)]
pub(super) struct Report {
  pub(super) digest: String,
  kind: Kind,
  summary: String,
}

impl Report {
  /// The request asks for exactly this object. Anything else is a malformed answer, not one to guess from.
  pub(super) fn parse(text: &str) -> Option<Self> {
    serde_json::from_str(text).ok()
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
  let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
  if text.is_empty() || text.chars().count() > 320 || text.contains(breaks) {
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
    // Watch may have spoken from the local read before the review arrived. Consume a confirmed
    // completion even then. A new assignment cancels this job before it can clear the new request.
    let request = self.touched.get_mut(&agent.address);
    let assigned = request.as_ref().is_some_and(|task| task.is_some());
    let touched = request.is_some();
    if assigned
      && agent.state == "done"
      && let Some(report) = report
      && matches!(report.kind, Kind::Completed)
      && valid_summary(agent, report.summary.trim())
      && let Some(request) = request
    {
      *request = None;
    }
    // A newer update, a direct check, a catch-up or a reset may already have consumed this report.
    let Some(held) = self
      .pending
      .iter_mut()
      .find(|held| matches!(held.news, News::Reviewing(id) if id == token))
    else {
      return;
    };
    if !held.watch && !touched {
      held.news = News::OnRequest;
      return;
    }
    let summary = report.and_then(|report| report.message(agent, assigned, held.watch));
    held.news = summary.map_or_else(|| fallback(agent), News::Ready);
    if held.ready() {
      self.dispatch_updates();
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::util::Task;

  fn assigned(name: &str, arguments: &str) -> Option<Assignment> {
    assignment(&ToolRun {
      name: name.to_owned(),
      arguments: arguments.to_owned(),
      background: false,
      launched: 0,
      front: None,
      _task: Task::spawn(async {}),
      deadline: None,
    })
  }

  #[tokio::test]
  async fn a_correction_replaces_or_retracts_the_request_but_is_not_checked_for_padding() {
    let replaced = r#"{"agent":"web","text":" Fix the logout instead. "}"#;
    assert_eq!(
      assigned("correct_message", replaced),
      Some(Assignment::Request("Fix the logout instead.".to_owned()))
    );
    assert_eq!(assigned_text("correct_message", replaced), None);
    for retracted in [
      r#"{"agent":"web"}"#,
      r#"{"agent":"web","text":null}"#,
      r#"{"agent":"web","text":"  "}"#,
    ] {
      assert_eq!(
        assigned("correct_message", retracted),
        Some(Assignment::Withdraw),
        "{retracted}"
      );
    }
    assert_eq!(assigned("check_agents", r#"{"project":"web"}"#), None);
    assert_eq!(
      assigned("send_message", r#"{"agent":"web","text":"Fix the login."}"#),
      Some(Assignment::Request("Fix the login.".to_owned()))
    );
  }

  #[test]
  fn only_one_exact_report_object_is_accepted() {
    let report = r#"{"digest":"Login work.","kind":"decision","summary":"web needs a choice."}"#;
    assert!(Report::parse(report).is_some());
    for malformed in [
      format!("{report}{report}"),
      format!("Here it is: {report}"),
      report.replace("decision", "urgent"),
      report.replace(r#""digest":"Login work.","#, ""),
      report.replace('}', r#","handle":"t7"}"#),
      report.trim_end_matches('}').to_owned(),
    ] {
      assert!(Report::parse(&malformed).is_none(), "{malformed}");
    }
  }

  #[test]
  fn a_summary_is_one_line_without_control_characters() {
    let agent = Mention {
      address: "t7".to_owned(),
      project: "web".to_owned(),
      title: String::new(),
      state: "done".to_owned(),
      label: "Claude Code in web".to_owned(),
      active_ms: None,
    };
    assert!(valid_summary(&agent, "web terminou a correção do login."));
    for text in [
      "web is done.\nNext",
      "web\u{2028}is done.",
      "web \u{1b}[31mfailed",
      "web (t7) is done.",
    ] {
      assert!(!valid_summary(&agent, text), "{text:?}");
    }
  }
}
