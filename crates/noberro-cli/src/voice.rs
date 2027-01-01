//! The headless voice commands: `talk`, `say`, `button`, and `key`.

use std::io::{self, BufRead as _, IsTerminal as _, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::Args;
use noberro_mcp_server::auth::constant_time_eq;
use noberro_mcp_server::{McpServer, server};
use noberro_remote::AudioSwitch;
use noberro_session::audio::{self, system_audio};
use noberro_session::prompts::shorten;
use noberro_session::provider;
use noberro_session::secrets::{EndpointToken, keys};
use noberro_session::{
  Config, KeyringSecrets, LayeredSecrets, MemorySecrets, Phase, ProfileId, ResolvedProfile, Role, Secrets, Session,
  SessionEvent, Surface, ToolState,
};
use tokio::sync::broadcast;
use tokio::time::Instant;

/// The providers `key set` and `key clear` accept: every built-in one.
pub fn provider_ids() -> impl Iterator<Item = &'static str> {
  provider::PROVIDERS.iter().map(|info| info.id)
}

/// How long `say` waits for one answer.
const TURN_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a session may take to open.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Where the API key comes from for one run.
#[derive(Debug, Args)]
pub struct KeyArgs {
  /// Read the provider API key from this file for this run only, instead of the keychain. Meant for tests; the key
  /// is never stored.
  #[arg(long, env = "NOBERRO_KEY_FILE")]
  pub key_file: Option<PathBuf>,
  /// Use this profile for this run instead of the active one.
  #[arg(long)]
  pub profile: Option<String>,
}

pub fn resolve_profile(config: &Config, requested: Option<&str>) -> io::Result<ProfileId> {
  let Some(active) = config.active() else {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      "No assistant. Add a profile in Settings.",
    ));
  };
  let Some(name) = requested.map(str::trim) else {
    return Ok(active.id.clone());
  };
  let folded = name.to_lowercase();
  let profile = config
    .profiles
    .iter()
    .find(|profile| profile.name.trim().to_lowercase() == folded)
    .ok_or_else(|| {
      let names = config
        .profiles
        .iter()
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
      io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("Unknown profile: {name}. Choose one of: {names}."),
      )
    })?;
  Ok(profile.id.clone())
}

fn load_config(args: &KeyArgs) -> io::Result<(Config, ResolvedProfile)> {
  let mut config = crate::load_settings()?;
  crate::init_logs(&noberro_session::logging::directives("warn", config.app.debug_logs));
  let id = resolve_profile(&config, args.profile.as_deref())?;
  let resolved = config
    .resolve(&id)
    .ok_or_else(|| io::Error::other("The profile no longer exists."))?;
  config.active_profile = Some(id);
  Ok((config, resolved))
}

fn secrets(args: &KeyArgs, provider: &str) -> io::Result<Arc<dyn Secrets>> {
  let keychain: Arc<dyn Secrets> = Arc::new(KeyringSecrets);
  let Some(path) = &args.key_file else {
    return Ok(keychain);
  };
  let key = std::fs::read_to_string(path)?;
  let top = MemorySecrets::new();
  top
    .set(&keys::api_key(provider), Some(key.trim()))
    .map_err(io::Error::other)?;
  Ok(Arc::new(LayeredSecrets::new(Arc::new(top), keychain)))
}

/// Stores a provider API key read from stdin in the keychain.
pub fn key_set(provider: &str) -> io::Result<()> {
  if io::stdin().is_terminal() {
    write!(io::stderr(), "Paste the {provider} API key, then press Return: ")?;
    io::stderr().flush()?;
  }
  let mut key = String::new();
  io::stdin().lock().read_line(&mut key)?;
  let key = key.trim();
  if key.is_empty() {
    return Err(io::Error::new(io::ErrorKind::InvalidInput, "no key was given"));
  }
  KeyringSecrets
    .set(&keys::api_key(provider), Some(key))
    .map_err(io::Error::other)?;
  writeln!(
    io::stdout().lock(),
    "Stored the {provider} API key in the system keychain."
  )
}

/// Removes a provider API key from the keychain.
pub fn key_clear(provider: &str) -> io::Result<()> {
  KeyringSecrets
    .set(&keys::api_key(provider), None)
    .map_err(io::Error::other)?;
  writeln!(
    io::stdout().lock(),
    "Removed the {provider} API key from the system keychain."
  )
}

