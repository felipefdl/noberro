//! Tool output: short plain text sized for a model, voice models included.

mod composer;

use std::fmt::Write as _;
use std::path::Path;

use crate::harness::Harness;
use crate::hc::{TemplateInfo, Terminal};

pub(crate) use composer::composer_start;

/// Most characters any tool returns.
pub const MAX_CHARS: usize = 8_000;
/// Most agents `list_agents` names.
const MAX_AGENTS: usize = 50;

/// The status word: what the program last reported, `none` for programs that report nothing, `finished` once it
/// exited.
pub fn status_word(terminal: &Terminal) -> &str {
  if terminal.state == "finished" {
    return "finished";
  }
  terminal.status.as_ref().map_or("none", |status| status.state.as_str())
}

/// Shells, by command name: a terminal started with one is named by its foreground program instead.
const SHELLS: [&str; 14] = [
  "sh",
  "bash",
  "zsh",
  "fish",
  "dash",
  "ksh",
  "mksh",
  "tcsh",
  "csh",
  "nu",
  "xonsh",
  "elvish",
  "pwsh",
  "powershell",
];

/// The program, or `?` when nothing names it. See [`program_name`].
pub fn program(terminal: &Terminal) -> &str {
  program_name(terminal).unwrap_or("?")
}

/// The program in words, or none when nothing names it.
///
/// It is the one hc says reports the status; else the command it was started with, by file name, when that is not a
/// shell: `argv[0]`, or for a program the Herdr window started in a login shell (`zsh -lic '"$@"…' zsh <command>…`)
/// that command; else the command in the foreground, then its process name (for some agents only a version number);
/// else the shell it was started with or its template.
pub fn program_name(terminal: &Terminal) -> Option<&str> {
  if let Some(app) = terminal
    .status
    .as_ref()
    .and_then(|status| status.app.as_deref())
    .filter(|app| !app.trim().is_empty())
  {
    return Some(app);
  }
  let started = terminal.argv.first().map(|first| file_name(first));
  if let Some(command) = started.filter(|command| !is_shell(command)) {
    return Some(command);
  }
  if let [_, flags, _, _, command, ..] = terminal.argv.as_slice()
    && flags.starts_with('-')
    && flags.contains('c')
    && !is_shell(file_name(command))
  {
    return Some(file_name(command));
  }
  let foreground = terminal.foreground.as_ref();
  foreground
    .and_then(|foreground| foreground.argv.first())
    .map(|first| file_name(first))
    .filter(|command| !is_shell(command))
    .or_else(|| foreground.map(|foreground| foreground.name.as_str()))
    .or(started)
    .or(terminal.template.as_deref())
}

/// The file name of a command: `omp` for `/home/x/.bun/bin/omp`.
fn file_name(command: &str) -> &str {
  Path::new(command)
    .file_name()
    .and_then(|name| name.to_str())
    .unwrap_or(command)
}

/// Whether `command` is a shell, a login shell's `-zsh` included.
fn is_shell(command: &str) -> bool {
  SHELLS.contains(&command.trim_start_matches('-'))
}

/// One agent on one line.
pub fn agent_line(terminal: &Terminal, now_ms: u64) -> String {
  let mut line = crate::overview::project_of(terminal);
  if let Some(name) = &terminal.name {
    let _ = write!(line, " \"{name}\"");
  }
  let status = status_word(terminal);
  let since_ms = if status == "finished" {
    terminal.finished_ms
  } else {
    terminal.status_ms
  };
  let seconds = now_ms.saturating_sub(since_ms.unwrap_or(terminal.created_ms)) / 1_000;
  let _ = write!(line, ": {status} for {seconds}s");
  if let Some(code) = terminal.exit_code.filter(|_| status == "finished") {
    let _ = write!(line, " (exit {code})");
  }
  let folder = terminal
    .foreground
    .as_ref()
    .map_or(&terminal.cwd, |foreground| &foreground.cwd);
  let _ = write!(line, "; {} in {folder}", program(terminal));
  if !terminal.title.is_empty() {
    let _ = write!(line, "; session title \"{}\"", terminal.title);
  }
  if terminal.status.is_none() && terminal.state == "live" {
    line.push_str("; NOT AN AGENT: a shell or another program, never the answer to an agent or project name");
  }
  let _ = write!(line, " {}", crate::overview::handle(&terminal.address));
  line
}

