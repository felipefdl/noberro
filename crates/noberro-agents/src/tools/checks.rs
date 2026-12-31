//! The overview tools: `check_agents`, `ignore_agents`, and `unignore_agents`.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use tokio::task::JoinSet;

use super::{AboutResult, Agents, Mention, ToolResult, failed, now_ms};
use crate::hc::{HcClient, HcError, Terminal};
use crate::memory::{Ignore, Mark, Memory};
use crate::names::{self, NameMatch};
use crate::overview::{self, Entry, Footer, LATEST_SCREEN_CHARS, SCREEN_CHARS, SHORT_SCREEN_CHARS};
use crate::shape;

/// Longest wait for one terminal's details or screen; a terminal that takes longer is shown without them.
pub(super) const FETCH_BOUND: Duration = Duration::from_secs(4);

/// Which agents `check_agents` reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
  /// Only agents that changed since the last check, which then count as seen.
  #[default]
  New,
  /// Every agent in the hours window, without changing what counts as seen.
  All,
}

/// How long `ignore_agents` hides an agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Until {
  /// Until its turn or state changes.
  #[default]
  ItChanges,
  /// Until `unignore_agents` or its terminal ends.
  Forever,
}

/// `check_agents` arguments.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CheckAgentsArgs {
  /// `new` when left out.
  #[serde(default)]
  pub scope: Scope,
  /// Only projects whose name contains this text (case does not matter). With scope `all`, the hours window does
  /// not apply and every agent gets a full entry.
  #[serde(default)]
  pub project: Option<String>,
  /// List agents active in the last this many hours: default 12.
  #[serde(default)]
  #[schemars(range(min = 0.1, max = 720.0))]
  pub within_hours: Option<f64>,
  /// Only the most recently active of all agents, with a longer excerpt of visible terminal text. Not for an agent
  /// already discussed ("did it finish"): another may have been active since, so pass its project with scope `all`.
  #[serde(default)]
  pub latest: bool,
}

/// `ignore_agents` arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct IgnoreAgentsArgs {
  /// Agent handles, names, or project names (every agent in that project). A misspelled or misheard name, or part of
  /// a project's name, is matched when only one fits.
  pub agents: Vec<String>,
  /// `it_changes` when left out.
  #[serde(default)]
  pub until: Until,
}

/// `unignore_agents` arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UnignoreAgentsArgs {
  /// Agent handles, names, or project names; a misspelled or misheard name is matched to the closest one.
  pub agents: Vec<String>,
}

/// The live terminals sorted out for the overview.
pub(super) struct Snapshot {
  pub(super) core: String,
  /// Terminals that report agent status and were not started by another listed terminal.
  pub(super) agents: Vec<Terminal>,
  /// Terminals each terminal started.
  pub(super) helpers: HashMap<String, usize>,
  /// Live terminals that report no agent status.
  pub(super) plain: usize,
  /// Memory keys of every live terminal.
  pub(super) live_keys: HashSet<String>,
  /// Machines whose terminals could not be listed.
  pub(super) unreachable: Vec<String>,
}

pub(super) fn mark_of(terminal: &Terminal) -> Mark {
  Mark {
    turn: terminal.turn,
    state: terminal
      .status
      .as_ref()
      .map_or_else(String::new, |status| status.state.clone()),
  }
}

