//! `check_agents` output, worded for any model: a headline of counts, then each agent with its project, its session
//! title, its state, and what it last said, ordered by what needs the person.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use crate::hc::Terminal;

/// Most characters `check_agents` returns.
pub const MAX_CHARS: usize = 6_000;
/// Most characters of what one agent last said in a full entry.
pub const LAST_SAID_CHARS: usize = 350;
/// Most characters of an agent's screen text in a short entry: enough for its outcome or what it is on.
pub const OUTCOME_CHARS: usize = 160;
/// Most characters of what the latest agent last said, for `latest`.
pub const LATEST_SAID_CHARS: usize = 700;
/// How many stopped agents (in report order) get full entries; the rest get shorter screen text.
pub const FULL_ENTRIES: usize = 3;
/// Room kept for the closing lines: the handle and title notes and the footer.
const FOOTER_RESERVE: usize = 900;

/// One agent as `check_agents` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
  /// Its address, needed to act on it.
  pub address: String,
  /// The project it works in.
  pub project: String,
  /// The program, such as `omp`, as [`crate::shape::program_name`] names it; `coding` when nothing names it.
  pub program: String,
  /// Its state word.
  pub state: String,
  /// Seconds since its last activity: the last change of its state.
  pub since_secs: u64,
  /// Its session title, tidied: the name the agent gave its session from its first request. It tells agents of one
  /// project apart and never says what the agent did last.
  pub title: String,
  /// Terminals it started.
  pub helpers: usize,
  /// The end of its visible screen, whatever its state: what it last said, or for an agent still working what is on
  /// its screen now. What it did last comes from here, never from its title.
  pub last_said: Option<String>,
  /// A full entry: the longer end of what it last said ([`LAST_SAID_CHARS`] rather than [`OUTCOME_CHARS`]).
  pub full: bool,
}

/// What `check_agents` counts without listing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Footer {
  /// Agents whose last activity is older than the window, and the window in words.
  pub older: Option<(usize, String)>,
  /// Agents in the window left out because nothing changed since the last check, by state.
  pub unchanged: BTreeMap<String, usize>,
  /// Agents left out because the person asked to ignore them.
  pub ignored: usize,
  /// Live terminals whose program reports no agent status.
  pub plain: usize,
  /// Machines whose terminals could not be listed.
  pub unreachable: Vec<String>,
}

/// What every output with handles says about them.
pub const HANDLE_NOTE: &str = "A [handle …] is for tool calls only: to the person, name an agent by its project, by \
its session title only when the project has several agents, and by its program when two are alike.";

/// What every output with session titles says about them.
pub const TITLE_NOTE: &str = "A session title only names the session, from its first request: it is not what the agent \
did, is doing, or finished. What an agent did last is in what it last said.";

/// An agent's address as a handle for tool calls, last on its line.
pub fn handle(address: &str) -> String {
  format!("[handle {address}]")
}

/// Whether an agent in `state` is waiting on the person: blocked, or stopped on an error.
pub fn needs_person(state: &str) -> bool {
  matches!(state, "blocked" | "error")
}

/// Report order of states: waiting on the person, failed, finished, still working, idle.
fn rank(state: &str) -> u8 {
  match state {
    "blocked" => 0,
    "error" => 1,
    "done" => 2,
    "working" => 3,
    "idle" => 4,
    _ => 5,
  }
}

/// Whether an agent in `state` has stopped and has something it last said worth reading: its outcome.
pub fn stopped(state: &str) -> bool {
  matches!(state, "done" | "blocked" | "error")
}

/// A terminal's last activity in milliseconds since the Unix epoch.
///
/// It is when its status last changed, else when it started. herdr-core exposes no other time for input or turns (`turn` is a counter without a time).
pub fn activity_ms(terminal: &Terminal) -> u64 {
  terminal.status_ms.unwrap_or(0).max(terminal.created_ms)
}

/// A duration in words a listener takes in at once: "under a minute", "12 min", "5 hours", "3 days".
pub fn plain_duration(secs: u64) -> String {
  let minutes = secs / 60;
  let hours = minutes / 60;
  match (minutes, hours) {
    (0, _) => "under a minute".to_owned(),
    (1..=119, _) => format!("{minutes} min"),
    (_, 2..=47) => format!("{hours} hours"),
    _ => format!("{} days", hours / 24),
  }
}

