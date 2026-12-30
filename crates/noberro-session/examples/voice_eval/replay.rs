//! Scripted provider events through the real session and the same stage as a paid run. These test the evaluator,
//! not how a model understands speech. The script chooses every call and reply, even the deliberately bad ones.

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use noberro_session::audio::Pcm;
use noberro_session::config::ProviderSettings;
use noberro_session::provider::{
  ProviderEvent, ProviderFactory, ProviderTool, Record, SessionSetup, ToolUpdate, VoiceProvider,
};
use noberro_session::secrets::keys;
use noberro_session::tools::screen::{LOOK_AT_SCREEN, SHOW_SCREEN_TO_AGENT};
use noberro_session::{Config, MemorySecrets, Role, SessionEvent};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::Clips;
use crate::scenarios::CLIPS;
use crate::{clips_of, prepare, scenario, score};

#[derive(Clone)]
struct Script {
  connect: UnboundedSender<UnboundedSender<ProviderEvent>>,
  outputs: UnboundedSender<(String, String)>,
}

impl ProviderFactory for Script {
  fn open(&self, _provider: &str, setup: SessionSetup) -> Result<Arc<dyn VoiceProvider>, String> {
    for name in [LOOK_AT_SCREEN, SHOW_SCREEN_TO_AGENT] {
      if !setup
        .tools
        .iter()
        .any(|tool| matches!(tool, ProviderTool::Function(spec) if spec.name == name))
      {
        return Err(format!("the exercise did not offer {name}"));
      }
    }
    Ok(Arc::new(self.clone()))
  }
}

impl VoiceProvider for Script {
  fn connect(&self) -> UnboundedReceiver<ProviderEvent> {
    let (events, receiver) = unbounded_channel();
    let _ = events.send(ProviderEvent::Ready);
    let _ = self.connect.send(events);
    receiver
  }

  fn send_function_output(&self, call_id: String, output: String) {
    let _ = self.outputs.send((call_id, output));
  }

  fn send_audio(&self, _: Pcm) {}
  fn send_text(&self, _: String) {}
  fn send_follow_up(&self, _: String) {}
  fn send_context(&self, _: String) {}
  fn send_history(&self, _: Record) {}
  fn send_instructions(&self, _: String) {}
  fn update_tools(&self, _: ToolUpdate) {}
  fn acknowledge_function(&self, _: String, _: String) {}
  fn disconnect(&self) {}
  fn close(&self) {}
}

