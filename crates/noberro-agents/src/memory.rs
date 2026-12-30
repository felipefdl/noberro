//! What `check_agents` has reported and which agents the person asked to ignore, kept in one small JSON file.
//!
//! Keys are `<core id>/<address>`, so two cores never collide. Losing the file only means the next check reports
//! every agent again.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// An agent's place in its work: the turn and the state word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
  /// The agent turn.
  pub turn: u64,
  /// The state word.
  pub state: String,
}

/// How long an agent stays ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "until", rename_all = "snake_case")]
pub enum Ignore {
  /// Until its turn or state differs from this mark.
  ItChanges {
    /// The mark when it was ignored.
    turn: u64,
    /// The state when it was ignored.
    state: String,
  },
  /// Until it is shown again or its terminal ends.
  Forever,
}

/// The remembered state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
  /// What was last reported per agent.
  #[serde(default)]
  pub seen: BTreeMap<String, Mark>,
  /// Agents hidden from `check_agents`.
  #[serde(default)]
  pub ignored: BTreeMap<String, Ignore>,
}

impl Memory {
  /// The key for `address` on the core `core_id`.
  pub fn key(core_id: &str, address: &str) -> String {
    format!("{core_id}/{address}")
  }

  /// Whether the agent at `key`, now at `mark`, is ignored. An ignore until it changes ends here once it changed.
  pub fn is_ignored(&mut self, key: &str, mark: &Mark) -> bool {
    match self.ignored.get(key) {
      Some(Ignore::Forever) => true,
      Some(Ignore::ItChanges { turn, state }) if *turn == mark.turn && *state == mark.state => true,
      Some(Ignore::ItChanges { .. }) => {
        self.ignored.remove(key);
        false
      }
      None => false,
    }
  }

  /// Whether the agent at `key`, now at `mark`, is ignored, without ending an ignore that has run out.
  pub fn hides(&self, key: &str, mark: &Mark) -> bool {
    match self.ignored.get(key) {
      Some(Ignore::Forever) => true,
      Some(Ignore::ItChanges { turn, state }) => *turn == mark.turn && *state == mark.state,
      None => false,
    }
  }

  /// Forgets every terminal of `core_id` that is not in `live` (keys).
  pub fn prune(&mut self, core_id: &str, live: &HashSet<String>) {
    let prefix = format!("{core_id}/");
    let gone = |key: &String| key.starts_with(&prefix) && !live.contains(key);
    self.seen.retain(|key, _| !gone(key));
    self.ignored.retain(|key, _| !gone(key));
  }
}

/// The file that holds the [`Memory`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryFile {
  path: PathBuf,
}

impl MemoryFile {
  /// The memory at `path`.
  pub fn new(path: impl Into<PathBuf>) -> Self {
    Self { path: path.into() }
  }

  /// `noberro/state.json` in the per-user state folder, else the local data folder, else the temporary folder.
  pub fn default_location() -> Self {
    let base = dirs::state_dir()
      .or_else(dirs::data_local_dir)
      .unwrap_or_else(std::env::temp_dir);
    Self::new(base.join("noberro").join("state.json"))
  }

  /// Keep the direct MCP file untouched. A validated profile id selects a sibling file.
  #[must_use]
  pub fn for_profile(&self, id: &str) -> Self {
    Self::new(self.path.with_file_name(format!("state-{id}.json")))
  }

  /// Where it lives.
  pub fn path(&self) -> &Path {
    &self.path
  }

  /// The memory as stored; empty when the file is missing or unreadable.
  pub fn load(&self) -> Memory {
    match fs::read(&self.path) {
      Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
        tracing::warn!(file = %self.path.display(), %error, "starting over: the state file is not valid");
        Memory::default()
      }),
      Err(error) if error.kind() == io::ErrorKind::NotFound => Memory::default(),
      Err(error) => {
        tracing::warn!(file = %self.path.display(), %error, "starting over: cannot read the state file");
        Memory::default()
      }
    }
  }

  /// Writes `memory` atomically.
  pub fn save(&self, memory: &Memory) -> io::Result<()> {
    let folder = self
      .path
      .parent()
      .filter(|folder| !folder.as_os_str().is_empty())
      .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(&serde_json::to_vec_pretty(memory).map_err(io::Error::other)?)?;
    file.as_file().sync_all()?;
    file.persist(&self.path).map_err(|error| error.error)?;
    Ok(())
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
  fn an_ignore_until_change_ends_when_the_mark_moves() {
    let mut memory = Memory::default();
    memory.ignored.insert(
      "c/t1".into(),
      Ignore::ItChanges {
        turn: 3,
        state: "done".into(),
      },
    );
    assert!(memory.is_ignored("c/t1", &mark(3, "done")));
    assert!(!memory.is_ignored("c/t1", &mark(4, "working")));
    assert!(memory.ignored.is_empty());
    assert!(!memory.is_ignored("c/t1", &mark(3, "done")));
  }

  #[test]
  fn forever_holds_until_pruned_and_pruning_touches_only_its_core() {
    let mut memory = Memory::default();
    memory.ignored.insert("c/t1".into(), Ignore::Forever);
    memory.seen.insert("c/t2".into(), mark(1, "done"));
    memory.seen.insert("other/t2".into(), mark(1, "done"));
    assert!(memory.is_ignored("c/t1", &mark(9, "working")));
    memory.prune("c", &HashSet::from(["c/t1".to_owned()]));
    assert!(memory.ignored.contains_key("c/t1"));
    assert!(!memory.seen.contains_key("c/t2"));
    assert!(memory.seen.contains_key("other/t2"));
  }

  #[test]
  fn the_file_round_trips_and_a_bad_file_starts_over() {
    let dir = tempfile::tempdir().unwrap();
    let file = MemoryFile::new(dir.path().join("x").join("state.json"));
    assert_eq!(file.load(), Memory::default());
    let mut memory = Memory::default();
    memory.seen.insert("c/t1".into(), mark(2, "done"));
    memory.ignored.insert("c/t2".into(), Ignore::Forever);
    file.save(&memory).unwrap();
    assert_eq!(file.load(), memory);
    let first = file.for_profile("coding");
    let second = file.for_profile("studio");
    assert_eq!(first.load(), Memory::default());
    first.save(&memory).unwrap();
    assert_eq!(second.load(), Memory::default());
    file.save(&Memory::default()).unwrap();
    assert_eq!(first.load(), memory);
    fs::write(file.path(), "not json").unwrap();
    assert_eq!(file.load(), Memory::default());
  }
}
