//! Settings: a versionless TOML file at `<config dir>/noberro/config.toml`.
//!
//! Every field has a default, so a missing file or a partial one loads; unknown keys are ignored. Secrets (API keys,
//! MCP header values) are never stored here: see [`crate::secrets`].
//!
//! ```toml
//! provider = "xai"
//! hotkey = "Ctrl+Alt+Space"
//!
//! [providers.xai]
//! model = "grok-voice-latest"
//! voice = "eve"
//! web_search = true
//! x_search = true
//! # vision_model = "grok-4.7" # looks at the screen; absent: the provider's best image model
//!
//! [providers.openai]         # used when provider = "openai"; both blocks can be present
//! model = "gpt-live-1.1"
//! backend_model = "gpt-6.3-astra" # the model delegated work (reasoning, tools) runs on
//! voice = "marin"
//! web_search = true
//!
//! [providers.meta]           # used when provider = "meta" (Muse)
//! model = "muse-realtime-voice-1.0"
//! backend_model = "muse-spark-1.3"
//! voice = "jade"
//! web_search = true
//!
//! [audio]
//! keep_ready = false          # keep the microphone open between sessions so Talk starts at once
//! start_tone = "blip"         # the chirp when you open a conversation: off, blip, pip, rise, step, double, climb, lift
//!
//! [screen]
//! enabled = true              # look_at_screen and show_screen_to_agent
//!
//! [agents]
//! enabled = true
//! read_only = false
//! # default_program = "claude" # what start_agent runs when the person names no program; absent: ask them
//! # project_folders = ["~/Projects", "~/Projects/studio"] # look for Git projects one level inside each folder
//!
//! [endpoint]
//! enabled = false
//! tools = "ask"               # ask: shared conversation, all: both, agents: direct tools only
//! bind = "127.0.0.1:3040"
//!
//! [remote]
//! enabled = false             # serve paired phones, watches, and cars (`noberro pair`)
//! tailcat = false             # also accept paired iPhones over Tailcat, which can use public relays
//! bind = "0.0.0.0:3440"
//! hosts = ["studio.tail1234.ts.net"] # more addresses a pairing offer names first, such as a VPN's
//!
//! [[mcp_servers]]
//! label = "home"
//! url = "http://10.0.0.2:8123/mcp"
//! headers = ["Authorization"] # values live in the keychain
//! enabled = false             # turn on the connector separately from its tools
//! enabled_tools = []          # tool names to share
//! hosted_approved = []        # route = "provider" only: names from enabled_tools the provider may call on its own
//! all_tools = false           # share every tool, including new ones; never with route = "provider"
//! watch_tool = "watch_updates"
//! ```

use std::collections::BTreeMap;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use noberro_agents::ExternalTools;
use noberro_agents::hc::{HcClient, HcConfig};
use serde::{Deserialize, Serialize};

use crate::audio::AudioConfig;
use crate::tone::StartTone;

/// The provider used when the file names none.
pub const DEFAULT_PROVIDER: &str = "xai";

/// Why the config could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
  /// Reading or writing the file failed.
  #[error("{path}: {source}")]
  Io {
    /// The file.
    path: PathBuf,
    /// The failure.
    source: std::io::Error,
  },
  /// The file is not valid TOML for this schema.
  #[error("{path}: {source}")]
  Parse {
    /// The file.
    path: PathBuf,
    /// The failure.
    source: Box<toml::de::Error>,
  },
  /// The config could not be written as TOML.
  #[error("could not write the config as TOML: {0}")]
  Serialize(#[from] toml::ser::Error),
}

/// Everything Noberro keeps between runs, except secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
  /// The voice provider in use, such as `xai`.
  pub provider: String,
  /// The global hotkey that toggles a session, such as `Ctrl+Alt+Space`.
  pub hotkey: String,
  /// The person's own preferences for the session. They are added to the built-in rules ([`crate::prompts`]) and never
  /// replace them; absent means none. A file saved by an older version can hold a copy of the whole built-in prompt:
  /// the text is kept as it is so the person can review it, and its old rules are not used.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub instructions: Option<String>,
  /// How a catch-up is told; absent means the built-in way ([`crate::prompts::AGENT_BRIEFING`]).
  #[serde(skip_serializing_if = "Option::is_none")]
  pub catch_up_instructions: Option<String>,
  /// Per-provider voice settings, keyed by provider id. What a block leaves out takes that provider's defaults.
  #[serde(deserialize_with = "providers_from_file")]
  pub providers: BTreeMap<String, ProviderSettings>,
  /// Microphone and speakers: the engine, the devices, the processing, and whether audio stays ready.
  pub audio: AudioSettings,
  /// The built-in herdr-core agent tools.
  pub agents: AgentsSettings,
  /// The optional MCP server for external apps.
  pub endpoint: EndpointSettings,
  /// Paired devices (a phone, a watch, a car) that talk through this computer's session.
  pub remote: RemoteSettings,
  /// MCP servers whose tools the session offers.
  pub mcp_servers: Vec<McpServerConfig>,
  /// Desktop preferences, including how the host delivers updates outside a voice conversation.
  pub app: AppSettings,
  /// Seeing the screen: the `look_at_screen` and `show_screen_to_agent` tools.
  pub screen: ScreenSettings,
  /// Showing the agents the assistant talks about in the Herdr app window.
  pub herdr_app: HerdrAppSettings,
}

