//! Measures the audio engines on this machine.
//!
//! ```sh
//! cargo run -p noberro-audio --example probe -- devices
//! cargo run -p noberro-audio --example probe -- record --engine webrtc --seconds 5 --out /tmp/mic.wav
//! cargo run -p noberro-audio --example probe -- noise --seconds 6
//! cargo run -p noberro-audio --example probe -- echo [--speech speech.wav] --output "MacBook Pro Speakers"
//! ```
//!
//! `noise` records the room per engine with processing off and on and reports each noise floor. `echo` plays a known
//! speech signal through the speakers while recording, once with processing off (the raw echo, and from it the round
//! trip latency) and once with it on (the residual), and reports echo return loss enhancement per engine. Recordings
//! go to `/tmp/noberro-probe/`.

#![allow(clippy::print_stdout, reason = "a command-line probe reports on stdout")]

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

mod gate;

use noberro_audio::{AudioConfig, AudioIo, Engine, SAMPLE_RATE, devices};

type Result<T, E = Box<dyn Error>> = std::result::Result<T, E>;

const RATE: f64 = 24_000.0;

/// The `--input` and `--output` device names every run uses.
static DEVICES: OnceLock<(Option<String>, Option<String>)> = OnceLock::new();

fn main() -> Result<()> {
  tracing_subscriber::fmt()
    .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
    .with_writer(std::io::stderr)
    .init();
  let args: Vec<String> = std::env::args().skip(1).collect();
  let command = args.first().map_or("help", String::as_str);
  let option = |name: &str| {
    args
      .iter()
      .position(|a| a == name)
      .and_then(|i| args.get(i + 1))
      .cloned()
  };
  let seconds = option("--seconds").map_or(Ok(6.0), |s| s.parse::<f64>())?;
  let _ = DEVICES.set((option("--input"), option("--output")));
  std::fs::create_dir_all(out_dir())?;
  match command {
    "devices" => {
      println!("microphone permission: {:?}", noberro_audio::microphone_permission());
      list_devices()
    }
    "record" => {
      let engine = option("--engine").map_or(Ok(Engine::Auto), |e| parse_engine(&e))?;
      let out = option("--out").map_or_else(|| out_dir().join("record.wav"), PathBuf::from);
      let raw = args.iter().any(|a| a == "--raw");
      let config = if raw {
        raw_config(engine)
      } else {
        config(engine, true, true, true, true)
      };
      let samples = record(&config, seconds)?;
      write_wav(&out, &samples)?;
      println!(
        "wrote {} ({:.1} s, {:.1} dBFS RMS)",
        out.display(),
        samples_seconds(&samples),
        dbfs(rms(&samples))
      );
      Ok(())
    }
    "noise" => noise(seconds),
    "echo" => {
      let speech = option("--speech").map(PathBuf::from);
      let only = option("--engine").map(|e| parse_engine(&e)).transpose()?;
      echo(speech.as_deref(), only, option("--variant").as_deref())
    }
    "doubletalk" => {
      let near_output = option("--near-output").ok_or("doubletalk needs --near-output NAME")?;
      let far = read_wav(Path::new(&option("--far").ok_or("doubletalk needs --far FILE")?))?;
      let near = read_wav(Path::new(&option("--near").ok_or("doubletalk needs --near FILE")?))?;
      let far_gain = option("--far-gain").map_or(Ok(0.0), |g| g.parse::<f64>())?;
      let near_gain = option("--near-gain").map_or(Ok(0.0), |g| g.parse::<f64>())?;
      double_talk(
        &near_output,
        &gain(&far, far_gain),
        &gain(&near, near_gain),
        option("--variant").as_deref(),
      )
    }
    "gate" => {
      let near_output = option("--near-output").ok_or("gate needs --near-output NAME")?;
      let speech = read_wav(Path::new(&option("--speech").ok_or("gate needs --speech FILE")?))?;
      let typing_gain = option("--typing-gain").map_or(Ok(0.0), |g| g.parse::<f64>())?;
      let typing = read_wav(Path::new(&option("--typing").ok_or("gate needs --typing FILE")?))?;
      gate::measure(&near_output, &speech, &typing, typing_gain)
    }
    _ => {
      println!(
        "usage: probe devices | record [--engine E] [--seconds N] [--out F] [--raw] | noise [--seconds N] | echo [--speech F] [--engine E]"
      );
      println!(
        "every command takes --input NAME and --output NAME (default: the system devices); echo also takes --variant"
      );
      println!(
        "gate --typing F --speech S --near-output NAME [--typing-gain dB]: keystrokes and speech through the speech gate"
      );
      println!(
        "doubletalk --far F --near N --near-output NAME [--far-gain dB] [--near-gain dB] [--variant V]: the far file \
         plays through the engine, the near file through a second output as a talker at the microphone"
      );
      Ok(())
    }
  }
}

