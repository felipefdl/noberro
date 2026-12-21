use std::collections::BTreeMap;

use tokio::sync::oneshot;

use super::*;
use crate::config::Speed;
use crate::provider::{Delegation, FunctionSpec};

type Exchange = (Value, oneshot::Sender<Result<Vec<u8>, String>>);

fn setup() -> SessionSetup {
  SessionSetup {
    api_key: String::new(),
    model: "voice-model".to_owned(),
    voice: "voice".to_owned(),
    instructions: "Chat with memory".to_owned(),
    language_hint: None,
    reasoning: true,
    tools: vec![
      ProviderTool::Function(FunctionSpec {
        name: "read_agent".to_owned(),
        description: "Read an agent.".to_owned(),
        parameters: json!({"type": "object", "properties": {"agent": {"type": "string"}}}),
      }),
      ProviderTool::WebSearch,
      ProviderTool::RemoteMcp {
        label: "docs".to_owned(),
        url: "https://docs.example.com/mcp".to_owned(),
        headers: BTreeMap::from([("X-Team".to_owned(), "blue".to_owned())]),
      },
      ProviderTool::XSearch,
    ],
    speed: Speed::NORMAL,
    delegation: None,
  }
}

fn fake(api: Api, setup: SessionSetup) -> (Chat, mpsc::UnboundedReceiver<Exchange>) {
  let (sent, received) = mpsc::unbounded_channel();
  let chat = Chat::with_post(api, setup, move |body| {
    let (answer, reply) = oneshot::channel();
    sent.send((serde_json::from_slice(&body).unwrap(), answer)).unwrap();
    Box::pin(async move { reply.await.unwrap() })
  });
  (chat, received)
}

fn response(output: Value) -> Vec<u8> {
  let mut body = json!({"status": "completed"});
  body["output"] = output;
  serde_json::to_vec(&body).unwrap()
}

fn call(id: &str) -> Value {
  json!({"type": "function_call", "call_id": id, "name": "read_agent", "arguments": "{}"})
}

fn message(text: &str) -> Value {
  json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]})
}

#[tokio::test]
async fn chat_uses_the_text_model_and_offered_tools_without_voice_or_storage() {
  for (api, reasoning) in [(Api::Xai, false), (Api::Xai, true), (Api::OpenAi, true)] {
    let (chat, mut requests) = fake(api, SessionSetup { reasoning, ..setup() });
    let mut events = chat.connect();
    assert_eq!(events.recv().await, Some(ProviderEvent::Ready));
    chat.send_text("What's left?".to_owned());
    let (body, reply) = requests.recv().await.unwrap();
    assert_eq!(body["store"], false);
    assert!(body.get("audio").is_none());
    assert!(body.get("voice").is_none());
    assert_eq!(body["instructions"], "Chat with memory");
    assert_eq!(body["reasoning"]["effort"], "high");
    assert_eq!(body["input"][0]["role"], "user");
    assert_eq!(body["input"][0]["content"][0]["text"], "What's left?");
    let tools = body["tools"].as_array().unwrap();
    assert_eq!(tools[0]["parameters"]["properties"]["agent"]["type"], "string");
    assert_eq!(tools[1]["type"], "web_search");
    assert_eq!(tools[2]["server_label"], "docs");
    assert_eq!(tools[2]["headers"]["X-Team"], "blue");
    match api {
      Api::Xai => {
        assert_eq!(body["model"], xai::TEXT_MODEL);
        assert_eq!(tools[3]["type"], "x_search");
      }
      Api::OpenAi => {
        assert_eq!(body["model"], openai::TEXT_MODEL);
        assert_eq!(tools[0]["strict"], false);
        assert_eq!(tools[2]["require_approval"], "never");
        assert!(!tools.iter().any(|tool| tool["type"] == "x_search"));
      }
    }
    reply
      .send(Ok(response(json!([{"type": "web_search_call"}, message("Done.")]))))
      .unwrap();
    for event in [
      ProviderEvent::HostedTool("web_search".to_owned()),
      ProviderEvent::HostedToolDone("web_search".to_owned()),
      ProviderEvent::AssistantDelta("Done.".to_owned()),
      ProviderEvent::TurnDone,
    ] {
      assert_eq!(events.recv().await, Some(event));
    }
  }
}

