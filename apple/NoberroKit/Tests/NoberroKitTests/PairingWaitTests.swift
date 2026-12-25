import Foundation
import Testing

@testable import NoberroKit

/// Pairing against a scripted computer, with no network: local network privacy holding requests back, addresses
/// that never answer, and the request timeout on a manual clock.
@MainActor
struct PairingWaitTests {
  let clock = ManualClock()
  let store = MemoryPairingStore(fixedKey: PairingFixture.key)
  let waits = Tally()
  let finished = Tally()

  func service(_ computer: ScriptedComputer) -> PairingService {
    let access = LocalNetworkAccess(clock: clock, heldBack: { LocalNetworkAccess.failsLikeHeldBack($0) })
    return PairingService(store: store, localNetwork: access, requester: computer)
  }

  /// Starts pairing in a task and returns once it is under way.
  func pair(
    hosts: [String], with computer: ScriptedComputer
  ) async throws -> Task<Result<PairedLink, PairingError>, Never> {
    let service = service(computer)
    let offer = try PairingFixture.offer(hosts: hosts)
    let (waits, finished) = (waits, finished)
    let task = Task { () -> Result<PairedLink, PairingError> in
      defer { finished.add() }
      do throws(PairingError) {
        return .success(
          try await service.pair(with: offer, deviceName: "Jordan's iPhone") { waits.add() })
      } catch {
        return .failure(error)
      }
    }
    await settle()
    return task
  }

  @Test func `allowing access mid-wait pairs in one call and sends the pairing request once`() async throws {
    let computer = ScriptedComputer(clock: clock, script: ["192.168.1.20": [.heldBack, .heldBack, .pair(.studio)]])
    let task = try await pair(hosts: ["192.168.1.20"], with: computer)
    #expect(waits.count == 1)
    #expect(finished.count == 0)

    await advance(clock, by: LocalNetworkAccess.retryInterval * 2)
    let link = try await task.value.get()
    #expect(link.computerName == "Studio")
    #expect(link.lastHost == "192.168.1.20")
    #expect(computer.delivered == ["192.168.1.20"])
    #expect(computer.attempts.count == 3)
    #expect(try store.selected()?.link == link)
  }

  @Test func `access still off at the limit is the local network error, not an unreachable computer`() async throws {
    let computer = ScriptedComputer(clock: clock, script: ["192.168.1.20": [.heldBack]])
    let task = try await pair(hosts: ["192.168.1.20"], with: computer)
    await advance(clock, by: LocalNetworkAccess.answerLimit, step: LocalNetworkAccess.retryInterval)
    #expect(await task.value == .failure(.localNetworkDenied))
    #expect(computer.delivered.isEmpty)
    #expect(try store.pairings().isEmpty)
    #expect(store.keyTags.isEmpty)
  }

  @Test func `a held-back address outranks one that refuses`() async throws {
    let computer = ScriptedComputer(
      clock: clock, script: ["192.168.1.20": [.heldBack], "100.64.0.7": [.refused]])
    let task = try await pair(hosts: ["100.64.0.7", "192.168.1.20"], with: computer)
    await advance(clock, by: LocalNetworkAccess.retryInterval * 2)
    #expect(finished.count == 0)
    #expect(waits.count == 1)
    // Only the held-back address is tried again.
    #expect(computer.attempts.filter { $0 == "100.64.0.7" }.count == 1)
    task.cancel()
    #expect(await task.value == .failure(.cancelled))
  }

  @Test func `a dead first address fails over to a live second one within one request timeout`() async throws {
    let computer = ScriptedComputer(clock: clock, script: ["10.0.0.9": [.silent], "192.168.1.20": [.pair(.studio)]])
    let task = try await pair(hosts: ["10.0.0.9", "192.168.1.20"], with: computer)
    let timeout = Duration.seconds(HTTPExchange.requestTimeout)
    await advance(clock, by: timeout - .milliseconds(500))
    #expect(finished.count == 0)
    await advance(clock, by: .milliseconds(500))
    let link = try await task.value.get()
    #expect(link.lastHost == "192.168.1.20")
    #expect(computer.attempts == ["10.0.0.9", "192.168.1.20"])
    #expect(waits.count == 0)
  }

  @Test func `an unreachable computer is reported at once, without waiting`() async throws {
    let computer = ScriptedComputer(clock: clock, script: [:])
    let task = try await pair(hosts: ["10.0.0.9", "192.168.1.20"], with: computer)
    guard case .failure(.unreachable) = await task.value else {
      Issue.record("expected an unreachable computer")
      return
    }
    #expect(waits.count == 0)
    #expect(computer.attempts == ["10.0.0.9", "192.168.1.20"])
  }

  @Test func `cancelling while waiting for access cancels pairing`() async throws {
    let computer = ScriptedComputer(clock: clock, script: ["192.168.1.20": [.heldBack]])
    let task = try await pair(hosts: ["192.168.1.20"], with: computer)
    await advance(clock, by: LocalNetworkAccess.retryInterval * 2)
    task.cancel()
    #expect(await task.value == .failure(.cancelled))
    let tries = computer.attempts.count
    await advance(clock, by: LocalNetworkAccess.retryInterval * 3)
    #expect(computer.attempts.count == tries)
    #expect(computer.delivered.isEmpty)
    #expect(store.keyTags.isEmpty)
  }

  @Test func `cancelling as the registration reply arrives does not save a watch pairing`() async throws {
    struct LateRegistration: HostRequester {
      let computer: ScriptedComputer

      func send(
        _ request: URLRequest, trust: TrustRequirement, session: URLSession?
      ) async throws(HostRequestError) -> (Data, URLResponse) {
        let reply = try await computer.send(request, trust: trust, session: session)
        withUnsafeCurrentTask { $0?.cancel() }
        return reply
      }
    }

    let computer = ScriptedComputer(clock: clock, script: ["studio.local": [.pair(.studio)]])
    let service = PairingService(store: store, requester: LateRegistration(computer: computer))
    let offer = try PairingFixture.offer(hosts: ["studio.local"])
    let task = Task { try await service.pair(with: offer, deviceName: "Watch", platform: .watchos) }
    await #expect(throws: PairingError.cancelled) { try await task.value }
    #expect(store.keyTags.isEmpty)
    #expect(try store.pairings().isEmpty)
  }

  @Test func `requests fail over instead of waiting for connectivity`() {
    let configuration = URLSessionConfiguration.noberro(requestTimeout: HTTPExchange.requestTimeout)
    #expect(!configuration.waitsForConnectivity)
    #expect(configuration.timeoutIntervalForRequest == 10)
  }
}
