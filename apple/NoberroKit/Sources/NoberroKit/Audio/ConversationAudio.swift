import Foundation
import Synchronization

/// The audio side of a conversation: the microphone in, the assistant's voice out.
@MainActor
public protocol ConversationAudio: AnyObject {
  /// Asks for the microphone when the person has not decided yet. False when it is not allowed.
  func requestPermission() async -> Bool
  /// Starts capture and playback. The stream yields 20 ms microphone frames (480 samples of little-endian PCM16
  /// at 24 kHz) until `stop()`.
  func start() async throws -> AsyncStream<Data>
  /// Stops capture and playback and releases the audio session.
  func stop() async
  /// Queues the assistant's voice: little-endian PCM16 at 24 kHz, played in order.
  func enqueue(_ pcm: Data)
  /// Accounts for samples that could not be decoded: they count as played when playback reaches them.
  func skip(_ samples: Int)
  /// Drops everything queued; it counts as played.
  func flush()
  /// Starts a new stream's accounting: drops everything queued without counting it, and `playedSamples` is zero.
  func resetPlayback()
  /// Samples of this stream's audio played or flushed so far.
  var playedSamples: UInt64 { get }
  /// Everything received has played.
  var isPlaybackDrained: Bool { get }
  /// Current microphone and speaker levels.
  var levels: AudioLevels { get }
  /// How the device plays and records now, once audio has started; it changes with the route.
  var setup: AudioSetup? { get }
  /// The outputs the voice can play on now, once audio has started; it changes with the devices around. Empty where
  /// there is nothing to choose, as on a watch.
  var outputs: [AudioOutput] { get }
  /// The output the voice plays on now, once audio has started.
  var currentOutput: AudioOutput? { get }
  /// Moves the voice to one of `outputs`.
  func select(_ output: AudioOutput)
}

extension ConversationAudio {
  public var setup: AudioSetup? { nil }
  public var outputs: [AudioOutput] { [] }
  public var currentOutput: AudioOutput? { nil }
  public func select(_ output: AudioOutput) {}
}

/// A `PlaybackQueue` and the boost after it, shared between the main actor and the render thread.
final class PlaybackBuffer: Sendable {
  private let state: Mutex<State>

  private struct State {
    var queue: PlaybackQueue
    var boost = BoostLimiter()
  }

  init(cushion: Int = PlaybackQueue.defaultCushion) {
    state = Mutex(State(queue: PlaybackQueue(cushion: cushion)))
  }

  func enqueue(_ pcm: Data) { state.withLock { $0.queue.enqueue(pcm) } }
  func skip(_ samples: Int) { state.withLock { $0.queue.skip(samples) } }
  func flush() { state.withLock { $0.queue.flush() } }
  func reset() { state.withLock { $0.queue.reset() } }
  var position: UInt64 { state.withLock { $0.queue.position } }
  var isDrained: Bool { state.withLock { $0.queue.isDrained } }
  /// The level before the boost.
  var level: Float { state.withLock { $0.queue.level } }

  /// The boost on what plays from now on; it eases to the new level.
  func setBoost(_ boost: VoiceBoost) { state.withLock { $0.boost.target = boost.gain } }

  func render(into output: UnsafeMutableBufferPointer<Float>) {
    state.withLock { state in
      _ = state.queue.render(into: output)
      state.boost.process(output)
    }
  }
}
