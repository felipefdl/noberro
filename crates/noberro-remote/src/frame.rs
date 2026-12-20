//! The frames of `/v1/talk` and the messages they carry: a type byte, a big-endian `u32` length, and the payload
//! (audio: one Opus packet, 20 ms of 24 kHz mono; message: one JSON object with a `type`).

use bytes::{Buf as _, BufMut as _, Bytes, BytesMut};
use serde::{Deserialize, Serialize};

/// Audio frame type.
pub const AUDIO: u8 = 0x01;
/// Message frame type.
pub const MESSAGE: u8 = 0x02;
/// The largest payload, in bytes.
pub const MAX_PAYLOAD: usize = 65_536;
/// Type byte and length.
const HEADER: usize = 5;

/// A frame read from a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
  /// One Opus packet of the microphone.
  Audio(Bytes),
  /// A message; an unknown `type` reads as [`DeviceMessage::Unknown`].
  Message(DeviceMessage),
}

/// Why a stream of frames cannot be read on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
  /// A payload over [`MAX_PAYLOAD`].
  #[error("a frame of {0} bytes is over the 65,536-byte limit")]
  TooLarge(usize),
}

/// What a device says.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceMessage {
  /// The first frame.
  Hello {
    /// The protocol version.
    protocol: u32,
    /// How the conversation starts.
    start: Start,
  },
  /// Mutes or unmutes the microphone.
  Mute {
    /// Muted.
    muted: bool,
  },
  /// Samples of this stream's audio played or dropped so far.
  Played {
    /// The position.
    position: u64,
  },
  /// The person hung up.
  End,
  /// How the device plays and records, after its audio starts and after every route or configuration change.
  AudioSetup(AudioSetup),
  /// A `type` this side does not know, or a known one it could not read; skipped.
  #[serde(other)]
  Unknown,
}

/// How a device plays and records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct AudioSetup {
  /// Where the assistant's voice plays.
  pub route: OutputRoute,
  /// The audio hardware's sample rate, in Hz.
  pub hardware_rate: u32,
  /// The output node's sample rate, in Hz.
  pub output_rate: u32,
  /// How the microphone is taken.
  pub input: InputMode,
}

/// Where a device plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputRoute {
  /// The device's own speaker.
  Speaker,
  /// Bluetooth hands-free (headset) audio.
  BluetoothHfp,
  /// Bluetooth stereo audio.
  BluetoothA2dp,
  /// Wired headphones.
  Wired,
  /// A car through `CarPlay`.
  Carplay,
  /// Anything else, including routes a later device names.
  #[serde(other)]
  Other,
}

/// How a device takes the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
  /// The system's voice processing: echo cancellation, noise suppression, gain.
  VoiceProcessing,
  /// The microphone as it is, with no echo cancellation.
  Plain,
  /// No microphone.
  None,
  /// A mode a later device names.
  #[serde(other)]
  Other,
}

/// How a `hello` starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Start {
  /// Opens a conversation or takes over the open one.
  Talk,
  /// The same, with a spoken catch-up.
  Brief,
  /// Continues the conversation this device held when its last stream dropped.
  Resume,
}

/// What the computer says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
  /// The answer to `hello`.
  Ready {
    /// The protocol version.
    protocol: u32,
    /// The computer's name.
    server: String,
  },
  /// What the session is doing.
  Phase {
    /// `connecting`, `reconnecting`, `listening`, `thinking`, or `speaking`.
    phase: &'static str,
  },
  /// The microphone's state.
  Muted {
    /// Muted.
    muted: bool,
  },
  /// Drop every queued sample now.
  Flush,
  /// A line of the conversation.
  Transcript {
    /// Stable while the line streams.
    id: u64,
    /// `user` or `assistant`.
    role: &'static str,
    /// The text so far.
    text: String,
    /// No more text will come.
    #[serde(rename = "final")]
    is_final: bool,
  },
  /// A tool call started or finished.
  Tool {
    /// A label for a person.
    name: String,
    /// Started (`true`) or finished.
    active: bool,
  },
  /// Something worth showing.
  Notice {
    /// The text.
    text: String,
  },
  /// Every 5 s.
  Ping,
  /// The last frame.
  Ended {
    /// Why.
    reason: EndReason,
    /// More, for `error`.
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
  },
}

/// Why a stream ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
  /// The conversation ended.
  Ended,
  /// The answer to the device's `end`.
  Hangup,
  /// Another device took the conversation.
  Replaced,
  /// The device was unpaired.
  Removed,
  /// `resume` found no conversation to continue.
  Gone,
  /// The session failed or the `hello` was not acceptable.
  Error,
}

/// Reads frames from bytes as they arrive.
#[derive(Debug, Default)]
pub struct Decoder {
  buffer: BytesMut,
}

impl Decoder {
  /// Adds bytes read from the stream.
  pub fn push(&mut self, bytes: &[u8]) {
    self.buffer.extend_from_slice(bytes);
  }

  /// The next whole frame, `None` until one has arrived. Frames of an unknown type are skipped; an error leaves the
  /// stream unreadable.
  pub fn next_frame(&mut self) -> Result<Option<Frame>, FrameError> {
    loop {
      let Some(header) = self.buffer.get(..HEADER) else {
        return Ok(None);
      };
      let kind = header.first().copied().unwrap_or_default();
      let mut length = [0_u8; 4];
      length.copy_from_slice(header.get(1..).unwrap_or_default());
      let length = usize::try_from(u32::from_be_bytes(length)).unwrap_or(usize::MAX);
      if length > MAX_PAYLOAD {
        return Err(FrameError::TooLarge(length));
      }
      if self.buffer.len() < HEADER + length {
        return Ok(None);
      }
      self.buffer.advance(HEADER);
      let payload = self.buffer.split_to(length).freeze();
      match kind {
        AUDIO => return Ok(Some(Frame::Audio(payload))),
        MESSAGE => {
          let message = serde_json::from_slice(&payload).unwrap_or_else(|error| {
            tracing::debug!(%error, "unreadable message skipped");
            DeviceMessage::Unknown
          });
          return Ok(Some(Frame::Message(message)));
        }
        other => tracing::debug!(kind = other, length, "frame of an unknown type skipped"),
      }
    }
  }
}

