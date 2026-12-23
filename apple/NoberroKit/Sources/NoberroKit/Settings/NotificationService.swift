import Foundation

/// The computer can send alerts, and this pairing has registered a device token, respectively.
public struct NotificationStatus: Decodable, Equatable, Sendable {
  public let available: Bool
  public let enabled: Bool

  public init(available: Bool, enabled: Bool) {
    self.available = available
    self.enabled = enabled
  }
}

/// A token belongs to a particular pairing, not the selected computer or even a new pairing with the same CA.
public struct NotificationService: Sendable {
  private let store: any PairingStore
  private let requester: any HostRequester

  public init(keychain: DeviceKeychain = DeviceKeychain()) {
    self.init(store: keychain)
  }

  init(store: any PairingStore, requester: any HostRequester = URLSessionHostRequester()) {
    self.store = store
    self.requester = requester
  }

  public func status(for computer: PairedLink) async throws(PairingError) -> NotificationStatus {
    try await send("GET", body: nil, to: computer)
  }

  public func setToken(_ token: Data?, for computer: PairedLink) async throws(PairingError) -> NotificationStatus {
    let hex = token?.map { String(format: "%02x", $0) }.joined()
    // A dictionary encodes nil as an explicit JSON null. An omitted field is not a request to unsubscribe.
    guard let body = try? JSONEncoder().encode(["token": hex]) else { throw .invalidResponse }
    return try await send("POST", body: body, to: computer)
  }

  private func send(_ method: String, body: Data?, to computer: PairedLink) async throws(PairingError)
    -> NotificationStatus
  {
    guard let pairing = try store.pairing(computer.id), pairing.link.deviceID == computer.deviceID else {
      throw .notPaired
    }
    let data = try await pairing.send(
      method: method, path: "/v1/notifications", body: body, store: store,
      requester: requester, localNetwork: .live)
    guard let status = try? JSONDecoder().decode(NotificationStatus.self, from: data) else {
      throw .invalidResponse
    }
    return status
  }
}
