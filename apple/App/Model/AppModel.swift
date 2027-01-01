import AVFAudio
import NoberroKit
import Observation
import UIKit
import os

/// The shared pairing list, voice connection, and conversation on the selected computer. Only foreground phone
/// windows need the text stream. CarPlay and the intents can use voice without opening it.
@MainActor
@Observable
final class AppModel {
  static let shared = AppModel()

  /// The paired computers and the selected one, read again after every change.
  private(set) var computers = ComputerList()
  /// Pairing through a scanned code or a link.
  private(set) var pairing: PairingStatus = .idle
  /// The pairing screen is up to pair another computer, with a way back to the selected one.
  private(set) var isAddingComputer = false
  /// One voice connection for the app's lifetime, independent of the history stream.
  let conversation: Conversation
  let chat: Chat
  var draft: ChatDraft { drafts.draft(computer: selected?.id, profile: chat.assistant?.profile?.id) }

  var assistant: AssistantRoute? {
    if conversation.state.isLive, let live = conversation.assistant { return live }
    return assistants.route
  }

  private let assistants: AssistantSelection
  @ObservationIgnored private var profileRead: Task<Void, Never>?

  var assistantPicker: AssistantPicker {
    assistants.picker(live: conversation.state.isLive, liveRoute: conversation.assistant, disabled: savingConnection)
  }

  func refreshProfiles() {
    profileRead?.cancel()
    guard let selected, !chatWindows.isEmpty || carConnected, !savingConnection, !assistants.saving else { return }
    profileRead = Task { await assistants.load(on: selected.id) }
  }

  func chatRouteChanged() {
    guard let route = chat.assistant else { return }
    assistants.receive(route)
    refreshProfiles()
  }

  func selectProfile(_ id: String, on computer: PairedLink.ID) async {
    guard selected?.id == computer, assistantPicker.accepts(id) else { return }
    profileRead?.cancel()
    if await assistants.choose(id, on: computer) { NoberroShortcuts.updateAppShortcutParameters() }
  }

  var assistantInactive: Bool { assistant == .noAssistant || assistant == .unavailable }

  /// CarPlay can be the only visible scene, with no chat observer.
  @ObservationIgnored var carConnected = false

  private var surfaces: AppSurfaces {
    AppSurfaces(idiom: UIDevice.current.userInterfaceIdiom, carConnected: carConnected)
  }

  private(set) var savingConnection = false
  /// The selected computer's speaking speed, read when Settings opens; shared with the watch app.
  let speed: SpeedSetting

  @ObservationIgnored private let keychain: DeviceKeychain
  @ObservationIgnored private let service: PairingService
  @ObservationIgnored private let companion: CompanionLink
  @ObservationIgnored private let activities = ConversationActivities()
  @ObservationIgnored private var chatWindows: Set<UUID> = []
  private let drafts = ChatDrafts()
  @ObservationIgnored private var lastOffer: PairingOffer?
  @ObservationIgnored private var termination: NotificationCenter.ObservationToken?
  private static let log = Logger(subsystem: "git.felipefdl.noberro", category: "app")

  private init() {
    let keychain = DeviceKeychain()
    self.keychain = keychain
    service = PairingService(keychain: keychain)
    assistants = AssistantSelection(client: service)
    companion = CompanionLink(pairing: service)
    #if targetEnvironment(simulator)
      // The simulator has no system calling service to grant audio ownership.
      let call: SystemCall? = nil
      let audio = VoiceAudio()
    #else
      let audio = VoiceAudio(systemManaged: true)
      let call: SystemCall? = SystemCall(audio: audio)
      Task {
        do {
          try await CallerPhoto.refreshIfNeeded()
        } catch {
          Self.log.error("requesting a caller card refresh failed: \(error.localizedDescription)")
        }
      }
    #endif
    conversation = Conversation(transport: URLSessionTalkTransport(keychain: keychain), audio: audio, call: call)
    chat = Chat(keychain: keychain)
    speed = SpeedSetting(client: SpeedService(keychain: keychain))
    computers = Self.read(keychain)
    call?.controls = self
    NoberroShortcuts.updateAppShortcutParameters()
    companion.activate()
    // Ending a phone process drops its connections and activity, never the computer's history.
    termination = NotificationCenter.default.addObserver(of: UIApplication.self, for: .willTerminate) {
      [activities, chat, conversation] _ in
      conversation.end()
      chat.disconnect()
      activities.endBeforeExit()
    }
    Task { await follow() }
    Task { [chat] in
      for await id in Observations({ chat.removedComputerID }) {
        guard let id, id == selected?.id else { continue }
        if conversation.state.isLive, conversation.computerID == id { conversation.end() }
        forget(id)
      }
    }
  }

  /// The selected computer, nil when this iPhone is not paired.
  var selected: PairedLink? { computers.selected }

