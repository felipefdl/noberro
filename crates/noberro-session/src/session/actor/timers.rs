//! A tool call belongs to a turn, but a scheduled check belongs to the conversation. Replacing or
//! canceling it drops its task, including an in-flight review. Its token also rejects queued replies.

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use tokio::time::{Instant, sleep_until, timeout};

use super::resolve::{self, Asked, Order, Resolved, Target};
use super::{
  Actor, CallResult, FunctionSpec, Internal, Mention, ProviderTool, Task, TextProvider, ToolSource, updates,
};
use crate::prompts::{self, CANCEL_TIMER, SET_TIMER};

const REVIEW_TIMEOUT: Duration = Duration::from_secs(40);

pub(super) fn tools() -> [ProviderTool; 2] {
  let agent = resolve::agent_argument();
  [
    ProviderTool::Function(FunctionSpec {
      name: SET_TIMER.to_owned(),
      description: prompts::SET_TIMER_DESCRIPTION.to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {
          "agent": agent,
          "minutes": {"type": "integer", "minimum": 1, "description": "Whole minutes until the check."},
          "reason": {
            "type": "string",
            "description": "What the person wants checked and when to report it. For repeated checks, include when to stop if the person said so."
          },
          "repeat": {
            "type": "boolean",
            "default": false,
            "description": "True only if the person explicitly asked for repeated checks at this interval. Otherwise false, for a single check."
          }
        },
        "required": ["agent", "minutes", "reason"],
        "additionalProperties": false
      }),
    }),
    ProviderTool::Function(FunctionSpec {
      name: CANCEL_TIMER.to_owned(),
      description: prompts::CANCEL_TIMER_DESCRIPTION.to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {"agent": agent},
        "required": ["agent"],
        "additionalProperties": false
      }),
    }),
  ]
}

#[derive(Default)]
pub(super) struct Timers {
  order: Order,
  active: HashMap<String, (u64, Task)>,
}

impl Timers {
  pub(super) fn clear(&mut self) {
    self.order.clear();
    self.active.clear();
  }

  pub(super) fn is_empty(&self) -> bool {
    self.active.is_empty()
  }

  pub(super) fn retain(&mut self, live: &[Mention]) {
    self
      .active
      .retain(|address, _| live.iter().any(|agent| agent.address == *address));
  }

  fn take(&mut self, timer: &Timer) -> bool {
    let address = &timer.agent.address;
    if self.active.get(address).is_none_or(|(token, _)| *token != timer.token) {
      return false;
    }
    self.active.remove(address);
    true
  }
}

struct Schedule {
  minutes: u64,
  reason: String,
  /// The person asked for repeated checks. The review can end them, never start them.
  repeat: bool,
}

impl Schedule {
  fn deadline(&self) -> Option<Instant> {
    let seconds = self.minutes.checked_mul(60)?;
    Instant::now().checked_add(Duration::from_secs(seconds))
  }

  /// When to check again, if the person asked for that and the review found a reason to go on.
  fn next(&self, review: &Review) -> Option<Instant> {
    if self.repeat && review.rearm {
      self.deadline()
    } else {
      None
    }
  }
}

struct Timer {
  token: u64,
  source: Weak<dyn ToolSource>,
  agent: Mention,
  schedule: Schedule,
}

pub(super) struct Event(Message);

enum Message {
  Resolved(Resolved<Option<Schedule>>),
  Due(Timer),
  Reviewed(Timer, Result<Option<Review>, &'static str>),
}

fn parse(name: &str, arguments: &str) -> Result<(String, Option<Schedule>), &'static str> {
  #[derive(Deserialize)]
  #[serde(deny_unknown_fields)]
  struct Set {
    agent: String,
    minutes: u64,
    reason: String,
    #[serde(default)]
    repeat: bool,
  }

  #[derive(Deserialize)]
  #[serde(deny_unknown_fields)]
  struct Cancel {
    agent: String,
  }

