//! `watch_agents`: a long poll for clients that wait in the background and tell the person when an agent finishes or
//! needs them.

use std::collections::BTreeMap;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::checks::{Snapshot, last_words, mark_of};
use super::{Agents, Mention, ToolOutcome, failed};
use crate::memory::{Mark, Memory};
use crate::{overview, shape};

/// Default hold of one `watch_agents` request, in seconds.
const DEFAULT_WAIT_SECONDS: u32 = 25;
/// Longest hold of one `watch_agents` request, in seconds.
const MAX_WAIT_SECONDS: u32 = 50;
/// Most characters of what an agent last said in an update.
const GIST_CHARS: usize = 200;

/// `watch_agents` arguments.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct WatchAgentsArgs {
  /// The cursor from the previous call; leave it out on the first call.
  #[serde(default)]
  pub cursor: Option<String>,
  /// Hold the request up to this many seconds while there is no update: default 25, at most 50.
  #[serde(default)]
  #[schemars(range(min = 0, max = 50))]
  pub wait_seconds: Option<u32>,
}

/// What a watch returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct WatchResult {
  /// Pass this to the next call.
  pub cursor: String,
  /// One sentence per agent that finished, became blocked, or hit an error since the previous cursor, to pass on to
  /// the person.
  pub updates: Vec<String>,
  /// The agents of `updates`, in the same order.
  #[serde(skip)]
  #[schemars(skip)]
  pub about: Vec<Mention>,
  /// `updates` without the program and session title, in the same order: what to say of an agent that is the only
  /// one of its project among the updates told together, where the title tells nothing apart.
  #[serde(skip)]
  #[schemars(skip)]
  pub plain: Vec<String>,
}

/// What a cursor remembers: the core and every agent's `(turn, state)`.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Cursor {
  #[serde(rename = "c")]
  core: String,
  #[serde(rename = "a")]
  agents: BTreeMap<String, (u64, String)>,
}

impl Cursor {
  fn of(snapshot: &Snapshot) -> Self {
    let agents = snapshot
      .agents
      .iter()
      .map(|agent| {
        let mark = mark_of(agent);
        (agent.address.clone(), (mark.turn, mark.state))
      })
      .collect();
    Self {
      core: snapshot.core.clone(),
      agents,
    }
  }

  fn encode(&self) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).unwrap_or_default())
  }

  /// The cursor `text` holds, when it is one of this core's.
  fn decode(text: &str, core: &str) -> Option<Self> {
    let bytes = URL_SAFE_NO_PAD.decode(text.trim()).ok()?;
    let cursor: Self = serde_json::from_slice(&bytes).ok()?;
    (cursor.core == core).then_some(cursor)
  }
}

/// Whether moving from `before` (absent for an agent the cursor did not know) to `now` deserves an interruption: the
/// agent finished, became blocked, or hit an error.
fn qualifies(before: Option<&(u64, String)>, now: &Mark) -> bool {
  let moved = before.is_none_or(|(turn, state)| *turn != now.turn || *state != now.state);
  moved && matches!(now.state.as_str(), "done" | "blocked" | "error")
}

/// The addresses of agents in `snapshot` that moved since `cursor` in a way that deserves an interruption, leaving
/// out ignored ones.
fn moved_agents(snapshot: &Snapshot, cursor: &Cursor, memory: &Memory) -> Vec<String> {
  snapshot
    .agents
    .iter()
    .filter(|agent| {
      let mark = mark_of(agent);
      qualifies(cursor.agents.get(&agent.address), &mark)
        && !memory.hides(&Memory::key(&snapshot.core, &agent.address), &mark)
    })
    .map(|agent| agent.address.clone())
    .collect()
}

/// The agent an update names: by program and session title (`Some`), which only tell apart agents of one project,
/// or plainly (`None`).
type Who<'a> = Option<(&'a str, &'a str)>;

/// One sentence about an agent, to pass on to the person: project, `who` it is, what happened to its latest turn, its
/// gist (the news), and its handle. The title only names the session.
fn sentence(project: &str, who: Who<'_>, state: &str, gist: Option<&str>, address: &str) -> String {
  let who = match who {
    None => "the agent".to_owned(),
    Some((program, "")) => format!("the {program} agent"),
    Some((program, title)) => format!("the {program} agent of the session titled \"{title}\""),
  };
  let what = match state {
    "blocked" => "is blocked and waiting on you",
    "error" => "stopped on an error in its latest turn",
    _ => "finished its latest turn",
  };
  let gist = gist
    .filter(|gist| !gist.is_empty())
    .map_or_else(String::new, |gist| format!(" Last said: \"{gist}\""));
  format!("{project}: {who} {what}.{gist} {}", overview::handle(address))
}

