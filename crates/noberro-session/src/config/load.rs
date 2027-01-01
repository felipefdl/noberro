//! Distinguish a missing file from legacy and current documents before applying defaults.

use std::path::Path;

use serde::de::Error as _;
use toml::{Table, Value};

use super::{Config, ConfigError, DEFAULT_PROVIDER, Preset, ProfileConfig, WriterConfig};

/// Whether a successful load needs saving to establish the new file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadKind {
  /// No file existed. Persist the detected starter once.
  CleanInstall,
  /// The file used the released pre-profile schema.
  Migrated,
  /// The file already declares the assistant collection.
  Loaded,
}

/// A successfully validated file or the settings for a clean install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigLoad {
  /// Validated settings ready to use.
  pub config: Config,
  /// How these settings were obtained.
  pub kind: LoadKind,
}

impl Config {
  /// Load the standard path. An error must not be replaced with defaults.
  pub fn load() -> Result<ConfigLoad, ConfigError> {
    Self::load_from(&Self::path())
  }

  /// Load without writing. Only a missing file triggers first-run detection.
  pub fn load_from(path: &Path) -> Result<ConfigLoad, ConfigError> {
    Self::load_with(path, hc_available)
  }

  fn load_with(path: &Path, detect: impl FnOnce() -> bool) -> Result<ConfigLoad, ConfigError> {
    let text = match std::fs::read_to_string(path) {
      Ok(text) => text,
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
        let mut config = Self::default();
        if !detect() {
          let profile = ProfileConfig::preset_defaults(Preset::General);
          config.active_profile = Some(profile.id.clone());
          config.profiles = vec![profile];
        }
        return Ok(ConfigLoad {
          config,
          kind: LoadKind::CleanInstall,
        });
      }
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

  /// Parse an existing file, retaining whether migration was necessary.
  pub fn parse(text: &str) -> Result<ConfigLoad, toml::de::Error> {
    let mut root: Table = toml::from_str(text)?;
    let kind = if root.contains_key("profiles") || root.contains_key("writers") {
      if !root.contains_key("profiles") {
        return Err(toml::de::Error::custom("Add profiles = [] before the writer tables."));
      }
      LoadKind::Loaded
    } else {
      migrate(&mut root)?;
      LoadKind::Migrated
    };
    if let Some(profiles) = root.get_mut("profiles").and_then(Value::as_array_mut) {
      for profile in profiles.iter_mut().filter_map(Value::as_table_mut) {
        let template = profile.get("template").and_then(Value::as_str).unwrap_or("coding");
        let enabled = template == "coding";
        let confirm = matches!(template, "home" | "personal");
        table(profile, "herdr")?
          .entry("enabled")
          .or_insert(Value::Boolean(enabled));
        if confirm {
          profile.entry("confirmation").or_insert(Value::String("low".to_owned()));
        }
      }
    }
    let mut config: Self = root.try_into()?;
    config.validate_names().map_err(toml::de::Error::custom)?;
    config.active_profile = config.active().map(|profile| profile.id.clone());
    Ok(ConfigLoad { config, kind })
  }

  pub(super) fn validate_names(&self) -> Result<(), String> {
    validate_items(
      "profile",
      self
        .profiles
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str(), p.provider.as_str())),
    )?;
    validate_items(
      "writer",
      self
        .writers
        .iter()
        .map(|w| (w.id.as_str(), w.name.as_str(), w.provider.as_str())),
    )?;
    let mut ids = std::collections::HashSet::new();
    for profile in &self.profiles {
      profile.validate_buttons().map_err(|error| error.to_string())?;
      let mut labels = std::collections::HashSet::new();
      for server in &profile.connectors {
        if server.id.trim().is_empty() || server.id.contains('/') || !ids.insert(&server.id) {
          return Err("Each connector needs a unique id without slashes.".to_owned());
        }
        if let Some(error) = super::McpServerConfig::label_problem(&server.label, []) {
          return Err(error);
        }
        if !labels.insert(server.label.to_lowercase()) {
          return Err(format!("Another connector is already labeled {}.", server.label));
        }
      }
    }
    Ok(())
  }
}

pub(super) fn validate_id(kind: &str, id: &str) -> Result<(), String> {
  if id.is_empty()
    || id.len() > 64
    || !id
      .bytes()
      .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
  {
    return Err(format!(
      "The {kind} needs an id of 1 to 64 lowercase letters, digits, hyphens or underscores."
    ));
  }
  Ok(())
}

fn validate_items<'a>(kind: &str, items: impl Iterator<Item = (&'a str, &'a str, &'a str)>) -> Result<(), String> {
  let mut names = std::collections::HashSet::new();
  let mut ids = std::collections::HashSet::new();
  for (id, name, provider) in items {
    validate_id(kind, id)?;
    if !ids.insert(id) {
      return Err(format!("Duplicate {kind} id: {id}."));
    }
    if provider.trim().is_empty() {
      return Err(format!("Choose a provider for {name}."));
    }
    if let Some(problem) = super::name_problem(kind, name, []) {
      return Err(problem);
    }
    if !names.insert(name.trim().to_lowercase()) {
      return Err(format!("Another {kind} is already named {name}."));
    }
  }
  Ok(())
}

fn hc_available() -> bool {
  std::env::var_os("PATH").is_some_and(|paths| {
    std::env::split_paths(&paths).any(|dir| {
      let program = dir.join(if cfg!(windows) { "hc.exe" } else { "hc" });
      let Ok(metadata) = program.metadata() else {
        return false;
      };
      #[cfg(unix)]
      {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o111 == 0 {
          return false;
        }
      }
      metadata.is_file()
    })
  })
}

