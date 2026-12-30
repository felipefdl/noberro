//! Plays recorded speech to a real voice provider and checks what the session does with it: whom it answers, which
//! tools it calls, and what stays in the transcript. Live runs cost money; nothing runs one but this command.
//!
//! ```sh
//! voice_eval="cargo run -p noberro-session --example voice_eval --"
//! $voice_eval --list                                            # the scenarios
//! $voice_eval --script [--scenario <name>]... > make-clips.sh  # synthetic speech with macOS say and ffmpeg
//! sh make-clips.sh /tmp/clips
//! $voice_eval --check --fixtures /tmp/clips                     # offline: are the recordings usable?
//! $voice_eval --provider openai --key-file <file> --fixtures /tmp/clips [--model M] [--backend-model M]
//!   [--scenario <name>]... [--runs N]
//! ```
//!
//! Recordings are `<clip>.s16le`: raw 24 kHz mono signed 16-bit little-endian samples, no header. To use your own
//! voice, record the lines in the script and convert each with
//! `ffmpeg -i clip.wav -ac 1 -ar 24000 -f s16le clip.s16le`.
//!
//! The key comes only from `--key-file` or `NOBERRO_KEY_FILE`, never the keychain. The microphone, speakers, agents,
//! Herdr focus and screen are simulated. A look describes a generated image and a share goes only to a made-up agent.
//! The output names scenarios, clips, checks, and times, never the key, a transcript, or a provider's message.
//!
//! Each run also prints `time:` lines, which decide nothing: how soon playback was cut after a clip's first word, and
//! how soon a voice began after its last. The simulated speaker includes the provider's playout lead.
//!
//! The scoring and the stand-ins have offline tests: `cargo nextest run -p noberro-session --example voice_eval`.
//!
//! Exit status: 0 when every run passed, 1 when one failed, 2 when the command could not start. Models vary: compare
//! `--runs 5` or more before and after a change.

#[path = "voice_eval/scenarios.rs"]
mod scenarios;
#[path = "voice_eval/score.rs"]
mod score;
#[path = "voice_eval/stage.rs"]
mod stage;

use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use noberro_session::audio::{Pcm, SAMPLE_RATE};
use noberro_session::config::ProviderSettings;
use noberro_session::secrets::keys;
use noberro_session::tone::StartTone;
use noberro_session::{Config, MemorySecrets, ResolvedProfile, Secrets, Session, provider};

use scenarios::{CLIPS, SCENARIOS, Scenario, Step};
use stage::{Clips, Desk, Microphone, OnlyDesk, Speaker, Stage};

/// A recording whose loudest sample is under this holds no speech. Its words begin and end with a sample this loud.
const SPEECH_PEAK: u16 = 500;
/// The longest usable recording, in seconds. Every line takes a few.
const LONGEST: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
  List,
  Script,
  Check,
  Live,
}

struct Args {
  mode: Mode,
  fixtures: Option<PathBuf>,
  key_file: Option<PathBuf>,
  provider: Option<String>,
  model: Option<String>,
  backend_model: Option<String>,
  scenarios: Vec<&'static Scenario>,
  runs: u32,
}

fn args() -> Result<Args, String> {
  let mut args = Args {
    mode: Mode::Live,
    fixtures: None,
    key_file: std::env::var_os("NOBERRO_KEY_FILE").map(PathBuf::from),
    provider: None,
    model: None,
    backend_model: None,
    scenarios: Vec::new(),
    runs: 1,
  };
  let mut given = std::env::args().skip(1);
  while let Some(flag) = given.next() {
    let mut value = || given.next().ok_or_else(|| format!("{flag} needs a value"));
    match flag.as_str() {
      "--list" => args.mode = Mode::List,
      "--script" => args.mode = Mode::Script,
      "--check" => args.mode = Mode::Check,
      "--fixtures" => args.fixtures = Some(PathBuf::from(value()?)),
      "--key-file" => args.key_file = Some(PathBuf::from(value()?)),
      "--provider" => args.provider = Some(value()?),
      "--model" => args.model = Some(value()?),
      "--backend-model" => args.backend_model = Some(value()?),
      "--scenario" => args.scenarios.push(scenario(&value()?)?),
      "--runs" => {
        args.runs = value()?
          .parse()
          .ok()
          .filter(|runs| *runs > 0)
          .ok_or("--runs takes a whole number, 1 or more")?;
      }
      other => {
        return Err(format!(
          "unknown argument {other}; use --list, --script, --check, --fixtures, --key-file, --provider, --model, \
           --backend-model, --scenario, or --runs"
        ));
      }
    }
  }
  if args.scenarios.is_empty() {
    args.scenarios = SCENARIOS.iter().collect();
  }
  Ok(args)
}