  let (agent, schedule) = if name == SET_TIMER {
    let Set {
      agent,
      minutes,
      reason,
      repeat,
    } = serde_json::from_str(arguments).map_err(
      |_| "set_timer needs an agent, a positive whole number of minutes and a reason; repeat is true or false.",
    )?;
    if minutes == 0 || reason.trim().is_empty() {
      return Err("Give a positive whole number of minutes and a reason for the check.");
    }
    (
      agent,
      Some(Schedule {
        minutes,
        reason,
        repeat,
      }),
    )
  } else {
    let Cancel { agent } = serde_json::from_str(arguments).map_err(|_| "cancel_timer needs only an agent.")?;
    (agent, None)
  };
  if agent.trim().is_empty() {
    return Err("Name the agent for this timer.");
  }
  Ok((agent, schedule))
}

impl Actor {
  pub(super) fn timer_tool(&mut self, asked: Asked) {
    let resolving = self.resolving(&[SET_TIMER, CANCEL_TIMER]);
    let token = self.timers.order.begin(resolving);
    let params = parse(&asked.name, &asked.arguments);
    self.resolve_agent(asked, token, params, "Agent timers are unavailable.", |resolved| {
      Internal::Timer(Event(Message::Resolved(resolved)))
    });
  }

  pub(super) fn timer_event(&mut self, Event(message): Event) {
    match message {
      Message::Resolved(resolved) => self.resolved(resolved, Self::change_timer),
      Message::Due(timer) => {
        if self.timers.take(&timer)
          && let Some(source) = self.agents_source(&timer.source)
        {
          self.review_timer(timer, source);
        }
      }
      Message::Reviewed(timer, result) => {
        if self.timers.take(&timer) && self.agents_source(&timer.source).is_some() {
          self.timer_reviewed(timer, result);
        }
      }
    }
  }

  fn change_timer(&mut self, token: u64, target: Target<Option<Schedule>>) -> CallResult {
    let Target {
      source,
      agent,
      params: schedule,
    } = target;
    if self.timers.order.cleared(token) || self.agents_source(&source).is_none() {
      return CallResult::error("The agent tools changed before the timer could be updated.");
    }
    if self.timers.order.superseded(token, &agent.address) {
      return CallResult::error("A later timer request for this agent superseded this one.");
    }
    let address = agent.address.clone();
    let output = if let Some(schedule) = schedule {
      let Some(deadline) = schedule.deadline() else {
        return CallResult::error("The timer interval is too long.");
      };
      let repeating = if schedule.repeat { ", repeating" } else { "" };
      let output = format!("Timer set for {} in {} min{repeating}.", agent.label, schedule.minutes);
      self.arm_timer(
        Timer {
          token,
          source,
          agent,
          schedule,
        },
        deadline,
      );
      output
    } else if self.timers.active.remove(&address).is_some() {
      format!("Timer canceled for {}.", agent.label)
    } else {
      format!("{} had no timer.", agent.label)
    };
    // The previous check may have finished while the person was speaking.
    self
      .pending
      .retain(|held| !held.timer || held.address() != Some(address.as_str()));
    self.timers.order.applied(token, address);
    CallResult::text(output)
  }

  fn arm_timer(&mut self, timer: Timer, deadline: Instant) {
    let address = timer.agent.address.clone();
    let token = timer.token;
    let internal = self.internal.clone();
    let task = Task::spawn(async move {
      sleep_until(deadline).await;
      let _ = internal.send(Internal::Timer(Event(Message::Due(timer))));
    });
    self.timers.active.insert(address, (token, task));
  }

  fn review_timer(&mut self, mut timer: Timer, source: Arc<dyn ToolSource>) {
    let address = timer.agent.address.clone();
    let token = timer.token;
    let internal = self.internal.clone();
    let model = self.text_model();
    let language = self.config.profile.provider_settings().language_hint;
    let task = Task::spawn(async move {
      let review = timer.review(source.as_ref(), model.as_deref(), language.as_deref());
      let result = timeout(REVIEW_TIMEOUT, review).await.unwrap_or(Err("review timed out"));
      let _ = internal.send(Internal::Timer(Event(Message::Reviewed(timer, result))));
    });
    self.timers.active.insert(address, (token, task));
  }

