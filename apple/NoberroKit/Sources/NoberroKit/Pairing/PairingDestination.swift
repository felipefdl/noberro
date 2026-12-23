import Foundation

#if !os(watchOS)
  import Tailcat
#endif

/// Resolve the route before sending a single-use token. A bootstrap forward never enters the paired route pool.
struct PairingDestination {
  let hosts: [String]
  let port: UInt16
  private(set) var tailcatPublicKey: Data?

  #if !os(watchOS)
    private var bootstrap: StoredPairing.TailcatAccess?
    private var connection: TailcatRoutes.Connection?
    var session: URLSession? { connection?.session }

    func permanentAccess(from response: PairResponse) throws(PairingError) -> StoredPairing.TailcatAccess? {
      guard let bootstrap else { return nil }
      guard let address = response.tailcatAddress, address != bootstrap.address,
        (try? TailcatClient.validate(address)) != nil
      else { throw .invalidResponse }
      return .init(privateKey: bootstrap.privateKey, address: address)
    }
  #else
    var session: URLSession? { nil }
  #endif

  init(
    offer: PairingOffer, platform: DevicePlatform, trust: TrustRequirement,
    store: any PairingStore, requester: any HostRequester
  ) async throws(PairingError) {
    #if !os(watchOS)
      if platform == .ios, let invitation = offer.tailcatInvitation {
        guard let identity = try? TailcatClient.makeIdentity() else { throw .keyCreation("Tailcat") }
        let access = StoredPairing.TailcatAccess(privateKey: identity.privateKey, address: invitation)
        bootstrap = access
        tailcatPublicKey = identity.publicKey
        if let host = try await DirectProbe.host(
          hosts: offer.hosts, port: offer.port, trust: trust, requester: requester)
        {
          self.hosts = [host]
          port = offer.port
        } else {
          do {
            let tunnel = try await store.tailcatRoutes.openBootstrap(access, port: offer.port)
            connection = tunnel
            self.hosts = ["127.0.0.1"]
            port = tunnel.forward.port
          } catch {
            if Task.isCancelled || error is CancellationError { throw .cancelled }
            throw .unreachable("Can't reach the computer through Tailcat. Check the connection and try again.")
          }
        }
        return
      }
    #endif
    hosts = offer.hosts
    port = offer.port
  }
}
