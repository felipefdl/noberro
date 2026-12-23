import CryptoKit
import Foundation
import Security

/// The device's pairings in the keychain: for each computer its link, the device's private key and certificate, and
/// the computer's CA; and which computer is selected.
///
/// Every item is readable after first unlock and never leaves this device, so a locked phone on CarPlay still
/// connects. Private keys live in the Secure Enclave when the device has one. Each computer is one generic password
/// in `service` whose account is the link's id; the selection is an item of its own in a sibling service, so listing
/// the computers never sees it.
public struct DeviceKeychain: PairingStore {
  private let service: String
  private static let standard = DeviceKeychain(service: "git.felipefdl.noberro.pairing")
  #if !os(watchOS)
    let tailcatRoutes: TailcatRoutes
  #endif

  /// The keychain of this app's pairings.
  public init() {
    self = Self.standard
  }

  init(service: String) {
    self.service = service
    #if !os(watchOS)
      tailcatRoutes = TailcatRoutes()
    #endif
  }

  /// Every paired computer, by name, then id. Empty when not paired.
  public func links() throws(PairingError) -> [PairedLink] {
    try sortedLinks()
  }

  /// One paired computer, or nil when it is not paired.
  public func link(_ id: PairedLink.ID) throws(PairingError) -> PairedLink? {
    try pairing(id)?.link
  }

  /// The computer last used: the stored selection while it is still paired, else the first of `links()`.
  public func selectedLink() throws(PairingError) -> PairedLink? {
    try selected()?.link
  }

  /// Makes a computer the selected one. `.notPaired` when it is not paired.
  public func select(_ id: PairedLink.ID) throws(PairingError) {
    try selectPairing(id)
  }

  /// Replaces the hosts tried for one computer, for example to add a VPN address.
  public func setHosts(_ hosts: [String], for id: PairedLink.ID) throws(PairingError) {
    try replaceHosts(hosts, for: id)
  }

  /// Removes one pairing (record and key) from this device without telling the computer.
  public func forget(_ id: PairedLink.ID) throws(PairingError) {
    try forgetPairing(id)
  }

  // MARK: Pairing records

