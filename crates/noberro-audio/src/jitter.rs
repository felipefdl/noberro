//! The playback jitter buffer, read on the audio thread at 24 kHz.
//!
//! Network audio arrives in bursts, or in chunks paced in real time. The buffer holds back a short prebuffer (20 to
//! 60 ms, adapted to how often it ran dry) before it starts or resumes playing, and after running dry it waits that
//! long even when a whole chunk has landed, so a real-time source keeps that much ahead of the device. It fades at
//! every edge so starts, underruns, and flushes never click, and
//! trims silent 10 ms blocks when more audio sits queued than the target for a full second while the queue is short
//! (a source paced in real time that drifted ahead), so delay cannot creep up. Speech is never trimmed.

use rtrb::Consumer;

use crate::playout::FlushControl;

/// Fade length when a flush cuts audio off: 5 ms.
const FLUSH_FADE: usize = 120;
/// Fade length at starts and underruns: 2 ms.
const EDGE_FADE: usize = 48;
/// Prebuffer bounds and steps, in samples.
const TARGET_MIN: usize = 480;
const TARGET_START: usize = 960;
const TARGET_MAX: usize = 1_440;
const TARGET_UP: usize = 240;
const TARGET_DOWN: usize = 120;
/// Clean playback after which the prebuffer shrinks a step: 10 s.
const RELAX_AFTER: u64 = 240_000;
/// Audio that resumes within this long after running dry counts as an underrun rather than a new utterance: 300 ms.
const UNDERRUN_GAP: u64 = 7_200;
/// Window over which the queue's low-water mark decides whether to trim: 1 s.
const TRIM_WINDOW: u64 = 24_000;
/// Excess over the target that arms trimming: 40 ms.
const TRIM_MARGIN: usize = 960;
/// Queues longer than this hold a whole burst-delivered reply, which is not delay to trim: 1 s.
const TRIM_CEILING: usize = 24_000;
/// One trimmed block: 10 ms.
const TRIM_BLOCK: usize = 240;
/// Spacing between trims: 100 ms.
const TRIM_SPACING: u64 = 2_400;
/// A block is silent when no sample exceeds -60 dBFS.
const TRIM_SILENCE: f32 = 0.001;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
  /// Holding back output until the prebuffer fills; counts samples waited while audio is queued.
  Waiting {
    waited: usize,
  },
  Playing,
}

/// Counters the jitter buffer exposes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JitterStats {
  /// Times the buffer ran dry in the middle of audio.
  pub underruns: u64,
  /// Silent blocks dropped to shorten the delay.
  pub trims: u64,
  /// Current prebuffer, in samples.
  pub target: usize,
}

/// The consumer side of the playback queue.
pub struct JitterBuffer {
  consumer: Consumer<f32>,
  state: State,
  /// Samples taken out of the ring, played or dropped.
  read: u64,
  /// Samples pulled by the device, the buffer's clock.
  clock: u64,
  flush_seen: u64,
  discard_until: u64,
  fade_out_left: usize,
  fade_in_pos: usize,
  target: usize,
  /// Samples a source paced in real time must have queued before a start, set by [`JitterBuffer::set_lead`].
  lead: usize,
  last_dry: Option<u64>,
  clean_since: u64,
  window_min: usize,
  window_elapsed: u64,
  trim_armed: bool,
  last_trim: u64,
  stats: JitterStats,
}

impl JitterBuffer {
  /// The stream position the device has reached: samples taken out of the ring (played, or dropped by a flush),
  /// counted from the start of the stream like [`crate::playout::PlayQueue::position`].
  pub const fn position(&self) -> u64 {
    self.read
  }

  /// A jitter buffer reading from `consumer`.
  pub const fn new(consumer: Consumer<f32>) -> Self {
    Self {
      consumer,
      state: State::Waiting { waited: 0 },
      read: 0,
      clock: 0,
      flush_seen: 0,
      discard_until: 0,
      fade_out_left: 0,
      fade_in_pos: 0,
      target: TARGET_START,
      lead: 0,
      last_dry: None,
      clean_since: 0,
      window_min: usize::MAX,
      window_elapsed: 0,
      trim_armed: false,
      last_trim: 0,
      stats: JitterStats {
        underruns: 0,
        trims: 0,
        target: TARGET_START,
      },
    }
  }