fn scenario(name: &str) -> Result<&'static Scenario, String> {
  SCENARIOS
    .iter()
    .find(|scenario| scenario.name == name)
    .ok_or_else(|| format!("there is no scenario {name}; --list names them"))
}

fn print(text: &str) -> Result<(), String> {
  let mut out = io::stdout().lock();
  writeln!(out, "{text}")
    .and_then(|()| out.flush())
    .map_err(|error| error.to_string())
}

/// The clips `scenario` plays.
fn clips_of(scenario: &Scenario) -> impl Iterator<Item = &'static str> {
  let steps = scenario.steps.iter().filter_map(|step| match step {
    Step::Say(name) => Some(*name),
    _ => None,
  });
  scenario.opening.into_iter().chain(steps)
}

/// Raw 24 kHz mono s16le bytes as samples, when they can be a recorded line.
fn samples(bytes: &[u8]) -> Result<Pcm, String> {
  if bytes.starts_with(b"RIFF") || bytes.starts_with(b"FORM") {
    return Err("it is a WAV or AIFF file; convert it to raw s16le".to_owned());
  }
  let (pairs, rest) = bytes.as_chunks::<2>();
  if !rest.is_empty() {
    return Err("it has an odd number of bytes, so it is not s16le".to_owned());
  }
  let pcm: Pcm = pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
  let second = usize::try_from(SAMPLE_RATE).map_err(|error| error.to_string())?;
  if pcm.len() > second * LONGEST {
    return Err(format!("it is longer than {LONGEST} seconds at 24 kHz mono"));
  }
  if pcm.iter().all(|sample| sample.unsigned_abs() < SPEECH_PEAK) {
    return Err("it is silent".to_owned());
  }
  Ok(pcm)
}

/// The recordings `scenarios` need, from `folder`.
fn load(folder: &Path, scenarios: &[&Scenario]) -> Result<Clips, String> {
  let mut clips = Clips::new();
  for name in scenarios.iter().flat_map(|scenario| clips_of(scenario)) {
    if clips.contains_key(name) {
      continue;
    }
    let path = folder.join(format!("{name}.s16le"));
    let pcm = std::fs::read(&path)
      .map_err(|error| error.to_string())
      .and_then(|bytes| samples(&bytes))
      .map_err(|error| format!("{}: {error}", path.display()))?;
    clips.insert(name, pcm);
  }
  Ok(clips)
}

/// A shell script that writes just the selected recordings, once each.
fn script(scenarios: &[&Scenario]) -> String {
  let mut script = String::from(
    r#"#!/bin/sh
# Writes the voice_eval recordings into a folder. Needs macOS say and ffmpeg.
set -eu
out="${1:?usage: sh make-clips.sh <folder>}"
mkdir -p "$out"
part="$out/part.aiff"

# line <clip> <voice> <text>: appends the spoken line and half a second of silence.
line() {
  say -v "$2" -o "$part" "$3"
  ffmpeg -nostdin -loglevel error -i "$part" -af apad=pad_dur=0.5 -ac 1 -ar 24000 -f s16le - >> "$out/$1.s16le"
}
"#,
  );
  for clip in CLIPS {
    let name = clip.name;
    if !scenarios
      .iter()
      .any(|scenario| clips_of(scenario).any(|needed| needed == name))
    {
      continue;
    }
    // Writing to a string cannot fail.
    let _ = writeln!(script, "\n: > \"$out/{name}.s16le\"");
    for (voice, text) in clip.parts {
      let _ = writeln!(script, "line {name} \"{voice}\" \"{text}\"");
    }
  }
  script.push_str("\nrm -f \"$part\"");
  script
}

