//! The WebRTC audio processing module (sonora, a pure-Rust port of WebRTC's APM): its configuration from
//! [`AudioConfig`] and the 10 ms frame calls.

use sonora::config::{
  AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, NoiseSuppression, NoiseSuppressionLevel,
};
use sonora::{AudioProcessing, Config, StreamConfig};

use crate::AudioConfig;

/// The module's processing rate, in Hz.
pub const APM_RATE: u32 = 48_000;

/// Most gain the level control adds, in dB. The module's default of 50 dB lifts the faint residual of the assistant's
/// own voice, after echo cancellation and denoising leave little else, to talking level; 30 dB still brings a quiet
/// talker far from the microphone up to speech level.
const MAX_GAIN_DB: f32 = 30.0;

/// Samples in one 10 ms frame at [`APM_RATE`].
pub const FRAME: usize = 480;

/// How the WebRTC engine's capture chain is laid out for a config: the module itself, then optionally the neural
/// suppressor and a second module that only levels gain (so gain control sees denoised audio).
#[derive(Debug, Clone)]
pub struct Plan {
  /// The main module: high-pass, echo canceller, and the statistical suppressor and gain control when no neural
  /// stage replaces them.
  pub module: Config,
  /// Run the neural suppressor after the module.
  #[cfg_attr(
    not(feature = "neural-denoise"),
    allow(dead_code, reason = "read only with the neural-denoise feature")
  )]
  pub neural: bool,
  /// A gain-control-only module after the neural suppressor.
  pub post_gain: Option<Config>,
}

/// The chain for `config`. The high-pass filter runs whenever any processing does; with everything off the module
/// passes audio through untouched.
pub fn plan(config: &AudioConfig) -> Plan {
  let any = config.echo_cancellation || config.noise_suppression || config.auto_gain;
  let neural = cfg!(feature = "neural-denoise") && config.noise_suppression && config.neural_noise_suppression;
  let gain = || GainController2 {
    input_volume_controller: false,
    adaptive_digital: Some(AdaptiveDigital {
      max_gain_db: MAX_GAIN_DB,
      ..AdaptiveDigital::default()
    }),
    fixed_digital: sonora::config::FixedDigital::default(),
  };
  Plan {
    module: Config {
      high_pass_filter: any.then(HighPassFilter::default),
      echo_canceller: config.echo_cancellation.then(EchoCanceller::default),
      noise_suppression: (config.noise_suppression && !neural).then_some(NoiseSuppression {
        level: NoiseSuppressionLevel::High,
        analyze_linear_aec_output_when_available: true,
      }),
      gain_controller2: (config.auto_gain && !neural).then(gain),
      ..Config::default()
    },
    neural,
    post_gain: (config.auto_gain && neural).then(|| Config {
      gain_controller2: Some(gain()),
      ..Config::default()
    }),
  }
}

/// One running processing module at 48 kHz mono.
pub struct Processor {
  apm: AudioProcessing,
  scratch: Vec<f32>,
}

impl Processor {
  /// A module with `config`.
  pub fn new(config: Config) -> Self {
    let stream = StreamConfig::new(APM_RATE, 1);
    let apm = AudioProcessing::builder()
      .config(config)
      .capture_config(stream)
      .render_config(stream)
      .build();
    Self {
      apm,
      scratch: vec![0.0; FRAME],
    }
  }

  /// Feeds one 10 ms frame of what the speakers played.
  pub fn render(&mut self, frame: &[f32]) {
    // A frame of the wrong size is refused by the module; frames here are always FRAME long.
    let _ = self
      .apm
      .process_render_f32(&[frame], &mut [self.scratch.as_mut_slice()]);
  }

  /// Processes one 10 ms microphone frame into `out`; `delay_ms` is the render-to-capture delay hint.
  pub fn capture(&mut self, frame: &[f32], delay_ms: i32, out: &mut [f32]) {
    // Out-of-range hints are clamped by the module, which is what is wanted.
    let _ = self.apm.set_stream_delay_ms(delay_ms);
    if self.apm.process_capture_f32(&[frame], &mut [out]).is_err() {
      out.fill(0.0);
    }
  }

  /// Processes one 10 ms frame in place (for a module with no echo canceller).
  pub fn capture_in_place(&mut self, frame: &mut [f32]) {
    if let Some(scratch) = self.scratch.get_mut(..frame.len()) {
      scratch.copy_from_slice(frame);
    }
    let _ = self.apm.process_capture_f32(&[self.scratch.as_slice()], &mut [frame]);
  }

  /// The echo canceller's echo return loss enhancement, in dB, when it has one.
  pub fn erle_db(&self) -> Option<f64> {
    self.apm.statistics().echo_return_loss_enhancement
  }

