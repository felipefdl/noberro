import Foundation
import Security

#if !os(watchOS)
  import Tailcat
#endif

/// Which platform a device pairs as.
public enum DevicePlatform: String, Sendable, Codable {
  case ios
  case watchos

  /// The platform this code runs on.
  public static var current: DevicePlatform {
    #if os(watchOS)
      .watchos
    #else
      .ios
    #endif
  }
}

/// Why pairing, or a request that needs the pairing, failed.
public enum PairingError: Error, Equatable, LocalizedError {
  /// This device is not paired.
  case notPaired
  /// The pairing in the keychain cannot be read or no longer matches its key.
  case damagedPairing
  /// A host list with no usable host.
  case noHosts
  /// The listener did not present the CA the offer names.
  case untrustedComputer
  /// The computer answered with an error status.
  case rejected(status: Int, message: String?)
  /// A paired request named a route that changed or is not available.
  case routeConflict(String, message: String?)
  /// The computer's answer was not what the protocol says.
  case invalidResponse
  /// None of the hosts could be reached.
  case unreachable(String)
  /// Local network privacy keeps this app from reaching the computer: the person denied access, or did not answer
  /// the system's alert.
  case localNetworkDenied
  /// The task waiting for the answer was cancelled.
  case cancelled
  case keyCreation(String)
  case keychain(OSStatus)

  public var errorDescription: String? {
    switch self {
    case .notPaired: "This device is not paired with a computer."
    case .damagedPairing: "The pairing on this device is damaged. Pair again."
    case .noHosts: "Enter at least one address."
    case .untrustedComputer: "The computer did not prove it is the one in the pairing code."
    case .rejected(403, _): "The pairing code has expired or was already used. Make a new one."
    case .rejected(401, _): "The computer no longer knows this device. Pair again."
    case .rejected(_, let message): message ?? "The computer refused the request."
    case .routeConflict(_, let message): message ?? "The assistant changed or is unavailable."
    case .invalidResponse: "The computer answered in a way this app does not understand."
    case .unreachable(let message): message
    case .localNetworkDenied: Self.localNetworkHelp
    case .keyCreation(let message): "Could not create this device's key: \(message)"
    case .keychain(let status): "The keychain failed (\(status))."
    case .cancelled: "Cancelled."
    }
  }

  /// Where a person turns local network access back on.
  static let localNetworkHelp =
    "Noberro doesn't have local network access. Turn it on in Settings, Privacy & Security, Local Network."
}

/// Pairing with a computer, handing an offer to a companion device, and unpairing.
public struct PairingService: Sendable {
  private let store: any PairingStore
  private let localNetwork: LocalNetworkAccess
  private let requester: any HostRequester

  public init(keychain: DeviceKeychain = DeviceKeychain()) {
    self.init(store: keychain)
  }

  init(
    store: any PairingStore, localNetwork: LocalNetworkAccess = .live,
    requester: any HostRequester = URLSessionHostRequester()
  ) {
    self.store = store
    self.localNetwork = localNetwork
    self.requester = requester
  }

  /// Adds the computer in the offer and selects it. An earlier pairing with the same computer is replaced once the
  /// new one is stored, and its key deleted. Other computers are untouched.
  ///
  /// On a first run the system asks the person for local network access at the first request; pairing waits for
  /// the answer and goes on as soon as access is allowed. The offer is not spent by a request that was held back.
  ///
  /// - Parameters:
  ///   - offer: A parsed pairing offer.
  ///   - deviceName: The name the computer shows for this device, such as "Jordan's iPhone".
  ///   - platform: The platform this device pairs as.
  ///   - waitingForLocalNetwork: Called when pairing starts waiting for the person to allow local network access.
  @discardableResult
  public func pair(
    with offer: PairingOffer, deviceName: String, platform: DevicePlatform = .current,
    waitingForLocalNetwork: @escaping @Sendable () async -> Void = {}
  ) async throws(PairingError) -> PairedLink {
    let (tag, key) = try store.makeKey()
    do {
      let link = try await register(
        key: key, tag: tag, offer: offer, deviceName: deviceName, platform: platform,
        waiting: waitingForLocalNetwork)
      return link
    } catch {
      try? store.deleteKey(tag: tag)
      throw error
    }
  }

