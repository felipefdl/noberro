import Foundation
import NoberroKit
import Testing

@testable import Noberro

struct WaveTests {
  private static let moods: [Wave.Mood] = [.resting, .connecting, .listening, .thinking, .speaking, .muted]

  private func frame(
    _ mood: Wave.Mood, from previous: Wave.Mood? = nil, changedAt start: TimeInterval = -100,
    levels: AudioLevels = .silent, time: TimeInterval = 0, isDark: Bool = false, increaseContrast: Bool = false,
    reduceMotion: Bool = false
  ) -> Wave.Frame {
    Wave.frame(
      mood: mood, change: Wave.Change(from: previous ?? mood, to: mood, start: start), levels: levels, time: time,
      isDark: isDark, increaseContrast: increaseContrast, reduceMotion: reduceMotion)
  }

  @Test func `each phase has its own mood, and muted listening its own`() {
    #expect(Wave.mood(.idle, isMuted: false) == .resting)
    #expect(Wave.mood(.connecting, isMuted: false) == .connecting)
    #expect(Wave.mood(.active(.listening), isMuted: false) == .listening)
    #expect(Wave.mood(.active(.listening), isMuted: true) == .muted)
    #expect(Wave.mood(.active(.thinking), isMuted: false) == .thinking)
    #expect(Wave.mood(.active(.speaking), isMuted: false) == .speaking)
    let colors = Self.moods.map { frame($0).colors }
    #expect(Set(colors.map { "\($0)" }).count == Self.moods.count)
  }

  @Test func `it moves only while a conversation is open and motion is not reduced`() {
    #expect(!Wave.isMoving(.resting, reduceMotion: false))
    #expect(Wave.isMoving(.listening, reduceMotion: false))
    #expect(!Wave.isMoving(.listening, reduceMotion: true))
    #expect(frame(.resting, time: 0) == frame(.resting, time: 5))
    #expect(frame(.listening, time: 0) != frame(.listening, time: 5))
    #expect(frame(.listening, time: 0, reduceMotion: true) == frame(.listening, time: 5, reduceMotion: true))
  }

  @Test func `the corners stay put and every point stays on the screen`() {
    for time in stride(from: 0.0, to: 60, by: 0.7) {
      let points = frame(.speaking, levels: AudioLevels(input: 1, output: 1), time: time).points
      #expect(points[0] == SIMD2(0, 0) && points[2] == SIMD2(1, 0))
      #expect(points[6] == SIMD2(0, 1) && points[8] == SIMD2(1, 1))
      #expect(points.allSatisfy { $0.x >= 0 && $0.x <= 1 && $0.y >= 0 && $0.y <= 1 })
    }
  }

  @Test func `the voice moves the middle a little more: the microphone while listening, the speaker while speaking`() {
    let time = 0.5
    let quiet = frame(.speaking, time: time).points[4]
    let loud = frame(.speaking, levels: AudioLevels(input: 0, output: 1), time: time).points[4]
    #expect(quiet != loud)
    #expect(abs(quiet.x - loud.x) < 0.02)
    #expect(frame(.speaking, levels: AudioLevels(input: 1, output: 0), time: time).points[4] == quiet)
    #expect(frame(.listening, levels: AudioLevels(input: 1, output: 0), time: time) != frame(.listening, time: time))
  }

  @Test func `a new phase fades in over the fade time`() {
    let start = frame(.speaking, from: .listening, changedAt: 10, time: 10).colors
    let middle = frame(.speaking, from: .listening, changedAt: 10, time: 10 + Wave.fade / 2).colors
    let end = frame(.speaking, from: .listening, changedAt: 10, time: 10 + Wave.fade).colors
    #expect(start == frame(.listening, time: 10).colors)
    #expect(middle != start && middle != end)
    #expect(end == frame(.speaking, time: 10).colors)
  }

  @Test func `a change the view has not seen yet starts fading now`() {
    let unseen = Wave.frame(
      mood: .speaking, change: Wave.Change(from: .connecting, to: .listening, start: 0), levels: .silent, time: 10,
      isDark: false, increaseContrast: false, reduceMotion: false)
    #expect(unseen.colors == frame(.listening, time: 10).colors)
  }

  @Test func `reduce motion and a return to rest show the new colors at once`() {
    #expect(
      frame(.speaking, from: .listening, changedAt: 10, time: 10, reduceMotion: true).colors
        == frame(.speaking, time: 10).colors)
    #expect(frame(.resting, from: .speaking, changedAt: 10, time: 10) == frame(.resting, time: 10))
  }

  @Test func `increased contrast halves the tints`() {
    let normal = frame(.listening).colors.map(\.opacity)
    let increased = frame(.listening, increaseContrast: true).colors.map(\.opacity)
    #expect(zip(normal, increased).allSatisfy { abs($0 / 2 - $1) < 1e-9 })
  }

  /// The system's secondary label keeps 90% or more of its contrast on every tint, in light and dark mode.
  @Test func `secondary text keeps its contrast in light and dark mode`() {
    for isDark in [false, true] {
      let background = isDark ? RGB(0, 0, 0) : RGB(1, 1, 1)
      let label = isDark ? RGB(235 / 255, 235 / 255, 245 / 255) : RGB(60 / 255, 60 / 255, 67 / 255)
      let plain = contrast(label.over(background, 0.6), background)
      for mood in Self.moods {
        for tint in frame(mood, isDark: isDark).colors {
          let tinted = RGB(tint.red, tint.green, tint.blue).over(background, tint.opacity)
          #expect(contrast(label.over(tinted, 0.6), tinted) >= plain * 0.9, "\(mood), dark \(isDark)")
        }
      }
    }
  }

  private struct RGB {
    var red, green, blue: Double
    init(_ red: Double, _ green: Double, _ blue: Double) { (self.red, self.green, self.blue) = (red, green, blue) }

    func over(_ background: RGB, _ opacity: Double) -> RGB {
      func mix(_ top: Double, _ bottom: Double) -> Double { top * opacity + bottom * (1 - opacity) }
      return RGB(mix(red, background.red), mix(green, background.green), mix(blue, background.blue))
    }

    var luminance: Double {
      func linear(_ value: Double) -> Double {
        value <= 0.040_45 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
      }
      return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    }
  }

  private func contrast(_ first: RGB, _ second: RGB) -> Double {
    let (light, dark) = (max(first.luminance, second.luminance), min(first.luminance, second.luminance))
    return (light + 0.05) / (dark + 0.05)
  }
}
