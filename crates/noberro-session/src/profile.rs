//! Inspect a profile's tools and write a proposed role without opening a session or saving any settings.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tracing::instrument::WithSubscriber as _;

pub use crate::prompts::profile::preset_role;
use crate::provider::{self, ProviderFactory, ProviderTool};
use crate::secrets::keys;
use crate::tools::{Registry, SourceFactory, hosted_tools};
use crate::{Config, ProfileConfig, Secrets, prompts};

// Room for a few thousand words per guide, with a bounded share of the model context across connectors.
const GUIDE_BYTES: usize = 24 * 1024;
const TOTAL_BYTES: usize = 96 * 1024;
// A guide is a short read on an already connected source. Don't make later picks wait for a full model call.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// A pick uses the stable connector id and original name, never the sanitized, possibly suffixed model name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceTool {
  /// Connector id in this profile.
  pub connector: String,
  /// Exact name listed by the server.
  pub name: String,
}

/// One available tool, with the connector's hints when supplied. Hints do not authorize calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolSummary {
  /// Display label of the tool source.
  pub source: String,
  /// Name the model can call.
  pub name: String,
  /// The tool's own description, treated as untrusted data.
  pub description: String,
  /// Whether the server marks the tool as read-only.
  pub read_only: Option<bool>,
  /// Whether the server marks the tool as destructive.
  pub destructive: Option<bool>,
  /// Whether the local input schema has no required properties.
  #[serde(skip)]
  pub no_arguments: bool,
  /// Present only for enabled local MCP tools that accept {} and are not marked destructive.
  #[serde(skip)]
  pub reference: Option<ReferenceTool>,
}

/// A quoted tool result, kept only for the generator request.
#[derive(Serialize)]
pub struct Reference {
  source: String,
  name: String,
  text: String,
  shortened: bool,
}

impl std::fmt::Debug for Reference {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("Reference")
      .field("name", &self.name)
      .finish_non_exhaustive()
  }
}

/// A fresh listing and the results of explicitly requested reads in selection order.
#[derive(Debug, Default)]
pub struct RoleTools {
  /// Tools offered to the conversation model.
  pub tools: Vec<ToolSummary>,
  /// Text for the role generator only.
  pub references: Vec<Reference>,
  /// Safe to show to the person. Never includes a server's error body.
  pub warnings: Vec<String>,
}

/// List tools once, read only the selected references and close every source. Pass no picks for discovery alone.
pub async fn prepare_role(
  config: &Config,
  profile: &ProfileConfig,
  picks: &[ReferenceTool],
  secrets: Arc<dyn Secrets>,
  sources: Arc<dyn SourceFactory>,
) -> RoleTools {
  let resolved = config.resolved_profile(profile);
  let registry = Registry::new();
  let statuses = registry.sync(sources.build(&resolved, secrets.as_ref())).await;
  let mut result = RoleTools {
    tools: registry.summaries(profile),
    ..RoleTools::default()
  };
  for status in statuses {
    if status.result.is_err() {
      result
        .warnings
        .push(format!("Could not list tools for {}.", status.label));
    }
  }
  result
    .read_references(&registry, picks)
    .with_subscriber(tracing::Dispatch::none())
    .await;
  registry.close_all().await;
  // A hosted connector is discovered by the provider, not by a local connection. Only its approved names are known.
  for tool in hosted_tools(&resolved, secrets.as_ref()) {
    if let ProviderTool::RemoteMcp {
      label, allowed_tools, ..
    } = tool
    {
      result.tools.extend(allowed_tools.into_iter().map(|name| ToolSummary {
        source: label.clone(),
        name,
        description: String::new(),
        read_only: None,
        destructive: None,
        no_arguments: false,
        reference: None,
      }));
    }
  }
  result
}

impl RoleTools {
  async fn read_references(&mut self, registry: &Registry, picks: &[ReferenceTool]) {
    let mut remaining = TOTAL_BYTES;
    for (index, pick) in picks.iter().enumerate() {
      if picks.iter().take(index).any(|previous| previous == pick) {
        continue;
      }
      let Some(tool) = self.tools.iter().find(|tool| tool.reference.as_ref() == Some(pick)) else {
        self
          .warnings
          .push(format!("{} is no longer available as a reference.", pick.name));
        continue;
      };
      let limit = remaining.min(GUIDE_BYTES);
      if limit == 0 {
        self
          .warnings
          .push(format!("{} skipped: reference limit reached.", tool.name));
        continue;
      }
      let reason = match tokio::time::timeout(READ_TIMEOUT, registry.reference(&tool.name, limit)).await {
        Err(_) => "timed out",
        Ok(None) => "the call failed",
        Ok(Some(text)) if text.trim().is_empty() => "no text returned",
        Ok(Some(mut text)) => {
          let shortened = text.len() > limit;
          if shortened {
            text.truncate(text.floor_char_boundary(limit));
            self.warnings.push(format!("{} was shortened.", tool.name));
          }
          remaining -= text.len();
          self.references.push(Reference {
            source: tool.source.clone(),
            name: tool.name.clone(),
            text,
            shortened,
          });
          continue;
        }
      };
      self.warnings.push(format!("Could not read {}: {reason}.", tool.name));
    }
  }
}

/// Return a proposed role for the person to review. The caller decides whether to save it.
pub async fn generate_role(
  profile: &ProfileConfig,
  brief: &str,
  tools: &[ToolSummary],
  references: &[Reference],
  secrets: Arc<dyn Secrets>,
  providers: Arc<dyn ProviderFactory>,
) -> Result<String, String> {
  #[derive(Serialize)]
  struct Input<'a> {
    preset: &'static str,
    request: &'a str,
    tools: &'a [ToolSummary],
    references: &'a [Reference],
  }
  let provider = &profile.provider;
  let info = provider::info(provider).ok_or_else(|| format!("Unknown provider: {provider}."))?;
  let key = secrets
    .get(&keys::api_key(provider))
    .filter(|key| !key.trim().is_empty())
    .ok_or_else(|| format!("Add your {} API key before generating a role.", info.name))?;
  let model = providers
    .writer_text(provider, key, info.text_model.to_owned(), Some("high".to_owned()))
    .ok_or_else(|| format!("{} cannot generate a role.", info.name))?;
  let input = serde_json::to_string(&Input {
    preset: preset_role(profile.template),
    request: brief,
    tools,
    references,
  })
  .map_err(|error| error.to_string())?;
  model
    .complete(prompts::profile::GENERATE_ROLE, &input)
    .with_subscriber(tracing::Dispatch::none())
    .await
}
