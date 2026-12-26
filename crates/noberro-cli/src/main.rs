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
use noberro_agents::hc::{HcClient, HcConfig};
use noberro_agents::{Agents, ExternalTools, Window};
use noberro_mcp_server::conversation::ask_host;
use noberro_mcp_server::setup::{DEFAULT_ENDPOINT, Harness};
use noberro_mcp_server::token::TokenFile;
use noberro_mcp_server::{McpServer, server};
use noberro_session::Config;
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
  /// Listen to a spoken catch-up of where your agents stand, and exit when it has played.
  Brief {
    /// Open no microphone or speakers: print the catch-up only.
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
  /// Override Settings > External apps: ask (shared chat), all (both), or agents (direct tools only).
  #[arg(long, value_parser = parse_tools, conflicts_with = "read_only")]
  tools: Option<ExternalTools>,
  /// Offer only list and read tools, without access to Noberro's conversation.
  #[arg(long)]
  read_only: bool,
  /// The hc executable.
  #[arg(long = "hc", env = "NOBERRO_HC", default_value = "hc")]
  hc: OsString,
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
      runtime()?.block_on(async { server::serve_stdio(standalone(tools, None).await?).await })
    }
    Command::Talk { key } => {
      init_logs(&voice_log_filter());
      runtime()?.block_on(voice::talk(&key))
    }
    Command::Say { turns, no_audio, key } => {
      init_logs(&voice_log_filter());
      runtime()?.block_on(voice::say(turns, no_audio, &key))
    }
    Command::Brief { no_audio, key } => {
      init_logs(&voice_log_filter());
      runtime()?.block_on(voice::brief(no_audio, &key))
    }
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
    Command::Token { action } => token(action.unwrap_or(TokenAction::Show)),
    Command::Setup { harness, endpoint } => setup(harness.as_deref().and_then(Harness::from_id), &endpoint),
  }
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
  tokio::runtime::Builder::new_multi_thread().enable_all().build()
}

/// The filter of the voice commands: warnings, and the detailed log of the workspace's crates while the settings
/// file has `[app] debug_logs` on, as in the app.
fn voice_log_filter() -> String {
  let debug_logs = noberro_session::Config::load().is_ok_and(|config| config.app.debug_logs);
  noberro_session::logging::directives("warn", debug_logs)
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

/// Standalone transports inherit the app's selection unless given their own explicit access mode.
async fn standalone(args: ToolArgs, listening: Option<SocketAddr>) -> io::Result<McpServer> {
  let (tools, read_only) = match (args.read_only, args.tools) {
    (true, _) => (ExternalTools::Agents, true),
    (false, Some(tools)) => (tools, false),
    (false, None) => {
      let config = Config::load().map_err(io::Error::other)?;
      (config.endpoint.tools, config.agents.read_only)
    }
  };
  let hc = HcClient::new(HcConfig::new(args.hc));
  if read_only {
    tracing::info!("read-only: only the list and read tools are offered");
  }
  if listening.is_some() && (read_only || tools != ExternalTools::Ask) {
    match hc.server_status().await {
      Ok(status) => tracing::info!(version = %status.version, live = status.live, "herdr-core is reachable"),
      Err(error) => tracing::warn!(%error, "herdr-core is not reachable yet; tool calls retry it"),
    }
  }
  // Resolve the host for each turn so the person can start it or change its address after launching the client.
  let agents = Agents::new(hc, Window::default(), read_only).with_conversation(tools, move |request| async move {
    let config = Config::load().map_err(|_| "Couldn't read Noberro's settings.")?;
    if !config.endpoint.enabled {
      return Err(
        "Turn on Enable MCP server in Noberro's Settings > External apps to share the conversation.".to_owned(),
      );
    }
    if config.agents.read_only || config.endpoint.tools == ExternalTools::Agents {
      return Err("Noberro isn't sharing its conversation. Check Settings > External apps.".to_owned());
    }
    let token = TokenFile::default_location().map_err(|_| "Couldn't locate Noberro's MCP token.")?;
    ask_host(config.endpoint.bind, listening, &token, request).await
  });
  Ok(McpServer::new(agents))
}

async fn serve(bind: SocketAddr, args: ToolArgs) -> io::Result<()> {
  let token = TokenFile::default_location()?;
  token.load_or_create()?;
  tracing::info!(file = %token.path().display(), "bearer token ready");
  let listener = tokio::net::TcpListener::bind(bind).await?;
  let address = listener.local_addr()?;
  tracing::info!("listening on http://{address}/mcp");
  let tools = standalone(args, Some(address)).await?;
  server::serve_http(listener, server::router(tools, token)).await
}

fn token(action: TokenAction) -> io::Result<()> {
  let file = TokenFile::default_location()?;
  let mut stdout = io::stdout().lock();
  match action {
    TokenAction::Show => writeln!(stdout, "{}", file.load_or_create()?),
    TokenAction::Rotate => {
      file.rotate()?;
      writeln!(
        stdout,
        "Wrote a new token to {}. Running servers accept only the new one from now on: run `noberro setup` again \
         for each client.",
        file.path().display()
      )
    }
  }
}

fn setup(harness: Option<Harness>, endpoint: &str) -> io::Result<()> {
  let token = TokenFile::default_location()?.load_or_create()?;
  let mut stdout = io::stdout().lock();
  if let Some(harness) = harness {
    return writeln!(stdout, "{}", harness.setup(endpoint, &token));
  }
  for harness in Harness::ALL {
    writeln!(stdout, "{} ({})", harness.label(), harness.id())?;
    writeln!(stdout, "  {}", harness.note())?;
    for line in harness.setup(endpoint, &token).lines() {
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
    assert_eq!(tools.hc, "/opt/hc");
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
