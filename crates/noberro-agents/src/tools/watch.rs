//! `watch_agents`: a long poll for clients that wait in the background and tell the person when an agent finishes or
//! needs them.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::checks::{Snapshot, mark_of, screen_excerpts};
use super::{Agents, Mention, ToolOutcome, failed};
use crate::hc::Terminal;
use crate::memory::{Mark, Memory};
use crate::overview::SCREEN_LABEL;
use crate::{overview, shape};

/// Default hold of one `watch_agents` request, in seconds.
const DEFAULT_WAIT_SECONDS: u32 = 25;
/// Longest hold of one `watch_agents` request, in seconds.
const MAX_WAIT_SECONDS: u32 = 50;
/// Most characters of visible terminal text in an update.
const WATCH_SCREEN_CHARS: usize = 200;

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
  /// One update per agent that finished, became blocked, or hit an error since the previous cursor.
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

/// Whether moving from `before` (absent for an agent the cursor did not know) to `now` is the start of new work.
/// Going on after a block in the same turn is not.
fn starts(before: Option<&(u64, String)>, now: &Mark) -> bool {
  now.state == "working"
    && before.is_none_or(|(turn, state)| *turn != now.turn || !matches!(state.as_str(), "working" | "blocked"))
}

/// Agents whose move since `cursor` counts by `counts`, excluding ignored agents.
fn moved_agents<'a>(
  snapshot: &'a Snapshot,
  cursor: &Cursor,
  memory: &Memory,
  counts: fn(Option<&(u64, String)>, &Mark) -> bool,
) -> Vec<(&'a Terminal, Mark)> {
  snapshot
    .agents
    .iter()
    .filter_map(|agent| {
      let mark = mark_of(agent);
      (counts(cursor.agents.get(&agent.address), &mark)
        && !memory.hides(&Memory::key(&snapshot.core, &agent.address), &mark))
      .then_some((agent, mark))
    })
    .collect()
}

/// The agent an update names: by program and session title (`Some`), which only tell apart agents of one project,
/// or plainly (`None`).
type Who<'a> = Option<(&'a str, &'a str)>;

/// An update names the project and agent, reports its status, then quotes visible terminal text if available.
fn sentence(project: &str, who: Who<'_>, state: &str, excerpt: Option<&str>, address: &str) -> String {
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
  let mut line = format!("{project}: {who} {what}.");
  if let Some(excerpt) = excerpt.filter(|text| !text.is_empty()) {
    let _ = write!(line, " {SCREEN_LABEL}: \"{excerpt}\"");
  }
  let _ = write!(line, " {}", overview::handle(address));
  line
}

impl Agents {
  /// Waits up to `wait` (at most 50 s) for agents to finish, become blocked, or hit an error since `cursor`, and
  /// returns as soon as any did. Without a cursor, or with one that is not valid for this core, it returns at once
  /// with no updates and a cursor of the current state. The cursor holds all the state: several watchers can run
  /// side by side. Ignored agents and helpers are never reported.
  pub async fn watch(&self, cursor: Option<&str>, wait: Duration) -> Result<WatchResult, String> {
    Ok(self.poll(cursor, wait, false).await?.0)
  }

  /// [`Self::watch`] that also returns as soon as an agent starts new work: the updates of that poll, which may be
  /// none, and the agents that started. Without a valid cursor nothing has started.
  pub async fn watch_with_starts(
    &self,
    cursor: Option<&str>,
    wait: Duration,
  ) -> Result<(WatchResult, Vec<Mention>), String> {
    self.poll(cursor, wait, true).await
  }

  /// The poll behind both watches. Without `with_starts`, starts neither end the wait nor are returned.
  async fn poll(
    &self,
    cursor: Option<&str>,
    wait: Duration,
    with_starts: bool,
  ) -> Result<(WatchResult, Vec<Mention>), String> {
    let wait = wait.min(Duration::from_secs(u64::from(MAX_WAIT_SECONDS)));
    let start = Instant::now();
    let mut snapshot = self.snapshot().await.map_err(|error| failed(&error))?;
    let Some(previous) = cursor.and_then(|cursor| Cursor::decode(cursor, &snapshot.core)) else {
      return Ok((WatchResult::empty(&snapshot), Vec::new()));
    };
    loop {
      let memory = self.memory().load();
      let moved = moved_agents(&snapshot, &previous, &memory, qualifies);
      let started: Vec<Mention> = if with_starts {
        let started = moved_agents(&snapshot, &previous, &memory, starts);
        started.into_iter().map(|(agent, _)| Mention::of(agent)).collect()
      } else {
        Vec::new()
      };
      if !moved.is_empty() || !started.is_empty() {
        let (updates, plain) = self.updates(&moved).await;
        let about = moved.into_iter().map(|(agent, _)| Mention::of(agent)).collect();
        let news = WatchResult {
          cursor: Cursor::of(&snapshot).encode(),
          updates,
          about,
          plain,
        };
        return Ok((news, started));
      }
      let left = wait.saturating_sub(start.elapsed());
      if left.is_zero() {
        return Ok((WatchResult::empty(&snapshot), Vec::new()));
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
      structured: serde_json::to_value(&result).ok(),
      about: result.about,
    })
  }

  /// The same updates with and without the program and session title, in snapshot order.
  async fn updates(&self, moved: &[(&Terminal, Mark)]) -> (Vec<String>, Vec<String>) {
    let requests = moved
      .iter()
      .map(|(agent, _)| (agent.address.clone(), WATCH_SCREEN_CHARS));
    let excerpts = screen_excerpts(&self.hc, requests).await;
    moved
      .iter()
      .zip(excerpts)
      .map(|((agent, mark), excerpt)| {
        let program = shape::program_name(agent).unwrap_or("coding");
        let project = overview::project_of(agent);
        let title = overview::tidy_title(&agent.title);
        let say = |who| sentence(&project, who, &mark.state, excerpt.as_deref(), &agent.address);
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
  fn new_work_starts_and_going_on_after_a_block_does_not() {
    for settled in ["idle", "done", "error"] {
      assert!(starts(Some(&(3, settled.to_owned())), &mark(3, "working")), "{settled}");
    }
    assert!(starts(Some(&(3, "working".to_owned())), &mark(4, "working")));
    assert!(starts(Some(&(3, "blocked".to_owned())), &mark(4, "working")));
    assert!(starts(None, &mark(1, "working")), "an agent the cursor did not know");
    assert!(!starts(Some(&(3, "working".to_owned())), &mark(3, "working")));
    assert!(!starts(Some(&(3, "blocked".to_owned())), &mark(3, "working")));
    assert!(!starts(Some(&(3, "working".to_owned())), &mark(4, "done")));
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
  fn sentences_distinguish_status_from_visible_terminal_text() {
    assert_eq!(
      sentence(
        "lakeside",
        Some(("omp", "Compare caching options")),
        "done",
        Some("It works."),
        "t17k"
      ),
      "lakeside: the omp agent of the session titled \"Compare caching options\" finished its latest turn. \
       Visible terminal text: \"It works.\" [handle t17k]"
    );
    assert_eq!(
      sentence("working", Some(("claude", "")), "blocked", None, "t3"),
      "working: the claude agent is blocked and waiting on you. [handle t3]"
    );
    assert_eq!(
      sentence("lakeside", None, "done", Some("> Deploy it"), "t17k"),
      "lakeside: the agent finished its latest turn. Visible terminal text: \"> Deploy it\" [handle t17k]",
      "plain: no program and no session title"
    );
  }
}
