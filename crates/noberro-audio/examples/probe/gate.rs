//! `probe gate`: keystrokes and speech through the speech gate.
//!
//! A second output (`--near-output`, a real speaker: a laptop's small speakers ring and make keystrokes sound voiced)
//! plays a typing recording, a speech file, and both mixed, as sounds in the room. Three engines listen at once on the same microphone: a raw one (the reference), the WebRTC
//! engine with the gate, and the same without it, so gated and ungated audio cover the same moments.

use std::thread;
use std::time::Duration;

use noberro_audio::{AudioConfig, AudioIo, Engine};

use super::{
  Result, collect, config, dbfs, gain, out_dir, raw_config, rms, samples_seconds, to_i16, to_index, to_samples,
  write_wav,
};

const RATE: f64 = 24_000.0;
/// 10 ms at 24 kHz.
const BLOCK: usize = 240;

/// What the three engines delivered.
struct Run {
  raw: Vec<i16>,
  gated: Vec<i16>,
  ungated: Vec<i16>,
}

/// Plays `signal` through `near_output` while the raw, gated, and ungated engines record for `seconds`.
fn run(near_output: &str, neural: bool, signal: &[i16], seconds: f64) -> Result<Run> {
  let talker = AudioConfig {
    output_device: Some(near_output.to_owned()),
    ..raw_config(Engine::WebRtc)
  };
  let ungated_config = config(Engine::WebRtc, true, true, true, neural);
  let gated_config = AudioConfig {
    speech_gate: true,
    ..ungated_config.clone()
  };
  let (talker, mut raw_rx) = AudioIo::start(talker)?;
  let (gated, mut gated_rx) = AudioIo::start(gated_config)?;
  let (ungated, mut ungated_rx) = AudioIo::start(ungated_config)?;
  thread::sleep(Duration::from_millis(1_500));
  for rx in [&mut raw_rx, &mut gated_rx, &mut ungated_rx] {
    while rx.try_recv().is_ok() {}
  }
  talker.play(signal.to_vec());
  let want = to_samples(seconds);
  let run = thread::scope(|scope| {
    let raw = scope.spawn(|| collect(&mut raw_rx, want));
    let gated = scope.spawn(|| collect(&mut gated_rx, want));
    let ungated = collect(&mut ungated_rx, want);
    Run {
      raw: raw.join().unwrap_or_default(),
      gated: gated.join().unwrap_or_default(),
      ungated,
    }
  });
  drop((talker, gated, ungated));
  Ok(run)
}

/// The probe command.
pub fn measure(near_output: &str, speech: &[i16], recorded: &[i16], typing_gain: f64) -> Result<()> {
  let keys = gain(recorded, typing_gain);
  println!(
    "speech gate: recorded typing ({:.0} s, peak {:.1} dBFS in the file) and {:.1} s of speech played through \
     {near_output}; levels in dBFS at 24 kHz",
    samples_seconds(&keys),
    dbfs(peak(&keys)),
    samples_seconds(speech),
  );
  println!("\ntyping alone (peak / RMS / 95th percentile of 10 ms blocks; gate: share of 10 ms blocks passed):");
  for (neural, label) in [(true, "neural denoiser"), (false, "statistical suppressor")] {
    let run = run(near_output, neural, &keys, samples_seconds(&keys) + 1.0)?;
    save(
      &format!("typing-{}", if neural { "neural" } else { "statistical" }),
      &run,
    )?;
    let skip = to_samples(0.5);
    let level = |samples: &[i16]| {
      let samples = samples.get(skip..).unwrap_or_default();
      format!(
        "{:6.1} / {:6.1} / {:6.1}",
        dbfs(peak(samples)),
        dbfs(rms(samples)),
        block_percentile(samples, 0.95)
      )
    };
    println!("  {label}:");
    println!("    microphone        {}", level(&run.raw));
    println!("    processed         {}", level(&run.ungated));
    println!(
      "    processed + gate  {}   gate open {:.1}% of blocks",
      level(&run.gated),
      passed(run.gated.get(skip..).unwrap_or_default())
    );
  }

  let tail = 1.5;
  let mixed: Vec<i16> = speech
    .iter()
    .zip(keys.iter().cycle())
    .map(|(&s, &k)| to_i16((f64::from(s) + f64::from(k)) / 32_768.0))
    .collect();
  for (name, slug, signal) in [
    ("speech alone", "alone", speech),
    ("speech while typing", "typing", mixed.as_slice()),
  ] {
    let run = run(near_output, true, signal, samples_seconds(signal) + tail)?;
    save(&format!("speech-{slug}"), &run)?;
    println!("\n{name} (neural denoiser; gated against the same moments ungated):");
    report_speech(speech, &run);
  }
  Ok(())
}

fn save(name: &str, run: &Run) -> Result<()> {
  write_wav(&out_dir().join(format!("gate-{name}-raw.wav")), &run.raw)?;
  write_wav(&out_dir().join(format!("gate-{name}-gated.wav")), &run.gated)?;
  write_wav(&out_dir().join(format!("gate-{name}-ungated.wav")), &run.ungated)
}