impl Agents {
  pub(super) async fn check_agents(&self, args: CheckAgentsArgs) -> AboutResult {
    let snapshot = self.snapshot().await.map_err(|error| failed(&error))?;
    let project = args
      .project
      .as_deref()
      .map(str::trim)
      .filter(|project| !project.is_empty());
    let (filter, matched) = match project_filter(&snapshot.agents, project) {
      Ok(found) => found,
      Err(ask) => return Ok((ask, Vec::new())),
    };
    let explicit = filter.is_some() && args.scope == Scope::All;
    let changed_only = args.scope == Scope::New && !args.latest;
    let window_secs = window_secs(args.within_hours);
    let window = window_words(window_secs);
    let now = now_ms();
    let _guard = self.memory_lock.lock().await;
    let mut memory = self.memory().load();
    let mut footer = Footer {
      plain: snapshot.plain,
      unreachable: snapshot.unreachable,
      ..Footer::default()
    };
    let mut candidates: Vec<(Terminal, String, Mark)> = Vec::new();
    for agent in snapshot.agents {
      if filter
        .as_ref()
        .is_some_and(|filter| !overview::project_of(&agent).to_lowercase().contains(filter))
      {
        continue;
      }
      let key = Memory::key(&snapshot.core, &agent.address);
      let mark = mark_of(&agent);
      if memory.is_ignored(&key, &mark) {
        footer.ignored += 1;
      } else {
        candidates.push((agent, key, mark));
      }
    }
    if args.latest {
      return Ok(self.latest(candidates, &snapshot.helpers, now).await);
    }
    let mut older = 0;
    let mut shown: Vec<(Terminal, String, Mark)> = Vec::new();
    for (agent, key, mark) in candidates {
      let age_secs = now.saturating_sub(overview::activity_ms(&agent)) / 1_000;
      if !(explicit || overview::needs_person(&mark.state) || age_secs <= window_secs) {
        older += 1;
      } else if changed_only && memory.seen.get(&key) == Some(&mark) {
        *footer.unchanged.entry(mark.state).or_default() += 1;
      } else {
        shown.push((agent, key, mark));
      }
    }
    if !explicit {
      footer.older = Some((older, window.clone()));
    }
    let mut entries: Vec<Entry> = shown
      .iter()
      .map(|(agent, _, mark)| entry_for(agent, mark, &snapshot.helpers, now))
      .collect();
    overview::arrange(&mut entries, if explicit { usize::MAX } else { overview::FULL_ENTRIES });
    let requests = entries.iter().map(|entry| {
      let limit = if entry.full { SCREEN_CHARS } else { SHORT_SCREEN_CHARS };
      (entry.address.clone(), limit)
    });
    let excerpts = screen_excerpts(&self.hc, requests).await;
    for (entry, excerpt) in entries.iter_mut().zip(excerpts) {
      entry.screen_excerpt = excerpt;
    }
    let heading = match (entries.is_empty(), project) {
      (true, Some(project)) if explicit => format!("No agent in a project matching \"{project}\"."),
      (true, _) if changed_only && !footer.unchanged.is_empty() => "No agent has changed since the last check.".into(),
      (true, _) => format!("No agent was active in the last {window}."),
      (false, Some(project)) if explicit => overview::heading(&entries, &format!("in projects matching \"{project}\"")),
      (false, _) if changed_only => overview::heading(&entries, "changed since the last check"),
      (false, _) => overview::heading(&entries, &format!("active in the last {window}")),
    };
    let (text, listed) = overview::render(&entries, &heading, &footer, changed_only);
    let about = mentions(&listed, &shown);
    if changed_only {
      let listed: HashSet<String> = listed.into_iter().collect();
      for (agent, key, mark) in shown {
        if listed.contains(&agent.address) {
          memory.seen.insert(key, mark);
        }
      }
    }
    memory.prune(&snapshot.core, &snapshot.live_keys);
    if let Err(error) = self.memory().save(&memory) {
      tracing::warn!(file = %self.memory().path().display(), %error, "cannot save what check_agents reported");
    }
    Ok((prefixed(matched, text), about))
  }