fn table<'a>(parent: &'a mut Table, key: &str) -> Result<&'a mut Table, toml::de::Error> {
  parent
    .entry(key)
    .or_insert_with(|| Value::Table(Table::new()))
    .as_table_mut()
    .ok_or_else(|| toml::de::Error::custom(format!("Expected a table for {key}.")))
}

fn migrate(root: &mut Table) -> Result<(), toml::de::Error> {
  if root.contains_key("active_profile") || root.contains_key("herdr") {
    return Err(toml::de::Error::custom(
      "Assistant settings need an explicit profiles list.",
    ));
  }
  let mut profile = Table::new();
  profile.insert("id".into(), Value::String("coding".into()));
  profile.insert("name".into(), Value::String("Coding".into()));
  let provider = root
    .remove("provider")
    .unwrap_or_else(|| Value::String(DEFAULT_PROVIDER.into()));
  let writers = WriterConfig::starters(provider.as_str().unwrap_or(DEFAULT_PROVIDER));
  profile.insert("provider".into(), provider);
  let telling: Option<String> = root.remove("catch_up_instructions").map(Value::try_into).transpose()?;
  let mut button = super::ButtonConfig::coding(telling.as_deref());
  let app = table(root, "app")?;
  if let Some(value) = app.remove("brief_hotkey") {
    button.shortcut = value.try_into()?;
  }
  profile.insert(
    "buttons".into(),
    Value::try_from([button]).map_err(toml::de::Error::custom)?,
  );
  for key in ["providers", "instructions"] {
    if let Some(value) = root.remove(key) {
      profile.insert(key.into(), value);
    }
  }
  let mut herdr = std::mem::take(table(root, "agents")?);
  root.remove("agents");
  if let Some(value) = table(root, "app")?.remove("watch_hotkey") {
    herdr.insert("watch_hotkey".into(), value);
  }
  let mut endpoint = Table::new();
  if let Some(value) = herdr.get("read_only") {
    endpoint.insert("read_only".into(), value.clone());
  }
  for key in ["enabled", "tools"] {
    if let Some(value) = table(root, "endpoint")?.remove(key) {
      endpoint.insert(key.into(), value);
    }
  }
  profile.insert("endpoint".into(), Value::Table(endpoint));
  if let Some(value) = table(root, "app")?.remove("agent_delivery") {
    herdr.insert("delivery".into(), value);
  }
  let window = table(root, "herdr_app")?;
  for (old, new) in [("enabled", "previews"), ("auto_focus", "focus")] {
    if let Some(value) = window.remove(old) {
      herdr.insert(new.into(), value);
    }
  }
  herdr.extend(std::mem::take(window));
  root.remove("herdr_app");
  profile.insert("herdr".into(), Value::Table(herdr));
  if let Some(servers) = root.get_mut("mcp_servers").and_then(Value::as_array_mut) {
    for server in servers.iter_mut().filter_map(Value::as_table_mut) {
      let id = server
        .get("label")
        .cloned()
        .ok_or_else(|| toml::de::Error::custom("Missing connector label."))?;
      server.insert("id".into(), id);
    }
  }
  if let Some(servers) = root.remove("mcp_servers") {
    profile.insert("connectors".into(), servers);
  }
  if let Some(value) = table(root, "screen")?.remove("enabled") {
    profile.insert("screen".into(), value);
  }
  root.remove("screen");
  root.insert("profiles".into(), Value::Array(vec![Value::Table(profile)]));
  root.insert(
    "writers".into(),
    Value::try_from(writers).map_err(toml::de::Error::custom)?,
  );
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn starters_are_chosen_once_before_the_first_save() {
    for (found, template, name) in [(true, Preset::Coding, "Coding"), (false, Preset::General, "Assistant")] {
      let dir = tempfile::tempdir().unwrap();
      let path = dir.path().join("config.toml");
      let result = Config::load_with(&path, || found).unwrap();
      assert_eq!(result.kind, LoadKind::CleanInstall);
      let profile = result.config.active().unwrap();
      assert_eq!(profile.template, template);
      assert_eq!(profile.name, name);
      assert_eq!(profile.herdr.enabled, found);
      assert!(!profile.screen);
      let [prompt, email] = result.config.writers.as_slice() else {
        panic!("expected both starter writers");
      };
      assert_eq!(prompt.name, "Better Prompt");
      assert_eq!(email.name, "Better Email");
      assert_eq!(prompt.provider, DEFAULT_PROVIDER);
      assert_eq!(email.provider, DEFAULT_PROVIDER);
      assert_eq!(prompt.instruction, super::super::BETTER_PROMPT);
      assert_eq!(email.instruction, super::super::BETTER_EMAIL);
      assert!(email.one_shot_hotkey.is_empty() && email.discuss_hotkey.is_empty());
      assert!(!email.clipboard_context);
      result.config.save_to(&path).unwrap();
      let saved = Config::load_with(&path, || panic!("PATH rechecked after setup")).unwrap();
      assert_eq!(saved.kind, LoadKind::Loaded);
      assert_eq!(saved.config, result.config);
    }
  }

  #[test]
  fn general_creates_an_assistant_without_renaming_an_existing_profile() {
    let mut config = Config::default();
    let first = config.add_profile(Preset::General).unwrap();
    let second = config.add_profile(Preset::General).unwrap();
    assert_eq!(config.profile(&first).unwrap().name, "Assistant");
    assert_eq!(config.profile(&second).unwrap().name, "Assistant 2");
    config.rename_profile(&first, "General").unwrap();
    let saved = Config::parse(&config.to_toml().unwrap()).unwrap().config;
    assert_eq!(saved.profile(&first).unwrap().name, "General");
  }
}