#[tokio::test]
async fn parallel_calls_continue_once_with_all_results_and_the_updated_prompt() {
  let setup = SessionSetup {
    delegation: Some(Delegation {
      backend_model: "configured-backend".to_owned(),
      voice_instructions: "Voice only".to_owned(),
    }),
    ..setup()
  };
  let (chat, mut requests) = fake(Api::OpenAi, setup);
  let mut events = chat.connect();
  chat.send_context("In front: Studio".to_owned());
  chat.send_text("Check both.".to_owned());
  assert_eq!(events.recv().await, Some(ProviderEvent::Ready));
  let (first, reply) = requests.recv().await.unwrap();
  assert_eq!(first["model"], "configured-backend");
  assert!(first["instructions"].as_str().unwrap().contains("In front: Studio"));
  let reasoning = json!({"type": "reasoning", "encrypted_content": "opaque"});
  let output = json!([reasoning, message("Checking."), call("a"), call("b")]);
  reply.send(Ok(response(output.clone()))).unwrap();
  for id in ["a", "b"] {
    assert_eq!(
      events.recv().await,
      Some(ProviderEvent::FunctionCall {
        call_id: id.to_owned(),
        name: "read_agent".to_owned(),
        arguments: "{}".to_owned(),
      })
    );
  }
  chat.send_function_output("b".to_owned(), "waiting".to_owned());
  chat.send_function_output("b".to_owned(), "duplicate".to_owned());
  chat.update_tools(ToolUpdate {
    tools: vec![ProviderTool::WebSearch],
    instructions: "Changed".to_owned(),
    voice_instructions: None,
  });
  chat.send_context("In front: Website".to_owned());
  chat.send_function_output("a".to_owned(), "finished".to_owned());
  let (next, reply) = requests.recv().await.unwrap();
  let instructions = next["instructions"].as_str().unwrap();
  assert!(instructions.starts_with("Changed"));
  assert!(instructions.contains("In front: Website"));
  assert!(!instructions.contains("Studio"));
  assert_eq!(next["tools"], json!([{"type": "web_search"}]));
  assert!(next.get("previous_response_id").is_none());
  let mut expected = first["input"].as_array().unwrap().clone();
  expected.extend(output.as_array().unwrap().iter().cloned());
  expected.push(json!({"type": "function_call_output", "call_id": "b", "output": "waiting"}));
  expected.push(json!({"type": "function_call_output", "call_id": "a", "output": "finished"}));
  assert_eq!(next["input"], Value::Array(expected));
  reply.send(Ok(response(json!([message("One is waiting.")])))).unwrap();
  assert_eq!(
    events.recv().await,
    Some(ProviderEvent::AssistantDelta("One is waiting.".to_owned()))
  );
  assert_eq!(events.recv().await, Some(ProviderEvent::TurnDone));
  chat.close();
  assert_eq!(events.recv().await, Some(ProviderEvent::Closed(None)));
  assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn repeated_call_ids_never_rerun_a_tool() {
  let (chat, mut requests) = fake(Api::Xai, setup());
  let mut events = chat.connect();
  chat.send_text("Check.".to_owned());
  assert_eq!(events.recv().await, Some(ProviderEvent::Ready));
  let (_, reply) = requests.recv().await.unwrap();
  reply.send(Ok(response(json!([call("a")])))).unwrap();
  assert!(matches!(events.recv().await, Some(ProviderEvent::FunctionCall { .. })));
  chat.send_function_output("a".to_owned(), "done".to_owned());
  let (_, reply) = requests.recv().await.unwrap();
  reply.send(Ok(response(json!([call("b"), call("a")])))).unwrap();
  assert!(matches!(events.recv().await, Some(ProviderEvent::Closed(Some(_)))));
  assert_eq!(events.recv().await, None);
}

#[tokio::test]
async fn a_failed_reply_closes_without_retrying_or_echoing_the_body() {
  for result in [
    Err("Request timed out.".to_owned()),
    Ok(br#"{"status":"failed","error":{"message":"private text"},"output":[]}"#.to_vec()),
    Ok(
      br#"{"status":"incomplete","output":[{"type":"function_call","call_id":"x","name":"send","arguments":"{}"}]}"#
        .to_vec(),
    ),
    Ok(response(json!([call("a"), call("a")]))),
    Ok(response(json!([]))),
    Ok(b"private text".to_vec()),
  ] {
    let (chat, mut requests) = fake(Api::Xai, setup());
    let mut events = chat.connect();
    chat.send_text("Check.".to_owned());
    assert_eq!(events.recv().await, Some(ProviderEvent::Ready));
    let (_, reply) = requests.recv().await.unwrap();
    reply.send(result).unwrap();
    let Some(ProviderEvent::Closed(Some(error))) = events.recv().await else {
      panic!("expected a terminal error");
    };
    assert!(!error.contains("private text"));
    assert_eq!(events.recv().await, None);
    assert!(requests.try_recv().is_err());
  }
}

#[tokio::test]
async fn closing_aborts_the_http_request_before_it_can_dispatch_tools() {
  let (chat, mut requests) = fake(Api::Xai, setup());
  let mut events = chat.connect();
  chat.send_text("Check.".to_owned());
  assert_eq!(events.recv().await, Some(ProviderEvent::Ready));
  let (_, reply) = requests.recv().await.unwrap();
  chat.close();
  assert_eq!(events.recv().await, Some(ProviderEvent::Closed(None)));
  assert!(reply.is_closed());
}
