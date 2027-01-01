import Foundation
import Testing

@testable import NoberroKit

struct OpusTests {
  /// 20 ms frames of a 440 Hz tone at about -12 dBFS.
  static func tone(frames: Int) -> [Data] {
    (0..<frames).map { frame in
      PlaybackQueueTests.pcm(
        (0..<OpusFormat.frameSamples).map { index in
          Int16(sin(Double(frame * OpusFormat.frameSamples + index) * 2 * .pi * 440 / 24_000) * 8_000)
        })
    }
  }

  @Test func `round trips a tone at about 24 kbit/s`() throws {
    let encoder = try OpusEncoder()
    let decoder = try OpusDecoder()
    let input = Self.tone(frames: 100)
    let packets = try input.map { try encoder.encode($0) }
    let output = try packets.map { try #require(decoder.decode($0)) }
    #expect(output.allSatisfy { $0.count == OpusFormat.frameSamples * 2 })

    let bitsPerSecond = packets.reduce(0) { $0 + $1.count } * 8 / 2
    #expect((16_000...32_000).contains(bitsPerSecond), "\(bitsPerSecond) bit/s")

    // Past the codec's start-up, the decoded tone matches the input closely (a few samples of codec delay aside).
    let sent = OpusEncoder.samples(input[50...].reduce(Data(), +))
    let received = OpusEncoder.samples(output[50...].reduce(Data(), +))
    let best = (0..<480).map { lag in Self.correlation(sent, Array(received.dropFirst(lag))) }.max() ?? 0
    #expect(best > 0.95, "correlation \(best)")
  }

  @Test func `a packet that does not decode is nil`() throws {
    let decoder = try OpusDecoder()
    #expect(decoder.decode(Data()) == nil)
    #expect(decoder.decode(Data([0xFF, 0xFF, 0xFF, 0xFF, 0xFF])) == nil)
  }

  @Test func `refuses a frame that is not 20 ms`() throws {
    #expect(throws: OpusError.self) { try OpusEncoder().encode(Data(count: 100)) }
  }

  @Test func `an undecodable audio frame is skipped and counted as one packet`() throws {
    let decoder = try OpusDecoder()
    #expect(TalkStream.event(for: .audio(Data([0xFF, 0xFF, 0xFF])), decoder: decoder) == .skippedAudio(samples: 480))
    let packet = try OpusEncoder().encode(Self.tone(frames: 1)[0])
    guard case .audio(let pcm) = TalkStream.event(for: .audio(packet), decoder: decoder) else {
      Issue.record("expected decoded audio")
      return
    }
    #expect(pcm.count == 960)
  }

  static func correlation(_ first: [Int16], _ second: [Int16]) -> Double {
    let count = min(first.count, second.count)
    var dot = 0.0
    var firstEnergy = 0.0
    var secondEnergy = 0.0
    for index in 0..<count {
      let left = Double(first[index])
      let right = Double(second[index])
      dot += left * right
      firstEnergy += left * left
      secondEnergy += right * right
    }
    return firstEnergy > 0 && secondEnergy > 0 ? dot / (firstEnergy * secondEnergy).squareRoot() : 0
  }
}

struct BodyWriterTests {
  /// A body whose reader stalls: what the writer has not handed to the stream stays bounded, the oldest audio goes
  /// first, and messages all arrive in order once the reader catches up.
  @Test func `bounds waiting microphone audio under a blocked reader`() async throws {
    var input: InputStream?
    var output: OutputStream?
    Stream.getBoundStreams(withBufferSize: BodyWriter.bufferSize, inputStream: &input, outputStream: &output)
    let reader = try #require(input)
    let writer = BodyWriter(output: try #require(output), encoder: try OpusEncoder())
    defer { writer.finish() }

    writer.write(Frame.message(DeviceMessage.hello(.talk, surface: .watch).payload).encoded)
    for frame in OpusTests.tone(frames: 200) { writer.writeAudio(frame) }
    writer.write(Frame.message(DeviceMessage.end.payload).encoded)
    try await Task.sleep(for: .milliseconds(200))

    let stalled = writer.statistics
    #expect(stalled.queued == 200)
    #expect(stalled.mostWaiting == BodyWriter.audioLimit)
    // What fits the 512-byte stream buffer went out before the reader stalled; everything past the limit dropped.
    #expect(stalled.sent < 12)
    #expect(stalled.sent + stalled.dropped + BodyWriter.audioLimit >= 199)

    let frames = try await Self.read(reader) { frames in frames.last == .message(DeviceMessage.end.payload) }
    let messages = frames.compactMap { if case .message(let payload) = $0 { payload } else { nil } }
    #expect(messages == [DeviceMessage.hello(.talk, surface: .watch).payload, DeviceMessage.end.payload])
    let audio = frames.filter { if case .audio = $0 { true } else { false } }
    let drained = writer.statistics
    #expect(audio.count == drained.sent)
    #expect(drained.sent + drained.dropped == 200)

    // The audio that went out decodes as one stream.
    let decoder = try OpusDecoder()
    for case .audio(let packet) in audio { #expect(decoder.decode(packet)?.count == 960) }
  }

  /// Reads frames on a thread of its own (the reads block) until `done` says so.
  static func read(_ stream: InputStream, until done: @escaping @Sendable ([Frame]) -> Bool) async throws -> [Frame] {
    let box = StreamBox(stream)
    return try await withCheckedThrowingContinuation { continuation in
      let thread = Thread {
        let stream = box.stream
        stream.open()
        defer { stream.close() }
        var decoder = FrameDecoder()
        var frames: [Frame] = []
        var buffer = [UInt8](repeating: 0, count: 4_096)
        while !done(frames) {
          let count = stream.read(&buffer, maxLength: buffer.count)
          guard count > 0 else {
            continuation.resume(throwing: TalkError.unreachable("the body ended"))
            return
          }
          do {
            frames += try decoder.push(Data(buffer[0..<count]))
          } catch {
            continuation.resume(throwing: error)
            return
          }
        }
        continuation.resume(returning: frames)
      }
      thread.start()
    }
  }
}

/// Hands a stream to the one thread that reads it.
private final class StreamBox: @unchecked Sendable {
  let stream: InputStream
  init(_ stream: InputStream) { self.stream = stream }
}
