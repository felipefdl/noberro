//! What the app shows, folded from session events. Pure, so the tray, the panel, and the tests read the same state.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use noberro_session::prompts::display_name;
use noberro_session::{AgentNotification, CHAT_LINES, Phase, Role, SessionEvent, ToolState, TranscriptLine, Usage};

#[derive(Debug, Clone, PartialEq, Eq)]
struct NotificationEntry {
  update: AgentNotification,
  unread: bool,
}

/// How many characters of the assistant's line the panel keeps: about two lines at its width.
pub const ASSISTANT_TAIL: usize = 96;

/// The orb shows a shorter excerpt, only while the words are fresh.
const ORB_TAIL: usize = 60;
const ORB_HOLD: Duration = Duration::from_secs(2);

/// How many of the last heard words the captions emphasize.
const CURRENT_WORDS: usize = 4;

/// An output level at or under this is silence.
pub const SILENCE: f32 = 0.01;

/// How many silent level samples (50 ms each) the assistant's voice outlasts: the gaps between its words.
const OUTPUT_HOLD: u8 = 8;

/// The assistant's line as the panel's captions show it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Caption {
  /// What has been heard, cut to fit.
  pub text: String,
  /// The bytes of `text` before this have been heard and recede; the rest are the words being spoken now. All of
  /// it once the voice stops.
  pub faded: usize,
}

/// What the open conversation has taken so far, as the panel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meter {
  /// How long its connections have been up, the time that is billed: [`open_label`]. It stands still while
  /// `paused`.
  pub connected: String,
  /// What it has cost: [`cost_label`]; none when the provider's prices are not known.
  pub cost: Option<String>,
  /// How much context the model holds: [`context_label`]; none when nobody counts it.
  pub context: Option<String>,
  /// The limit is known, so `context` has room for one.
  pub limited: bool,
  /// Nothing is billed now: the connection rests until someone speaks, or it is not up yet (connecting,
  /// reconnecting).
  pub paused: bool,
}

/// What an event changed, so the caller redraws only what depends on it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Changes {
  /// The voice phase or microphone state changed.
  pub phase: bool,
  /// The menu's switches, unread count, or notice changed.
  pub menu: bool,
  /// What the panel shows besides the phase changed: a transcript line or a level sample.
  pub content: bool,
}

impl Changes {
  /// The tray depends on it (icon, menu texts, notice line).
  pub const fn tray(self) -> bool {
    self.phase || self.menu
  }
}

/// Where the app's own update stands.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
  not(target_os = "macos"),
  allow(dead_code, reason = "only macOS builds update themselves")
)]
pub enum Update {
  /// This build does not update itself.
  Off,
  /// Nothing has been checked yet.
  Idle,
  /// A check runs; it downloads and installs what it finds.
  Checking,
  /// The last check found nothing newer.
  Current,
  /// The last check could not finish, or cannot replace this copy; the text says why.
  Failed(String),
  /// This version is installed and waits for a restart.
  Ready(String),
}

impl Update {
  /// The version that waits for a restart, if one does.
  pub const fn ready(&self) -> Option<&str> {
    match self {
      Self::Ready(version) => Some(version.as_str()),
      _ => None,
    }
  }
}

/// The state behind the tray and the panel.
#[derive(Debug, Clone, PartialEq)]
pub struct AppState {
  /// What the session is doing.
  pub phase: Phase,
  /// The microphone is muted.
  pub muted: bool,
  /// Whether Watch is on, as the session reports it (never saved: the app starts with it off).
  pub watch: bool,
  /// Oldest first. Keep read alerts for native actions, not as a second transcript.
  notifications: VecDeque<NotificationEntry>,
  /// A one-shot jump, consumed when the Chat window is ready.
  pub chat_target: Option<u64>,
  /// The last notice or error, shown in the menu.
  pub notice: Option<String>,
  /// Where the app's own update stands.
  pub update: Update,
  /// The person's last line.
  pub user_line: String,
  /// The assistant's latest line, streaming (all of it, heard or not).
  pub assistant_line: String,
  /// The characters trimmed off the start of the assistant's line, which the session's heard count includes.
  assistant_lead: usize,
  user_id: Option<u64>,
  assistant_id: Option<u64>,
  /// How much of an assistant line has been heard: its id and characters.
  spoken: Option<(u64, usize)>,
  /// The last words under the orb and when they disappear, independent of when the panel is minimized.
  orb: Option<(String, Instant)>,
  /// The person's level (the microphone as sent), 0..=1.
  pub input_level: f32,
  /// The assistant's level (what is playing), 0..=1.
  pub output_level: f32,
  /// The running tool, named for people: the latest of [`AppState::running`].
  pub tool: Option<String>,
  /// Every tool that is running, oldest first: its call id (the name of a tool the provider runs itself) and its
  /// name for people.
  running: Vec<(String, String)>,
  /// Silent output samples in a row, up to [`OUTPUT_HOLD`].
  output_quiet: u8,
  /// What the open conversation has taken so far; none outside one.
  usage: Option<Usage>,
}

impl AppState {
  /// The state before any event.
  pub const fn new() -> Self {
    Self {
      phase: Phase::Idle,
      muted: false,
      watch: false,
      notifications: VecDeque::new(),
      chat_target: None,
      notice: None,
      update: Update::Off,
      user_line: String::new(),
      assistant_line: String::new(),
      assistant_lead: 0,
      user_id: None,
      assistant_id: None,
      spoken: None,
      orb: None,
      input_level: 0.0,
      output_level: 0.0,
      tool: None,
      running: Vec::new(),
      output_quiet: OUTPUT_HOLD,
      usage: None,
    }
  }