  pub(super) async fn ignore_agents(&self, args: IgnoreAgentsArgs) -> ToolResult {
    let snapshot = self.snapshot().await.map_err(|error| failed(&error))?;
    let (matched, note) = resolve(&snapshot.agents, &args.agents)?;
    let _guard = self.memory_lock.lock().await;
    let mut memory = self.memory().load();
    for agent in &matched {
      let mark = mark_of(agent);
      let ignore = match args.until {
        Until::ItChanges => Ignore::ItChanges {
          turn: mark.turn,
          state: mark.state,
        },
        Until::Forever => Ignore::Forever,
      };
      memory
        .ignored
        .insert(Memory::key(&snapshot.core, &agent.address), ignore);
    }
    memory.prune(&snapshot.core, &snapshot.live_keys);
    self
      .memory()
      .save(&memory)
      .map_err(|error| format!("cannot save the ignore list: {error}"))?;
    let until = match args.until {
      Until::ItChanges => "until they change",
      Until::Forever => "until you show them again",
    };
    Ok(format!(
      "Ignoring {} {until}: {}.{}",
      count(matched.len()),
      names(&matched),
      note
    ))
  }

  pub(super) async fn unignore_agents(&self, args: UnignoreAgentsArgs) -> ToolResult {
    let snapshot = self.snapshot().await.map_err(|error| failed(&error))?;
    let (matched, note) = resolve(&snapshot.agents, &args.agents)?;
    let _guard = self.memory_lock.lock().await;
    let mut memory = self.memory().load();
    let shown: Vec<&Terminal> = matched
      .into_iter()
      .filter(|agent| {
        memory
          .ignored
          .remove(&Memory::key(&snapshot.core, &agent.address))
          .is_some()
      })
      .collect();
    self
      .memory()
      .save(&memory)
      .map_err(|error| format!("cannot save the ignore list: {error}"))?;
    if shown.is_empty() {
      return Ok(format!("None of those agents were ignored.{note}"));
    }
    Ok(format!(
      "Showing {} again: {}.{}",
      count(shown.len()),
      names(&shown),
      note
    ))
  }
}

/// The agents at `listed`, in that order.
fn mentions(listed: &[String], shown: &[(Terminal, String, Mark)]) -> Vec<Mention> {
  listed
    .iter()
    .filter_map(|address| shown.iter().find(|(agent, ..)| &agent.address == address))
    .map(|(agent, ..)| Mention::of(agent))
    .collect()
}

/// Default window for `check_agents`, in hours.
const DEFAULT_WINDOW_HOURS: f64 = 12.0;
/// Longest window for `check_agents`, in hours.
const MAX_WINDOW_HOURS: f64 = 720.0;

/// The window in seconds from `within_hours`: the default when absent or not a number, else at least six minutes
/// and at most 720 hours.
fn window_secs(within_hours: Option<f64>) -> u64 {
  let hours = within_hours
    .filter(|hours| hours.is_finite())
    .unwrap_or(DEFAULT_WINDOW_HOURS)
    .clamp(0.1, MAX_WINDOW_HOURS);
  Duration::from_secs_f64(hours * 3_600.0).as_secs()
}

/// The window in words: "30 min", "1 hour", "48 hours", "30 days".
fn window_words(secs: u64) -> String {
  let hours = (secs + 1_800) / 3_600;
  match secs {
    0..3_600 => format!("{} min", (secs / 60).max(1)),
    _ if hours < 72 => overview::counted(usize::try_from(hours).unwrap_or(usize::MAX), "hour"),
    _ => format!("{} days", (hours + 12) / 24),
  }
}

/// The entry for `agent`, without screen text and not yet ranked.
fn entry_for(agent: &Terminal, mark: &Mark, helpers: &HashMap<String, usize>, now_ms: u64) -> Entry {
  Entry {
    address: agent.address.clone(),
    project: overview::project_of(agent),
    program: shape::program_name(agent).unwrap_or("coding").to_owned(),
    state: mark.state.clone(),
    since_secs: now_ms.saturating_sub(overview::activity_ms(agent)) / 1_000,
    title: overview::tidy_title(&agent.title),
    helpers: helpers.get(&agent.address).copied().unwrap_or(0),
    screen_excerpt: None,
    full: true,
  }
}