  private func register(
    key: SecKey, tag: String, offer: PairingOffer, deviceName: String, platform: DevicePlatform,
    waiting: @escaping @Sendable () async -> Void
  ) async throws(PairingError) -> PairedLink {
    guard let publicKey = key.uncompressedPublicKey else { throw .keyCreation("the public key cannot be exported") }
    let trust = TrustRequirement.pinned(caFingerprint: offer.caFingerprint)
    let destination = try await PairingDestination(
      offer: offer, platform: platform, trust: trust, store: store, requester: requester)
    defer { withExtendedLifetime(destination) {} }
    let body = PairRequest(
      token: offer.token, name: deviceName, platform: platform.rawValue, publicKey: publicKey.base64EncodedString(),
      tailcatPublicKey: destination.tailcatPublicKey)
    guard !Task.isCancelled else { throw .cancelled }
    let (data, host) = try await HTTPExchange.send(
      method: "POST", path: "/v1/pair", body: try PairRequest.encode(body),
      hosts: destination.hosts, port: destination.port, trust: trust, requester: requester,
      session: destination.session,
      localNetwork: localNetwork, waiting: destination.tailcatPublicKey == nil ? waiting : nil)
    let response = try PairResponse.validate(data, fingerprint: offer.caFingerprint)

    let link = PairedLink(
      id: PairedLink.id(caFingerprint: offer.caFingerprint),
      computerName: response.server.isEmpty ? offer.computerName : response.server,
      hosts: offer.hosts, port: offer.port, deviceID: response.deviceID)
    var pairing = StoredPairing(
      link: link, keyTag: tag, certificate: response.certificate, caCertificate: response.ca)
    if destination.session == nil { pairing.link.lastHost = host }
    #if !os(watchOS)
      pairing.tailcat = try destination.permanentAccess(from: response)
    #endif
    // The certificate must belong to the key this device just made.
    _ = try store.credentials(for: pairing)

    try StoredPairing.mutations.withLock { _ throws(PairingError) in
      guard !Task.isCancelled else { throw .cancelled }
      let previous = try? store.pairing(link.id)
      #if !os(watchOS)
        if pairing.tailcat != nil {
          // Keep an explicit choice, including Direct selected while this registration was in flight.
          pairing.link.connectionMode = previous?.link.mode ?? .automatic
        }
      #endif
      try store.save(pairing)
      #if !os(watchOS)
        store.tailcatRoutes.remove(link.id)
      #endif
      // Past this point the pairing is stored and its key must stay, so nothing below throws. A failed selection only
      // leaves the selection where it was.
      if let previous, previous.keyTag != tag {
        try? store.deleteKey(tag: previous.keyTag)
      }
      try? store.setSelectedID(link.id)
    }
    return pairing.link
  }

  #if !os(watchOS)
    /// Only the first switch away from Direct on a direct-only pairing needs a connection.
    public func setConnectionMode(_ mode: ConnectionMode, for id: PairedLink.ID) async throws(PairingError) {
      var cancelled: StoredPairing.Enrollment?
      defer { cancelled?.cancel() }
      let pending = try StoredPairing.mutations.withLock {
        state throws(PairingError) -> (String, StoredPairing.Enrollment)? in
        guard var pairing = try store.pairing(id) else { throw .notPaired }
        if mode == .direct {
          cancelled = state.enrolling.removeValue(forKey: pairing.keyTag)
        } else {
          guard !Task.isCancelled else { throw .cancelled }
          if let access = pairing.tailcat {
            guard access.privateKey.count == 32, (try? TailcatClient.validate(access.address)) != nil else {
              throw .damagedPairing
            }
          } else {
            guard pairing.link.connectionMode == .direct else { throw .damagedPairing }
            guard state.enrolling[pairing.keyTag] == nil else { throw .cancelled }
            let task = StoredPairing.Enrollment { [pairing] in
              do throws(PairingError) {
                return .success(try await enroll(pairing))
              } catch {
                return .failure(error)
              }
            }
            state.enrolling[pairing.keyTag] = task
            return (pairing.keyTag, task)
          }
        }
        if pairing.link.mode != mode {
          pairing.link.connectionMode = mode
          try store.save(pairing)
          store.tailcatRoutes.remove(id)
        }
        return nil
      }
      guard let (keyTag, task) = pending else { return }
      let result = await withTaskCancellationHandler {
        await task.value
      } onCancel: {
        task.cancel()
      }
      try StoredPairing.mutations.withLock { state throws(PairingError) in
        guard state.enrolling[keyTag] == task else { throw .cancelled }
        state.enrolling[keyTag] = nil
        guard !Task.isCancelled else { throw .cancelled }
        guard var current = try store.pairing(id) else { throw .notPaired }
        guard current.keyTag == keyTag else { throw .cancelled }
        current.tailcat = try result.get()
        current.link.connectionMode = mode
        try store.save(current)
        store.tailcatRoutes.remove(id)
      }
    }

