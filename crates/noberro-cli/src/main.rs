//! Noberro: a voice coworker that sees the person's herdr-core agents, and the agent tools as an MCP server with
//! its token and client setup.

mod remote;
mod voice;

use std::ffi::OsString;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::process::ExitCode;

use clap::builder::PossibleValuesParser;
use clap::{Args, Parser, Subcommand};
use noberro_agents::ExternalTools;
use noberro_mcp_server::auth::constant_time_eq;
use noberro_mcp_server::conversation::ask_host;
use noberro_mcp_server::setup::{DEFAULT_ENDPOINT, Harness};
use noberro_mcp_server::{McpServer, server};
use noberro_session::secrets::EndpointToken;
use noberro_session::{Config, KeyringSecrets, ProfileConfig, ProfileId};
use tracing_subscriber::EnvFilter;

/// Talk to your coding agents or connect an MCP client to Noberro's conversation and agent tools.
#[derive(Debug, Parser)]
#[command(name = "noberro", version, about)]
struct Cli {
  #[command(subcommand)]
  command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
  /// Serve MCP over Streamable HTTP at /mcp, guarded by the bearer token.
  Serve {
    /// Listen on this address. Use a different port from the running app to share its conversation.
    #[arg(long, default_value = "127.0.0.1:3040")]
    bind: SocketAddr,
    #[command(flatten)]
    tools: ToolArgs,
  },
  /// Serve MCP on stdin and stdout, without a token.
  Stdio {
    #[command(flatten)]
    tools: ToolArgs,
  },
  /// Show the bearer token, or replace it.
  Token {
    /// Assistant name, or the active profile if omitted.
    #[arg(long, global = true)]
    profile: Option<String>,
    #[command(subcommand)]
    action: Option<TokenAction>,
  },
  /// Run a voice session on the microphone and speakers, printing what happens, until Ctrl+C. With paired devices
  /// turned on ([remote] enabled), a paired phone or watch can take the conversation.
  Talk {
    #[command(flatten)]
    key: voice::KeyArgs,
  },
  /// Send typed turns to a voice session in order and print what the assistant said and each tool call.
  Say {
    /// The turns; `sleep:N` waits N seconds and prints what arrives meanwhile; `stop` ends the session and `talk`
    /// opens the next one, which remembers the earlier ones.
    #[arg(required = true)]
    turns: Vec<String>,
    /// Open no microphone or speakers.
    #[arg(long)]
    no_audio: bool,
    #[command(flatten)]
    key: voice::KeyArgs,
  },
  /// Run a profile button and exit after the spoken reply.
  Button {
    /// Button name or id on the selected profile.
    button: String,
    /// Open no microphone or speakers: print the reply only.
    #[arg(long)]
    no_audio: bool,
    #[command(flatten)]
    key: voice::KeyArgs,
  },
  /// Pair a phone or watch: show a QR code to scan, then wait until a device pairs with it or it expires.
  Pair {
    /// An address or host name the device should try first, such as a VPN address; repeat for several.
    #[arg(long = "host", value_name = "ADDR_OR_NAME")]
    hosts: Vec<String>,
  },
  /// List the paired devices, or remove one.
  Devices {
    #[command(subcommand)]
    action: Option<DevicesAction>,
  },
  /// Store or remove a voice provider's API key in the system keychain.
  Key {
    #[command(subcommand)]
    action: KeyAction,
  },
  /// Print the command that adds this server to an agent harness; without one, list them all.
  Setup {
    /// Assistant name, or the active profile if omitted.
    #[arg(long)]
    profile: Option<String>,
    /// The harness.
    #[arg(value_parser = PossibleValuesParser::new(Harness::ALL.map(Harness::id)))]
    harness: Option<String>,
    /// The MCP endpoint the harness should reach.
    #[arg(long, default_value = DEFAULT_ENDPOINT)]
    endpoint: String,
  },
}

#[derive(Debug, Args)]
struct ToolArgs {
  /// Assistant name, or the active profile if omitted.
  #[arg(long)]
  profile: Option<String>,
  /// Override Settings > External apps: ask (shared chat), all (both), or agents (direct tools only).
  #[arg(long, value_parser = parse_tools, conflicts_with = "read_only")]
  tools: Option<ExternalTools>,
  /// Offer only list and read tools, without access to Noberro's conversation.
  #[arg(long)]
  read_only: bool,
  /// The hc executable.
  #[arg(long = "hc", env = "NOBERRO_HC")]
  hc: Option<OsString>,
}

