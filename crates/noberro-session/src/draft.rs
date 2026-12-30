//! The live draft. Only an agent write creates an undo point. A person's edit or undo makes even a correctly
//! guessed revision unusable until the model has seen the new text.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::prompts::{READ_DRAFT, READ_DRAFT_DESCRIPTION, WRITE_DRAFT, WRITE_DRAFT_DESCRIPTION};
use crate::tools::{CallResult, Listing, SourceFactory, SourceTool, ToolSource, WatchReply};
use crate::writer::Command;
use crate::{BoxFuture, ResolvedProfile, Secrets, WriterState};

/// Who changed the draft most recently.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Author {
  /// A person typed or undid an agent write.
  #[default]
  Person,
  /// The agent replaced the draft.
  Agent,
}

#[derive(Default)]
pub struct Draft {
  text: String,
  revision: u64,
  author: Author,
  previous: Option<String>,
  redo: bool,
  // Revision zero is the empty draft the model starts with.
  shown: u64,
}

impl Draft {
  pub(crate) fn publish(&self, state: &mut WriterState) -> bool {
    if self.revision == state.draft.revision {
      return false;
    }
    state.draft.text.clone_from(&self.text);
    state.draft.revision = self.revision;
    state.draft.author = self.author;
    state.can_undo = self.previous.is_some() && !self.redo;
    state.can_redo = self.redo;
    true
  }

  pub(crate) fn call(&mut self, replacement: Option<Replacement>) -> CallResult {
    let Some(Replacement { revision, text }) = replacement else {
      let (revision, text) = self.read();
      return CallResult::text(json!({"revision": revision, "text": text}).to_string());
    };
    match self.write(revision, text) {
      Ok(next) => CallResult::text(json!({"revision": next}).to_string()),
      Err((current, draft)) => CallResult::error(json!({"revision": current, "text": draft}).to_string()),
    }
  }

  pub(crate) fn read(&mut self) -> (u64, &str) {
    self.shown = self.revision;
    (self.revision, &self.text)
  }

  /// A refusal shows the current draft, just like a read. A successful write shows the new revision.
  pub(crate) fn write(&mut self, revision: u64, text: String) -> Result<u64, (u64, &str)> {
    if revision != self.revision || revision != self.shown {
      return Err(self.read());
    }
    self.agent_write(text);
    Ok(self.revision)
  }

  pub(crate) fn agent_write(&mut self, text: String) {
    let previous = self.replace(text, Author::Agent);
    self.previous = Some(previous);
    self.redo = false;
    self.shown = self.revision;
  }

  pub(crate) fn edit(&mut self, text: String) {
    self.replace(text, Author::Person);
  }

  pub(crate) fn undo(&mut self) {
    if let Some(previous) = self.previous.take() {
      self.previous = Some(self.replace(previous, Author::Person));
      self.redo = !self.redo;
    }
  }

  const fn replace(&mut self, text: String, author: Author) -> String {
    self.author = author;
    self.revision += 1;
    std::mem::replace(&mut self.text, text)
  }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replacement {
  revision: u64,
  text: String,
}

/// Both the editor and the tools submit changes to the writer in order. The source must not keep a dropped
/// writer handle alive.
#[derive(Clone)]
pub struct DraftTools(pub(crate) mpsc::WeakUnboundedSender<Command>, pub(crate) u64);

impl SourceFactory for DraftTools {
  fn build(&self, _: &ResolvedProfile, _: &dyn Secrets) -> Vec<Arc<dyn ToolSource>> {
    vec![Arc::new(self.clone())]
  }
}

impl ToolSource for DraftTools {
  fn key(&self) -> &'static str {
    "draft"
  }

