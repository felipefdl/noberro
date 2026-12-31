//! A finished turn is not necessarily finished work, and the person has usually heard part of it already. One review
//! per report refreshes the agent's digest, writes the one sentence that is new and says whether the person is still
//! waiting to hear from the agent.

use serde::Deserialize;

use super::workspace::Review;
use super::{Actor, Held, Mention, enqueue};
use crate::prompts;

/// How a successful call changes the request used to review the agent's reports.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Assignment {
  Request(String),
  Withdraw,
}

pub(super) fn assignment(tool: &str, arguments: &str) -> Option<Assignment> {
  let key = match tool {
    "send_message" | "correct_message" => "text",
    "start_agent" => "task",
    crate::tools::screen::SHOW_SCREEN_TO_AGENT => "message",
    _ => return None,
  };
  let args: serde_json::Value = serde_json::from_str(arguments).ok()?;
  match args.get(key).and_then(serde_json::Value::as_str).map(str::trim) {
    Some(text) if !text.is_empty() => Some(Assignment::Request(prompts::shorten(text, 2_000))),
    _ if tool == "correct_message" => Some(Assignment::Withdraw),
    _ => None,
  }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Report {
  pub(super) digest: String,
  summary: String,
  keep: bool,
}

impl Report {
  /// The request asks for exactly this object. Anything else is a malformed answer, not one to guess from.
  pub(super) fn parse(text: &str) -> Option<Self> {
    serde_json::from_str(text).ok()
  }

  /// What the summary gives the person.
  fn account(&self, agent: &Mention, limit: usize) -> Account<'_> {
    let text = self.summary.trim();
    if text.is_empty() {
      Account::Nothing
    } else if valid_summary(agent, text, limit) {
      Account::News(text)
    } else {
      Account::Unusable
    }
  }
}

#[derive(Debug, PartialEq, Eq)]
enum Account<'a> {
  /// Nothing is new.
  Nothing,
  News(&'a str),
  /// The summary cannot be shown, so the review counts as failed.
  Unusable,
}

/// The most characters of one sentence: a timer's answer, or the news of an agent only Watch covers.
pub(super) const SENTENCE_CHARS: usize = 320;
/// The most characters of the account of an agent with a request or something asked.
const ACCOUNT_CHARS: usize = 700;