  /// Makes every start wait until `samples` are queued (or that long has passed), and keeps trimming from eating
  /// into them. For a source that sends its audio as it is generated: nothing more is on the way when it stalls,
  /// so what is queued is all there is to play through the stall. Zero, the default, leaves the prebuffer alone.
  pub const fn set_lead(&mut self, samples: usize) {
    self.lead = samples;
  }

  /// What a start waits for: the prebuffer, or the lead when that is longer.
  const fn start_target(&self) -> usize {
    if self.lead > self.target {
      self.lead
    } else {
      self.target
    }
  }

  /// The counters.
  pub const fn stats(&self) -> JitterStats {
    self.stats
  }

  /// Fills `out` with the next samples of playback, silence when there are none.
  pub fn pull(&mut self, out: &mut [f32], flush: &FlushControl) {
    self.check_flush(flush);
    if self.fade_out_left > 0 {
      self.flush_fade(out);
    } else {
      self.play(out);
    }
    self.clock += crate::convert::widen(out.len());
    self.stats.target = self.target;
  }

  fn check_flush(&mut self, flush: &FlushControl) {
    let (seq, position) = flush.read();
    if seq == self.flush_seen {
      return;
    }
    self.flush_seen = seq;
    self.discard_until = self.discard_until.max(position);
    if self.state == State::Playing && self.read < self.discard_until {
      self.fade_out_left = FLUSH_FADE;
    } else {
      self.discard_flushed();
    }
  }

  /// Plays out the start of the flushed audio under a fade, then drops the rest of it.
  fn flush_fade(&mut self, out: &mut [f32]) {
    let old = usize::try_from(self.discard_until.saturating_sub(self.read)).unwrap_or(usize::MAX);
    let n = out.len().min(self.fade_out_left).min(old);
    let (head, tail) = out.split_at_mut(n);
    let (filled, _) = self.consumer.pop_partial_slice(head);
    let got = filled.len();
    for (i, sample) in filled.iter_mut().enumerate() {
      *sample *= crate::convert::count_f32(self.fade_out_left - i) / crate::convert::count_f32(FLUSH_FADE);
    }
    if let Some(rest) = head.get_mut(got..) {
      rest.fill(0.0);
    }
    tail.fill(0.0);
    self.read += crate::convert::widen(got);
    self.fade_out_left -= got;
    if got < out.len() || self.fade_out_left == 0 {
      self.discard_flushed();
    }
  }

  fn discard_flushed(&mut self) {
    let old = usize::try_from(self.discard_until.saturating_sub(self.read)).unwrap_or(usize::MAX);
    let drop = old.min(self.consumer.slots());
    if let Ok(chunk) = self.consumer.read_chunk(drop) {
      chunk.commit_all();
    }
    self.read += crate::convert::widen(drop);
    self.fade_out_left = 0;
    self.state = State::Waiting { waited: 0 };
    self.last_dry = None;
  }

