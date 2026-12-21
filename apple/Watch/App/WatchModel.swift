import Foundation
import NoberroKit
import Observation
import os

/// The watch app's state: the paired computers and the selected one, pairing through the iPhone, and the one
/// conversation.
@MainActor
@Observable
final class WatchModel {
  /// Where pairing through the iPhone is.
  enum PairingProgress: Equatable {
    case idle
    case working
    /// The iPhone has several computers this watch does not: the person picks one.
    case choosing([CompanionComputer])
    case failed(String)
  }

  /// The paired computers and the selected one, read again after every change.
  private(set) var computers = ComputerList()
  private(set) var pairing = PairingProgress.idle
  /// Why the watch shows pairing again, such as the computer having unpaired it.
  private(set) var pairingNotice: String?
  /// Why the last conversation ended, when it was not a plain ending.
  private(set) var endNotice: String?
  /// The selected computer's speaking speed, read when Settings opens; shared with the iPhone app.
  let speed: SpeedSetting
  /// How much louder than the system volume the voice plays, on this watch, for every computer.
  var boost: VoiceBoost {
    didSet {
      BoostSetting.write(boost, to: preferences)
      applyBoost(boost)
    }
  }
  let conversation: Conversation

  @ObservationIgnored private let client: any PairingClient
  @ObservationIgnored private let preferences: UserDefaults
  @ObservationIgnored private let applyBoost: @MainActor (VoiceBoost) -> Void
  @ObservationIgnored private let computersChanged: @MainActor () -> Void
  @ObservationIgnored private var watching: Task<Void, Never>?
  private static let log = Logger(subsystem: "git.felipefdl.noberro.watch", category: "model")

  /// - Parameters:
  ///   - preferences: Where the boost is kept across launches.
  ///   - applyBoost: Sets the boost on the audio the conversation plays through; called at launch and on every
  ///     change.
  ///   - computersChanged: Called at launch and whenever the list of computers changes, to refresh the
  ///     per-computer App Shortcuts.
  init(
    client: any PairingClient, conversation: Conversation, preferences: UserDefaults = .standard,
    applyBoost: @escaping @MainActor (VoiceBoost) -> Void = { _ in },
    computersChanged: @escaping @MainActor () -> Void = { NoberroShortcuts.updateAppShortcutParameters() }
  ) {
    self.client = client
    speed = SpeedSetting(client: client)
    self.conversation = conversation
    self.preferences = preferences
    self.applyBoost = applyBoost
    self.computersChanged = computersChanged
    boost = BoostSetting.read(preferences)
    applyBoost(boost)
    do {
      computers = try client.computers()
    } catch {
      pairingNotice = error.localizedDescription
    }
    computersChanged()
    watching = Task { [weak self, conversation] in
      for await state in Observations({ conversation.state }) {
        self?.conversationChanged(state)
      }
    }
  }

  /// The selected computer, nil when the watch shows pairing.
  var selected: PairedLink? { computers.selected }

  /// A conversation is open or opening.
  var isLive: Bool { conversation.state.isLive }

  /// The computer of the open or opening conversation.
  var liveComputer: PairedLink? {
    isLive ? computers.link(conversation.computerID) : nil
  }

  /// The computer's name for display: the one being talked with while a conversation is open, else the selected one.
  var computerName: String {
    if isLive, let name = conversation.computerName { return name }
    return selected?.computerName ?? "your computer"
  }

  /// The microphone's mute, as a binding target for the mute toggle.
  var isMuted: Bool {
    get { conversation.isMuted }
    set { conversation.setMuted(newValue) }
  }

  // MARK: Computers

  /// Makes a computer the selected one. Ignored while a conversation is live: it stays with its computer.
  func select(_ id: PairedLink.ID) {
    guard !isLive, id != selected?.id else { return }
    do {
      try client.select(id)
    } catch {
      Self.log.error("selecting a computer failed: \(error.localizedDescription)")
    }
    refresh()
  }

  /// Reads the computers and the selection again, and tells `computersChanged` when the list changed.
  private func refresh() {
    let read: ComputerList
    do {
      read = try client.computers()
    } catch {
      Self.log.error("reading the pairings failed: \(error.localizedDescription)")
      read = ComputerList()
    }
    let listChanged = read.links.map(ComputerEntity.init) != computers.links.map(ComputerEntity.init)
    computers = read
    if listChanged { computersChanged() }
  }

  // MARK: Talking

  /// Opens a conversation with the selected computer. Ignored while one is open or when the watch is not paired.
  func start(_ mode: ConversationStart = .talk) {
    guard let selected, !isLive else { return }
    endNotice = nil
    conversation.start(mode, with: selected)
  }

  /// Starts a conversation for an intent: with the computer named, which becomes the selected one, or the one last
  /// used. A conversation already open with that computer is left as it is.
  func start(_ mode: ConversationStart, requested computer: ComputerEntity?) throws(ConversationIntentError) {
    let choice = try IntentStart.choose(
      computer, computers: computers.links, selected: selected, live: liveComputer)
    switch choice {
    case .alreadyLive, .notPaired:
      // Nothing to start; the app is in front and shows the conversation or pairing.
      return
    case .start(let link):
      select(link.id)
      start(mode)
    }
  }

