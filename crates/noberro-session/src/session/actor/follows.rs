//! The agents this conversation follows, and what the person was already told about each.
//!
//! A follow starts when the conversation gives an agent work (`request`) or when the person asks to be told about it
//! through `follow_agent` (`asked`). It ends when a review finds nothing left to wait for, when `unfollow_agent` names
//! it, when the request is withdrawn and nothing was asked, when the agent is gone, or when the conversation is
//! reset. Watch follows every agent without an entry here.

use std::collections::{HashMap, VecDeque};

use serde::Deserialize;
use serde_json::json;

use super::resolve::{self, Asked, Order, Resolved, Target};
use super::updates::Assignment;
use super::{Actor, CallResult, FunctionSpec, Internal, Mention, ProviderTool};
use crate::prompts::{self, FOLLOW_AGENT, UNFOLLOW_AGENT};

/// How many of the latest things told about one agent its next review gets.
const TOLD: usize = 3;
const REASON_CHARS: usize = 2_000;

pub(super) fn tools() -> [ProviderTool; 2] {
  [
    ProviderTool::Function(FunctionSpec {
      name: FOLLOW_AGENT.to_owned(),
      description: prompts::FOLLOW_AGENT_DESCRIPTION.to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {
          "agent": resolve::agent_argument(),
          "reason": {
            "type": "string",
            "description": "What the person wants to hear about this agent and when to stop, in their words."
          }
        },
        "required": ["agent", "reason"],
        "additionalProperties": false
      }),
    }),
    ProviderTool::Function(FunctionSpec {
      name: UNFOLLOW_AGENT.to_owned(),
      description: prompts::UNFOLLOW_AGENT_DESCRIPTION.to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {"agent": resolve::agent_argument()},
        "required": ["agent"],
        "additionalProperties": false
      }),
    }),
  ]
}

#[derive(Default)]
struct Follow {
  /// The work this conversation gave the agent.
  request: Option<String>,
  /// What the person asked to be told about it.
  asked: Option<String>,
  /// Changes whenever what is followed changes, so a review of the earlier follow cannot end this one.
  version: u64,
}

#[derive(Default)]
pub(super) struct Follows {
  agents: HashMap<String, Follow>,
  /// The latest news delivered about each agent, oldest first.
  told: HashMap<String, VecDeque<String>>,
  order: Order,
  versions: u64,
}

impl Follows {
  pub(super) fn clear(&mut self) {
    self.agents.clear();
    self.told.clear();
    self.order.clear();
  }

  pub(super) fn is_empty(&self) -> bool {
    self.agents.is_empty() && self.told.is_empty()
  }

  pub(super) fn retain(&mut self, live: &[Mention]) {
    let alive = |address: &String| live.iter().any(|agent| agent.address == *address);
    self.agents.retain(|address, _| alive(address));
    self.told.retain(|address, _| alive(address));
  }

  pub(super) fn contains(&self, address: &str) -> bool {
    self.agents.contains_key(address)
  }

  pub(super) fn request(&self, address: &str) -> Option<&str> {
    self.agents.get(address)?.request.as_deref()
  }

  pub(super) fn asked(&self, address: &str) -> Option<&str> {
    self.agents.get(address)?.asked.as_deref()
  }

  /// Work given to the agent starts or keeps its follow. A withdrawn request ends it unless the person asked for it.
  pub(super) fn assign(&mut self, address: &str, assignment: Assignment) {
    self.versions += 1;
    let version = self.versions;
    match assignment {
      Assignment::Request(text) => {
        let follow = self.agents.entry(address.to_owned()).or_default();
        follow.request = Some(text);
        follow.version = version;
      }
      Assignment::Withdraw => {
        if let Some(follow) = self.agents.get_mut(address) {
          follow.request = None;
          follow.version = version;
          if follow.asked.is_none() {
            self.agents.remove(address);
          }
        }
      }
    }
  }

  /// The person asked to be told about the agent.
  fn ask(&mut self, address: &str, reason: String) {
    self.versions += 1;
    let follow = self.agents.entry(address.to_owned()).or_default();
    follow.asked = Some(reason);
    follow.version = self.versions;
  }

