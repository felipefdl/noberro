import NoberroKit
import Testing

@testable import Noberro

struct MeterTests {
  private func display(
    _ state: ConversationState, muted: Bool = false, input: Float = 0, output: Float = 0, time: Double = 0,
    reduceMotion: Bool = false
  ) -> Meter.Display {
    Meter.display(
      state: state, isMuted: muted, levels: AudioLevels(input: input, output: output), time: time,
      reduceMotion: reduceMotion)
  }

  @Test func `the bars follow the microphone while listening and the speaker while speaking`() {
    #expect(display(.active(.listening), input: 1).heights == .resting)
    #expect(
      display(.active(.listening), input: 0.2).heights.middle < display(.active(.listening), input: 0.8).heights.middle)
    #expect(display(.active(.speaking), input: 1, output: 0).heights.middle < 0.5)
  }

  @Test func `muted bars lie flat`() {
    #expect(display(.active(.listening), muted: true, input: 1).heights == .flat)
  }

  @Test func `reduce motion keeps the bars still and shows the level as opacity`() {
    let quiet = display(.active(.listening), input: 0, reduceMotion: true)
    let loud = display(.active(.listening), input: 1, reduceMotion: true)
    #expect(quiet.heights == loud.heights)
    #expect(quiet.opacity < loud.opacity)
    #expect(
      display(.active(.thinking), time: 0, reduceMotion: true)
        == display(.active(.thinking), time: 1, reduceMotion: true))
  }

  @Test func `thinking waves over time unless motion is reduced`() {
    #expect(display(.active(.thinking), time: 0) != display(.active(.thinking), time: 0.4))
    #expect(Meter.isWaving(.active(.thinking)))
    #expect(!Meter.isWaving(.active(.listening)))
  }
}