/// Prints session events as lines: what was said, tool calls, notices, and (with `phases`) phase changes.
struct Printer {
  phases: bool,
  last_phase: Option<Phase>,
}

impl Printer {
  const fn new(phases: bool) -> Self {
    Self {
      phases,
      last_phase: None,
    }
  }

  fn print(&mut self, event: &SessionEvent) -> io::Result<()> {
    let mut out = io::stdout().lock();
    match event {
      SessionEvent::Phase(phase) if self.last_phase.as_ref() == Some(phase) => Ok(()),
      SessionEvent::Phase(phase) => {
        self.last_phase = Some(phase.clone());
        match phase {
          Phase::Error(message) => writeln!(out, "error: {message}"),
          _ if self.phases => writeln!(out, "[{}]", format!("{phase:?}").to_lowercase()),
          _ => Ok(()),
        }
      }
      SessionEvent::Transcript(line) if line.is_final && !line.text.is_empty() => match line.role {
        Role::User => writeln!(out, "you: {}", line.text),
        Role::Assistant => writeln!(out, "assistant: {}", line.text),
      },
      SessionEvent::Tool { name, state } => match state {
        ToolState::Started { arguments, .. } => {
          writeln!(out, "tool: {name} {}", arguments.as_deref().unwrap_or("{}"))
        }
        ToolState::Deferred { .. } => writeln!(out, "tool: {name} is still running; it will follow up"),
        ToolState::Finished { output, is_error, .. } => {
          let mark = if *is_error { "failed" } else { "done" };
          writeln!(out, "tool: {name} {mark}: {}", shorten(output, 120))
        }
        ToolState::Hosted => writeln!(out, "tool: {name} (run by the provider)"),
        ToolState::HostedDone => writeln!(out, "tool: {name} finished (run by the provider)"),
      },
      SessionEvent::Notice(text) => writeln!(out, "note: {text}"),
      _ => Ok(()),
    }
  }
}

/// The next event, skipping lag.
async fn next(events: &mut broadcast::Receiver<SessionEvent>) -> io::Result<SessionEvent> {
  loop {
    match events.recv().await {
      Ok(event) => return Ok(event),
      Err(broadcast::error::RecvError::Lagged(_)) => {}
      Err(broadcast::error::RecvError::Closed) => return Err(io::Error::other("the session ended")),
    }
  }
}

/// Prints events until the session listens; fails on an error phase or after `CONNECT_TIMEOUT`.
async fn until_listening(events: &mut broadcast::Receiver<SessionEvent>, printer: &mut Printer) -> io::Result<()> {
  let deadline = Instant::now() + CONNECT_TIMEOUT;
  loop {
    let event = tokio::time::timeout_at(deadline, next(events))
      .await
      .map_err(|_| io::Error::other("the session did not open in time"))??;
    printer.print(&event)?;
    match event {
      SessionEvent::Phase(Phase::Listening) => return Ok(()),
      SessionEvent::Phase(Phase::Error(message)) => return Err(io::Error::other(message)),
      _ => {}
    }
  }
}

/// Prints events until the assistant answered and the session listens again.
async fn until_answered(events: &mut broadcast::Receiver<SessionEvent>, printer: &mut Printer) -> io::Result<()> {
  let deadline = Instant::now() + TURN_TIMEOUT;
  let mut answered = false;
  loop {
    let event = tokio::time::timeout_at(deadline, next(events))
      .await
      .map_err(|_| io::Error::other("no answer in time"))??;
    printer.print(&event)?;
    match event {
      SessionEvent::Transcript(line) if line.role == Role::Assistant && line.is_final && !line.text.is_empty() => {
        answered = true;
      }
      SessionEvent::Phase(Phase::Listening) if answered => return Ok(()),
      SessionEvent::Phase(Phase::Error(message)) => return Err(io::Error::other(message)),
      _ => {}
    }
  }
}

/// Prints events for `wait`.
async fn print_for(
  events: &mut broadcast::Receiver<SessionEvent>,
  printer: &mut Printer,
  wait: Duration,
) -> io::Result<()> {
  let deadline = Instant::now() + wait;
  while let Ok(event) = tokio::time::timeout_at(deadline, next(events)).await {
    printer.print(&event?)?;
  }
  Ok(())
}

