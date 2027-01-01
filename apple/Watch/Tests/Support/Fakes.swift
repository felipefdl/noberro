import Foundation
import NoberroKit
import Synchronization

@testable import NoberroWatch

/// Pairing steps the test scripts, keeping computers and a selection as the keychain does: sorted by name, pairing
/// adds and selects, forgetting the selected one falls back to the first.
final class FakePairingClient: PairingClient {
  /// A computer the iPhone is paired with, and the offer it hands out for it.
  struct PhoneComputer {
    let computer: CompanionComputer
    let offerURI: String
  }

  private(set) var links: [PairedLink]
  private(set) var selectedID: PairedLink.ID?
  var phone: [PhoneComputer] = []
  var phoneError: (any Error)?
  var pairError: (any Error)?
  var unpairError: (any Error)?
  var isPhoneAppInstalled = true
  /// Answers to the next requests in order, each held until the test gives it. With none left, a request is answered
  /// at once.
  var heldComputers: [HeldReply<[CompanionComputer]>] = []
  var heldOffers: [HeldReply<String>] = []
  var heldPairings: [HeldReply<Void>] = []
  private(set) var offerRequests: [PairedLink.ID] = []
  private(set) var pairedOffers: [PairingOffer] = []
  private(set) var unpaired: [PairedLink.ID] = []
  private(set) var forgotten: [PairedLink.ID] = []

  init(_ links: [PairedLink] = [], selected: PairedLink? = nil) {
    self.links = links
    selectedID = selected?.id
  }

  func computers() throws -> ComputerList {
    ComputerList(
      links: links.sorted { ($0.computerName, $0.id) < ($1.computerName, $1.id) }, selectedID: selectedID)
  }

  func select(_ id: PairedLink.ID) throws {
    guard links.contains(where: { $0.id == id }) else { throw PairingError.notPaired }
    selectedID = id
  }

  func requestPhoneComputers() async throws -> [CompanionComputer] {
    if !heldComputers.isEmpty { return try await heldComputers.removeFirst().value() }
    if let phoneError { throw phoneError }
    return phone.map(\.computer)
  }

  func requestOfferURI(for computer: PairedLink.ID) async throws -> String {
    offerRequests.append(computer)
    if !heldOffers.isEmpty { return try await heldOffers.removeFirst().value() }
    guard let entry = phone.first(where: { $0.computer.id == computer }) else {
      throw CompanionPairingError.phoneNotPaired
    }
    return entry.offerURI
  }

  func pair(with offer: PairingOffer) async throws -> PairedLink {
    pairedOffers.append(offer)
    if !heldPairings.isEmpty { try await heldPairings.removeFirst().value() }
    if let pairError { throw pairError }
    let link = PairedLink(
      id: Sample.id(offer.caFingerprint), computerName: offer.computerName, hosts: offer.hosts, port: offer.port,
      deviceID: "watch-1")
    links.removeAll { $0.id == link.id }
    links.append(link)
    selectedID = link.id
    return link
  }

  func unpair(_ id: PairedLink.ID) async throws {
    if let unpairError { throw unpairError }
    unpaired.append(id)
    remove(id)
  }

  func forget(_ id: PairedLink.ID) throws {
    forgotten.append(id)
    remove(id)
  }

  var route = AssistantRoute.available(
    AssistantProfile(id: "coding", name: "Coding"), buttons: [AssistantButton(id: "summary", name: "Summary")])

  func assistant(on id: PairedLink.ID) async throws -> AssistantRoute { route }

  var profileList: AssistantProfiles?
  var profileResult: Result<AssistantProfiles, PairingError> = .failure(.invalidResponse)
  private(set) var profileWrites: [String] = []

  func profiles(on id: PairedLink.ID) async throws(PairingError) -> AssistantProfiles? { profileList }

  func selectProfile(_ profile: String, on id: PairedLink.ID) async throws(PairingError) -> AssistantProfiles {
    profileWrites.append(profile)
    return try profileResult.get()
  }

  // MARK: Speaking speed

  /// What `speed(of:)` answers.
  var speedResult: Result<SpeakingSpeed, SpeedError> = .success(Sample.speed)
  private(set) var speedReads: [PairedLink.ID] = []
  private(set) var savedSpeeds: [Double] = []

  func speed(of computer: PairedLink.ID) async throws(SpeedError) -> SpeakingSpeed {
    speedReads.append(computer)
    return try speedResult.get()
  }

  func setSpeed(_ speed: Double, scope: SpeedScope, for computer: PairedLink.ID) async throws(SpeedError)
    -> SpeakingSpeed
  {
    savedSpeeds.append(speed)
    let saved = SpeakingSpeed(scope: scope, speed: speed, presets: Sample.speed.presets, adjustable: true)
    speedResult = .success(saved)
    return saved
  }

  private func remove(_ id: PairedLink.ID) {
    links.removeAll { $0.id == id }
    if selectedID == id { selectedID = nil }
  }
}

/// The iPhone's answer to one request, held until the test gives it. Cancelling the request does not end it, as with
/// a reply already on its way.
final class HeldReply<Value: Sendable> {
  private let requests = AsyncStream<Void>.makeStream()
  private var waiting: CheckedContinuation<Value, any Error>?