impl Default for Config {
  fn default() -> Self {
    Self {
      provider: DEFAULT_PROVIDER.to_owned(),
      hotkey: "Ctrl+Alt+Space".to_owned(),
      instructions: None,
      catch_up_instructions: None,
      providers: BTreeMap::from([(
        DEFAULT_PROVIDER.to_owned(),
        ProviderSettings::default_for(DEFAULT_PROVIDER),
      )]),
      audio: AudioSettings::default(),
      agents: AgentsSettings::default(),
      endpoint: EndpointSettings::default(),
      remote: RemoteSettings::default(),
      mcp_servers: Vec::new(),
      app: AppSettings::default(),
      screen: ScreenSettings::default(),
      herdr_app: HerdrAppSettings::default(),
    }
  }
}

/// `[audio]`: how to open audio, and whether it stays open between sessions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
  /// The engine, the devices, and the processing.
  #[serde(flatten)]
  pub io: AudioConfig,
  /// Keep audio open between sessions so a session starts at once. The system shows its microphone indicator the
  /// whole time.
  pub keep_ready: bool,
  /// The tone played when a person opens a conversation; [`StartTone::Off`] for none.
  pub start_tone: StartTone,
}

/// Seeing the screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenSettings {
  /// Offer the screen tools.
  pub enabled: bool,
}

impl Default for ScreenSettings {
  fn default() -> Self {
    Self { enabled: true }
  }
}

/// How to deliver agent alerts when voice isn't already open.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentDelivery {
  /// Add a chat summary and notify the person without starting voice.
  #[default]
  Notifications,
  /// Open voice and announce the update.
  Speech,
  /// Show a notification and open voice for the same update.
  Both,
}

/// Desktop preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
  /// Show the floating panel with the phase, levels, and transcript while a session is open.
  pub hud: bool,
  /// Global shortcut for the shared chat window. An empty string disables it.
  pub chat_hotkey: String,
  /// Global shortcut to switch between the floating panel and the orb. An empty string disables it.
  #[serde(skip_serializing_if = "String::is_empty")]
  pub orb_hotkey: String,
  /// A global shortcut that asks for a spoken catch-up ([`crate::Session::brief`]); blank means none.
  #[serde(skip_serializing_if = "String::is_empty")]
  pub brief_hotkey: String,
  /// A global shortcut that turns Watch on and off ([`crate::Session::set_watch`]); blank means none.
  #[serde(skip_serializing_if = "String::is_empty")]
  pub watch_hotkey: String,
  /// A global shortcut that mutes or unmutes the microphone; blank means none.
  #[serde(skip_serializing_if = "String::is_empty")]
  pub mute_hotkey: String,
  /// A global shortcut that starts a new conversation, once confirmed; blank means none.
  #[serde(skip_serializing_if = "String::is_empty")]
  pub new_conversation_hotkey: String,
  /// A global shortcut that opens the Context window; blank means none.
  #[serde(skip_serializing_if = "String::is_empty")]
  pub context_hotkey: String,
  /// A global shortcut that opens Settings; blank means none.
  #[serde(skip_serializing_if = "String::is_empty")]
  pub settings_hotkey: String,
  /// Record conversations in full in the log, for troubleshooting: transcripts, tool and MCP calls with their
  /// arguments and results, the prompts, the provider's wire events, and what the session derives from them
  /// ([`crate::logging`]). Off by default. Credentials are never logged.
  pub debug_logs: bool,
  /// Pause media other apps are playing while a conversation is open, and resume it when the conversation ends.
  /// Off by default.
  pub pause_media: bool,
  /// Delivery for Watch and scheduled checks. Changing this never enables Watch.
  pub agent_delivery: AgentDelivery,
}

impl Default for AppSettings {
  fn default() -> Self {
    Self {
      hud: true,
      chat_hotkey: "Ctrl+Alt+C".to_owned(),
      orb_hotkey: String::new(),
      brief_hotkey: String::new(),
      watch_hotkey: String::new(),
      mute_hotkey: String::new(),
      new_conversation_hotkey: String::new(),
      context_hotkey: String::new(),
      settings_hotkey: String::new(),
      debug_logs: false,
      pause_media: false,
      agent_delivery: AgentDelivery::default(),
    }
  }
}

/// Voice settings of one provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderSettings {
  /// The realtime voice model.
  pub model: String,
  /// The voice.
  pub voice: String,
  /// A BCP-47 language code that biases transcription; absent means automatic.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub language_hint: Option<String>,
  /// Whether to give the model extra time to reason. Absent when the provider always reasons.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub reasoning: Option<bool>,
  /// Offer the provider's own web search (with image understanding where the provider has it). On by default.
  pub web_search: bool,
  /// Offer the provider's own X search (with image understanding where the provider has it). On by default.
  pub x_search: bool,
  /// How fast the voice speaks, where the provider can change it ([`crate::provider::ProviderInfo::speed`]).
  #[serde(skip_serializing_if = "Speed::is_normal")]
  pub speed: Speed,
  /// The model delegated work runs on, where the provider has one
  /// ([`crate::provider::ProviderInfo::backend_models`]); empty otherwise.
  #[serde(skip_serializing_if = "String::is_empty")]
  pub backend_model: String,
  /// The image model that describes screen captures; absent means the provider's best
  /// ([`crate::provider::ProviderInfo::vision_model`]).
  #[serde(skip_serializing_if = "Option::is_none")]
  pub vision_model: Option<String>,
}