/// The project a terminal works in, prefixed with the machine for a terminal on another machine.
///
/// It is the first part of the `where` label (`lakeside` in `lakeside / main`; the rest names a tab), else the
/// name of the terminal's folder.
pub fn project_of(terminal: &Terminal) -> String {
  let place = terminal
    .labels
    .get("where")
    .and_then(|place| place.split(" / ").next())
    .map(str::trim)
    .filter(|place| !place.is_empty());
  let project = place.map_or_else(
    || {
      let folder = terminal
        .foreground
        .as_ref()
        .map_or(terminal.cwd.as_str(), |foreground| foreground.cwd.as_str());
      folder
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
    },
    str::to_owned,
  );
  let project = if project.is_empty() {
    "an unnamed folder".to_owned()
  } else {
    project
  };
  match terminal.address.split_once('/') {
    Some((machine, _)) => format!("{machine}: {project}"),
    None => project,
  }
}

/// The address of a terminal's parent, on the same machine as the terminal.
pub fn parent_address(terminal: &Terminal) -> Option<String> {
  let parent = terminal.parent.as_deref().filter(|parent| !parent.is_empty())?;
  match terminal.address.split_once('/') {
    Some((machine, _)) if !parent.contains('/') => Some(format!("{machine}/{parent}")),
    _ => Some(parent.to_owned()),
  }
}

/// How many of `terminals` each listed terminal started.
pub fn helper_counts(terminals: &[Terminal]) -> HashMap<String, usize> {
  let listed: HashSet<&str> = terminals.iter().map(|terminal| terminal.address.as_str()).collect();
  let mut counts = HashMap::new();
  for parent in terminals.iter().filter_map(parent_address) {
    if listed.contains(parent.as_str()) {
      *counts.entry(parent).or_insert(0) += 1;
    }
  }
  counts
}

/// An agent's title without a leading program or status marker such as `π > ` or the spinner in `π ⠸ `.
pub fn tidy_title(title: &str) -> String {
  let title = title.trim();
  if let Some((marker, rest)) = title.split_once(" > ")
    && marker.chars().count() <= 2
  {
    return rest.trim().to_owned();
  }
  let mut rest = title;
  while let Some((word, after)) = rest.split_once(' ')
    && word.chars().count() <= 2
    && !word.chars().any(|c| c.is_ascii_alphanumeric())
  {
    rest = after.trim_start();
  }
  rest.to_owned()
}

/// Puts agents in report order: blocked, failed, finished, still working, idle, each from the most recently active.
///
/// Full entries go to the first `full_top` agents that stopped; the other stopped agents get a shorter outcome.
pub fn arrange(entries: &mut [Entry], full_top: usize) {
  entries.sort_by_key(|entry| (rank(&entry.state), entry.since_secs));
  let mut shown = 0;
  for entry in entries.iter_mut() {
    entry.full = stopped(&entry.state) && shown < full_top;
    if stopped(&entry.state) {
      shown += 1;
    }
  }
}

fn state_phrase(state: &str, since: &str) -> String {
  match state {
    "blocked" => format!("is blocked and needs the person ({since})"),
    "error" => format!("failed: its latest turn stopped on an error {since} ago"),
    "done" => format!("finished its latest turn {since} ago"),
    "working" => format!("is still working ({since} so far)"),
    "idle" => format!("is idle, waiting for a message ({since})"),
    other => format!("is {other} ({since})"),
  }
}

/// How an entry labels an agent's screen text: what it last said once it stopped or is idle, what is on its screen
/// for one still working.
pub fn said_label(state: &str) -> &'static str {
  if stopped(state) || state == "idle" {
    "Last said"
  } else {
    "On its screen now"
  }
}

/// `a` or `an` before `word`, by its first letter: `an omp agent`, `a claude agent`.
fn article(word: &str) -> &'static str {
  if word.starts_with(|c: char| "aeiouAEIOU".contains(c)) {
    "an"
  } else {
    "a"
  }
}

