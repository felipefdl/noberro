//! Background summaries use only the visible screen: reading history can scroll the person's window.
//! The session may classify an unfamiliar footer. No model runs in this crate.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use super::{Agents, Mention, failed};
use crate::harness::Harness;
use crate::hc::Terminal;
use crate::{overview, shape};

const KEPT_LINES: usize = 200;
const MATERIAL_CHARS: usize = 6_000;
const MAX_FOOTER: usize = 8;
const SAMPLE_LINES: usize = 12;
const SAMPLE_BYTES: usize = 4096;

/// Do not store the draft, the suggestion, or any other screen text in the cache.
#[derive(PartialEq, Eq)]
struct Layout {
  harness: Harness,
  created_ms: u64,
  cols: u16,
  rows: u16,
  fingerprint: u64,
}

struct Rule {
  layout: Layout,
  hide: Arc<OnceLock<bool>>,
}

/// The cache is shared by clones of this agent service, not by unrelated MCP servers.
#[derive(Default)]
pub(super) struct Footers(Mutex<HashMap<String, Rule>>);

struct Candidate {
  start: usize,
  lines: usize,
  layout: Layout,
}

fn eligible(terminal: &Terminal) -> Option<Harness> {
  let state = terminal.status.as_ref()?.state.as_str();
  Harness::live(terminal).filter(|_| matches!(state, "idle" | "done" | "working"))
}

/// Require an anchored input area with an independent status line or closing border. A model cannot choose
/// an arbitrary cut. Ignore only the text on the prompt row: suggestions and accepted drafts come and go.
fn candidate(terminal: &Terminal, harness: Harness, text: &str) -> Option<Candidate> {
  let text = text.trim_end();
  for (i, (at, _)) in text.rmatch_indices('\n').take(MAX_FOOTER).enumerate() {
    let start = at + 1;
    let footer = text.get(start..)?;
    if footer.len() > SAMPLE_BYTES {
      break;
    }
    if i == 0 {
      continue;
    }
    let (first, rest) = footer.split_once('\n')?;
    let prompt = first.trim_start();
    let mut hash = DefaultHasher::new();
    if let Some(draft) = prompt.strip_prefix(['❯', '›']) {
      if !draft.is_empty() && !draft.starts_with(' ') {
        continue;
      }
      let (between, status) = rest.rsplit_once('\n').unwrap_or(("", rest));
      let status = status.trim_start();
      if !(status.contains("% context") || status.contains("for shortcuts") || status.starts_with("mode: ")) {
        continue;
      }
      // Text between the prompt and its status line may be real output: only rules and blank rows pass.
      if between
        .chars()
        .any(|c| !c.is_whitespace() && !('\u{2500}'..='\u{259F}').contains(&c))
      {
        continue;
      }
      first.len().saturating_sub(draft.len()).hash(&mut hash);
      prompt.chars().next()?.hash(&mut hash);
      rest.hash(&mut hash);
    } else if prompt.starts_with(['╭', '┌']) {
      let (inside, last) = rest.rsplit_once('\n').unwrap_or(("", rest));
      let Some(marker) = last.trim_start().strip_prefix(['╰', '└']) else {
        continue;
      };
      if !marker.starts_with("─ ") && marker != "─" {
        continue;
      }
      first.hash(&mut hash);
      inside.hash(&mut hash);
      last.trim_start().chars().next()?.hash(&mut hash);
    } else {
      continue;
    }
    if text.get(..at)?.trim().is_empty() {
      return None;
    }
    return Some(Candidate {
      start,
      lines: i + 1,
      layout: Layout {
        harness,
        created_ms: terminal.created_ms,
        cols: terminal.cols,
        rows: terminal.rows,
        fingerprint: hash.finish(),
      },
    });
  }
  None
}

/// The start of a cut is always found on the current screen, never derived from a cached line count.
pub(super) struct View<'a> {
  text: &'a str,
  omitted: bool,
}

impl View<'_> {
  pub(super) fn tail(&self, lines: usize, chars: usize) -> shape::Tail {
    let mut tail = shape::screen_tail(self.text, None, lines, chars);
    tail.input_box = self.omitted;
    tail
  }

  pub(super) fn last_said(&self, chars: usize) -> String {
    shape::last_said(self.text, None, chars)
  }
}

/// Removing a rule revokes any model request still in flight for that layout.
struct Pending {
  address: String,
  decision: Weak<OnceLock<bool>>,
  start: usize,
  lines: usize,
}

impl Footers {
  pub(super) fn retain(&self, agents: &[Terminal]) {
    if let Ok(mut rules) = self.0.lock() {
      rules.retain(|address, rule| {
        let keep = agents.iter().any(|agent| {
          agent.address == *address
            && agent.created_ms == rule.layout.created_ms
            && eligible(agent) == Some(rule.layout.harness)
            && agent.cols == rule.layout.cols
            && agent.rows == rule.layout.rows
        });
        if !keep {
          tracing::debug!(address, "discarded composer calibration after session change");
        }
        keep
      });
    }
  }

