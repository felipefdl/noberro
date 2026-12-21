//! The pool of `hc connect` children, the restart backoff, and the typed methods.

use std::ffi::OsString;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::Semaphore;
use tokio::time::Instant;

use super::conn::{Conn, Response};
use super::error::HcError;
use super::types::{
  InterruptResult, KeysParams, KeysResult, ListParams, Listing, NoParams, PutParams, PutResult, ReadParams, ReadResult,
  SendParams, SendResult, ServerStatus, TemplateInfo, TemplatesResult, Terminal, TerminalParams, WaitParams,
  WaitResult,
};

/// Answer time for calls that do not wait on a program.
const QUICK: Duration = Duration::from_secs(30);
/// A send waits for a person's unsent draft for up to 60 s before typing.
const SEND: Duration = Duration::from_secs(90);
/// Answer time for a file put beside a terminal (up to 8 MB).
const PUT: Duration = Duration::from_secs(60);
/// Largest file herdr-core takes in one put.
pub const MAX_PUT_BYTES: usize = 8 << 20;
/// Extra time on top of a wait's own timeout before the call counts as unanswered.
const WAIT_SLACK: Duration = Duration::from_secs(15);

/// How to reach herdr-core.
#[derive(Debug, Clone)]
pub struct HcConfig {
  /// The `hc` executable; a bare name is looked up on `PATH`.
  pub program: OsString,
  /// Arguments that make `program` serve the API on stdin and stdout: `connect`.
  pub args: Vec<OsString>,
  /// Most calls in flight at once; one more waits for a free slot.
  pub max_connections: usize,
  /// Most idle children kept for reuse.
  pub max_idle: usize,
  /// Wait before the first restart after a failure; it doubles with each failure in a row.
  pub backoff_base: Duration,
  /// Longest wait between restarts.
  pub backoff_max: Duration,
}

impl HcConfig {
  /// Defaults for `program`: `connect`, 16 calls at once, 4 idle children, backoff from 0.5 s up to 30 s.
  pub fn new(program: impl Into<OsString>) -> Self {
    Self {
      program: program.into(),
      args: vec!["connect".into()],
      max_connections: 16,
      max_idle: 4,
      backoff_base: Duration::from_millis(500),
      backoff_max: Duration::from_secs(30),
    }
  }
}

/// A herdr-core client. Cloning shares the pool.
#[derive(Clone)]
pub struct HcClient {
  inner: Arc<Inner>,
}

struct Inner {
  config: HcConfig,
  slots: Semaphore,
  idle: Mutex<Vec<Conn>>,
  health: Mutex<Health>,
  next_id: AtomicU64,
}

/// Failures in a row and when starting a child may be tried again.
#[derive(Default)]
struct Health {
  failures: u32,
  retry_at: Option<Instant>,
  reason: String,
}

impl HcClient {
  /// A client that starts `hc connect` children on demand.
  pub fn new(config: HcConfig) -> Self {
    let slots = Semaphore::new(config.max_connections.max(1));
    Self {
      inner: Arc::new(Inner {
        config,
        slots,
        idle: Mutex::new(Vec::new()),
        health: Mutex::new(Health::default()),
        next_id: AtomicU64::new(1),
      }),
    }
  }

  /// herdr-core's version and terminal counts.
  pub async fn server_status(&self) -> Result<ServerStatus, HcError> {
    self.call("server.status", &NoParams {}, QUICK).await
  }

  /// Live terminals, and finished ones too with `all`.
  pub async fn list(&self, all: bool) -> Result<Vec<Terminal>, HcError> {
    Ok(self.listing(all).await?.terminals)
  }

  /// Live terminals (finished ones too with `all`) and the other machines with their connection state.
  pub async fn listing(&self, all: bool) -> Result<Listing, HcError> {
    self.call("terminal.list", &ListParams { all }, QUICK).await
  }

  /// The templates, by name and description.
  pub async fn templates(&self) -> Result<Vec<TemplateInfo>, HcError> {
    let result: TemplatesResult = self.call("templates.list", &NoParams {}, QUICK).await?;
    Ok(result.templates)
  }