  /// What the agent's follow is now, for a review to end only the follow it saw.
  pub(super) fn version(&self, address: &str) -> Option<u64> {
    self.agents.get(address).map(|follow| follow.version)
  }

  /// A review found nothing left to wait for in the follow at `version`. A follow that changed since goes on.
  pub(super) fn end_reviewed(&mut self, address: &str, version: u64) {
    if self.version(address) == Some(version) {
      self.agents.remove(address);
    }
  }

  /// Whether the agent was followed.
  pub(super) fn end(&mut self, address: &str) -> bool {
    self.agents.remove(address).is_some()
  }

  /// News about the agent was taken to the person.
  pub(super) fn tell(&mut self, address: &str, text: &str) {
    let told = self.told.entry(address.to_owned()).or_default();
    told.push_back(text.to_owned());
    while told.len() > TOLD {
      told.pop_front();
    }
  }

  /// The news did not reach the person after all.
  pub(super) fn untell(&mut self, address: &str, text: &str) {
    if let Some(told) = self.told.get_mut(address)
      && let Some(index) = told.iter().rposition(|known| known == text)
    {
      told.remove(index);
    }
  }

  /// What the person was told about the agent, oldest first.
  pub(super) fn told(&self, address: &str) -> Vec<&str> {
    self
      .told
      .get(address)
      .into_iter()
      .flatten()
      .map(String::as_str)
      .collect()
  }
}

enum Change {
  /// What the person wants to hear and when to stop.
  Follow(String),
  Unfollow,
}

pub(super) struct Event(Resolved<Change>);

fn parse(name: &str, arguments: &str) -> Result<(String, Change), &'static str> {
  #[derive(Deserialize)]
  #[serde(deny_unknown_fields)]
  struct Follow {
    agent: String,
    reason: String,
  }

  #[derive(Deserialize)]
  #[serde(deny_unknown_fields)]
  struct Unfollow {
    agent: String,
  }

  let (agent, change) = if name == FOLLOW_AGENT {
    let Follow { agent, reason } =
      serde_json::from_str(arguments).map_err(|_| "follow_agent needs only an agent and a reason.")?;
    let reason = reason.trim();
    if reason.is_empty() {
      return Err("Give what the person wants to hear about this agent as the reason.");
    }
    (agent, Change::Follow(prompts::shorten(reason, REASON_CHARS)))
  } else {
    let Unfollow { agent } = serde_json::from_str(arguments).map_err(|_| "unfollow_agent needs only an agent.")?;
    (agent, Change::Unfollow)
  };
  if agent.trim().is_empty() {
    return Err("Name the agent to follow or to stop following.");
  }
  Ok((agent, change))
}

impl Actor {
  /// Whether the person hears from the agent on its own: it has a follow, or Watch covers every agent.
  pub(super) fn followed(&self, address: &str) -> bool {
    self.watch || self.follows.contains(address)
  }

  pub(super) fn follow_tool(&mut self, asked: Asked) {
    let resolving = self.resolving(&[FOLLOW_AGENT, UNFOLLOW_AGENT]);
    let token = self.follows.order.begin(resolving);
    let params = parse(&asked.name, &asked.arguments);
    self.resolve_agent(asked, token, params, "Following agents is unavailable.", |resolved| {
      Internal::Follow(Event(resolved))
    });
  }

  pub(super) fn follow_event(&mut self, Event(resolved): Event) {
    self.resolved(resolved, Self::change_follow);
  }