/// A model must produce one line within `limit` characters, never a pasted terminal report or internal identifier.
pub(super) fn valid_summary(agent: &Mention, text: &str, limit: usize) -> bool {
  let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
  if text.is_empty() || text.chars().count() > limit || text.contains(breaks) {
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

/// What a followed agent's turn end becomes when no review can give a reliable account: its state, never a claim
/// that the work succeeded. `shared`: its project has other agents, so the project alone does not name it.
pub(super) fn fallback(agent: &Mention, shared: bool) -> String {
  let name = if shared {
    // The label opens the chat line and the notification.
    let mut letters = agent.label.chars();
    letters
      .next()
      .map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
  } else {
    agent.project.clone()
  };
  let event = match agent.state.as_str() {
    "blocked" => "needs your input",
    "error" => "stopped on an error",
    _ => "finished a turn",
  };
  format!("{name} {event}.")
}

impl Actor {
  /// The review of one report landed, with `None` for a review that failed. A newer report, a tool result about the
  /// agent, a new assignment or a reset cancels the job before it gets here.
  pub(super) fn reviewed(&mut self, agent: &Mention, review: Review, report: Option<&Report>) {
    // Watch may have been turned off, or the agent unfollowed, while the review ran.
    let followed = self.followed(&agent.address);
    // Its own follow, apart from Watch: this news outlives Watch even when the review ends the follow.
    let own = self.follows.contains(&agent.address);
    // The follow the review saw had a request or something asked, so its summary is the fuller account.
    let limit = if review.follow.is_some() {
      ACCOUNT_CHARS
    } else {
      SENTENCE_CHARS
    };
    let account = report.map_or(Account::Unusable, |report| report.account(agent, limit));
    let outcome = match (&account, followed) {
      (_, false) => "no longer followed",
      (Account::Nothing, true) => "nothing new",
      (Account::News(_), true) => "news",
      (Account::Unusable, true) => "fallback",
    };
    tracing::info!(
      agent = %agent.address,
      project = %agent.project,
      outcome,
      keep = report.map(|report| report.keep),
      "report reviewed"
    );
    if account != Account::Unusable
      && report.is_some_and(|report| !report.keep)
      && let Some(version) = review.follow
    {
      self.follows.end_reviewed(&agent.address, version);
    }
    if !followed {
      return;
    }
    let text = match account {
      Account::Nothing => return,
      Account::News(text) => text.to_owned(),
      Account::Unusable => fallback(agent, review.shared),
    };
    enqueue(
      &mut self.pending,
      Held {
        source: review.source,
        agent: Some(agent.clone()),
        text,
        timer: false,
        own,
      },
    );
    self.dispatch_updates();
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn agent(state: &str) -> Mention {
    Mention {
      address: "t7".to_owned(),
      project: "web".to_owned(),
      title: String::new(),
      state: state.to_owned(),
      label: "Claude Code in web".to_owned(),
      active_ms: None,
    }
  }

  #[test]
  fn a_correction_replaces_or_retracts_the_request() {
    let replaced = r#"{"agent":"web","text":" Fix the logout instead. "}"#;
    assert_eq!(
      assignment("correct_message", replaced),
      Some(Assignment::Request("Fix the logout instead.".to_owned()))
    );
    for retracted in [
      r#"{"agent":"web"}"#,
      r#"{"agent":"web","text":null}"#,
      r#"{"agent":"web","text":"  "}"#,
    ] {
      assert_eq!(
        assignment("correct_message", retracted),
        Some(Assignment::Withdraw),
        "{retracted}"
      );
    }
    assert_eq!(assignment("check_agents", r#"{"project":"web"}"#), None);
    assert_eq!(
      assignment("send_message", r#"{"agent":"web","text":"Fix the login."}"#),
      Some(Assignment::Request("Fix the login.".to_owned()))
    );
  }

  #[test]
  fn only_one_exact_report_object_is_accepted() {
    let report = r#"{"digest":"Login work.","summary":"web needs a choice.","keep":true}"#;
    assert!(Report::parse(report).is_some());
    for malformed in [
      format!("{report}{report}"),
      format!("Here it is: {report}"),
      report.replace("true", "\"yes\""),
      report.replace(r#""digest":"Login work.","#, ""),
      report.replace(r#","keep":true"#, ""),
      report.replace('}', r#","handle":"t7"}"#),
      report.replace('}', r#","kind":"decision"}"#),
      report.trim_end_matches('}').to_owned(),
    ] {
      assert!(Report::parse(&malformed).is_none(), "{malformed}");
    }
  }

  #[test]
  fn an_empty_summary_is_no_news_and_an_unusable_one_is_a_failed_review() {
    let report = |summary: &str| Report {
      digest: String::new(),
      summary: summary.to_owned(),
      keep: true,
    };
    let agent = agent("done");
    assert_eq!(report("  ").account(&agent, SENTENCE_CHARS), Account::Nothing);
    assert_eq!(
      report(" web fixed the login. ").account(&agent, SENTENCE_CHARS),
      Account::News("web fixed the login.")
    );
    assert_eq!(
      report("web (t7) is done.").account(&agent, SENTENCE_CHARS),
      Account::Unusable
    );
  }

  #[test]
  fn a_summary_is_one_line_without_control_characters() {
    let agent = agent("done");
    assert!(valid_summary(
      &agent,
      "web terminou a correção do login.",
      SENTENCE_CHARS
    ));
    for text in [
      "web is done.\nNext",
      "web\u{2028}is done.",
      "web \u{1b}[31mfailed",
      "web (t7) is done.",
    ] {
      assert!(!valid_summary(&agent, text, SENTENCE_CHARS), "{text:?}");
    }
  }

  #[test]
  fn the_fallback_states_the_turn_end_for_every_state() {
    assert_eq!(fallback(&agent("done"), false), "web finished a turn.");
    assert_eq!(fallback(&agent("blocked"), false), "web needs your input.");
    assert_eq!(fallback(&agent("error"), false), "web stopped on an error.");
    assert_eq!(fallback(&agent("done"), true), "Claude Code in web finished a turn.");
  }
}