  fn play(&mut self, out: &mut [f32]) {
    if let State::Waiting { waited } = self.state {
      let available = self.consumer.slots();
      if available == 0 {
        self.state = State::Waiting { waited: 0 };
        out.fill(0.0);
        return;
      }
      // Audio that ran dry a moment ago comes from a source paced in real time. Playing its next chunk the moment
      // it lands would leave nothing queued when the chunk after it is a little late, so it runs dry again and
      // again. Holding the prebuffer's length first puts that much ahead of the device.
      let resuming = self
        .last_dry
        .is_some_and(|dry| self.clock.saturating_sub(dry) <= UNDERRUN_GAP);
      // A resume holds the prebuffer only: the lead of a start would be a long hole in the middle of a word.
      let hold = if resuming { self.target } else { self.start_target() };
      if waited < hold && (available < hold || resuming) {
        self.state = State::Waiting {
          waited: waited + out.len(),
        };
        out.fill(0.0);
        return;
      }
      self.start_playing();
    }
    self.maybe_trim();
    let available = self.consumer.slots();
    let (filled, rest) = self.consumer.pop_partial_slice(out);
    let got = filled.len();
    self.read += crate::convert::widen(got);
    for sample in filled.iter_mut() {
      if self.fade_in_pos >= EDGE_FADE {
        break;
      }
      *sample *= crate::convert::count_f32(self.fade_in_pos) / crate::convert::count_f32(EDGE_FADE);
      self.fade_in_pos += 1;
    }
    rest.fill(0.0);
    if available <= out.len() {
      // Running dry: fade the tail so the cut to silence does not click.
      let fade = got.min(EDGE_FADE);
      if let Some(tail) = out.get_mut(got - fade..got) {
        for (i, sample) in tail.iter_mut().enumerate() {
          *sample *= crate::convert::count_f32(fade - i - 1) / crate::convert::count_f32(fade);
        }
      }
      self.state = State::Waiting { waited: 0 };
      self.last_dry = Some(self.clock + crate::convert::widen(got));
      return;
    }
    self.track_delay(out.len());
  }

  fn start_playing(&mut self) {
    if let Some(dry) = self.last_dry.take()
      && self.clock.saturating_sub(dry) <= UNDERRUN_GAP
    {
      self.stats.underruns += 1;
      self.target = (self.target + TARGET_UP).min(TARGET_MAX);
    }
    self.clean_since = self.clock;
    self.fade_in_pos = 0;
    self.state = State::Playing;
    self.window_min = usize::MAX;
    self.window_elapsed = 0;
  }

  /// Shrinks the prebuffer after long clean stretches and arms trimming when the queue holds too much.
  fn track_delay(&mut self, pulled: usize) {
    if self.clock.saturating_sub(self.clean_since) >= RELAX_AFTER && self.target > TARGET_MIN {
      self.target = (self.target - TARGET_DOWN).max(TARGET_MIN);
      self.clean_since = self.clock;
    }
    self.window_min = self.window_min.min(self.consumer.slots());
    self.window_elapsed += crate::convert::widen(pulled);
    if self.window_elapsed >= TRIM_WINDOW {
      self.trim_armed = self.window_min > self.start_target() + TRIM_MARGIN && self.window_min < TRIM_CEILING;
      self.window_min = usize::MAX;
      self.window_elapsed = 0;
    }
  }