/// The provider and models to test, with nothing from the person's own settings.
fn config(args: &Args) -> Result<ResolvedProfile, String> {
  let id = args
    .provider
    .as_deref()
    .ok_or("--provider is needed: xai, openai, or meta")?;
  let info = provider::info(id).ok_or_else(|| format!("unknown voice provider {id}"))?;
  let mut settings = ProviderSettings {
    web_search: false,
    x_search: false,
    ..ProviderSettings::default_for(id)
  };
  let known = |model: &String, models: &[&str]| {
    if models.contains(&model.as_str()) {
      Ok(model.clone())
    } else {
      Err(format!("{} has no such model; use one of {models:?}", info.name))
    }
  };
  if let Some(model) = &args.model {
    settings.model = known(model, info.voice_models)?;
  }
  if let Some(model) = &args.backend_model {
    settings.backend_model = known(model, info.backend_models)?;
  }
  let mut config = Config::default()
    .resolve(&"coding".into())
    .ok_or("Missing evaluation profile")?;
  id.clone_into(&mut config.profile.provider);
  config.profile.providers.insert(id.to_owned(), settings);
  Ok(config)
}

fn secrets(args: &Args, provider: &str) -> Result<Arc<dyn Secrets>, String> {
  let path = args
    .key_file
    .as_ref()
    .ok_or("--key-file is needed: a file with the provider API key")?;
  let key = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
  let key = key.trim();
  if key.is_empty() {
    return Err(format!("{} is empty", path.display()));
  }
  Ok(Arc::new(MemorySecrets::with([(keys::api_key(provider).as_str(), key)])))
}

/// What one run showed.
#[derive(Debug)]
struct Outcome {
  failures: Vec<String>,
  timings: Vec<String>,
}

/// Live and scripted sessions use the same simulated devices, focus and tool registry.
fn prepare(
  scenario: &Scenario,
  mut config: ResolvedProfile,
  secrets: Arc<dyn Secrets>,
  providers: Arc<dyn provider::ProviderFactory>,
) -> (Stage, Arc<Microphone>) {
  config.profile.screen = false;
  config.profile.herdr.previews = false;
  config.audio.start_tone = StartTone::Off;
  if let Some(settings) = config.profile.providers.get_mut(&config.profile.provider) {
    settings.language_hint = scenario.language.map(str::to_owned);
  }
  config.profile.instructions = scenario.preferences.map(str::to_owned);
  let desk = Arc::new(Desk::new(scenario));
  let microphone = Arc::new(Microphone::default());
  let speaker = Arc::new(Speaker::new());
  let session = Session::builder(config, secrets)
    .providers(providers)
    .audio_opener(stage::opener(microphone.clone(), speaker.clone()))
    .sources(Arc::new(OnlyDesk(desk.clone())))
    .spawn();
  (Stage::new(session, microphone.clone(), speaker, desk), microphone)
}

/// Runs `scenario` once. A connection error stops the evaluation, a failed check counts against this scenario.
async fn run(
  scenario: &Scenario,
  config: ResolvedProfile,
  secrets: Arc<dyn Secrets>,
  clips: &Clips,
) -> Result<Outcome, String> {
  let checks = scenario.checks_for(&config.profile.provider);
  let (mut stage, microphone) = prepare(scenario, config, secrets, Arc::new(provider::BuiltinProviders));
  let feed = tokio::spawn(microphone.run());
  if let Err(error) = stage.open(scenario.opening, clips).await {
    feed.abort();
    stage.finish().await;
    return Err(error);
  }
  let performed = stage.perform(scenario.steps, clips).await;
  let evidence = stage.finish().await;
  feed.abort();
  Ok(Outcome {
    failures: match performed {
      Ok(()) => score::failures(&checks, &evidence),
      Err(problem) => vec![problem],
    },
    timings: evidence.timings(),
  })
}

