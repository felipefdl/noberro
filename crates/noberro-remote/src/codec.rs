//! Audio on the wire: Opus, one packet per 20 ms (480 samples) of 24 kHz mono, one encoder and one decoder per talk
//! stream. The assistant's voice is encoded for speech at 32 kbit/s; a stretch's last packet is padded with silence,
//! and the padding is kept apart so playback positions stay in the session's samples.

use std::collections::VecDeque;

use bytes::Bytes;
use noberro_session::audio::SAMPLE_RATE;
use opus::{Application, Bitrate, Channels, Decoder, Encoder, Signal};

use crate::frame;
use crate::switch::Outbox;

/// Samples in one packet: 20 ms at 24 kHz.
pub const FRAME: usize = 480;
/// The assistant's voice on the wire, in bits per second.
pub const BITRATE: i32 = 32_000;
/// Room for one encoded packet: far more than 20 ms at any bitrate Opus allows.
const PACKET_MAX: usize = 1_500;
/// The longest packet Opus decodes: 120 ms.
const DECODED_MAX: usize = FRAME * 6;
const _: () = assert!(SAMPLE_RATE == 24_000);

/// One stream's downlink: the session's audio re-chunked into 20 ms packets. Positions here count the stream's wire
/// samples, padding included; [`Downlink::played`] turns a device's report back into the session's samples.
pub struct Downlink {
  stream: u64,
  out: Outbox,
  encoder: Encoder,
  /// The start of the next packet, short of [`FRAME`].
  pending: Vec<i16>,
  /// Samples in the packets sent, padding included.
  wire: u64,
  /// Padding not yet below the reported position: where each starts on the wire and how long it is.
  pads: VecDeque<(u64, u64)>,
  /// Padding below the reported position.
  padded: u64,
  /// Session samples that never went on the wire (a flush dropped them before their packet was whole, or before the
  /// playout lead released them): where on the wire they would have been, and how many.
  skips: VecDeque<(u64, u64)>,
  /// Skipped samples at or below the reported position.
  skipped: u64,
  /// The device's last `played`.
  position: u64,
}

impl Downlink {
  /// A new encoder for stream `stream`, sending to `out`.
  pub fn new(stream: u64, out: Outbox) -> Result<Self, opus::Error> {
    let mut encoder = Encoder::new(SAMPLE_RATE, Channels::Mono, Application::Voip)?;
    encoder.set_bitrate(Bitrate::Bits(BITRATE))?;
    encoder.set_signal(Signal::Voice)?;
    Ok(Self {
      stream,
      out,
      encoder,
      pending: Vec::with_capacity(FRAME),
      wire: 0,
      pads: VecDeque::new(),
      padded: 0,
      skips: VecDeque::new(),
      skipped: 0,
      position: 0,
    })
  }

  /// The stream this downlink sends to.
  pub const fn stream(&self) -> u64 {
    self.stream
  }

  /// Where messages for this stream go.
  pub const fn out(&self) -> &Outbox {
    &self.out
  }

  /// Samples waiting for the rest of their packet.
  pub const fn pending(&self) -> usize {
    self.pending.len()
  }

  /// Sends every whole packet `samples` completes; the rest waits for more audio or [`Downlink::pad`].
  pub fn push(&mut self, samples: &[i16]) {
    let mut rest = samples;
    while !rest.is_empty() {
      let take = (FRAME - self.pending.len()).min(rest.len());
      let (now, later) = rest.split_at(take);
      self.pending.extend_from_slice(now);
      rest = later;
      if self.pending.len() == FRAME {
        self.send_pending();
      }
    }
  }

  /// Ends a stretch: the waiting samples go out as one packet padded with silence.
  pub fn pad(&mut self) {
    if self.pending.is_empty() {
      return;
    }
    let padding = FRAME - self.pending.len();
    self
      .pads
      .push_back((self.wire + widen(self.pending.len()), widen(padding)));
    self.pending.resize(FRAME, 0);
    self.send_pending();
  }

  /// Drops the waiting samples and counts `held` more the session played but never handed over (a flush): none of
  /// them is sent, and positions after this point count them as played.
  pub fn discard(&mut self, held: usize) {
    let skipped = widen(self.pending.len() + held);
    self.pending.clear();
    if skipped > 0 {
      self.skips.push_back((self.wire, skipped));
      self.prune();
    }
  }

  /// The device played (or dropped) `position` samples of this stream.
  pub fn report(&mut self, position: u64) {
    self.position = self.position.max(position.min(self.wire));
    self.prune();
  }

  fn prune(&mut self) {
    while let Some(&(start, len)) = self.pads.front() {
      if start + len > self.position {
        break;
      }
      self.padded += len;
      self.pads.pop_front();
    }
    while let Some(&(at, len)) = self.skips.front() {
      if at > self.position {
        break;
      }
      self.skipped += len;
      self.skips.pop_front();
    }
  }

  /// The session's samples of this stream the device has played: the reported position less the padding before it,
  /// plus the samples skipped before it.
  pub fn played(&self) -> u64 {
    let partial = self
      .pads
      .front()
      .map_or(0, |&(start, len)| self.position.saturating_sub(start).min(len));
    self.position - self.padded - partial + self.skipped
  }

