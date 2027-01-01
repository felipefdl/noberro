#if !os(watchOS)
  import Foundation
  import Synchronization
  import Testing

  @testable import NoberroKit

  private let speedReply = ScriptedComputer.Answer.json(
    status: 200, body: #"{"profile":"coding","provider":"xai","speed":1,"presets":[1],"adjustable":true}"#)
  private let reachable = ScriptedComputer.Answer.json(status: 204, body: "")

  private struct Forward: TailcatForward {
    let port: UInt16
  }

  private actor Requests: HostRequester {
    private struct Session {
      weak var value: URLSession?
    }

    let computer: ScriptedComputer
    private var nextPort: UInt16 = 5000
    private var sessions: [Session] = []
    private(set) var ports: [Int?] = []
    private(set) var sessionIDs: [Int?] = []

    init(_ answers: [ScriptedComputer.Answer], direct: [ScriptedComputer.Answer], clock: ManualClock) {
      computer = ScriptedComputer(clock: clock, script: ["127.0.0.1": answers, "studio.local": direct])
    }

    var opens: Int { Int(nextPort) - 5000 }

    func open() -> Forward {
      defer { nextPort += 1 }
      return Forward(port: nextPort)
    }

    func send(_ request: URLRequest, trust: TrustRequirement, session: URLSession?) async throws(HostRequestError)
      -> (Data, URLResponse)
    {
      ports.append(request.url?.port)
      sessionIDs.append(
        session.map { session in
          if let index = sessions.firstIndex(where: { $0.value === session }) { return index }
          sessions.append(Session(value: session))
          return sessions.count - 1
        })
      return try await computer.send(request, trust: trust, session: session)
    }
  }

  private struct Fixture {
    let requests: Requests
    let store: MemoryPairingStore
    let speed: SpeedService
    let pairing: PairingService

    init(
      _ answers: [ScriptedComputer.Answer] = [speedReply], clock: ManualClock = ManualClock(),
      direct: [ScriptedComputer.Answer] = [speedReply], network: @escaping @Sendable () -> Int = { 0 },
      idleTimeout: Duration = .seconds(2), open: TailcatRoutes.Open? = nil
    ) {
      let requests = Requests(answers, direct: direct, clock: clock)
      let routes = TailcatRoutes(
        clock: clock, idleTimeout: idleTimeout, network: network, open: open ?? { _, _ in await requests.open() })
      let store = MemoryPairingStore(fixedKey: PairingFixture.key, tailcatRoutes: routes)
      let localNetwork = LocalNetworkAccess(heldBack: { _ in false })
      self.requests = requests
      self.store = store
      speed = SpeedService(store: store, localNetwork: localNetwork, requester: requests)
      pairing = PairingService(store: store, localNetwork: localNetwork, requester: requests)
    }

    func pair(_ computer: PairingFixture.Computer, mode: ConnectionMode = .tailcat) async throws -> PairedLink.ID {
      let host = "\(computer.name.lowercased()).local"
      let offer = try PairingFixture.offer(hosts: [host], from: computer)
      let scripted = ScriptedComputer(clock: ManualClock(), script: [host: [.pair(computer)]])
      let service = PairingService(
        store: store, localNetwork: LocalNetworkAccess(heldBack: { _ in false }), requester: scripted)
      let link = try await service.pair(with: offer, deviceName: "Phone")
      var record = try #require(try store.pairing(link.id))
      record.tailcat = .init(privateKey: Data(repeating: 0, count: 32), address: host)
      record.link.connectionMode = mode
      try store.save(record)
      return link.id
    }
  }

  struct TailcatRoutesTests {
    @Test func `Automatic uses one direct destination without opening Tailcat or replaying a failed write`()
      async throws
    {
      let fixture = Fixture(direct: [reachable, speedReply, reachable, .refused])
      let id = try await fixture.pair(.studio, mode: .automatic)
      _ = try await fixture.speed.speed(of: id)
      let error = await #expect(throws: SpeedError.self) {
        try await fixture.speed.setSpeed(2, scope: .coding, for: id)
      }
      guard case .failed(.unreachable) = error else {
        Issue.record("Expected a failed direct write.")
        return
      }

      #expect(fixture.requests.computer.requests.map(\.method) == ["HEAD", "GET", "HEAD", "PUT"])
      #expect(await fixture.requests.opens == 0)
    }

    @Test func `Automatic reuses a forward for speed, a companion offer and unpair until the path changes`()
      async throws
    {
      let network = Mutex(0)
      let fixture = Fixture(
        [speedReply, .offer], direct: [.refused, reachable, .accept], network: { network.withLock { $0 } })
      let id = try await fixture.pair(.studio, mode: .automatic)
      _ = try await fixture.speed.speed(of: id)
      _ = try await fixture.pairing.companionOfferURI(for: id)
      network.withLock { $0 += 1 }
      try await fixture.pairing.unpair(id)

      #expect(fixture.requests.computer.requests.map(\.method) == ["HEAD", "GET", "POST", "HEAD", "DELETE"])
      #expect(await fixture.requests.sessionIDs == [nil, 0, 0, nil, nil])
      #expect(try fixture.store.pairing(id) == nil)
    }

    @Test func `a recent miss expires even while the forward is still warm`() async throws {
      let clock = ManualClock()
      let fixture = Fixture(clock: clock, direct: [.refused, reachable, speedReply], idleTimeout: .seconds(60))
      let id = try await fixture.pair(.studio, mode: .automatic)
      _ = try await fixture.speed.speed(of: id)
      clock.advance(by: .seconds(11))
      _ = try await fixture.speed.speed(of: id)
      #expect(await fixture.requests.sessionIDs == [nil, 0, nil, nil])
    }

    @Test func `a new address is tried immediately even with a warm forward`() async throws {
      let fixture = Fixture(direct: [reachable, speedReply])
      let id = try await fixture.pair(.studio, mode: .automatic)
      try fixture.store.replaceHosts(["offline.local"], for: id)
      _ = try await fixture.speed.speed(of: id)
      try fixture.store.replaceHosts(["studio.local"], for: id)
      _ = try await fixture.speed.speed(of: id)
      #expect(fixture.requests.computer.attempts == ["offline.local", "127.0.0.1", "studio.local", "studio.local"])
    }

    @Test func `a failed tunnel write is not replayed and the next operation checks direct again`() async throws {
      let fixture = Fixture([.refused], direct: [.refused, reachable, speedReply])
      let id = try await fixture.pair(.studio, mode: .automatic)
      await #expect(throws: PairingError.self) { try await fixture.pairing.companionOfferURI(for: id) }
      _ = try await fixture.speed.speed(of: id)
      #expect(fixture.requests.computer.requests.map(\.method) == ["HEAD", "POST", "HEAD", "GET"])
      #expect(await fixture.requests.sessionIDs == [nil, 0, nil, nil])
    }

    @Test func `HTTP rejection of a probe stops before the write or tunnel`() async throws {
      let fixture = Fixture(direct: [.json(status: 401, body: "")])
      let id = try await fixture.pair(.studio, mode: .automatic)
      await #expect(throws: PairingError.rejected(status: 401, message: nil)) {
        try await fixture.pairing.companionOfferURI(for: id)
      }
      #expect(fixture.requests.computer.requests.map(\.method) == ["HEAD"])
      #expect(await fixture.requests.opens == 0)
    }

    @Test(arguments: [false, true])
    func `cancellation or opting out during a probe prevents a stale Tailcat open`(optOut: Bool) async throws {
      let clock = ManualClock()
      let fixture = Fixture(clock: clock, direct: [.silent])
      let id = try await fixture.pair(.studio, mode: .automatic)
      let task = Task { try await fixture.pairing.companionOfferURI(for: id) }
      defer { task.cancel() }
      try await eventually("direct probe") { !fixture.requests.computer.attempts.isEmpty }
      if optOut {
        try await fixture.pairing.setConnectionMode(.direct, for: id)
        clock.advance(by: .seconds(2))
      } else {
        task.cancel()
      }
      await #expect(throws: PairingError.cancelled) { try await task.value }
      #expect(fixture.requests.computer.requests.map(\.method) == ["HEAD"])
      #expect(await fixture.requests.opens == 0)
    }

    @Test(arguments: [HelloStart.chat, .talk, .resume])
    func `every stream checks again and an opening failure never replays hello`(_ start: HelloStart) async throws {
      let fixture = Fixture(direct: [.refused, reachable])
      let id = try await fixture.pair(.studio, mode: .automatic)
      let attempts = Mutex<[ConnectionRoute]>([])
      let transport = URLSessionTalkTransport(store: fixture.store, requester: fixture.requests) { _, _, _, _, route in
        attempts.withLock { $0.append(route.kind) }
        throw TalkError.timedOut
      }
      await #expect(throws: TalkError.timedOut) { try await transport.connect(start, surface: .iPhone, to: id) }
      await #expect(throws: TalkError.timedOut) { try await transport.connect(start, surface: .iPhone, to: id) }

      #expect(attempts.withLock { $0 } == [.tailcat, .direct])
      #expect(fixture.requests.computer.requests.map(\.method) == ["HEAD", "HEAD"])
    }

    @Test func `speed and companion offers share a forward and session even after an HTTP rejection`() async throws {
      let fixture = Fixture([speedReply, .json(status: 409, body: "{}"), .offer])
      let id = try await fixture.pair(.studio)
      _ = try await fixture.speed.speed(of: id)
      await #expect(throws: SpeedError.notAdjustable) {
        _ = try await fixture.speed.setSpeed(2, scope: .coding, for: id)
      }
      _ = try await fixture.pairing.companionOfferURI(for: id)

      #expect(await fixture.requests.ports == [5000, 5000, 5000])
      #expect(await fixture.requests.sessionIDs == [0, 0, 0])
    }

    @Test func `a failed write is not replayed or tried directly and the next read reconnects`() async throws {
      let fixture = Fixture([speedReply, .refused, speedReply])
      let id = try await fixture.pair(.studio)
      _ = try await fixture.speed.speed(of: id)
      let error = await #expect(throws: SpeedError.self) {
        try await fixture.speed.setSpeed(2, scope: .coding, for: id)
      }
      guard case .failed(.unreachable) = error else {
        Issue.record("Expected an unreachable computer.")
        return
      }
      _ = try await fixture.speed.speed(of: id)

      #expect(await fixture.requests.ports == [5000, 5000, 5001])
      #expect(await fixture.requests.sessionIDs == [0, 0, 1])
    }

    @Test func `switching to Direct drops the forward even if the same access is used again`() async throws {
      let fixture = Fixture()
      let id = try await fixture.pair(.studio)
      _ = try await fixture.speed.speed(of: id)
      try await fixture.pairing.setConnectionMode(.direct, for: id)
      _ = try await fixture.speed.speed(of: id)
      var record = try #require(try fixture.store.pairing(id))
      record.link.connectionMode = .tailcat
      try fixture.store.save(record)
      _ = try await fixture.speed.speed(of: id)

      #expect(await fixture.requests.ports == [5000, Int(record.link.port), 5001])
      #expect(await fixture.requests.sessionIDs == [0, nil, 1])
    }

    @Test(arguments: [false, true])
    func `pairing again replaces only that computer's route`(forgetFirst: Bool) async throws {
      let fixture = Fixture()
      let studio = try await fixture.pair(.studio)
      let office = try await fixture.pair(.office)
      _ = try await fixture.speed.speed(of: studio)
      _ = try await fixture.speed.speed(of: office)
      if forgetFirst { try fixture.store.forgetPairing(studio) }
      _ = try await fixture.pair(.studio)
      _ = try await fixture.speed.speed(of: studio)
      _ = try await fixture.speed.speed(of: office)

      #expect(await fixture.requests.ports == [5000, 5001, 5002, 5001])
      #expect(await fixture.requests.sessionIDs == [0, 1, 2, 1])
    }

    @Test func `cancelling one cold request leaves the same open available to its peers`() async throws {
      let (gate, release) = AsyncStream<Void>.makeStream()
      defer { release.finish() }
      let opens = Mutex(0)
      let fixture = Fixture(open: { _, _ in
        opens.withLock { $0 += 1 }
        for await _ in gate {}
        try Task.checkCancellation()
        return Forward(port: 5000)
      })
      let id = try await fixture.pair(.studio)
      let pairing = try #require(try fixture.store.pairing(id))
      let first = Task.immediate { try await PairedRoute(pairing, store: fixture.store) }
      let second = Task.immediate { try await PairedRoute(pairing, store: fixture.store) }
      try await eventually("Tailcat setup") { opens.withLock { $0 > 0 } }
      first.cancel()
      await #expect(throws: PairingError.cancelled) { try await first.value }
      release.finish()
      let route = try await second.value
      let next = try await PairedRoute(pairing, store: fixture.store)
      let session = try #require(route.session)
      #expect(session === next.session)
      #expect(opens.withLock { $0 } == 1)
    }

    @Test func `choosing Direct during setup cancels the open and refuses the old pairing snapshot`() async throws {
      let (gate, release) = AsyncStream<Void>.makeStream()
      defer { release.finish() }
      let started = Mutex(false)
      let fixture = Fixture(open: { _, _ in
        started.withLock { $0 = true }
        for await _ in gate {}
        return Forward(port: 5000)
      })
      let id = try await fixture.pair(.studio)
      let pairing = try #require(try fixture.store.pairing(id))
      let opening = Task { try await PairedRoute(pairing, store: fixture.store) }
      try await eventually("Tailcat setup") { started.withLock { $0 } }
      try await fixture.pairing.setConnectionMode(.direct, for: id)
      release.finish()
      await #expect(throws: PairingError.cancelled) { try await opening.value }
      await #expect(throws: PairingError.cancelled) { try await PairedRoute(pairing, store: fixture.store) }
      _ = try await fixture.speed.speed(of: id)
      #expect(await fixture.requests.sessionIDs == [nil])
    }

    @Test func `only the last stream closing starts the idle timeout`() async throws {
      let clock = ManualClock()
      let fixture = Fixture(clock: clock)
      let id = try await fixture.pair(.studio)
      let pairing = try #require(try fixture.store.pairing(id))
      do {
        let stream = try await PairedRoute(pairing, store: fixture.store)
        defer { withExtendedLifetime(stream) {} }
        _ = try await fixture.speed.speed(of: id)
        await advance(clock, by: .seconds(3))
        _ = try await fixture.speed.speed(of: id)
      }
      await advance(clock, by: .seconds(3))
      _ = try await fixture.speed.speed(of: id)
      #expect(await fixture.requests.ports == [5000, 5000, 5001])
    }
  }
#endif