impl Agents {
  /// The single most recently active of `candidates` as one full entry with a longer end of its screen, whatever its
  /// state.
  async fn latest(
    &self,
    candidates: Vec<(Terminal, String, Mark)>,
    helpers: &HashMap<String, usize>,
    now: u64,
  ) -> (String, Vec<Mention>) {
    let Some((agent, _, mark)) = candidates
      .into_iter()
      .max_by_key(|(agent, ..)| overview::activity_ms(agent))
    else {
      return ("No agents are running.".to_owned(), Vec::new());
    };
    let mut entry = entry_for(&agent, &mark, helpers, now);
    entry.screen_excerpt = read_excerpt(&self.hc, &entry.address, LATEST_SCREEN_CHARS).await;
    let text = format!(
      "The most recently active agent:\n{}\n{} {}",
      overview::entry_line(&entry),
      overview::HANDLE_NOTE,
      overview::TITLE_NOTE
    );
    (text, vec![Mention::of(&agent)])
  }

  /// The live terminals, sorted into agents, helpers, and plain terminals, with lean entries filled in.
  pub(super) async fn snapshot(&self) -> Result<Snapshot, HcError> {
    let (status, listing) = tokio::join!(self.hc.server_status(), self.hc.listing(false));
    let core = status?.core.id;
    let listing = listing?;
    let live: Vec<Terminal> = listing
      .terminals
      .into_iter()
      .filter(|terminal| terminal.state == "live")
      .collect();
    let helpers = overview::helper_counts(&live);
    let listed: HashSet<String> = live.iter().map(|terminal| terminal.address.clone()).collect();
    let live_keys = listed.iter().map(|address| Memory::key(&core, address)).collect();
    let mut agents = Vec::new();
    let mut plain = 0;
    for terminal in live {
      if overview::parent_address(&terminal).is_some_and(|parent| listed.contains(&parent)) {
        continue;
      }
      if terminal.status.is_some() {
        agents.push(terminal);
      } else {
        plain += 1;
      }
    }
    let unreachable = listing
      .machines
      .into_iter()
      .filter(|machine| machine.state != "connected")
      .map(|machine| machine.name)
      .collect();
    let agents = enrich(&self.hc, agents).await;
    Ok(Snapshot {
      core,
      agents,
      helpers,
      plain,
      live_keys,
      unreachable,
    })
  }
}

/// Fills in what a lean listing leaves out (no `status_ms`) with one bounded `terminal.get` per agent, all at once.
/// An agent whose details do not come in time keeps what the listing said.
async fn enrich(hc: &HcClient, agents: Vec<Terminal>) -> Vec<Terminal> {
  let mut done = Vec::with_capacity(agents.len());
  let mut tasks = JoinSet::new();
  for (index, agent) in agents.into_iter().enumerate() {
    if agent.status_ms.is_some() {
      done.push((index, agent));
      continue;
    }
    let hc = hc.clone();
    tasks.spawn(async move {
      match tokio::time::timeout(FETCH_BOUND, hc.get(&agent.address)).await {
        Ok(Ok(full)) if full.status.is_some() => (index, full),
        _ => (index, agent),
      }
    });
  }
  while let Some(joined) = tasks.join_next().await {
    if let Ok(entry) = joined {
      done.push(entry);
    }
  }
  done.sort_by_key(|(index, _)| *index);
  done.into_iter().map(|(_, agent)| agent).collect()
}

/// Read only the visible screen: reading history scrolls a full-screen program in the person's window.
async fn read_excerpt(hc: &HcClient, address: &str, max_chars: usize) -> Option<String> {
  let screen = tokio::time::timeout(FETCH_BOUND, hc.read(address, 0))
    .await
    .ok()?
    .ok()?;
  Some(shape::screen_excerpt(&screen.text, max_chars))
}

/// Read the requested addresses concurrently, keeping each excerpt in request order even when a read fails.
pub(super) async fn screen_excerpts(
  hc: &HcClient,
  requests: impl Iterator<Item = (String, usize)>,
) -> Vec<Option<String>> {
  let mut tasks = JoinSet::new();
  for (index, (address, limit)) in requests.enumerate() {
    let hc = hc.clone();
    tasks.spawn(async move { (index, read_excerpt(&hc, &address, limit).await) });
  }
  let mut excerpts = vec![None; tasks.len()];
  while let Some(joined) = tasks.join_next().await {
    if let Ok((index, excerpt)) = joined
      && let Some(slot) = excerpts.get_mut(index)
    {
      *slot = excerpt;
    }
  }
  excerpts
}