/// A speaking speed: a multiplier of the voice's normal pace, kept within [`Speed::MIN`] and [`Speed::MAX`] (the
/// range xAI's realtime voice accepts) to the hundredth. Written as a number, such as `1.25`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Speed(u16);

impl Speed {
  /// The voice's own pace.
  pub const NORMAL: Self = Self(100);
  /// The slowest speed.
  pub const MIN: Self = Self(70);
  /// The fastest speed.
  pub const MAX: Self = Self(150);
  /// The choices settings offer.
  pub const PRESETS: [Self; 4] = [Self(75), Self(100), Self(125), Self(150)];

  /// `multiplier` within [`Speed::MIN`] and [`Speed::MAX`], to the hundredth; normal when it is not a number.
  pub fn new(multiplier: f64) -> Self {
    if !multiplier.is_finite() {
      return Self::NORMAL;
    }
    let hundredths = (multiplier * 100.0)
      .round()
      .clamp(f64::from(Self::MIN.0), f64::from(Self::MAX.0));
    #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      clippy::as_conversions,
      reason = "clamped to 70..=150 and rounded just above"
    )]
    Self(hundredths as u16)
  }

  /// The multiplier.
  pub fn value(self) -> f64 {
    f64::from(self.0) / 100.0
  }

  /// In hundredths, for exact arithmetic.
  pub const fn hundredths(self) -> u16 {
    self.0
  }

  /// Whether it is the voice's own pace.
  pub fn is_normal(&self) -> bool {
    *self == Self::NORMAL
  }

  /// As people read it: `1.25x`, `1x`.
  pub fn label(self) -> String {
    format!("{}x", self.value())
  }
}

impl Default for Speed {
  fn default() -> Self {
    Self::NORMAL
  }
}

impl Serialize for Speed {
  fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64(self.value())
  }
}

impl<'de> Deserialize<'de> for Speed {
  fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    f64::deserialize(deserializer).map(Self::new)
  }
}

impl ProviderSettings {
  /// The defaults for `provider`.
  pub fn default_for(provider: &str) -> Self {
    match provider {
      "xai" => Self {
        model: "grok-voice-latest".to_owned(),
        voice: "eve".to_owned(),
        language_hint: None,
        reasoning: None,
        web_search: true,
        x_search: true,
        speed: Speed::NORMAL,
        backend_model: String::new(),
        vision_model: None,
      },
      "openai" => Self {
        model: first(crate::provider::openai::VOICE_MODELS),
        voice: crate::provider::openai::DEFAULT_VOICE.to_owned(),
        language_hint: None,
        reasoning: Some(false),
        web_search: true,
        x_search: false,
        speed: Speed::NORMAL,
        backend_model: first(crate::provider::openai::BACKEND_MODELS),
        vision_model: None,
      },
      "meta" => Self {
        model: first(crate::provider::meta::VOICE_MODELS),
        voice: crate::provider::meta::DEFAULT_VOICE.to_owned(),
        language_hint: None,
        reasoning: Some(false),
        web_search: true,
        x_search: false,
        speed: Speed::NORMAL,
        backend_model: first(crate::provider::meta::BACKEND_MODELS),
        vision_model: None,
      },
      _ => Self {
        model: String::new(),
        voice: String::new(),
        language_hint: None,
        reasoning: None,
        web_search: false,
        x_search: false,
        speed: Speed::NORMAL,
        backend_model: String::new(),
        vision_model: None,
      },
    }
  }
}

fn first(models: &[&str]) -> String {
  models.first().copied().unwrap_or_default().to_owned()
}

/// A text the person wrote, trimmed; `None` when absent or blank.
fn own_text(text: Option<&str>) -> Option<&str> {
  text.map(str::trim).filter(|text| !text.is_empty())
}

/// `[providers.<id>]` blocks, each over the defaults of its own provider rather than the default provider's.
fn providers_from_file<'de, D: serde::Deserializer<'de>>(
  deserializer: D,
) -> Result<BTreeMap<String, ProviderSettings>, D::Error> {
  #[derive(Deserialize)]
  struct Block {
    model: Option<String>,
    voice: Option<String>,
    language_hint: Option<String>,
    reasoning: Option<bool>,
    web_search: Option<bool>,
    x_search: Option<bool>,
    speed: Option<Speed>,
    backend_model: Option<String>,
    vision_model: Option<String>,
  }
  let blocks = BTreeMap::<String, Block>::deserialize(deserializer)?;
  Ok(
    blocks
      .into_iter()
      .map(|(id, block)| {
        let defaults = ProviderSettings::default_for(&id);
        let settings = ProviderSettings {
          model: block.model.unwrap_or(defaults.model),
          voice: block.voice.unwrap_or(defaults.voice),
          language_hint: block.language_hint.or(defaults.language_hint),
          reasoning: defaults.reasoning.map(|default| block.reasoning.unwrap_or(default)),
          web_search: block.web_search.unwrap_or(defaults.web_search),
          x_search: block.x_search.unwrap_or(defaults.x_search),
          speed: block.speed.unwrap_or(defaults.speed),
          backend_model: block.backend_model.unwrap_or(defaults.backend_model),
          vision_model: block.vision_model.or(defaults.vision_model),
        };
        (id, settings)
      })
      .collect(),
  )
}

