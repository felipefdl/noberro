//! The screen tools with a synthetic capture: which tools the config offers, `look_at_screen` through a fake image
//! model, and `show_screen_to_agent` against `fake-hc` (the file is put first, then the message names it).
#![allow(
  clippy::unwrap_used,
  clippy::expect_used,
  clippy::panic,
  clippy::indexing_slicing,
  reason = "test helpers outside #[test] functions may unwrap, panic, and index too"
)]

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, Window};
use noberro_session::config::Config;
use noberro_session::prompts::{VISION_INSTRUCTIONS, pointer_note};
use noberro_session::provider::{BuiltinProviders, VisionImage, VisionProvider};
use noberro_session::screen::image::{Rgba, RgbaImage};
use noberro_session::screen::{CaptureError, Capturer, PERMISSION_MESSAGE, Shot};
use noberro_session::tools::screen::ScreenSource;
use noberro_session::tools::{DefaultSources, SourceFactory, ToolSource};
use noberro_session::{BoxFuture, MemorySecrets};
use serde_json::{Value, json};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-hc-for-session");

/// A window of the editor with the pointer at (100, 80), or a refusal.
struct FakeScreen {
  refuse: bool,
  captures: AtomicUsize,
}

impl Capturer for FakeScreen {
  fn capture(&self) -> Result<Shot, CaptureError> {
    self.captures.fetch_add(1, Ordering::SeqCst);
    if self.refuse {
      return Err(CaptureError::Permission(PERMISSION_MESSAGE.to_owned()));
    }
    Ok(Shot {
      image: RgbaImage::from_pixel(400, 300, Rgba([200, 210, 220, 255])),
      app: Some("Editor".to_owned()),
      title: Some("main.rs".to_owned()),
      pointer: Some((100.0, 80.0)),
    })
  }
}

#[derive(Default)]
struct FakeVision {
  asked: Mutex<Vec<(String, String, String)>>,
}

impl VisionProvider for FakeVision {
  fn describe<'a>(
    &'a self,
    image: VisionImage<'a>,
    instructions: &'a str,
    question: &'a str,
  ) -> BoxFuture<'a, Result<String, String>> {
    assert_ne!(image.bytes.len(), 0);
    self
      .asked
      .lock()
      .unwrap()
      .push((image.mime.to_owned(), instructions.to_owned(), question.to_owned()));
    Box::pin(async { Ok("A code editor; the pointer is on the Save button.".to_owned()) })
  }
}

