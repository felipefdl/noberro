#if !os(watchOS)
  import Foundation
  import Synchronization
  import Tailcat

  /// The forward owns the Tailcat client and its loopback listener.
  protocol TailcatForward: Sendable {
    var port: UInt16 { get }
  }

  extension TailcatTunnel: TailcatForward {}

  /// Shared by the services using one pairing store. Only the current pairing can borrow a connection.
  final class TailcatRoutes: Sendable {
    typealias Open = @Sendable (StoredPairing.TailcatAccess, UInt16) async throws -> any TailcatForward
    private typealias Waiter = CheckedContinuation<Result<Lease, PairingError>, Never>

    final class Connection: Sendable {
      #if os(iOS)
        private let pathMonitor = TailcatPathMonitor.acquire()
      #endif
      let forward: any TailcatForward
      let session: URLSession

      init(_ access: StoredPairing.TailcatAccess, port: UInt16, open: Open) async throws {
        forward = try await open(access, port)
        session = URLSession(configuration: .noberro(requestTimeout: HTTPExchange.requestTimeout))
      }

      deinit { session.invalidateAndCancel() }
    }

    /// An evicted connection stays alive until its last request or stream finishes.
    final class Lease: Sendable {
      private let pool: TailcatRoutes
      private let id: PairedLink.ID
      fileprivate let connection: Connection
      var session: URLSession { connection.session }
      var port: UInt16 { connection.forward.port }

      fileprivate init(_ pool: TailcatRoutes, id: PairedLink.ID, connection: Connection) {
        self.pool = pool
        self.id = id
        self.connection = connection
      }

      func invalidate() { pool.remove(id, matching: connection) }
      func clearMiss() {
        pool.entries.withLock { entries in
          if entries[id]?.connection === connection { entries[id]?.miss = nil }
        }
      }

      deinit { pool.release(id, connection: connection) }
    }

    /// Accessed only under `entries`. A cold open has one task and independently cancellable waiters.
    private final class Entry {
      let pairing: StoredPairing
      let generation = UUID()
      var opening: Task<Void, Never>?
      var waiters: [UUID: Waiter] = [:]
      var connection: Connection?
      var miss: (network: Int, until: Duration)?
      var users = 0
      var expiry: Task<Void, Never>?

      init(_ pairing: StoredPairing) { self.pairing = pairing }

      func borrow(from pool: TailcatRoutes) -> Lease? {
        guard let connection else { return nil }
        expiry?.cancel()
        expiry = nil
        users += 1
        return Lease(pool, id: pairing.link.id, connection: connection)
      }

      func retire() -> Task<Void, Never>? {
        expiry?.cancel()
        for waiter in waiters.values { waiter.resume(returning: .failure(.cancelled)) }
        return opening
      }
    }

    private let entries = Mutex<[PairedLink.ID: Entry]>([:])
    private let ticker: Ticker
    private let network: @Sendable () -> Int
    private let idleTimeout: Duration
    private let open: Open

    init(
      clock: some Clock<Duration> = ContinuousClock(), idleTimeout: Duration = .seconds(60),
      network: @escaping @Sendable () -> Int = { TailcatPathChanges.generation.withLock { $0 } },
      open: @escaping Open = { access, port in
        let client = try await TailcatClient.connect(invitation: access.address, privateKey: access.privateKey)
        return try client.forward(port: port)
      }
    ) {
      ticker = Ticker(clock)
      self.network = network
      self.idleTimeout = idleTimeout
      self.open = open
    }

    /// A bootstrap invitation belongs only to this QR. Never pool it with the paired computer's forward.
    func openBootstrap(_ access: StoredPairing.TailcatAccess, port: UInt16) async throws -> Connection {
      try await Connection(access, port: port, open: open)
    }

    enum Destination {
      case direct(String)
      case tailcat(Lease)
    }

    /// Only a live forward can carry a negative result. Streams always check again on connect and resume.
    func automatic(
      _ pairing: StoredPairing, in store: any PairingStore, credentials: Credentials, requester: any HostRequester,
      forStream: Bool
    ) async throws(PairingError) -> Destination {
      guard !Task.isCancelled else { throw .cancelled }
      let id = pairing.link.id
      let path = network()
      if let lease = entries.withLock({ entries -> Lease? in
        guard let entry = entries[id], entry.pairing.sameRoute(as: pairing), let miss = entry.miss else { return nil }
        guard !forStream, miss.network == path, ticker.now() < miss.until else {
          entry.miss = nil
          return nil
        }
        return entry.borrow(from: self)
      }) {
        return .tailcat(lease)
      }

      if let host = try await DirectProbe.host(
        hosts: pairing.link.orderedHosts, port: pairing.link.port, trust: .anchored(credentials),
        requester: requester, ticker: ticker)
      {
        try StoredPairing.mutations.withLock { _ throws(PairingError) in
          guard let current = try store.pairing(id) else { throw .notPaired }
          guard current.sameRoute(as: pairing) else { throw .cancelled }
        }
        return .direct(host)
      }
      let lease = try await acquire(pairing, in: store)
      entries.withLock { entries in
        guard let entry = entries[id], entry.connection === lease.connection else { return }
        entry.miss = (path, ticker.now() + .seconds(10))
      }
      return .tailcat(lease)
    }

    func acquire(_ pairing: StoredPairing, in store: any PairingStore) async throws(PairingError) -> Lease {
      guard !Task.isCancelled else { throw .cancelled }
      guard let access = pairing.tailcat else { throw .damagedPairing }
      let id = pairing.link.id
      if let lease = entries.withLock({ entries -> Lease? in
        guard let entry = entries[id], entry.pairing.sameRoute(as: pairing) else { return nil }
        return entry.borrow(from: self)
      }) {
        return lease
      }

      let request = UUID()
      let result = await withTaskCancellationHandler {
        await withCheckedContinuation { (waiter: Waiter) in
          do throws(PairingError) {
            try join(pairing, access: access, store: store, request: request, waiter: waiter)
          } catch {
            waiter.resume(returning: .failure(error))
          }
        }
      } onCancel: {
        self.cancel(request, for: id)
      }
      guard !Task.isCancelled else { throw .cancelled }
      return try result.get()
    }

    private func join(
      _ pairing: StoredPairing, access: StoredPairing.TailcatAccess, store: any PairingStore, request: UUID,
      waiter: Waiter
    ) throws(PairingError) {
      let id = pairing.link.id
      // A change between reading the keychain and starting a cold open must not recreate an old route.
      let replaced = try StoredPairing.mutations.withLock { _ throws(PairingError) -> Task<Void, Never>? in
        guard let current = try store.pairing(id) else { throw .notPaired }
        guard current.sameRoute(as: pairing) else { throw .cancelled }
        return entries.withLock { entries in
          guard !Task.isCancelled else {
            waiter.resume(returning: .failure(.cancelled))
            return nil
          }
          if let entry = entries[id], entry.pairing.sameRoute(as: pairing) {
            if let lease = entry.borrow(from: self) {
              waiter.resume(returning: .success(lease))
            } else {
              entry.waiters[request] = waiter
            }
            return nil
          }
          let entry = Entry(pairing)
          entry.waiters[request] = waiter
          entry.opening = Task { [generation = entry.generation] in
            let result: Result<Connection, PairingError>
            do {
              result = .success(try await Connection(access, port: pairing.link.port, open: open))
            } catch {
              result = .failure(
                .unreachable(
                  "Can't connect through Tailcat. Check that Tailcat is on at the computer or choose Direct."))
            }
            finish(id, generation: generation, result: result)
          }
          return entries.updateValue(entry, forKey: id)?.retire()
        }
      }
      replaced?.cancel()
    }

    private func finish(_ id: PairedLink.ID, generation: UUID, result: Result<Connection, PairingError>) {
      entries.withLock { entries in
        guard let entry = entries[id], entry.generation == generation else { return }
        entry.opening = nil
        switch result {
        case .success(let connection):
          entry.connection = connection
          entry.users = entry.waiters.count
          for waiter in entry.waiters.values {
            waiter.resume(returning: .success(Lease(self, id: id, connection: connection)))
          }
        case .failure(let failure):
          entries[id] = nil
          for waiter in entry.waiters.values { waiter.resume(returning: .failure(failure)) }
        }
        entry.waiters.removeAll()
      }
    }

    private func cancel(_ request: UUID, for id: PairedLink.ID) {
      let opening = entries.withLock { entries -> Task<Void, Never>? in
        guard let entry = entries[id], let waiter = entry.waiters.removeValue(forKey: request) else { return nil }
        waiter.resume(returning: .failure(.cancelled))
        guard entry.waiters.isEmpty else { return nil }
        entries[id] = nil
        return entry.opening
      }
      opening?.cancel()
    }

    func remove(_ id: PairedLink.ID) {
      remove(id, matching: nil)
    }

    private func remove(_ id: PairedLink.ID, matching connection: Connection?) {
      let opening = entries.withLock { entries -> Task<Void, Never>? in
        guard let entry = entries[id], connection == nil || entry.connection === connection else { return nil }
        entries[id] = nil
        return entry.retire()
      }
      opening?.cancel()
    }

    private func release(_ id: PairedLink.ID, connection: Connection) {
      entries.withLock { entries in
        guard let entry = entries[id], entry.connection === connection else { return }
        entry.users -= 1
        guard entry.users == 0 else { return }
        let deadline = ticker.now() + idleTimeout
        entry.expiry = Task { [weak self, weak connection, ticker] in
          do { try await ticker.sleepUntil(deadline) } catch { return }
          self?.entries.withLock { entries in
            guard !Task.isCancelled, let connection, entries[id]?.connection === connection, entries[id]?.users == 0
            else { return }
            entries[id] = nil
          }
        }
      }
    }
  }

  extension StoredPairing {
    /// In Automatic, changing the hosts also invalidates the direct probe result.
    fileprivate func sameRoute(as other: StoredPairing) -> Bool {
      link.id == other.link.id && link.connectionMode == other.link.connectionMode && link.port == other.link.port
        && (link.connectionMode != .automatic || link.hosts == other.link.hosts)
        && link.deviceID == other.link.deviceID && keyTag == other.keyTag
        && certificate == other.certificate && caCertificate == other.caCertificate
        && tailcat == other.tailcat
    }
  }
#endif
