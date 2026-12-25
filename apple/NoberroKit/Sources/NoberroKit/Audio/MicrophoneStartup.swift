import os

/// Starts the microphone and proves that it delivers audio: an engine can start without an error and never call its
/// tap. Silence counts, since only the arrival of a frame matters.
@MainActor
enum MicrophoneStartup {
  /// The engine started, but no frame arrived in time.
  struct NoFrames: Error {}

  /// How long each attempt waits for its first frame.
  static let frameDeadline = Duration.milliseconds(1_500)
  /// The pause before the last attempt, for the system to release the input.
  static let retryDelay = Duration.milliseconds(400)

  private static let log = Logger(subsystem: "git.felipefdl.noberro", category: "audio")

  private static let attempts: [(mode: AudioInputMode, delay: Duration)] = [
    (.voiceProcessing, .zero), (.plain, .zero), (.plain, retryDelay),
  ]

  /// The mode whose engine delivered a frame. That engine is left running.
  ///
  /// `begin` builds and starts a new engine and returns a stream that yields on its first frame. `tearDown` runs after
  /// every failed attempt, the last included, before the next one or the throw of the last failure.
  ///
  /// Cancelling throws `CancellationError` without calling `tearDown`: whoever cancels owns the engine from then on, so
  /// this never stops one that a later start built. Cancel on the main actor.
  static func start(
    clock: some Clock<Duration> = ContinuousClock(),
    begin: (AudioInputMode) throws -> AsyncStream<Void>,
    tearDown: () -> Void
  ) async throws -> AudioInputMode {
    var failure: any Error = NoFrames()
    for (mode, delay) in attempts {
      if delay > .zero { try await clock.sleep(for: delay) }
      try Task.checkCancellation()
      do {
        let firstFrame = try begin(mode)
        let started = await yields(firstFrame, within: frameDeadline, clock: clock)
        try Task.checkCancellation()
        if started { return mode }
        failure = NoFrames()
      } catch {
        try Task.checkCancellation()
        failure = error
      }
      tearDown()
      log.notice("microphone input \(mode.rawValue) failed: \(String(describing: failure))")
    }
    throw failure
  }

  /// Whether the stream yields before the deadline. False at once when it finishes empty or the task is cancelled.
  private nonisolated static func yields(
    _ stream: AsyncStream<Void>, within deadline: Duration, clock: some Clock<Duration>
  ) async -> Bool {
    await withTaskGroup(of: Bool.self) { group in
      defer { group.cancelAll() }
      group.addTask { await stream.first { _ in true } != nil }
      group.addTask {
        try? await clock.sleep(for: deadline)
        return false
      }
      return await group.next() ?? false
    }
  }
}
