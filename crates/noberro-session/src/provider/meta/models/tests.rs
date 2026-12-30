use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use super::*;
use crate::prompts;

/// A local server that takes one request, answers it with `head` and `body`, and returns the request's head and JSON.
async fn answering(head: String, body: String) -> (String, JoinHandle<(String, Value)>) {
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let base = format!("http://{}", listener.local_addr().unwrap());
  let request = tokio::spawn(async move {
    let (mut socket, _) = listener.accept().await.unwrap();
    let mut received = Vec::new();
    let request = loop {
      assert_ne!(socket.read_buf(&mut received).await.unwrap(), 0, "the request was cut");
      let text = String::from_utf8_lossy(&received);
      if let Some((head, sent)) = text.split_once("\r\n\r\n")
        && let Ok(sent) = serde_json::from_str(sent)
      {
        break (head.to_ascii_lowercase(), sent);
      }
    };
    let answer = format!("HTTP/1.1 {head}\r\nconnection: close\r\n\r\n{body}");
    socket.write_all(answer.as_bytes()).await.unwrap();
    request
  });
  (base, request)
}

async fn answering_json(status: &str, body: &Value) -> (String, JoinHandle<(String, Value)>) {
  let body = body.to_string();
  answering(format!("{status}\r\ncontent-length: {}", body.len()), body).await
}

fn answer(status: &str, text: &str) -> Value {
  json!({
    "status": status,
    "output": [
      {"type": "reasoning", "id": "rs_1", "summary": []},
      {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]},
    ],
  })
}

fn text() -> MetaText {
  MetaText::new("secret-key".to_owned(), "muse-ember-1.1".to_owned())
}

#[tokio::test]
async fn a_decoded_task_asks_for_its_strict_format_without_storage() {
  let decision = r#"{"needed":true}"#;
  let (base, request) = answering_json("200 OK", &answer("completed", decision)).await;
  let given = text()
    .ask(&base, prompts::UNKEPT_PROMISE_JUDGE, "Assistant: On it.")
    .await;
  assert_eq!(given.as_deref(), Ok(decision));
  let (head, body) = request.await.unwrap();
  assert!(head.starts_with("post /responses "));
  assert!(head.contains("authorization: bearer secret-key"));
  assert_eq!(body["model"], "muse-ember-1.1");
  assert_eq!(body["store"], false);
  assert_eq!(body["instructions"], prompts::UNKEPT_PROMISE_JUDGE);
  assert_eq!(body["reasoning"], json!({"effort": "minimal"}));
  assert_eq!(body["text"]["format"]["name"], "backend_needed");
  assert_eq!(body["text"]["format"]["strict"], true);

  let prose = text_request("muse-ember-1.1", prompts::COMPACT_INSTRUCTIONS, "Log");
  assert!(prose.get("text").is_none());
}

#[tokio::test]
async fn an_image_goes_before_its_question() {
  let (base, request) = answering_json("200 OK", &answer("completed", "A terminal.")).await;
  let vision = MetaVision::new("secret-key".to_owned(), "muse-spark-1.3".to_owned());
  let image = VisionImage {
    bytes: b"png",
    mime: "image/png",
  };
  let given = vision.ask(&base, image, "Be the eyes.", "What app?").await;
  assert_eq!(given.as_deref(), Ok("A terminal."));
  let (_, body) = request.await.unwrap();
  assert_eq!(body["store"], false);
  assert_eq!(
    body["input"][0]["content"],
    json!([
      {"type": "input_image", "image_url": "data:image/png;base64,cG5n", "detail": "high"},
      {"type": "input_text", "text": "What app?"},
    ])
  );
}

#[tokio::test]
async fn a_rejection_gives_its_status_and_none_of_its_body() {
  let body = json!({"error": {"message": "secret-key cannot read: User: stop"}});
  let (base, _request) = answering_json("401 Unauthorized", &body).await;
  assert_eq!(
    text().ask(&base, prompts::COMPACT_INSTRUCTIONS, "User: stop").await,
    Err("Meta rejected the text request (HTTP 401).".to_owned())
  );
}

#[tokio::test]
async fn an_unfinished_answer_is_no_answer() {
  let (base, _request) = answering_json("200 OK", &answer("incomplete", "User asked")).await;
  assert!(text().ask(&base, prompts::COMPACT_INSTRUCTIONS, "Log").await.is_err());
}

#[tokio::test]
async fn an_oversized_answer_is_refused_before_it_is_read() {
  let head = format!("200 OK\r\ncontent-length: {}", (16 << 20) + 1);
  let (base, _request) = answering(head, String::new()).await;
  assert_eq!(
    text().ask(&base, prompts::COMPACT_INSTRUCTIONS, "Log").await,
    Err("The text response from Meta was too large.".to_owned())
  );
}
