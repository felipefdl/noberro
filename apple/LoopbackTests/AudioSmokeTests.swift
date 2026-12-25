import AVFAudio
import Foundation
import Testing

@testable import NoberroKit

@Suite(.serialized, .enabled(if: ProcessInfo.processInfo.environment["NOBERRO_AUDIO_SMOKE"] != nil))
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

  @Test func `system audio waits for activation and resumes the same stream after an interruption`() async throws {
    let session = AVAudioSession.sharedInstance()
    let audio = VoiceAudio(systemManaged: true)
    try #require(await audio.requestPermission())
    _ = try await audio.start()
    let packet = Data(count: 9_600)
    do {
      audio.enqueue(packet)
      try await Task.sleep(for: .milliseconds(250))
      #expect(audio.playedSamples == 0)
      try await session.activate(options: [])
      try audio.setCallAudioActive(true)
      try await Task.sleep(for: .seconds(1))
      #expect(audio.playedSamples == 4_800)
      try audio.setCallAudioActive(false)
      audio.enqueue(packet)
      try await Task.sleep(for: .milliseconds(250))
      #expect(audio.playedSamples == 4_800)
      try audio.setCallAudioActive(true)
      try await Task.sleep(for: .seconds(1))
      #expect(audio.playedSamples == 9_600)
    } catch {
      Issue.record(error)
    }
    await audio.stop()
    try await session.deactivate(options: [.notifyOthersOnDeactivation])
  }
}