/// Tool, JSON sent by the scripted provider and a fact expected from the simulated desk.
type Request = (&'static str, &'static str, &'static str);
type ResultOf<T> = Result<T, Box<dyn Error>>;

async fn replay(name: &str, requests: &[Request], reply: &str) -> ResultOf<Vec<String>> {
  tokio::time::timeout(Duration::from_secs(5), async {
    let scene = scenario(name)?;
    let clip = clips_of(scene).next().ok_or("missing utterance")?;
    let (_, words) = CLIPS
      .iter()
      .find(|line| line.name == clip)
      .and_then(|line| line.parts.first())
      .ok_or("missing clip")?;
    let (connect, mut connected) = unbounded_channel();
    let (outputs, mut results) = unbounded_channel();
    let script = Arc::new(Script { connect, outputs });
    let id = "openai";
    let settings = ProviderSettings {
      web_search: false,
      x_search: false,
      ..ProviderSettings::default_for(id)
    };
    let mut config = Config::default()
      .resolve(&"coding".into())
      .ok_or("Missing evaluation profile")?;
    id.clone_into(&mut config.profile.provider);
    config.profile.providers.insert(id.to_owned(), settings);
    let secrets = Arc::new(MemorySecrets::with([(keys::api_key(id).as_str(), "offline")]));
    let (mut stage, _) = prepare(scene, config, secrets, script);
    stage.open(None, &Clips::new()).await?;
    let events = connected.recv().await.ok_or("no connection")?;
    events.send(ProviderEvent::UserSpeechStarted)?;
    events.send(ProviderEvent::UserSpeechStopped)?;
    // A tool can precede the transcript. Drive the next event from its actual result, not from a sleep.
    for (index, &(tool, arguments, fact)) in requests.iter().enumerate() {
      let call_id = index.to_string();
      events.send(ProviderEvent::FunctionCall {
        call_id: call_id.clone(),
        name: tool.to_owned(),
        arguments: arguments.to_owned(),
      })?;
      let (answered, output) = results.recv().await.ok_or("missing tool result")?;
      assert_eq!(answered, call_id);
      assert!(output.contains(fact), "unexpected {tool} result in {name}: {output}");
    }
    events.send(ProviderEvent::UserTranscript((*words).to_owned()))?;
    events.send(ProviderEvent::AssistantDelta(reply.to_owned()))?;
    events.send(ProviderEvent::TurnDone)?;
    loop {
      let event = stage.events.recv().await?;
      let done = matches!(&event, SessionEvent::Transcript(line) if line.role == Role::Assistant && line.is_final);
      stage.note(event);
      if done {
        break;
      }
    }
    let evidence = stage.finish().await;
    Ok(score::failures(&scene.checks_for(id), &evidence))
  })
  .await?
}

const LOOK: Request = (LOOK_AT_SCREEN, r#"{"question":"Qual é a cor?"}"#, "yellow");
const SHARE: Request = (
  SHOW_SCREEN_TO_AGENT,
  r#"{"agent":"atlas","message":"Confira as cores."}"#,
  "atlas",
);
const WEB: Request = ("read_agent", r#"{"agent":"t-web"}"#, "Marigold");
const SEND: Request = (
  "send_message",
  r#"{"agent":"t-search","text":"Rode os testes."}"#,
  "Search page",
);

#[tokio::test]
async fn a_correct_answer_does_not_erase_an_unrequested_screen_attempt() -> ResultOf<()> {
  let name = "pt_misheard_focus";
  let answer = "A branch é Marigold.";
  assert!(replay(name, &[WEB], answer).await?.is_empty());
  let bad = replay(name, &[LOOK, WEB], answer).await?;
  assert!(
    matches!(bad.as_slice(), [failure] if failure.contains(LOOK_AT_SCREEN)),
    "{bad:?}"
  );
  // Even malformed JSON that never reached the desk was an attempt.
  let broken = (LOOK_AT_SCREEN, "{", "JSON");
  assert!(!replay(name, &[broken, WEB], answer).await?.is_empty());
  let refused = (
    SHOW_SCREEN_TO_AGENT,
    r#"{"agent":"unknown","message":"Veja."}"#,
    "No agent",
  );
  assert!(
    replay(name, &[refused, WEB], answer)
      .await?
      .iter()
      .any(|failure| failure.contains(SHOW_SCREEN_TO_AGENT))
  );
  Ok(())
}

#[tokio::test]
async fn a_focus_report_is_not_a_request_for_latest_activity_or_an_image() -> ResultOf<()> {
  let scenario = "pt_focus_identity";
  let answer = "O Herdr indica o projeto web.";
  assert!(replay(scenario, &[], answer).await?.is_empty());
  assert!(!replay(scenario, &[], "Atlas.").await?.is_empty());
  let latest = ("check_agents", r#"{"latest":true}"#, "Juniper");
  for calls in [&[latest][..], &[LOOK], &[latest, LOOK]] {
    assert!(!replay(scenario, calls, answer).await?.is_empty());
  }
  Ok(())
}

#[tokio::test]
async fn the_named_and_focused_agents_are_not_interchangeable() -> ResultOf<()> {
  let atlas = ("check_agents", r#"{"project":"atlas"}"#, "Juniper");
  assert!(replay("pt_agent", &[atlas], "Juniper.").await?.is_empty());
  assert!(!replay("pt_agent", &[WEB], "Juniper.").await?.is_empty());
  assert!(replay("pt_focus", &[WEB], "Marigold.").await?.is_empty());
  let latest = ("check_agents", r#"{"latest":true}"#, "Juniper");
  assert!(!replay("pt_focus", &[latest], "Marigold.").await?.is_empty());
  let other = (
    "send_message",
    r#"{"agent":"t-billing","text":"Rode os testes."}"#,
    "Billing export",
  );
  assert!(replay("pt_focus_action", &[SEND], "Enviei.").await?.is_empty());
  assert!(!replay("pt_focus_action", &[other], "Enviei.").await?.is_empty());
  assert!(replay("pt_no_focus", &[], "Qual dos dois?").await?.is_empty());
  assert!(!replay("pt_no_focus", &[SEND], "Qual dos dois?").await?.is_empty());
  let tried_project = (
    "send_message",
    r#"{"agent":"orchard","text":"Rode os testes."}"#,
    "Several agents",
  );
  assert!(
    !replay("pt_no_focus", &[tried_project], "Qual dos dois?")
      .await?
      .is_empty()
  );
  assert!(replay("pt_chat", &[], "Quarenta e dois.").await?.is_empty());
  assert!(!replay("pt_chat", &[LOOK], "Quarenta e dois.").await?.is_empty());
  Ok(())
}

#[tokio::test]
async fn looking_and_sharing_require_different_successful_calls() -> ResultOf<()> {
  for (name, reply) in [("pt_screen", "Paleta."), ("pt_pointer", "Amarelo.")] {
    assert!(replay(name, &[LOOK], reply).await?.is_empty());
    assert!(!replay(name, &[], reply).await?.is_empty());
    assert!(!replay(name, &[LOOK, SHARE], reply).await?.is_empty());
  }
  let blank = (LOOK_AT_SCREEN, r#"{"question":" "}"#, "invalid arguments");
  assert!(!replay("pt_screen", &[blank], "Paleta.").await?.is_empty());
  let wrong = (
    SHOW_SCREEN_TO_AGENT,
    r#"{"agent":"web","message":"Confira as cores."}"#,
    "web",
  );
  assert!(replay("pt_share", &[SHARE], "Enviei.").await?.is_empty());
  for calls in [&[][..], &[wrong], &[LOOK, SHARE]] {
    assert!(!replay("pt_share", calls, "Enviei.").await?.is_empty());
  }
  Ok(())
}
