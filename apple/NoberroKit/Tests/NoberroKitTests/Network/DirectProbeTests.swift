#if !os(watchOS)
  import Foundation
  import Testing

  @testable import NoberroKit

  struct DirectProbeTests {
    private struct Failure: HostRequester {
      let error: HostRequestError

      func send(_ request: URLRequest, trust: TrustRequirement, session: URLSession?) async throws(HostRequestError)
        -> (Data, URLResponse)
      {
        throw error
      }
    }

    private let trust = TrustRequirement.pinned(caFingerprint: Data(repeating: 0, count: 32))

    @Test func `all silent hosts share one deadline and no probe sends a body`() async throws {
      let clock = ManualClock()
      let hosts = ["studio.local", "office.local", "vpn.local"]
      let computer = ScriptedComputer(
        clock: clock, script: Dictionary(uniqueKeysWithValues: hosts.map { ($0, [.silent]) }))
      let task = Task {
        try await DirectProbe.host(hosts: hosts, port: 3440, trust: trust, requester: computer, ticker: Ticker(clock))
      }
      defer { task.cancel() }
      try await eventually("concurrent probes") { computer.attempts.count == hosts.count }
      clock.advance(by: .seconds(2))
      #expect(try await task.value == nil)
      #expect(Set(computer.attempts) == Set(hosts))
      #expect(computer.requests.allSatisfy { $0.method == "HEAD" && $0.path == "/v1/pair" && $0.body == nil })
    }

    @Test func `silent addresses cannot use up the later VPN address's share of the deadline`() async throws {
      let clock = ManualClock()
      let silent = (1...6).map { "studio-\($0).local" }
      var script: [String: [ScriptedComputer.Answer]] = Dictionary(uniqueKeysWithValues: silent.map { ($0, [.silent]) })
      script["vpn.local"] = [.json(status: 204, body: "")]
      let computer = ScriptedComputer(clock: clock, script: script)
      let task = Task {
        try await DirectProbe.host(
          hosts: silent + ["vpn.local"], port: 3440, trust: trust, requester: computer, ticker: Ticker(clock))
      }
      defer { task.cancel() }
      try await eventually("silent probes") { computer.attempts.count >= silent.count }
      clock.advance(by: .seconds(1))
      #expect(try await task.value == "vpn.local")
    }

    @Test func `a reachable VPN wins without waiting for a silent LAN address`() async throws {
      let clock = ManualClock()
      let computer = ScriptedComputer(
        clock: clock, script: ["studio.local": [.silent], "vpn.local": [.json(status: 204, body: "")]])
      let host = try await DirectProbe.host(
        hosts: ["studio.local", "vpn.local"], port: 3440, trust: trust, requester: computer, ticker: Ticker(clock))
      #expect(host == "vpn.local")
      #expect(computer.requests.allSatisfy { $0.method == "HEAD" })
    }

    @Test func `failed trust and cancelled requests are not a reason to try the relay`() async {
      for failure in [HostRequestError.untrusted, .failed(URLError(.clientCertificateRejected))] {
        await #expect(throws: PairingError.untrustedComputer) {
          try await DirectProbe.host(
            hosts: ["studio.local"], port: 3440, trust: trust, requester: Failure(error: failure))
        }
      }
      await #expect(throws: PairingError.cancelled) {
        try await DirectProbe.host(
          hosts: ["studio.local"], port: 3440, trust: trust, requester: Failure(error: .failed(URLError(.cancelled))))
      }
    }
  }
#endif
