import Foundation
import Testing

@testable import NoberroKit

@Suite(.enabled(if: ProcessInfo.processInfo.environment["NOBERRO_AUDIO_SMOKE"] != nil))
struct AudioSmokeTests {
  @Test func `captures and plays`() async throws {
    let audio = VoiceAudio()
    #expect(await audio.requestPermission())
    let frames = try await audio.start()
    var tone = Data()
    for index in 0..<24_000 {
      let sample = Int16(sin(Double(index) * 2 * .pi * 440 / 24_000) * 8_000)
      withUnsafeBytes(of: sample.littleEndian) { tone.append(contentsOf: $0) }
    }
    audio.enqueue(tone)
    let capturing = Task {
      var count = 0
      for await frame in frames where frame.count == 960 { count += 1 }
      return count
    }
    try await Task.sleep(for: .seconds(2))
    print("played", audio.playedSamples, "levels", audio.levels)
    #expect(audio.playedSamples == 24_000)
    await audio.stop()
    print("captured frames", await capturing.value)
  }
}