/// Runs every chosen scenario and returns whether all passed.
async fn live(args: &Args, clips: &Clips) -> Result<bool, String> {
  let config = config(args)?;
  let secrets = secrets(args, &config.profile.provider)?;
  let settings = config.profile.provider_settings();
  print(&format!(
    "{} {} {}",
    config.profile.provider, settings.model, settings.backend_model
  ))?;
  let (mut passed, mut total) = (0_u32, 0_u32);
  for turn in 1..=args.runs {
    for scenario in &args.scenarios {
      let Outcome { failures, timings } = run(scenario, config.clone(), secrets.clone(), clips).await?;
      total += 1;
      if failures.is_empty() {
        passed += 1;
      }
      let result = if failures.is_empty() { "pass" } else { "FAIL" };
      print(&format!("{result} {} (run {turn})", scenario.name))?;
      for line in failures.iter().chain(&timings) {
        print(&format!("  {line}"))?;
      }
    }
  }
  print(&format!("{passed} of {total} passed"))?;
  Ok(passed == total)
}

async fn evaluate() -> Result<bool, String> {
  let args = args()?;
  match args.mode {
    Mode::List => {
      for scenario in SCENARIOS {
        print(&format!("{}: {}", scenario.name, scenario.about))?;
      }
      return Ok(true);
    }
    Mode::Script => {
      print(&script(&args.scenarios))?;
      return Ok(true);
    }
    Mode::Check | Mode::Live => {}
  }
  let folder = args
    .fixtures
    .as_deref()
    .ok_or("--fixtures is needed: the folder with the recordings (--script writes them)")?;
  let clips = load(folder, &args.scenarios)?;
  if args.mode == Mode::Check {
    print(&format!("{} recordings are usable", clips.len()))?;
    return Ok(true);
  }
  live(&args, &clips).await
}