    private func enroll(_ pairing: StoredPairing) async throws(PairingError) -> StoredPairing.TailcatAccess {
      guard let identity = try? TailcatClient.makeIdentity() else { throw .keyCreation("Tailcat") }
      guard let body = try? JSONEncoder().encode(["public_key": identity.publicKey]) else { throw .invalidResponse }
      let data: Data
      do {
        data = try await pairing.send(
          method: "PUT", path: "/v1/tailcat", body: body, store: store,
          requester: requester, localNetwork: localNetwork)
      } catch .rejected(let status, _) {
        let message =
          switch status {
          case 404: "Update Noberro on the computer to use Tailcat."
          case 409: "Check that Tailcat is on at the computer and try again."
          case 503: "Tailcat is unavailable on the computer. Try again later."
          default: "The computer refused Tailcat setup."
          }
        throw .rejected(status: status, message: message)
      } catch .unreachable {
        throw .unreachable("Connect to the computer over the local network or VPN to set up Tailcat.")
      }
      struct Reply: Decodable { let address: String }
      guard let reply = try? JSONDecoder().decode(Reply.self, from: data),
        (try? TailcatClient.validate(reply.address)) != nil
      else { throw .invalidResponse }
      return .init(privateKey: identity.privateKey, address: reply.address)
    }
  #endif

  /// Every paired computer by name, for a companion device choosing one.
  func pairedComputers() throws(PairingError) -> [PairedLink] {
    try store.sortedLinks()
  }

  /// Asks one paired computer for a new pairing offer for a companion device with no camera.
  public func companionOfferURI(for id: PairedLink.ID) async throws(PairingError) -> String {
    guard let pairing = try store.pairing(id) else { throw .notPaired }
    let data = try await pairing.send(
      method: "POST", path: "/v1/pairings", body: nil, store: store,
      requester: requester, localNetwork: localNetwork)
    guard
      let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
      let uri = object["uri"] as? String
    else { throw .invalidResponse }
    return uri
  }

  /// A computer without a picker returns 404, distinct from a computer with no assistants configured.
  public func profiles(on id: PairedLink.ID) async throws(PairingError) -> AssistantProfiles? {
    do {
      return try await profileRequest(on: id, choice: nil)
    } catch .rejected(status: 404, message: _) {
      return nil
    }
  }

  public func selectProfile(_ profile: String, on id: PairedLink.ID) async throws(PairingError) -> AssistantProfiles {
    try await profileRequest(on: id, choice: ProfileChoice(profile: profile))
  }

  private func profileRequest(on id: PairedLink.ID, choice: ProfileChoice?) async throws(PairingError)
    -> AssistantProfiles
  {
    guard let pairing = try store.pairing(id) else { throw .notPaired }
    let body: Data?
    do {
      body = try choice.map { try JSONEncoder().encode($0) }
    } catch {
      throw .invalidResponse
    }
    let data = try await pairing.send(
      method: choice == nil ? "GET" : "PUT", path: choice == nil ? "/v1/profiles" : "/v1/profile",
      body: body, store: store, requester: requester, localNetwork: localNetwork)
    guard let list = try? JSONDecoder().decode(AssistantProfiles.self, from: data),
      list.profiles.isEmpty ? list.active == nil : list.profiles.contains(where: { $0.id == list.active }),
      choice == nil || choice?.profile == list.active
    else { throw .invalidResponse }
    return list
  }