impl Default for ProviderSettings {
  fn default() -> Self {
    Self::default_for(DEFAULT_PROVIDER)
  }
}

/// `[herdr_app]`: the Herdr app window.
///
/// `start_agent` always starts agents there, through `program` and `home`, whatever `enabled` says; `enabled` governs
/// only the rest: showing the agents the assistant talks about there, and telling the assistant which agent is in front
/// there when a conversation opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HerdrAppSettings {
  /// Peek at the agent an answer is about, list the agents of a brief, offer the `show_agent` tool, and tell the
  /// assistant, when a conversation opens, which agent is in front in the window.
  pub enabled: bool,
  /// Focus each agent in the window as the voice reaches it, instead of peeking and marking.
  pub auto_focus: bool,
  /// The `herdr-app` executable.
  pub program: String,
  /// The Herdr app home (`HERDR_APP_HOME`); absent means the app's own default.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub home: Option<PathBuf>,
}

impl Default for HerdrAppSettings {
  fn default() -> Self {
    Self {
      enabled: true,
      auto_focus: false,
      program: "herdr-app".to_owned(),
      home: None,
    }
  }
}

impl HerdrAppSettings {
  /// The window's `herdr-app` command, with this home.
  pub fn window(&self) -> noberro_agents::Window {
    noberro_agents::Window::new(self.program.clone(), self.home.clone())
  }
}

/// The built-in agent tools.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentsSettings {
  /// Offer the agent tools to the voice model.
  pub enabled: bool,
  /// Offer only the tools that list and read.
  pub read_only: bool,
  /// The hc executable.
  pub hc: String,
  /// The program `start_agent` runs when the person asks for an agent without naming one: a template name or a
  /// command line. Absent: the model asks the person which program to start.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub default_program: Option<String>,
  /// Search these folders for direct subfolders with a `.git` file or directory when starting an agent by name.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub project_folders: Vec<String>,
}

impl AgentsSettings {
  /// The same agent tools for the voice session and its optional MCP endpoint.
  pub fn tools(&self, window: noberro_agents::Window) -> noberro_agents::Agents {
    let hc = HcClient::new(HcConfig::new(self.hc.clone()));
    noberro_agents::Agents::new(hc, window, self.read_only)
      .with_default_program(self.default_program())
      .with_project_folders(self.project_folders.clone())
  }

  /// The default program, trimmed; none when absent or blank.
  pub fn default_program(&self) -> Option<String> {
    self
      .default_program
      .as_deref()
      .map(str::trim)
      .filter(|program| !program.is_empty())
      .map(str::to_owned)
  }
}

impl Default for AgentsSettings {
  fn default() -> Self {
    Self {
      enabled: true,
      read_only: false,
      hc: "hc".to_owned(),
      default_program: None,
      project_folders: Vec::new(),
    }
  }
}

/// The optional MCP endpoint for other apps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EndpointSettings {
  /// Serve the endpoint while Noberro runs.
  pub enabled: bool,
  /// Which tools other apps can use. Read-only access always excludes the shared conversation.
  pub tools: ExternalTools,
  /// Address and port to listen on.
  pub bind: SocketAddr,
}

impl Default for EndpointSettings {
  fn default() -> Self {
    Self {
      enabled: false,
      tools: ExternalTools::default(),
      bind: SocketAddr::from(([127, 0, 0, 1], 3040)),
    }
  }
}

/// `[remote]`: the listener paired devices talk to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteSettings {
  /// Serve paired devices while Noberro runs.
  pub enabled: bool,
  /// Also accept paired iPhones over Tailcat while the listener is enabled.
  pub tailcat: bool,
  /// Address and port to listen on.
  pub bind: SocketAddr,
  /// Addresses or host names a pairing offer names before the ones found on this computer, such as a VPN address.
  pub hosts: Vec<String>,
}

impl Default for RemoteSettings {
  fn default() -> Self {
    Self {
      enabled: false,
      tailcat: false,
      bind: SocketAddr::from(([0, 0, 0, 0], 3440)),
      hosts: Vec::new(),
    }
  }
}

/// How an MCP server is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpKind {
  /// Streamable HTTP at `url`.
  #[default]
  Http,
  /// A local command speaking MCP on stdin and stdout.
  Stdio,
}

/// Who talks to an MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpRoute {
  /// This computer connects and runs the tools (local and private servers, stdio servers).
  #[default]
  Local,
  /// The voice provider connects from its cloud (public HTTP servers only).
  Provider,
}

/// One MCP connector. Both the connector and its tools start off.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerConfig {
  /// Short name; tool names become `<label>__<tool>`.
  pub label: String,
  /// How it is reached.
  pub kind: McpKind,
  /// The Streamable HTTP address (`http` kind).
  #[serde(skip_serializing_if = "Option::is_none")]
  pub url: Option<String>,
  /// The program to run (`stdio` kind).
  #[serde(skip_serializing_if = "Option::is_none")]
  pub command: Option<String>,
  /// Its arguments (`stdio` kind).
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub args: Vec<String>,
  /// Extra environment for the program (`stdio` kind).
  #[serde(skip_serializing_if = "BTreeMap::is_empty")]
  pub env: BTreeMap<String, String>,
  /// Names of the HTTP headers sent with every request; their values are secrets
  /// ([`crate::secrets::keys::mcp_header`]).
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub headers: Vec<String>,
  /// Who connects to it.
  pub route: McpRoute,
  /// Tools selected by their original names. An empty list selects none. On the provider route a name also has to be
  /// in `hosted_approved`.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub enabled_tools: Vec<String>,
  /// The names from `enabled_tools` the person approved for the provider route, where the provider calls them from its
  /// cloud and Noberro can neither check nor stop a call. A selection made for this computer grants nothing there.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub hosted_approved: Vec<String>,
  /// Offer every tool, including ones added later. Only for the local route: with the provider route it blocks the
  /// connector until tools are chosen by name.
  pub all_tools: bool,
  /// A local tool that long-polls for updates (`{cursor?, wait_seconds}` in, `{cursor, updates[]}` out).
  /// It runs in the background and stays out of the local tool list even with `all_tools`.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub watch_tool: Option<String>,
  /// Off keeps the entry without using it.
  pub enabled: bool,
}

