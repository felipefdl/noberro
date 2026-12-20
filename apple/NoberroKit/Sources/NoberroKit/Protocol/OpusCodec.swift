import COpus
import COpusControl
import Foundation

/// The wire's audio: one Opus packet per 20 ms (480 samples) of 24 kHz mono, each direction one continuous Opus
/// stream per talk stream. The codec is libopus itself (`COpus`), the same build on every platform.
enum OpusFormat {
  static let sampleRate: Int32 = 24_000
  /// 20 ms.
  static let frameSamples = 480
  /// The microphone's bitrate.
  static let microphoneBitrate: Int32 = 24_000
  /// Most samples one packet can carry: 120 ms.
  static let maxPacketSamples = 2_880
  /// Most bytes one packet can take (libopus's recommended bound).
  static let maxPacketBytes = 1_500
}

/// A libopus error code with its description.
struct OpusError: Error, Equatable, CustomStringConvertible {
  let code: Int32

  var description: String { String(cString: opus_strerror(code)) }
}

/// Encodes the microphone: voice, 24 kHz mono, about 24 kbit/s, one packet per 20 ms frame. Not thread-safe; one
/// owner at a time.
final class OpusEncoder {
  private let encoder: OpaquePointer

  init() throws(OpusError) {
    var error: Int32 = OPUS_OK
    guard let encoder = opus_encoder_create(OpusFormat.sampleRate, 1, OPUS_APPLICATION_VOIP, &error), error == OPUS_OK
    else { throw OpusError(code: error) }
    self.encoder = encoder
    for (request, value) in [
      (OPUS_SET_BITRATE_REQUEST, OpusFormat.microphoneBitrate),
      (OPUS_SET_SIGNAL_REQUEST, OPUS_SIGNAL_VOICE),
    ] {
      let status = noberro_opus_encoder_set(encoder, request, value)
      guard status == OPUS_OK else { throw OpusError(code: status) }
    }
  }

  deinit {
    opus_encoder_destroy(encoder)
  }

  /// Encodes one 20 ms frame: 480 samples of little-endian PCM16.
  func encode(_ pcm: Data) throws(OpusError) -> Data {
    guard pcm.count == OpusFormat.frameSamples * 2 else { throw OpusError(code: OPUS_BAD_ARG) }
    let samples = Self.samples(pcm)
    var packet = Data(count: OpusFormat.maxPacketBytes)
    let length = packet.withUnsafeMutableBytes { output in
      samples.withUnsafeBufferPointer { input in
        guard let source = input.baseAddress, let target = output.bindMemory(to: UInt8.self).baseAddress else {
          return OPUS_BAD_ARG
        }
        return opus_encode(
          encoder, source, Int32(OpusFormat.frameSamples), target, Int32(OpusFormat.maxPacketBytes))
      }
    }
    guard length > 0 else { throw OpusError(code: length) }
    packet.count = Int(length)
    return packet
  }

  /// Little-endian PCM16 as native samples; every Apple platform is little-endian, so this is a copy.
  static func samples(_ pcm: Data) -> [Int16] {
    [Int16](unsafeUninitializedCapacity: pcm.count / 2) { buffer, count in
      count = pcm.copyBytes(to: buffer) / 2
    }
  }
}

/// Decodes the computer's voice to 24 kHz mono PCM16. Not thread-safe; one owner at a time.
final class OpusDecoder {
  private let decoder: OpaquePointer

  init() throws(OpusError) {
    var error: Int32 = OPUS_OK
    guard let decoder = opus_decoder_create(OpusFormat.sampleRate, 1, &error), error == OPUS_OK else {
      throw OpusError(code: error)
    }
    self.decoder = decoder
  }

  deinit {
    opus_decoder_destroy(decoder)
  }

  /// Decodes one packet to little-endian PCM16, normally 480 samples; nil when the packet does not decode.
  func decode(_ packet: Data) -> Data? {
    guard !packet.isEmpty else { return nil }
    var samples = [Int16](repeating: 0, count: OpusFormat.maxPacketSamples)
    let count = packet.withUnsafeBytes { input in
      samples.withUnsafeMutableBufferPointer { output in
        guard let source = input.bindMemory(to: UInt8.self).baseAddress, let target = output.baseAddress else {
          return OPUS_BAD_ARG
        }
        return opus_decode(decoder, source, Int32(packet.count), target, Int32(OpusFormat.maxPacketSamples), 0)
      }
    }
    guard count > 0 else { return nil }
    return samples.prefix(Int(count)).withUnsafeBytes { Data($0) }
  }
}