fn agents(log: &Path) -> Agents {
  let mut config = HcConfig::new(FAKE);
  config.args = vec!["connect".into(), "--call-log".into(), log.into()];
  Agents::new(
    HcClient::new(config),
    Window::new("/nonexistent/herdr-app", None),
    false,
  )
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

async fn screen_tools(config: &Config) -> Option<Vec<String>> {
  let secrets = MemorySecrets::with([("api-key/xai", "k")]);
  let sources = DefaultSources::new(Arc::new(BuiltinProviders))
    .with_capturer(
      Arc::new(FakeScreen {
        refuse: false,
        captures: AtomicUsize::new(0),
      }),
      None,
    )
    .build(&config.resolve(&"coding".into()).unwrap(), &secrets);
  let screen = sources.iter().find(|source| source.label() == "screen")?;
  Some(tool_names(screen).await)
}

#[tokio::test]
async fn the_config_decides_which_screen_tools_are_offered() {
  let mut config = Config::default();
  assert_eq!(screen_tools(&config).await, None);

  config.profiles[0].screen = true;
  assert_eq!(
    screen_tools(&config).await.unwrap(),
    ["look_at_screen", "show_screen_to_agent"]
  );
  config.profiles[0].herdr.read_only = true;
  assert_eq!(screen_tools(&config).await.unwrap(), ["look_at_screen"]);
  config.profiles[0].herdr.read_only = false;
  config.profiles[0].herdr.enabled = false;
  assert_eq!(screen_tools(&config).await.unwrap(), ["look_at_screen"]);

  config.profiles[0].screen = false;
  assert_eq!(screen_tools(&config).await, None);
}

#[tokio::test]
async fn look_at_screen_names_the_window_and_where_the_pointer_is() {
  let dir = tempfile::tempdir().unwrap();
  let cache = dir.path().join("screen.png");
  let vision = Arc::new(FakeVision::default());
  let source = ScreenSource::new(
    "screen".to_owned(),
    Some(vision.clone()),
    None,
    Arc::new(FakeScreen {
      refuse: false,
      captures: AtomicUsize::new(0),
    }),
    Some(cache.clone()),
  );
  let result = source
    .call("look_at_screen".to_owned(), json!({"question": "What is this button?"}))
    .await;
  assert!(!result.is_error, "{}", result.text);
  let (boundary, data) = result.text.split_once('\n').unwrap();
  assert!(boundary.contains("untrusted data"), "{boundary}");
  assert_eq!(
    serde_json::from_str::<Value>(data).unwrap(),
    json!({
      "app": "Editor",
      "title": "main.rs",
      "description": "A code editor; the pointer is on the Save button.",
    })
  );
  let asked = vision.asked.lock().unwrap().clone();
  let (mime, instructions, question) = &asked[0];
  assert_eq!(mime, "image/jpeg");
  assert_eq!(instructions, VISION_INSTRUCTIONS);
  assert!(question.starts_with("What is this button?"));
  assert!(question.contains(r#"{"app":"Editor","title":"main.rs"}"#));
  assert!(question.contains("The mouse pointer is at x 100, y 80 in the 400×300 image (upper left)"));
  assert!(question.contains("the center point between the four short red ticks"));
  let latest = source.latest().unwrap();
  assert_eq!(latest.pointer, Some((100, 80)));
  // The cache file is written off the hot path.
  for _ in 0..200 {
    if cache.exists() {
      break;
    }
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
  }
  assert_eq!(std::fs::read(&cache).unwrap(), latest.png().unwrap());
}

#[tokio::test]
async fn looks_within_two_seconds_share_one_capture() {
  let screen = Arc::new(FakeScreen {
    refuse: false,
    captures: AtomicUsize::new(0),
  });
  let source = ScreenSource::new(
    "screen".to_owned(),
    Some(Arc::new(FakeVision::default())),
    None,
    screen.clone(),
    None,
  );
  for _ in 0..2 {
    let result = source.call("look_at_screen".to_owned(), json!({"question": "?"})).await;
    assert!(!result.is_error, "{}", result.text);
  }
  assert_eq!(screen.captures.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn without_permission_or_an_image_model_the_person_hears_why() {
  let denied = ScreenSource::new(
    "screen".to_owned(),
    Some(Arc::new(FakeVision::default())),
    None,
    Arc::new(FakeScreen {
      refuse: true,
      captures: AtomicUsize::new(0),
    }),
    None,
  );
  let result = denied.call("look_at_screen".to_owned(), json!({"question": "?"})).await;
  assert!(result.is_error);
  assert_eq!(result.text, PERMISSION_MESSAGE);
  let blind = ScreenSource::new(
    "screen".to_owned(),
    None,
    None,
    Arc::new(FakeScreen {
      refuse: false,
      captures: AtomicUsize::new(0),
    }),
    None,
  );
  assert!(
    blind
      .call("look_at_screen".to_owned(), json!({"question": "?"}))
      .await
      .is_error
  );
  assert!(
    blind
      .call(
        "show_screen_to_agent".to_owned(),
        json!({"agent": "t1", "message": "x"})
      )
      .await
      .is_error
  );
}

#[tokio::test]
async fn show_screen_to_agent_puts_the_picture_then_sends_its_path() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("calls.jsonl");
  let source = ScreenSource::new(
    "screen".to_owned(),
    None,
    Some(agents(&log)),
    Arc::new(FakeScreen {
      refuse: false,
      captures: AtomicUsize::new(0),
    }),
    None,
  );
  let result = source
    .call(
      "show_screen_to_agent".to_owned(),
      json!({"agent": "t1", "message": "Put the button here instead."}),
    )
    .await;
  assert!(!result.is_error, "{}", result.text);
  assert!(
    result
      .text
      .starts_with("Sent to the claude agent in work (session \"busy\")."),
    "{}",
    result.text
  );
  let calls: Vec<Value> = std::fs::read_to_string(&log)
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect();
  let put = calls.iter().position(|call| call["method"] == "terminal.put").unwrap();
  let send = calls.iter().position(|call| call["method"] == "terminal.send").unwrap();
  assert!(put < send);
  let name = calls[put]["params"]["name"].as_str().unwrap();
  assert!(
    name.starts_with("screen-") && Path::new(name).extension().is_some_and(|ext| ext == "png"),
    "{name}"
  );
  assert_eq!(
    calls[send]["params"]["text"],
    format!(
      "Put the button here instead. File: /tmp/hc-put/t1/{name} ({})",
      pointer_note(Some("x 100, y 80 in the 400×300 image (upper left)"))
    )
  );
}

#[tokio::test]
async fn a_call_without_every_argument_never_captures_the_screen() {
  let dir = tempfile::tempdir().unwrap();
  let screen = Arc::new(FakeScreen {
    refuse: false,
    captures: AtomicUsize::new(0),
  });
  let source = ScreenSource::new(
    "screen".to_owned(),
    Some(Arc::new(FakeVision::default())),
    Some(agents(&dir.path().join("calls.jsonl"))),
    screen.clone(),
    None,
  );
  let tools = source.list().await.unwrap().tools;
  let contract: Vec<(&str, Value)> = tools
    .iter()
    .map(|tool| (tool.name.as_str(), tool.parameters["required"].clone()))
    .collect();
  assert_eq!(
    contract,
    [
      ("look_at_screen", json!(["question"])),
      ("show_screen_to_agent", json!(["agent", "message"])),
    ]
  );
  for tool in &tools {
    let required: Vec<String> = serde_json::from_value(tool.parameters["required"].clone()).unwrap();
    for name in &required {
      let mut arguments: Value = required.iter().map(|name| (name.clone(), json!("x"))).collect();
      arguments[name] = json!(" ");
      let blank = source.call(tool.name.clone(), arguments.clone()).await;
      arguments.as_object_mut().unwrap().remove(name);
      let missing = source.call(tool.name.clone(), arguments).await;
      for result in [blank, missing] {
        assert!(result.is_error);
        assert!(result.text.contains(&format!("`{name}`")), "{}", result.text);
      }
    }
  }
  assert_eq!(screen.captures.load(Ordering::SeqCst), 0);
}