  fn change_follow(&mut self, token: u64, target: Target<Change>) -> CallResult {
    let Target {
      source,
      agent,
      params: change,
    } = target;
    if self.follows.order.cleared(token) || self.agents_source(&source).is_none() {
      return CallResult::error("The agent tools changed before the follow could be updated.");
    }
    if self.follows.order.superseded(token, &agent.address) {
      return CallResult::error("A later follow request for this agent superseded this one.");
    }
    let output = match change {
      Change::Follow(reason) => {
        self.follows.ask(&agent.address, reason);
        format!(
          "{} is followed now. The end of its next turn reaches the person on its own.",
          agent.label
        )
      }
      Change::Unfollow => {
        let was = self.follows.end(&agent.address);
        if !self.watch {
          self.background.cancel(&agent.address);
          let other = |held: &super::Held| held.timer || held.address() != Some(agent.address.as_str());
          self.pending.retain(other);
          self.turns.announcing.retain(other);
        }
        let state = if was {
          "is no longer followed"
        } else {
          "was not followed"
        };
        let watch = if self.watch {
          " Watch is on and still covers all agents."
        } else {
          ""
        };
        format!("{} {state}.{watch}", agent.label)
      }
    };
    self.follows.order.applied(token, agent.address);
    CallResult::text(output)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn agent(address: &str) -> Mention {
    Mention {
      address: address.to_owned(),
      project: "studio".to_owned(),
      title: String::new(),
      state: "done".to_owned(),
      label: format!("the agent at {address}"),
      active_ms: None,
    }
  }

  #[test]
  fn a_follow_call_needs_an_agent_and_what_to_tell() {
    for arguments in [
      r#"{"agent":"api"}"#,
      r#"{"agent":"api","reason":" "}"#,
      r#"{"agent":" ","reason":"Tell me when the build passes."}"#,
      r#"{"agent":"api","reason":"Tell me when the build passes.","minutes":5}"#,
    ] {
      assert!(parse(FOLLOW_AGENT, arguments).is_err(), "{arguments}");
    }
    assert!(
      parse(
        FOLLOW_AGENT,
        r#"{"agent":"api","reason":"Tell me when the build passes."}"#
      )
      .is_ok()
    );
    assert!(parse(UNFOLLOW_AGENT, r#"{"agent":" "}"#).is_err());
    assert!(parse(UNFOLLOW_AGENT, r#"{"agent":"api","reason":"Enough."}"#).is_err());
    assert!(parse(UNFOLLOW_AGENT, r#"{"agent":"api"}"#).is_ok());
  }

  #[test]
  fn a_withdrawn_request_ends_a_follow_only_when_nothing_was_asked() {
    let mut follows = Follows::default();
    follows.assign("t1", Assignment::Request("Fix the login.".to_owned()));
    follows.assign("t2", Assignment::Request("Draft the notes.".to_owned()));
    follows.agents.get_mut("t2").unwrap().asked = Some("Tell me when the notes are ready.".to_owned());
    follows.assign("t1", Assignment::Withdraw);
    follows.assign("t2", Assignment::Withdraw);
    follows.assign("t3", Assignment::Withdraw);
    assert!(!follows.contains("t1") && !follows.contains("t3"));
    assert_eq!(follows.request("t2"), None);
    assert_eq!(follows.asked("t2"), Some("Tell me when the notes are ready."));
  }

  #[test]
  fn only_the_newest_news_of_a_live_agent_is_remembered() {
    let mut follows = Follows::default();
    for text in ["one", "two", "three", "four"] {
      follows.tell("t1", text);
    }
    follows.tell("t2", "gone");
    assert_eq!(follows.told("t1"), ["two", "three", "four"]);
    follows.untell("t1", "four");
    assert_eq!(follows.told("t1"), ["two", "three"]);
    follows.retain(&[agent("t1")]);
    assert_eq!(follows.told("t2"), Vec::<&str>::new());
    follows.clear();
    assert!(follows.is_empty());
  }

  #[test]
  fn a_gone_agent_loses_its_follow_and_a_live_one_keeps_it() {
    let mut follows = Follows::default();
    follows.assign("t1", Assignment::Request("Fix the login.".to_owned()));
    follows.assign("t2", Assignment::Request("Draft the notes.".to_owned()));
    follows.retain(&[agent("t1")]);
    assert!(follows.contains("t1"));
    assert!(!follows.contains("t2"));
  }

  #[test]
  fn a_review_ends_only_the_follow_it_saw() {
    let mut follows = Follows::default();
    follows.assign("t1", Assignment::Request("Fix the login.".to_owned()));
    let seen = follows.version("t1").unwrap();
    follows.ask("t1", "Tell me when it is deployed.".to_owned());
    follows.end_reviewed("t1", seen);
    assert_eq!(follows.asked("t1"), Some("Tell me when it is deployed."));
    follows.end_reviewed("t1", follows.version("t1").unwrap());
    assert!(!follows.contains("t1"));
  }
}