  fn send_pending(&mut self) {
    let mut packet = [0_u8; PACKET_MAX];
    match self.encoder.encode(&self.pending, &mut packet) {
      Ok(length) => {
        let _ = self.out.send(frame::audio(packet.get(..length).unwrap_or_default()));
        self.wire += widen(FRAME);
      }
      // 480 samples into a buffer this large cannot fail; were it to, the samples are lost, not misplaced.
      Err(error) => tracing::warn!(%error, "an audio packet could not be encoded"),
    }
    self.pending.clear();
  }
}

/// One stream's uplink: Opus packets to 24 kHz samples.
pub struct Uplink {
  decoder: Decoder,
  samples: Vec<i16>,
}

impl Uplink {
  pub fn new() -> Result<Self, opus::Error> {
    Ok(Self {
      decoder: Decoder::new(SAMPLE_RATE, Channels::Mono)?,
      samples: vec![0; DECODED_MAX],
    })
  }

  /// The samples of `packet`, or why it does not decode.
  pub fn decode(&mut self, packet: &Bytes) -> Result<&[i16], String> {
    if packet.is_empty() {
      return Err("an empty audio frame".to_owned());
    }
    let count = self
      .decoder
      .decode(packet, &mut self.samples, false)
      .map_err(|error| error.to_string())?;
    Ok(self.samples.get(..count).unwrap_or_default())
  }
}

fn widen(count: usize) -> u64 {
  u64::try_from(count).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
  use tokio::sync::mpsc;

  use super::*;
  use crate::frame::{AUDIO, Decoder as FrameDecoder, Frame};

  fn packets(out: &mut mpsc::UnboundedReceiver<Bytes>) -> Vec<Bytes> {
    let mut decoder = FrameDecoder::default();
    while let Ok(bytes) = out.try_recv() {
      assert_eq!(bytes[0], AUDIO);
      decoder.push(&bytes);
    }
    let mut packets = Vec::new();
    while let Some(Frame::Audio(packet)) = decoder.next_frame().unwrap() {
      packets.push(packet);
    }
    packets
  }

  #[test]
  fn audio_is_cut_into_20_ms_packets_and_a_padded_tail_does_not_count_as_played() {
    let (out, mut received) = mpsc::unbounded_channel();
    let mut link = Downlink::new(1, out).unwrap();
    link.push(&[1_000; 700]);
    assert_eq!(packets(&mut received).len(), 1, "one whole packet; 220 samples wait");
    assert_eq!(link.pending(), 220);
    link.pad();
    let sent = packets(&mut received);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].len() < 200, "about 32 kbit/s: {} bytes", sent[0].len());
    // The device plays both packets, 960 wire samples, of which 700 are the session's.
    link.report(600);
    assert_eq!(link.played(), 600);
    link.report(800);
    assert_eq!(link.played(), 700, "inside the padding nothing more counts");
    link.report(960);
    assert_eq!(link.played(), 700);
    link.push(&[1_000; 480]);
    link.report(1_440);
    assert_eq!(link.played(), 1_180, "after the padding, samples count again");
    link.report(5_000);
    assert_eq!(link.played(), 1_180, "a report past what was sent counts no further");
  }

  #[test]
  fn samples_dropped_before_the_wire_count_as_played_and_keep_later_positions_exact() {
    let (out, mut received) = mpsc::unbounded_channel();
    let mut link = Downlink::new(1, out).unwrap();
    link.push(&[1_000; 700]);
    // A flush: the 220 waiting samples and 100 held back for the lead never go out.
    link.discard(100);
    link.push(&[1_000; 480]);
    assert_eq!(packets(&mut received).len(), 2);
    link.report(480);
    assert_eq!(
      link.played(),
      480 + 320,
      "the skipped samples count once the device is past them"
    );
    link.report(960);
    assert_eq!(link.played(), 1_280, "every session sample: 700 + 100 + 480");
  }

  #[test]
  fn a_tone_comes_back_through_the_codec() {
    let (out, mut received) = mpsc::unbounded_channel();
    let mut link = Downlink::new(1, out).unwrap();
    let tone = tone();
    link.push(&tone);
    let mut uplink = Uplink::new().unwrap();
    let decoded: Vec<i16> = packets(&mut received)
      .iter()
      .flat_map(|packet| uplink.decode(packet).unwrap().to_vec())
      .collect();
    assert_eq!(decoded.len(), 24_000, "exactly the samples sent");
    let energy = |samples: &[i16]| samples.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / 12_000.0;
    let ratio = energy(&decoded[12_000..]) / energy(&tone[12_000..]);
    assert!((0.7..1.3).contains(&ratio), "the tone keeps its level: {ratio}");
  }

  #[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "samples of a tone well inside the i16 range"
  )]
  fn tone() -> Vec<i16> {
    (0..24_000_u32)
      .map(|i| {
        let phase = f64::from(i) * 440.0 / 24_000.0 * std::f64::consts::TAU;
        (phase.sin() * 8_000.0).round() as i16
      })
      .collect()
  }

  #[test]
  fn a_packet_that_does_not_decode_is_an_error_not_a_panic() {
    let mut uplink = Uplink::new().unwrap();
    assert!(uplink.decode(&Bytes::new()).is_err());
    assert!(uplink.decode(&Bytes::from_static(&[0xff; 3])).is_err());
  }
}