  func pairings() throws(PairingError) -> [StoredPairing] {
    var query = recordQuery()
    query[kSecReturnAttributes] = true
    query[kSecReturnData] = true
    query[kSecMatchLimit] = kSecMatchLimitAll
    var result: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &result)
    if status == errSecItemNotFound { return [] }
    guard status == errSecSuccess, let items = result as? [[String: Any]] else { throw .keychain(status) }
    // A record that does not decode is skipped, so it does not hide every other computer.
    return items.compactMap { item in
      (item[kSecValueData as String] as? Data).flatMap { try? JSONDecoder().decode(StoredPairing.self, from: $0) }
    }
  }

  func pairing(_ id: PairedLink.ID) throws(PairingError) -> StoredPairing? {
    guard let data = try readData(recordQuery(id)) else { return nil }
    do {
      return try JSONDecoder().decode(StoredPairing.self, from: data)
    } catch {
      throw .damagedPairing
    }
  }

  func save(_ pairing: StoredPairing) throws(PairingError) {
    let data: Data
    do {
      data = try JSONEncoder().encode(pairing)
    } catch {
      throw .damagedPairing
    }
    try write(data, to: recordQuery(pairing.link.id))
  }

  func removeRecord(_ id: PairedLink.ID) throws(PairingError) {
    try delete(recordQuery(id))
  }

  func selectedID() throws(PairingError) -> PairedLink.ID? {
    try readData(selectionQuery()).map { String(decoding: $0, as: UTF8.self) }
  }

  func setSelectedID(_ id: PairedLink.ID?) throws(PairingError) {
    if let id {
      try write(Data(id.utf8), to: selectionQuery())
    } else {
      try delete(selectionQuery())
    }
  }

  /// Every computer's record, or one computer's when `id` is given.
  private func recordQuery(_ id: PairedLink.ID? = nil) -> [CFString: Any] {
    var query: [CFString: Any] = [
      kSecClass: kSecClassGenericPassword,
      kSecAttrService: service,
      kSecUseDataProtectionKeychain: true,
    ]
    if let id { query[kSecAttrAccount] = id }
    return query
  }

  private func selectionQuery() -> [CFString: Any] {
    [
      kSecClass: kSecClassGenericPassword,
      kSecAttrService: "\(service).selection",
      kSecAttrAccount: "selected",
      kSecUseDataProtectionKeychain: true,
    ]
  }

  /// The data of the one item `query` names, or nil when there is none.
  private func readData(_ query: [CFString: Any]) throws(PairingError) -> Data? {
    var query = query
    query[kSecReturnData] = true
    query[kSecMatchLimit] = kSecMatchLimitOne
    var result: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &result)
    if status == errSecItemNotFound { return nil }
    guard status == errSecSuccess, let data = result as? Data else { throw .keychain(status) }
    return data
  }

  /// Updates the item `query` names, or adds it.
  private func write(_ data: Data, to query: [CFString: Any]) throws(PairingError) {
    let update = [kSecValueData: data] as CFDictionary
    var status = SecItemUpdate(query as CFDictionary, update)
    if status == errSecItemNotFound {
      var add = query
      add[kSecValueData] = data
      add[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
      status = SecItemAdd(add as CFDictionary, nil)
    }
    guard status == errSecSuccess else { throw .keychain(status) }
  }

  private func delete(_ query: [CFString: Any]) throws(PairingError) {
    let status = SecItemDelete(query as CFDictionary)
    guard status == errSecSuccess || status == errSecItemNotFound else { throw .keychain(status) }
  }

  // MARK: Keys

  /// Creates a new P-256 key under a fresh tag: in the Secure Enclave when there is one, else in the keychain.
  func makeKey() throws(PairingError) -> (tag: String, key: SecKey) {
    let tag = "\(service).key.\(UUID().uuidString)"
    let enclave = SecureEnclave.isAvailable
    var error: Unmanaged<CFError>?
    guard
      let access = SecAccessControlCreateWithFlags(
        nil, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, enclave ? .privateKeyUsage : [], &error)
    else { throw .keyCreation(Self.describe(error)) }
    var attributes: [CFString: Any] = [
      kSecAttrKeyType: kSecAttrKeyTypeECSECPrimeRandom,
      kSecAttrKeySizeInBits: 256,
      kSecUseDataProtectionKeychain: true,
      kSecPrivateKeyAttrs: [
        kSecAttrIsPermanent: true,
        kSecAttrApplicationTag: Data(tag.utf8),
        kSecAttrAccessControl: access,
      ] as [CFString: Any],
    ]
    if enclave {
      attributes[kSecAttrTokenID] = kSecAttrTokenIDSecureEnclave
    }
    guard let key = SecKeyCreateRandomKey(attributes as CFDictionary, &error) else {
      throw .keyCreation(Self.describe(error))
    }
    return (tag, key)
  }

  func privateKey(tag: String) throws(PairingError) -> SecKey {
    var query = keyQuery(tag: tag)
    query[kSecReturnRef] = true
    var result: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &result)
    guard status == errSecSuccess, let result, CFGetTypeID(result) == SecKeyGetTypeID() else {
      throw status == errSecItemNotFound ? .damagedPairing : .keychain(status)
    }
    // The type ID check above makes this cast exact.
    return unsafeDowncast(result, to: SecKey.self)
  }

  func deleteKey(tag: String) throws(PairingError) {
    let status = SecItemDelete(keyQuery(tag: tag) as CFDictionary)
    guard status == errSecSuccess || status == errSecItemNotFound else { throw .keychain(status) }
  }

  private func keyQuery(tag: String) -> [CFString: Any] {
    [
      kSecClass: kSecClassKey,
      kSecAttrKeyClass: kSecAttrKeyClassPrivate,
      kSecAttrApplicationTag: Data(tag.utf8),
      kSecUseDataProtectionKeychain: true,
    ]
  }

  private static func describe(_ error: Unmanaged<CFError>?) -> String {
    error.map { $0.takeRetainedValue().localizedDescription } ?? "unknown error"
  }
}

extension SecKey {
  /// The public key as the 65-byte uncompressed point (`04 || X || Y`).
  var uncompressedPublicKey: Data? {
    guard let publicKey = SecKeyCopyPublicKey(self) else { return nil }
    let data = SecKeyCopyExternalRepresentation(publicKey, nil) as Data?
    return data.flatMap { $0.count == 65 && $0.first == 0x04 ? $0 : nil }
  }
}