  /// The updater is global. Levels, transcript fragments, notifications and mute belong to the old call.
  pub fn switch_profile(&mut self, watch: bool) {
    let update = std::mem::replace(&mut self.update, Update::Off);
    *self = Self {
      watch,
      update,
      ..Self::new()
    };
  }

  /// Folds one session event in.
  pub fn apply(&mut self, event: &SessionEvent) -> Changes {
    self.apply_at(event, Instant::now())
  }

  // The start tone comes through these speakers too. It must not hide connection status.
  fn output_quiet_ticks(&self) -> u8 {
    if matches!(self.phase, Phase::Connecting | Phase::Reconnecting) {
      OUTPUT_HOLD
    } else if self.output_level > SILENCE {
      0
    } else {
      self.output_quiet.saturating_add(1).min(OUTPUT_HOLD)
    }
  }

  fn apply_at(&mut self, event: &SessionEvent, now: Instant) -> Changes {
    let mut changes = Changes::default();
    match event {
      SessionEvent::Phase(phase) if *phase == self.phase => {}
      SessionEvent::Phase(phase) => {
        if phase.is_active() && !self.phase.is_active() {
          self.clear_conversation();
          changes.content = true;
        }
        if !phase.is_active() && self.usage.take().is_some() {
          // The conversation ended: its numbers go with it.
          changes.content = true;
        }
        if let Phase::Error(message) = phase {
          changes.menu = self.set_notice(message.clone());
        }
        if *phase != Phase::Thinking {
          // A tool the provider runs itself may have no end event: the phase moving on ends it. A call the
          // session runs stays until its own end, whatever is said meanwhile.
          self.running.retain(|(id, _)| !id.starts_with(HOSTED));
          self.show_running();
        }
        if matches!(phase, Phase::Connecting | Phase::Reconnecting) {
          self.output_quiet = OUTPUT_HOLD;
        }
        self.phase = phase.clone();
        changes.phase = true;
      }
      SessionEvent::Transcript(line) if line.text.trim().is_empty() => {}
      SessionEvent::Transcript(line) => {
        self.transcript(line, now);
        changes.content = true;
      }
      SessionEvent::Levels(levels) => {
        self.input_level = levels.input.clamp(0.0, 1.0);
        self.output_level = levels.output.clamp(0.0, 1.0);
        self.output_quiet = self.output_quiet_ticks();
        changes.content = true;
      }
      SessionEvent::Spoken { line, chars } => {
        if self.spoken != Some((*line, *chars)) {
          self.spoken = Some((*line, *chars));
          if *chars == 0 {
            self.orb = None;
          } else if self.assistant_id == Some(*line) && !self.assistant_line.is_empty() {
            self.refresh_orb(now);
          }
        }
        changes.content = true;
      }
      SessionEvent::Notice(text) => changes.menu = self.set_notice(text.clone()),
      SessionEvent::Watch(on) if *on == self.watch => {}
      SessionEvent::Watch(on) => {
        self.watch = *on;
        changes.menu = true;
      }
      SessionEvent::AgentNotification(update) => {
        if update.agent.is_some() {
          self
            .notifications
            .retain(|previous| previous.update.agent != update.agent);
        }
        if self.notifications.len() == CHAT_LINES {
          self.notifications.pop_front();
        }
        self.notifications.push_back(NotificationEntry {
          update: update.clone(),
          unread: true,
        });
        changes.menu = true;
      }
      SessionEvent::NotificationsCleared => {
        self.notifications.clear();
        self.chat_target = None;
        changes.menu = true;
      }
      // Only while a conversation is open: one arriving late after its end would show numbers of nothing.
      SessionEvent::Usage(usage) if !self.phase.is_active() || self.usage == Some(*usage) => {}
      SessionEvent::Usage(usage) => {
        self.usage = Some(*usage);
        changes.content = true;
      }
      SessionEvent::Muted(muted) if *muted == self.muted => {}
      SessionEvent::Muted(muted) => {
        // The tray's mute item and the panel's phase line follow it, whoever muted: this app or a paired device.
        self.muted = *muted;
        changes.phase = true;
      }
      SessionEvent::Tool { name, state } => {
        match state {
          ToolState::Started { id, .. } => self.running.push((id.clone(), tool_label(name))),
          ToolState::Hosted => self.running.push((format!("{HOSTED}{name}"), tool_label(name))),
          ToolState::Deferred { id } | ToolState::Finished { id, .. } => {
            self.running.retain(|(running, _)| running != id);
          }
          ToolState::HostedDone => {
            let id = format!("{HOSTED}{name}");
            self.running.retain(|(running, _)| *running != id);
          }
        }
        self.show_running();
        changes.content = true;
      }
    }
    changes
  }

  fn transcript(&mut self, line: &TranscriptLine, now: Instant) {
    let text = line.text.trim();
    match line.role {
      Role::User => {
        if self.user_id.is_some_and(|id| id > line.id) {
          return;
        }
        // A reply can start before its question is transcribed.
        if self.user_id != Some(line.id) && self.assistant_id.is_none_or(|id| id < line.id) {
          self.assistant_line.clear();
          self.orb = None;
        }
        self.user_id = Some(line.id);
        text.clone_into(&mut self.user_line);
        if self.assistant_line.is_empty() {
          self.refresh_orb(now);
        }
      }
      Role::Assistant => {
        if self.assistant_id != Some(line.id) {
          self.assistant_id = Some(line.id);
          self.orb = None;
        }
        self.assistant_lead = line.text.chars().take_while(|c| c.is_whitespace()).count();
        text.clone_into(&mut self.assistant_line);
        // With playback tracking, the transcript runs ahead. Only Spoken advances the caption.
        if self.spoken.is_none_or(|(id, _)| id != line.id) && self.assistant_heard() {
          self.refresh_orb(now);
        }
      }
    }
  }