fn out_dir() -> PathBuf {
  std::env::temp_dir().join("noberro-probe")
}

fn parse_engine(name: &str) -> Result<Engine> {
  match name {
    "auto" => Ok(Engine::Auto),
    "system" | "vpio" => Ok(Engine::SystemVoiceProcessing),
    "webrtc" => Ok(Engine::WebRtc),
    other => Err(format!("unknown engine {other}").into()),
  }
}

fn engines() -> Vec<Engine> {
  if cfg!(target_os = "macos") {
    vec![Engine::SystemVoiceProcessing, Engine::WebRtc]
  } else {
    vec![Engine::WebRtc]
  }
}

fn raw_config(engine: Engine) -> AudioConfig {
  config(engine, false, false, false, false)
}

/// A config on the `--input` and `--output` devices (the defaults when not given).
#[expect(clippy::fn_params_excessive_bools, reason = "one switch per processing stage")]
fn config(
  engine: Engine,
  noise_suppression: bool,
  echo_cancellation: bool,
  auto_gain: bool,
  neural_noise_suppression: bool,
) -> AudioConfig {
  let (input_device, output_device) = DEVICES.get().cloned().unwrap_or_default();
  AudioConfig {
    engine,
    input_device,
    output_device,
    noise_suppression,
    echo_cancellation,
    auto_gain,
    neural_noise_suppression,
    // The other measurements look at the processing chain itself; `gate` turns the gate on explicitly.
    speech_gate: false,
  }
}

fn list_devices() -> Result<()> {
  let devices = devices()?;
  for (title, list) in [("inputs", &devices.inputs), ("outputs", &devices.outputs)] {
    println!("{title}:");
    for device in list {
      println!(
        "  {}{}  [{}]",
        device.name,
        if device.is_default { " (default)" } else { "" },
        device.id
      );
    }
  }
  Ok(())
}

/// Starts `config`, lets it settle, and records `seconds` of processed microphone.
fn record(config: &AudioConfig, seconds: f64) -> Result<Vec<i16>> {
  let started = std::time::Instant::now();
  let (io, mut rx) = AudioIo::start(config.clone())?;
  tracing::info!(elapsed = ?started.elapsed(), "started");
  settle(&mut rx);
  let samples = collect(&mut rx, to_samples(seconds));
  tracing::info!(stats = ?io.stats(), "recorded");
  drop(io);
  Ok(samples)
}

/// Lets a fresh engine settle for a second, then drops what it captured meanwhile.
fn settle(rx: &mut tokio::sync::mpsc::Receiver<Vec<i16>>) {
  thread::sleep(Duration::from_secs(1));
  while rx.try_recv().is_ok() {}
}

/// Collects `want` samples from `rx`.
fn collect(rx: &mut tokio::sync::mpsc::Receiver<Vec<i16>>, want: usize) -> Vec<i16> {
  let mut samples = Vec::with_capacity(want);
  while samples.len() < want {
    let Some(chunk) = rx.blocking_recv() else { break };
    samples.extend(chunk);
  }
  samples
}

/// One run of `config` with a raw recorder (the WebRTC engine with processing off, on the same microphone) running
/// alongside, so processed and unprocessed audio cover the same moments. Plays `signal` on the engine under test
/// when given. Returns the processed and raw recordings from the moment of the play call (or of recording), and the
/// engine's counters.
struct Paired {
  processed: Vec<i16>,
  raw: Vec<i16>,
  stats: noberro_audio::AudioStats,
}