fn parse_tools(value: &str) -> Result<ExternalTools, &'static str> {
  ExternalTools::from_id(value).ok_or("choose ask, all, or agents")
}

#[derive(Debug, Subcommand)]
enum KeyAction {
  /// Read the key from stdin and store it.
  Set {
    /// The provider.
    #[arg(value_parser = PossibleValuesParser::new(voice::provider_ids()))]
    provider: String,
  },
  /// Remove the stored key.
  Clear {
    /// The provider.
    #[arg(value_parser = PossibleValuesParser::new(voice::provider_ids()))]
    provider: String,
  },
}

#[derive(Debug, Subcommand)]
enum DevicesAction {
  /// List the paired devices (the default).
  List,
  /// Remove a paired device: it can no longer connect, and a conversation it holds ends.
  Remove {
    /// The device's id or name.
    device: String,
  },
}

#[derive(Debug, Clone, Copy, Subcommand)]
enum TokenAction {
  /// Print the token (the default).
  Show,
  /// Replace the token with a new one. Running servers use it at once; clients need the new one.
  Rotate,
}

fn main() -> ExitCode {
  let cli = Cli::parse();
  match run(cli.command) {
    Ok(()) => ExitCode::SUCCESS,
    Err(error) => {
      let _ = writeln!(io::stderr(), "noberro: {error}");
      ExitCode::FAILURE
    }
  }
}

fn run(command: Command) -> io::Result<()> {
  match command {
    Command::Serve { bind, tools } => {
      init_logs("info");
      runtime()?.block_on(serve(bind, tools))
    }
    Command::Stdio { tools } => {
      init_logs("warn");
      runtime()?.block_on(async { server::serve_stdio(standalone(&selected(&tools)?, None)).await })
    }
    Command::Talk { key } => runtime()?.block_on(voice::talk(&key)),
    Command::Say { turns, no_audio, key } => runtime()?.block_on(voice::say(turns, no_audio, &key)),
    Command::Button { button, no_audio, key } => runtime()?.block_on(voice::button(&button, no_audio, &key)),
    Command::Pair { hosts } => {
      init_logs("warn");
      runtime()?.block_on(remote::pair(&hosts))
    }
    Command::Devices { action } => match action.unwrap_or(DevicesAction::List) {
      DevicesAction::List => remote::devices(),
      DevicesAction::Remove { device } => remote::remove_device(&device),
    },
    Command::Key { action } => match action {
      KeyAction::Set { provider } => voice::key_set(&provider),
      KeyAction::Clear { provider } => voice::key_clear(&provider),
    },
    Command::Token { action, profile } => token(action.unwrap_or(TokenAction::Show), profile.as_deref()),
    Command::Setup {
      harness,
      endpoint,
      profile,
    } => setup(
      harness.as_deref().and_then(Harness::from_id),
      &endpoint,
      profile.as_deref(),
    ),
  }
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
  tokio::runtime::Builder::new_multi_thread().enable_all().build()
}

fn load_settings() -> io::Result<Config> {
  let loaded = Config::load().map_err(io::Error::other)?;
  if loaded.kind != noberro_session::LoadKind::Loaded {
    loaded.migrate_token(&Config::path(), &KeyringSecrets)?;
    loaded.config.save().map_err(io::Error::other)?;
  }
  Ok(loaded.config)
}

/// Logs go to stderr, so stdout stays the MCP channel in stdio mode. `NOBERRO_LOG` overrides the level.
fn init_logs(default: &str) {
  let filter = EnvFilter::try_from_env("NOBERRO_LOG").unwrap_or_else(|_| EnvFilter::new(default));
  tracing_subscriber::fmt()
    .with_env_filter(filter)
    .with_writer(io::stderr)
    .with_target(false)
    .init();
}

