//! Checks whose authority comes from the current human request, not the tool arguments.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use super::{Actor, Internal, Mention, Task, ToolRun, admission, prompts};
use crate::tools::screen::SHOW_SCREEN_TO_AGENT;

pub(super) const UNKNOWN_TARGET: &str =
  "Not run: the intended agent could not be confirmed. Ask which agent the person means before changing anything.";
const SCREEN_DECLINED: &str =
  "Not run: this screen action was not confirmed for the current request. Ask the person before trying again.";

#[derive(Deserialize)]
struct Recipient<'a> {
  agent: &'a str,
}

/// The resolver already identified this agent. A name the person gave overrides a change of focus.
pub(super) fn named(agent: &Mention, arguments: &str, request: &str) -> bool {
  let request = request.to_lowercase();
  let explicit = |name: &str| {
    let name = name.trim().to_lowercase();
    let part_of_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    !name.is_empty()
      && request.match_indices(&name).any(|(at, found)| {
        !request
          .get(..at)
          .and_then(|s| s.chars().next_back())
          .is_some_and(part_of_name)
          && !request
            .get(at + found.len()..)
            .and_then(|s| s.chars().next())
            .is_some_and(part_of_name)
      })
  };
  explicit(&agent.project)
    || explicit(&agent.title)
    || explicit(&agent.address)
    || serde_json::from_str::<Recipient<'_>>(arguments).is_ok_and(|target| explicit(target.agent))
}

pub(super) struct Reviewed {
  generation: u64,
  request_line: u64,
  call_id: String,
  allowed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Permission {
  allowed: bool,
}

impl Actor {
  /// The quote has matched. Verify the intent separately, before any screen data is collected.
  pub(super) fn review_screen(&mut self, call_id: String, name: String, arguments: String) {
    let Some(model) = self.text_model() else {
      tracing::info!(%name, reason = "no text model", "action declined");
      self.decline(&call_id, &name, SCREEN_DECLINED.to_owned());
      return;
    };
    let sharing = name == SHOW_SCREEN_TO_AGENT;
    let input = json!({
      "request": self.turns.asked,
      "action": if sharing { "share" } else { "look" },
      "recipient": serde_json::from_str::<Recipient<'_>>(&arguments).ok().map(|target| target.agent),
    })
    .to_string();
    let request_line = self.turns.request_line;
    let generation = self.generation;
    let internal = self.internal.clone();
    let id = call_id.clone();
    let task = Task::spawn(async move {
      let started = tokio::time::Instant::now();
      let response = tokio::time::timeout(Duration::from_secs(5), model.complete(prompts::SCREEN_REVIEW, &input)).await;
      let reason = match response {
        Ok(Ok(text)) => match serde_json::from_str::<Permission>(&text) {
          Ok(Permission { allowed: true }) => None,
          Ok(_) => Some("not requested"),
          Err(_) => Some("invalid verdict"),
        },
        Ok(Err(_)) => Some("provider error"),
        Err(_) => Some("timeout"),
      };
      let allowed = reason.is_none();
      tracing::info!(
        sharing,
        allowed,
        reason,
        ms = started.elapsed().as_millis(),
        "screen permission review"
      );
      let _ = internal.send(Internal::ScreenReviewed(Reviewed {
        generation,
        request_line,
        call_id: id,
        allowed,
      }));
    });
    self.thinking();
    self.tools.insert(
      call_id,
      ToolRun {
        name,
        arguments,
        background: false,
        launched: self.background.now(),
        _task: task,
        deadline: None,
      },
    );
  }

  pub(super) fn screen_reviewed(&mut self, result: Reviewed) {
    if result.generation != self.generation {
      return;
    }
    if let Some(held) = self.work.admission.holding() {
      held.push(admission::Call::Screen(result));
      return;
    }
    let Some(run) = self.tools.remove(&result.call_id) else {
      return;
    };
    if self.declined_after_correction(&result.call_id, &run.name) {
      return;
    }
    if !result.allowed || result.request_line != self.turns.request_line || self.turns.asked.is_empty() {
      self.decline(&result.call_id, &run.name, SCREEN_DECLINED.to_owned());
      return;
    }
    self.execute_function(result.call_id, run.name, run.arguments);
  }
}
