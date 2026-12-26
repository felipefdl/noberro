//! Checks whose authority comes from the current human request, not the tool arguments.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use super::{Actor, Internal, Mention, Task, ToolRun, admission, prompts};
use crate::tools::screen::SHOW_SCREEN_TO_AGENT;

const UNKNOWN_TARGET: &str =
  "Not run: the intended agent could not be confirmed. Ask which agent the person means before changing anything.";
const NO_DELIVERY: &str = "Not run: there is no confirmed message to correct or take back from this agent. Do not interrupt it. Ask which \
   agent the person means before sending anything.";
const SCREEN_DECLINED: &str =
  "Not run: this screen action was not confirmed for the current request. Ask the person before trying again.";

#[derive(Deserialize)]
struct Recipient<'a> {
  agent: &'a str,
}

/// A resolved terminal name or spoken variant also counts, but only if the person actually said it.
fn named(agent: &Mention, args: &serde_json::Value, request: &str) -> bool {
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
    || args
      .get("agent")
      .and_then(serde_json::Value::as_str)
      .is_some_and(explicit)
}

/// A delivery belongs to a terminal, not to the window the app may have focused when announcing it.
struct Delivery {
  front: Option<Arc<Mention>>,
  asked_to_confirm: bool,
}

#[derive(Default)]
pub(super) struct Recipients {
  deliveries: HashMap<String, Delivery>,
  /// Neither retrying nor choosing the other agent answers a clarification question.
  blocked: Option<u64>,
}

impl Recipients {
  pub(super) fn delivered(&mut self, agent: &Mention, run: &ToolRun, assigned: bool) {
    if assigned {
      self.deliveries.insert(
        agent.address.clone(),
        Delivery {
          front: run.front.clone(),
          asked_to_confirm: false,
        },
      );
    } else {
      self.deliveries.remove(&agent.address);
    }
  }
}

fn directs_work(name: &str) -> bool {
  matches!(
    name,
    "send_message" | "correct_message" | "interrupt_agent" | "stop_agent" | SHOW_SCREEN_TO_AGENT
  )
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
  /// Reading another agent needs a check after a move. Sending work needs it even when nothing moved.
  pub(super) fn check_recipient(&self, name: &str) -> bool {
    if directs_work(name) {
      return self.herdr.is_some() && self.turns.offered.can_read_front();
    }
    matches!(name, "read_agent" | "show_agent") && (self.turns.front_moved || self.turns.front_check.is_some())
  }

  pub(super) fn confirm_recipient(&mut self, run: &mut ToolRun, agent: Option<&Mention>) -> Result<(), String> {
    let directs = directs_work(&run.name);
    if !directs && !self.turns.front_moved {
      return Ok(());
    }
    let line = self.turns.request_line;
    if directs && self.recipients.blocked == Some(line) {
      return Err(UNKNOWN_TARGET.to_owned());
    }
    let Some(agent) = agent else {
      if directs || self.changes(&run.name) {
        self.recipients.blocked = Some(line);
        return Err(UNKNOWN_TARGET.to_owned());
      }
      return Ok(());
    };
    let mut args: serde_json::Value = serde_json::from_str(&run.arguments).map_err(|_| UNKNOWN_TARGET.to_owned())?;
    if !directs {
      if let Some(front) = self.turns.front.agent()
        && front.address != agent.address
        && !named(agent, &args, &self.turns.asked)
      {
        return Err(prompts::other_agent_call(front, agent));
      }
      return Ok(());
    }
    if let Err(output) = self.authorize_delivery(&run.name, &args, agent) {
      self.recipients.blocked = Some(line);
      if run.name == "send_message" {
        // "Take that back" after a declined send must not interrupt an earlier job on the same terminal.
        self.recipients.deliveries.remove(&agent.address);
      }
      return Err(output);
    }
    // Resolve a name only once. The agent set can change while a permission check is in progress.
    let target = args.get_mut("agent").ok_or_else(|| UNKNOWN_TARGET.to_owned())?;
    if target.as_str() != Some(agent.address.as_str()) {
      *target = json!(agent.address);
      run.arguments = args.to_string();
    }
    Ok(())
  }

  fn authorize_delivery(&mut self, name: &str, args: &serde_json::Value, agent: &Mention) -> Result<(), String> {
    if name == "correct_message" {
      let Some(delivery) = self.recipients.deliveries.get_mut(&agent.address) else {
        return Err(NO_DELIVERY.to_owned());
      };
      // Taking the message back must reach the original recipient, even after focus changed.
      if args
        .get("text")
        .and_then(serde_json::Value::as_str)
        .is_none_or(|text| text.trim().is_empty())
      {
        return Ok(());
      }
      // "Not api" names api too. A replacement across projects needs a separate answer, not a name
      // in the correction itself, and the app's automatic move to the recipient is not that answer.
      if let Some(front) = delivery.front.as_ref().filter(|front| front.address != agent.address)
        && (!delivery.asked_to_confirm || !named(agent, args, &self.turns.asked))
      {
        delivery.asked_to_confirm = true;
        return Err(prompts::replacement_conflict(front, agent));
      }
    }
    match &self.turns.front {
      super::Foreground::Agent(front) if front.address == agent.address => Ok(()),
      super::Foreground::Absent if self.digests.current(&agent.address) => Ok(()),
      _ if named(agent, args, &self.turns.asked) => Ok(()),
      super::Foreground::Agent(front) => Err(prompts::other_agent_call(front, agent)),
      super::Foreground::Absent | super::Foreground::Unknown => Err(UNKNOWN_TARGET.to_owned()),
    }
  }

  /// The quote has matched. Verify the intent separately, before any screen data is collected.
  pub(super) fn review_screen(
    &mut self,
    call_id: String,
    name: String,
    arguments: String,
    recipient: Option<&Mention>,
  ) {
    let Some(model) = self.text_model() else {
      tracing::info!(%name, reason = "no text model", "action declined");
      self.decline(&call_id, &name, SCREEN_DECLINED.to_owned());
      return;
    };
    let sharing = name == SHOW_SCREEN_TO_AGENT;
    let input = json!({
      "request": self.turns.asked,
      "action": if sharing { "share" } else { "look" },
      "recipient": recipient.map(|agent| agent.label.as_str()).or_else(|| {
        serde_json::from_str::<Recipient<'_>>(&arguments).ok().map(|target| target.agent)
      }),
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
        front: None,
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