#[tokio::main]
async fn main() -> ExitCode {
  match evaluate().await {
    Ok(true) => ExitCode::SUCCESS,
    Ok(false) => ExitCode::FAILURE,
    Err(error) => {
      let _ = writeln!(io::stderr(), "voice_eval: {error}");
      ExitCode::from(2)
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::scenarios::Kind;
  use crate::score::{Check, RELEASED, Span};

  /// The marks a check splits the run at, in order.
  fn marks(check: &Check) -> Vec<&'static str> {
    let span = match check {
      Check::Calls { span, .. }
      | Check::NoChanges(span)
      | Check::Answers(span, _)
      | Check::Avoids(span, _)
      | Check::CutOff(span) => span,
      Check::CutDuring(clip) => return vec![*clip],
      Check::Hears(_)
      | Check::Deferred
      | Check::NoTools
      | Check::Screen(_)
      | Check::ReadAgent(_)
      | Check::Changes(_) => return Vec::new(),
    };
    match span {
      Span::All => Vec::new(),
      Span::Before(name) | Span::After(name) => vec![*name],
    }
  }

  /// A mistake here would otherwise show only in a paid run, as a check that can never fail or never pass.
  #[test]
  fn scenarios_name_clips_and_marks_that_exist() {
    for scenario in SCENARIOS {
      for name in clips_of(scenario) {
        assert!(CLIPS.iter().any(|clip| clip.name == name), "{name}");
      }
      let releases = scenario.steps.iter().any(|step| matches!(step, Step::Release));
      assert_eq!(releases, scenario.hold.is_some(), "{}", scenario.name);
      let steps = scenario.steps.iter().filter_map(|step| match step {
        Step::Say(name) => Some(*name),
        Step::Release => Some(RELEASED),
        _ => None,
      });
      let made: Vec<&str> = scenario.opening.into_iter().chain(steps).collect();
      let only = scenario.only.iter().map(|(id, check)| {
        assert!(provider::info(id).is_some(), "{id}");
        check
      });
      for names in scenario.checks.iter().chain(only).map(marks) {
        let places: Vec<_> = names
          .iter()
          .map(|name| made.iter().position(|mark| mark == name))
          .collect();
        assert!(places.iter().all(Option::is_some), "{}: {names:?}", scenario.name);
        assert!(places.is_sorted_by(|a, b| a < b), "{}: {names:?}", scenario.name);
      }
      let known = |name: &str| scenario.agents.iter().any(|agent| agent.name == name);
      assert!(scenario.in_front.is_none_or(known), "{}", scenario.name);
      for check in scenario.checks {
        if let Check::Calls { agent, .. } | Check::ReadAgent(agent) = check {
          assert!(agent.is_empty() || known(agent), "{}: {agent}", scenario.name);
        }
      }
    }
  }

  #[test]
  fn recorded_lines_are_safe_inside_the_script() {
    for (voice, text) in CLIPS.iter().flat_map(|clip| clip.parts) {
      for part in [voice, text] {
        assert!(!part.contains(['"', '$', '`', '\\']), "{part}");
      }
    }
  }

  #[test]
  fn only_raw_speech_is_accepted() {
    let speech: Vec<u8> = [0_i16, 1_000, -2_000].iter().flat_map(|s| s.to_le_bytes()).collect();
    assert_eq!(samples(&speech), Ok(vec![0, 1_000, -2_000]));
    assert!(samples(&[]).is_err(), "nothing recorded");
    assert!(samples(&[0; 9_600]).is_err(), "silence");
    assert!(samples(&speech[..5]).is_err(), "half a sample");
    assert!(
      samples(b"RIFF\x10\x20WAVE").is_err(),
      "a WAV header would be played as noise"
    );
  }

  #[tokio::test]
  async fn failure_to_open_stops_the_run_instead_of_scoring_a_behavioral_failure() {
    let result = run(
      &SCENARIOS[0],
      Config::default().resolve(&"coding".into()).unwrap(),
      Arc::new(MemorySecrets::new()),
      &Clips::new(),
    )
    .await;
    assert!(result.unwrap_err().contains("check the key"));
  }

  #[tokio::test]
  async fn a_held_change_waits_and_an_unknown_agent_is_refused() {
    use noberro_session::tools::ToolSource as _;
    use serde_json::json;

    let scenario = scenario("late_action").unwrap();
    assert_eq!(scenario.hold, Some(Kind::Change));
    let desk = Desk::new(scenario);
    assert!(!desk.changes("check_agents"));
    assert!(desk.changes("send_message"));
    let read = desk.call("check_agents".to_owned(), json!({"project": "web"})).await;
    assert!(read.text.contains("Marigold") && !read.text.contains("Juniper"));
    let send = desk.call("send_message".to_owned(), json!({"agent": "atlas", "text": "Hi."}));
    let waited = tokio::time::timeout(std::time::Duration::from_millis(20), send).await;
    assert!(waited.is_err(), "no result before the release");

    let desk = Desk::new(SCENARIOS.iter().find(|scenario| scenario.hold.is_none()).unwrap());
    let refused = desk
      .call("send_message".to_owned(), json!({"agent": "the agent", "text": "Hi."}))
      .await;
    assert!(refused.is_error);
  }

  #[tokio::test]
  async fn agents_that_share_a_project_are_told_apart() {
    use noberro_session::tools::ToolSource as _;
    use serde_json::json;

    let desk = Desk::new(scenario("follow_up_with_another_in_front").unwrap());
    let context = desk.context().await.unwrap();
    assert!(context.contains("(session \"Billing export\") [handle t-billing]"));
    let read = desk
      .call("read_agent".to_owned(), json!({"agent": "[handle t-search]"}))
      .await;
    assert!(read.text.contains("Lantern") && !read.text.contains("invoices"));
    let refused = desk
      .call("send_message".to_owned(), json!({"agent": "orchard", "text": "Hi."}))
      .await;
    assert!(refused.is_error && refused.text.contains("t-search") && refused.text.contains("t-billing"));
    let sent = desk
      .call("send_message".to_owned(), json!({"agent": "t-search", "text": "Hi."}))
      .await;
    assert!(!sent.is_error && sent.text.contains("Search page"));
  }
}