  fn refresh_orb(&mut self, now: Instant) {
    let words = if self.assistant_line.is_empty() {
      &self.user_line
    } else {
      self.heard_text()
    };
    let text = tail(words, ORB_TAIL);
    if !text.is_empty() && self.orb.as_ref().is_none_or(|(shown, _)| *shown != text) {
      self.orb = Some((text, now + ORB_HOLD));
    }
  }

  /// The live voice excerpt and its absolute deadline. Reading it never extends its lifetime.
  pub fn orb_caption(&self, now: Instant) -> Option<(&str, Instant)> {
    let (text, until) = self.orb.as_ref()?;
    (now < *until && matches!(self.phase, Phase::Listening | Phase::Thinking | Phase::Speaking))
      .then_some((text.as_str(), *until))
  }

  /// Agent notifications are on, regardless of delivery mode.
  pub const fn watching(&self) -> bool {
    self.watch
  }

  /// Alerts not yet read in Chat or opened individually.
  pub fn unread_count(&self) -> usize {
    self.notifications.iter().filter(|entry| entry.unread).count()
  }

  /// Mark alerts read and return the oldest previously unread ID for Chat to reveal.
  pub fn mark_all_read(&mut self) -> Option<u64> {
    let mut oldest = None;
    for entry in &mut self.notifications {
      if entry.unread {
        oldest.get_or_insert(entry.update.id);
        entry.unread = false;
      }
    }
    oldest
  }

  /// Look up an alert for a preview without changing its read state.
  pub fn notification(&self, id: u64) -> Option<&AgentNotification> {
    self
      .notifications
      .iter()
      .rfind(|entry| entry.update.id == id)
      .map(|entry| &entry.update)
  }

  /// A banner can outlive its update. Never redirect an old click to a newer alert.
  pub fn open_update(&mut self, id: u64) -> Option<&AgentNotification> {
    let entry = self.notifications.iter_mut().rfind(|entry| entry.update.id == id)?;
    entry.unread = false;
    Some(&entry.update)
  }

  /// Shows the latest tool still running, or none.
  fn show_running(&mut self) {
    self.tool = self.running.last().map(|(_, label)| label.clone());
  }

  /// Replaces the last notice; reports whether it changed.
  pub fn set_notice(&mut self, text: String) -> bool {
    if self.notice.as_ref() == Some(&text) {
      return false;
    }
    self.notice = Some(text);
    true
  }

  /// The assistant's voice is being heard: the phase says so, or its audio still plays. A turn ends, and the phase
  /// moves on, while the answer's audio is still playing out.
  pub fn assistant_heard(&self) -> bool {
    self.phase == Phase::Speaking || self.output_quiet < OUTPUT_HOLD
  }

  /// The end of what has been heard of the assistant's line that fits the panel, starting at a word: the words
  /// around the spoken position follow the voice. All of it when the audio cannot tell.
  pub fn assistant_tail(&self) -> String {
    tail(self.heard_text(), ASSISTANT_TAIL)
  }

  fn heard_text(&self) -> &str {
    match self.spoken {
      Some((line, chars)) if Some(line) == self.assistant_id => {
        let end = self
          .assistant_line
          .char_indices()
          .nth(chars.saturating_sub(self.assistant_lead))
          .map_or(self.assistant_line.len(), |(index, _)| index);
        self.assistant_line.get(..end).unwrap_or_default().trim_end()
      }
      _ => self.assistant_line.as_str(),
    }
  }

  /// The captions: [`AppState::assistant_tail`], with only its last few words bright while the voice is heard,
  /// and all of it receded once the voice stops.
  pub fn caption(&self) -> Caption {
    let text = self.assistant_tail();
    let faded = if self.assistant_heard() {
      current_words(&text, CURRENT_WORDS)
    } else {
      text.len()
    };
    Caption { text, faded }
  }

  /// Whether the connection rests: nothing is billed until the person speaks.
  pub fn resting(&self) -> bool {
    self.usage.is_some_and(|usage| usage.resting)
  }

  /// The numbers of the open conversation, formatted; none outside one or before its first report.
  pub fn meter(&self) -> Option<Meter> {
    let usage = self.usage?;
    Some(Meter {
      connected: open_label(usage.connected),
      cost: usage.cost_usd.map(cost_label),
      context: usage
        .context_chars
        .map(|chars| context_label(chars, usage.context_window)),
      limited: usage.context_window.is_some(),
      paused: usage.resting || matches!(self.phase, Phase::Connecting | Phase::Reconnecting),
    })
  }

  fn clear_conversation(&mut self) {
    self.user_line.clear();
    self.assistant_line.clear();
    self.user_id = None;
    self.assistant_id = None;
    self.spoken = None;
    self.orb = None;
    self.input_level = 0.0;
    self.output_level = 0.0;
    self.output_quiet = OUTPUT_HOLD;
    self.tool = None;
    self.running.clear();
    self.assistant_lead = 0;
    self.usage = None;
  }
}