/// A frame of `kind` around `payload`, which must be at most [`MAX_PAYLOAD`] bytes.
fn encode(kind: u8, payload: &[u8]) -> Bytes {
  let mut frame = BytesMut::with_capacity(HEADER + payload.len());
  frame.put_u8(kind);
  frame.put_u32(u32::try_from(payload.len()).unwrap_or(u32::MAX));
  frame.put_slice(payload);
  frame.freeze()
}

/// A message frame.
pub fn message(message: &ServerMessage) -> Bytes {
  // Serializing these types cannot fail: no maps with non-string keys, no failing serializers.
  let payload = serde_json::to_vec(message).unwrap_or_default();
  encode(MESSAGE, &payload)
}

/// An audio frame around one Opus packet.
pub fn audio(packet: &[u8]) -> Bytes {
  encode(AUDIO, packet)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn raw(kind: u8, payload: &[u8]) -> Vec<u8> {
    encode(kind, payload).to_vec()
  }

  #[test]
  fn frames_split_anywhere_decode_in_order_and_unknown_types_are_skipped() {
    let mut bytes = raw(AUDIO, &[1, 0, 0xff]);
    bytes.extend(raw(0x7f, b"later versions"));
    bytes.extend(raw(MESSAGE, br#"{"type":"hello","protocol":2,"start":"resume"}"#));
    bytes.extend(raw(MESSAGE, br#"{"type":"wave","hand":"left"}"#));
    bytes.extend(raw(MESSAGE, br#"{"type":"played","position":480}"#));
    bytes.extend(raw(
      MESSAGE,
      br#"{"type":"audio_setup","route":"speaker","hardware_rate":48000,"output_rate":48000,"input":"plain"}"#,
    ));
    bytes.extend(raw(
      MESSAGE,
      br#"{"type":"audio_setup","route":"hearing_aid","hardware_rate":16000,"output_rate":16000,"input":"voice_processing"}"#,
    ));
    bytes.extend(raw(MESSAGE, br#"{"type":"end"}"#));
    let mut decoder = Decoder::default();
    let mut frames = Vec::new();
    for piece in bytes.chunks(3) {
      decoder.push(piece);
      while let Some(frame) = decoder.next_frame().unwrap() {
        frames.push(frame);
      }
    }
    assert_eq!(
      frames,
      [
        Frame::Audio(Bytes::from_static(&[1, 0, 0xff])),
        Frame::Message(DeviceMessage::Hello {
          protocol: 2,
          start: Start::Resume
        }),
        Frame::Message(DeviceMessage::Unknown),
        Frame::Message(DeviceMessage::Played { position: 480 }),
        Frame::Message(DeviceMessage::AudioSetup(AudioSetup {
          route: OutputRoute::Speaker,
          hardware_rate: 48_000,
          output_rate: 48_000,
          input: InputMode::Plain,
        })),
        Frame::Message(DeviceMessage::AudioSetup(AudioSetup {
          route: OutputRoute::Other,
          hardware_rate: 16_000,
          output_rate: 16_000,
          input: InputMode::VoiceProcessing,
        })),
        Frame::Message(DeviceMessage::End),
      ]
    );
  }

  #[test]
  fn oversized_payloads_are_errors_before_the_payload_arrives() {
    let mut decoder = Decoder::default();
    decoder.push(&[MESSAGE, 0, 1, 0, 1]);
    assert_eq!(decoder.next_frame(), Err(FrameError::TooLarge(65_537)));
    let mut decoder = Decoder::default();
    decoder.push(&[0x09, 0, 1, 0, 1]);
    assert_eq!(
      decoder.next_frame(),
      Err(FrameError::TooLarge(65_537)),
      "whatever the type"
    );
    let mut decoder = Decoder::default();
    decoder.push(&raw(AUDIO, &vec![0; MAX_PAYLOAD]));
    assert!(matches!(decoder.next_frame(), Ok(Some(Frame::Audio(packet))) if packet.len() == MAX_PAYLOAD));
  }

  #[test]
  fn an_audio_frame_wraps_one_packet_and_messages_match_the_contract() {
    assert_eq!(&audio(&[9, 8, 7])[..], &[AUDIO, 0, 0, 0, 3, 9, 8, 7]);
    let json = |message: &ServerMessage| {
      let frame = super::message(message);
      assert_eq!(frame[0], MESSAGE);
      String::from_utf8(frame[HEADER..].to_vec()).unwrap()
    };
    assert_eq!(
      json(&ServerMessage::Transcript {
        id: 3,
        role: "assistant",
        text: "Hi".to_owned(),
        is_final: false
      }),
      r#"{"type":"transcript","id":3,"role":"assistant","text":"Hi","final":false}"#
    );
    assert_eq!(
      json(&ServerMessage::Ended {
        reason: EndReason::Gone,
        message: None
      }),
      r#"{"type":"ended","reason":"gone"}"#
    );
    assert_eq!(json(&ServerMessage::Flush), r#"{"type":"flush"}"#);
  }
}
