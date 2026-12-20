//! Cuts the processed microphone stream into 20 ms chunks of 16-bit PCM.

use crate::convert::sample_to_i16;
use crate::{CHUNK_SAMPLES, Pcm};

/// Collects float samples and hands out full [`CHUNK_SAMPLES`] chunks.
#[derive(Debug)]
pub struct Chunker {
  pending: Pcm,
}

impl Default for Chunker {
  fn default() -> Self {
    Self {
      pending: Vec::with_capacity(CHUNK_SAMPLES),
    }
  }
}

impl Chunker {
  /// Adds `samples`, calling `emit` with every chunk that fills up.
  pub fn push(&mut self, samples: &[f32], mut emit: impl FnMut(Pcm)) {
    for &sample in samples {
      self.pending.push(sample_to_i16(sample));
      if self.pending.len() == CHUNK_SAMPLES {
        emit(std::mem::replace(&mut self.pending, Vec::with_capacity(CHUNK_SAMPLES)));
      }
    }
  }

  /// Drops a partial chunk, so audio from before a mute never joins audio from after it.
  pub fn clear(&mut self) {
    self.pending.clear();
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::convert::count_f32;

  #[test]
  fn emits_exact_chunks_across_uneven_pushes() {
    let mut chunker = Chunker::default();
    let mut chunks = Vec::new();
    let input: Vec<f32> = (0..1_500).map(|i| count_f32(i % 100) / 200.0).collect();
    for piece in input.chunks(137) {
      chunker.push(piece, |chunk| chunks.push(chunk));
    }
    assert_eq!(chunks.len(), 3);
    assert!(chunks.iter().all(|c| c.len() == CHUNK_SAMPLES));
    let flat: Vec<i16> = chunks.concat();
    let expected: Vec<i16> = input.iter().take(1_440).map(|&s| sample_to_i16(s)).collect();
    assert_eq!(flat, expected);
  }

  #[test]
  fn clear_drops_the_partial_chunk() {
    let mut chunker = Chunker::default();
    let mut chunks = Vec::new();
    chunker.push(&[0.5; 300], |chunk| chunks.push(chunk));
    chunker.clear();
    chunker.push(&[0.25; 480], |chunk| chunks.push(chunk));
    assert_eq!(chunks.len(), 1);
    assert!(chunks.first().unwrap().iter().all(|&s| s == sample_to_i16(0.25)));
  }
}