/// The agents `queries` name, each once, and a note on the rest: names matched loosely, names that could mean several
/// projects, and names that matched nothing. The error is that note when no agent was found.
fn resolve<'a>(agents: &'a [Terminal], queries: &[String]) -> Result<(Vec<&'a Terminal>, String), String> {
  let mut matched: Vec<&Terminal> = Vec::new();
  let mut unmatched = Vec::new();
  let mut notes = String::new();
  for query in queries
    .iter()
    .map(|query| query.trim())
    .filter(|query| !query.is_empty())
  {
    let (found, note) = match named(agents, query) {
      Ok((found, note)) => {
        if found.is_empty() {
          unmatched.push(query.to_owned());
        }
        (found, note)
      }
      Err(question) => (Vec::new(), Some(question)),
    };
    if let Some(note) = note {
      notes.push(' ');
      notes.push_str(&note);
    }
    for agent in found {
      if !matched.iter().any(|seen| seen.address == agent.address) {
        matched.push(agent);
      }
    }
  }
  if matched.is_empty() && notes.is_empty() {
    return Err(no_match(&unmatched));
  }
  notes.push_str(&unmatched_note(&unmatched));
  if matched.is_empty() {
    return Err(format!("Nothing was changed.{notes}"));
  }
  Ok((matched, notes))
}

/// The agents one name means, with a note when the match was loose: a handle, the exact name of a project or agent,
/// the only project whose name contains it, else the project or agent clearly closest as heard. The error asks which
/// one when several fit, so that a name never covers more projects than the person named.
fn named<'a>(agents: &'a [Terminal], query: &str) -> Result<(Vec<&'a Terminal>, Option<String>), String> {
  let shown = overview::shown_address(query);
  let address = shown.unwrap_or(query);
  if let Some(agent) = agents.iter().find(|agent| agent.address == address) {
    return Ok((vec![agent], None));
  }
  if shown.is_some() {
    return Ok((Vec::new(), None));
  }
  let projects: Vec<String> = agents.iter().map(overview::project_of).collect();
  let mut known: Vec<&str> = agents.iter().filter_map(|agent| agent.name.as_deref()).collect();
  known.extend(projects.iter().map(String::as_str));
  let matched = names::best(query, &known);
  if let NameMatch::Same(name) = matched {
    return Ok((project_or_agent(agents, name)?, None));
  }
  if super::is_handle(query) {
    return Ok((Vec::new(), None));
  }
  let needle = query.to_lowercase();
  let mut containing: Vec<&str> = projects
    .iter()
    .map(String::as_str)
    .filter(|project| project.to_lowercase().contains(&needle))
    .collect();
  containing.sort_unstable();
  containing.dedup();
  let candidates = match (containing.as_slice(), matched) {
    ([project], _) => {
      let found = agents
        .iter()
        .filter(|agent| overview::project_of(agent) == *project)
        .collect();
      let note = format!("Matched the project \"{project}\" for \"{query}\".");
      return Ok((found, Some(note)));
    }
    ([], NameMatch::Close(name)) => {
      let note = format!("Matched \"{name}\" for \"{query}\".");
      return Ok((project_or_agent(agents, name)?, Some(note)));
    }
    ([], NameMatch::Several(candidates)) => candidates,
    ([], _) => return Ok((Vec::new(), None)),
    (several, _) => several.to_vec(),
  };
  let choices = candidates
    .iter()
    .take(super::MAX_CANDIDATES)
    .copied()
    .collect::<Vec<_>>()
    .join(" or ");
  Err(format!(
    "\"{query}\" could mean {choices}. If the conversation already tells which one the person means, pass that name; \
     otherwise ask them which one. For several, pass each."
  ))
}