  /// The selected computer's name for display.
  var computerName: String {
    selected?.computerName ?? conversation.computerName ?? "your computer"
  }

  /// The name of the computer of the current or last conversation, which can differ from the selected one once
  /// another is picked or the conversation's computer is removed.
  var conversationComputerName: String {
    conversation.computerName ?? computerName
  }

  // MARK: Computers

  /// Makes a computer the selected one. Ignored while a conversation is live: it stays with its computer.
  func select(_ id: PairedLink.ID) {
    guard !conversation.state.isLive, id != selected?.id else { return }
    do {
      try keychain.select(id)
    } catch {
      Self.log.error("selecting a computer failed: \(error.localizedDescription)")
    }
    refresh()
  }

  /// Reads the computers and the selection again, and refreshes the App Shortcuts when the list changed.
  private func refresh() {
    let read = Self.read(keychain)
    let listChanged = read.links.map(ComputerEntity.init) != computers.links.map(ComputerEntity.init)
    let selectionChanged = selected?.id != read.selected?.id
    let linkChanged = selected != read.selected
    if linkChanged { assistants.reset() }
    if listChanged { drafts.retain(read) }
    computers = read
    syncChat()
    if linkChanged { refreshProfiles() }
    if listChanged || selectionChanged { NoberroShortcuts.updateAppShortcutParameters() }
  }

  private static func read(_ keychain: DeviceKeychain) -> ComputerList {
    do {
      return ComputerList(links: try keychain.links(), selectedID: try keychain.selectedLink()?.id)
    } catch {
      log.error("reading the pairings failed: \(error.localizedDescription)")
      return ComputerList()
    }
  }

  // MARK: Chat

  func setChatVisible(_ visible: Bool, in window: UUID) {
    if visible {
      chatWindows.insert(window)
    } else {
      chatWindows.remove(window)
    }
    syncChat()
  }

  private func syncChat() {
    guard !savingConnection, !chatWindows.isEmpty, let selected,
      !conversation.state.isLive || conversation.computerID == selected.id
    else {
      chat.disconnect()
      return
    }
    chat.connect(to: selected, surface: surfaces.chat)
  }

  func send(_ draft: ChatDraft) async {
    // A shortcut can switch computers between the tap and this task running.
    guard draft === self.draft, draft.canSend(to: chat) else { return }
    await draft.send(using: chat.send)
  }

  // MARK: Conversation

  /// Starts a conversation with the selected computer.
  func start(_ mode: ConversationStart) {
    guard let selected, !conversation.state.isLive, !savingConnection else { return }
    conversation.start(mode, with: selected, surface: surfaces.voice)
    activities.begin(computerName: selected.computerName, content: .init(conversation))
  }

  /// Hangs up, removing the Live Activity at once rather than when the computer confirms.
  func end() {
    Task.immediate { await endConversation() }
  }

  /// Hangs up and removes the Live Activity, an orphan's too, before returning.
  func endConversation() async {
    conversation.end()
    await activities.end()
  }

  func callAudioActivated() {
    conversation.callAudioActivated()
  }

  func callAudioFailed(_ error: any Error) {
    Self.log.error("activating call audio failed: \(error.localizedDescription)")
    conversation.callAudioFailed(error)
    Task.immediate { await activities.end() }
  }

  func setMuted(_ muted: Bool) {
    conversation.setMuted(muted)
  }

  /// Mutes or unmutes, and returns once the Live Activity shows it: the system redraws the activity as the intent
  /// that called this returns. The microphone stops going to the computer in `setMuted` itself.
  func setMutedShowingActivity(_ muted: Bool) async {
    conversation.setMuted(muted)
    // The observation loop then finds the activity already showing this content and sends nothing.
    await activities.sync(ConversationSnapshot(conversation), computerName: computerName)
  }

  /// Keeps the Live Activity in step with the conversation and handles ends that change the pairing.
  private func follow() async {
    let conversation = conversation
    let snapshots = Observations { ConversationSnapshot(conversation) }
    for await snapshot in snapshots {
      if case .ended(let end) = snapshot.state {
        // Resolve the owner before the activity update suspends: a shortcut may start voice on another computer.
        switch end.reason {
        case .removed:
          if let id = conversation.computerID, computers.link(id) != nil {
            forget(id)
          } else {
            // Chat already removed this pairing while voice was still winding down.
            syncChat()
          }
        case .notPaired:
          refresh()
        default:
          syncChat()
        }
      }
      await activities.sync(snapshot, computerName: computerName)
    }
  }

  // MARK: Pairing

  /// Shows the pairing screen to pair another computer.
  func addComputer() {
    guard !conversation.state.isLive else { return }
    isAddingComputer = true
  }

  /// Leaves the pairing screen for the selected computer, unless pairing is under way.
  func stopAddingComputer() {
    guard !pairing.isWorking else { return }
    pairing = .idle
    isAddingComputer = false
  }