fn paired(config: &AudioConfig, signal: Option<&[i16]>, seconds: f64) -> Result<Paired> {
  let (recorder, mut raw_rx) = AudioIo::start(raw_config(Engine::WebRtc))?;
  let (io, mut rx) = AudioIo::start(config.clone())?;
  thread::sleep(Duration::from_secs(1));
  while rx.try_recv().is_ok() {}
  while raw_rx.try_recv().is_ok() {}
  if let Some(signal) = signal {
    io.play(signal.to_vec());
  }
  let want = to_samples(seconds);
  let (processed, raw) = thread::scope(|scope| {
    let raw = scope.spawn(|| collect(&mut raw_rx, want));
    let processed = collect(&mut rx, want);
    (processed, raw.join().unwrap_or_default())
  });
  let stats = io.stats();
  drop(io);
  drop(recorder);
  Ok(Paired { processed, raw, stats })
}

fn noise(seconds: f64) -> Result<()> {
  println!(
    "room noise, {seconds:.0} s per run after 1 s of settling; each processed run is recorded together with the"
  );
  println!("raw microphone over the same seconds. Levels in dBFS at 24 kHz: RMS / median of 20 ms blocks.");
  let mut runs = Vec::new();
  for engine in engines() {
    if engine == Engine::WebRtc {
      runs.push(("webrtc neural".to_owned(), config(engine, true, true, true, true)));
      runs.push((
        "webrtc neural, no AGC".to_owned(),
        config(engine, true, true, false, true),
      ));
      runs.push(("webrtc statistical".to_owned(), config(engine, true, true, true, false)));
      runs.push((
        "webrtc statistical, no AGC".to_owned(),
        config(engine, true, true, false, false),
      ));
    } else {
      runs.push(("system processed".to_owned(), config(engine, true, true, true, true)));
      runs.push((
        "system processed, no AGC".to_owned(),
        config(engine, true, true, false, true),
      ));
    }
  }
  for (name, config) in runs {
    let run = paired(&config, None, seconds)?;
    let file = name.replace([' ', ','], "-");
    write_wav(&out_dir().join(format!("noise-{file}.wav")), &run.processed)?;
    write_wav(&out_dir().join(format!("noise-{file}-raw.wav")), &run.raw)?;
    let (raw_rms, raw_median) = (dbfs(rms(&run.raw)), percentile_db(&run.raw, 0.5));
    let (rms_db, median) = (dbfs(rms(&run.processed)), percentile_db(&run.processed, 0.5));
    println!(
      "  {name:<26} raw {raw_rms:>6.1} / {raw_median:>6.1}   processed {rms_db:>6.1} / {median:>6.1}   reduction {:>5.1} / {:>5.1} dB",
      raw_rms - rms_db,
      raw_median - median
    );
  }
  Ok(())
}

/// Plays `signal` on a fresh engine while recording; returns what the microphone delivered from the moment of the
/// play call.
fn play_and_record(config: &AudioConfig, signal: &[i16], tail: f64) -> Result<(Vec<i16>, noberro_audio::AudioStats)> {
  let (io, mut rx) = AudioIo::start(config.clone())?;
  settle(&mut rx);
  io.play(signal.to_vec());
  let samples = collect(&mut rx, signal.len() + to_samples(tail));
  let stats = io.stats();
  drop(io);
  Ok((samples, stats))
}

fn echo(speech: Option<&Path>, only: Option<Engine>, variant: Option<&str>) -> Result<()> {
  let signal = match speech {
    Some(path) => read_wav(path)?,
    None => synthetic_speech(8.0),
  };
  println!(
    "echo test: {:.1} s of {} at {:.1} dBFS RMS through the speakers. ERLE compares the raw microphone (recorded at the",
    samples_seconds(&signal),
    if speech.is_some() {
      "recorded speech"
    } else {
      "synthetic speech"
    },
    dbfs(rms(&signal)),
  );
  println!(
    "same time) with the engine's output over the playback, after 2 s of convergence (first 2 s in parentheses)."
  );
  let selected: Vec<Engine> = only.map_or_else(engines, |e| vec![e.resolve()]);
  for engine in selected {
    echo_engine(engine, &signal, variant)?;
  }
  Ok(())
}

