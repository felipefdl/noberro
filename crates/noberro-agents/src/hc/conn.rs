//! One `hc connect` child: requests go to its stdin and answers come from its stdout, one JSON message per line.

use std::ffi::OsString;
use std::io;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;

/// How long to wait for the last stderr line after stdout closes.
const STDERR_GRACE: Duration = Duration::from_secs(1);

/// A JSON-RPC answer to one request.
#[derive(Debug, Deserialize)]
pub(super) struct Response {
  #[serde(default)]
  id: Value,
  #[serde(default)]
  pub result: Option<Value>,
  #[serde(default)]
  pub error: Option<RpcError>,
}

/// A JSON-RPC error object; herdr-core puts its stable kind in `data.kind`.
#[derive(Debug, Deserialize)]
pub(super) struct RpcError {
  pub message: String,
  #[serde(default)]
  pub data: Option<RpcErrorData>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RpcErrorData {
  #[serde(default)]
  pub kind: Option<String>,
}

pub(super) struct Conn {
  child: Child,
  stdin: ChildStdin,
  stdout: Lines<BufReader<ChildStdout>>,
  stderr: Option<JoinHandle<Option<String>>>,
}

impl Conn {
  pub(super) fn spawn(program: &OsString, args: &[OsString]) -> io::Result<Self> {
    let mut child = Command::new(program)
      .args(args)
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .kill_on_drop(true)
      .spawn()?;
    let stdin = child.stdin.take().ok_or_else(|| io::Error::other("no stdin pipe"))?;
    let stdout = child.stdout.take().ok_or_else(|| io::Error::other("no stdout pipe"))?;
    let stderr = child.stderr.take().map(|stderr| tokio::spawn(drain_stderr(stderr)));
    tracing::debug!(pid = child.id(), "started hc connect");
    Ok(Self {
      child,
      stdin,
      stdout: BufReader::new(stdout).lines(),
      stderr,
    })
  }

  /// False once the child has exited.
  pub(super) fn is_alive(&mut self) -> bool {
    matches!(self.child.try_wait(), Ok(None))
  }

  /// Writes one request line.
  pub(super) async fn send(&mut self, line: &[u8]) -> io::Result<()> {
    self.stdin.write_all(line).await?;
    self.stdin.write_all(b"\n").await?;
    self.stdin.flush().await
  }

  /// Reads lines until the answer to `id`. Notifications, answers to other ids, and lines that are not JSON-RPC
  /// answers are skipped. `None` when stdout closes first.
  pub(super) async fn receive(&mut self, id: u64) -> io::Result<Option<Response>> {
    while let Some(line) = self.stdout.next_line().await? {
      match serde_json::from_str::<Response>(&line) {
        Ok(response) if response.id.as_u64() == Some(id) => return Ok(Some(response)),
        Ok(_) => tracing::debug!("skipped a message from hc connect that answers no pending request"),
        Err(error) => tracing::warn!(%error, "skipped a line from hc connect that is not JSON-RPC"),
      }
    }
    Ok(None)
  }

  /// Why the child went away: its last stderr line, else how it exited.
  pub(super) async fn exit_reason(mut self) -> String {
    let line = match self.stderr.take() {
      Some(task) => tokio::time::timeout(STDERR_GRACE, task)
        .await
        .ok()
        .and_then(Result::ok)
        .flatten(),
      None => None,
    };
    if let Some(line) = line {
      return line;
    }
    match tokio::time::timeout(STDERR_GRACE, self.child.wait()).await {
      Ok(Ok(status)) => format!("hc connect exited ({status})"),
      _ => "hc connect closed its output".to_owned(),
    }
  }
}

/// Logs what `hc connect` writes to stderr and keeps the last non-blank line.
async fn drain_stderr(stderr: tokio::process::ChildStderr) -> Option<String> {
  let mut lines = BufReader::new(stderr).lines();
  let mut last = None;
  while let Ok(Some(line)) = lines.next_line().await {
    let line = line.trim();
    if !line.is_empty() {
      tracing::warn!(target: "hc", "{line}");
      last = Some(readable(line));
    }
  }
  last
}

/// hc writes its errors to stderr as `{"error": {"kind", "message", "hint"}}`; the message is the readable part.
fn readable(line: &str) -> String {
  #[derive(Deserialize)]
  struct Line {
    error: RpcError,
  }
  serde_json::from_str::<Line>(line).map_or_else(|_| line.to_owned(), |parsed| parsed.error.message)
}
