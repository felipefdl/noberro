import AVFAudio
import Foundation
import Testing

@testable import NoberroKit

@MainActor
struct MicrophoneCaptureTests {
  @Test func `a silent first frame opens the microphone and speech then moves the meter`() async throws {
    let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1))
    let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 2_048))
    buffer.frameLength = buffer.frameCapacity
    let samples = try #require(buffer.floatChannelData?[0])
    let (frames, output) = AsyncStream.makeStream(of: Data.self)
    let capture = try MicrophoneCapture(inputFormat: format, output: output)

    samples.update(repeating: 0, count: Int(buffer.frameLength))
    capture.process(AVReadOnlyAudioPCMBuffer(copying: buffer))
    let mode = try await MicrophoneStartup.start(begin: { _ in capture.firstFrame }) {
      Issue.record("A quiet room shouldn't trigger a microphone retry.")
    }
    #expect(mode == .voiceProcessing)
    #expect(capture.level == 0)

    for index in 0..<Int(buffer.frameLength) {
      samples[index] = 0.5 * sin(Float(index) * .pi / 24)
    }
    capture.process(AVReadOnlyAudioPCMBuffer(copying: buffer))
    output.finish()
    #expect(capture.level > 0)
    var iterator = frames.makeAsyncIterator()
    let first = await iterator.next()
    #expect(first == Data(count: MicrophoneCapture.frameSamples * 2))
    var heardSignal = false
    while let frame = await iterator.next() {
      if frame.contains(where: { $0 != 0 }) { heardSignal = true }
    }
    #expect(heardSignal)
  }
}