/// Every agent of the project `name`, else the agent of that name. A name that is a project and also an agent of
/// another project is an error that asks.
fn project_or_agent<'a>(agents: &'a [Terminal], name: &str) -> Result<Vec<&'a Terminal>, String> {
  let (project, other): (Vec<&Terminal>, Vec<&Terminal>) = super::called(agents, name)
    .into_iter()
    .partition(|agent| overview::project_of(agent) == name);
  match (project.is_empty(), other.is_empty()) {
    (true, _) => Ok(other),
    (false, true) => Ok(project),
    (false, false) => Err(format!(
      "\"{name}\" is a project and also the name of an agent in another project: {}. If the conversation already \
       tells which one the person means, pass its handle; otherwise ask them which one.",
      names(&[project, other].concat())
    )),
  }
}

/// `text` after `note`, if any.
fn prefixed(note: Option<String>, text: String) -> String {
  match note {
    Some(note) => format!("{note} {text}"),
    None => text,
  }
}

/// The lowercase project filter for `project`: as given when a project contains it, else the project clearly closest
/// as heard, with a note on which one was used. When several are about as close, the text that asks which one.
fn project_filter(agents: &[Terminal], project: Option<&str>) -> Result<(Option<String>, Option<String>), String> {
  let Some(project) = project else {
    return Ok((None, None));
  };
  let wanted = project.to_lowercase();
  if agents
    .iter()
    .any(|agent| overview::project_of(agent).to_lowercase().contains(&wanted))
  {
    return Ok((Some(wanted), None));
  }
  let projects: Vec<String> = agents.iter().map(overview::project_of).collect();
  let known: Vec<&str> = projects.iter().map(String::as_str).collect();
  match names::best(project, &known) {
    NameMatch::Same(name) | NameMatch::Close(name) => Ok((
      Some(name.to_lowercase()),
      Some(format!("Matched the project \"{name}\" for \"{project}\".")),
    )),
    NameMatch::Several(candidates) => Err(format!(
      "No project is called \"{project}\"; it could be {}. If the conversation already tells which one the person \
       means, pass that name; otherwise ask them which one.",
      candidates.join(" or ")
    )),
    NameMatch::Nothing => Err(super::unknown_name(project, &known)),
  }
}

fn count(agents: usize) -> String {
  if agents == 1 {
    "1 agent".to_owned()
  } else {
    format!("{agents} agents")
  }
}

fn names(agents: &[&Terminal]) -> String {
  agents
    .iter()
    .map(|agent| format!("{} {}", overview::project_of(agent), overview::handle(&agent.address)))
    .collect::<Vec<_>>()
    .join(", ")
}

fn unmatched_note(unmatched: &[String]) -> String {
  if unmatched.is_empty() {
    String::new()
  } else {
    format!(" Nothing matched {}.", unmatched.join(", "))
  }
}

fn no_match(unmatched: &[String]) -> String {
  format!(
    "No agent or project matches {}. check_agents shows each agent's project.",
    if unmatched.is_empty() {
      "an empty list".to_owned()
    } else {
      unmatched.join(", ")
    }
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_window_defaults_to_twelve_hours_and_stays_within_its_bounds() {
    assert_eq!(window_secs(None), 12 * 3_600);
    assert_eq!(window_secs(Some(f64::NAN)), 12 * 3_600);
    assert_eq!(window_secs(Some(2.0)), 7_200);
    assert_eq!(window_secs(Some(0.0)), 360);
    assert_eq!(window_secs(Some(10_000.0)), 720 * 3_600);
  }

  #[test]
  fn the_window_reads_in_words() {
    assert_eq!(window_words(1_800), "30 min");
    assert_eq!(window_words(3_600), "1 hour");
    assert_eq!(window_words(48 * 3_600), "48 hours");
    assert_eq!(window_words(720 * 3_600), "30 days");
  }
}