/// The agents, one per line.
pub fn agent_list(terminals: &[Terminal], now_ms: u64) -> String {
  if terminals.is_empty() {
    return "No agents are running.".to_owned();
  }
  let mut text = String::new();
  for (shown, terminal) in terminals.iter().enumerate() {
    let line = agent_line(terminal, now_ms);
    if shown == MAX_AGENTS || text.len() + line.len() + 1 > MAX_CHARS {
      let _ = writeln!(text, "({} more not shown)", terminals.len() - shown);
      break;
    }
    text.push_str(&line);
    text.push('\n');
  }
  text.push_str(crate::overview::HANDLE_NOTE);
  text
}

/// The templates, one per line.
pub fn template_list(templates: &[TemplateInfo]) -> String {
  if templates.is_empty() {
    return "No templates.".to_owned();
  }
  let lines: Vec<String> = templates
    .iter()
    .map(|template| match &template.error {
      Some(error) => format!("{} (unusable: {error})", template.name),
      None if template.description.is_empty() => template.name.clone(),
      None => format!("{}: {}", template.name, template.description),
    })
    .collect();
  cap_tail(&lines.join("\n"), MAX_CHARS).0
}

/// Box-drawing and block characters (U+2500 to U+259F): borders, rules, and bars that full-screen programs draw.
fn is_decoration(c: char) -> bool {
  ('\u{2500}'..='\u{259F}').contains(&c)
}

/// One screen line without trailing whitespace and without borders at either edge; empty when nothing but
/// whitespace and decoration is left.
fn clean_line(line: &str) -> &str {
  let line = line.trim_end();
  let unindented = line.trim_start();
  let line = if unindented.starts_with(is_decoration) {
    unindented.trim_start_matches(is_decoration)
  } else {
    line
  };
  let line = line.trim_end_matches(|c: char| c.is_whitespace() || is_decoration(c));
  if line.chars().all(|c| c.is_whitespace() || is_decoration(c)) {
    ""
  } else {
    line
  }
}

/// Screen text as a reader wants it: lines cleaned of padding and borders, runs of blank lines collapsed to one,
/// and no blank lines at either end.
pub fn clean_screen(text: &str) -> Vec<&str> {
  let mut lines: Vec<&str> = Vec::new();
  for line in text.lines().map(clean_line) {
    let blank_run = line.is_empty() && lines.last().is_none_or(|last| last.is_empty());
    if !blank_run {
      lines.push(line);
    }
  }
  while lines.last().is_some_and(|line| line.is_empty()) {
    lines.pop();
  }
  lines
}

/// The end of a screen as `read_agent` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tail {
  /// The lines kept.
  pub text: String,
  /// Earlier lines were cut by the character cap.
  pub cut: bool,
  /// The agent's input box was left out.
  pub input_box: bool,
}

/// What a screen read says when the agent's input box was left out.
pub const INPUT_BOX_NOTE: &str = "[The agent's input box is left out.]";

/// Unknown, blocked and finished terminals get only generic screen cleanup.
fn without_input_box(screen: &str, harness: Option<Harness>) -> (&str, bool) {
  harness
    .and_then(|app| composer_start(screen, app))
    .and_then(|start| screen.get(..start))
    .map_or((screen, false), |body| (body, true))
}

/// The last `lines` lines of the cleaned screen, dedented and cut to `max_chars` from the end.
///
/// Leave out a recognized input box and its footer before counting lines.
pub fn screen_tail(text: &str, harness: Option<Harness>, lines: usize, max_chars: usize) -> Tail {
  let (kept, input_box) = without_input_box(text, harness);
  let cleaned = clean_screen(kept);
  let mut tail = cleaned.get(cleaned.len().saturating_sub(lines)..).unwrap_or_default();
  while let Some((first, rest)) = tail.split_first()
    && first.is_empty()
  {
    tail = rest;
  }
  let indent = tail
    .iter()
    .filter(|line| !line.is_empty())
    .map(|line| line.chars().take_while(|c| c.is_whitespace()).count())
    .min()
    .unwrap_or(0);
  let dedented: Vec<String> = tail
    .iter()
    .map(|line| squeeze(&line.chars().skip(indent).collect::<String>()))
    .collect();
  let (text, cut) = cap_tail(&dedented.join("\n"), max_chars);
  Tail { text, cut, input_box }
}