  /// The screen's primary action, also the double tap: start, or hang up while a conversation is open.
  func primaryAction() {
    if isLive {
      conversation.end()
    } else {
      start()
    }
  }

  func end() {
    conversation.end()
  }

  /// Applies what a conversation's end means for the watch. When the computer removed this watch, its pairing is
  /// forgotten; with other computers left the talk screen stays with the next one selected.
  func conversationChanged(_ state: ConversationState) {
    guard case .ended(let end) = state else { return }
    let computer = conversation.computerName ?? computerName
    guard Messages.unpairs(end) else {
      endNotice = Messages.ending(end, computer: computer)
      return
    }
    guard let id = conversation.computerID else { return }
    losePairing(id, notice: Messages.ending(end, computer: computer))
  }

  func chatRemoved(_ id: PairedLink.ID) {
    guard let selected, selected.id == id else { return }
    if isLive { conversation.end() }
    let notice = Messages.ending(ConversationEnd(reason: .removed), computer: selected.computerName)
    losePairing(id, notice: notice)
  }

  private func losePairing(_ id: PairedLink.ID, notice: String?) {
    // The voice and history connections can both report the same removal.
    guard computers.link(id) != nil else { return }
    do {
      try client.forget(id)
    } catch {
      Self.log.error("forgetting a pairing failed: \(error.localizedDescription)")
    }
    refresh()
    if computers.isEmpty {
      pairingNotice = notice
      endNotice = nil
    } else {
      endNotice = notice
    }
  }

  // MARK: Pairing

  /// The person is picking one of the iPhone's computers; setting it to false cancels the choice.
  var isChoosingComputer: Bool {
    get {
      if case .choosing = pairing { true } else { false }
    }
    set {
      if !newValue { cancelPairing() }
    }
  }

  /// Asks the iPhone which computers it has, then pairs with the one this watch does not have yet, or asks which
  /// when there are several.
  func pairThroughPhone() async {
    guard pairing != .working else { return }
    pairing = .working
    do {
      switch PairingChoice(phone: try await client.requestPhoneComputers(), paired: computers.links) {
      case .pair(let computer):
        await pair(computer)
      case .choose(let candidates):
        pairing = .choosing(candidates)
      case .phoneHasNone:
        pairing = .failed(
          Messages.pairingFailure(CompanionPairingError.phoneNotPaired, computer: nil, phoneAppInstalled: true))
      case .allPaired:
        pairing = .failed(Messages.allComputersPaired)
      }
    } catch {
      pairing = .failed(
        Messages.pairingFailure(error, computer: nil, phoneAppInstalled: client.isPhoneAppInstalled))
    }
  }

  /// Pairs with one of the iPhone's computers using the watch's own key.
  func pair(_ computer: CompanionComputer) async {
    pairing = .working
    do {
      let offer = try PairingOffer(uri: try await client.requestOfferURI(for: computer.id))
      _ = try await client.pair(with: offer)
      paired()
    } catch {
      pairing = .failed(
        Messages.pairingFailure(error, computer: computer.name, phoneAppInstalled: client.isPhoneAppInstalled))
    }
  }

  /// Pairs with an offer handed to the app directly, as the tests do.
  func pair(offerURI: String) async {
    pairing = .working
    var computer: String?
    do {
      let offer = try PairingOffer(uri: offerURI)
      computer = offer.computerName
      _ = try await client.pair(with: offer)
      paired()
    } catch {
      pairing = .failed(Messages.pairingFailure(error, computer: computer, phoneAppInstalled: true))
    }
  }

  /// Leaves a choice or a failure. Ignored while pairing is under way.
  func cancelPairing() {
    if pairing != .working { pairing = .idle }
  }

  /// The new computer is stored and selected.
  private func paired() {
    refresh()
    pairing = .idle
    pairingNotice = nil
    endNotice = nil
  }

  // MARK: Removing

  /// Unpairs the selected computer at the computer and here. Throws when the computer could not be told, and
  /// keeps the pairing. The next computer is then the selected one.
  func unpair() async throws {
    guard let selected else { return }
    if isLive { conversation.end() }
    try await client.unpair(selected.id)
    removed()
  }

  /// Forgets the selected computer on this watch only, for when the computer cannot be reached.
  func forgetHere() throws {
    guard let selected else { return }
    if isLive { conversation.end() }
    try client.forget(selected.id)
    removed()
  }

  /// Forgets every computer on this watch.
  func forgetAll() throws {
    if isLive { conversation.end() }
    for link in computers.links {
      try client.forget(link.id)
    }
    removed()
  }

  private func removed() {
    refresh()
    pairing = .idle
    pairingNotice = nil
    endNotice = nil
  }
}
