import Foundation
import Observation

/// A view of the computer's conversation, independent of which device, if any, is talking.
@MainActor
@Observable
public final class Chat {
  public private(set) var lines: [TranscriptLine] = []
  /// The computer has sent a complete snapshot and can accept requests.
  public private(set) var isReady = false
  public private(set) var assistant: AssistantRoute?
  /// Confirmation belongs to one stream, even across a switch away and back to the same profile.
  public private(set) var streamID: UUID?
  /// The current stream's route, from the computer's ready message until the stream closes.
  public private(set) var activeRoute: ConnectionRoute?
  public private(set) var isBusy = false
  public private(set) var error: String?
  /// The pairing the computer revoked, for the app to forget.
  public private(set) var removedComputerID: PairedLink.ID?

  @ObservationIgnored private let transport: any TalkTransport
  @ObservationIgnored private let ticker: Ticker
  @ObservationIgnored private var computer: PairedLink?
  @ObservationIgnored private var task: Task<Void, Never>?
  @ObservationIgnored private var channel: (any TalkChannel)? {
    didSet { activeRoute = channel?.route }
  }
  @ObservationIgnored private var watchdog: StreamWatchdog?
  @ObservationIgnored private var snapshot: [TranscriptLine]?
  @ObservationIgnored private var pending: CheckedContinuation<Void, any Error>?
  @ObservationIgnored private var retryDelay = Conversation.retryDelay

  public convenience init(keychain: DeviceKeychain = DeviceKeychain()) {
    self.init(transport: URLSessionTalkTransport(keychain: keychain))
  }

  public init<C: Clock<Duration>>(transport: any TalkTransport, clock: C = ContinuousClock()) {
    self.transport = transport
    ticker = Ticker(clock)
  }

  isolated deinit {
    task?.cancel()
  }

  /// Follows this computer until disconnected or switched. A reconnect fetches history, never resends a request.
  public func connect(to computer: PairedLink, surface: StreamSurface) {
    guard self.computer != computer || task == nil else { return }
    disconnect()
    self.computer = computer
    open(computer.id, surface: surface, after: .zero)
  }

  /// Closes this observer only. Nothing is deleted on the computer.
  public func disconnect() {
    task?.cancel()
    channel?.close()
    closeStream()
    computer = nil
    assistant = nil
    lines = []
    error = nil
    removedComputerID = nil
    retryDelay = Conversation.retryDelay
  }

  /// Returns when the computer accepts the message, not when the reply is complete.
  public func send(_ text: String) async throws {
    try Task.checkCancellation()
    guard text.utf8.count <= 8192 else { throw ChatError.message("Shorten the message to 8192 UTF-8 bytes or less.") }
    guard text.unicodeScalars.contains(where: { !$0.properties.isWhitespace }) else {
      throw ChatError.message("Enter a message.")
    }
    guard let channel, isReady else { throw ChatError.message("Wait for the computer to connect.") }
    guard pending == nil else { throw ChatError.message("Wait for the computer to accept the previous message.") }
    try await withCheckedThrowingContinuation { continuation in
      pending = continuation
      watchdog?.heard()
      channel.send(.text(text))
    }
  }

  /// Starts a new conversation on every device. The caller asks for confirmation first.
  public func reset() {
    guard let channel, isReady else { return }
    isReady = false
    watchdog?.heard()
    channel.send(.reset)
  }

  private func open(_ id: PairedLink.ID, surface: StreamSurface, after delay: Duration) {
    let deadline = ticker.now() + delay
    task = Task { [weak self, transport, ticker] in
      do {
        if delay > .zero { try await ticker.sleepUntil(deadline) }
        try Task.checkCancellation()
        let opened = try await transport.connect(.chat, surface: surface, to: id)
        defer { opened.close() }
        try Task.checkCancellation()
        let watchdog = StreamWatchdog(ticker)
        self?.watchdog = watchdog
        let timer = Task { await watchdog.watch(opened) }
        defer { timer.cancel() }
        for try await event in opened.events {
          try Task.checkCancellation()
          guard case .message(let message) = event, let self else { continue }
          try apply(message, on: opened)
          // A ping cannot take the place of a missing snapshot or acknowledgement.
          if pending == nil && (isReady || (snapshot != nil && message != .ping)) {
            watchdog.heard()
          }
        }
        throw TalkError.unreachable("Lost the connection to the computer.")
      } catch {
        guard !Task.isCancelled else { return }
        self?.failed(error, on: id, surface: surface)
      }
    }
  }