impl Agents {
  /// Waits up to `wait` (at most 50 s) for agents to finish, become blocked, or hit an error since `cursor`, and
  /// returns as soon as any did. Without a cursor, or with one that is not valid for this core, it returns at once
  /// with no updates and a cursor of the current state. The cursor holds all the state: several watchers can run
  /// side by side. Ignored agents and helpers are never reported.
  pub async fn watch(&self, cursor: Option<&str>, wait: Duration) -> Result<WatchResult, String> {
    let wait = wait.min(Duration::from_secs(u64::from(MAX_WAIT_SECONDS)));
    let start = Instant::now();
    let mut snapshot = self.snapshot().await.map_err(|error| failed(&error))?;
    let Some(previous) = cursor.and_then(|cursor| Cursor::decode(cursor, &snapshot.core)) else {
      return Ok(WatchResult::empty(&snapshot));
    };
    loop {
      let moved = moved_agents(&snapshot, &previous, &self.memory().load());
      if !moved.is_empty() {
        let (updates, plain) = self.updates(&snapshot, &moved).await;
        let about = snapshot
          .agents
          .iter()
          .filter(|agent| moved.contains(&agent.address))
          .map(Mention::of)
          .collect();
        return Ok(WatchResult {
          cursor: Cursor::of(&snapshot).encode(),
          updates,
          about,
          plain,
        });
      }
      let left = wait.saturating_sub(start.elapsed());
      if left.is_zero() {
        return Ok(WatchResult::empty(&snapshot));
      }
      tokio::time::sleep(self.pace.watch_poll.min(left)).await;
      snapshot = self.snapshot().await.map_err(|error| failed(&error))?;
    }
  }

  /// The `watch_agents` tool: the sentences (or "No updates.") as text, and the cursor and sentences as structured
  /// content.
  pub(super) async fn watch_agents(&self, args: WatchAgentsArgs) -> Result<ToolOutcome, String> {
    let wait = Duration::from_secs(u64::from(args.wait_seconds.unwrap_or(DEFAULT_WAIT_SECONDS)));
    let result = self.watch(args.cursor.as_deref(), wait).await?;
    let text = if result.updates.is_empty() {
      "No updates.".to_owned()
    } else {
      result.updates.join("\n")
    };
    Ok(ToolOutcome {
      text,
      is_error: false,
      about: result.about.clone(),
      structured: serde_json::to_value(result).ok(),
    })
  }

  /// The sentences for the agents at `addresses`, with a gist of each one's visible screen: in full, and plain.
  async fn updates(&self, snapshot: &Snapshot, addresses: &[String]) -> (Vec<String>, Vec<String>) {
    let moved = snapshot
      .agents
      .iter()
      .filter(|agent| addresses.contains(&agent.address))
      .collect();
    let mut gists = last_words(self, moved, GIST_CHARS).await;
    snapshot
      .agents
      .iter()
      .filter(|agent| addresses.contains(&agent.address))
      .map(|agent| {
        let mark = mark_of(agent);
        let program = shape::program_name(agent).unwrap_or("coding");
        let project = overview::project_of(agent);
        let title = overview::tidy_title(&agent.title);
        let gist = gists.remove(&agent.address);
        let say = |who| sentence(&project, who, &mark.state, gist.as_deref(), &agent.address);
        (say(Some((program, title.as_str()))), say(None))
      })
      .unzip()
  }
}

impl WatchResult {
  /// No updates, and the cursor of `snapshot`.
  fn empty(snapshot: &Snapshot) -> Self {
    Self {
      cursor: Cursor::of(snapshot).encode(),
      updates: Vec::new(),
      about: Vec::new(),
      plain: Vec::new(),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn mark(turn: u64, state: &str) -> Mark {
    Mark {
      turn,
      state: state.into(),
    }
  }

  #[test]
  fn finishing_blocking_and_errors_qualify_and_nothing_else_does() {
    let working = (3, "working".to_owned());
    assert!(qualifies(Some(&working), &mark(3, "done")));
    assert!(qualifies(Some(&working), &mark(3, "blocked")));
    assert!(qualifies(Some(&working), &mark(3, "error")));
    assert!(
      qualifies(Some(&(3, "done".to_owned())), &mark(4, "done")),
      "a new turn that finished again"
    );
    assert!(!qualifies(Some(&(3, "done".to_owned())), &mark(4, "working")));
    assert!(!qualifies(Some(&working), &mark(3, "idle")));
    assert!(!qualifies(Some(&(3, "done".to_owned())), &mark(3, "done")));
    assert!(
      qualifies(None, &mark(1, "done")),
      "an agent that started and finished after the cursor"
    );
    assert!(!qualifies(None, &mark(1, "working")));
  }

  #[test]
  fn a_cursor_round_trips_and_belongs_to_one_core() {
    let cursor = Cursor {
      core: "c1".into(),
      agents: BTreeMap::from([("t1".into(), (2, "done".into()))]),
    };
    let text = cursor.encode();
    assert_eq!(Cursor::decode(&text, "c1"), Some(cursor));
    assert_eq!(Cursor::decode(&text, "c2"), None);
    assert_eq!(Cursor::decode("not a cursor", "c1"), None);
  }

  #[test]
  fn sentences_name_the_project_the_session_the_news_and_the_handle() {
    assert_eq!(
      sentence(
        "lakeside",
        Some(("omp", "Compare caching options")),
        "done",
        Some("It works."),
        "t17k"
      ),
      "lakeside: the omp agent of the session titled \"Compare caching options\" finished its latest turn. Last \
       said: \"It works.\" [handle t17k]"
    );
    assert_eq!(
      sentence("working", Some(("claude", "")), "blocked", None, "t3"),
      "working: the claude agent is blocked and waiting on you. [handle t3]"
    );
    assert_eq!(
      sentence("lakeside", None, "done", Some("It works."), "t17k"),
      "lakeside: the agent finished its latest turn. Last said: \"It works.\" [handle t17k]",
      "plain: no program and no session title"
    );
  }
}