/// The end of what an agent last wrote, on one line of at most `max_chars`, from its visible screen.
///
/// Omit the same input area as [`screen_tail`]. An icon alone never identifies a status bar.
pub fn last_said(screen: &str, harness: Option<Harness>, max_chars: usize) -> String {
  let (body, _) = without_input_box(screen, harness);
  let mut joined = String::new();
  for word in body.lines().map(clean_line).flat_map(str::split_whitespace) {
    if !joined.is_empty() {
      joined.push(' ');
    }
    joined.push_str(word);
  }
  let count = joined.chars().count();
  if count <= max_chars {
    return joined;
  }
  let tail: String = joined.chars().skip(count - max_chars).collect();
  let tail = tail.split_once(' ').map_or(tail.as_str(), |(_, rest)| rest);
  format!("...{tail}")
}

/// A full-screen program centers text and draws side panels with long runs of spaces. Leading
/// indentation is kept up to 8 columns, and any later run of 4 or more spaces becomes 2.
fn squeeze(line: &str) -> String {
  let body = line.trim_start();
  let lead = (line.chars().count() - body.chars().count()).min(8);
  let mut out = " ".repeat(lead);
  let mut run = 0_usize;
  for c in body.chars() {
    if c == ' ' {
      run += 1;
      continue;
    }
    out.extend(std::iter::repeat_n(' ', if run >= 4 { 2 } else { run }));
    run = 0;
    out.push(c);
  }
  out
}

/// What a tool name is for each `hc` CLI command hc may mention in its messages.
fn tool_for(command: &str) -> Option<&'static str> {
  Some(match command {
    "read" => "read_agent",
    "send" => "send_message",
    "wait" => "wait_agent",
    "ls" | "get" => "list_agents",
    "kill" => "stop_agent",
    "interrupt" => "interrupt_agent",
    "run" => "start_agent",
    "templates" => "list_templates",
    _ => return None,
  })
}

/// `text` with mentions of the `hc` CLI (`hc read t1`) turned into this server's tool names (`read_agent t1`).
pub fn speak_tools(text: &str) -> String {
  let mut out = String::with_capacity(text.len());
  let mut rest = text;
  while let Some(at) = rest.find("hc ") {
    let (before, from_hc) = rest.split_at(at);
    out.push_str(before);
    let after = from_hc.strip_prefix("hc ").unwrap_or(from_hc);
    let standalone = out
      .chars()
      .last()
      .is_none_or(|c| !(c.is_alphanumeric() || "-_./".contains(c)));
    let command: String = after.chars().take_while(char::is_ascii_lowercase).collect();
    if standalone && !command.is_empty() {
      out.push_str(tool_for(&command).unwrap_or(&command));
      rest = after.strip_prefix(command.as_str()).unwrap_or(after);
    } else {
      out.push_str("hc ");
      rest = after;
    }
  }
  out.push_str(rest);
  out
}

