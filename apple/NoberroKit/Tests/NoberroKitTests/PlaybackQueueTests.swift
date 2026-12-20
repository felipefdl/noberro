import Foundation
import Testing

@testable import NoberroKit

struct PlaybackQueueTests {
  static func pcm(_ samples: [Int16]) -> Data {
    samples.reduce(into: Data()) { data, sample in
      withUnsafeBytes(of: sample.littleEndian) { data.append(contentsOf: $0) }
    }
  }

  static func pcm(count: Int, value: Int16 = 16_384) -> Data { pcm(Array(repeating: value, count: count)) }

  /// Renders `frames` samples and returns them.
  static func render(_ queue: inout PlaybackQueue, frames: Int) -> [Float] {
    var output = [Float](repeating: .nan, count: frames)
    output.withUnsafeMutableBufferPointer { _ = queue.render(into: $0) }
    return output
  }

  static let fade = PlaybackQueue.fadeSamples

  @Test func `waits for the cushion before playing`() {
    var queue = PlaybackQueue(cushion: 100)
    queue.enqueue(Self.pcm(count: 60))
    #expect(Self.render(&queue, frames: 10) == Array(repeating: 0, count: 10))
    #expect(queue.position == 0)
    queue.enqueue(Self.pcm(count: 140))
    let played = Self.render(&queue, frames: 100)
    #expect(played.dropFirst(Self.fade) == Array(repeating: 0.5, count: 100 - Self.fade)[...])
    #expect(queue.position == 100)
  }

  @Test func `fades in where playback starts`() {
    var queue = PlaybackQueue(cushion: 0)
    queue.enqueue(Self.pcm(count: 200))
    let played = Self.render(&queue, frames: 100)
    #expect(played[0] == 0)
    #expect(zip(played.prefix(Self.fade), played.dropFirst().prefix(Self.fade)).allSatisfy { $0 < $1 })
    #expect(played[Self.fade] == 0.5)
  }

  @Test func `does not fade between renders of continuous audio`() {
    var queue = PlaybackQueue(cushion: 0)
    queue.enqueue(Self.pcm(count: 1_000))
    _ = Self.render(&queue, frames: 100)
    #expect(Self.render(&queue, frames: 100) == Array(repeating: 0.5, count: 100))
  }

  @Test func `fades out where the queue runs dry`() {
    var queue = PlaybackQueue(cushion: 0)
    queue.enqueue(Self.pcm(count: 300))
    _ = Self.render(&queue, frames: 200)
    let tail = Self.render(&queue, frames: 200)
    #expect(tail[100 - 1] == 0)
    #expect(tail[100 - Self.fade - 1] == 0.5)
    #expect(zip(tail[(100 - Self.fade)..<100], tail[(100 - Self.fade + 1)..<100]).allSatisfy { $0 > $1 })
    #expect(tail[100...].allSatisfy { $0 == 0 })
    #expect(queue.position == 300)
  }

