import Foundation

/// One frame of the `/v1/talk` stream: a type byte, a big-endian `u32` length, and the payload.
enum Frame: Equatable, Sendable {
  /// One Opus packet: 20 ms (480 samples) of mono audio at 24,000 Hz.
  case audio(Data)
  /// One JSON object with a `type` field.
  case message(Data)

  static let audioType: UInt8 = 0x01
  static let messageType: UInt8 = 0x02
  static let headerLength = 5
  static let maxPayload = 65_536

  /// The frame as it goes on the wire.
  var encoded: Data {
    let (type, payload) =
      switch self {
      case .audio(let payload): (Self.audioType, payload)
      case .message(let payload): (Self.messageType, payload)
      }
    var out = Data(capacity: Self.headerLength + payload.count)
    out.append(type)
    withUnsafeBytes(of: UInt32(payload.count).bigEndian) { out.append(contentsOf: $0) }
    out.append(payload)
    return out
  }
}

/// A frame that breaks the protocol; the stream that carried it cannot continue.
enum FrameError: Error, Equatable {
  case payloadTooLarge(Int)
}

/// Splits a byte stream into frames, whatever the chunk boundaries. Unknown frame types are skipped.
struct FrameDecoder: Sendable {
  private var buffer: [UInt8] = []
  private var cursor = 0

  mutating func push(_ chunk: Data) throws(FrameError) -> [Frame] {
    buffer.append(contentsOf: chunk)
    var frames: [Frame] = []
    while buffer.count - cursor >= Frame.headerLength {
      let type = buffer[cursor]
      let length =
        Int(buffer[cursor + 1]) << 24 | Int(buffer[cursor + 2]) << 16 | Int(buffer[cursor + 3]) << 8
        | Int(buffer[cursor + 4])
      guard length <= Frame.maxPayload else { throw .payloadTooLarge(length) }
      let start = cursor + Frame.headerLength
      guard buffer.count - start >= length else { break }
      let payload = Data(buffer[start..<start + length])
      cursor = start + length
      switch type {
      case Frame.audioType:
        frames.append(.audio(payload))
      case Frame.messageType:
        frames.append(.message(payload))
      default:
        continue
      }
    }
    if cursor == buffer.count {
      buffer.removeAll(keepingCapacity: true)
      cursor = 0
    } else if cursor >= Frame.maxPayload {
      buffer.removeFirst(cursor)
      cursor = 0
    }
    return frames
  }
}