/// The end of `text` within `max_chars` characters, starting at a line when one fits.
fn cap_tail(text: &str, max_chars: usize) -> (String, bool) {
  let count = text.chars().count();
  if count <= max_chars {
    return (text.to_owned(), false);
  }
  let tail: String = text.chars().skip(count - max_chars).collect();
  let tail = match tail.split_once('\n') {
    Some((_, rest)) if !rest.is_empty() => rest.to_owned(),
    _ => tail,
  };
  (tail, true)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::hc::{Foreground, StatusReport};

  fn terminal() -> Terminal {
    Terminal {
      address: "t7".into(),
      name: Some("review".into()),
      argv: vec!["/usr/local/bin/claude".into(), "--model".into(), "x".into()],
      cwd: "/repo".into(),
      cols: 80,
      rows: 24,
      state: "live".into(),
      status: Some(StatusReport {
        state: "working".into(),
        app: Some("claude".into()),
      }),
      status_ms: Some(10_000),
      title: "Fix tests".into(),
      created_ms: 1_000,
      turn: 0,
      labels: std::collections::BTreeMap::new(),
      parent: None,
      finished_ms: None,
      exit_code: None,
      foreground: None,
      template: None,
    }
  }

  #[test]
  fn an_agent_line_names_project_status_age_program_folder_title_and_handle() {
    assert_eq!(
      agent_line(&terminal(), 52_500),
      "repo \"review\": working for 42s; claude in /repo; session title \"Fix tests\" [handle t7]"
    );
  }

  #[test]
  fn in_a_shell_the_foreground_program_and_folder_win_and_silent_programs_say_none() {
    let mut shell = terminal();
    shell.name = None;
    shell.argv = vec!["-zsh".into()];
    shell.status = None;
    shell.status_ms = None;
    shell.title = String::new();
    shell.foreground = Some(Foreground {
      name: "omp".into(),
      cwd: "/elsewhere".into(),
      argv: vec![],
    });
    assert_eq!(
      agent_line(&shell, 3_000),
      "elsewhere: none for 2s; omp in /elsewhere; NOT AN AGENT: a shell or another program, never the answer to an \
       agent or project name [handle t7]"
    );
  }

  #[test]
  fn a_program_is_named_by_its_status_app_then_its_command_then_its_foreground() {
    let mut agent = terminal();
    agent.argv = vec!["claude".into(), "task".into()];
    agent.status = Some(StatusReport {
      state: "working".into(),
      app: None,
    });
    agent.foreground = Some(Foreground {
      name: "2.1.337".into(),
      cwd: "/repo".into(),
      argv: vec![],
    });
    assert_eq!(
      program(&agent),
      "claude",
      "a version number in the foreground never names it"
    );
    agent.status = Some(StatusReport {
      state: "working".into(),
      app: Some("omp".into()),
    });
    assert_eq!(program(&agent), "omp");
    agent.status = None;
    agent.argv = vec!["/bin/bash".into()];
    assert_eq!(program(&agent), "2.1.337");
    agent.foreground = None;
    assert_eq!(program(&agent), "bash");
    agent.argv = vec!["/Users/x/.bun/bin/omp".into(), "task".into()];
    assert_eq!(
      program(&agent),
      "omp",
      "a command launched by its absolute path reads by its name"
    );
    agent.argv = [
      "/bin/zsh",
      "-lic",
      "\"$@\"; exec \"$0\" -li",
      "/bin/zsh",
      "claude",
      "task",
    ]
    .map(String::from)
    .to_vec();
    agent.foreground = Some(Foreground {
      name: "2.1.337".into(),
      cwd: "/repo".into(),
      argv: vec![],
    });
    assert_eq!(
      program(&agent),
      "claude",
      "the Herdr window starts programs in a login shell"
    );
  }

  #[test]
  fn finished_agents_count_from_their_end_and_show_the_exit_code() {
    let mut done = terminal();
    done.state = "finished".into();
    done.finished_ms = Some(20_000);
    done.exit_code = Some(0);
    assert!(agent_line(&done, 25_000).starts_with("repo \"review\": finished for 5s (exit 0); claude"));
  }

  #[test]
  fn long_lists_stop_at_the_cap_and_say_how_many_are_left() {
    let many = vec![terminal(); 80];
    let text = agent_list(&many, 20_000);
    assert_eq!(text.lines().count(), MAX_AGENTS + 2);
    assert!(text.ends_with(&format!("(30 more not shown)\n{}", crate::overview::HANDLE_NOTE)));
    assert_eq!(agent_list(&[], 0), "No agents are running.");
  }

  #[test]
  fn screen_tail_drops_trailing_blanks_and_keeps_the_last_lines() {
    let screen = "one\ntwo  \nthree\n\n   \n\n";
    assert_eq!(
      screen_tail(screen, None, 2, MAX_CHARS),
      Tail {
        text: "two\nthree".to_owned(),
        cut: false,
        input_box: false
      }
    );
    assert_eq!(screen_tail(screen, None, 40, MAX_CHARS).text, "one\ntwo\nthree");
    assert_eq!(screen_tail("\n\n", None, 40, MAX_CHARS).text, "");
  }

  #[test]
  fn screen_tail_cuts_to_the_character_cap_at_a_line_start() {
    let screen = format!("{}\nend line", "é".repeat(20));
    let tail = screen_tail(&screen, None, 40, 12);
    assert_eq!((tail.text.as_str(), tail.cut), ("end line", true));
    let tail = screen_tail(&"ü".repeat(30), None, 40, 10);
    assert!(tail.cut);
    assert_eq!(tail.text, "ü".repeat(10));
  }

  #[test]
  fn a_padded_tui_screen_cleans_down_to_its_text() {
    let pad = |line: &str| format!("{line:<200}");
    let screen = [
      pad("╭──────────────────────────────╮"),
      pad("│  opencode                    │"),
      pad("├──────────────────────────────┤"),
      pad("│    Updated hello.py and ran it.│"),
      pad("│    Output: [2, 3, 5, 7]        │"),
      pad("│                              │"),
      pad(""),
      pad("   "),
      pad("│      def primes():           │"),
      pad("▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀"),
      pad("│ > _                          │"),
      pad("╰──────────────────────────────╯"),
      pad(""),
      pad(""),
    ]
    .join("\n");
    assert_eq!(
      clean_screen(&screen),
      [
        "  opencode",
        "",
        "    Updated hello.py and ran it.",
        "    Output: [2, 3, 5, 7]",
        "",
        "      def primes():",
        "",
        " > _"
      ]
    );
    assert_eq!(
      screen_tail(&screen, None, 5, MAX_CHARS).text,
      "   Output: [2, 3, 5, 7]\n\n     def primes():\n\n> _"
    );
    assert_eq!(
      screen_tail(&screen, None, 3, MAX_CHARS).text,
      "     def primes():\n\n> _"
    );
    assert_eq!(screen_tail(&screen, None, 2, MAX_CHARS).text, "> _");
  }

  #[test]
  fn last_said_skips_the_input_box_and_status_bars_and_keeps_the_end() {
    let screen = "│ Fixed the parser.            │\n│ All 40 tests pass.           │\n\
                  12:00  \u{f017} 1.0s  \u{f115} main\n╭── model ───╮\n╰─ next task the person is typing\n\n";
    assert_eq!(
      last_said(screen, Some(Harness::Omp), 350),
      "Fixed the parser. All 40 tests pass."
    );
    assert_eq!(last_said(screen, Some(Harness::Omp), 20), "...All 40 tests pass.");
    let framed = "╭── opencode ──╮\n│ Done. │\n╰──────────────╯";
    assert_eq!(
      last_said(framed, Some(Harness::Omp), 350),
      "opencode Done.",
      "a box that fills the screen keeps its text"
    );
  }

  /// A screen captured with `hc read` from a live terminal, real text replaced by made-up text of the same shape.
  fn captured(name: &str) -> &'static str {
    match name {
      "omp_idle_suggestion" => include_str!("../tests/fixtures/screens/omp_idle_suggestion.txt"),
      "omp_working_tool_box" => include_str!("../tests/fixtures/screens/omp_working_tool_box.txt"),
      "omp_box_mid_output" => include_str!("../tests/fixtures/screens/omp_box_mid_output.txt"),
      _ => include_str!("../tests/fixtures/screens/shell_box_table.txt"),
    }
  }

  #[test]
  fn an_idle_agents_suggested_message_is_left_out_of_its_screen() {
    let screen = captured("omp_idle_suggestion");
    let tail = screen_tail(screen, Some(Harness::Omp), 40, MAX_CHARS);
    assert!(tail.input_box && !tail.cut);
    assert!(!tail.text.contains("fix the slow save path"), "{}", tail.text);
    assert!(
      !tail.text.contains("Fable"),
      "the status row goes with it: {}",
      tail.text
    );
    assert!(tail.text.ends_with("that blocks on the main thread."), "{}", tail.text);
    let said = last_said(screen, Some(Harness::Omp), 350);
    assert!(said.ends_with("that blocks on the main thread."), "{said}");
    assert!(!said.contains("fix the slow save path"), "{said}");
  }

  #[test]
  fn a_tool_call_box_above_the_input_box_stays() {
    let tail = screen_tail(captured("omp_working_tool_box"), Some(Harness::Omp), 40, MAX_CHARS);
    assert!(tail.input_box);
    assert!(
      tail.text.contains("Reading the palette module") && tail.text.contains("Waiting for both slices"),
      "{}",
      tail.text
    );
    assert!(!tail.text.contains("maple-sprig"), "{}", tail.text);
  }

  #[test]
  fn a_box_that_is_not_an_input_box_stays() {
    let table = captured("shell_box_table");
    let tail = screen_tail(table, None, 40, MAX_CHARS);
    assert!(!tail.input_box);
    assert!(
      tail.text.contains("name  │ count") && tail.text.ends_with("alpha │  3\n beta  │  5"),
      "{}",
      tail.text
    );
    assert!(last_said(table, None, 350).ends_with("alpha │ 3 beta │ 5"));

    let middle = captured("omp_box_mid_output");
    let tail = screen_tail(middle, Some(Harness::Omp), 40, MAX_CHARS);
    assert!(!tail.input_box);
    assert!(
      tail.text.contains("Finishing push and launch") && tail.text.ends_with("since the deploy."),
      "{}",
      tail.text
    );
  }

  #[test]
  fn only_the_matching_harness_omits_the_draft_and_footer() {
    for (screen, app, answer, draft) in [
      (
        include_str!("../tests/fixtures/screens/claude_idle_suggestion.txt"),
        Harness::Claude,
        "● The migration completed. No rows were lost.",
        "run the import again",
      ),
      (
        include_str!("../tests/fixtures/screens/codex_draft.txt"),
        Harness::Codex,
        "• Saved the résumé in the exports folder.",
        "email a copy",
      ),
      (
        captured("omp_idle_suggestion"),
        Harness::Omp,
        "that blocks on the main thread.",
        "fix the slow save path",
      ),
    ] {
      let tail = screen_tail(screen, Some(app), 1, MAX_CHARS);
      assert!(tail.input_box && !tail.cut);
      assert_eq!(tail.text, answer);
      assert!(last_said(screen, Some(app), MAX_CHARS).ends_with(answer));
      for other in [None, Some(Harness::Omp), Some(Harness::Claude), Some(Harness::Codex)] {
        if other != Some(app) {
          let tail = screen_tail(screen, other, 40, MAX_CHARS);
          assert!(!tail.input_box && tail.text.contains(draft), "{other:?}: {tail:?}");
          assert!(last_said(screen, other, MAX_CHARS).contains(draft));
        }
      }
    }
  }

  #[test]
  fn plain_font_omp_keeps_the_answer_as_the_suggestion_appears_or_is_accepted() {
    for draft in ["", " Fix the export", " Fix the export and test it"] {
      let screen = format!(
        "Saved the report.\n \u{23f1} 2.8s · 4K tok · $0.01 this turn\n ※ recap: Waiting for the next request.\n\n π > Model > studio > $0.01 ▶───2%────┃────200K─\n╰─{draft}\n"
      );
      assert_eq!(last_said(&screen, Some(Harness::Omp), 200), "Saved the report.");
    }
  }

  #[test]
  fn omp_completions_below_a_slash_draft_are_not_the_answer() {
    let answer = "Thinking set to high.";
    let header = " π > Model > studio ▶───2%────┃────200K─";
    for draft in ["/mod", "/model"] {
      for selected in [0, 4, 9] {
        let mut screen = format!("{answer}\n{header}\n╰─ {draft}");
        for i in 0..10 {
          let marker = if i == selected { "❯ " } else { "  " };
          screen.push('\n');
          screen.push_str(marker);
          screen.push_str("✦ Model   200K │");
        }
        let tail = screen_tail(&screen, Some(Harness::Omp), 4, MAX_CHARS);
        assert!(tail.input_box);
        assert_eq!(tail.text, answer);
      }
    }
    let wrapped = format!(
      "{answer}\n{header}\n╰─ {}\n   more text",
      "x".repeat(header.chars().count() - 3)
    );
    assert_eq!(last_said(&wrapped, Some(Harness::Omp), 200), answer);
    for extra in ["   Indented output", "More output", "❯ 1. Approve\n  2. Cancel"] {
      let screen = format!("{answer}\n{header}\n╰─ short\n{extra}");
      assert_eq!(composer_start(&screen, Harness::Omp), None, "{screen}");
    }
  }

  #[test]
  fn omp_word_wrap_uses_display_cells_and_checks_every_continuation() {
    let header = " π > Model > studio ▶───2%────┃────200K─";
    // Both phrases occupy 19 cells. The next word fits only without its leading space.
    let padding = "x".repeat(header.chars().count() - 3 - 19 - "again".len());
    let answer = "Report saved.";
    for phrase in ["compare the results", "compare 界界界界 on"] {
      let screen = format!("{answer}\n{header}\n╰─ {padding}{phrase}\n   again please");
      let tail = screen_tail(&screen, Some(Harness::Omp), 3, MAX_CHARS);
      assert!(tail.input_box, "{screen}");
      assert_eq!(tail.text, answer);
      assert_eq!(last_said(&screen, Some(Harness::Omp), 200), answer);
      let extra = format!("{screen}\n   A separate result.");
      assert_eq!(composer_start(&extra, Harness::Omp), None);
    }
  }

  #[test]
  fn the_first_omitted_byte_includes_indentation_but_not_the_previous_newline() {
    let body = "Résultat: 7 fichiers.\r\n\r\n";
    let screen = format!("{body}  › Write tests\r\n\r\n  ? for shortcuts       78% context left\r\n   \r\n");
    assert_eq!(composer_start(&screen, Harness::Codex), Some(body.len()));
    assert_eq!(last_said(&screen, Some(Harness::Codex), 350), body.trim());
  }

  #[test]
  fn a_permission_prompt_keeps_the_question_and_every_option() {
    let screen = include_str!("../tests/fixtures/screens/claude_blocked.txt");
    for harness in [None, Some(Harness::Claude)] {
      let tail = screen_tail(screen, harness, 40, MAX_CHARS);
      let said = last_said(screen, harness, MAX_CHARS);
      assert!(!tail.input_box);
      for option in [
        "Do you want to proceed?",
        "❯ 1. Yes",
        "2. Yes, and don't ask again",
        "3. No",
      ] {
        assert!(tail.text.contains(option) && said.contains(option), "{option}");
      }
    }
  }

  #[test]
  fn lookalikes_and_icon_rows_are_output_not_chrome() {
    for (screen, app) in [
      (captured("shell_box_table"), Harness::Omp),
      ("Answer:\n╭── Summary ──╮\n│ 3 passed   │\n╰────────────╯", Harness::Omp),
      ("Answer:\n──────\n❯ a quotation\n──────\nMore output", Harness::Claude),
      ("Answer:\n› a quotation\nMore output\n  ? for shortcuts", Harness::Codex),
      ("Answer:\n› a quotation", Harness::Codex),
      ("› a whole screen\n  92% context left", Harness::Codex),
      ("Answer:\n› a quotation\nWe have 25% context left", Harness::Codex),
    ] {
      assert_eq!(composer_start(screen, app), None, "{screen}");
    }
    let output = "Build report\n\u{f017} The request timed out after 42s.";
    for app in [None, Some(Harness::Omp), Some(Harness::Claude), Some(Harness::Codex)] {
      assert_eq!(screen_tail(output, app, 2, MAX_CHARS).text, output);
      assert_eq!(last_said(output, app, MAX_CHARS), output.replace('\n', " "));
    }
  }

  #[test]
  fn hc_cli_mentions_become_tool_names() {
    assert_eq!(
      speak_tools("check its screen (hc read t1), then hc send t1"),
      "check its screen (read_agent t1), then send_message t1"
    );
    assert_eq!(speak_tools("see `hc ls --all`"), "see `list_agents --all`");
    assert_eq!(speak_tools("try hc keys t1 down"), "try keys t1 down");
    assert_eq!(speak_tools("tchc read and hc"), "tchc read and hc");
  }

  #[test]
  fn templates_show_their_description_or_why_they_are_unusable() {
    let ok = TemplateInfo {
      name: "reviewer".into(),
      description: "Reviews".into(),
      command: "c".into(),
      error: None,
    };
    let bad = TemplateInfo {
      error: Some("no command".into()),
      ..ok.clone()
    };
    assert_eq!(
      template_list(&[ok, bad]),
      "reviewer: Reviews\nreviewer (unusable: no command)"
    );
  }
}