  /// The echo canceller's estimated echo path delay, in ms, when it has one.
  pub fn delay_ms(&self) -> Option<i32> {
    self.apm.statistics().delay_ms
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::convert::count_f32;
  use crate::level::{dbfs, rms};

  #[test]
  fn statistical_chain_maps_each_switch() {
    let all = plan(&AudioConfig {
      neural_noise_suppression: false,
      ..AudioConfig::default()
    });
    assert!(!all.neural && all.post_gain.is_none());
    assert!(all.module.echo_canceller.is_some() && all.module.high_pass_filter.is_some());
    assert_eq!(
      all.module.noise_suppression.as_ref().map(|n| n.level),
      Some(NoiseSuppressionLevel::High)
    );
    let gain = all.module.gain_controller2.as_ref();
    assert!(gain.is_some_and(|g| g.adaptive_digital.is_some() && !g.input_volume_controller));

    let echo_only = plan(&AudioConfig {
      noise_suppression: false,
      auto_gain: false,
      ..AudioConfig::default()
    });
    assert!(echo_only.module.echo_canceller.is_some());
    assert!(echo_only.module.noise_suppression.is_none() && echo_only.module.gain_controller2.is_none());
    assert!(!echo_only.neural, "no suppression means no neural stage either");

    let none = plan(&AudioConfig {
      noise_suppression: false,
      echo_cancellation: false,
      auto_gain: false,
      ..AudioConfig::default()
    });
    assert!(none.module.high_pass_filter.is_none() && none.module.echo_canceller.is_none());
  }

  #[test]
  fn neural_chain_moves_suppression_and_gain_after_the_module() {
    let neural = plan(&AudioConfig::default());
    if cfg!(feature = "neural-denoise") {
      assert!(neural.neural);
      assert!(neural.module.noise_suppression.is_none() && neural.module.gain_controller2.is_none());
      assert!(neural.module.echo_canceller.is_some());
      assert!(
        neural
          .post_gain
          .as_ref()
          .is_some_and(|c| c.gain_controller2.is_some() && c.echo_canceller.is_none())
      );
    } else {
      assert!(!neural.neural && neural.module.noise_suppression.is_some());
    }
  }

  #[test]
  fn echo_canceller_removes_a_pure_echo() {
    let config = AudioConfig {
      noise_suppression: false,
      auto_gain: false,
      ..AudioConfig::default()
    };
    let mut processor = Processor::new(plan(&config).module);
    // Deterministic broadband far-end signal; the "room" returns it 30 ms later at half amplitude.
    let mut seed = 0x1234_5678_u32;
    let mut far = Vec::new();
    for i in 0..(FRAME * 600) {
      seed ^= seed << 13;
      seed ^= seed >> 17;
      seed ^= seed << 5;
      let noise = count_f32(usize::try_from(seed % 2_000).unwrap()) / 1_000.0 - 1.0;
      let envelope = if (i / 9_600) % 3 == 2 { 0.0 } else { 0.2 };
      far.push(noise * envelope);
    }
    let delay = 1_440;
    let mut residual_tail = Vec::new();
    let mut echo_tail = Vec::new();
    let mut out = vec![0.0; FRAME];
    for (index, frame) in far.as_chunks::<FRAME>().0.iter().enumerate() {
      processor.render(frame);
      let start = index * FRAME;
      let mic: Vec<f32> = (start..start + FRAME)
        .map(|i| if i >= delay { far[i - delay] * 0.5 } else { 0.0 })
        .collect();
      processor.capture(&mic, 30, &mut out);
      if index >= 400 {
        residual_tail.extend_from_slice(&out);
        echo_tail.extend_from_slice(&mic);
      }
    }
    let erle = 20.0 * (rms(&echo_tail) / rms(&residual_tail).max(1e-9)).log10();
    assert!(erle > 20.0, "ERLE {erle} dB");
  }

  /// Deterministic noise in -1..1.
  fn noise(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    count_f32(usize::try_from(*seed % 2_000).unwrap()) / 1_000.0 - 1.0
  }

  /// The level of `near` after a module, with `far` played and returned 30 ms later at half amplitude when given.
  fn talker_level(near: &[f32], far: Option<&[f32]>) -> f32 {
    let config = AudioConfig {
      noise_suppression: false,
      auto_gain: false,
      ..AudioConfig::default()
    };
    let mut processor = Processor::new(plan(&config).module);
    let silence = vec![0.0; near.len()];
    let far = far.unwrap_or(&silence);
    let mut out = vec![0.0; FRAME];
    let mut tail = Vec::new();
    for (index, (near_frame, far_frame)) in near
      .as_chunks::<FRAME>()
      .0
      .iter()
      .zip(far.as_chunks::<FRAME>().0)
      .enumerate()
    {
      processor.render(far_frame);
      let start = index * FRAME;
      let mic: Vec<f32> = (start..start + FRAME)
        .map(|i| near_frame[i - start] + if i >= 1_440 { far[i - 1_440] * 0.5 } else { 0.0 })
        .collect();
      processor.capture(&mic, 30, &mut out);
      if index >= 400 {
        tail.extend(
          out
            .iter()
            .zip(&near[start..start + FRAME])
            .filter(|(_, n)| n.abs() > 0.0)
            .map(|(o, _)| *o),
        );
      }
    }
    dbfs(rms(&tail))
  }

  #[test]
  fn a_talker_over_the_echo_survives_suppression() {
    let mut seed = 0x0bad_cafe_u32;
    let far: Vec<f32> = (0..FRAME * 800).map(|_| noise(&mut seed) * 0.2).collect();
    // A second talker in bursts, 200 ms on and 300 ms off, 10 dB above an echo of 0.1.
    let near: Vec<f32> = (0..FRAME * 800)
      .map(|i| {
        if (i / 4_800) % 5 < 2 {
          noise(&mut seed) * 0.32
        } else {
          0.0
        }
      })
      .collect();
    let loss = talker_level(&near, None) - talker_level(&near, Some(&far));
    // Noise is a harder talker than speech for the suppressor (real speech 10 dB over the echo loses under 1 dB in
    // `probe doubletalk`); this guards against the canceller eating the talker outright.
    assert!(loss < 8.0, "lost {loss} dB 10 dB above the echo");
  }
}
