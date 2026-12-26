//! The transcript people see. Only the host saves it, never the audio, prompts, tool arguments or tool results.
//! A single writer takes the newest snapshot after each completed line. Slow disks cannot stall the audio path.

use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jiff::ZonedDateTime;
use tokio::sync::{mpsc, oneshot, watch};

use super::TranscriptLine;
use super::memory::Memory;

/// Maximum UTF-8 bytes in a typed request.
pub const CHAT_TEXT_BYTES: usize = 8_192;
/// Recent transcript lines kept by the host and each viewer.
pub const CHAT_LINES: usize = 200;
// Even if every byte needs a six-byte JSON escape, the line must fit in one 64 KiB frame.
const LINE_BYTES: usize = 10_000;

/// The current conversation on this computer, independent of audio and of any one viewer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatState {
  /// In chronological order. A streaming reply keeps its position and id.
  pub lines: Vec<Arc<TranscriptLine>>,
  /// The host is answering a typed request.
  pub busy: bool,
  /// A failed request or a problem saving the conversation.
  pub error: Option<String>,
}

pub(super) struct History {
  state: watch::Sender<ChatState>,
  path: Option<Arc<PathBuf>>,
  writer: Option<mpsc::Sender<Write>>,
}

enum Write {
  Save,
  Flush(oneshot::Sender<()>),
}

impl History {
  pub(super) fn new(path: Option<PathBuf>) -> (Self, watch::Receiver<ChatState>) {
    let (state, receiver) = watch::channel(ChatState::default());
    let path = path.map(Arc::new);
    let writer = path.as_ref().map(|path| {
      let (tx, rx) = mpsc::channel(1);
      tokio::spawn(write_changes(path.clone(), state.clone(), rx));
      tx
    });
    (Self { state, path, writer }, receiver)
  }

  /// Load before processing the first command. The next id follows the newest line, including after a restart.
  pub(super) async fn restore(&self, memory: &mut Memory) -> u64 {
    let Some(path) = self.path.clone() else {
      return 0;
    };
    let (lines, modified) = match tokio::task::spawn_blocking(move || load(&path)).await {
      Ok(Ok(saved)) => saved,
      Ok(Err(error)) if error.kind() == io::ErrorKind::NotFound => return 0,
      _ => {
        self.status(
          false,
          Some("Couldn't read the saved conversation on this computer.".to_owned()),
        );
        return 0;
      }
    };
    let Some(last) = lines.last() else {
      return 0;
    };
    let last_id = last.id;
    memory.restore(&lines, modified);
    self
      .state
      .send_modify(|state| state.lines = lines.into_iter().map(Arc::new).collect());
    last_id
  }

  pub(super) fn record(&self, line: &TranscriptLine) {
    let text = if line.text.len() > LINE_BYTES {
      let mut text = line
        .text
        .get(..line.text.floor_char_boundary(LINE_BYTES - 3))
        .unwrap_or_default()
        .to_owned();
      text.push_str("...");
      text
    } else {
      line.text.clone()
    };
    let entry = Arc::new(TranscriptLine { text, ..*line });
    self.state.send_modify(|state| {
      // A voice reply can arrive before the words that prompted it. IDs follow conversation order.
      let at = state.lines.partition_point(|old| old.id < line.id);
      if let Some(previous) = state.lines.get_mut(at).filter(|old| old.id == line.id) {
        *previous = entry;
      } else {
        state.lines.insert(at, entry);
        if state.lines.len() > CHAT_LINES {
          state.lines.remove(0);
        }
      }
    });
    if line.is_final {
      self.save();
    }
  }

  pub(super) fn status(&self, busy: bool, error: Option<String>) {
    self.state.send_modify(|state| {
      state.busy = busy;
      state.error = error;
    });
  }

  pub(super) fn clear(&self) {
    self.state.send_replace(ChatState::default());
    self.save();
  }

  fn save(&self) {
    if let Some(writer) = &self.writer {
      // A queued save already covers this change: the writer reads the snapshot after dequeueing.
      let _ = writer.try_send(Write::Save);
    }
  }

  pub(super) async fn flush(&self) {
    if let Some(writer) = &self.writer {
      let (ack, done) = oneshot::channel();
      if writer.send(Write::Flush(ack)).await.is_ok() {
        let _ = done.await;
      }
    }
  }
}

async fn write_changes(path: Arc<PathBuf>, state: watch::Sender<ChatState>, mut rx: mpsc::Receiver<Write>) {
  while let Some(change) = rx.recv().await {
    match change {
      Write::Flush(ack) => {
        let _ = ack.send(());
      }
      Write::Save => {
        let path = path.clone();
        let lines = state.borrow().lines.clone();
        let result = tokio::task::spawn_blocking(move || save(&path, &lines)).await;
        if !matches!(result, Ok(Ok(()))) {
          state.send_modify(|chat| chat.error = Some("Couldn't save the conversation on this computer.".to_owned()));
        }
      }
    }
  }
}