/// Waits until playback has been silent for half a second, up to 30 s.
async fn until_quiet(events: &mut broadcast::Receiver<SessionEvent>) {
  let deadline = Instant::now() + Duration::from_secs(30);
  let mut quiet_since = Instant::now();
  while let Ok(Ok(event)) = tokio::time::timeout_at(deadline, next(events)).await {
    if let SessionEvent::Levels(levels) = event {
      if levels.output > 0.0 {
        quiet_since = Instant::now();
      } else if quiet_since.elapsed() >= Duration::from_millis(500) {
        return;
      }
    }
  }
}

/// A `sleep:N` turn: seconds to wait.
fn sleep_turn(turn: &str) -> Option<io::Result<Duration>> {
  let seconds = turn.strip_prefix("sleep:")?;
  Some(
    seconds
      .trim()
      .parse::<f64>()
      .ok()
      .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
      .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("{turn}: seconds must be a number"))),
  )
}

/// Opens a session, sends typed `turns` in order, prints what the assistant said and each tool call, and closes.
pub async fn say(turns: Vec<String>, no_audio: bool, key: &KeyArgs) -> io::Result<()> {
  let (_, config) = load_config(key)?;
  let secrets = secrets(key, &config.profile.provider)?;
  let mut builder = Session::builder(config, secrets);
  if !no_audio {
    builder = builder.audio(system_audio());
  }
  let session = builder.spawn();
  let mut events = session.events();
  let mut printer = Printer::new(false);
  let result = async {
    session.talk(Surface::Computer).await;
    until_listening(&mut events, &mut printer).await?;
    for turn in turns {
      if let Some(wait) = sleep_turn(&turn) {
        print_for(&mut events, &mut printer, wait?).await?;
        continue;
      }
      match turn.as_str() {
        "stop" => {
          session.stop().await;
          continue;
        }
        "talk" => {
          session.talk(Surface::Computer).await;
          until_listening(&mut events, &mut printer).await?;
          continue;
        }
        _ => {}
      }
      session.send_text(turn).await;
      until_answered(&mut events, &mut printer).await?;
    }
    if !no_audio {
      until_quiet(&mut events).await;
    }
    Ok(())
  }
  .await;
  session.shutdown().await;
  result
}

fn resolve_button(profile: &noberro_session::ProfileConfig, requested: &str) -> io::Result<String> {
  let requested = requested.trim();
  let folded = requested.to_lowercase();
  profile
    .buttons
    .iter()
    .find(|button| button.id == requested)
    .or_else(|| {
      profile
        .buttons
        .iter()
        .find(|button| button.name.trim().to_lowercase() == folded)
    })
    .map(|button| button.id.clone())
    .ok_or_else(|| {
      io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("No matching button on {}. Choose a button by name or id.", profile.name),
      )
    })
}

/// Run the selected button with the microphone open, or only print its reply with `no_audio`.
pub async fn button(requested: &str, no_audio: bool, key: &KeyArgs) -> io::Result<()> {
  let (_, config) = load_config(key)?;
  let id = resolve_button(&config.profile, requested)?;
  let secrets = secrets(key, &config.profile.provider)?;
  let mut builder = Session::builder(config, secrets);
  if !no_audio {
    builder = builder.audio(system_audio());
  }
  let session = builder.spawn();
  let mut events = session.events();
  if !session.run_button(&id, Surface::Computer).await {
    session.shutdown().await;
    return Err(io::Error::other("The selected button is unavailable."));
  }
  let mut printer = Printer::new(false);
  let played = async {
    until_answered(&mut events, &mut printer).await?;
    if !no_audio {
      until_quiet(&mut events).await;
    }
    Ok(())
  };
  let result = tokio::select! {
    result = played => result,
    _ = tokio::signal::ctrl_c() => Ok(()),
  };
  session.shutdown().await;
  result
}

/// Runs a live session on the microphone and speakers until Ctrl+C, printing phases, the transcript, and tool
/// activity. With the MCP endpoint enabled in the config, it is served too; with paired devices enabled, they are
/// served, and the one that holds the conversation has its audio.
pub async fn talk(key: &KeyArgs) -> io::Result<()> {
  let (config, resolved) = load_config(key)?;
  let secrets = secrets(key, &resolved.profile.provider)?;
  let switch = AudioSwitch::new(audio::opener(system_audio()));
  let session = Session::builder(resolved, secrets.clone())
    .audio_opener(switch.opener())
    .spawn();
  if config.profiles.iter().any(|profile| profile.endpoint.enabled) {
    serve_endpoint(&config, &session, secrets).await?;
  }
  if config.remote.enabled {
    crate::remote::serve(&config, &session, switch).await?;
  }
  let mut events = session.events();
  session.talk(Surface::Computer).await;
  let mut printer = Printer::new(true);
  printer.print(&SessionEvent::Phase(session.phase()))?;
  let result = async {
    loop {
      tokio::select! {
        event = next(&mut events) => printer.print(&event?)?,
        _ = tokio::signal::ctrl_c() => return Ok(()),
      }
    }
  }
  .await;
  session.shutdown().await;
  result
}

