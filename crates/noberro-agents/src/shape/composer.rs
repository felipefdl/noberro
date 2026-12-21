//! Recognize a complete input area at the bottom of the raw screen, before cleaning its borders.

use unicode_width::UnicodeWidthStr;

use crate::harness::Harness;

/// Nonblank rows at the bottom to inspect, including hints and status lines.
const MAX_ROWS: usize = 8;
/// omp can show a scrollable completion list below the draft.
const OMP_MENU_ROWS: usize = 10;

type Row<'a> = (usize, &'a str);

/// Byte offset of the first omitted line. Never mistake a frame around the whole screen for an input box.
pub fn composer_start(screen: &str, harness: Harness) -> Option<usize> {
  let mut start = screen.len();
  let rows = screen
    .split_inclusive('\n')
    .rev()
    .filter_map(|line| {
      start -= line.len();
      let row = line.trim_end();
      (!row.is_empty()).then_some((start, row))
    })
    .take(if harness == Harness::Omp {
      MAX_ROWS + OMP_MENU_ROWS
    } else {
      MAX_ROWS
    });
  let top = match harness {
    Harness::Omp => omp(screen, rows),
    Harness::Claude => claude(rows),
    Harness::Codex => codex(rows),
  }?;
  let above = screen.get(..top)?;
  above
    .lines()
    .rev()
    .any(|line| !super::clean_line(line).is_empty())
    .then_some(top)
}

/// omp puts the draft *in* the bottom border and project/model details in the top one. A table or tool
/// result with a solid bottom rule is not a composer. Keep activity text even when it shares a row with speed.
fn omp<'a>(screen: &str, mut rows: impl Iterator<Item = Row<'a>>) -> Option<usize> {
  let (draft, continued) = omp_draft(&mut rows)?;
  let (top, header) = rows.find(|(_, line)| !line.trim_start().starts_with('│'))?;
  if continued && !wraps_at(screen.get(draft..)?, header.width()) {
    return None;
  }
  // With the plain font, omp draws a pi and a context gauge instead of the top corners.
  let plain = header.trim_start().starts_with("π > ") && header.contains("───") && header.ends_with('─');
  let header = if plain {
    header
  } else {
    header.trim_start().strip_prefix("╭── ")?.strip_suffix("─╮")?
  };
  let mut prior = rows.next();
  if prior.is_some_and(|(_, line)| line.trim_start().starts_with("※ recap: ")) {
    prior = rows.next();
  }
  if let Some((offset, status)) = prior
    && omp_status(status.trim_start())
  {
    return Some(offset);
  }
  // The folder and model glyphs are specific to the status line, not a reason to drop arbitrary icon rows.
  (plain || header.contains(['\u{f115}', '\u{ec19}'])).then_some(top)
}

/// omp wraps at a word boundary. Each continuation must start with a word that would not fit on
/// the previous row, counting terminal cells rather than Unicode scalars. hc omits trailing spaces.
fn wraps_at(draft: &str, columns: usize) -> bool {
  let mut lines = draft.trim_end().lines();
  let Some(mut prior) = lines.next() else { return false };
  for line in lines {
    let Some(word) = line.split_whitespace().next() else {
      return false;
    };
    if prior.trim_end().width() + word.width() < columns {
      return false;
    }
    prior = line;
  }
  true
}

/// Recognize the input row itself, not the text entered or suggested on it. An open slash menu has one
/// selected item and indented alternatives. Unfamiliar trailing output invalidates the entire match.
fn omp_draft<'a>(rows: &mut impl Iterator<Item = Row<'a>>) -> Option<(usize, bool)> {
  let mut selected = false;
  let mut indented = true;
  for (count, (offset, row)) in rows.take(OMP_MENU_ROWS + 1).enumerate() {
    let line = row.trim_start();
    if line == "╰─" || line.starts_with("╰─ ") {
      if count == 0 || (selected && line.starts_with("╰─ /")) {
        return Some((offset, false));
      }
      return (indented && !selected).then_some((offset, true));
    }
    if !selected && row.starts_with("❯ ") {
      selected = true;
    } else if !row.starts_with("  ") {
      return None;
    }
    indented &= row.starts_with("   ");
  }
  None
}

fn omp_status(row: &str) -> bool {
  if row.starts_with('\u{23f1}') && row.contains(" tok · ") && row.ends_with(" this turn") {
    return true;
  }
  if let Some(speed) = row.strip_prefix("\u{f0e4} ").and_then(|s| s.strip_suffix(" tok/s")) {
    return speed.parse::<f32>().is_ok();
  }
  let Some((stamp, duration)) = row.split_once('\u{f017}') else {
    return false;
  };
  let stamp = stamp.split_once("  Δ ").map_or(stamp, |(time, _)| time);
  stamp.contains(':')
    && stamp
      .bytes()
      .all(|b| b.is_ascii_digit() || matches!(b, b':' | b'-' | b' '))
    && duration
      .split_whitespace()
      .next()
      .and_then(|s| s.strip_suffix('s'))
      .is_some_and(|s| s.parse::<f32>().is_ok())
}

/// Claude Code brackets its prompt with two matching rules. Below it, accept only known shortcut hints.
fn claude<'a>(mut rows: impl Iterator<Item = Row<'a>>) -> Option<usize> {
  let last = rows.next()?.1.trim_start();
  let hint = last == "? for shortcuts" || last.ends_with("(shift+tab to cycle)");
  let rule = if hint { rows.next()?.1.trim_start() } else { last };
  if !rule.starts_with("────") || !rule.chars().all(|c| c == '─') {
    return None;
  }
  prompt(&mut rows, '❯')?;
  let (top, line) = rows.next()?;
  (line.trim_start() == rule).then_some(top)
}

/// Codex has no frame. Require the prompt and an independent shortcut or context indicator beneath it.
fn codex<'a>(mut rows: impl Iterator<Item = Row<'a>>) -> Option<usize> {
  let footer = rows.next()?.1.trim_start();
  let indicator = footer.strip_prefix("? for shortcuts").unwrap_or(footer).trim_start();
  let context = indicator.strip_suffix("% context left").is_some_and(percentage);
  let model = footer.starts_with("gpt-")
    && footer.split(" · ").any(|column| {
      let value = column.strip_prefix("Context ").unwrap_or(column);
      value
        .strip_suffix("% left")
        .or_else(|| value.strip_suffix("% used"))
        .is_some_and(percentage)
    });
  if !matches!(indicator, "" | "Plan mode (⇧tab to cycle)") && !context && !model {
    return None;
  }
  prompt(&mut rows, '›')
}

fn percentage(number: &str) -> bool {
  number.parse::<u8>().is_ok_and(|n| n <= 100)
}

/// Only indented continuation lines may intervene between the prompt and the footer.
fn prompt<'a>(rows: &mut impl Iterator<Item = Row<'a>>, marker: char) -> Option<usize> {
  for (at, line) in rows {
    if let Some(text) = line.trim_start().strip_prefix(marker) {
      return (text.is_empty() || text.starts_with(' ')).then_some(at);
    }
    if !line.starts_with("  ") {
      return None;
    }
  }
  None
}