/// Longest MCP server label, so `<label>__<tool>` keeps room for the tool's own name within
/// [`crate::tools::MAX_NAME`].
pub const MAX_LABEL: usize = 24;

impl McpServerConfig {
  /// Whether the local selection includes `name`. Settings can list tools even when the connector is off.
  pub fn offers_local_tool(&self, name: &str) -> bool {
    self.watch_tool.as_deref() != Some(name) && (self.all_tools || self.enabled_tools.iter().any(|tool| tool == name))
  }

  /// The tools a voice provider may call on its own: the selected names the person also approved. Empty unless this is
  /// an HTTP server on the provider route. A grant of all tools or a name with a wildcard grants nothing.
  pub fn hosted_tools(&self) -> Vec<String> {
    if !self.is_hosted() || self.all_tools {
      return Vec::new();
    }
    self
      .enabled_tools
      .iter()
      .filter(|name| !name.trim().is_empty() && !name.contains('*') && self.hosted_approved.contains(name))
      .cloned()
      .collect()
  }

  /// What the person has to review before a voice provider gets everything this entry asks for, or `None`.
  pub fn hosted_review(&self) -> Option<&'static str> {
    if !self.is_hosted() {
      None
    } else if self.all_tools {
      Some("All tools can no longer be shared with a voice provider: turn on the ones it may use")
    } else if self.hosted_tools().len() < self.enabled_tools.len() {
      Some("Some tools still need your approval for a voice provider: turn on the ones it may use")
    } else {
      None
    }
  }

  fn is_hosted(&self) -> bool {
    self.kind == McpKind::Http && self.route == McpRoute::Provider
  }

  /// Why `label` cannot name a server next to servers labeled `others`, or `None` when it can. A label prefixes tool
  /// names and keys header secrets ([`crate::secrets::keys::mcp_header`]), so it is short, uses only letters, digits,
  /// `-`, and `_`, and is unique ignoring case.
  pub fn label_problem<'a>(label: &str, others: impl IntoIterator<Item = &'a str>) -> Option<String> {
    if label.is_empty() {
      return Some("Give the connector a label.".to_owned());
    }
    if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
      return Some(format!("{label} can use only letters, digits, - and _."));
    }
    if label.chars().count() > MAX_LABEL {
      return Some(format!("Keep the label to {MAX_LABEL} characters."));
    }
    others
      .into_iter()
      .any(|other| other.eq_ignore_ascii_case(label))
      .then(|| format!("Another connector is already labeled {label}."))
  }
}

impl Config {
  /// The config file: `<config dir>/noberro/config.toml`.
  pub fn path() -> PathBuf {
    dirs::config_dir()
      .unwrap_or_else(|| PathBuf::from("."))
      .join("noberro")
      .join("config.toml")
  }

  /// Loads [`Config::path`]; a missing file gives the defaults.
  pub fn load() -> Result<Self, ConfigError> {
    Self::load_from(&Self::path())
  }

  /// Saves to [`Config::path`].
  pub fn save(&self) -> Result<(), ConfigError> {
    self.save_to(&Self::path())
  }

  /// Loads `path`; a missing file gives the defaults.
  pub fn load_from(path: &Path) -> Result<Self, ConfigError> {
    let text = match std::fs::read_to_string(path) {
      Ok(text) => text,
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
      Err(source) => {
        return Err(ConfigError::Io {
          path: path.to_owned(),
          source,
        });
      }
    };
    Self::parse(&text).map_err(|source| ConfigError::Parse {
      path: path.to_owned(),
      source: Box::new(source),
    })
  }