  /// Reads the selected assistant before a voice-only client offers its buttons.
  public func assistant(on id: PairedLink.ID) async throws(PairingError) -> AssistantRoute {
    guard let pairing = try store.pairing(id) else { throw .notPaired }
    let data = try await pairing.send(
      method: "GET", path: "/v1/route", body: nil, store: store, requester: requester, localNetwork: localNetwork)
    guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw .invalidResponse }
    switch object["state"] as? String {
    case "available":
      guard let route = AssistantRoute.available(in: object) else { throw .invalidResponse }
      return route
    case "no_assistant": return .noAssistant
    case "unavailable": return .unavailable
    default: throw .invalidResponse
    }
  }

  /// Unpairs this device at one computer, then removes that pairing here. A computer that no longer knows this
  /// device counts as unpaired.
  public func unpair(_ id: PairedLink.ID) async throws(PairingError) {
    guard let pairing = try store.pairing(id) else { throw .notPaired }
    do {
      _ = try await pairing.send(
        method: "DELETE", path: "/v1/device", body: nil, store: store,
        requester: requester, localNetwork: localNetwork)
    } catch .rejected(status: 401, message: _) {
      // Already removed at the computer.
    }
    try store.forgetPairing(id, matching: pairing.keyTag)
  }
}

struct PairRequest: Encodable {
  let token: String
  let name: String
  let platform: String
  let publicKey: String
  var tailcatPublicKey: Data?

  enum CodingKeys: String, CodingKey {
    case token, name, platform
    case publicKey = "public_key"
    case tailcatPublicKey = "tailcat_public_key"
  }

  static func encode(_ request: PairRequest) throws(PairingError) -> Data {
    do {
      return try JSONEncoder().encode(request)
    } catch {
      throw .invalidResponse
    }
  }
}

struct PairResponse: Equatable {
  let deviceID: String
  let certificate: Data
  let ca: Data
  let server: String
  let tailcatAddress: String?

  /// Decodes the `/v1/pair` answer and checks that its CA is the one the offer named.
  static func validate(_ data: Data, fingerprint: Data) throws(PairingError) -> PairResponse {
    guard
      let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
      let deviceID = object["device_id"] as? String, !deviceID.isEmpty,
      let certificate = (object["certificate"] as? String).flatMap({ Data(base64Encoded: $0) }),
      let ca = (object["ca"] as? String).flatMap({ Data(base64Encoded: $0) }),
      let server = object["server"] as? String
    else { throw .invalidResponse }
    guard sha256(ca) == fingerprint else { throw .untrustedComputer }
    guard SecCertificateCreateWithData(nil, certificate as CFData) != nil else { throw .invalidResponse }
    return PairResponse(
      deviceID: deviceID, certificate: certificate, ca: ca, server: server,
      tailcatAddress: object["tailcat_address"] as? String)
  }
}

/// One request to one host: URLSession in the apps, a script in tests.
protocol HostRequester: Sendable {
  func send(
    _ request: URLRequest, trust: TrustRequirement, session: URLSession?
  ) async throws(HostRequestError) -> (Data, URLResponse)
}

enum HostRequestError: Error {
  /// The listener failed trust evaluation.
  case untrusted
  /// The request failed with URLSession's error.
  case failed(any Error)
}

/// The Tailcat route owns its session. Each direct host attempt gets a session of its own.
struct URLSessionHostRequester: HostRequester {
  func send(
    _ request: URLRequest, trust: TrustRequirement, session sharedSession: URLSession?
  ) async throws(HostRequestError) -> (Data, URLResponse) {
    let session = sharedSession ?? URLSession(configuration: .noberro(requestTimeout: HTTPExchange.requestTimeout))
    defer {
      if sharedSession == nil { session.finishTasksAndInvalidate() }
    }
    let delegate = TLSTaskDelegate(trust)
    do {
      return try await session.data(for: request, delegate: delegate)
    } catch {
      throw delegate.rejectedServer ? .untrusted : .failed(error)
    }
  }
}

