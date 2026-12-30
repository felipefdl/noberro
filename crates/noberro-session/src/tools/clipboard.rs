//! The clipboard tool: `copy_to_clipboard` puts text the model wrote on the person's clipboard, for them to paste.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use super::{CallResult, Listing, SourceTool, ToolSource, WatchReply};
use crate::prompts;
use crate::util::BoxFuture;

/// Puts text on the clipboard.
pub const COPY_TO_CLIPBOARD: &str = "copy_to_clipboard";

/// Plain text clipboard access. Blocking.
pub trait Clipboard: Send + Sync {
  /// Read plain text, if present and accessible.
  fn get_text(&self) -> Option<String>;
  /// Replaces what the clipboard holds with `text`.
  fn set_text(&self, text: &str) -> Result<(), String>;
}

/// The system clipboard. Its connection is opened on first use and kept: on Linux the text stays on the clipboard
/// only while its owner lives.
#[derive(Default)]
pub struct SystemClipboard {
  clipboard: Mutex<Option<arboard::Clipboard>>,
}

impl Clipboard for SystemClipboard {
  fn get_text(&self) -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
  }

  fn set_text(&self, text: &str) -> Result<(), String> {
    let mut slot = self.clipboard.lock().unwrap_or_else(PoisonError::into_inner);
    let mut clipboard = match slot.take() {
      Some(clipboard) => clipboard,
      None => arboard::Clipboard::new().map_err(|error| error.to_string())?,
    };
    let set = clipboard.set_text(text).map_err(|error| error.to_string());
    *slot = Some(clipboard);
    drop(slot);
    set
  }
}

/// The clipboard tool over one clipboard.
pub struct ClipboardSource {
  clipboard: Arc<dyn Clipboard>,
}

impl ClipboardSource {
  /// The tool over `clipboard`.
  pub fn new(clipboard: Arc<dyn Clipboard>) -> Self {
    Self { clipboard }
  }

  /// Puts `text` on the clipboard, on a blocking thread.
  async fn copy(&self, arguments: &Value) -> CallResult {
    let Some(text) = arguments
      .get("text")
      .and_then(Value::as_str)
      .filter(|text| !text.trim().is_empty())
    else {
      return CallResult::error(prompts::COPY_TO_CLIPBOARD_EMPTY);
    };
    let chars = text.chars().count();
    let clipboard = self.clipboard.clone();
    let text = text.to_owned();
    match tokio::task::spawn_blocking(move || clipboard.set_text(&text)).await {
      Ok(Ok(())) => CallResult::text(prompts::copied(chars)),
      Ok(Err(error)) => CallResult::error(format!("Could not put the text on the clipboard: {error}")),
      Err(error) => CallResult::error(format!("Could not put the text on the clipboard: {error}")),
    }
  }
}

impl ToolSource for ClipboardSource {
  fn key(&self) -> &'static str {
    "clipboard"
  }

  fn label(&self) -> &'static str {
    "clipboard"
  }

  fn prefixed(&self) -> bool {
    false
  }

  fn list(&self) -> BoxFuture<'_, Result<Listing, String>> {
    let tools = vec![SourceTool {
      read_only: None,
      destructive: None,
      name: COPY_TO_CLIPBOARD.to_owned(),
      description: prompts::COPY_TO_CLIPBOARD_DESCRIPTION.to_owned(),
      parameters: json!({
        "type": "object",
        "properties": {
          "text": {
            "type": "string",
            "description": "The complete text to paste."
          }
        },
        "required": ["text"],
        "additionalProperties": false
      }),
    }];
    Box::pin(std::future::ready(Ok(Listing {
      tools,
      instructions: None,
    })))
  }

  fn call(&self, tool: String, arguments: Value) -> BoxFuture<'_, CallResult> {
    Box::pin(async move {
      if tool == COPY_TO_CLIPBOARD {
        self.copy(&arguments).await
      } else {
        CallResult::error(format!("There is no tool named {tool}."))
      }
    })
  }

  fn watches(&self) -> bool {
    false
  }

  fn watch(&self, _cursor: Option<String>, _wait: Duration) -> BoxFuture<'_, Result<WatchReply, String>> {
    Box::pin(std::future::ready(Err("the clipboard tool does not watch".to_owned())))
  }

  fn close(&self) -> BoxFuture<'_, ()> {
    Box::pin(std::future::ready(()))
  }
}
