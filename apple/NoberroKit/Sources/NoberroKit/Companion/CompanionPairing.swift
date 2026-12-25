import Foundation
import Synchronization

/// Why companion pairing failed.
public enum CompanionPairingError: Error, Equatable, LocalizedError {
  /// The paired iPhone with the Noberro app cannot be reached.
  case phoneUnreachable
  /// The iPhone answered with an error not covered below.
  case phone(String)
  /// The iPhone app is not paired with a computer.
  case phoneNotPaired
  /// The iPhone could not reach its computer; the message says why.
  case computerUnreachable(String)
  /// The iPhone app is not allowed on the local network, so it cannot reach its computer.
  case phoneLocalNetworkDenied
  /// The iPhone's answer was not understood.
  case invalidReply

  public var errorDescription: String? {
    switch self {
    case .phoneUnreachable: "Open Noberro on your iPhone, keep it nearby, and try again."
    case .phone(let message): message
    case .phoneNotPaired: "Pair Noberro on your iPhone with your computer first."
    case .computerUnreachable(let message): "Your iPhone can't reach your computer: \(message)"
    case .phoneLocalNetworkDenied:
      "Noberro on your iPhone doesn't have local network access. Turn it on in the iPhone's Settings, Privacy & "
        + "Security, Local Network."
    case .invalidReply: "The iPhone answered in a way this app does not understand."
    }
  }
}

/// Bounded waits for WatchConnectivity's callbacks, which may come late or never.
enum CompanionWait {
  /// How long the session may take to activate.
  static let activation: Duration = .seconds(10)
  /// How long the iPhone may take to list its computers.
  static let computers: Duration = .seconds(10)
  /// How long the iPhone may take to get an offer: it may set up a relay first, then ask its computer.
  static let offer: Duration = .seconds(60)

  /// The first value `start`'s callback yields. Nil when the callback finishes without one, when `timeout` passes, or
  /// at once when the task is cancelled; a later callback is ignored. A task already cancelled never runs `start`.
  static func answer<Value: Sendable>(
    within timeout: Duration, clock: some Clock<Duration> = ContinuousClock(),
    start: @Sendable (AsyncStream<Value>.Continuation) -> Void
  ) async -> Value? {
    guard !Task.isCancelled else { return nil }
    let (answers, callback) = AsyncStream.makeStream(of: Value.self, bufferingPolicy: .bufferingOldest(1))
    defer { callback.finish() }
    start(callback)
    return await withTaskGroup(of: Value?.self) { group in
      defer { group.cancelAll() }
      group.addTask { await answers.first { _ in true } }
      group.addTask {
        try? await clock.sleep(for: timeout)
        return nil
      }
      return await group.next() ?? nil
    }
  }
}

/// The callers waiting for the session to activate, all answered by its one delegate callback.
final class CompanionActivation: Sendable {
  private let waiters = Mutex<[UUID: AsyncStream<Void>.Continuation]>([:])

  var hasWaiters: Bool { waiters.withLock { !$0.isEmpty } }

  /// Whether activation completed in time. The caller is already waiting when `start` runs, so a callback that comes
  /// at once is not missed.
  func wait(
    within timeout: Duration = CompanionWait.activation, clock: some Clock<Duration> = ContinuousClock(),
    start: @Sendable () -> Void
  ) async -> Bool {
    let id = UUID()
    defer { waiters.withLock { $0[id] = nil } }
    let completed: Void? = await CompanionWait.answer(within: timeout, clock: clock) { callback in
      waiters.withLock { $0[id] = callback }
      start()
    }
    return completed != nil
  }

  /// Answers everyone waiting now.
  func complete() {
    let waiting = waiters.withLock { waiters in
      defer { waiters = [:] }
      return waiters
    }
    for waiter in waiting.values { waiter.yield() }
  }
}

#if canImport(WatchConnectivity)
  import WatchConnectivity

  /// The app's WatchConnectivity session. It is the session's only delegate, so each app makes exactly one and
  /// activates it at launch.
  ///
  /// On iOS it answers the watch: which computers this iPhone is paired with, and a pairing offer from one of them.
  /// On watchOS it asks those questions.
  public final class CompanionLink: NSObject, WCSessionDelegate, Sendable {
    private let pairing: PairingService
    private let activation = CompanionActivation()

    public init(pairing: PairingService = PairingService()) {
      self.pairing = pairing
      super.init()
    }

    /// Activates the session. Call once at launch; does nothing where WatchConnectivity is unsupported.
    public func activate() {
      guard WCSession.isSupported() else { return }
      let session = WCSession.default
      session.delegate = self
      session.activate()
    }

    #if os(watchOS)
      /// Asks the iPhone which computers it is paired with, by name.
      public func requestComputers() async throws(CompanionPairingError) -> [CompanionComputer] {
        try CompanionMessage.parseComputers(try await send(.computers, within: CompanionWait.computers))
      }

      /// Asks the iPhone for a pairing offer's URI from one of its computers.
      public func requestOfferURI(for computer: PairedLink.ID) async throws(CompanionPairingError) -> String {
        try CompanionMessage.parseOffer(try await send(.offer(computer), within: CompanionWait.offer))
      }

      /// Throws `.phoneUnreachable` when the wait expires or the task is cancelled, too.
      private func send(
        _ request: CompanionMessage.Request, within timeout: Duration
      ) async throws(CompanionPairingError) -> Data {
        guard await activated(), WCSession.default.isReachable else { throw .phoneUnreachable }
        let message = CompanionMessage.encode(request)
        let reply: Data? = await CompanionWait.answer(within: timeout) { callback in
          WCSession.default.sendMessageData(
            message,
            replyHandler: { callback.yield($0) },
            errorHandler: { _ in callback.finish() })
        }
        guard let reply else { throw .phoneUnreachable }
        return reply
      }

      private func activated() async -> Bool {
        guard WCSession.isSupported() else { return false }
        if WCSession.default.activationState == .activated { return true }
        let completed = await activation.wait {
          // The launch activation may have completed just before this wait began, or failed, so ask again.
          if WCSession.default.activationState == .activated { activation.complete() } else { activate() }
        }
        return completed && WCSession.default.activationState == .activated
      }
    #endif

    // MARK: WCSessionDelegate

    public func session(
      _ session: WCSession, activationDidCompleteWith activationState: WCSessionActivationState, error: (any Error)?
    ) {
      activation.complete()
    }

    #if os(iOS)
      public func sessionDidBecomeInactive(_ session: WCSession) {}

      public func sessionDidDeactivate(_ session: WCSession) {
        // Another watch was selected; activate for it.
        session.activate()
      }

      public func session(
        _ session: WCSession, didReceiveMessageData messageData: Data,
        replyHandler: @escaping (Data) -> Void
      ) {
        let reply = ReplyHandler(replyHandler)
        let pairing = pairing
        Task {
          reply.send(await CompanionMessage.answer(messageData, with: pairing))
        }
      }
    #endif
  }

  /// WatchConnectivity's reply handler, called once from the task that made the reply.
  private struct ReplyHandler: @unchecked Sendable {
    let send: (Data) -> Void

    init(_ send: @escaping (Data) -> Void) {
      self.send = send
    }
  }
#endif
