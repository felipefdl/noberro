import Foundation
import Synchronization

#if os(iOS)
  import Network
  import UIKit
#endif

/// Local network privacy (TN3179): iOS holds back this app's connections to addresses on the local network until
/// the person allows them. watchOS has no such privilege, and an address reached through a VPN is not on the local
/// network, so neither is ever held back.
///
/// The first held-back request brings up the system's alert and fails at once, before the person answers, with
/// `NSURLErrorNotConnectedToInternet`; so does every later one until access is allowed, and every one after it is
/// denied. A held-back request never leaves the device. No API reports the decision or waits for it with a bound,
/// so pairing tries the held-back addresses again for a while (`waitForAccess`).
final class LocalNetworkAccess: Sendable {
  /// How long pairing waits for the person to answer the alert.
  static let answerLimit: Duration = .seconds(30)
  /// How often pairing tries again while it waits.
  static let retryInterval: Duration = .seconds(1)
  /// How long requests may still be held back after the app comes back to the foreground, which it does when the
  /// alert goes away, while the answer takes effect.
  static let settleTime: Duration = .seconds(5)

  private let heldBack: @Sendable (any Error) async -> Bool
  private let foregroundReturns: @Sendable () -> Int
  private let ticker: Ticker
  /// An earlier wait ended with access still off; held-back requests fail at once from then on.
  private let knownOff = Mutex(false)

  /// - Parameters:
  ///   - heldBack: Whether a request that failed with this error was held back by local network privacy.
  ///   - foregroundReturns: How many times the app has become active again.
  init(
    clock: some Clock<Duration> = ContinuousClock(),
    heldBack: @escaping @Sendable (any Error) async -> Bool,
    foregroundReturns: @escaping @Sendable () -> Int = { 0 }
  ) {
    self.heldBack = heldBack
    self.foregroundReturns = foregroundReturns
    ticker = Ticker(clock)
  }

  /// Whether a request that failed with this error was held back by local network privacy.
  func isHeldBack(_ error: any Error) async -> Bool {
    await heldBack(error)
  }

  /// Tries held-back requests again until they go out or access stays off.
  ///
  /// - Parameters:
  ///   - waiting: Called once when the wait begins, so the screen can say what it waits for.
  ///   - retry: One more try: its result, or nil while the request is still held back.
  /// - Throws: `.localNetworkDenied` when the person denied access, did not answer in time, or an earlier wait ended
  ///   that way; `.cancelled`; or what `retry` throws.
  nonisolated(nonsending) func waitForAccess<T>(
    waiting: @Sendable () async -> Void, retry: () async throws(PairingError) -> T?
  ) async throws(PairingError) -> T {
    if knownOff.withLock({ $0 }) { throw .localNetworkDenied }
    await waiting()
    var deadline = ticker.now() + Self.answerLimit
    let returns = foregroundReturns()
    var settling = false
    while true {
      do {
        try await ticker.sleepUntil(ticker.now() + Self.retryInterval)
      } catch {
        throw .cancelled
      }
      if Task.isCancelled { throw .cancelled }
      if let value = try await retry() {
        knownOff.withLock { $0 = false }
        return value
      }
      if !settling, foregroundReturns() != returns {
        // The alert went away: the person answered, and a request still held back soon means they denied access.
        settling = true
        deadline = min(deadline, ticker.now() + Self.settleTime)
      }
      if ticker.now() >= deadline {
        knownOff.withLock { $0 = true }
        throw .localNetworkDenied
      }
    }
  }

  /// Whether the error is the one a held-back request fails with. A device with no network at all fails the same
  /// way, so it takes a network to tell them apart.
  static func failsLikeHeldBack(_ error: any Error) -> Bool {
    guard let error = error as? URLError else { return false }
    return error.code == .notConnectedToInternet && error.networkUnavailableReason == nil
  }

  /// This device's local network privacy.
  static let live: LocalNetworkAccess = {
    #if os(iOS)
      let returns = Counter()
      _ = NotificationCenter.default.addObserver(of: UIApplication.self, for: .didBecomeActive) { _ in
        returns.increment()
      }
      return LocalNetworkAccess(
        heldBack: { error in
          guard LocalNetworkAccess.failsLikeHeldBack(error) else { return false }
          return await LocalNetworkAccess.isOnLocalNetwork()
        },
        foregroundReturns: { returns.value })
    #else
      return LocalNetworkAccess(heldBack: { _ in false })
    #endif
  }()

  #if os(iOS)
    /// Whether the device is on a Wi-Fi or wired network: with one, "not connected" can only be this app's privilege.
    private static func isOnLocalNetwork() async -> Bool {
      let monitor = NWPathMonitor()
      defer { monitor.cancel() }
      for await path in monitor {
        return path.status == .satisfied && (path.usesInterfaceType(.wifi) || path.usesInterfaceType(.wiredEthernet))
      }
      return false
    }
  #endif
}

#if os(iOS)
  /// How many times the app has become active.
  private final class Counter: Sendable {
    private let count = Mutex(0)

    var value: Int { count.withLock { $0 } }

    func increment() {
      count.withLock { $0 += 1 }
    }
  }
#endif