  @Test func `plays a short tail once it waited as long as the cushion`() {
    var queue = PlaybackQueue(cushion: 100)
    queue.enqueue(Self.pcm(count: 30))
    for _ in 0..<2 { #expect(Self.render(&queue, frames: 50).allSatisfy { $0 == 0 }) }
    let tail = Self.render(&queue, frames: 50)
    #expect(tail.prefix(30).contains { $0 > 0 })
    #expect(tail.suffix(20).allSatisfy { $0 == 0 })
    #expect(queue.position == 30)
    #expect(queue.isDrained)
  }

  @Test func `keeps playing through the queue once started, then cushions again`() {
    var queue = PlaybackQueue(cushion: 100)
    queue.enqueue(Self.pcm(count: 150))
    _ = Self.render(&queue, frames: 100)
    queue.enqueue(Self.pcm(count: 10))
    _ = Self.render(&queue, frames: 100)
    #expect(queue.position == 160)
    queue.enqueue(Self.pcm(count: 10))
    #expect(Self.render(&queue, frames: 10).allSatisfy { $0 == 0 })
    #expect(queue.position == 160)
  }

  @Test func `trickling packets play without drift`() {
    // Packets of 480 arrive one per 20 ms render; after the first cushion, every sample plays exactly once.
    var queue = PlaybackQueue(cushion: 1_440)
    var silentRenders = 0
    var started = false
    for _ in 0..<200 {
      queue.enqueue(Self.pcm(count: 480))
      let output = Self.render(&queue, frames: 480)
      if output.allSatisfy({ $0 == 0 }) {
        if started { silentRenders += 1 }
      } else {
        started = true
      }
    }
    #expect(silentRenders == 0)
    #expect(queue.position == 200 * 480 - UInt64(queue.queued))
    #expect(queue.queued == 1_440 - 480)
  }

  @Test func `plays samples in order with exact values`() {
    var queue = PlaybackQueue(cushion: 0)
    queue.enqueue(Self.pcm(count: Self.fade, value: 0) + Self.pcm([-32_768, 0, 16_384]) + Self.pcm(count: 10))
    let output = Self.render(&queue, frames: Self.fade + 3)
    #expect(Array(output.suffix(3)) == [-1, 0, 0.5])
  }

  @Test func `a skipped packet counts when playback reaches it`() {
    var queue = PlaybackQueue(cushion: 0)
    queue.enqueue(Self.pcm(count: 480))
    queue.skip(480)
    queue.enqueue(Self.pcm(count: 480))
    _ = Self.render(&queue, frames: 400)
    #expect(queue.position == 400)
    _ = Self.render(&queue, frames: 100)
    #expect(queue.position == 500 + 480)
    _ = Self.render(&queue, frames: 1_000)
    #expect(queue.position == 3 * 480)
  }

  @Test func `a skip with nothing queued counts at once`() {
    var queue = PlaybackQueue(cushion: 0)
    queue.skip(480)
    #expect(queue.position == 480)
    #expect(queue.isDrained)
  }

  @Test func `a flush drops the queue and pending skips, counting them as played`() {
    var queue = PlaybackQueue(cushion: 0)
    queue.enqueue(Self.pcm(count: 1_000))
    queue.skip(480)
    _ = Self.render(&queue, frames: 200)
    queue.flush()
    #expect(queue.position == 1_480)
    #expect(queue.isDrained)
    #expect(Self.render(&queue, frames: 10).allSatisfy { $0 == 0 })
    queue.enqueue(Self.pcm(count: 100))
    _ = Self.render(&queue, frames: 100)
    #expect(queue.position == 1_580)
  }

  @Test func `a reset starts a new stream at zero`() {
    var queue = PlaybackQueue(cushion: 0)
    queue.enqueue(Self.pcm(count: 500))
    queue.skip(480)
    _ = Self.render(&queue, frames: 200)
    queue.reset()
    #expect(queue.position == 0)
    #expect(queue.isDrained)
    queue.enqueue(Self.pcm(count: 100))
    _ = Self.render(&queue, frames: 100)
    #expect(queue.position == 100)
  }

  @Test func `accounting stays exact across compaction`() {
    var queue = PlaybackQueue(cushion: 0)
    var expected: UInt64 = 0
    for round in 0..<50 {
      queue.enqueue(Self.pcm(count: 480, value: Int16(round)))
      let frames = 333
      _ = Self.render(&queue, frames: frames)
      expected = min(expected + UInt64(frames), UInt64((round + 1) * 480))
      #expect(queue.position == expected)
    }
  }

  @Test func `the level follows the rendered audio`() {
    var queue = PlaybackQueue(cushion: 0)
    queue.enqueue(Self.pcm(count: 2_000, value: 32_767))
    _ = Self.render(&queue, frames: 100)
    _ = Self.render(&queue, frames: 100)
    #expect(queue.level > 0.99)
    queue.flush()
    _ = Self.render(&queue, frames: 100)
    #expect(queue.level == 0)
  }

  @Test func `levels map -60 to 0 dBFS onto 0 to 1`() {
    #expect(AudioLevels.normalized(rms: 0) == 0)
    #expect(AudioLevels.normalized(rms: 0.001) == 0)
    #expect(abs(AudioLevels.normalized(rms: 0.031_622_8) - 0.5) < 0.001)
    #expect(AudioLevels.normalized(rms: 1) == 1)
  }
}
