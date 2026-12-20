import Foundation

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

#if canImport(WatchConnectivity)
  import Synchronization
  import WatchConnectivity

  /// The app's WatchConnectivity session. It is the session's only delegate, so each app makes exactly one and
  /// activates it at launch.
  ///
  /// On iOS it answers the watch: which computers this iPhone is paired with, and a pairing offer from one of them.
  /// On watchOS it asks those questions.
  public final class CompanionLink: NSObject, WCSessionDelegate, Sendable {
    private let pairing: PairingService
    private let activation = Mutex<[CheckedContinuation<Void, Never>]?>([])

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
        try CompanionMessage.parseComputers(try await send(.computers))
      }

      /// Asks the iPhone for a pairing offer's URI from one of its computers.
      public func requestOfferURI(for computer: PairedLink.ID) async throws(CompanionPairingError) -> String {
        try CompanionMessage.parseOffer(try await send(.offer(computer)))
      }

      private func send(_ request: CompanionMessage.Request) async throws(CompanionPairingError) -> Data {
        await activated()
        let session = WCSession.default
        guard session.activationState == .activated, session.isReachable else { throw .phoneUnreachable }
        do {
          return try await withCheckedThrowingContinuation { continuation in
            session.sendMessageData(
              CompanionMessage.encode(request),
              replyHandler: { continuation.resume(returning: $0) },
              errorHandler: { continuation.resume(throwing: $0) })
          }
        } catch {
          throw .phoneUnreachable
        }
      }

      private func activated() async {
        guard WCSession.isSupported(), WCSession.default.activationState != .activated else { return }
        if WCSession.default.delegate == nil { activate() }
        await withCheckedContinuation { continuation in
          let waiting = activation.withLock { waiters -> Bool in
            guard waiters != nil else { return false }
            waiters?.append(continuation)
            return true
          }
          if !waiting { continuation.resume() }
        }
      }
    #endif

    // MARK: WCSessionDelegate

    public func session(
      _ session: WCSession, activationDidCompleteWith activationState: WCSessionActivationState, error: (any Error)?
    ) {
      let waiters = activation.withLock { waiters in
        defer { waiters = nil }
        return waiters ?? []
      }
      for waiter in waiters { waiter.resume() }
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