  /// Pairs with the computer in a `noberro://pair` link or a scanned code, adding it and selecting it.
  func pair(uri: String) async {
    guard !pairing.isWorking else { return }
    let offer: PairingOffer
    do {
      offer = try PairingOffer(uri: uri)
    } catch {
      pairing = .failed(PairingMessage.text(for: error), canRetry: false, needsSettings: false)
      return
    }
    await pair(with: offer)
  }

  /// Tries the last offer again, after a failure that may pass, such as an unreachable computer.
  func retryPairing() async {
    guard let lastOffer else {
      pairing = .idle
      return
    }
    await pair(with: lastOffer)
  }

  /// Leaves a failed pairing. Pairing another computer stays on the pairing screen, which has its own way back.
  func dismissPairingError() {
    if !pairing.isWorking { pairing = .idle }
  }

  private func pair(with offer: PairingOffer) async {
    if conversation.state.isLive { await endConversation() }
    lastOffer = offer
    pairing = .pairing(computerName: offer.computerName)
    do {
      _ = try await service.pair(with: offer, deviceName: UIDevice.current.name) { @MainActor in
        // The system's local network alert is up; the request goes out once the person allows it.
        if case .pairing = self.pairing { self.pairing = .waitingForLocalNetwork(computerName: offer.computerName) }
      }
      refresh()
      pairing = .idle
      isAddingComputer = false
      lastOffer = nil
    } catch {
      pairing = .failed(
        PairingMessage.text(for: error), canRetry: PairingMessage.canRetry(error),
        needsSettings: PairingMessage.needsSettings(error))
    }
  }

  /// Don't change the mode mid-call, including calls started by CarPlay or a shortcut.
  func setConnectionMode(_ mode: ConnectionMode, for id: PairedLink.ID) async throws(PairingError) {
    guard let selected, selected.id == id, selected.connectionMode != mode,
      !conversation.state.isLive, !savingConnection, speed.saving == nil
    else { return }
    savingConnection = true
    // Stop sends and retries before storing the new preference. Reopen on the saved route even if setup fails.
    chat.disconnect()
    defer {
      savingConnection = false
      refresh()
    }
    try await service.setConnectionMode(mode, for: id)
  }

  /// Saves edited addresses for a computer.
  func setHosts(_ hosts: [String], for id: PairedLink.ID) throws {
    try keychain.setHosts(hosts, for: id)
    refresh()
  }

  /// Unpairs a computer at the computer and here. Throws when the computer cannot be reached; `forget` then removes
  /// the pairing on this iPhone only. The next computer is then the selected one.
  func unpair(_ id: PairedLink.ID) async throws {
    if conversation.state.isLive, conversation.computerID == id { await endConversation() }
    defer { refresh() }
    try await service.unpair(id)
  }

  /// Removes a computer's pairing on this iPhone only. The next computer is then the selected one.
  func forget(_ id: PairedLink.ID) {
    do {
      try keychain.forget(id)
    } catch {
      Self.log.error("forgetting a pairing failed: \(error.localizedDescription)")
    }
    refresh()
  }
}

extension AppModel: ConversationCommands {
  var isPaired: Bool { !computers.isEmpty }

  var pairedComputers: [PairedLink] { computers.links }

  var selectedComputer: PairedLink? { selected }

  var liveComputer: PairedLink? {
    conversation.state.isLive ? computers.link(conversation.computerID) : nil
  }

  var needsForegroundToStart: Bool {
    AVAudioApplication.shared.recordPermission == .undetermined
  }

  func startFromIntent(_ mode: ConversationStart, with computer: PairedLink) async throws {
    guard !savingConnection else { throw ConversationIntentError.unavailable }
    select(computer.id)
    guard selected?.id == computer.id else { throw ConversationIntentError.unavailable }
    start(mode)

    // iOS can suspend the app when the intent returns. Wait for the stream and the first audio activation.
    if let end = try await conversation.waitForStartup(),
      let failure = VoiceStartError(end, computerName: computer.computerName)
    {
      throw failure
    }
  }
}

nonisolated struct VoiceStartError: Error, CustomLocalizedStringResourceConvertible {
  let localizedStringResource: LocalizedStringResource

  @MainActor
  init?(_ end: ConversationEnd, computerName: String) {
    guard let reason = ConversationWording.endReason(end, computerName: computerName) else { return nil }
    localizedStringResource = "\(reason)"
  }
}

/// Pairing in progress or failed.
enum PairingStatus: Equatable {
  case idle
  case pairing(computerName: String)
  /// Pairing waits for the person to allow local network access in the system's alert.
  case waitingForLocalNetwork(computerName: String)
  /// `needsSettings`: the fix is a setting, which the failure offers to open.
  case failed(String, canRetry: Bool, needsSettings: Bool)

  var isWorking: Bool {
    switch self {
    case .pairing, .waitingForLocalNetwork: true
    case .idle, .failed: false
    }
  }
}