  pub(super) fn forget(&self, address: &str, reason: &str) {
    if let Ok(mut rules) = self.0.lock()
      && rules.remove(address).is_some()
    {
      tracing::debug!(address, reason, "discarded composer calibration");
    }
  }

  fn prepare<'a>(&self, terminal: &Terminal, text: &'a str, calibrate: bool) -> (View<'a>, Option<Pending>) {
    let address = terminal.address.as_str();
    let plain = View { text, omitted: false };
    let state = terminal.status.as_ref().map(|s| s.state.as_str());
    let Some(harness) = eligible(terminal) else {
      self.forget(address, "no eligible live harness");
      tracing::debug!(address, ?state, "kept screen without composer filtering");
      return (plain, None);
    };
    if let Some(start) = shape::composer_start(text, harness)
      && let Some(body) = text.get(..start)
    {
      self.forget(address, "recognized built-in composer");
      tracing::debug!(address, ?harness, "omitted built-in composer");
      return (
        View {
          text: body,
          omitted: true,
        },
        None,
      );
    }
    let Some(Candidate { start, lines, layout }) = candidate(terminal, harness, text) else {
      self.forget(address, "composer boundary missing");
      return (plain, None);
    };
    let Ok(mut rules) = self.0.lock() else {
      return (plain, None);
    };
    if let Some(rule) = rules.get(address) {
      if rule.layout != layout {
        rules.remove(address);
        tracing::debug!(address, ?harness, "discarded changed composer layout");
      } else if let Some(&hide) = rule.hide.get() {
        tracing::debug!(address, ?harness, lines, hide, "matched composer calibration");
        if hide && let Some(body) = text.get(..start) {
          return (
            View {
              text: body,
              omitted: true,
            },
            None,
          );
        }
        return (plain, None);
      } else if Arc::weak_count(&rule.hide) != 0 {
        // A digest for this layout is already waiting for the model. A canceled one drops its ticket.
        return (plain, None);
      }
    }
    if !calibrate || state == Some("working") {
      return (plain, None);
    }
    let hide = Arc::new(OnceLock::new());
    let pending = Pending {
      address: address.to_owned(),
      decision: Arc::downgrade(&hide),
      start,
      lines,
    };
    rules.insert(address.to_owned(), Rule { layout, hide });
    (plain, Some(pending))
  }

  pub(super) fn view<'a>(&self, terminal: &Terminal, text: &'a str) -> View<'a> {
    self.prepare(terminal, text, false).0
  }
}

/// A visible screen for a digest and, only for a new layout, an optional calibration sample.
pub struct DigestScreen {
  text: String,
  pending: Option<Pending>,
}

impl DigestScreen {
  /// A bounded, untrusted tail, with no scrollback.
  pub fn calibration(&self) -> Option<&str> {
    self.pending.as_ref()?;
    let text = self.text.trim_end();
    let start = text
      .rmatch_indices('\n')
      .nth(SAMPLE_LINES - 1)
      .map_or(0, |(at, _)| at + 1);
    text.get(start..).filter(|sample| sample.len() <= SAMPLE_BYTES)
  }

  /// Accept the model's count only when it agrees with the candidate on this screen and is still current.
  pub fn material(mut self, trailing_lines: Option<usize>) -> Option<String> {
    if let Some(pending) = self.pending {
      let hide = trailing_lines == Some(pending.lines);
      let current = pending
        .decision
        .upgrade()
        .is_some_and(|decision| decision.set(hide).is_ok());
      tracing::debug!(address = %pending.address, lines = pending.lines, hide, current, "classified composer");
      if current && hide {
        self.text.truncate(pending.start);
      }
    }
    let tail = shape::screen_tail(&self.text, None, KEPT_LINES, MATERIAL_CHARS);
    (!tail.text.trim().is_empty()).then_some(tail.text)
  }
}

impl Agents {
  /// The agents that exist now (not helpers), most recently active first, each with its state.
  pub async fn agents_now(&self) -> Result<Vec<Mention>, String> {
    let mut agents = self.snapshot().await.map_err(|error| failed(&error))?.agents;
    agents.sort_by_key(|agent| Reverse(overview::activity_ms(agent)));
    Ok(agents.iter().map(Mention::of).collect())
  }

  /// Capture an agent's visible screen for a digest, never scrolling its history.
  pub async fn digest_screen(&self, address: &str) -> Result<DigestScreen, String> {
    let mut screen = self.hc.read(address, 0).await.map_err(|error| failed(&error))?;
    let terminal = self.hc.get(address).await.map_err(|error| {
      self.footers.forget(address, "missing current status");
      failed(&error)
    })?;
    if screen.why.as_deref() == Some("blocked") {
      self.footers.forget(address, "blocked screen");
      return Ok(DigestScreen {
        text: screen.text,
        pending: None,
      });
    }
    let (view, pending) = self.footers.prepare(&terminal, &screen.text, true);
    screen.text.truncate(view.text.len());
    Ok(DigestScreen {
      text: screen.text,
      pending,
    })
  }
}
