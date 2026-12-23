import Foundation
import Security
import Synchronization

/// A pairing as stored: the link, the private key's tag, the device certificate, and the CA (both DER).
struct StoredPairing: Codable, Equatable {
  var link: PairedLink
  var keyTag: String
  var certificate: Data
  var caCertificate: Data
  #if !os(watchOS)
    struct TailcatAccess: Codable, Equatable {
      let privateKey: Data
      let address: String
    }
    var tailcat: TailcatAccess?
    typealias Enrollment = Task<Result<TailcatAccess, PairingError>, Never>
  #endif

  // Serialize read-modify-write across the services sharing the keychain. Never held over a network request.
  static let mutations = Mutex(Mutations())
  struct Mutations {
    #if !os(watchOS)
      // One enrollment per device key. A removed task can no longer commit its result.
      var enrolling: [String: Enrollment] = [:]
    #endif
  }
}

/// Where a device keeps its pairings, their keys, and which computer is selected: `DeviceKeychain` in the apps,
/// memory in tests that cannot reach a keychain. One pairing per computer, keyed by `link.id`.
protocol PairingStore: Sendable {
  #if !os(watchOS)
    var tailcatRoutes: TailcatRoutes { get }
  #endif
  /// Every pairing, in no particular order. A record that cannot be read is left out.
  func pairings() throws(PairingError) -> [StoredPairing]
  func pairing(_ id: PairedLink.ID) throws(PairingError) -> StoredPairing?
  /// Adds the pairing, or replaces the one with the same `link.id`.
  func save(_ pairing: StoredPairing) throws(PairingError)
  func removeRecord(_ id: PairedLink.ID) throws(PairingError)
  /// The stored selection, which may name a computer no longer paired.
  func selectedID() throws(PairingError) -> PairedLink.ID?
  /// Stores the selection; nil clears it.
  func setSelectedID(_ id: PairedLink.ID?) throws(PairingError)
  /// Creates a new P-256 private key under a fresh tag.
  func makeKey() throws(PairingError) -> (tag: String, key: SecKey)
  func privateKey(tag: String) throws(PairingError) -> SecKey
  func deleteKey(tag: String) throws(PairingError)
}

extension PairingStore {
  /// Every paired computer by name, then id.
  func sortedLinks() throws(PairingError) -> [PairedLink] {
    try sortedPairings().map(\.link)
  }

  /// The selected computer's pairing: the stored selection while it is still paired, else the first computer by
  /// name. Nil when not paired.
  func selected() throws(PairingError) -> StoredPairing? {
    if let id = try selectedID(), let pairing = try self.pairing(id) { return pairing }
    return try sortedPairings().first
  }

  private func sortedPairings() throws(PairingError) -> [StoredPairing] {
    try pairings().sorted {
      switch $0.link.computerName.localizedStandardCompare($1.link.computerName) {
      case .orderedAscending: true
      case .orderedDescending: false
      case .orderedSame: $0.link.id < $1.link.id
      }
    }
  }

  /// Makes a paired computer the selected one.
  func selectPairing(_ id: PairedLink.ID) throws(PairingError) {
    guard try pairing(id) != nil else { throw .notPaired }
    try setSelectedID(id)
  }

  /// Replaces the hosts tried for one computer.
  func replaceHosts(_ hosts: [String], for id: PairedLink.ID) throws(PairingError) {
    let hosts = PairedLink.normalized(hosts)
    guard !hosts.isEmpty else { throw .noHosts }
    try StoredPairing.mutations.withLock { _ throws(PairingError) in
      guard var pairing = try self.pairing(id) else { throw .notPaired }
      pairing.link.hosts = hosts
      try save(pairing)
    }
  }

  /// Removes one computer's pairing and its key, and the selection when it named that computer. A record that
  /// cannot be read is removed all the same.
  func forgetPairing(_ id: PairedLink.ID, matching keyTag: String? = nil) throws(PairingError) {
    try StoredPairing.mutations.withLock { _ throws(PairingError) in
      if let keyTag, try self.pairing(id)?.keyTag != keyTag { return }
      #if !os(watchOS)
        tailcatRoutes.remove(id)
      #endif
      if let pairing = try? self.pairing(id) {
        try deleteKey(tag: pairing.keyTag)
      }
      try removeRecord(id)
      if try selectedID() == id {
        try setSelectedID(nil)
      }
    }
  }

  /// The client identity and trust anchor for a stored pairing.
  func credentials(for pairing: StoredPairing) throws(PairingError) -> Credentials {
    guard
      let certificate = SecCertificateCreateWithData(nil, pairing.certificate as CFData),
      let ca = SecCertificateCreateWithData(nil, pairing.caCertificate as CFData)
    else { throw .damagedPairing }
    let key = try privateKey(tag: pairing.keyTag)
    guard let identity = SecIdentityCreate(nil, certificate, key) else { throw .damagedPairing }
    return Credentials(identity: identity, ca: ca)
  }

  /// Remembers the host a stream to one computer last opened on. A failure only loses the ordering hint.
  func recordWorkingHost(_ host: String, for id: PairedLink.ID) {
    StoredPairing.mutations.withLock { _ in
      guard var pairing = try? self.pairing(id), pairing.link.lastHost != host, pairing.link.hosts.contains(host)
      else { return }
      #if !os(watchOS)
        guard pairing.link.connectionMode != .tailcat else { return }
      #endif
      pairing.link.lastHost = host
      try? save(pairing)
    }
  }
}

/// A client identity and the CA that anchors the listener's certificate. Both are immutable Security objects,
/// which are safe to share between threads.
struct Credentials: @unchecked Sendable {
  let identity: SecIdentity
  let ca: SecCertificate
}
