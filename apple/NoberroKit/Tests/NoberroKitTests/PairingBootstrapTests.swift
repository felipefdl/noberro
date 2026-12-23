#if !os(watchOS)
  import CryptoKit
  import Foundation
  import Testing

  @testable import NoberroKit

  // A synthetic compact CBOR invitation with distinct peer, discovery and preshared keys and public relay region 7.
  private func invitation(_ firstByte: UInt8) -> String {
    var bytes = Data([0xA4])
    for (key, byte) in [("p", firstByte), ("k", firstByte + 1), ("q", firstByte + 2)] {
      bytes.append(0x61)
      bytes.append(contentsOf: key.utf8)
      bytes.append(contentsOf: [0x58, 32])
      bytes.append(Data(repeating: byte, count: 32))
    }
    bytes.append(contentsOf: [0x61, 0x69, 7])
    return "tc" + bytes.base64URLUnpadded
  }

  private let bootstrap = invitation(1)
  private let permanent = invitation(4)
  private let directHosts = ["studio.local", "100.64.0.2"]

  private final class Forward: TailcatForward {
    let port: UInt16 = 54000
    let released: Tally

    init(released: Tally) { self.released = released }
    deinit { released.add() }
  }

  private struct PinnedComputer: HostRequester {
    let computer: ScriptedComputer
    let fingerprint: Data

    func send(
      _ request: URLRequest, trust: TrustRequirement, session: URLSession?
    ) async throws(HostRequestError) -> (Data, URLResponse) {
      guard case .pinned(let pin) = trust, pin == fingerprint else { throw .untrusted }
      if request.url?.host() == "127.0.0.1" {
        #expect(request.url?.port == 54000)
        #expect(session != nil)
      }
      return try await computer.send(request, trust: trust, session: session)
    }
  }

  /// Return a successful enrollment even if the request was already cancelled.
  private struct DelayedEnrollment: HostRequester {
    let gate: AsyncStream<Void>
    let started = Tally()
    let cancelled = Tally()

    func send(
      _ request: URLRequest, trust: TrustRequirement, session: URLSession?
    ) async throws(HostRequestError) -> (Data, URLResponse) {
      started.add()
      for await _ in gate {}
      if Task.isCancelled { cancelled.add() }
      let reply = ScriptedComputer.Answer.json(status: 200, body: #"{"address":"\#(permanent)"}"#)
      let computer = ScriptedComputer(clock: ManualClock(), script: ["studio.local": [reply]])
      return try await computer.send(request, trust: trust, session: session)
    }
  }

  struct PairingBootstrapTests {
    private func offer() throws -> PairingOffer {
      let fingerprint = sha256(PairingFixture.data(PairingFixture.studioCA))
      let uri = PairingOfferTests.uri(hosts: directHosts, ca: fingerprint.base64URLUnpadded)
      return try PairingOffer(uri: uri + "&tc=%74" + bootstrap.dropFirst())
    }

    private func reply(_ address: String) throws -> ScriptedComputer.Answer {
      var response = try JSONDecoder().decode([String: String].self, from: PairingFixture.response(from: .studio))
      response["tailcat_address"] = address
      return .json(status: 200, body: String(decoding: try JSONEncoder().encode(response), as: UTF8.self))
    }

    @Test func `invalid or ambiguous invitations never become direct only offers`() {
      for suffix in ["tc", "tc=", "tc=bad", "tc=\(bootstrap)&%74c=\(permanent)", "p=8443", "t=bad"] {
        #expect(throws: PairingOfferError.notAPairingOffer) {
          _ = try PairingOffer(uri: PairingOfferTests.uri() + "&" + suffix)
        }
      }
    }

    @Test(arguments: [false, true])
    func `one pinned registration saves only direct destinations and the permanent identity`(remote: Bool) async throws
    {
      let offer = try offer()
      let opens = Tally()
      let released = Tally()
      let routes = TailcatRoutes(open: { access, port in
        guard access.address == bootstrap, port == offer.port else { throw PairingError.invalidResponse }
        opens.add()
        return Forward(released: released)
      })
      let store = MemoryPairingStore(fixedKey: PairingFixture.key, tailcatRoutes: routes)
      let response = try reply(permanent)
      let computer = ScriptedComputer(
        clock: ManualClock(),
        script: remote ? ["127.0.0.1": [response]] : ["studio.local": [.json(status: 204, body: ""), response]])
      let service = PairingService(
        store: store, requester: PinnedComputer(computer: computer, fingerprint: offer.caFingerprint))
      let link = try await service.pair(with: offer, deviceName: "Phone")
      #expect(link.hosts == directHosts)
      #expect(link.port == 3440)
      #expect(link.lastHost == (remote ? nil : "studio.local"))
      #expect(link.connectionMode == .automatic)
      #expect(opens.count == (remote ? 1 : 0))
      #expect(released.count == opens.count)
      let writes = computer.requests.filter { $0.method != "HEAD" }
      #expect(writes.map(\.method) == ["POST"])
      #expect(writes.map(\.path) == ["/v1/pair"])
      let pairing = try #require(try store.pairing(link.id))
      let access = try #require(pairing.tailcat)
      let savedPermanent = access.address == permanent
      #expect(savedPermanent)
      let request = try JSONDecoder().decode([String: String].self, from: Data((writes.first?.body ?? "").utf8))
      let key = try Curve25519.KeyAgreement.PrivateKey(rawRepresentation: access.privateKey)
      let matches = key.publicKey.rawRepresentation.base64EncodedString() == request["tailcat_public_key"]
      #expect(matches)

      store.recordWorkingHost("100.64.0.2", for: link.id)
      store.recordWorkingHost("127.0.0.1", for: link.id)
      #expect(try store.pairing(link.id)?.link.orderedHosts == ["100.64.0.2", "studio.local"])
      for mode in [ConnectionMode.direct, .tailcat, .automatic] {
        try await service.setConnectionMode(mode, for: link.id)
        let saved = try #require(try store.pairing(link.id))
        let restored = try JSONDecoder().decode(StoredPairing.self, from: JSONEncoder().encode(saved))
        #expect(restored.link.connectionMode == mode)
        let retained = restored.tailcat == access
        #expect(retained)
      }
      let finalWrites = computer.requests.filter { $0.method != "HEAD" }.count
      #expect(finalWrites == 1)
    }

    @Test func `a missing damaged or temporary address cannot replace a pairing`() async throws {
      let routes = TailcatRoutes(open: { _, _ in throw PairingError.invalidResponse })
      let store = MemoryPairingStore(fixedKey: PairingFixture.key, tailcatRoutes: routes)
      let probe = ScriptedComputer.Answer.json(status: 204, body: "")
      let computer = ScriptedComputer(
        clock: ManualClock(),
        script: [
          "studio.local": [.pair(.studio), probe, .pair(.studio), probe, try reply("bad"), probe, try reply(bootstrap)]
        ])
      let phone = PairingService(store: store, requester: computer)
      let initial = try await phone.pair(with: PairingFixture.offer(hosts: ["studio.local"]), deviceName: "Phone")
      let keys = store.keyTags
      for _ in 0..<3 {
        await #expect(throws: PairingError.invalidResponse) {
          _ = try await phone.pair(with: offer(), deviceName: "Phone")
        }
        #expect(try store.selected()?.link == initial)
        #expect(store.keyTags == keys)
      }
    }

    @Test @MainActor func `opting out cancels an enrollment and discards its late successful answer`() async throws {
      let store = MemoryPairingStore(fixedKey: PairingFixture.key)
      let computer = ScriptedComputer(clock: ManualClock(), script: ["studio.local": [.pair(.studio)]])
      let phone = PairingService(store: store, requester: computer)
      let link = try await phone.pair(with: PairingFixture.offer(hosts: ["studio.local"]), deviceName: "Phone")
      let (gate, release) = AsyncStream<Void>.makeStream()
      defer { release.finish() }
      let requester = DelayedEnrollment(gate: gate)
      let enrollment = PairingService(store: store, requester: requester)
      let pending = Task { try await enrollment.setConnectionMode(.automatic, for: link.id) }
      try await eventually("enrollment started") { requester.started.count == 1 }
      try await phone.setConnectionMode(.direct, for: link.id)
      release.finish()
      await #expect(throws: PairingError.cancelled) { try await pending.value }
      #expect(requester.cancelled.count == 1)
      let current = try #require(try store.pairing(link.id))
      #expect(current.link.connectionMode == .direct)
      let hasAccess = current.tailcat != nil
      #expect(!hasAccess)
      try await enrollment.setConnectionMode(.automatic, for: link.id)
      #expect(try store.pairing(link.id)?.link.connectionMode == .automatic)
    }

    @Test func `a watch never probes or sends a node key even with an iPhone offer`() async throws {
      let store = MemoryPairingStore(fixedKey: PairingFixture.key)
      let computer = ScriptedComputer(clock: ManualClock(), script: ["studio.local": [.pair(.studio)]])
      let service = PairingService(store: store, requester: computer)
      let link = try await service.pair(with: offer(), deviceName: "Watch", platform: .watchos)
      #expect(link.connectionMode == .direct)
      #expect(computer.requests.map(\.method) == ["POST"])
      let body = computer.requests.first?.body ?? ""
      let sentKey = body.contains("tailcat_public_key")
      #expect(!sentKey)
    }
  }
#endif