/// One JSON request to the listener, tried on each host in order until one answers.
enum HTTPExchange {
  static let requestTimeout: TimeInterval = 10

  /// Returns the response body and the host that answered. An error status from a reachable computer is final.
  ///
  /// A host local network privacy held back fails as `.localNetworkDenied`, ahead of an unreachable one: it is the
  /// address that would have answered. With `waiting`, the held-back hosts are tried again while the person answers
  /// the system's alert, and `waiting` is called as that wait begins.
  static func send(
    method: String, path: String, body: Data?, hosts: [String], port: UInt16, trust: TrustRequirement,
    requester: any HostRequester = URLSessionHostRequester(), session: URLSession? = nil,
    localNetwork: LocalNetworkAccess, waiting: (@Sendable () async -> Void)? = nil
  ) async throws(PairingError) -> (Data, String) {
    let exchange = Exchange(
      requester: requester, method: method, path: path, body: body, port: port, trust: trust,
      session: session, localNetwork: localNetwork)
    switch try await exchange.attempt(hosts) {
    case .answered(let data, let host):
      return (data, host)
    case .failed(let failure, let heldBack):
      guard session == nil, let waiting, failure == .localNetworkDenied else { throw failure }
      return try await localNetwork.waitForAccess(waiting: waiting) {
        () async throws(PairingError) -> (Data, String)? in
        switch try await exchange.attempt(heldBack) {
        case .answered(let data, let host): (data, host)
        case .failed(.localNetworkDenied, _): nil
        case .failed(let failure, _): throw failure
        }
      }
    }
  }

  private enum Outcome {
    case answered(Data, host: String)
    /// No host answered: the failure to report, and the hosts local network privacy held back.
    case failed(PairingError, heldBack: [String])
  }

  private struct Exchange {
    let requester: any HostRequester
    let method: String
    let path: String
    let body: Data?
    let port: UInt16
    let trust: TrustRequirement
    let session: URLSession?
    let localNetwork: LocalNetworkAccess

    func attempt(_ hosts: [String]) async throws(PairingError) -> Outcome {
      var failure = PairingError.unreachable("No address of the computer answered.")
      var heldBack: [String] = []
      for host in hosts {
        guard let url = PairedLink.url(host: host, port: port, path: path) else { continue }
        var request = URLRequest(url: url)
        request.httpMethod = method
        if let body {
          request.httpBody = body
          request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        let data: Data
        let response: URLResponse
        do {
          (data, response) = try await requester.send(request, trust: trust, session: session)
        } catch {
          if Task.isCancelled { throw .cancelled }
          // Another host may still be the computer. A host that failed trust is the failure to report otherwise,
          // then one that was held back.
          switch error {
          case .untrusted:
            failure = .untrustedComputer
          case .failed(let error):
            if await localNetwork.isHeldBack(error) {
              heldBack.append(host)
              if failure != .untrustedComputer { failure = .localNetworkDenied }
            } else if failure != .untrustedComputer, failure != .localNetworkDenied {
              failure = .unreachable(error.localizedDescription)
            }
          }
          continue
        }
        guard let http = response as? HTTPURLResponse else { throw .invalidResponse }
        guard (200..<300).contains(http.statusCode) else {
          if http.statusCode == 409, let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let code = object["code"] as? String
          {
            throw .routeConflict(code, message: object["error"] as? String)
          }
          throw .rejected(status: http.statusCode, message: HTTPExchange.errorMessage(data))
        }
        #if !os(watchOS)
          if path == "/v1/tailcat", http.statusCode != 200 { throw .invalidResponse }
        #endif
        return .answered(data, host: host)
      }
      return .failed(failure, heldBack: heldBack)
    }
  }

  static func errorMessage(_ data: Data) -> String? {
    (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["error"] as? String
  }
}