/// One entry: the project, the program with its session title, its state and for how long, its helpers, and its
/// screen text labelled by state; it ends with the address.
pub fn entry_line(entry: &Entry) -> String {
  let since = plain_duration(entry.since_secs);
  let who = if entry.title.is_empty() {
    format!(
      "{} {} agent with no session title",
      article(&entry.program),
      entry.program
    )
  } else {
    format!("the {} agent of the session titled \"{}\"", entry.program, entry.title)
  };
  let mut line = format!(
    "- project {}: {who} {}.",
    entry.project,
    state_phrase(&entry.state, &since)
  );
  match entry.helpers {
    0 => {}
    1 => line.push_str(" 1 helper."),
    count => {
      let _ = write!(line, " {count} helpers.");
    }
  }
  if let Some(said) = entry.last_said.as_deref().filter(|said| !said.is_empty()) {
    let _ = write!(line, " {}: \"{said}\"", said_label(&entry.state));
  }
  let _ = write!(line, " {}", handle(&entry.address));
  line
}

/// A state as the headline counts it: "needs the person", "failed", "finished", "still working", "idle".
fn state_count(state: &str, count: usize) -> String {
  match state {
    "blocked" if count == 1 => "1 needs the person".to_owned(),
    "blocked" => format!("{count} need the person"),
    "error" => format!("{count} failed"),
    "done" => format!("{count} finished"),
    "working" => format!("{count} still working"),
    other => format!("{count} {other}"),
  }
}

/// `count` of `word`, with an `s` when there are several.
pub fn counted(count: usize, word: &str) -> String {
  if count == 1 {
    format!("1 {word}")
  } else {
    format!("{count} {word}s")
  }
}

/// Counts by state in report order: "1 needs the person, 8 finished, 2 idle".
fn by_state<'a>(states: impl Iterator<Item = (&'a str, usize)>) -> String {
  let mut states: Vec<(&str, usize)> = states.collect();
  states.sort_by_key(|(state, _)| (rank(state), *state));
  states
    .iter()
    .map(|(state, count)| state_count(state, *count))
    .collect::<Vec<_>>()
    .join(", ")
}

/// The opening sentence: how many agents, `what` they are ("active in the last 12 hours"), and their states.
pub fn heading(entries: &[Entry], what: &str) -> String {
  let mut states: BTreeMap<&str, usize> = BTreeMap::new();
  for entry in entries {
    *states.entry(entry.state.as_str()).or_insert(0) += 1;
  }
  format!(
    "{} {what}: {}.",
    counted(entries.len(), "agent"),
    by_state(states.into_iter())
  )
}

/// The report: `heading`, the arranged `entries` up to the character cap, and the closing lines. Also the addresses
/// of the agents it lists. `stay_new` says agents cut by the cap stay new for the next check.
pub fn render(entries: &[Entry], heading: &str, footer: &Footer, stay_new: bool) -> (String, Vec<String>) {
  let mut text = heading.to_owned();
  let budget = MAX_CHARS.saturating_sub(FOOTER_RESERVE);
  let mut listed = Vec::with_capacity(entries.len());
  for (shown, entry) in entries.iter().enumerate() {
    let line = entry_line(entry);
    if text.len() + line.len() + 1 > budget {
      let left = entries.len() - shown;
      let later = if stay_new {
        "; they stay new for the next check"
      } else {
        ""
      };
      let agents = if left == 1 { "agent" } else { "agents" };
      let _ = write!(text, "\nAnd {left} more {agents} not shown{later}.");
      break;
    }
    text.push('\n');
    text.push_str(&line);
    listed.push(entry.address.clone());
  }
  if entries
    .iter()
    .take(listed.len())
    .any(|entry| stopped(&entry.state) && !entry.full)
  {
    text
      .push_str("\nFor more of what the agents in one project did, call check_agents with project and scope \"all\".");
  }
  if !listed.is_empty() {
    text.push('\n');
    text.push_str(HANDLE_NOTE);
    text.push(' ');
    text.push_str(TITLE_NOTE);
  }
  text.push_str(&footer_text(footer));
  (text, listed)
}