/// The echo test for one engine: a round trip with processing off, then each processing variant.
/// `variant` keeps only the processing run with that file name (`aec`, `aec-neural`, `all`, ...).
fn echo_engine(engine: Engine, signal: &[i16], variant: Option<&str>) -> Result<()> {
  let label = if engine == Engine::WebRtc { "webrtc" } else { "system" };
  let (raw, stats) = play_and_record(&raw_config(engine), signal, 1.5)?;
  write_wav(&out_dir().join(format!("echo-{label}-unprocessed.wav")), &raw)?;
  let lag = latency(signal, &raw);
  println!("\n{label}:");
  println!(
    "  round trip with processing off (play call -> speaker -> mic -> 20 ms chunk): {:.1} ms; echo {:.1} dBFS",
    lag_ms(lag),
    dbfs(rms(
      raw.get(lag..(lag + signal.len()).min(raw.len())).unwrap_or_default()
    )),
  );
  if stats.input_latency_ms > 0.0 || stats.output_latency_ms > 0.0 {
    println!(
      "  device latency reported: input {:.1} ms, output {:.1} ms; underruns {}",
      stats.input_latency_ms, stats.output_latency_ms, stats.underruns
    );
  }
  let processed = if engine == Engine::WebRtc {
    vec![
      (
        "aec-neural",
        "echo cancel + neural suppression",
        config(engine, true, true, false, true),
      ),
      (
        "aec-statistical",
        "echo cancel + statistical suppression",
        config(engine, true, true, false, false),
      ),
      ("aec", "echo cancel only", config(engine, false, true, false, false)),
      (
        "all",
        "everything on (neural, gain control)",
        config(engine, true, true, true, true),
      ),
      (
        "all-statistical",
        "everything on (statistical, gain control)",
        config(engine, true, true, true, false),
      ),
    ]
  } else {
    vec![
      (
        "aec-ns",
        "echo cancel + noise suppression",
        config(engine, true, true, false, true),
      ),
      (
        "all",
        "everything on (with gain control)",
        config(engine, true, true, true, true),
      ),
    ]
  };
  for (file, name, config) in processed
    .into_iter()
    .filter(|(file, _, _)| variant.is_none_or(|v| v == *file))
  {
    let run = paired(&config, Some(signal), samples_seconds(signal) + 1.5)?;
    write_wav(&out_dir().join(format!("echo-{label}-{file}.wav")), &run.processed)?;
    write_wav(&out_dir().join(format!("echo-{label}-{file}-raw.wav")), &run.raw)?;
    let span = |samples: &[i16], from: f64, to: f64| -> f64 {
      let start = lag + to_samples(from);
      let end = (lag + to_samples(to)).min(lag + signal.len()).min(samples.len());
      rms(samples.get(start..end).unwrap_or_default())
    };
    let total = samples_seconds(signal);
    let erle = dbfs(span(&run.raw, 2.0, total)) - dbfs(span(&run.processed, 2.0, total));
    let early = dbfs(span(&run.raw, 0.0, 2.0)) - dbfs(span(&run.processed, 0.0, 2.0));
    let engine_erle = run
      .stats
      .erle_db
      .map_or_else(String::new, |e| format!("; engine-reported ERLE {e:.1} dB"));
    println!(
      "  {name}: raw echo {:.1} dBFS, residual {:.1} dBFS (median block {:.1}), ERLE {erle:.1} dB ({early:.1} dB){engine_erle}",
      dbfs(span(&run.raw, 2.0, total)),
      dbfs(span(&run.processed, 2.0, total)),
      percentile_db(
        run
          .processed
          .get(lag + to_samples(2.0)..(lag + signal.len()).min(run.processed.len()))
          .unwrap_or_default(),
        0.5
      ),
    );
  }
  Ok(())
}