fn load(path: &Path) -> io::Result<(Vec<TranscriptLine>, ZonedDateTime)> {
  let file = std::fs::File::open(path)?;
  let metadata = file.metadata()?;
  if metadata.len() > 13_000_000 {
    return Err(io::ErrorKind::InvalidData.into());
  }
  let lines: Vec<TranscriptLine> = serde_json::from_reader(io::BufReader::new(file))?;
  let mut previous = 0;
  if lines.len() > CHAT_LINES
    || lines.iter().any(|line| {
      let last = std::mem::replace(&mut previous, line.id);
      !line.is_final || line.id <= last || line.id == u64::MAX || line.text.len() > LINE_BYTES
    })
  {
    return Err(io::ErrorKind::InvalidData.into());
  }
  let modified = ZonedDateTime::try_from(metadata.modified()?).map_err(io::Error::other)?;
  Ok((lines, modified))
}

fn save(path: &Path, lines: &[Arc<TranscriptLine>]) -> io::Result<()> {
  let dir = path
    .parent()
    .filter(|dir| !dir.as_os_str().is_empty())
    .unwrap_or_else(|| Path::new("."));
  std::fs::create_dir_all(dir)?;
  let mut file = tempfile::NamedTempFile::new_in(dir)?;
  let mut output = BufWriter::new(file.as_file_mut());
  let completed: Vec<_> = lines.iter().filter(|line| line.is_final).map(Arc::as_ref).collect();
  serde_json::to_writer(&mut output, &completed)?;
  output.flush()?;
  drop(output);
  file.as_file().sync_all()?;
  file.persist(path).map_err(|error| error.error)?;
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::Role;

  fn line(id: u64, role: Role, text: &str, is_final: bool) -> TranscriptLine {
    TranscriptLine {
      id,
      role,
      text: text.to_owned(),
      is_final,
    }
  }

  #[tokio::test]
  async fn restart_restores_both_sides_for_the_next_turn_and_reset_cannot_resurrect_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conversation.json");
    let (history, view) = History::new(Some(path.clone()));
    history.record(&line(1, Role::User, "Check the build.", true));
    history.record(&line(2, Role::Assistant, "The", false));
    let mut other = view.clone();
    other.borrow_and_update();
    history.record(&line(2, Role::Assistant, "The build passed.", true));
    other.changed().await.unwrap();
    assert_eq!(other.borrow().lines.len(), 2);
    assert_eq!(other.borrow().lines.last().unwrap().text, "The build passed.");
    history.record(&line(3, Role::Assistant, "unfinished", false));
    history.flush().await;
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt as _;
      assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    let (restored, chat) = History::new(Some(path.clone()));
    let mut memory = Memory::default();
    assert_eq!(restored.restore(&mut memory).await, 2);
    assert_eq!(chat.borrow().lines.len(), 2);
    let prompt = memory.prompt_sections().unwrap();
    assert!(prompt.contains("Check the build.") && prompt.contains("The build passed."));
    restored.record(&line(3, Role::User, "Read the log.", true));
    restored.clear();
    restored.flush().await;
    assert_eq!(*chat.borrow(), ChatState::default());
    assert_eq!(load(&path).unwrap().0, Vec::<TranscriptLine>::new());
  }

  #[tokio::test]
  async fn an_old_file_restores_chat_lines_but_not_prompt_context() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conversation.json");
    let lines = [Arc::new(line(7, Role::User, "Check xvan.", true))];
    save(&path, &lines).unwrap();
    let week_ago = std::time::SystemTime::now() - std::time::Duration::from_hours(7 * 24);
    std::fs::File::options()
      .write(true)
      .open(&path)
      .unwrap()
      .set_modified(week_ago)
      .unwrap();
    let (history, chat) = History::new(Some(path));
    let mut memory = Memory::default();
    assert_eq!(history.restore(&mut memory).await, 7);
    assert_eq!(chat.borrow().lines, lines);
    assert!(memory.prompt_sections().is_none());
  }

  #[tokio::test]
  async fn a_late_final_replaces_its_partial_line_and_the_oldest_turns_roll_off() {
    let (history, view) = History::new(None);
    history.record(&line(1, Role::Assistant, "Partial", false));
    history.record(&line(2, Role::User, "Wait.", true));
    history.record(&line(1, Role::Assistant, "Done.", true));
    assert_eq!(view.borrow().lines.first().unwrap().text, "Done.");
    for id in 3..=201 {
      history.record(&line(id, Role::User, "Continue.", true));
    }
    assert_eq!(view.borrow().lines.len(), CHAT_LINES);
    assert_eq!(view.borrow().lines.first().unwrap().id, 2);
    history.record(&line(202, Role::Assistant, &"界".repeat(4_000), true));
    let last = view.borrow().lines.last().unwrap().clone();
    assert!(last.text.len() <= LINE_BYTES && last.text.ends_with("..."));
  }
}