  /// Parses TOML text.
  pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
    toml::from_str(text)
  }

  /// This config as TOML text.
  pub fn to_toml(&self) -> Result<String, ConfigError> {
    Ok(toml::to_string_pretty(self)?)
  }

  /// Writes `path` atomically: a temporary file in the same folder, then a rename over the old one.
  pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
    let text = self.to_toml()?;
    if std::fs::read_to_string(path).is_ok_and(|current| current == text) {
      // Nothing changed: leave the file and its time alone, so nothing watching it reacts.
      return Ok(());
    }
    let io = |source| ConfigError::Io {
      path: path.to_owned(),
      source,
    };
    let dir = path
      .parent()
      .filter(|dir| !dir.as_os_str().is_empty())
      .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(io)?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(io)?;
    file.write_all(text.as_bytes()).map_err(io)?;
    file.as_file().sync_all().map_err(io)?;
    file.persist(path).map_err(|error| io(error.error))?;
    Ok(())
  }

  /// The settings of the provider in use, or its defaults when the file has none.
  pub fn provider_settings(&self) -> ProviderSettings {
    self
      .providers
      .get(&self.provider)
      .cloned()
      .unwrap_or_else(|| ProviderSettings::default_for(&self.provider))
  }

  /// The person's own preferences for the session, trimmed; `None` when absent or blank. They add to the built-in
  /// rules and never replace them.
  pub fn own_instructions(&self) -> Option<&str> {
    own_text(self.instructions.as_deref())
  }

  /// The person's own way to tell a catch-up, trimmed; `None` when absent or blank, which means the built-in one.
  pub fn own_catch_up(&self) -> Option<&str> {
    own_text(self.catch_up_instructions.as_deref())
  }

  /// The image model for screen captures: the one set for the provider in use, else that provider's best, else none.
  pub fn vision_model(&self) -> Option<String> {
    self
      .provider_settings()
      .vision_model
      .filter(|model| !model.trim().is_empty())
      .or_else(|| crate::provider::info(&self.provider).map(|info| info.vision_model.to_owned()))
  }

  /// The enabled MCP servers.
  pub fn enabled_servers(&self) -> impl Iterator<Item = &McpServerConfig> {
    self.mcp_servers.iter().filter(|server| server.enabled)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn speed_is_a_number_clamped_to_the_provider_range_and_left_out_when_normal() {
    let speed = |text: &str| {
      toml::from_str::<ProviderSettings>(&format!("speed = {text}"))
        .unwrap()
        .speed
    };
    assert_eq!(speed("1.25"), Speed::new(1.25));
    assert_eq!(speed("1"), Speed::NORMAL, "an integer works");
    assert_eq!(speed("3.0"), Speed::MAX);
    assert_eq!(speed("0.2"), Speed::MIN);
    assert_eq!(speed("1.1").label(), "1.1x", "a value off the presets still works");
    assert_eq!(Speed::PRESETS.map(Speed::label), ["0.75x", "1x", "1.25x", "1.5x"]);
    let mut settings = ProviderSettings::default();
    assert!(!toml::to_string(&settings).unwrap().contains("speed"));
    settings.speed = Speed::new(1.5);
    let written = toml::to_string(&settings).unwrap();
    assert!(written.contains("speed = 1.5"), "{written}");
    assert_eq!(toml::from_str::<ProviderSettings>(&written).unwrap(), settings);
  }

  #[test]
  fn labels_are_plain_short_and_unique_ignoring_case() {
    assert_eq!(McpServerConfig::label_problem("home-assistant_2", ["files"]), None);
    assert!(McpServerConfig::label_problem("", []).is_some());
    assert!(McpServerConfig::label_problem("my server", []).is_some());
    assert!(McpServerConfig::label_problem("a/b", []).is_some());
    assert!(McpServerConfig::label_problem(&"x".repeat(MAX_LABEL + 1), []).is_some());
    assert_eq!(McpServerConfig::label_problem(&"x".repeat(MAX_LABEL), []), None);
    let taken = McpServerConfig::label_problem("Files", ["docs", "files"]).unwrap();
    assert!(taken.contains("Files"));
  }

  #[test]
  fn each_provider_block_takes_its_own_defaults_and_both_can_be_configured() {
    let text = r#"
      provider = "openai"
      [providers.xai]
      voice = "ara"
      reasoning = false
      [providers.openai]
      voice = "halo"
      reasoning = true
    "#;
    let config = Config::parse(text).unwrap();
    let openai = config.provider_settings();
    assert_eq!(openai.voice, "halo");
    assert_eq!(openai.model, "gpt-live-1.1");
    assert_eq!(openai.backend_model, "gpt-6.3-astra");
    assert!(openai.web_search && !openai.x_search, "OpenAI has no X search");
    assert_eq!(openai.reasoning, Some(true));
    let xai = &config.providers["xai"];
    assert_eq!((xai.voice.as_str(), xai.model.as_str()), ("ara", "grok-voice-latest"));
    assert_eq!(xai.backend_model, "");
    assert_eq!(xai.reasoning, None, "a saved off switch cannot disable xAI reasoning");

    let saved = toml::to_string_pretty(&config).unwrap();
    assert!(
      !saved.contains("reasoning = false"),
      "the xAI switch is not written back"
    );
    assert!(
      !saved.contains("backend_model = \"\""),
      "an empty backend model is left out: {saved}"
    );
    assert_eq!(Config::parse(&saved).unwrap(), config);

    let unset = Config::parse("provider = \"openai\"").unwrap();
    assert_eq!(unset.provider_settings(), ProviderSettings::default_for("openai"));
    assert_eq!(unset.vision_model().as_deref(), Some("gpt-6.3-astra"));

    let only_xai = Config::parse("[providers.xai]\nvoice = \"ara\"").unwrap();
    assert_eq!(only_xai.provider, "xai", "a file that names no provider still uses xAI");
    assert_eq!(only_xai.provider_settings().model, "grok-voice-latest");
    assert!(!only_xai.providers.contains_key("openai"));
  }

  #[test]
  fn a_muse_block_takes_muse_defaults_and_survives_a_save() {
    let config = Config::parse("provider = \"meta\"\n[providers.meta]\nreasoning = true").unwrap();
    let muse = config.provider_settings();
    assert_eq!(
      (muse.model.as_str(), muse.backend_model.as_str(), muse.voice.as_str()),
      ("muse-realtime-voice-1.0", "muse-spark-1.3", "jade")
    );
    assert!(muse.web_search && !muse.x_search, "Muse has no X search");
    assert_eq!(muse.reasoning, Some(true));
    assert_eq!(config.vision_model().as_deref(), Some("muse-spark-1.3"));
    let saved = toml::to_string_pretty(&config).unwrap();
    assert_eq!(Config::parse(&saved).unwrap(), config);
  }

  #[test]
  fn a_vision_model_stays_with_its_provider() {
    let mut config = Config::parse("provider = \"xai\"\n\n[providers.xai]\nvision_model = \"grok-custom\"").unwrap();
    assert_eq!(config.vision_model().as_deref(), Some("grok-custom"));
    config.provider = "openai".to_owned();
    assert_eq!(config.vision_model().as_deref(), Some("gpt-6.3-astra"));
    let mut saved = Config::parse(&config.to_toml().unwrap()).unwrap();
    saved.provider = "xai".to_owned();
    assert_eq!(saved.vision_model().as_deref(), Some("grok-custom"));
  }

  #[test]
  fn an_empty_file_gives_the_defaults() {
    let config = Config::parse("").unwrap();
    assert_eq!(config, Config::default());
    assert_eq!(config.provider, "xai");
    let xai = config.provider_settings();
    assert_eq!(xai.model, "grok-voice-latest");
    assert_eq!(xai.voice, "eve");
    assert!(xai.web_search);
    assert!(xai.x_search);
    assert!(config.screen.enabled);
    assert_eq!(config.vision_model().as_deref(), Some("grok-4.7"));
    assert!(config.agents.enabled);
    assert_eq!(config.agents.default_program, None);
    assert!(!config.endpoint.enabled);
    assert_eq!(config.endpoint.bind.to_string(), "127.0.0.1:3040");
    assert_eq!(config.endpoint.tools, ExternalTools::Ask);
    assert!(!config.remote.enabled);
    assert_eq!(config.remote.bind.to_string(), "0.0.0.0:3440");
    assert_eq!(config.remote.hosts, Vec::<String>::new());
    assert!(config.app.hud);
    assert_eq!(config.app.orb_hotkey, "");
    assert!(!config.app.debug_logs, "debug logs are off until asked for");
    assert!(!config.app.pause_media, "media is left alone until asked for");
  }

  #[test]
  fn a_partial_file_keeps_defaults_for_the_rest_and_ignores_unknown_keys() {
    let config = Config::parse(
      r#"
        standby = true
        announce = "speak"
        future_setting = 3
        [audio]
        input_device = "Desk mic"
        keep_ready = true
        [providers.xai]
        voice = "ara"
        [remote]
        enabled = true
        [[mcp_servers]]
        label = "home"
        url = "http://10.0.0.2:8123/mcp"
      "#,
    )
    .unwrap();
    assert!(
      config.audio.keep_ready,
      "settings removed from the app (standby, announce) do not break loading"
    );
    assert_eq!(config.audio.io.input_device.as_deref(), Some("Desk mic"));
    assert!(
      config.audio.io.noise_suppression,
      "unmentioned audio settings take the defaults"
    );
    assert!(config.remote.enabled);
    assert!(!config.remote.tailcat, "existing listeners stay direct-only");
    let xai = config.provider_settings();
    assert_eq!(xai.voice, "ara");
    assert_eq!(xai.model, "grok-voice-latest");
    assert!(
      xai.web_search && xai.x_search,
      "unmentioned provider tools take the defaults"
    );
    let server = &config.mcp_servers[0];
    assert_eq!(server.kind, McpKind::Http);
    assert_eq!(server.route, McpRoute::Local);
    assert!(!server.enabled);
    assert!(!server.offers_local_tool("read"));
  }

  #[test]
  fn an_existing_endpoint_needs_explicit_permission_to_offer_direct_tools() {
    let saved = "[endpoint]\nenabled = true\n";
    assert_eq!(Config::parse(saved).unwrap().endpoint.tools, ExternalTools::Ask);
    for mode in ExternalTools::ALL {
      let toml = format!("{saved}tools = \"{}\"", mode.id());
      assert_eq!(Config::parse(&toml).unwrap().endpoint.tools, mode);
    }
    assert!(Config::parse("[endpoint]\ntools = 'unknown'").is_err());
  }

  #[test]
  fn local_tools_require_selection_and_never_include_the_watch_tool() {
    let mut server = McpServerConfig {
      enabled_tools: vec!["read".to_owned(), "watch".to_owned()],
      watch_tool: Some("watch".to_owned()),
      ..McpServerConfig::default()
    };
    assert!(server.offers_local_tool("read"));
    assert!(!server.offers_local_tool("write"));
    assert!(!server.offers_local_tool("watch"));
    server.all_tools = true;
    assert!(server.offers_local_tool("write"));
    assert!(!server.offers_local_tool("watch"));
  }

  #[test]
  fn a_voice_provider_only_gets_tools_approved_by_name() {
    let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
    let mut server = McpServerConfig {
      route: McpRoute::Provider,
      enabled_tools: names(&["read", "write"]),
      ..McpServerConfig::default()
    };
    assert_eq!(server.hosted_tools(), names(&[]), "a local selection grants nothing");
    assert!(server.hosted_review().is_some());
    server.hosted_approved = names(&["read", "unselected", "Write"]);
    assert_eq!(server.hosted_tools(), names(&["read"]));
    assert!(server.hosted_review().is_some(), "write still waits for approval");
    server.hosted_approved = server.enabled_tools.clone();
    assert_eq!(server.hosted_tools(), names(&["read", "write"]));
    assert_eq!(server.hosted_review(), None);

    server.all_tools = true;
    assert_eq!(
      server.hosted_tools(),
      names(&[]),
      "all tools includes ones nobody has seen"
    );
    assert!(server.hosted_review().is_some());
    server.all_tools = false;
    server.enabled_tools = names(&["*", "read_*", " "]);
    server.hosted_approved = server.enabled_tools.clone();
    assert_eq!(server.hosted_tools(), names(&[]));
    assert!(server.hosted_review().is_some());

    server.route = McpRoute::Local;
    assert_eq!((server.hosted_tools(), server.hosted_review()), (names(&[]), None));
  }

  #[test]
  fn save_and_load_round_trip_through_an_atomic_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("config.toml");
    let mut config = Config {
      instructions: Some("Be brief.".to_owned()),
      ..Config::default()
    };
    config.audio.io.input_device = Some("mic-7".to_owned());
    config.app.hud = false;
    config.app.chat_hotkey.clear();
    config.app.orb_hotkey = "Ctrl+Alt+O".to_owned();
    config.app.mute_hotkey = "Ctrl+Alt+M".to_owned();
    config.app.debug_logs = true;
    config.app.pause_media = true;
    config.agents.default_program = Some("codex --no-daemon".to_owned());
    config.agents.project_folders = vec!["~/Projects".to_owned(), "~/Projects/studio".to_owned()];
    config.endpoint.tools = ExternalTools::Agents;
    config.remote.enabled = true;
    config.remote.tailcat = true;
    config.mcp_servers.push(McpServerConfig {
      label: "files".to_owned(),
      kind: McpKind::Stdio,
      command: Some("files-mcp".to_owned()),
      args: vec!["--root".to_owned(), "/tmp".to_owned()],
      env: BTreeMap::from([("LEVEL".to_owned(), "2".to_owned())]),
      enabled: true,
      enabled_tools: vec!["read".to_owned()],
      watch_tool: Some("watch".to_owned()),
      ..McpServerConfig::default()
    });
    config.mcp_servers.push(McpServerConfig {
      label: "docs".to_owned(),
      url: Some("https://docs.example.com/mcp".to_owned()),
      headers: vec!["Authorization".to_owned()],
      route: McpRoute::Provider,
      enabled: true,
      enabled_tools: vec!["search".to_owned()],
      hosted_approved: vec!["search".to_owned()],
      ..McpServerConfig::default()
    });
    config.save_to(&path).unwrap();
    assert!(
      std::fs::read_to_string(&path)
        .unwrap()
        .contains("default_program = \"codex --no-daemon\""),
      "the default program is written under [agents]"
    );
    assert_eq!(Config::load_from(&path).unwrap(), config);
    config.audio.keep_ready = true;
    config.save_to(&path).unwrap();
    let reloaded = Config::load_from(&path).unwrap();
    assert!(reloaded.audio.keep_ready);
    assert_eq!(reloaded.audio.io.input_device.as_deref(), Some("mic-7"));
    assert!(!reloaded.app.hud);
    assert_eq!(reloaded.agents.default_program.as_deref(), Some("codex --no-daemon"));
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    reloaded.save_to(&path).unwrap();
    assert_eq!(
      std::fs::metadata(&path).unwrap().modified().unwrap(),
      modified,
      "saving equal settings leaves the file untouched"
    );
    let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap()).unwrap().collect();
    assert_eq!(leftovers.len(), 1, "no temporary files left behind");
  }

  #[test]
  fn a_missing_file_loads_as_defaults_and_bad_toml_names_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    assert_eq!(Config::load_from(&path).unwrap(), Config::default());
    std::fs::write(&path, "hotkey = maybe").unwrap();
    let error = Config::load_from(&path).unwrap_err().to_string();
    assert!(error.contains("config.toml"), "{error}");
  }

  #[test]
  fn blank_instructions_count_as_none() {
    let mut config = Config {
      instructions: Some("  \n".to_owned()),
      catch_up_instructions: Some("  \n".to_owned()),
      ..Config::default()
    };
    assert_eq!(config.own_catch_up(), None);
    config.catch_up_instructions = Some(" Failures first.\n".to_owned());
    assert_eq!(config.own_catch_up(), Some("Failures first."));
    assert_eq!(Config::parse(&config.to_toml().unwrap()).unwrap(), config);
    assert_eq!(config.own_instructions(), None);
    config.instructions = Some(" Be brief.\n".to_owned());
    assert_eq!(config.own_instructions(), Some("Be brief."));
  }

  #[test]
  fn a_blank_default_program_counts_as_none() {
    let mut config = Config::parse("[agents]\ndefault_program = \"  omp \"").unwrap();
    assert_eq!(config.agents.default_program().as_deref(), Some("omp"));
    config.agents.default_program = Some("   ".to_owned());
    assert_eq!(config.agents.default_program(), None);
  }

  #[test]
  fn an_unknown_provider_gets_empty_settings() {
    let config = Config {
      provider: "other".to_owned(),
      ..Config::default()
    };
    assert_eq!(config.provider_settings().model, "");
  }
}