/// Standalone transports pin the selected identity even when the active profile changes.
fn selected(args: &ToolArgs) -> io::Result<ProfileConfig> {
  let config = load_settings()?;
  let id = voice::resolve_profile(&config, args.profile.as_deref())?;
  let mut profile = config
    .profiles
    .into_iter()
    .find(|profile| profile.id == id)
    .ok_or_else(|| io::Error::other("The profile no longer exists."))?;
  apply_overrides(&mut profile, args)?;
  Ok(profile)
}

fn apply_overrides(profile: &mut ProfileConfig, args: &ToolArgs) -> io::Result<()> {
  if let Some(hc) = &args.hc {
    hc.to_str()
      .ok_or_else(|| io::Error::other("Invalid hc command."))?
      .clone_into(&mut profile.herdr.hc);
  }
  if args.read_only {
    profile.endpoint.tools = ExternalTools::Agents;
    profile.endpoint.read_only = true;
  } else if let Some(tools) = args.tools {
    profile.endpoint.tools = tools;
  }
  Ok(())
}

fn standalone(profile: &ProfileConfig, listening: Option<SocketAddr>) -> McpServer {
  let id = profile.id.clone();
  McpServer::new(profile.external_tools(move |request| {
    let id = id.clone();
    async move {
      let (bind, token) = tokio::task::spawn_blocking(move || host_access(&id))
        .await
        .map_err(|_| "Could not read the external app settings.")??;
      ask_host(bind, listening, token.expose(), request).await
    }
  }))
}

fn host_access(id: &ProfileId) -> Result<(SocketAddr, EndpointToken), &'static str> {
  let config = Config::load().map_err(|_| "Couldn't read Noberro's settings.")?.config;
  if !config
    .profile(id)
    .is_some_and(|profile| profile.endpoint.enabled && profile.offers_ask())
  {
    return Err("This profile isn't sharing its conversation. Check External apps in Settings.");
  }
  let token = EndpointToken::load(&KeyringSecrets, id)
    .ok()
    .flatten()
    .ok_or("The profile token is unavailable.")?;
  Ok((config.endpoint.bind, token))
}

async fn serve(bind: SocketAddr, args: ToolArgs) -> io::Result<()> {
  let profile = selected(&args)?;
  if !profile.endpoint.enabled {
    return Err(io::Error::other(
      "Enable External apps for this profile in Settings first.",
    ));
  }
  EndpointToken::load_or_create(&KeyringSecrets, &profile.id).map_err(io::Error::other)?;
  let listener = tokio::net::TcpListener::bind(bind).await?;
  let address = listener.local_addr()?;
  let tools = standalone(&profile, Some(address));
  let endpoints = server::Endpoints::new(move |presented| {
    let config = Config::load().ok()?.config;
    let mut current = config.profiles.into_iter().find(|current| current.id == profile.id)?;
    if !current.endpoint.enabled {
      return None;
    }
    let token = EndpointToken::load(&KeyringSecrets, &profile.id).ok()??;
    if !constant_time_eq(token.expose().as_bytes(), presented.as_bytes()) {
      return None;
    }
    apply_overrides(&mut current, &args).ok()?;
    Some(
      if current.herdr == profile.herdr && current.endpoint == profile.endpoint {
        tools.clone()
      } else {
        standalone(&current, Some(address))
      },
    )
  });
  tracing::info!("listening on http://{address}/mcp");
  server::serve_http(listener, server::router(endpoints)).await
}

fn token(action: TokenAction, profile: Option<&str>) -> io::Result<()> {
  let id = voice::resolve_profile(&load_settings()?, profile)?;
  let mut stdout = io::stdout().lock();
  match action {
    TokenAction::Show => {
      let token = EndpointToken::load_or_create(&KeyringSecrets, &id).map_err(io::Error::other)?;
      writeln!(stdout, "{}", token.expose())
    }
    TokenAction::Rotate => {
      EndpointToken::rotate(&KeyringSecrets, &id).map_err(io::Error::other)?;
      writeln!(
        stdout,
        "The previous token no longer works. Set up each client again for this profile."
      )
    }
  }
}