  /// Drops the next 10 ms block if it is silent and the queue still holds more than it should.
  fn maybe_trim(&mut self) {
    if !self.trim_armed || self.clock.saturating_sub(self.last_trim) < TRIM_SPACING {
      return;
    }
    let available = self.consumer.slots();
    if available <= self.start_target() + TRIM_MARGIN + TRIM_BLOCK {
      self.trim_armed = false;
      return;
    }
    let Ok(chunk) = self.consumer.read_chunk(TRIM_BLOCK) else {
      return;
    };
    let (first, second) = chunk.as_slices();
    if first.iter().chain(second).all(|s| s.abs() < TRIM_SILENCE) {
      chunk.commit_all();
      self.read += crate::convert::widen(TRIM_BLOCK);
      self.stats.trims += 1;
      self.last_trim = self.clock;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::convert::sample_to_i16;
  use crate::playout::PlayQueue;

  const BLOCK: usize = 240;

  fn pair() -> (PlayQueue, JitterBuffer, FlushControl) {
    let (producer, consumer) = rtrb::RingBuffer::new(24_000 * 20);
    (
      PlayQueue::new(producer),
      JitterBuffer::new(consumer),
      FlushControl::default(),
    )
  }

  fn pcm(value: f32, len: usize) -> Vec<i16> {
    vec![sample_to_i16(value); len]
  }

  fn pull(buffer: &mut JitterBuffer, flush: &FlushControl, len: usize) -> Vec<f32> {
    let mut out = vec![0.0; len];
    buffer.pull(&mut out, flush);
    out
  }

  #[test]
  fn waits_for_the_prebuffer_then_plays() {
    let (mut queue, mut buffer, flush) = pair();
    queue.push(&pcm(0.5, 600));
    assert!(pull(&mut buffer, &flush, BLOCK).iter().all(|&s| s == 0.0));
    queue.push(&pcm(0.5, 600));
    let first = pull(&mut buffer, &flush, BLOCK);
    assert_eq!(first[0], 0.0, "fades in from silence");
    assert!((first[BLOCK - 1] - 0.5).abs() < 1e-3);
  }

  #[test]
  fn a_short_final_chunk_still_plays_after_the_wait() {
    let (mut queue, mut buffer, flush) = pair();
    queue.push(&pcm(0.5, 100));
    let mut played = 0;
    for _ in 0..10 {
      played += pull(&mut buffer, &flush, BLOCK).iter().filter(|&&s| s != 0.0).count();
    }
    assert!(played >= 90, "played {played}");
  }

  #[test]
  fn a_burst_plays_back_intact_without_underruns() {
    let (mut queue, mut buffer, flush) = pair();
    let burst: Vec<i16> = (0..24_000).map(|i| i16::try_from(i % 2_000).unwrap() + 100).collect();
    queue.push(&burst);
    let mut out = Vec::new();
    for _ in 0..100 {
      out.extend(pull(&mut buffer, &flush, BLOCK));
    }
    let expected: Vec<f32> = burst.iter().map(|&s| crate::convert::sample_from_i16(s)).collect();
    // Past the 2 ms fade-in the output is the input, sample for sample.
    assert_eq!(out.get(EDGE_FADE..23_000), expected.get(EDGE_FADE..23_000));
    assert_eq!(buffer.stats().underruns, 0);
  }

  #[test]
  fn running_dry_mid_reply_counts_an_underrun_and_grows_the_prebuffer() {
    let (mut queue, mut buffer, flush) = pair();
    queue.push(&pcm(0.5, 1_200));
    let mut last = Vec::new();
    for _ in 0..5 {
      last = pull(&mut buffer, &flush, BLOCK);
    }
    assert!(last[BLOCK - 1].abs() < 0.02, "the dry edge fades out");
    pull(&mut buffer, &flush, BLOCK);
    queue.push(&pcm(0.5, 2_400));
    for _ in 0..10 {
      pull(&mut buffer, &flush, BLOCK);
    }
    assert_eq!(buffer.stats().underruns, 1);
    assert_eq!(buffer.stats().target, TARGET_START + TARGET_UP);
  }

  #[test]
  fn a_source_paced_in_real_time_runs_dry_once_and_then_keeps_a_lead() {
    let (mut queue, mut buffer, flush) = pair();
    // 100 ms chunks, 100 ms apart, each up to 25 ms late: the cadence of a voice stream sent as it is spoken.
    let late = [0_u64, 240, 480, 120, 600, 0, 360, 600, 240, 0];
    let arrivals: Vec<u64> = (0..100_u64)
      .map(|i| i * 2_400 + late[usize::try_from(i).unwrap() % late.len()])
      .collect();
    let mut next = 0;
    let mut clock = 0_u64;
    while clock < 100 * 2_400 {
      while next < arrivals.len() && arrivals[next] <= clock {
        queue.push(&pcm(0.5, 2_400));
        next += 1;
      }
      pull(&mut buffer, &flush, BLOCK);
      clock += u64::try_from(BLOCK).unwrap();
    }
    assert!(
      buffer.stats().underruns <= 2,
      "ran dry {} times in 10 s",
      buffer.stats().underruns
    );
  }

  /// Plays 100 ms chunks that land at `arrivals` (in samples of device time) and returns how many samples of
  /// silence the device got between the first and the last sample of audio.
  fn holes(buffer: &mut JitterBuffer, queue: &mut PlayQueue, flush: &FlushControl, arrivals: &[u64]) -> usize {
    let mut next = 0;
    let mut clock = 0_u64;
    let mut out = Vec::new();
    while clock < arrivals[arrivals.len() - 1] + 24_000 {
      while next < arrivals.len() && arrivals[next] <= clock {
        queue.push(&pcm(0.5, 2_400));
        next += 1;
      }
      out.extend(pull(buffer, flush, BLOCK));
      clock += u64::try_from(BLOCK).unwrap();
    }
    let first = out.iter().position(|&s| s != 0.0).unwrap();
    let last = out.iter().rposition(|&s| s != 0.0).unwrap();
    // The 2 ms fades at the edges pass through zero for a sample.
    out[first..last].iter().filter(|&&s| s == 0.0).count()
  }

  #[test]
  fn a_lead_plays_through_a_stall_of_the_source_that_would_otherwise_be_a_hole() {
    // A stream generated as it is sent: 100 ms apart, then one chunk 156 ms late, and never catching up (a stall
    // measured on a live voice stream).
    let arrivals: Vec<u64> = (0..60_u64)
      .map(|i| i * 2_400 + if i >= 20 { 3_744 } else { 0 })
      .collect();
    let (mut queue, mut buffer, flush) = pair();
    let without = holes(&mut buffer, &mut queue, &flush, &arrivals);
    assert!(
      without > 3_000,
      "with nothing queued the stall is heard: {without} samples of silence"
    );

    let (mut queue, mut buffer, flush) = pair();
    buffer.set_lead(7_200);
    let with = holes(&mut buffer, &mut queue, &flush, &arrivals);
    assert!(with < 10, "{with} samples of silence inside the audio");
    assert_eq!(buffer.stats().underruns, 0);
  }

  #[test]
  fn a_lead_delays_only_the_start_and_trimming_leaves_it_alone() {
    let (mut queue, mut buffer, flush) = pair();
    buffer.set_lead(7_200);
    queue.push(&pcm(0.5, 2_400));
    for _ in 0..10 {
      assert!(
        pull(&mut buffer, &flush, BLOCK).iter().all(|&s| s == 0.0),
        "waits for the lead"
      );
    }
    queue.push(&pcm(0.5, 2_400));
    queue.push(&pcm(0.5, 2_400));
    assert!(
      pull(&mut buffer, &flush, BLOCK).iter().any(|&s| s != 0.0),
      "300 ms are queued: it plays"
    );
    // Silence arriving in real time for 5 s with the lead queued: none of it is trimmed.
    for _ in 0..50 {
      queue.push(&pcm(0.0, 2_400));
      for _ in 0..10 {
        pull(&mut buffer, &flush, BLOCK);
      }
    }
    assert_eq!(buffer.stats().trims, 0);
  }

  #[test]
  fn a_new_reply_after_a_pause_is_not_an_underrun() {
    let (mut queue, mut buffer, flush) = pair();
    queue.push(&pcm(0.5, 1_200));
    for _ in 0..60 {
      pull(&mut buffer, &flush, BLOCK);
    }
    queue.push(&pcm(0.5, 1_200));
    for _ in 0..10 {
      pull(&mut buffer, &flush, BLOCK);
    }
    assert_eq!(buffer.stats().underruns, 0);
  }

  #[test]
  fn the_position_follows_what_the_device_took_and_a_flush_jumps_it_to_the_queue_end() {
    let (mut queue, mut buffer, flush) = pair();
    queue.push(&pcm(0.5, 24_000));
    assert_eq!(queue.position(), 24_000);
    let mut pulled = 0;
    while buffer.position() == 0 {
      pull(&mut buffer, &flush, BLOCK);
      pulled += 1;
      assert!(pulled < 20, "playback starts after the prebuffer");
    }
    let started = buffer.position();
    for _ in 0..10 {
      pull(&mut buffer, &flush, BLOCK);
    }
    assert_eq!(
      buffer.position(),
      started + 10 * crate::convert::widen(BLOCK),
      "one block taken per block played"
    );
    queue.push(&pcm(0.5, 1_000));
    queue.flush(&flush);
    for _ in 0..5 {
      pull(&mut buffer, &flush, BLOCK);
    }
    assert_eq!(buffer.position(), queue.position(), "flushed audio counts as passed");
  }

  #[test]
  fn flush_fades_out_drops_old_audio_and_keeps_new_audio() {
    let (mut queue, mut buffer, flush) = pair();
    queue.push(&pcm(0.5, 24_000));
    for _ in 0..4 {
      pull(&mut buffer, &flush, BLOCK);
    }
    queue.flush(&flush);
    queue.push(&pcm(-0.25, 2_400));
    let faded = pull(&mut buffer, &flush, BLOCK);
    assert!((faded[0] - 0.5).abs() < 1e-3);
    assert!(
      faded.windows(2).take(FLUSH_FADE - 1).all(|w| w[1] <= w[0]),
      "monotonic fade"
    );
    assert!(faded[FLUSH_FADE..].iter().all(|&s| s == 0.0));
    let mut rest = Vec::new();
    for _ in 0..20 {
      rest.extend(pull(&mut buffer, &flush, BLOCK));
    }
    assert!(rest.iter().all(|&s| s <= 0.0), "no old audio after the flush");
    let new_audio = rest.iter().filter(|&&s| s < 0.0).count();
    assert!(new_audio >= 2_400 - EDGE_FADE, "new audio played: {new_audio}");
  }

  #[test]
  fn flush_while_waiting_drops_everything_at_once() {
    let (mut queue, mut buffer, flush) = pair();
    queue.push(&pcm(0.5, 300));
    pull(&mut buffer, &flush, BLOCK);
    queue.flush(&flush);
    let mut out = Vec::new();
    for _ in 0..10 {
      out.extend(pull(&mut buffer, &flush, BLOCK));
    }
    assert!(out.iter().all(|&s| s == 0.0));
  }

  #[test]
  fn trims_silence_when_a_paced_source_runs_ahead() {
    let (mut queue, mut buffer, flush) = pair();
    // 300 ms queued ahead of a source that then delivers in real time: speech blocks alternate with pauses.
    queue.push(&pcm(0.0, 7_200));
    let mut speech_in = 0;
    let mut speech_out = 0;
    for step in 0..2_000 {
      let speaking = (step / 25) % 2 == 0;
      queue.push(&pcm(if speaking { 0.3 } else { 0.0 }, BLOCK));
      speech_in += if speaking { BLOCK } else { 0 };
      speech_out += pull(&mut buffer, &flush, BLOCK)
        .iter()
        .filter(|s| s.abs() > 0.29)
        .count();
    }
    for _ in 0..200 {
      speech_out += pull(&mut buffer, &flush, BLOCK)
        .iter()
        .filter(|s| s.abs() > 0.29)
        .count();
    }
    assert!(buffer.stats().trims >= 10, "trims {}", buffer.stats().trims);
    // Every speech sample is still played (fades at the edges aside, none here since the queue never runs dry).
    assert_eq!(speech_out, speech_in);
  }

  #[test]
  fn a_whole_reply_queued_at_once_is_never_trimmed() {
    let (mut queue, mut buffer, flush) = pair();
    let mut reply = pcm(0.3, 48_000);
    reply.extend(pcm(0.0, 24_000));
    reply.extend(pcm(0.3, 48_000));
    queue.push(&reply);
    for _ in 0..400 {
      pull(&mut buffer, &flush, BLOCK);
    }
    assert_eq!(buffer.stats().trims, 0);
  }

  #[test]
  fn prebuffer_relaxes_after_clean_playback() {
    let (mut queue, mut buffer, flush) = pair();
    queue.push(&pcm(0.5, 1_200));
    for _ in 0..5 {
      pull(&mut buffer, &flush, BLOCK);
    }
    pull(&mut buffer, &flush, BLOCK);
    queue.push(&pcm(0.5, 24_000 * 12));
    for _ in 0..(24_000 * 11 / BLOCK) {
      pull(&mut buffer, &flush, BLOCK);
    }
    assert_eq!(buffer.stats().underruns, 1);
    assert_eq!(buffer.stats().target, TARGET_START + TARGET_UP - TARGET_DOWN);
  }
}