/// The lag (in samples) where `recorded` best matches `signal`: coarse search on 6 kHz envelopes, refined at 24 kHz.
fn latency(signal: &[i16], recorded: &[i16]) -> usize {
  let to_f = |s: &[i16]| s.iter().map(|&x| f64::from(x) / 32_768.0).collect::<Vec<f64>>();
  let (a, b) = (to_f(signal), to_f(recorded));
  let decimate = |x: &[f64]| x.chunks(4).map(|c| c.iter().sum::<f64>() / 4.0).collect::<Vec<f64>>();
  let (da, db) = (decimate(&a), decimate(&b));
  let span = da.len().min(18_000);
  let correlate = |x: &[f64], y: &[f64], lag: usize, n: usize| -> f64 {
    x.iter().take(n).zip(y.iter().skip(lag)).map(|(p, q)| p * q).sum()
  };
  let coarse = (0..3_600)
    .max_by(|&l, &m| correlate(&da, &db, l, span).total_cmp(&correlate(&da, &db, m, span)))
    .unwrap_or(0);
  let center = coarse * 4;
  let fine_span = a.len().min(72_000);
  (center.saturating_sub(8)..center + 8)
    .max_by(|&l, &m| correlate(&a, &b, l, fine_span).total_cmp(&correlate(&a, &b, m, fine_span)))
    .unwrap_or(center)
}

/// A deterministic speech-like signal: a glottal pulse train with a moving pitch through three moving formants,
/// syllable envelopes, pauses, and fricative bursts.
fn synthetic_speech(seconds: f64) -> Vec<i16> {
  let len = to_samples(seconds);
  let vowels = [
    (730.0, 1_090.0, 2_440.0),
    (270.0, 2_290.0, 3_010.0),
    (300.0, 870.0, 2_240.0),
    (530.0, 1_840.0, 2_480.0),
    (570.0, 840.0, 2_410.0),
  ];
  let mut seed = 0x2545_f491_u32;
  let mut noise = move || {
    seed ^= seed << 13;
    seed ^= seed >> 17;
    seed ^= seed << 5;
    (f64::from(seed) / f64::from(u32::MAX)).mul_add(2.0, -1.0)
  };
  let mut filters = [Resonator::default(), Resonator::default(), Resonator::default()];
  let mut phase = 0.0;
  let mut out = Vec::with_capacity(len);
  for i in 0..len {
    let t = f64::from(u32::try_from(i).unwrap_or(u32::MAX)) / RATE;
    let syllable = (t * 4.0).floor();
    let within = t.mul_add(4.0, -syllable);
    let pause = (t % 2.5) > 2.0;
    let fricative = (syllable % 5.0 - 3.0).abs() < 0.5;
    let envelope = if pause {
      0.0
    } else {
      (std::f64::consts::PI * within).sin().powf(0.6)
    };
    let pitch = 2.0f64.mul_add((t * 7.0).sin(), 30.0f64.mul_add((t * 0.7).sin(), 140.0));
    phase += pitch / RATE;
    let pulse = if phase >= 1.0 {
      phase -= 1.0;
      1.0
    } else {
      0.0
    };
    let vowel = vowels
      .get(to_index(syllable) % vowels.len())
      .copied()
      .unwrap_or((500.0, 1_500.0, 2_500.0));
    let source = if fricative {
      noise() * 0.3
    } else {
      0.15f64.mul_add(noise() * 0.1, pulse)
    };
    let mut voiced = 0.0;
    for (filter, (freq, gain)) in filters
      .iter_mut()
      .zip([(vowel.0, 1.0f64), (vowel.1, 0.6), (vowel.2, 0.3)])
    {
      let band = filter.step(source, if fricative { freq + 2_500.0 } else { freq }, 90.0);
      voiced = gain.mul_add(band, voiced);
    }
    out.push(to_i16(voiced * envelope * 0.12));
  }
  let peak = out.iter().map(|s| i32::from(*s).abs()).max().unwrap_or(1).max(1);
  let scale = 0.35 * 32_768.0 / f64::from(peak);
  out.iter().map(|&s| to_i16(f64::from(s) * scale / 32_768.0)).collect()
}