/// Keep the voice actor for its own profile and open the others silently on first Ask.
async fn serve_endpoint(config: &Config, session: &Session, secrets: Arc<dyn Secrets>) -> io::Result<()> {
  let mut servers = std::collections::HashMap::new();
  for profile in config.profiles.iter().filter(|profile| profile.endpoint.enabled) {
    EndpointToken::load_or_create(secrets.as_ref(), &profile.id).map_err(io::Error::other)?;
    let resolved = config
      .resolve(&profile.id)
      .ok_or_else(|| io::Error::other("Missing profile."))?;
    let actor = std::sync::OnceLock::new();
    if config.active_profile.as_ref() == Some(&profile.id) {
      actor.get_or_init(|| session.clone());
    }
    let store = secrets.clone();
    let agents = profile.external_tools(move |request| {
      let session = actor
        .get_or_init(|| {
          Session::builder(resolved.clone(), store.clone())
            .foreground(false)
            .spawn()
        })
        .clone();
      async move { session.ask(request).await }
    });
    servers.insert(profile.id.clone(), McpServer::new(agents));
  }
  let config = config.clone();
  let bind = config.endpoint.bind;
  let router = server::router(server::Endpoints::new(move |presented| {
    let profile = config.endpoint_for(secrets.as_ref(), |expected| {
      constant_time_eq(presented.as_bytes(), expected.as_bytes())
    })?;
    servers.get(&profile.id).cloned()
  }));
  let listener = tokio::net::TcpListener::bind(bind).await?;
  tracing::info!("MCP endpoint at http://{}/mcp", listener.local_addr()?);
  tokio::spawn(async move {
    if let Err(error) = server::serve_http(listener, router).await {
      tracing::warn!(%error, "the MCP endpoint stopped");
    }
  });
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn button_lookup_accepts_an_id_or_case_insensitive_name_only_on_its_profile() {
    let mut config = Config::default();
    let home = config.add_profile(noberro_session::Preset::Home).unwrap();
    let id = config.add_button(&home, "Lights", "Check the lights.").unwrap();
    let profile = config.profile(&home).unwrap();
    assert_eq!(resolve_button(profile, " LIGHTS ").unwrap(), id);
    assert_eq!(resolve_button(profile, &id).unwrap(), id);
    assert!(resolve_button(config.active().unwrap(), &id).is_err());
  }

  #[test]
  fn profile_option_overrides_only_this_run_and_unknown_names_do_not_fall_back() {
    let mut config = Config::default();
    let mut home = noberro_session::ProfileConfig::preset_defaults(noberro_session::Preset::Home);
    home.provider = "openai".into();
    config.active_profile = Some(home.id.clone());
    config.profiles.push(home);
    let active = resolve_profile(&config, None).unwrap();
    assert_eq!(config.resolve(&active).unwrap().profile.provider, "openai");
    assert!(!config.resolve(&active).unwrap().profile.herdr.enabled);
    let coding = resolve_profile(&config, Some("cOding")).unwrap();
    assert_eq!(coding.as_str(), "coding");
    assert_eq!(config.active().unwrap().name, "Home");
    assert!(
      resolve_profile(&config, Some("Missing"))
        .unwrap_err()
        .to_string()
        .contains("Coding, Home")
    );
    config.profiles.clear();
    assert!(
      resolve_profile(&config, None)
        .unwrap_err()
        .to_string()
        .contains("No assistant")
    );
  }

  #[test]
  fn sleep_turns_parse_seconds() {
    assert_eq!(sleep_turn("sleep:2").unwrap().unwrap(), Duration::from_secs(2));
    assert_eq!(sleep_turn("sleep:0.5").unwrap().unwrap(), Duration::from_millis(500));
    assert!(sleep_turn("sleep:soon").unwrap().is_err());
    assert!(sleep_turn("hello").is_none());
  }
}