  /// One terminal.
  pub async fn get(&self, terminal: &str) -> Result<Terminal, HcError> {
    self.call("terminal.get", &TerminalParams { terminal }, QUICK).await
  }

  /// Types `text` and presses Enter. With `wait`, then waits up to that long for the turn it started.
  pub async fn send(&self, terminal: &str, text: &str, wait: Option<Duration>) -> Result<SendResult, HcError> {
    let params = SendParams {
      terminal,
      text,
      wait: wait.is_some(),
      timeout: wait.map(|wait| wait.as_secs_f64()),
    };
    self
      .call("terminal.send", &params, SEND + wait.unwrap_or_default())
      .await
  }

  /// Writes `bytes` to a file named `name` beside `terminal`, on its machine, for its program to read. Types nothing.
  pub async fn put(&self, terminal: &str, name: &str, bytes: &[u8]) -> Result<PutResult, HcError> {
    if bytes.len() > MAX_PUT_BYTES {
      return Err(HcError::Protocol {
        method: "terminal.put".to_owned(),
        detail: format!(
          "the file is {} bytes; herdr-core takes at most {MAX_PUT_BYTES}",
          bytes.len()
        ),
      });
    }
    let params = PutParams {
      terminal,
      name,
      data: base64::engine::general_purpose::STANDARD.encode(bytes),
    };
    self.call("terminal.put", &params, PUT).await
  }

  /// The screen plus `lines` of history.
  pub async fn read(&self, terminal: &str, lines: u32) -> Result<ReadResult, HcError> {
    self.call("terminal.read", &ReadParams { terminal, lines }, QUICK).await
  }

  /// Waits up to `timeout` until the program is not working.
  pub async fn wait(&self, terminal: &str, timeout: Duration) -> Result<WaitResult, HcError> {
    let params = WaitParams {
      terminal,
      timeout: timeout.as_secs_f64(),
    };
    self.call("terminal.wait", &params, timeout + WAIT_SLACK).await
  }

  /// Presses named keys in the program's current keyboard mode.
  pub async fn keys(&self, terminal: &str, keys: &[&str]) -> Result<(), HcError> {
    let _: KeysResult = self
      .call("terminal.keys", &KeysParams { terminal, keys }, QUICK)
      .await?;
    Ok(())
  }

  /// Presses the stop key and reports what followed.
  pub async fn interrupt(&self, terminal: &str) -> Result<InterruptResult, HcError> {
    self
      .call("terminal.interrupt", &TerminalParams { terminal }, QUICK)
      .await
  }

  /// Ends the program and returns the terminal as observed afterwards.
  pub async fn kill(&self, terminal: &str) -> Result<Terminal, HcError> {
    self.call("terminal.kill", &TerminalParams { terminal }, QUICK).await
  }

  /// Calls `method` and decodes its result, giving up after `deadline`.
  pub async fn call<P, R>(&self, method: &str, params: &P, deadline: Duration) -> Result<R, HcError>
  where
    P: Serialize + Sync + ?Sized,
    R: DeserializeOwned,
  {
    let protocol = |detail: String| HcError::Protocol {
      method: method.to_owned(),
      detail,
    };
    let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
    let line = serde_json::to_vec(&Request {
      jsonrpc: "2.0",
      id,
      method,
      params,
    })
    .map_err(|error| protocol(error.to_string()))?;
    let _slot = self
      .inner
      .slots
      .acquire()
      .await
      .map_err(|error| protocol(error.to_string()))?;
    let exchange = self.exchange(id, &line);
    let response = tokio::time::timeout(deadline, exchange)
      .await
      .map_err(|_| HcError::Timeout {
        method: method.to_owned(),
        after: deadline,
      })??;
    if let Some(error) = response.error {
      let kind = error
        .data
        .and_then(|data| data.kind)
        .unwrap_or_else(|| "error".to_owned());
      return Err(HcError::Hc {
        kind,
        message: error.message,
      });
    }
    let result = response
      .result
      .ok_or_else(|| protocol("an answer with neither result nor error".to_owned()))?;
    serde_json::from_value(result).map_err(|error| protocol(error.to_string()))
  }