/// Where the last `words` words of `text` start.
fn current_words(text: &str, words: usize) -> usize {
  let trimmed = text.trim_end();
  let mut start = trimmed.len();
  let mut seen = 0;
  for (index, c) in trimmed.char_indices().rev() {
    if c.is_whitespace() {
      seen += 1;
      if seen == words {
        return start;
      }
    } else {
      start = index;
    }
  }
  0
}

/// What starts the id of a tool the provider runs itself in [`AppState::running`].
const HOSTED: &str = "hosted:";

/// A tool's function name as the panel's chip shows it: `check_agents` becomes `Check agents`.
pub fn tool_label(name: &str) -> String {
  let name = display_name(name);
  let mut chars = name.chars();
  chars
    .next()
    .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// The last `limit` characters of `text`, starting after a space when cut, with a leading "..." to show the cut.
fn tail(text: &str, limit: usize) -> String {
  let count = text.chars().count();
  if count <= limit {
    return text.to_owned();
  }
  let start = text.char_indices().nth(count - limit).map_or(0, |(index, _)| index);
  let rest = text.get(start..).unwrap_or_default();
  let at_word = text
    .get(..start)
    .is_some_and(|before| before.ends_with(char::is_whitespace));
  let rest = if at_word {
    rest
  } else {
    rest.split_once(' ').map_or(rest, |(_, after)| after)
  };
  format!("...{}", rest.trim_start())
}

/// How long a conversation has been open: `m:ss`, and `h:mm:ss` from an hour.
pub fn open_label(open: Duration) -> String {
  let seconds = open.as_secs();
  let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
  if hours > 0 {
    format!("{hours}:{minutes:02}:{seconds:02}")
  } else {
    format!("{minutes}:{seconds:02}")
  }
}

/// A cost in dollars with cents: `$0.42`.
pub fn cost_label(usd: f64) -> String {
  format!("${:.2}", usd.max(0.0))
}

/// The characters of context the model holds, as the session counts them, with the limit when known: `850`,
/// `12k/300k`.
pub fn context_label(chars: u32, window: Option<u32>) -> String {
  window.map_or_else(
    || thousands(chars),
    |window| format!("{}/{}", thousands(chars), thousands(window)),
  )
}

/// A count rounded to thousands with a `k` from a thousand up, so it keeps to its slot however long it grows.
fn thousands(count: u32) -> String {
  if count < 1000 {
    count.to_string()
  } else {
    format!("{}k", (u64::from(count) + 500) / 1000)
  }
}

/// The words the panel and the tray tooltip show for a phase.
pub const fn phase_label(phase: &Phase, muted: bool) -> &'static str {
  match phase {
    Phase::Watching => "Agent notifications on",
    Phase::Idle => "Off",
    Phase::Connecting => "Connecting",
    Phase::Reconnecting => "Reconnecting",
    Phase::Listening if muted => "Muted",
    Phase::Listening => "Listening",
    Phase::Thinking => "Thinking",
    Phase::Speaking => "Speaking",
    Phase::Error(_) => "Something went wrong",
  }
}

/// The menu item that restarts into the installed update `version`.
pub fn update_label(version: &str) -> String {
  format!("Restart to update to {version}")
}

#[cfg(test)]
mod tests {
  use noberro_session::audio::Levels;

  use super::*;

  fn line(id: u64, role: Role, text: &str) -> SessionEvent {
    SessionEvent::Transcript(TranscriptLine {
      id,
      role,
      text: text.to_owned(),
      is_final: false,
    })
  }

