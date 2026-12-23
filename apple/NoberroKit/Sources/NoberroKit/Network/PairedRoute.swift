import Foundation

/// A resolved destination, kept alive for the entire HTTP request or talk stream.
struct PairedRoute: Sendable {
  let hosts: [String]
  let port: UInt16
  let credentials: Credentials
  var kind: ConnectionRoute { session == nil ? .direct : .tailcat }
  #if !os(watchOS)
    private let lease: TailcatRoutes.Lease?
    var session: URLSession? { lease?.session }
  #else
    var session: URLSession? { nil }
  #endif

  init(
    _ pairing: StoredPairing, store: any PairingStore, requester: any HostRequester = URLSessionHostRequester(),
    forStream: Bool = false
  ) async throws(PairingError) {
    guard !Task.isCancelled else { throw .cancelled }
    credentials = try store.credentials(for: pairing)
    #if !os(watchOS)
      switch pairing.link.connectionMode {
      case .direct:
        lease = nil
      case .automatic:
        switch try await store.tailcatRoutes.automatic(
          pairing, in: store, credentials: credentials, requester: requester, forStream: forStream)
        {
        case .direct(let host):
          lease = nil
          hosts = [host]
          port = pairing.link.port
          return
        case .tailcat(let forward):
          lease = forward
        }
      case .tailcat:
        lease = try await store.tailcatRoutes.acquire(pairing, in: store)
      }
      if let lease {
        guard !Task.isCancelled else { throw .cancelled }
        hosts = ["127.0.0.1"]
        port = lease.port
        return
      }
    #endif
    hosts = pairing.link.orderedHosts
    port = pairing.link.port
  }

  func invalidate() {
    #if !os(watchOS)
      lease?.invalidate()
    #endif
  }

  func clearMiss() {
    #if !os(watchOS)
      lease?.clearMiss()
    #endif
  }
}

extension StoredPairing {
  func send(
    method: String, path: String, body: Data?, store: any PairingStore,
    requester: any HostRequester, localNetwork: LocalNetworkAccess
  ) async throws(PairingError) -> Data {
    let route = try await PairedRoute(self, store: store, requester: requester)
    defer { withExtendedLifetime(route) {} }
    guard !Task.isCancelled else { throw .cancelled }
    do {
      let (data, _) = try await HTTPExchange.send(
        method: method, path: path, body: body, hosts: route.hosts, port: route.port,
        trust: .anchored(route.credentials), requester: requester, session: route.session, localNetwork: localNetwork)
      return data
    } catch {
      // Don't replay a write. Only the next request should open a fresh route.
      switch error {
      case .unreachable, .untrustedComputer, .localNetworkDenied, .rejected(status: 401, message: _):
        route.invalidate()
      default: route.clearMiss()
      }
      throw error
    }
  }
}