/// A two-pole resonator.
#[derive(Default)]
struct Resonator {
  y1: f64,
  y2: f64,
}

impl Resonator {
  fn step(&mut self, x: f64, freq: f64, bandwidth: f64) -> f64 {
    let r = (-std::f64::consts::PI * bandwidth / RATE).exp();
    let a1 = 2.0 * r * (2.0 * std::f64::consts::PI * freq / RATE).cos();
    let a2 = -r * r;
    let y = a2.mul_add(self.y2, a1.mul_add(self.y1, (1.0 - r) * x));
    self.y2 = self.y1;
    self.y1 = y;
    y
  }
}

#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "`as` saturates floats, which is wanted"
)]
fn to_i16(x: f64) -> i16 {
  (x * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
}

#[expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  reason = "`as` saturates floats, which is wanted"
)]
const fn to_index(x: f64) -> usize {
  x.round().max(0.0) as usize
}

fn to_samples(seconds: f64) -> usize {
  to_index(seconds * RATE)
}

fn samples_seconds(samples: &[i16]) -> f64 {
  f64::from(u32::try_from(samples.len()).unwrap_or(u32::MAX)) / RATE
}

fn lag_ms(lag: usize) -> f64 {
  f64::from(u32::try_from(lag).unwrap_or(u32::MAX)) * 1_000.0 / RATE
}

fn rms(samples: &[i16]) -> f64 {
  if samples.is_empty() {
    return 0.0;
  }
  let sum: f64 = samples.iter().map(|&s| (f64::from(s) / 32_768.0).powi(2)).sum();
  (sum / f64::from(u32::try_from(samples.len()).unwrap_or(u32::MAX))).sqrt()
}

fn dbfs(rms: f64) -> f64 {
  20.0 * rms.max(1e-7).log10()
}

/// The `p` quantile of 20 ms block levels, in dBFS: a floor that ignores occasional sounds.
fn percentile_db(samples: &[i16], p: f64) -> f64 {
  let mut levels: Vec<f64> = samples.chunks(480).map(|c| dbfs(rms(c))).collect();
  levels.sort_by(f64::total_cmp);
  let index = to_index(p * f64::from(u32::try_from(levels.len()).unwrap_or(0)));
  levels.get(index).copied().unwrap_or(-140.0)
}

fn write_wav(path: &Path, samples: &[i16]) -> Result<()> {
  let spec = hound::WavSpec {
    channels: 1,
    sample_rate: SAMPLE_RATE,
    bits_per_sample: 16,
    sample_format: hound::SampleFormat::Int,
  };
  let mut writer = hound::WavWriter::create(path, spec)?;
  for &sample in samples {
    writer.write_sample(sample)?;
  }
  writer.finalize()?;
  Ok(())
}

fn read_wav(path: &Path) -> Result<Vec<i16>> {
  let mut reader = hound::WavReader::open(path)?;
  let spec = reader.spec();
  if spec.sample_rate != SAMPLE_RATE || spec.channels != 1 || spec.bits_per_sample != 16 {
    return Err(format!("{} must be 24 kHz mono 16-bit", path.display()).into());
  }
  Ok(reader.samples::<i16>().collect::<std::result::Result<_, _>>()?)
}

/// `samples` scaled by `db` decibels, saturating.
fn gain(samples: &[i16], db: f64) -> Vec<i16> {
  let factor = 10f64.powf(db / 20.0);
  samples
    .iter()
    .map(|&s| to_i16(f64::from(s) * factor / 32_768.0))
    .collect()
}

/// When the near-end talker starts, in seconds after the far end.
const NEAR_DELAY: f64 = 2.0;

