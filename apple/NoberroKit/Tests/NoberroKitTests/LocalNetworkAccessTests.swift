import Foundation
import Synchronization
import Testing

@testable import NoberroKit

@MainActor
struct LocalNetworkAccessTests {
  let clock = ManualClock()
  let waits = Tally()
  let tries = Tally()

  /// Starts waiting for access in a task, retrying with `retry`, and returns once the wait sleeps.
  func wait(
    _ access: LocalNetworkAccess, retry: @escaping @Sendable (Int) throws(PairingError) -> String?
  ) async -> Task<Result<String, PairingError>, Never> {
    let (waits, tries) = (waits, tries)
    let task = Task { () -> Result<String, PairingError> in
      do throws(PairingError) {
        return .success(
          try await access.waitForAccess(
            waiting: { waits.add() },
            retry: { () throws(PairingError) -> String? in try retry(tries.add()) }))
      } catch {
        return .failure(error)
      }
    }
    await settle()
    return task
  }

  @Test func `a held-back request goes out as soon as access is allowed`() async {
    let access = LocalNetworkAccess(clock: clock, heldBack: { _ in true })
    let task = await wait(access) { $0 >= 3 ? "paired" : nil }
    await advance(clock, by: .seconds(3))
    #expect(await task.value == .success("paired"))
    #expect(waits.count == 1)
    #expect(tries.count == 3)
  }

  @Test func `an unanswered alert ends as local network access, and the next try fails at once`() async {
    let access = LocalNetworkAccess(clock: clock, heldBack: { _ in true })
    let first = await wait(access) { _ in nil }
    await advance(clock, by: LocalNetworkAccess.answerLimit - .seconds(1))
    let early = tries.count
    await advance(clock, by: .seconds(1))
    #expect(await first.value == .failure(.localNetworkDenied))
    #expect(early > 0)

    let again = await wait(access) { _ in nil }
    #expect(await again.value == .failure(.localNetworkDenied))
    #expect(waits.count == 1)
  }

  @Test func `a request still held back after the alert goes away fails before the limit`() async {
    let returns = Tally()
    let access = LocalNetworkAccess(clock: clock, heldBack: { _ in true }, foregroundReturns: { returns.count })
    let task = await wait(access) { _ in nil }
    await advance(clock, by: .seconds(2))
    returns.add()
    await advance(clock, by: LocalNetworkAccess.settleTime + .seconds(1))
    #expect(await task.value == .failure(.localNetworkDenied))
    #expect(LocalNetworkAccess.settleTime + .seconds(3) < LocalNetworkAccess.answerLimit)
  }

  @Test func `any other failure ends the wait with that failure`() async {
    let access = LocalNetworkAccess(clock: clock, heldBack: { _ in true })
    let task = await wait(access) { _ throws(PairingError) in throw .unreachable("Connection refused") }
    await advance(clock, by: .seconds(1))
    #expect(await task.value == .failure(.unreachable("Connection refused")))
  }

  @Test func `only a request kept off the network fails like a held-back one`() {
    #expect(LocalNetworkAccess.failsLikeHeldBack(URLError(.notConnectedToInternet)))
    let expensive = URLError(
      .notConnectedToInternet,
      userInfo: [NSURLErrorNetworkUnavailableReasonKey: URLError.NetworkUnavailableReason.expensive.rawValue])
    #expect(!LocalNetworkAccess.failsLikeHeldBack(expensive))
    #expect(!LocalNetworkAccess.failsLikeHeldBack(URLError(.timedOut)))
    #expect(!LocalNetworkAccess.failsLikeHeldBack(URLError(.cannotConnectToHost)))
    #expect(!LocalNetworkAccess.failsLikeHeldBack(TalkError.unreachable("down")))
  }
}

/// A count shared with sendable closures.
final class Tally: Sendable {
  private let value = Mutex(0)

  var count: Int { value.withLock { $0 } }

  /// Adds one and returns the new count.
  @discardableResult
  func add() -> Int {
    value.withLock {
      $0 += 1
      return $0
    }
  }
}