  /// Sends one request on a child and reads its answer. A child is returned to the pool only after a full answer,
  /// so a call cut short by its deadline drops (and kills) the child it was using.
  async fn exchange(&self, id: u64, line: &[u8]) -> Result<Response, HcError> {
    let mut conn = match self.take_idle() {
      Some(mut conn) => match conn.send(line).await {
        Ok(()) => conn,
        // The request never left: a child that died while idle is replaced and the request goes to the new one.
        Err(error) => {
          tracing::debug!(%error, "an idle hc connect went away; starting another");
          self.start_and_send(line).await?
        }
      },
      None => self.start_and_send(line).await?,
    };
    let received = conn.receive(id).await;
    match received {
      Ok(Some(response)) => {
        self.healthy();
        self.put_idle(conn);
        Ok(response)
      }
      Ok(None) => {
        let reason = conn.exit_reason().await;
        self.failed(&reason);
        Err(HcError::Disconnected { reason })
      }
      Err(error) => {
        let reason = error.to_string();
        self.failed(&reason);
        Err(HcError::Disconnected { reason })
      }
    }
  }

  async fn start_and_send(&self, line: &[u8]) -> Result<Conn, HcError> {
    let mut conn = self.start()?;
    if let Err(error) = conn.send(line).await {
      let reason = format!("{error}; {}", conn.exit_reason().await);
      return Err(self.failed(&reason));
    }
    Ok(conn)
  }

  /// Starts a child unless the backoff after a failure is still running.
  fn start(&self) -> Result<Conn, HcError> {
    let config = &self.inner.config;
    {
      let health = self.inner.health.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(retry_at) = health.retry_at {
        let now = Instant::now();
        if retry_at > now {
          return Err(HcError::Unavailable {
            reason: health.reason.clone(),
            retry_in: retry_at - now,
          });
        }
      }
    }
    Conn::spawn(&config.program, &config.args).map_err(|error| {
      let program = config.program.to_string_lossy();
      self.failed(&format!("cannot start `{program} connect`: {error}"))
    })
  }

  fn take_idle(&self) -> Option<Conn> {
    let mut idle = self.inner.idle.lock().unwrap_or_else(PoisonError::into_inner);
    while let Some(mut conn) = idle.pop() {
      if conn.is_alive() {
        return Some(conn);
      }
    }
    None
  }

  fn put_idle(&self, conn: Conn) {
    let mut idle = self.inner.idle.lock().unwrap_or_else(PoisonError::into_inner);
    if idle.len() < self.inner.config.max_idle {
      idle.push(conn);
    }
  }

  fn healthy(&self) {
    let mut health = self.inner.health.lock().unwrap_or_else(PoisonError::into_inner);
    *health = Health::default();
  }

  /// Records a failure, starts or extends the backoff, and returns the error callers see while it runs.
  fn failed(&self, reason: &str) -> HcError {
    let config = &self.inner.config;
    let mut health = self.inner.health.lock().unwrap_or_else(PoisonError::into_inner);
    health.failures = health.failures.saturating_add(1);
    let doublings = health.failures.saturating_sub(1).min(16);
    let backoff = config
      .backoff_base
      .saturating_mul(1_u32 << doublings)
      .min(config.backoff_max);
    health.retry_at = Some(Instant::now() + backoff);
    reason.clone_into(&mut health.reason);
    tracing::warn!(
      reason,
      failures = health.failures,
      retry_in_ms = backoff.as_millis(),
      "hc connect failed"
    );
    HcError::Unavailable {
      reason: reason.to_owned(),
      retry_in: backoff,
    }
  }
}

#[derive(Serialize)]
struct Request<'a, P: ?Sized> {
  jsonrpc: &'static str,
  id: u64,
  method: &'a str,
  params: &'a P,
}