  fn label(&self) -> &'static str {
    "Draft"
  }

  fn prefixed(&self) -> bool {
    false
  }

  fn list(&self) -> BoxFuture<'_, Result<Listing, String>> {
    Box::pin(async {
      Ok(Listing {
        tools: vec![
          SourceTool {
            read_only: None,
            destructive: None,
            name: READ_DRAFT.to_owned(),
            description: READ_DRAFT_DESCRIPTION.to_owned(),
            parameters: json!({"type":"object", "properties":{}, "additionalProperties":false}),
          },
          SourceTool {
            read_only: None,
            destructive: None,
            name: WRITE_DRAFT.to_owned(),
            description: WRITE_DRAFT_DESCRIPTION.to_owned(),
            parameters: json!({
              "type":"object",
              "properties":{
                "revision":{"type":"integer", "minimum":0, "description":"The revision you last saw."},
                "text":{"type":"string", "description":"The entire replacement draft."}
              },
              "required":["revision","text"],
              "additionalProperties":false
            }),
          },
        ],
        instructions: None,
      })
    })
  }

  fn call(&self, tool: String, arguments: Value) -> BoxFuture<'_, CallResult> {
    Box::pin(async move {
      let replacement = match tool.as_str() {
        READ_DRAFT => None,
        WRITE_DRAFT => match serde_json::from_value(arguments) {
          Ok(value) => Some(value),
          Err(error) => return CallResult::error(error.to_string()),
        },
        _ => return CallResult::error(format!("unknown tool {tool}.")),
      };
      let Some(commands) = self.0.upgrade() else {
        return CallResult::error("The writer closed.");
      };
      let (reply, result) = oneshot::channel();
      let _ = commands.send(Command::Tool(self.1, replacement, reply));
      drop(commands);
      result.await.unwrap_or_else(|_| CallResult::error("The writer closed."))
    })
  }

  fn changes(&self, tool: &str) -> bool {
    tool == WRITE_DRAFT
  }

  fn watches(&self) -> bool {
    false
  }

  fn watch(&self, _: Option<String>, _: Duration) -> BoxFuture<'_, Result<WatchReply, String>> {
    Box::pin(std::future::ready(Err("Drafts have no watch.".to_owned())))
  }

  fn close(&self) -> BoxFuture<'_, ()> {
    Box::pin(std::future::ready(()))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_empty_draft_and_the_agents_own_writes_need_no_read() {
    let mut draft = Draft::default();
    let revision = draft.write(0, "First".to_owned()).unwrap();
    assert_eq!(draft.write(revision, "Second".to_owned()), Ok(2));
    assert_eq!(draft.author, Author::Agent);
    assert_eq!(draft.read(), (2, "Second"));
  }

  #[test]
  fn an_edit_blocks_a_guessed_revision_and_the_refusal_shows_the_new_text() {
    let mut draft = Draft::default();
    draft.edit("My words".to_owned());
    assert_eq!(draft.revision, 1);
    assert_eq!(draft.write(1, "Guessed".to_owned()), Err((1, "My words")));
    assert_eq!(draft.write(1, "My words revised".to_owned()), Ok(2));
    draft.edit("Changed".to_owned());
    assert_eq!(draft.write(2, "Stale".to_owned()), Err((3, "Changed")));
    assert_eq!(draft.author, Author::Person);
  }

  #[test]
  fn undo_and_redo_restore_typed_text_and_require_a_fresh_read() {
    let mut draft = Draft::default();
    draft.edit("Original".to_owned());
    draft.read();
    draft.write(1, "Second".to_owned()).unwrap();
    draft.edit("Second, with my edits".to_owned());
    draft.undo();
    let mut state = WriterState::default();
    draft.publish(&mut state);
    assert!(state.can_redo && !state.can_undo);
    assert_eq!(state.draft.author, Author::Person);
    assert_eq!(draft.write(4, "Guessed".to_owned()), Err((4, "Original")));
    draft.undo();
    draft.publish(&mut state);
    assert!(state.can_undo && !state.can_redo);
    assert_eq!(draft.write(5, "Guessed".to_owned()), Err((5, "Second, with my edits")));
  }

  #[test]
  fn new_agent_write_clears_redo() {
    let mut draft = Draft::default();
    draft.write(0, "First".to_owned()).unwrap();
    draft.undo();
    draft.read();
    draft.write(2, "Second".to_owned()).unwrap();
    let mut state = WriterState::default();
    draft.publish(&mut state);
    assert!(state.can_undo && !state.can_redo);
    draft.undo();
    assert_eq!(draft.read(), (4, ""));
    draft.undo();
    assert_eq!(draft.read(), (5, "Second"));
  }
}
