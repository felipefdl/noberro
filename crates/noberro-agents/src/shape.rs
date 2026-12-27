//! Tool output: short plain text sized for a model, voice models included.

use std::fmt::Write as _;
use std::path::Path;

use crate::hc::{TemplateInfo, Terminal};

/// Most characters any tool returns.
pub const MAX_CHARS: usize = 8_000;
/// Most agents `list_agents` names.
const MAX_AGENTS: usize = 50;

/// Whether the program is gone and only its history is left.
fn is_exited(terminal: &Terminal) -> bool {
  terminal.state == "finished"
}

/// The status word: what the program last reported, `none` for programs that report nothing, `finished` once it
/// exited.
pub fn status_word(terminal: &Terminal) -> &str {
  if is_exited(terminal) {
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
  let exited = is_exited(terminal);
  let since_ms = if exited {
    terminal.finished_ms
  } else {
    terminal.status_ms
  };
  let seconds = now_ms.saturating_sub(since_ms.unwrap_or(terminal.created_ms)) / 1_000;
  let _ = write!(line, ": {status} for {seconds}s");
  if let Some(code) = terminal.exit_code.filter(|_| exited) {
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
  if exited {
    line.push_str("; HISTORY ONLY: exited, cannot be shown or closed");
  } else if terminal.status.is_none() {
    line.push_str("; NOT AN AGENT: a shell or another program, never the answer to an agent or project name");
  }
  let _ = write!(line, " {}", crate::overview::handle(&terminal.address));
  line
}

/// The agents, one per line: live ones first, so exited ones never push them past the cap, each group in the order
/// given.
pub fn agent_list(terminals: &[Terminal], now_ms: u64) -> String {
  if terminals.is_empty() {
    return "No agents are running.".to_owned();
  }
  let mut text = String::new();
  let running = terminals.iter().filter(|terminal| !is_exited(terminal));
  let exited = terminals.iter().filter(|terminal| is_exited(terminal));
  for (shown, terminal) in running.chain(exited).enumerate() {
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
}

/// The last `lines` lines of the cleaned screen, dedented and cut to `max_chars` from the end.
pub fn screen_tail(text: &str, lines: usize, max_chars: usize) -> Tail {
  let cleaned = clean_screen(text);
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
  Tail { text, cut }
}

/// The end of the visible screen on one line, with an ellipsis when earlier text was cut.
pub fn screen_excerpt(screen: &str, max_chars: usize) -> String {
  let mut joined = String::new();
  for word in screen.lines().map(clean_line).flat_map(str::split_whitespace) {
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
  fn exited_agents_and_shells_are_marked_history_only_and_live_ones_are_not() {
    let agent = terminal();
    let mut shell = terminal();
    shell.argv = vec!["-zsh".into()];
    shell.status = None;
    for mut terminal in [agent, shell] {
      assert!(!agent_line(&terminal, 25_000).contains("HISTORY ONLY"));
      terminal.state = "finished".into();
      terminal.finished_ms = Some(20_000);
      let line = agent_line(&terminal, 25_000);
      assert!(
        line.contains("HISTORY ONLY") && line.contains("cannot be shown"),
        "{line}"
      );
      assert!(!line.contains("NOT AN AGENT"), "one mark per row: {line}");
      assert!(line.ends_with("[handle t7]"), "its history is read by handle: {line}");
    }
  }

  #[test]
  fn exited_terminals_never_push_live_ones_out_of_a_capped_list() {
    let terminals: Vec<Terminal> = (0..60)
      .map(|index| {
        let mut terminal = terminal();
        terminal.address = format!("t{index}");
        terminal.title = "x".repeat(300);
        if index % 20 != 19 {
          terminal.state = "finished".into();
        }
        terminal
      })
      .collect();
    let text = agent_list(&terminals, 20_000);
    let handles: Vec<&str> = text
      .lines()
      .filter_map(|line| line.rsplit_once("[handle ")?.1.strip_suffix(']'))
      .collect();
    assert!(
      handles.starts_with(&["t19", "t39", "t59", "t0", "t1", "t2"]),
      "{handles:?}"
    );
    assert!(text.contains(&format!("({} more not shown)", terminals.len() - handles.len())));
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
      screen_tail(screen, 2, MAX_CHARS),
      Tail {
        text: "two\nthree".to_owned(),
        cut: false
      }
    );
    assert_eq!(screen_tail(screen, 40, MAX_CHARS).text, "one\ntwo\nthree");
    assert_eq!(screen_tail("\n\n", 40, MAX_CHARS).text, "");
  }

  #[test]
  fn screen_tail_cuts_to_the_character_cap_at_a_line_start() {
    let screen = format!("{}\nend line", "é".repeat(20));
    let tail = screen_tail(&screen, 40, 12);
    assert_eq!((tail.text.as_str(), tail.cut), ("end line", true));
    let tail = screen_tail(&"ü".repeat(30), 40, 10);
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
      screen_tail(&screen, 5, MAX_CHARS).text,
      "   Output: [2, 3, 5, 7]\n\n     def primes():\n\n> _"
    );
    assert_eq!(screen_tail(&screen, 3, MAX_CHARS).text, "     def primes():\n\n> _");
    assert_eq!(screen_tail(&screen, 2, MAX_CHARS).text, "> _");
  }

  #[test]
  fn screen_excerpt_joins_cleaned_lines_and_keeps_the_end() {
    let screen = "│ Fixed the parser.            │\n│ All 40 tests pass.           │\n\n";
    assert_eq!(screen_excerpt(screen, 350), "Fixed the parser. All 40 tests pass.");
    assert_eq!(screen_excerpt(screen, 20), "...All 40 tests pass.");
  }

  #[test]
  fn screen_text_keeps_answers_drafts_suggestions_and_status_lines() {
    for (screen, visible) in [
      (
        include_str!("../tests/fixtures/screens/claude_idle_suggestion.txt"),
        ["No rows were lost.", "run the import again", "? for shortcuts"],
      ),
      (
        include_str!("../tests/fixtures/screens/codex_draft.txt"),
        ["Saved the résumé", "email a copy", "Context 81% left"],
      ),
      (
        include_str!("../tests/fixtures/screens/omp_idle_suggestion.txt"),
        ["that blocks on the main thread.", "Fable", "fix the slow save path"],
      ),
      (
        include_str!("../tests/fixtures/screens/omp_working_tool_box.txt"),
        ["Reading the palette module", "Waiting for both slices", "maple-sprig"],
      ),
    ] {
      let tail = screen_tail(screen, 40, MAX_CHARS);
      let excerpt = screen_excerpt(screen, MAX_CHARS);
      for text in visible {
        assert!(tail.text.contains(text), "missing {text:?} in {tail:?}");
        assert!(excerpt.contains(text), "missing {text:?} in {excerpt:?}");
      }
    }
  }

  #[test]
  fn the_line_limit_counts_completion_rows() {
    let screen = "Thinking set to high.\n π > Model > studio ▶───2%────┃────200K─\n╰─ /mod\n❯ Model\n  Mode";
    assert_eq!(screen_tail(screen, 2, MAX_CHARS).text, "❯ Model\n  Mode");
    assert!(screen_excerpt(screen, 40).ends_with("/mod ❯ Model Mode"));
  }

  #[test]
  fn tables_and_boxed_tool_output_keep_their_contents() {
    let table = include_str!("../tests/fixtures/screens/shell_box_table.txt");
    let tail = screen_tail(table, 40, MAX_CHARS);
    assert!(
      tail.text.contains("name  │ count") && tail.text.ends_with("alpha │  3\n beta  │  5"),
      "{}",
      tail.text
    );
    assert!(screen_excerpt(table, 350).ends_with("alpha │ 3 beta │ 5"));

    let middle = include_str!("../tests/fixtures/screens/omp_box_mid_output.txt");
    let tail = screen_tail(middle, 40, MAX_CHARS);
    assert!(
      tail.text.contains("Finishing push and launch") && tail.text.ends_with("since the deploy."),
      "{}",
      tail.text
    );
  }

  #[test]
  fn a_permission_prompt_keeps_the_question_and_every_option() {
    let screen = include_str!("../tests/fixtures/screens/claude_blocked.txt");
    let tail = screen_tail(screen, 40, MAX_CHARS);
    let excerpt = screen_excerpt(screen, MAX_CHARS);
    for option in [
      "Do you want to proceed?",
      "❯ 1. Yes",
      "2. Yes, and don't ask again",
      "3. No",
    ] {
      assert!(tail.text.contains(option) && excerpt.contains(option), "{option}");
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