fn setup(harness: Option<Harness>, endpoint: &str, profile: Option<&str>) -> io::Result<()> {
  let id = voice::resolve_profile(&load_settings()?, profile)?;
  let token = EndpointToken::load_or_create(&KeyringSecrets, &id).map_err(io::Error::other)?;
  let mut stdout = io::stdout().lock();
  if let Some(harness) = harness {
    return writeln!(stdout, "{}", harness.setup(endpoint, token.expose()));
  }
  for harness in Harness::ALL {
    writeln!(stdout, "{} ({})", harness.label(), harness.id())?;
    writeln!(stdout, "  {}", harness.note())?;
    for line in harness.setup(endpoint, token.expose()).lines() {
      writeln!(stdout, "  {line}")?;
    }
    writeln!(stdout)?;
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use clap::CommandFactory;

  use super::*;

  #[test]
  fn the_cli_definition_is_consistent() {
    Cli::command().debug_assert();
  }

  #[test]
  fn serve_defaults_to_loopback_and_reads_flags() {
    let cli = Cli::try_parse_from(["noberro", "serve", "--read-only", "--hc", "/opt/hc"]).unwrap();
    let Command::Serve { bind, tools } = cli.command else {
      panic!("not serve")
    };
    assert_eq!(bind, "127.0.0.1:3040".parse().unwrap());
    assert!(tools.read_only);
    assert_eq!(tools.hc.as_deref(), Some(std::ffi::OsStr::new("/opt/hc")));
  }

  #[test]
  fn tool_access_is_explicit_and_cannot_conflict_with_read_only() {
    for mode in ExternalTools::ALL {
      let cli = Cli::try_parse_from(["noberro", "stdio", "--tools", mode.id()]).unwrap();
      let Command::Stdio { tools } = cli.command else {
        panic!("not stdio")
      };
      assert_eq!(tools.tools, Some(mode));
    }
    assert!(Cli::try_parse_from(["noberro", "serve", "--tools", "other"]).is_err());
    assert!(Cli::try_parse_from(["noberro", "stdio", "--read-only", "--tools", "all"]).is_err());
  }

  #[test]
  fn say_takes_turns_in_order_and_key_takes_known_providers() {
    let cli = Cli::try_parse_from(["noberro", "say", "--no-audio", "Hi.", "sleep:2", "Bye."]).unwrap();
    let Command::Say { turns, no_audio, .. } = cli.command else {
      panic!("not say")
    };
    assert!(no_audio);
    assert_eq!(turns, ["Hi.", "sleep:2", "Bye."]);
    assert!(Cli::try_parse_from(["noberro", "say"]).is_err());
    assert!(Cli::try_parse_from(["noberro", "key", "set", "xai"]).is_ok());
    assert!(Cli::try_parse_from(["noberro", "key", "set", "openai"]).is_ok());
    assert!(Cli::try_parse_from(["noberro", "key", "clear", "openai"]).is_ok());
    assert!(Cli::try_parse_from(["noberro", "key", "set", "meta"]).is_ok());
    assert!(Cli::try_parse_from(["noberro", "key", "clear", "meta"]).is_ok());
    assert!(Cli::try_parse_from(["noberro", "key", "set", "other"]).is_err());
  }

  #[test]
  fn pair_takes_hosts_and_devices_lists_or_removes() {
    let cli = Cli::try_parse_from([
      "noberro",
      "pair",
      "--host",
      "studio.tail1234.ts.net",
      "--host",
      "10.0.0.2",
    ])
    .unwrap();
    let Command::Pair { hosts } = cli.command else {
      panic!("not pair")
    };
    assert_eq!(hosts, ["studio.tail1234.ts.net", "10.0.0.2"]);
    let cli = Cli::try_parse_from(["noberro", "devices"]).unwrap();
    assert!(matches!(cli.command, Command::Devices { action: None }));
    let cli = Cli::try_parse_from(["noberro", "devices", "remove", "Jordan's iPhone"]).unwrap();
    assert!(matches!(
      cli.command,
      Command::Devices { action: Some(DevicesAction::Remove { device }) } if device == "Jordan's iPhone"
    ));
    assert!(Cli::try_parse_from(["noberro", "devices", "remove"]).is_err());
  }

  #[test]
  fn setup_takes_only_known_harnesses() {
    assert!(Cli::try_parse_from(["noberro", "setup", "claude-code"]).is_ok());
    assert!(Cli::try_parse_from(["noberro", "setup", "vim"]).is_err());
  }
}