/// One double-talk run: the engine under test plays `far` (when given) while a second engine plays `near` through
/// `near_output` after [`NEAR_DELAY`]. Returns the tested engine's output and the raw microphone, both from the moment
/// of the far-end play call.
fn double_talk_run(
  config: &AudioConfig,
  near_output: &str,
  far: Option<&[i16]>,
  near: &[i16],
  seconds: f64,
) -> Result<(Vec<i16>, Vec<i16>)> {
  let talker_config = AudioConfig {
    output_device: Some(near_output.to_owned()),
    ..raw_config(Engine::WebRtc)
  };
  let (talker, mut raw_rx) = AudioIo::start(talker_config)?;
  let (io, mut rx) = AudioIo::start(config.clone())?;
  thread::sleep(Duration::from_secs(1));
  while rx.try_recv().is_ok() {}
  while raw_rx.try_recv().is_ok() {}
  if let Some(far) = far {
    io.play(far.to_vec());
  }
  let want = to_samples(seconds);
  let (processed, raw) = thread::scope(|scope| {
    let raw = scope.spawn(|| collect(&mut raw_rx, want));
    scope.spawn(|| {
      thread::sleep(Duration::from_secs_f64(NEAR_DELAY));
      talker.play(near.to_vec());
    });
    let processed = collect(&mut rx, want);
    (processed, raw.join().unwrap_or_default())
  });
  drop(io);
  drop(talker);
  Ok((processed, raw))
}

/// 20 ms block levels in dBFS.
fn block_levels(samples: &[i16]) -> Vec<f64> {
  samples.chunks(480).map(|block| dbfs(rms(block))).collect()
}

/// The shift of `b` (in samples, within 40 ms either way) that best matches `a`.
fn align(a: &[i16], b: &[i16]) -> isize {
  let to_f = |s: &[i16]| s.iter().map(|&x| f64::from(x)).collect::<Vec<f64>>();
  let (a, b) = (to_f(a), to_f(b));
  let score = |lag: isize| -> f64 {
    let skip = lag.unsigned_abs();
    if lag >= 0 {
      a.iter().zip(b.iter().skip(skip)).map(|(x, y)| x * y).sum()
    } else {
      a.iter().skip(skip).zip(b.iter()).map(|(x, y)| x * y).sum()
    }
  };
  (-960isize..=960)
    .step_by(4)
    .max_by(|&l, &m| score(l).total_cmp(&score(m)))
    .unwrap_or(0)
}

fn shifted(samples: &[i16], lag: isize) -> Vec<i16> {
  let skip = lag.unsigned_abs();
  if lag >= 0 {
    samples.get(skip..).map_or_else(Vec::new, <[i16]>::to_vec)
  } else {
    let mut out = vec![0; skip];
    out.extend_from_slice(samples);
    out
  }
}

/// Measures how much near-end speech survives while the far end plays: each variant runs once with the talker alone
/// and once with the far end playing too, and the two outputs are compared block by block over the talker's speech.
fn double_talk(near_output: &str, far: &[i16], near: &[i16], variant: Option<&str>) -> Result<()> {
  let seconds = samples_seconds(far).max(NEAR_DELAY + samples_seconds(near)) + 1.5;
  println!(
    "double talk: far end {:.1} s at {:.1} dBFS through the engine; talker {:.1} s at {:.1} dBFS through {near_output}, \
     starting {NEAR_DELAY:.0} s in",
    samples_seconds(far),
    dbfs(rms(far)),
    samples_seconds(near),
    dbfs(rms(near)),
  );
  let variants = [
    (
      "aec-neural",
      "echo cancel + neural suppression",
      config(Engine::WebRtc, true, true, false, true),
    ),
    (
      "aec-statistical",
      "echo cancel + statistical suppression",
      config(Engine::WebRtc, true, true, false, false),
    ),
    (
      "aec",
      "echo cancel only",
      config(Engine::WebRtc, false, true, false, false),
    ),
    (
      "all",
      "everything on (neural, gain control)",
      config(Engine::WebRtc, true, true, true, true),
    ),
  ];
  for (file, name, config) in variants
    .into_iter()
    .filter(|(file, _, _)| variant.is_none_or(|v| v == *file))
  {
    let (alone, alone_raw) = double_talk_run(&config, near_output, None, near, seconds)?;
    let (both, both_raw) = double_talk_run(&config, near_output, Some(far), near, seconds)?;
    let both = shifted(&both, align(&alone, &both));
    for (suffix, samples) in [
      ("alone", &alone),
      ("alone-raw", &alone_raw),
      ("both", &both),
      ("both-raw", &both_raw),
    ] {
      write_wav(&out_dir().join(format!("doubletalk-{file}-{suffix}.wav")), samples)?;
    }
    report_double_talk(name, &alone, &both, &alone_raw, &both_raw);
  }
  Ok(())
}