  #[test]
  fn a_mute_from_anywhere_changes_the_tray_and_the_label() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Listening));
    let changes = state.apply(&SessionEvent::Muted(true));
    assert!(state.muted && changes.tray(), "a paired device muted: the tray follows");
    assert_eq!(phase_label(&state.phase, state.muted), "Muted");
    assert_eq!(
      state.apply(&SessionEvent::Muted(true)),
      Changes::default(),
      "no change, nothing to redraw"
    );
    state.apply(&SessionEvent::Muted(false));
    assert!(!state.muted);
  }

  #[test]
  fn a_new_user_turn_clears_the_previous_answer_and_streaming_replaces_it() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Listening));
    state.apply(&line(1, Role::User, "how is the build"));
    state.apply(&line(2, Role::Assistant, "The build"));
    state.apply(&line(2, Role::Assistant, "The build passed."));
    assert_eq!(state.user_line, "how is the build");
    assert_eq!(state.assistant_line, "The build passed.");
    // The same user line growing keeps the answer; a new one drops it.
    state.apply(&line(1, Role::User, "how is the build going"));
    assert_eq!(state.assistant_line, "The build passed.");
    state.apply(&line(3, Role::User, "and the tests"));
    assert_eq!(state.user_line, "and the tests");
    assert_eq!(state.assistant_line, "");
  }

  #[test]
  fn a_late_question_keeps_the_answer_already_being_spoken() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Speaking));
    state.apply(&line(2, Role::Assistant, "The build passed."));
    state.apply(&line(1, Role::User, "How is the build?"));
    assert_eq!(state.user_line, "How is the build?");
    assert_eq!(state.assistant_line, "The build passed.");
    state.apply(&line(3, Role::User, "Run the tests."));
    state.apply(&line(1, Role::User, "How did the build go?"));
    assert_eq!(state.user_line, "Run the tests.");
  }

  #[test]
  fn a_new_session_starts_clean_but_a_reconnect_keeps_the_conversation() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Listening));
    state.apply(&line(1, Role::User, "hello"));
    state.apply(&SessionEvent::Levels(Levels {
      input: 0.8,
      output: 0.0,
      ..Levels::default()
    }));
    state.apply(&SessionEvent::Phase(Phase::Reconnecting));
    state.apply(&SessionEvent::Phase(Phase::Listening));
    assert_eq!(state.user_line, "hello");
    state.apply(&SessionEvent::Phase(Phase::Idle));
    let changes = state.apply(&SessionEvent::Phase(Phase::Connecting));
    assert!(changes.phase && changes.content);
    assert_eq!(state.user_line, "");
    assert!(state.input_level == 0.0 && state.output_level == 0.0);
  }

  #[test]
  fn levels_keep_each_side_apart_and_clamped() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Levels(Levels {
      input: 1.7,
      output: 0.4,
      ..Levels::default()
    }));
    assert!((state.input_level - 1.0).abs() < f32::EPSILON);
    assert!((state.output_level - 0.4).abs() < f32::EPSILON);
  }

  #[test]
  fn a_running_tool_shows_by_its_human_name_until_it_ends_or_the_phase_moves_on() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Thinking));
    state.apply(&SessionEvent::Tool {
      name: "home__turn_on".to_owned(),
      state: ToolState::Started {
        id: "1".to_owned(),
        arguments: None,
      },
    });
    assert_eq!(state.tool.as_deref(), Some("Home · turn on"));
    state.apply(&SessionEvent::Tool {
      name: "home__turn_on".to_owned(),
      state: ToolState::Finished {
        id: "1".to_owned(),
        output: String::new(),
        is_error: false,
      },
    });
    assert_eq!(state.tool, None);
    state.apply(&SessionEvent::Tool {
      name: "web_search".to_owned(),
      state: ToolState::Hosted,
    });
    assert_eq!(state.tool.as_deref(), Some("Web search"));
    state.apply(&SessionEvent::Phase(Phase::Speaking));
    assert_eq!(
      state.tool, None,
      "a hosted tool has no end event; the phase moving on ends it"
    );
  }

  #[test]
  fn the_chip_follows_every_running_call_through_speech_and_other_calls_ending() {
    let mut state = AppState::new();
    let tool = |name: &str, state: ToolState| SessionEvent::Tool {
      name: name.to_owned(),
      state,
    };
    let started = |id: &str| ToolState::Started {
      id: id.to_owned(),
      arguments: None,
    };
    let finished = |id: &str| ToolState::Finished {
      id: id.to_owned(),
      output: String::new(),
      is_error: false,
    };
    state.apply(&SessionEvent::Phase(Phase::Thinking));
    state.apply(&tool("start_agent", started("1")));
    state.apply(&tool("check_agents", started("2")));
    assert_eq!(state.tool.as_deref(), Some("Check agents"));
    state.apply(&tool("check_agents", finished("2")));
    assert_eq!(
      state.tool.as_deref(),
      Some("Start agent"),
      "the call still running shows again"
    );
    state.apply(&SessionEvent::Phase(Phase::Speaking));
    assert_eq!(
      state.tool.as_deref(),
      Some("Start agent"),
      "what is said meanwhile does not end it"
    );
    state.apply(&tool("web_search", ToolState::Hosted));
    state.apply(&tool("web_search", ToolState::HostedDone));
    assert_eq!(state.tool.as_deref(), Some("Start agent"));
    state.apply(&tool("start_agent", finished("1")));
    assert_eq!(state.tool, None);
  }

  #[test]
  fn orb_words_expire_without_events_and_only_new_words_extend_them() {
    let mut state = AppState::new();
    let start = Instant::now();
    let later = start + Duration::from_secs(1);
    let end = start + Duration::from_secs(2);
    state.apply_at(&SessionEvent::Phase(Phase::Listening), start);
    state.apply_at(&line(1, Role::User, "how"), start);
    state.apply_at(&SessionEvent::Phase(Phase::Thinking), later);
    state.apply_at(&line(1, Role::User, "how "), later);
    state.apply_at(&SessionEvent::Levels(Levels::default()), later);
    assert_eq!(state.orb_caption(later), Some(("how", end)));
    assert_eq!(state.orb_caption(end), None);

    state.apply_at(&line(1, Role::User, "how are the tests"), end);
    assert_eq!(
      state.orb_caption(end),
      Some(("how are the tests", end + Duration::from_secs(2)))
    );
    state.apply_at(&SessionEvent::Phase(Phase::Idle), end);
    assert_eq!(state.orb_caption(end), None);
    state.apply_at(&SessionEvent::Phase(Phase::Listening), end);
    assert_eq!(state.orb_caption(end), None);
  }

  #[test]
  fn orb_follows_playback_not_the_stream_or_a_late_user_revision() {
    let mut state = AppState::new();
    let start = Instant::now();
    let later = start + Duration::from_secs(1);
    let end = start + Duration::from_secs(2);
    state.apply_at(&SessionEvent::Phase(Phase::Listening), start);
    state.apply_at(&line(1, Role::User, "status"), start);
    state.apply_at(&SessionEvent::Phase(Phase::Speaking), start);
    state.apply_at(&SessionEvent::Spoken { line: 2, chars: 0 }, start);
    state.apply_at(&line(2, Role::Assistant, " Três testes"), start);
    assert_eq!(state.orb_caption(start), None);
    state.apply_at(&SessionEvent::Spoken { line: 2, chars: 5 }, start);
    state.apply_at(&line(2, Role::Assistant, " Três testes passaram."), later);
    state.apply_at(&SessionEvent::Spoken { line: 2, chars: 5 }, later);
    state.apply_at(&line(1, Role::User, "status?"), later);
    assert_eq!(state.orb_caption(later), Some(("Três", end)));
    state.apply_at(&SessionEvent::Phase(Phase::Listening), later);
    state.apply_at(&SessionEvent::Spoken { line: 2, chars: 12 }, later);
    assert_eq!(
      state.orb_caption(end),
      Some(("Três testes", later + Duration::from_secs(2)))
    );
    assert_eq!(state.orb_caption(later + Duration::from_secs(2)), None);
  }

  #[test]
  fn captions_mark_the_words_being_spoken() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Speaking));
    state.apply(&line(
      4,
      Role::Assistant,
      "Three agents finished and one is still working.",
    ));
    state.apply(&SessionEvent::Spoken { line: 4, chars: 47 });
    let caption = state.caption();
    assert_eq!(caption.text.get(caption.faded..), Some("one is still working."));
    state.apply(&SessionEvent::Spoken { line: 4, chars: 12 });
    let caption = state.caption();
    assert_eq!((caption.text.as_str(), caption.faded), ("Three agents", 0));
    // A line the audio does not follow still has only its last words bright while the voice speaks.
    state.apply(&line(5, Role::Assistant, "Typed answer here and more words."));
    let caption = state.caption();
    assert_eq!(caption.text.get(caption.faded..), Some("here and more words."));
  }

  fn output(state: &mut AppState, level: f32, samples: usize) {
    for _ in 0..samples {
      state.apply(&SessionEvent::Levels(Levels {
        input: 0.0,
        output: level,
        input_ungated: 0.0,
      }));
    }
  }

  #[test]
  fn a_connection_tone_is_not_an_assistant_reply() {
    let mut state = AppState::new();
    for phase in [Phase::Connecting, Phase::Reconnecting] {
      state.apply(&SessionEvent::Phase(phase));
      assert!(!state.assistant_heard());
      output(&mut state, 0.6, 2);
      assert!(!state.assistant_heard());
      state.apply(&SessionEvent::Phase(Phase::Listening));
      assert!(!state.assistant_heard());
      output(&mut state, 0.6, 1);
      assert!(state.assistant_heard());
    }
  }

  #[test]
  fn the_voice_outlasts_the_turn_and_the_caption_then_recedes_whole() {
    // The provider finishes the turn, so the phase goes back to listening, while the answer still plays out.
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Speaking));
    state.apply(&SessionEvent::Spoken { line: 2, chars: 0 });
    state.apply(&line(
      2,
      Role::Assistant,
      "Three agents finished and one is still working.",
    ));
    output(&mut state, 0.6, 3);
    state.apply(&SessionEvent::Spoken { line: 2, chars: 29 });
    state.apply(&SessionEvent::Phase(Phase::Listening));
    assert!(state.assistant_heard(), "its audio still plays");
    let caption = state.caption();
    assert_eq!(caption.text.get(caption.faded..), Some("agents finished and one"));
    // A pause between words does not end it.
    output(&mut state, 0.0, 4);
    output(&mut state, 0.5, 1);
    state.apply(&SessionEvent::Spoken { line: 2, chars: 47 });
    assert!(state.assistant_heard());
    // Once the voice is over, every word recedes: none stays bright.
    output(&mut state, 0.0, 8);
    assert!(!state.assistant_heard());
    let caption = state.caption();
    assert_eq!(caption.faded, caption.text.len());
    // The next answer is bright again only while it is heard.
    state.apply(&SessionEvent::Phase(Phase::Speaking));
    state.apply(&SessionEvent::Spoken { line: 3, chars: 0 });
    state.apply(&line(3, Role::Assistant, "Done."));
    state.apply(&SessionEvent::Spoken { line: 3, chars: 5 });
    assert_eq!(state.caption().faded, 0);
  }

  #[test]
  fn portuguese_captions_end_on_a_word_and_mark_whole_words() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Speaking));
    state.apply(&SessionEvent::Spoken { line: 7, chars: 0 });
    // The session counts characters of the line as it came, leading space included.
    let text = " Três agentes terminaram. A revisão do código está em andamento, então não há ação.";
    state.apply(&line(7, Role::Assistant, text));
    // Heard up to the end of "andamento": the session reports word ends.
    let end = text.find("andamento").unwrap_or_default() + "andamento".len();
    let chars = text.get(..end).map_or(0, |heard| heard.chars().count());
    state.apply(&SessionEvent::Spoken { line: 7, chars });
    let caption = state.caption();
    assert_eq!(
      caption.text,
      "Três agentes terminaram. A revisão do código está em andamento"
    );
    assert_eq!(caption.text.get(caption.faded..), Some("código está em andamento"));
    assert_eq!(
      caption.text.get(..caption.faded),
      Some("Três agentes terminaram. A revisão do ")
    );
  }

  #[test]
  fn errors_and_notices_become_the_menu_notice_once() {
    let mut state = AppState::new();
    let changes = state.apply(&SessionEvent::Phase(Phase::Error("no network".to_owned())));
    assert!(changes.phase && changes.menu);
    assert_eq!(state.notice.as_deref(), Some("no network"));
    let changes = state.apply(&SessionEvent::Notice("no network".to_owned()));
    assert!(!changes.menu);
    let changes = state.apply(&SessionEvent::Notice("Reconnected".to_owned()));
    assert!(changes.tray());
    assert_eq!(state.notice.as_deref(), Some("Reconnected"));
  }

  #[test]
  fn watching_has_its_label_and_an_announcement_opens_a_clean_session() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Listening));
    state.apply(&line(1, Role::User, "old question"));
    let changes = state.apply(&SessionEvent::Phase(Phase::Watching));
    assert!(changes.phase && changes.tray());
    assert_eq!(phase_label(&state.phase, false), "Agent notifications on");
    assert!(!state.phase.is_active(), "watching is not a session");
    let changes = state.apply(&SessionEvent::Phase(Phase::Connecting));
    assert!(changes.content);
    assert_eq!(state.user_line, "");
  }

  #[test]
  fn watch_follows_the_session_and_flags_the_tray() {
    let mut state = AppState::new();
    assert!(!state.watching());
    let changes = state.apply(&SessionEvent::Watch(true));
    assert!(!changes.phase && changes.tray() && !changes.content);
    assert!(state.watching());
    let changes = state.apply(&SessionEvent::Watch(true));
    assert_eq!(changes, Changes::default(), "the same value changes nothing");
    let changes = state.apply(&SessionEvent::Watch(false));
    assert!(!changes.phase && changes.tray());
    assert!(!state.watching());
  }

  #[test]
  fn switching_profiles_removes_the_old_float_and_alert_state() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Listening));
    state.apply(&SessionEvent::Muted(true));
    state.apply(&alert(1, None));
    state.switch_profile(true);
    assert_eq!(state.phase, Phase::Idle);
    assert!(state.watch && !state.muted);
    assert!(state.notification(1).is_none());
  }

  fn alert(id: u64, agent: Option<&str>) -> SessionEvent {
    SessionEvent::AgentNotification(AgentNotification {
      id,
      agent: agent.map(str::to_owned),
      title: "Studio".to_owned(),
      body: format!("Build {id} finished."),
    })
  }

  #[test]
  fn alerts_replace_only_the_same_agent_and_reject_old_clicks() {
    let mut state = AppState::new();
    state.apply(&alert(1, Some("first")));
    state.apply(&alert(2, Some("second")));
    assert_eq!(state.open_update(1).unwrap().body, "Build 1 finished.");
    assert!(state.open_update(1).is_some());
    assert_eq!(state.unread_count(), 1);
    let changes = state.apply(&alert(3, Some("first")));
    assert!(changes.tray() && !changes.phase);
    assert!(state.open_update(1).is_none());
    assert_eq!(state.unread_count(), 2);
    state.apply(&alert(4, Some("first")));
    assert!(state.notification(3).is_none());
    assert_eq!(state.unread_count(), 2);
    assert_eq!(state.mark_all_read(), Some(2));
  }

  #[test]
  fn chat_reads_all_alerts_without_disabling_banner_actions() {
    let mut state = AppState::new();
    state.apply(&alert(1, Some("first")));
    state.apply(&alert(2, None));
    state.apply(&alert(3, None));
    assert!(state.open_update(1).is_some());
    assert_eq!(state.notification(2).unwrap().body, "Build 2 finished.");
    assert_eq!(state.unread_count(), 2);
    assert_eq!(state.mark_all_read(), Some(2));
    assert_eq!(state.unread_count(), 0);
    assert_eq!(state.mark_all_read(), None);
    assert_eq!(state.open_update(3).unwrap().body, "Build 3 finished.");
    assert_eq!(state.unread_count(), 0);
  }

  #[test]
  fn only_reset_clears_alerts_and_the_pending_chat_jump() {
    let mut state = AppState::new();
    state.apply(&alert(2, Some("first")));
    state.apply(&alert(3, Some("second")));
    state.apply(&SessionEvent::Watch(true));
    state.apply(&SessionEvent::Watch(false));
    state.apply(&SessionEvent::Phase(Phase::Listening));
    assert!(state.open_update(3).is_some());
    state.chat_target = Some(3);
    assert_eq!(state.unread_count(), 1);
    assert!(state.apply(&SessionEvent::NotificationsCleared).tray());
    assert!(state.notification(2).is_none());
    assert!(state.open_update(3).is_none());
    assert!(state.chat_target.is_none());
    assert_eq!(state.unread_count(), 0);
  }

  #[test]
  fn unread_alerts_and_banner_actions_extend_to_the_chat_limit() {
    let mut state = AppState::new();
    for id in 0..=u64::try_from(CHAT_LINES).unwrap() {
      state.apply(&alert(id, None));
    }
    assert_eq!(state.unread_count(), CHAT_LINES);
    assert!(state.open_update(0).is_none());
    assert!(state.open_update(1).is_some());
    assert_eq!(state.mark_all_read(), Some(2));
  }

  #[test]
  fn the_panel_shows_what_has_been_heard_and_follows_the_voice() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Speaking));
    // The session reports nothing heard before the text arrives.
    state.apply(&SessionEvent::Spoken { line: 4, chars: 0 });
    state.apply(&line(
      4,
      Role::Assistant,
      "Three agents finished. One is still working on the parser.",
    ));
    assert_eq!(state.assistant_tail(), "", "no words before they are spoken");
    let changes = state.apply(&SessionEvent::Spoken { line: 4, chars: 22 });
    assert!(changes.content);
    assert_eq!(state.assistant_tail(), "Three agents finished.");
    state.apply(&SessionEvent::Spoken { line: 4, chars: 59 });
    assert_eq!(
      state.assistant_line,
      "Three agents finished. One is still working on the parser."
    );
    assert_eq!(
      state.assistant_tail(),
      "Three agents finished. One is still working on the parser."
    );
    // A line the audio cannot follow shows whole.
    state.apply(&line(5, Role::Assistant, "Typed answer."));
    assert_eq!(state.assistant_tail(), "Typed answer.");
  }

  #[test]
  fn a_long_answer_keeps_its_end_from_a_word_boundary() {
    assert_eq!(tail("short", 10), "short");
    assert_eq!(tail("one two three four", 10), "...three four");
    assert_eq!(tail("one two three four", 9), "...four");
    assert_eq!(tail("ünïcödé wörds äre fine", 12), "...äre fine");
    assert!(tail(&"word ".repeat(100), ASSISTANT_TAIL).chars().count() <= ASSISTANT_TAIL + 3);
  }

  #[test]
  fn the_time_open_reads_minutes_then_hours() {
    let open = |seconds| open_label(Duration::from_secs(seconds));
    assert_eq!(open(0), "0:00");
    assert_eq!(open(59), "0:59");
    assert_eq!(open(60), "1:00");
    assert_eq!(open(599), "9:59");
    assert_eq!(open(600), "10:00");
    assert_eq!(open(3599), "59:59");
    assert_eq!(open(3600), "1:00:00");
    assert_eq!(open(36_061), "10:01:01");
    assert_eq!(open_label(Duration::from_millis(59_999)), "0:59");
  }

  #[test]
  fn the_cost_reads_dollars_and_cents() {
    assert_eq!(cost_label(0.0), "$0.00");
    assert_eq!(cost_label(0.004), "$0.00");
    assert_eq!(cost_label(0.42), "$0.42");
    assert_eq!(cost_label(9.99), "$9.99");
    assert_eq!(cost_label(9.996), "$10.00");
    assert_eq!(cost_label(10.0), "$10.00");
    assert_eq!(cost_label(-0.5), "$0.00");
  }

  #[test]
  fn the_context_rounds_to_thousands_and_marks_the_estimate() {
    assert_eq!(context_label(0, None), "0");
    assert_eq!(context_label(999, None), "999");
    assert_eq!(context_label(1_000, None), "1k");
    assert_eq!(context_label(12_499, None), "12k");
    assert_eq!(context_label(12_500, None), "13k");
    assert_eq!(context_label(299_999, None), "300k");
    assert_eq!(context_label(999, Some(300_000)), "999/300k");
    assert_eq!(context_label(1_000, Some(300_000)), "1k/300k");
    assert_eq!(context_label(12_499, Some(300_000)), "12k/300k");
    assert_eq!(context_label(299_999, Some(300_000)), "300k/300k");
    assert_eq!(context_label(u32::MAX, None), "4294967k");
  }

  fn usage(seconds: u64, cost: Option<f64>, chars: Option<u32>) -> SessionEvent {
    SessionEvent::Usage(Usage {
      open: Duration::from_secs(seconds),
      connected: Duration::from_secs(seconds),
      cost_usd: cost,
      context_chars: chars,
      context_window: None,
      resting: false,
    })
  }

  #[test]
  fn the_meter_shows_only_what_is_known_and_goes_with_the_conversation() {
    let mut state = AppState::new();
    // Nothing before a conversation, even if a report arrives.
    state.apply(&usage(5, Some(0.1), Some(800)));
    assert_eq!(state.meter(), None);
    state.apply(&SessionEvent::Phase(Phase::Connecting));
    assert_eq!(state.meter(), None);
    state.apply(&SessionEvent::Phase(Phase::Listening));
    let changes = state.apply(&usage(65, None, Some(12_400)));
    assert!(changes.content && !changes.tray());
    assert_eq!(
      state.meter(),
      Some(Meter {
        connected: "1:05".to_owned(),
        cost: None,
        context: Some("12k".to_owned()),
        limited: false,
        paused: false,
      })
    );
    // The same report again changes nothing.
    assert_eq!(state.apply(&usage(65, None, Some(12_400))), Changes::default());
    state.apply(&SessionEvent::Usage(Usage {
      open: Duration::from_secs(66),
      connected: Duration::from_secs(60),
      cost_usd: Some(0.42),
      context_chars: None,
      context_window: Some(300_000),
      resting: true,
    }));
    let meter = state.meter().expect("a meter while open");
    assert_eq!(
      (meter.cost.as_deref(), meter.context, meter.paused),
      (Some("$0.42"), None, true)
    );
    // The time shown is the connected time, which a rest leaves behind the time open.
    assert_eq!(meter.connected, "1:00");
    // A reconnect keeps the numbers; the end takes them away.
    state.apply(&SessionEvent::Phase(Phase::Reconnecting));
    assert!(state.meter().is_some());
    // No connection is up while it reconnects, so the meter is paused whatever the report says.
    state.apply(&usage(67, Some(0.42), None));
    assert!(state.meter().is_some_and(|meter| meter.paused));
    let changes = state.apply(&SessionEvent::Phase(Phase::Idle));
    assert!(changes.content);
    assert_eq!(state.meter(), None);
    // A late report after the end shows nothing, and a new conversation starts from its own values.
    state.apply(&usage(67, Some(0.43), None));
    state.apply(&SessionEvent::Phase(Phase::Connecting));
    assert_eq!(state.meter(), None);
    state.apply(&usage(1, Some(0.0), None));
    assert_eq!(
      state.meter().map(|meter| (meter.connected, meter.cost)),
      Some(("0:01".to_owned(), Some("$0.00".to_owned())))
    );
  }

  #[test]
  fn an_error_ends_the_meter() {
    let mut state = AppState::new();
    state.apply(&SessionEvent::Phase(Phase::Listening));
    state.apply(&usage(3, Some(0.01), Some(10)));
    state.apply(&SessionEvent::Phase(Phase::Error("dropped".to_owned())));
    assert_eq!(state.meter(), None);
  }
}
