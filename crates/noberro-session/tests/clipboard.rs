//! `copy_to_clipboard` over a fake clipboard: never the person's real one.
#![allow(
  clippy::unwrap_used,
  clippy::expect_used,
  reason = "test helpers outside #[test] functions may unwrap too"
)]

use std::sync::{Arc, Mutex};

use noberro_session::MemorySecrets;
use noberro_session::config::{Config, ResolvedProfile};
use noberro_session::provider::BuiltinProviders;
use noberro_session::tools::clipboard::Clipboard;
use noberro_session::tools::{DefaultSources, SourceFactory, ToolSource};
use serde_json::json;

/// Keeps what was copied, or refuses every copy.
#[derive(Default)]
struct FakeClipboard {
  refuse: bool,
  copied: Mutex<Vec<String>>,
}

impl Clipboard for FakeClipboard {
  fn get_text(&self) -> Option<String> {
    self.copied.lock().unwrap().last().cloned()
  }

  fn set_text(&self, text: &str) -> Result<(), String> {
    if self.refuse {
      return Err("no clipboard owner is reachable".to_owned());
    }
    self.copied.lock().unwrap().push(text.to_owned());
    Ok(())
  }
}

impl FakeClipboard {
  fn copied(&self) -> Vec<String> {
    self.copied.lock().unwrap().clone()
  }
}

fn base_config() -> ResolvedProfile {
  let mut config = Config::default().resolve(&"coding".into()).unwrap();
  // Never the person's real Herdr window.
  config.profile.herdr.previews = false;
  config
}

/// The clipboard source `config` builds over `clipboard`.
fn source(config: &ResolvedProfile, clipboard: &Arc<FakeClipboard>) -> Arc<dyn ToolSource> {
  let secrets = MemorySecrets::with([("api-key/xai", "k")]);
  DefaultSources::new(Arc::new(BuiltinProviders))
    .with_clipboard(clipboard.clone())
    .build(config, &secrets)
    .into_iter()
    .find(|source| source.label() == "clipboard")
    .expect("the clipboard source is always built")
}

async fn tool_names(source: &Arc<dyn ToolSource>) -> Vec<String> {
  source
    .list()
    .await
    .unwrap()
    .tools
    .into_iter()
    .map(|tool| tool.name)
    .collect()
}

#[tokio::test]
async fn the_clipboard_tool_is_always_offered() {
  let clipboard = Arc::new(FakeClipboard::default());
  assert_eq!(
    tool_names(&source(&base_config(), &clipboard)).await,
    ["copy_to_clipboard"]
  );
  let mut bare = base_config();
  bare.profile.herdr.enabled = false;
  bare.profile.screen = false;
  assert_eq!(tool_names(&source(&bare, &clipboard)).await, ["copy_to_clipboard"]);
}

#[tokio::test]
async fn a_copy_puts_exactly_the_text_on_the_clipboard() {
  let clipboard = Arc::new(FakeClipboard::default());
  let source = source(&base_config(), &clipboard);
  let text = "Olá, Zé!\n\n- revisar o código\n- rodar os testes ✓\n";
  let result = source.call("copy_to_clipboard".to_owned(), json!({"text": text})).await;
  assert!(!result.is_error, "{}", result.text);
  assert!(
    result.text.contains("(49 characters) is on the clipboard"),
    "{}",
    result.text
  );
  assert!(result.text.contains("do not read it out"), "{}", result.text);
  assert_eq!(clipboard.copied(), [text]);
}

#[tokio::test]
async fn empty_text_is_an_error_and_copies_nothing() {
  let clipboard = Arc::new(FakeClipboard::default());
  let source = source(&base_config(), &clipboard);
  for arguments in [json!({"text": ""}), json!({"text": " \n\t"}), json!({})] {
    let result = source.call("copy_to_clipboard".to_owned(), arguments).await;
    assert!(result.is_error, "{}", result.text);
  }
  assert_eq!(clipboard.copied(), Vec::<String>::new());
}

#[tokio::test]
async fn a_failing_clipboard_is_an_error_result() {
  let clipboard = Arc::new(FakeClipboard {
    refuse: true,
    ..FakeClipboard::default()
  });
  let result = source(&base_config(), &clipboard)
    .call("copy_to_clipboard".to_owned(), json!({"text": "a note"}))
    .await;
  assert!(result.is_error);
  assert_eq!(
    result.text,
    "Could not put the text on the clipboard: no clipboard owner is reachable"
  );
}