fn peak(samples: &[i16]) -> f64 {
  samples
    .iter()
    .map(|&s| (f64::from(s) / 32_768.0).abs())
    .fold(0.0, f64::max)
}

/// The `p` quantile of 10 ms block levels.
fn block_percentile(samples: &[i16], p: f64) -> f64 {
  let mut levels: Vec<f64> = samples.chunks(BLOCK).map(|c| dbfs(rms(c))).collect();
  levels.sort_by(f64::total_cmp);
  levels
    .get(to_index(p * f64::from(u32::try_from(levels.len()).unwrap_or(0))))
    .copied()
    .unwrap_or(-140.0)
}

/// Percent of 10 ms blocks with any sound.
fn passed(samples: &[i16]) -> f64 {
  let blocks = samples.chunks(BLOCK);
  let total = blocks.len().max(1);
  let open = samples.chunks(BLOCK).filter(|c| c.iter().any(|&s| s != 0)).count();
  100.0 * f64::from(u32::try_from(open).unwrap_or(0)) / f64::from(u32::try_from(total).unwrap_or(1))
}

/// How far `later` lags `earlier`, in samples, up to `max` seconds.
fn lag(earlier: &[i16], later: &[i16], max: f64) -> usize {
  let (a, b): (Vec<f64>, Vec<f64>) = (
    earlier.iter().map(|&s| f64::from(s)).collect(),
    later.iter().map(|&s| f64::from(s)).collect(),
  );
  let window = a.len().min(to_samples(6.0));
  let score = |lag: usize| -> f64 { a.iter().take(window).zip(b.iter().skip(lag)).map(|(x, y)| x * y).sum() };
  let coarse = (0..to_samples(max))
    .step_by(8)
    .max_by(|&l, &m| score(l).total_cmp(&score(m)))
    .unwrap_or(0);
  (coarse.saturating_sub(8)..coarse + 8)
    .max_by(|&l, &m| score(l).total_cmp(&score(m)))
    .unwrap_or(coarse)
}

/// Word onsets and short pauses of the source speech, gated against ungated output over the same moments.
fn report_speech(source: &[i16], run: &Run) {
  let delay = lag(&run.ungated, &run.gated, 0.15);
  let gated: Vec<i16> = run.gated.get(delay..).map_or_else(Vec::new, <[i16]>::to_vec);
  // Where the words are comes from the source file, shifted to where it lands in the output.
  let arrival = lag(source, &run.ungated, 0.4);
  let block = 2 * BLOCK;
  let levels: Vec<f64> = source.chunks(block).map(|c| dbfs(rms(c))).collect();
  let loudest = levels.iter().copied().fold(f64::MIN, f64::max);
  let active: Vec<bool> = levels.iter().map(|&l| l > loudest - 40.0).collect();
  let at = |from: usize, blocks: usize, samples: &[i16]| {
    let start = arrival + from * block;
    dbfs(rms(
      samples
        .get(start..(start + blocks * block).min(samples.len()))
        .unwrap_or_default(),
    ))
  };
  let mut onsets = Vec::new();
  for i in 5..active.len() {
    if active.get(i) == Some(&true) && active.get(i - 5..i).is_some_and(|before| before.iter().all(|a| !a)) {
      onsets.push(at(i, 3, &run.ungated) - at(i, 3, &gated));
    }
  }
  onsets.sort_by(f64::total_cmp);
  // Pauses under 400 ms between words: a chop is a fully silent 10 ms of gated output inside one.
  let mut short = 0;
  let mut chopped = 0;
  let mut i = 1;
  while i < active.len() {
    let pause_start = active.get(i) == Some(&false) && active.get(i - 1) == Some(&true);
    let end = pause_start
      .then(|| (i..active.len()).find(|&j| active.get(j) == Some(&true)))
      .flatten();
    match end {
      Some(end) if (end - i) * 20 < 400 => {
        short += 1;
        let start = arrival + i * block;
        let silent = gated
          .get(start..(arrival + end * block).min(gated.len()))
          .unwrap_or_default()
          .chunks(BLOCK)
          .any(|c| c.iter().all(|&s| s == 0));
        chopped += usize::from(silent);
        i = end;
      }
      _ => i += 1,
    }
  }
  let median = onsets.get(onsets.len() / 2).copied().unwrap_or(0.0);
  let worst = onsets.last().copied().unwrap_or(0.0);
  println!(
    "  gate delay {:.1} ms; speech level ungated {:.1} dBFS, gated {:.1} dBFS",
    f64::from(u32::try_from(delay).unwrap_or(0)) * 1_000.0 / RATE,
    dbfs(rms(&run.ungated)),
    dbfs(rms(&gated))
  );
  println!(
    "  word onsets (first 60 ms): {} onsets, median loss {median:.1} dB, worst {worst:.1} dB, {} lose more than 3 dB",
    onsets.len(),
    onsets.iter().filter(|&&l| l > 3.0).count()
  );
  println!(
    "  pauses under 400 ms: {short}, closed by the gate: {chopped}; gate open {:.1}% of blocks",
    passed(&gated)
  );
}
