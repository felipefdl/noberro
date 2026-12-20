//! Playback: the producer side of the queue ([`PlayQueue`], used by [`crate::AudioIo::play`]), the flush signal,
//! and the output chain the device callback runs ([`OutputChain`]: jitter buffer, resampler to the device rate,
//! limiter, meter).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};

use rtrb::Producer;

use crate::convert::{sample_from_i16, samples_for_ms, widen};
use crate::io::Shared;
use crate::jitter::JitterBuffer;
use crate::level::LevelMeter;
use crate::limiter::Limiter;
use crate::resample::PullResampler;
use crate::{AudioError, SAMPLE_RATE};

/// Seconds of playback the lock-free ring holds; more waits in an overflow queue on the caller's side.
pub const RING_SECONDS: usize = 20;

/// Tells the audio thread to drop everything queued before a point in the stream.
#[derive(Debug, Default)]
pub struct FlushControl {
  seq: AtomicU64,
  position: AtomicU64,
}

impl FlushControl {
  /// Asks the reader to drop samples before `position` (counted from the start of the stream).
  fn request(&self, position: u64) {
    self.position.store(position, Ordering::Release);
    self.seq.fetch_add(1, Ordering::Release);
  }

  /// The latest request: its sequence number and the position to drop up to.
  pub fn read(&self) -> (u64, u64) {
    let seq = self.seq.load(Ordering::Acquire);
    (seq, self.position.load(Ordering::Acquire))
  }
}

/// The writer side of the playback queue.
pub struct PlayQueue {
  producer: Producer<f32>,
  overflow: VecDeque<f32>,
  written: u64,
}

impl PlayQueue {
  /// A queue writing into `producer`.
  pub const fn new(producer: Producer<f32>) -> Self {
    Self {
      producer,
      overflow: VecDeque::new(),
      written: 0,
    }
  }

  /// Queues 24 kHz PCM.
  pub fn push(&mut self, pcm: &[i16]) {
    self.drain_overflow();
    let mut rest = pcm;
    if self.overflow.is_empty() {
      let take = rest.len().min(self.producer.slots());
      if let Ok(chunk) = self.producer.write_chunk_uninit(take) {
        let (head, tail) = rest.split_at(take);
        let wrote = chunk.fill_from_iter(head.iter().map(|&s| sample_from_i16(s)));
        self.written += widen(wrote);
        rest = tail;
      }
    }
    self.overflow.extend(rest.iter().map(|&s| sample_from_i16(s)));
  }

  /// Moves overflow into the ring as space frees up.
  pub fn drain_overflow(&mut self) {
    let take = self.overflow.len().min(self.producer.slots());
    if take == 0 {
      return;
    }
    if let Ok(chunk) = self.producer.write_chunk_uninit(take) {
      let wrote = chunk.fill_from_iter(self.overflow.drain(..take));
      self.written += widen(wrote);
    }
  }

  /// The stream position after everything queued so far: samples written to the ring plus those still waiting.
  pub fn position(&self) -> u64 {
    self.written + widen(self.overflow.len())
  }

  /// Drops everything queued so far; audio queued afterwards plays normally.
  pub fn flush(&mut self, control: &FlushControl) {
    self.overflow.clear();
    control.request(self.written);
  }
}

/// What an output device callback runs to fill its buffer with mono samples at the device rate.
pub struct OutputChain {
  shared: Arc<Shared>,
  jitter: Arc<Mutex<JitterBuffer>>,
  resampler: Option<PullResampler>,
  limiter: Limiter,
  meter: LevelMeter,
  rate: u32,
}

impl OutputChain {
  /// A chain for a device running at `rate` Hz. Allocates; call it before the stream starts.
  pub fn new(shared: Arc<Shared>, jitter: Arc<Mutex<JitterBuffer>>, rate: u32) -> Result<Self, AudioError> {
    let resampler = if rate == SAMPLE_RATE {
      None
    } else {
      // 5 ms output steps keep the staging delay small.
      Some(PullResampler::new(SAMPLE_RATE, rate, samples_for_ms(rate, 5).max(16))?)
    };
    Ok(Self {
      shared,
      jitter,
      resampler,
      limiter: Limiter::new(rate),
      meter: LevelMeter::default(),
      rate,
    })
  }

  /// Fills `out` (mono, device rate). Real-time safe: no allocation, no blocking lock, no logging.
  pub fn render(&mut self, out: &mut [f32]) {
    let mut jitter = match self.jitter.try_lock() {
      Ok(guard) => guard,
      Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
      Err(TryLockError::WouldBlock) => {
        out.fill(0.0);
        return;
      }
    };
    let flush = &self.shared.flush;
    jitter.set_lead(self.shared.playout_lead.load(Ordering::Relaxed));
    match self.resampler.as_mut() {
      None => jitter.pull(out, flush),
      Some(resampler) => resampler.pull(out, |input| jitter.pull(input, flush)),
    }
    let stats = jitter.stats();
    let played = jitter.position();
    drop(jitter);
    self.shared.played.store(played, Ordering::Relaxed);
    self.shared.stats.record_jitter(stats);
    self.limiter.process(out);
    self.shared.output_level.store(self.meter.update(out, self.rate));
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn overflow_beyond_the_ring_is_kept_in_order() {
    let (producer, mut consumer) = rtrb::RingBuffer::new(100);
    let mut queue = PlayQueue::new(producer);
    let pcm: Vec<i16> = (0..250).collect();
    queue.push(&pcm);
    let mut out = Vec::new();
    while out.len() < 250 {
      while let Ok(sample) = consumer.pop() {
        out.push(sample);
      }
      queue.drain_overflow();
    }
    let expected: Vec<f32> = pcm.iter().map(|&s| sample_from_i16(s)).collect();
    assert_eq!(out, expected);
  }

  #[test]
  fn flush_marks_the_written_position_and_clears_overflow() {
    let (producer, _consumer) = rtrb::RingBuffer::new(100);
    let mut queue = PlayQueue::new(producer);
    let control = FlushControl::default();
    queue.push(&[1; 150]);
    queue.flush(&control);
    assert_eq!(control.read(), (1, 100));
    assert!(queue.overflow.is_empty());
  }
}
