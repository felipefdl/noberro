import Testing

@testable import NoberroKit

@MainActor
struct MicrophoneStartupTests {
  private let clock = ManualClock()
  private let microphone = FakeMicrophone()

  private func start() -> Task<AudioInputMode, any Error> {
    Task { [clock, microphone] in
      try await MicrophoneStartup.start(
        clock: clock, begin: { try microphone.begin($0) }, tearDown: { microphone.tearDown() })
    }
  }

  @Test func `a first frame keeps the first engine without waiting`() async throws {
    microphone.onBegin = { _, frames in frames.yield() }
    #expect(try await start().value == .voiceProcessing)
    #expect(microphone.events == [.began(.voiceProcessing)])
  }

  @Test func `a silent engine is replaced by plain input at its deadline`() async throws {
    let starting = start()
    await settle()
    clock.advance(by: MicrophoneStartup.frameDeadline - .milliseconds(1))
    await settle()
    #expect(microphone.events == [.began(.voiceProcessing)])
    clock.advance(by: .milliseconds(1))
    await settle()
    #expect(microphone.events == [.began(.voiceProcessing), .tornDown, .began(.plain)])
    microphone.frames[1].yield()
    #expect(try await starting.value == .plain)
    #expect(microphone.events.last == .began(.plain))
  }

  @Test func `engines that cannot start get one delayed plain retry`() async throws {
    microphone.onBegin = { attempt, frames in
      if attempt < 2 { throw EngineFailure(attempt: attempt) }
      frames.yield()
    }
    let failed: [FakeMicrophone.Event] = [.began(.voiceProcessing), .tornDown, .began(.plain), .tornDown]
    let starting = start()
    await settle()
    clock.advance(by: MicrophoneStartup.retryDelay - .milliseconds(1))
    await settle()
    #expect(microphone.events == failed)
    clock.advance(by: .milliseconds(1))
    #expect(try await starting.value == .plain)
    #expect(microphone.events == failed + [.began(.plain)])
  }

  @Test func `the last engine error is thrown after every engine is torn down`() async {
    microphone.onBegin = { attempt, _ in throw EngineFailure(attempt: attempt) }
    let starting = start()
    await settle()
    clock.advance(by: MicrophoneStartup.retryDelay)
    await #expect(throws: EngineFailure(attempt: 2)) { try await starting.value }
    #expect(microphone.events == FakeMicrophone.exhausted)
  }

  @Test func `streams that close empty fail without waiting for the deadline`() async {
    microphone.onBegin = { _, frames in frames.finish() }
    let starting = start()
    await settle()
    clock.advance(by: MicrophoneStartup.retryDelay)
    await #expect(throws: MicrophoneStartup.NoFrames.self) { try await starting.value }
    #expect(microphone.events == FakeMicrophone.exhausted)
  }

  @Test func `a late frame does not count for the next attempt, and stalls end in a failure`() async {
    let starting = start()
    await settle()
    clock.advance(by: MicrophoneStartup.frameDeadline)
    await settle()
    microphone.frames[0].yield()
    await settle()
    clock.advance(by: MicrophoneStartup.frameDeadline)
    await settle()
    microphone.frames[1].yield()
    clock.advance(by: MicrophoneStartup.retryDelay)
    await settle()
    #expect(microphone.events == Array(FakeMicrophone.exhausted.dropLast()))
    clock.advance(by: MicrophoneStartup.frameDeadline)
    await #expect(throws: MicrophoneStartup.NoFrames.self) { try await starting.value }
    #expect(microphone.events == FakeMicrophone.exhausted)
  }

  @Test func `a start cancelled before it runs builds nothing`() async {
    let starting = start()
    starting.cancel()
    await #expect(throws: CancellationError.self) { try await starting.value }
    #expect(microphone.events.isEmpty)
  }

  @Test(arguments: [false, true])
  func `cancelling an attempt leaves its engine to the caller`(afterFrame: Bool) async {
    let starting = start()
    await settle()
    if afterFrame { microphone.frames[0].yield() }
    starting.cancel()
    await #expect(throws: CancellationError.self) { try await starting.value }
    #expect(microphone.events == [.began(.voiceProcessing)])
  }

  @Test func `cancelling the pause before the retry ends it without the clock`() async {
    microphone.onBegin = { attempt, _ in throw EngineFailure(attempt: attempt) }
    let starting = start()
    await settle()
    starting.cancel()
    await #expect(throws: CancellationError.self) { try await starting.value }
    #expect(microphone.events == [.began(.voiceProcessing), .tornDown, .began(.plain), .tornDown])
  }
}

private struct EngineFailure: Error, Equatable {
  let attempt: Int
}

/// Records the engines built and torn down, and hands each attempt its own stream.
@MainActor
private final class FakeMicrophone {
  enum Event: Equatable {
    case began(AudioInputMode)
    case tornDown
  }

  static let exhausted: [Event] = [
    .began(.voiceProcessing), .tornDown, .began(.plain), .tornDown, .began(.plain), .tornDown,
  ]

  private(set) var events: [Event] = []
  private(set) var frames: [AsyncStream<Void>.Continuation] = []
  var onBegin: (_ attempt: Int, _ frames: AsyncStream<Void>.Continuation) throws -> Void = { _, _ in }

  func begin(_ mode: AudioInputMode) throws -> AsyncStream<Void> {
    let (stream, continuation) = AsyncStream.makeStream(of: Void.self)
    events.append(.began(mode))
    frames.append(continuation)
    try onBegin(frames.count - 1, continuation)
    return stream
  }

  func tearDown() { events.append(.tornDown) }
}
