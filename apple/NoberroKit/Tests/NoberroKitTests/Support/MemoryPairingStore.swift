import Foundation
import Security
import Synchronization

@testable import NoberroKit

/// A pairing store in memory with software keys, for tests that cannot reach the data protection keychain.
final class MemoryPairingStore: PairingStore {
  private let state = Mutex(State())
  private let fixedKey: Data?
  let tailcatRoutes: TailcatRoutes

  private struct State {
    var pairings: [PairedLink.ID: StoredPairing] = [:]
    var selected: PairedLink.ID?
    /// Private keys as their external representation; SecKey is not Sendable.
    var keys: [String: Data] = [:]
  }

  /// - Parameter fixedKey: The key every new tag gets (an X9.63 P-256 private key), such as `PairingFixture.key`;
  ///   nil makes a fresh key each time.
  init(fixedKey: Data? = nil, tailcatRoutes: TailcatRoutes = TailcatRoutes()) {
    self.tailcatRoutes = tailcatRoutes
    self.fixedKey = fixedKey
  }

  /// The tags of keys made and not deleted.
  var keyTags: Set<String> { state.withLock { Set($0.keys.keys) } }

  func pairings() throws(PairingError) -> [StoredPairing] { state.withLock { Array($0.pairings.values) } }
  func pairing(_ id: PairedLink.ID) throws(PairingError) -> StoredPairing? { state.withLock { $0.pairings[id] } }
  func removeRecord(_ id: PairedLink.ID) throws(PairingError) { state.withLock { $0.pairings[id] = nil } }
  func selectedID() throws(PairingError) -> PairedLink.ID? { state.withLock { $0.selected } }
  func setSelectedID(_ id: PairedLink.ID?) throws(PairingError) { state.withLock { $0.selected = id } }

  func save(_ pairing: StoredPairing) throws(PairingError) {
    state.withLock { $0.pairings[pairing.link.id] = pairing }
  }

  func makeKey() throws(PairingError) -> (tag: String, key: SecKey) {
    let data: Data
    if let fixedKey {
      data = fixedKey
    } else {
      let attributes: [CFString: Any] = [kSecAttrKeyType: kSecAttrKeyTypeECSECPrimeRandom, kSecAttrKeySizeInBits: 256]
      guard
        let key = SecKeyCreateRandomKey(attributes as CFDictionary, nil),
        let external = SecKeyCopyExternalRepresentation(key, nil) as Data?
      else { throw .keyCreation("software key") }
      data = external
    }
    let tag = UUID().uuidString
    state.withLock { $0.keys[tag] = data }
    return (tag, try privateKey(tag: tag))
  }

  func privateKey(tag: String) throws(PairingError) -> SecKey {
    let attributes: [CFString: Any] = [
      kSecAttrKeyType: kSecAttrKeyTypeECSECPrimeRandom, kSecAttrKeyClass: kSecAttrKeyClassPrivate,
    ]
    guard
      let data = state.withLock({ $0.keys[tag] }),
      let key = SecKeyCreateWithData(data as CFData, attributes as CFDictionary, nil)
    else { throw .damagedPairing }
    return key
  }

  func deleteKey(tag: String) throws(PairingError) { state.withLock { _ = $0.keys.removeValue(forKey: tag) } }

  /// Another store holding the same pairings and keys, to act as this device after it unpaired.
  func copy() -> MemoryPairingStore {
    let copy = MemoryPairingStore(fixedKey: fixedKey)
    let current = state.withLock { $0 }
    copy.state.withLock { $0 = current }
    return copy
  }
}