fn report_double_talk(name: &str, alone: &[i16], both: &[i16], alone_raw: &[i16], both_raw: &[i16]) {
  let start = to_index(NEAR_DELAY * 50.0);
  let (a, b) = (block_levels(alone), block_levels(both));
  let peak = a.iter().skip(start).copied().fold(f64::MIN, f64::max);
  let active: Vec<usize> = (start..a.len().min(b.len()))
    .filter(|&i| a.get(i).is_some_and(|&l| l > peak - 30.0))
    .collect();
  let loss: Vec<f64> = active.iter().filter_map(|&i| Some(a.get(i)? - b.get(i)?)).collect();
  let pick = |samples: &[i16]| -> Vec<i16> {
    active
      .iter()
      .flat_map(|&i| samples.get(i * 480..(i + 1) * 480).unwrap_or_default().iter().copied())
      .collect()
  };
  let mut sorted = loss.clone();
  sorted.sort_by(f64::total_cmp);
  let quantile = |q: f64| {
    sorted
      .get(to_index(q * f64::from(u32::try_from(sorted.len()).unwrap_or(0))))
      .copied()
      .unwrap_or(0.0)
  };
  let share = |db: f64| {
    100.0 * f64::from(u32::try_from(loss.iter().filter(|&&l| l > db).count()).unwrap_or(0))
      / f64::from(u32::try_from(loss.len().max(1)).unwrap_or(1))
  };
  // Word onsets: an active block after at least 60 ms of inactivity; compare the first 60 ms.
  let mut onset_loss = Vec::new();
  for &i in &active {
    let quiet_before = (i.saturating_sub(3)..i).all(|j| a.get(j).is_none_or(|&l| l <= peak - 30.0));
    if i >= 3 && quiet_before {
      let span = |s: &[i16]| dbfs(rms(s.get(i * 480..(i + 3) * 480).unwrap_or_default()));
      onset_loss.push(span(alone) - span(both));
    }
  }
  onset_loss.sort_by(f64::total_cmp);
  let far_only_echo = dbfs(rms(
    both_raw
      .get(to_samples(0.5)..to_samples(NEAR_DELAY))
      .unwrap_or_default(),
  ));
  println!("\n{name}:");
  println!(
    "  at the microphone: talker {:.1} dBFS over its speech, echo {:.1} dBFS before the talker starts",
    dbfs(rms(&pick(alone_raw))),
    far_only_echo
  );
  println!(
    "  talker after processing: alone {:.1} dBFS, during far-end playback {:.1} dBFS: level drop {:.1} dB",
    dbfs(rms(&pick(alone))),
    dbfs(rms(&pick(both))),
    dbfs(rms(&pick(alone))) - dbfs(rms(&pick(both))),
  );
  println!(
    "  per 20 ms block over {} speech blocks: median loss {:.1} dB, 90th percentile {:.1} dB, blocks losing > 6 dB {:.0}%, > 12 dB {:.0}%",
    loss.len(),
    quantile(0.5),
    quantile(0.9),
    share(6.0),
    share(12.0),
  );
  let onset_median = onset_loss.get(onset_loss.len() / 2).copied().unwrap_or(0.0);
  let onset_worst = onset_loss.last().copied().unwrap_or(0.0);
  let clipped = onset_loss.iter().filter(|&&l| l > 6.0).count();
  println!(
    "  word onsets (first 60 ms): {} onsets, median loss {onset_median:.1} dB, worst {onset_worst:.1} dB, {clipped} lose > 6 dB",
    onset_loss.len()
  );
}