  private func apply(_ message: ServerMessage, on opened: any TalkChannel) throws {
    switch message {
    case .ready(let version, _, let route):
      guard version == remoteProtocolVersion else { throw ChatError.unsupported }
      if assistant?.profile?.id != route.profile?.id { lines = [] }
      assistant = route
      streamID = UUID()
      channel = opened
    case .route(let route):
      guard route.profile?.id == assistant?.profile?.id else { throw ChatError.profileChanged }
      assistant = route
    case .ended(let end):
      if end.reason == .profileChanged { throw ChatError.profileChanged }
      if end.reason == .noAssistant { throw ChatError.inactive(.noAssistant) }
      if end.reason == .unavailable { throw ChatError.inactive(.unavailable) }
      if end.reason == .removed { throw ChatError.removed }
      guard channel != nil else { throw ChatError.unsupported }
      throw ChatError.message(end.message ?? "The computer closed the chat.")
    case .clear(let profile):
      guard channel != nil else { throw ChatError.unsupported }
      guard profile.id == assistant?.profile?.id else { throw ChatError.profileChanged }
      isReady = false
      snapshot = []
    case .transcript(let line):
      if isReady {
        lines.record(line)
      } else {
        snapshot?.record(line)
      }
    case .chatState(let busy, let error):
      if let snapshot {
        lines = snapshot
        self.snapshot = nil
        retryDelay = Conversation.retryDelay
        isReady = true
      }
      guard isReady else { return }
      isBusy = busy
      self.error = error
    case .accepted:
      pending?.resume()
      pending = nil
    case .rejected(let message):
      pending?.resume(throwing: ChatError.message(message))
      pending = nil
    case .ping, .phase, .muted, .flush, .tool, .notice, .unknown:
      break
    }
  }

  private func closeStream() {
    channel = nil
    streamID = nil
    task = nil
    watchdog = nil
    snapshot = nil
    isReady = false
    isBusy = false
    pending?.resume(
      throwing: ChatError.message("Delivery wasn't confirmed. Check the conversation before sending again."))
    pending = nil
  }

  private func failed(_ failure: any Error, on id: PairedLink.ID, surface: StreamSurface) {
    closeStream()
    error = failure.localizedDescription
    switch failure {
    case ChatError.profileChanged:
      lines = []
      assistant = nil
      error = nil
      open(id, surface: surface, after: .zero)
      return
    case ChatError.inactive(let route):
      lines = []
      assistant = route
    case ChatError.removed, TalkError.rejected(status: 401, _):
      lines = []
      removedComputerID = id
      error = ChatError.removed.localizedDescription
      return
    case PairingError.notPaired:
      lines = []
      return
    case TalkError.rejected(let status, _) where status >= 500:
      break
    case is ChatError, is PairingError, TalkError.rejected, TalkError.protocolViolation, TalkError.untrustedComputer,
      TalkError.localNetworkDenied:
      return
    default:
      break
    }
    open(id, surface: surface, after: retryDelay)
    retryDelay = min(retryDelay * 2, .seconds(30))
  }
}

private enum ChatError: LocalizedError {
  case profileChanged
  case inactive(AssistantRoute)
  case unsupported
  case removed
  case message(String)

  var errorDescription: String? {
    switch self {
    case .profileChanged: nil
    case .inactive(let route): route.title
    case .unsupported: "Update Noberro on the computer and this device to use chat."
    case .removed: "The computer no longer knows this device. Pair again."
    case .message(let message): message
    }
  }
}