  /// Returns once the request was made, or when the test is cancelled by its time limit.
  func requested() async {
    for await _ in requests.stream { return }
  }

  func answer(_ result: Result<Value, any Error>) {
    waiting?.resume(with: result)
    waiting = nil
  }

  fileprivate func value() async throws -> Value {
    try await withCheckedThrowingContinuation { continuation in
      waiting = continuation
      requests.continuation.yield()
    }
  }
}

/// A transport whose every connect fails with one error, recording the computer it was asked for.
nonisolated final class FailingTransport: TalkTransport {
  let error: any Error
  private let targets = Mutex<[PairedLink.ID]>([])

  init(error: any Error) {
    self.error = error
  }

  var computers: [PairedLink.ID] { targets.withLock { $0 } }

  func connect(_ start: HelloStart, surface: StreamSurface, to computer: PairedLink.ID) async throws -> any TalkChannel
  {
    targets.withLock { $0.append(computer) }
    throw error
  }
}

/// A transport that never answers, so a conversation stays connecting until it is ended.
nonisolated final class SilentTransport: TalkTransport {
  private let targets = Mutex<[PairedLink.ID]>([])

  var computers: [PairedLink.ID] { targets.withLock { $0 } }

  func connect(_ start: HelloStart, surface: StreamSurface, to computer: PairedLink.ID) async throws -> any TalkChannel
  {
    targets.withLock { $0.append(computer) }
    try await Task.sleep(for: .seconds(3600))
    throw CancellationError()
  }
}

/// Audio that is allowed and silent.
final class SilentAudio: ConversationAudio {
  func requestPermission() async -> Bool { true }
  func start() async throws -> AsyncStream<Data> { AsyncStream { $0.finish() } }
  func stop() async {}
  func enqueue(_ pcm: Data) {}
  func skip(_ samples: Int) {}
  func flush() {}
  func resetPlayback() {}
  var playedSamples: UInt64 { 0 }
  var isPlaybackDrained: Bool { true }
  var levels: AudioLevels { .silent }
}

enum Sample {
  /// Studio at studio.local and Office at office.local, each with a CA of its own.
  static let studio = makeLink("Studio", ca: 0xAB)
  static let office = makeLink("Office", ca: 0xCD)
  /// The link the first tests use.
  static let link = studio

  static let phoneStudio = FakePairingClient.PhoneComputer(
    computer: CompanionComputer(id: studio.id, name: "Studio"), offerURI: offer("Studio", ca: 0xAB))
  static let phoneOffice = FakePairingClient.PhoneComputer(
    computer: CompanionComputer(id: office.id, name: "Office"), offerURI: offer("Office", ca: 0xCD))

  /// A valid offer from "Studio" at studio.local:3440.
  static let offerURI = offer("Studio", ca: 0xAB)

  /// The id a computer gets: its CA fingerprint as lowercase hex.
  static func id(_ fingerprint: Data) -> String {
    fingerprint.map { String(format: "%02x", $0) }.joined()
  }

  static func offer(_ name: String, ca byte: UInt8) -> String {
    func base64URL(_ data: Data) -> String {
      data.base64EncodedString().replacing("+", with: "-").replacing("/", with: "_").replacing("=", with: "")
    }
    let authority = base64URL(Data(repeating: byte, count: 32))
    let token = base64URL(Data((0..<32).map { UInt8($0) }))
    let host = "\(name.lowercased()).local"
    return "noberro://pair?v=\(remoteProtocolVersion)&n=\(name)&p=3440&h=\(host)&ca=\(authority)&t=\(token)"
  }

  private static func makeLink(_ name: String, ca byte: UInt8) -> PairedLink {
    PairedLink(
      id: id(Data(repeating: byte, count: 32)), computerName: name, hosts: ["\(name.lowercased()).local"],
      port: 3440, deviceID: "watch-1")
  }

  /// Studio's speed: 1x, with the Mac app's presets.
  static let speed = SpeakingSpeed(
    scope: SpeedScope(profile: "coding", provider: "xai"), speed: 1, presets: [0.75, 1, 1.25, 1.5], adjustable: true)

  /// Preferences of their own for one test, so the boost a test sets reaches neither the app nor another test.
  static func preferences() -> UserDefaults {
    let name = "NoberroWatchTests.\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: name) ?? .standard
    defaults.removePersistentDomain(forName: name)
    return defaults
  }

  @MainActor
  static func model(
    client: FakePairingClient, failing error: any Error = TalkError.timedOut,
    computersChanged: @escaping @MainActor () -> Void = {}
  ) -> WatchModel {
    model(client: client, transport: FailingTransport(error: error), computersChanged: computersChanged)
  }

  @MainActor
  static func model(
    client: FakePairingClient, transport: any TalkTransport, preferences: UserDefaults = Sample.preferences(),
    computersChanged: @escaping @MainActor () -> Void = {},
    applyBoost: @escaping @MainActor (VoiceBoost) -> Void = { _ in }
  ) -> WatchModel {
    WatchModel(
      client: client, conversation: Conversation(transport: transport, audio: SilentAudio()),
      preferences: preferences, applyBoost: applyBoost, computersChanged: computersChanged)
  }
}

/// Counts calls, from a closure the model keeps.
final class Tally {
  var count = 0
}
