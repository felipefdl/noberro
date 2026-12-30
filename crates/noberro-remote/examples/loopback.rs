//! A stand-in listener for the Apple side's tests and the simulator apps: the production listener over a scripted
//! conversation (no voice provider, no microphone or speakers on this computer).
//!
//! ```sh
//! cargo run -p noberro-remote --example loopback -- [--bind 127.0.0.1:0] [--dir <path>] [--host <h>]...
//!   [--name Studio] [--tailcat] [--answer-seconds N] [--answer-voice tone|speech]
//! ```
//!
//! Chat replies "Two agents are working." without audio. Voice uses Opus both ways. Each spoken answer lasts
//! `--answer-seconds` (1 by default) and
//! is a 440 Hz tone, or with `--answer-voice speech` a synthetic voice that keeps the encoder as busy as speech.
//!
//! It prints one JSON line `{"uri":"noberro://pair?...","port":N}` at start and another, with a fresh offer, each time
//! it reads `pair` on stdin; `end` on stdin ends the open conversation as a spoken farewell would. The store lives in
//! `--dir`, a temporary folder by default. The computer is named `--name`, Studio by default. Offers name the `--host` hosts, then the bound address (127.0.0.1 by
//! default); bound to `0.0.0.0`, this computer's addresses instead of it. The conversation is the deterministic
//! script in `tests/support/scripted.rs`. The speaking speed (`/v1/speed`) is held in memory: adjustable, starting at
//! 1, with the computer's presets (`tests/support/speed.rs`).

#[allow(dead_code, reason = "the example uses part of the script's support")]
#[path = "../tests/support/scripted.rs"]
mod scripted;

#[allow(dead_code, reason = "the example uses part of the speed's support")]
#[path = "../tests/support/speed.rs"]
mod speed;

use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use noberro_remote::{AudioSwitch, Listener, ListenerOptions, Offer, Store, TailcatStatus};
use noberro_session::audio::AudioOpener;
use tokio::io::{AsyncBufReadExt as _, BufReader};

struct Args {
  bind: SocketAddr,
  dir: Option<PathBuf>,
  hosts: Vec<String>,
  name: String,
  tailcat: bool,
  answer: scripted::Answer,
}

fn args() -> Result<Args, String> {
  let mut args = Args {
    bind: SocketAddr::from(([127, 0, 0, 1], 0)),
    dir: None,
    hosts: Vec::new(),
    name: "Studio".to_owned(),
    tailcat: false,
    answer: scripted::Answer::default(),
  };
  let mut given = std::env::args().skip(1);
  while let Some(flag) = given.next() {
    let mut value = || given.next().ok_or_else(|| format!("{flag} needs a value"));
    match flag.as_str() {
      "--bind" => args.bind = value()?.parse().map_err(|error| format!("--bind: {error}"))?,
      "--dir" => args.dir = Some(PathBuf::from(value()?)),
      "--host" => args.hosts.push(value()?),
      "--name" => args.name = value()?,
      "--tailcat" => args.tailcat = true,
      "--answer-seconds" => {
        args.answer.seconds = value()?
          .parse()
          .ok()
          .filter(|seconds| *seconds > 0)
          .ok_or("--answer-seconds takes a whole number of seconds, 1 or more")?;
      }
      "--answer-voice" => {
        args.answer.voice = match value()?.as_str() {
          "tone" => scripted::Voice::Tone,
          "speech" => scripted::Voice::Speech,
          other => return Err(format!("--answer-voice is tone or speech, not {other}")),
        };
      }
      other => {
        return Err(format!(
          "unknown argument {other}; use --bind, --dir, --host, --name, --tailcat, --answer-seconds, or --answer-voice"
        ));
      }
    }
  }
  Ok(args)
}

fn print_offer(offer: &Offer, port: u16) -> io::Result<()> {
  let line = serde_json::json!({ "uri": offer.uri, "port": port });
  let mut out = io::stdout().lock();
  writeln!(out, "{line}")?;
  out.flush()
}

#[tokio::main]
async fn main() -> ExitCode {
  match run().await {
    Ok(()) => ExitCode::SUCCESS,
    Err(error) => {
      let _ = writeln!(io::stderr(), "loopback: {error}");
      ExitCode::FAILURE
    }
  }
}

async fn run() -> Result<(), String> {
  let args = args()?;
  let temporary = tempfile::tempdir().map_err(|error| error.to_string())?;
  let store = Store::new(args.dir.unwrap_or_else(|| temporary.path().to_owned()));
  // The listener has no audio of its own. Only a remote voice stream can open audio.
  let local: AudioOpener = Arc::new(|_config| Err("the loopback listener has no audio of its own".to_owned()));
  let switch = AudioSwitch::new(local);
  let conversation = scripted::Scripted::spawn_with(switch.opener(), args.answer);
  let mut options = ListenerOptions::new(args.bind);
  options.name = args.name;
  options.hosts = args.hosts;
  options.tailcat = args.tailcat;
  let speed = Arc::new(speed::MemorySpeed::default());
  let listener = Listener::bind(
    store,
    options,
    noberro_remote::Route::new(scripted::agents(), conversation.clone(), switch),
    speed,
  )
  .await
  .map_err(|error| error.to_string())?;
  if args.tailcat {
    let mut status = listener.tailcat_status();
    // A live test needs a bounded startup even though the production listener retries indefinitely.
    let ready = tokio::time::timeout(
      Duration::from_secs(45),
      status.wait_for(|state| *state != TailcatStatus::Starting),
    )
    .await
    .is_ok_and(|result| result.is_ok_and(|state| *state == TailcatStatus::Ready));
    if !ready {
      return Err(
        "Tailcat did not start. Check the relay connection and build the helper with `just tailcat`.".to_owned(),
      );
    }
  }
  let port = listener.local_addr().map_err(|error| error.to_string())?.port();
  let mut code = listener.pairing_code().await.map_err(|error| error.to_string())?;
  print_offer(&code.offer, port).map_err(|error| error.to_string())?;
  tokio::spawn(listener.clone().serve());
  let mut lines = BufReader::new(tokio::io::stdin()).lines();
  loop {
    match lines.next_line().await {
      Ok(Some(line)) => match line.trim() {
        "pair" => {
          code = listener.pairing_code().await.map_err(|error| error.to_string())?;
          print_offer(&code.offer, port).map_err(|error| error.to_string())?;
        }
        "end" => conversation.goodbye().await,
        "" => {}
        other => {
          let _ = writeln!(io::stderr(), "loopback: unknown command {other}; use pair or end");
        }
      },
      // Without stdin it serves until it is stopped.
      Ok(None) | Err(_) => std::future::pending::<()>().await,
    }
  }
}