  fn timer_reviewed(&mut self, timer: Timer, result: Result<Option<Review>, &'static str>) {
    let review = match result {
      Ok(None) => return,
      Ok(Some(review)) => review,
      Err(error) => {
        tracing::info!(%error, "agent timer check failed");
        let text = format!("I couldn't check {} when the timer went off.", timer.agent.project);
        self.timer_report(timer.agent, text);
        return;
      }
    };
    let summary = review.summary.trim();
    if !summary.is_empty() {
      self.timer_report(timer.agent.clone(), summary.to_owned());
    }
    if let Some(deadline) = timer.schedule.next(&review) {
      self.arm_timer(timer, deadline);
    }
  }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
  summary: String,
  rearm: bool,
}

impl Timer {
  /// `None` means the terminal is gone. A project or title match must not redirect a check to another agent.
  async fn review(
    &mut self,
    source: &dyn ToolSource,
    model: Option<&dyn TextProvider>,
    language: Option<&str>,
  ) -> Result<Option<Review>, &'static str> {
    let agents = source
      .agents_now()
      .ok_or("listing unavailable")?
      .await
      .map_err(|_| "listing failed")?;
    let Some(agent) = agents.into_iter().find(|agent| agent.address == self.agent.address) else {
      return Ok(None);
    };
    self.agent = agent;
    let model = model.ok_or("text model unavailable")?;
    let screen = source
      .digest_material(&self.agent.address)
      .ok_or("screen unavailable")?
      .await
      .map_err(|_| "screen read failed")?
      .unwrap_or_default();
    let input = prompts::timer_input(
      &self.agent,
      &self.schedule.reason,
      self.schedule.minutes,
      // A scheduled check reads as much of the screen as it always has, however much the source returns.
      super::super::digests::tail(&screen, super::super::digests::DETAIL_CHARS),
      language,
    );
    let answer = model
      .complete(prompts::TIMER_INSTRUCTIONS, &input)
      .await
      .map_err(|_| "review failed")?;
    let review: Review = serde_json::from_str(&answer).map_err(|_| "invalid timer review")?;
    let summary = review.summary.trim();
    if !summary.is_empty() && !updates::valid_summary(&self.agent, summary, updates::SENTENCE_CHARS) {
      return Err("invalid timer summary");
    }
    Ok(Some(review))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn invalid_timer_arguments_cannot_replace_or_cancel_a_check() {
    for arguments in [
      r#"{"agent":"api","minutes":0,"reason":"Check the build"}"#,
      r#"{"agent":"api","minutes":1.5,"reason":"Check the build"}"#,
      r#"{"agent":"api","minutes":1,"reason":" "}"#,
      r#"{"agent":"api","minutes":1,"reason":"Check the build","repeat":"yes"}"#,
      r#"{"agent":"api","minutes":1,"reason":"Check the build","every":1}"#,
    ] {
      assert!(parse(SET_TIMER, arguments).is_err());
    }
    assert!(parse(CANCEL_TIMER, r#"{"agent":" "}"#).is_err());
    assert!(parse(CANCEL_TIMER, r#"{"agent":"api","minutes":1}"#).is_err());
  }

  #[test]
  fn a_check_repeats_only_when_the_call_asked_for_it_and_the_review_goes_on() {
    let schedule = |arguments| parse(SET_TIMER, arguments).unwrap().1.unwrap();
    let review = |rearm| Review {
      summary: String::new(),
      rearm,
    };
    let once = schedule(r#"{"agent":"api","minutes":1,"reason":"Check every minute until it passes"}"#);
    assert!(
      once.next(&review(true)).is_none(),
      "the reason alone never repeats a check"
    );
    let repeated = schedule(r#"{"agent":"api","minutes":1,"reason":"Check until it passes","repeat":true}"#);
    assert!(repeated.next(&review(true)).is_some());
    assert!(repeated.next(&review(false)).is_none());
  }

  #[test]
  fn overflowing_minutes_do_not_wrap_to_a_shorter_timer() {
    let schedule = Schedule {
      minutes: u64::MAX / 60 + 1,
      reason: "Check the build".to_owned(),
      repeat: false,
    };
    assert!(schedule.deadline().is_none());
  }
}
