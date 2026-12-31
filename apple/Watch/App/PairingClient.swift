import NoberroKit
import WatchConnectivity
import WatchKit

/// The pairing steps the watch takes, and the speaking speed it reads and saves (`SpeedClient`), so the model can
/// be tested without a phone, a computer, or a keychain.
@MainActor
protocol PairingClient: SpeedClient, AssistantClient {
  /// The paired computers and the selection.
  func computers() throws -> ComputerList
  /// Makes a paired computer the selected one.
  func select(_ id: PairedLink.ID) throws
  /// Asks the iPhone which computers it is paired with.
  func requestPhoneComputers() async throws -> [CompanionComputer]
  /// Asks the iPhone for a pairing offer from one of its computers.
  func requestOfferURI(for computer: PairedLink.ID) async throws -> String
  /// Pairs with the computer in the offer using the watch's own key, adding it and selecting it.
  func pair(with offer: PairingOffer) async throws -> PairedLink
  /// Unpairs at the computer, then forgets the pairing here.
  func unpair(_ id: PairedLink.ID) async throws
  /// Forgets the pairing on this watch only.
  func forget(_ id: PairedLink.ID) throws
  /// Whether the paired iPhone has the Noberro app, as far as the watch knows.
  var isPhoneAppInstalled: Bool { get }
}

/// The real steps: WatchConnectivity through the kit's `CompanionLink`, and the keychain.
struct LivePairingClient: PairingClient {
  private let companion: CompanionLink
  private let service: PairingService
  private let speeds: SpeedService
  private let keychain: DeviceKeychain

  init(companion: CompanionLink, keychain: DeviceKeychain = DeviceKeychain()) {
    self.companion = companion
    self.service = PairingService(keychain: keychain)
    self.speeds = SpeedService(keychain: keychain)
    self.keychain = keychain
  }

  func computers() throws -> ComputerList {
    try keychain.computers()
  }

  func select(_ id: PairedLink.ID) throws {
    try keychain.select(id)
  }

  func requestPhoneComputers() async throws -> [CompanionComputer] {
    try await companion.requestComputers()
  }

  func requestOfferURI(for computer: PairedLink.ID) async throws -> String {
    try await companion.requestOfferURI(for: computer)
  }

  func pair(with offer: PairingOffer) async throws -> PairedLink {
    try await service.pair(with: offer, deviceName: WKInterfaceDevice.current().name, platform: .watchos)
  }

  func unpair(_ id: PairedLink.ID) async throws {
    try await service.unpair(id)
  }

  func forget(_ id: PairedLink.ID) throws {
    try keychain.forget(id)
  }

  func assistant(on id: PairedLink.ID) async throws -> AssistantRoute {
    try await service.assistant(on: id)
  }

  func profiles(on id: PairedLink.ID) async throws(PairingError) -> AssistantProfiles? {
    try await service.profiles(on: id)
  }

  func selectProfile(_ profile: String, on id: PairedLink.ID) async throws(PairingError) -> AssistantProfiles {
    try await service.selectProfile(profile, on: id)
  }

  func speed(of computer: PairedLink.ID) async throws(SpeedError) -> SpeakingSpeed {
    try await speeds.speed(of: computer)
  }

  func setSpeed(_ speed: Double, scope: SpeedScope, for computer: PairedLink.ID) async throws(SpeedError)
    -> SpeakingSpeed
  {
    try await speeds.setSpeed(speed, scope: scope, for: computer)
  }

  var isPhoneAppInstalled: Bool {
    let session = WCSession.default
    return session.activationState != .activated || session.isCompanionAppInstalled
  }
}