fn footer_text(footer: &Footer) -> String {
  let mut lines = Vec::new();
  if let Some((older, window)) = footer.older.as_ref().filter(|(older, _)| *older > 0) {
    lines.push(format!(
      "{}, last active more than {window} ago, not listed.",
      counted(*older, "older agent")
    ));
  }
  let unchanged: usize = footer.unchanged.values().sum();
  if unchanged > 0 {
    let states = by_state(footer.unchanged.iter().map(|(state, count)| (state.as_str(), *count)));
    lines.push(format!("{unchanged} unchanged since the last check: {states}."));
  }
  if footer.ignored > 0 {
    lines.push(format!("{} ignored.", footer.ignored));
  }
  if footer.plain > 0 {
    lines.push(format!(
      "{} without agent status.",
      counted(footer.plain, "other terminal")
    ));
  }
  for machine in &footer.unreachable {
    lines.push(format!(
      "The machine {machine} is unreachable; its agents are not included."
    ));
  }
  if lines.is_empty() {
    String::new()
  } else {
    format!("\n\n{}", lines.join("\n"))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::hc::{Foreground, StatusReport};

  fn entry(address: &str, project: &str, state: &str, since_secs: u64) -> Entry {
    Entry {
      address: address.into(),
      project: project.into(),
      program: "omp".into(),
      state: state.into(),
      since_secs,
      title: String::new(),
      helpers: 0,
      last_said: None,
      full: false,
    }
  }

  fn terminal(address: &str) -> Terminal {
    Terminal {
      address: address.into(),
      cols: 80,
      rows: 24,
      name: None,
      argv: vec![],
      cwd: "/home/x/Projects/working".into(),
      state: "live".into(),
      status: Some(StatusReport {
        state: "done".into(),
        app: Some("omp".into()),
      }),
      status_ms: None,
      title: String::new(),
      created_ms: 0,
      turn: 0,
      labels: BTreeMap::new(),
      parent: None,
      finished_ms: None,
      exit_code: None,
      foreground: None,
      template: None,
    }
  }

  #[test]
  fn durations_read_in_plain_words() {
    assert_eq!(plain_duration(5), "under a minute");
    assert_eq!(plain_duration(12 * 60 + 30), "12 min");
    assert_eq!(plain_duration(119 * 60), "119 min");
    assert_eq!(plain_duration(5 * 3600 + 59), "5 hours");
    assert_eq!(plain_duration(3 * 86_400), "3 days");
  }

  #[test]
  fn activity_is_the_last_status_change_else_the_start() {
    let mut agent = terminal("t1");
    agent.created_ms = 1_000;
    assert_eq!(activity_ms(&agent), 1_000);
    agent.status_ms = Some(5_000);
    assert_eq!(activity_ms(&agent), 5_000);
  }

  #[test]
  fn projects_come_from_the_where_label_or_the_folder_with_the_machine_first() {
    let mut local = terminal("t1");
    assert_eq!(project_of(&local), "working");
    local.foreground = Some(Foreground {
      name: "omp".into(),
      cwd: "/x/lakeside/".into(),
      argv: vec![],
    });
    assert_eq!(project_of(&local), "lakeside");
    local.labels.insert("where".into(), "Projects / tiny-kiln".into());
    assert_eq!(project_of(&local), "Projects");
    assert_eq!(project_of(&terminal("homeserver/t10")), "homeserver: working");
  }

  #[test]
  fn helpers_count_toward_their_parent_on_the_same_machine() {
    let parent = terminal("homeserver/t5");
    let mut helper = terminal("homeserver/t6");
    helper.parent = Some("t5".into());
    let mut orphan = terminal("t9");
    orphan.parent = Some("t404".into());
    let counts = helper_counts(&[parent, helper, orphan]);
    assert_eq!(counts.get("homeserver/t5"), Some(&1));
    assert_eq!(counts.len(), 1);
  }

  #[test]
  fn titles_lose_their_program_and_spinner_markers() {
    assert_eq!(tidy_title("π > Fix the tests"), "Fix the tests");
    assert_eq!(tidy_title("π ⠸ Assess the voice agent"), "Assess the voice agent");
    assert_eq!(tidy_title("a > b > c"), "b > c");
    assert_eq!(tidy_title("Build > Release notes"), "Build > Release notes");
    assert_eq!(tidy_title("A new parser"), "A new parser");
  }

  #[test]
  fn blocked_then_failed_then_finished_then_working_and_the_first_stopped_get_full_entries() {
    let mut entries = vec![
      entry("t1", "a", "done", 500),
      entry("t2", "b", "working", 10),
      entry("t3", "c", "blocked", 9_000),
      entry("t4", "a", "idle", 50),
      entry("t5", "d", "done", 100),
      entry("t6", "e", "error", 20),
    ];
    arrange(&mut entries, FULL_ENTRIES);
    let order: Vec<(&str, bool)> = entries
      .iter()
      .map(|entry| (entry.address.as_str(), entry.full))
      .collect();
    assert_eq!(
      order,
      [
        ("t3", true),
        ("t6", true),
        ("t5", true),
        ("t1", false),
        ("t2", false),
        ("t4", false)
      ]
    );
  }

  #[test]
  fn an_untitled_entry_takes_a_or_an_by_the_programs_first_letter() {
    let mut claude = entry("t2", "api", "working", 90);
    claude.program = "claude-code".into();
    assert!(
      entry_line(&claude).starts_with("- project api: a claude-code agent with no session title"),
      "{}",
      entry_line(&claude)
    );
    claude.program = "aider".into();
    assert!(entry_line(&claude).starts_with("- project api: an aider agent"));
  }

  #[test]
  fn entries_give_the_project_the_session_title_the_state_and_the_screen_text() {
    let mut done = entry("t1", "working", "done", 720);
    done.title = "Fix the parser".into();
    done.helpers = 2;
    done.last_said = Some("Tests pass.".into());
    assert_eq!(
      entry_line(&done),
      "- project working: the omp agent of the session titled \"Fix the parser\" finished its latest turn 12 min ago. \
       2 helpers. Last said: \"Tests pass.\" [handle t1]"
    );
    assert_eq!(
      entry_line(&entry("t2", "api", "working", 90)),
      "- project api: an omp agent with no session title is still working (1 min so far). [handle t2]"
    );
    let mut working = entry("t3", "api", "working", 90);
    working.last_said = Some("Running the tests.".into());
    assert!(
      entry_line(&working).ends_with("so far). On its screen now: \"Running the tests.\" [handle t3]"),
      "{}",
      entry_line(&working)
    );
    let mut idle = entry("t4", "api", "idle", 90);
    idle.last_said = Some("Done; anything else?".into());
    assert!(
      entry_line(&idle).contains("is idle, waiting for a message (1 min). Last said: \"Done; anything else?\""),
      "{}",
      entry_line(&idle)
    );
  }

  #[test]
  fn the_report_has_its_heading_entries_hint_and_closing_counts() {
    let mut entries = vec![
      entry("t3", "lakeside", "blocked", 120),
      entry("t1", "working", "done", 3 * 3600),
    ];
    arrange(&mut entries, 0);
    let footer = Footer {
      older: Some((14, "12 hours".into())),
      unchanged: BTreeMap::from([("done".into(), 2), ("working".into(), 1)]),
      ignored: 3,
      plain: 1,
      unreachable: vec!["hostinger".into()],
    };
    let (text, listed) = render(
      &entries,
      &heading(&entries, "active in the last 12 hours"),
      &footer,
      true,
    );
    assert_eq!(
      text,
      "2 agents active in the last 12 hours: 1 needs the person, 1 finished.\n\
       - project lakeside: an omp agent with no session title is blocked and needs the person (2 min). [handle t3]\n\
       - project working: an omp agent with no session title finished its latest turn 3 hours ago. [handle t1]\n\
       For more of what the agents in one project did, call check_agents with project and scope \"all\".\n\
       A [handle …] is for tool calls only: to the person, name an agent by its project, by its session title only \
       when the project has several agents, and by its program when two are alike. A session title only names the \
       session, from its first request: it is not what the agent did, is doing, or finished. What an agent did last \
       is in what it last said.\n\n\
       14 older agents, last active more than 12 hours ago, not listed.\n\
       3 unchanged since the last check: 2 finished, 1 still working.\n\
       3 ignored.\n\
       1 other terminal without agent status.\n\
       The machine hostinger is unreachable; its agents are not included."
    );
    assert_eq!(listed, ["t3", "t1"]);
  }

  #[test]
  fn long_reports_stop_near_the_cap_and_unlisted_agents_stay_new() {
    let mut entries: Vec<Entry> = (0..100)
      .map(|n| {
        let mut entry = entry(&format!("t{n}"), &format!("project {n}"), "done", 60 + n);
        entry.last_said = Some("x".repeat(LAST_SAID_CHARS));
        entry
      })
      .collect();
    arrange(&mut entries, 100);
    let (text, listed) = render(&entries, "100 agents.", &Footer::default(), true);
    assert!(text.len() <= MAX_CHARS, "{}", text.len());
    let left = 100 - listed.len();
    assert!(
      text.ends_with(&format!(
        "And {left} more agents not shown; they stay new for the next check.\n{HANDLE_NOTE} {TITLE_NOTE}"
      )),
      "{text}"
    );
    assert!(
      listed
        .iter()
        .all(|address| text.contains(&format!("[handle {address}]")))
    );
  }
}
