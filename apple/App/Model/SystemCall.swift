import AVFAudio
import Foundation
import LiveCommunicationKit
import NoberroKit
import UIKit

protocol SystemCallControls: AnyObject {
  func end()
  func setMuted(_ muted: Bool)
  func callAudioActivated()
  func callAudioFailed(_ error: any Error)
}

extension AppModel: SystemCallControls {}

/// One outgoing iPhone call per voice conversation. Only iOS activates its audio session.
final class SystemCall: ConversationCall {
  static func makeConfiguration() -> sending ConversationManager.Configuration {
    .init(
      ringtoneName: nil, iconTemplateImageData: UIImage(resource: .callIcon).pngData(), maximumConversationGroups: 1,
      maximumConversationsPerConversationGroup: 1, includesConversationInRecents: true,
      supportsVideo: false, supportedHandleTypes: [.generic, .phoneNumber], supportsAudioTranslation: false)
  }

  nonisolated enum Command {
    case request(ConversationAction, onFailure: @MainActor (any Error) -> Void)
    case report(UUID, LiveCommunicationKit.Conversation.Event)
  }

  private final class Call {
    let id = UUID()
    var start: CheckedContinuation<Void, any Error>?
    var muted: Bool
    var systemMuted = false
    var pendingMute: UUID?

    init(muted: Bool, start: CheckedContinuation<Void, any Error>) {
      self.muted = muted
      self.start = start
    }
  }

  weak var controls: (any SystemCallControls)?
  private var current: Call?
  private var driver: Task<Void, Never>?
  private let send: (sending Command) -> Void
  private let setAudioActive: (Bool) throws -> Void
  private let callerPhotoEnabled: () -> Bool

  convenience init(audio: VoiceAudio) {
    let (commands, input) = AsyncStream.makeStream(of: Command.self)
    self.init(
      send: { input.yield($0) }, setAudioActive: audio.setCallAudioActive,
      callerPhotoEnabled: { CallerPhoto.isEnabled })
    let configuration = Self.makeConfiguration()
    // ConversationManager isn't Sendable and perform runs off the main actor. One task owns the manager,
    // so an End can't race a Start, and reporting never reads its conversations during a request.
    driver = Task.detached { [weak self] in
      let manager = ConversationManager(configuration: configuration)
      manager.delegate = self
      defer { manager.invalidate() }
      for await command in commands {
        switch command {
        case .request(let action, let onFailure):
          do {
            try await manager.perform([action])
          } catch {
            await onFailure(error)
          }
        case .report(let id, let event):
          if let call = manager.conversations.first(where: { $0.uuid == id }) {
            manager.reportConversationEvent(event, for: call)
          }
        }
      }
    }
  }

  isolated deinit {
    driver?.cancel()
  }

  init(
    send: @escaping (sending Command) -> Void, setAudioActive: @escaping (Bool) throws -> Void,
    callerPhotoEnabled: @escaping () -> Bool
  ) {
    self.send = send
    self.setAudioActive = setAudioActive
    self.callerPhotoEnabled = callerPhotoEnabled
  }

  private func request(_ action: sending ConversationAction, onFailure: @escaping @MainActor (any Error) -> Void) {
    send(.request(action, onFailure: onFailure))
  }

  func start(muted: Bool) async throws {
    // A successful request only queues the action. Wait for iOS to grant the start, not for audio activation:
    // activation can come after the computer accepts the stream.
    try await withCheckedThrowingContinuation { start in
      // Settings can revoke the card between calls. Cars match a contact by phone number, not by name.
      let handle =
        callerPhotoEnabled()
        ? Handle(type: .phoneNumber, value: CallerIdentity.phoneNumber, displayName: CallerIdentity.name)
        : Handle(type: .generic, value: CallerIdentity.name)
      let call = Call(muted: muted, start: start)
      current = call
      request(StartConversationAction(conversationUUID: call.id, handles: [handle], isVideo: false)) {
        [self] error in
        guard current === call, let start = call.start else { return }
        current = nil
        call.start = nil
        start.resume(throwing: error)
      }
    }
  }

  func connected() {
    guard let call = current else { return }
    send(.report(call.id, .conversationConnected(.now)))
  }

  func end(_ reason: EndReason) {
    guard let call = release() else { return }
    if reason == .hangup {
      request(EndConversationAction(conversationUUID: call.id)) { [self] _ in
        send(.report(call.id, .conversationEnded(.now, .failed)))
      }
    } else {
      let ended: LiveCommunicationKit.Conversation.EndedReason =
        switch reason {
        case .ended, .removed, .gone, .profileChanged: .remoteEnded
        case .replaced: .joinedElsewhere
        default: .failed
        }
      send(.report(call.id, .conversationEnded(.now, ended)))
    }
  }

  /// Release ownership before calling back into the app. Its normal End path must not request another End.
  private func release() -> Call? {
    guard let call = current else { return nil }
    current = nil
    if let start = call.start {
      call.start = nil
      start.resume(throwing: CancellationError())
      return nil
    }
    try? setAudioActive(false)
    return call
  }

  func systemEnded(_ id: UUID) {
    guard current?.id == id else { return }
    _ = release()
    controls?.end()
  }

  func audioActive(_ active: Bool) {
    guard let call = current, call.start == nil else { return }
    do {
      try setAudioActive(active)
    } catch {
      // Release first: the app ends the conversation with this error, and that must not end the call again.
      end(.audioFailed)
      controls?.callAudioFailed(error)
      return
    }
    if active { controls?.callAudioActivated() }
  }

  func setMuted(_ muted: Bool) {
    guard let call = current else { return }
    call.muted = muted
    syncMute(call)
  }

  /// Keep at most one transaction in flight. An echo of an old unmute must never reopen the microphone.
  private func syncMute(_ call: Call) {
    guard call.start == nil, call.pendingMute == nil, call.muted != call.systemMuted else { return }
    let action = MuteConversationAction(conversationUUID: call.id, isMuted: call.muted)
    let id = action.uuid
    call.pendingMute = id
    request(action) { [self] _ in
      guard current === call, call.pendingMute == id else { return }
      call.pendingMute = nil
      // A rejected unmute leaves the system muted. Never undo a local mute on a rejection.
      if call.systemMuted { controls?.setMuted(true) }
    }
  }

  func perform(_ action: ConversationAction) {
    let id = action.conversationUUID
    if let end = action as? EndConversationAction {
      // The app may already have closed this call and even begun another.
      systemEnded(id)
      end.fulfill(dateEnded: .now)
      return
    }
    guard let call = current, call.id == id else {
      action.fail()
      return
    }
    switch action {
    case let action as StartConversationAction:
      guard let start = call.start else {
        action.fail()
        return
      }
      call.start = nil
      action.fulfill(dateStarted: .now)
      send(.report(id, .conversationStartedConnecting(.now)))
      // Without this, iOS offers hold, keypad and merge controls that Noberro can't honor.
      send(.report(id, .conversationUpdated(.init(capabilities: []))))
      start.resume()
      syncMute(call)
    case let action as MuteConversationAction:
      call.systemMuted = action.isMuted
      if call.pendingMute == action.uuid {
        call.pendingMute = nil
      } else {
        call.muted = action.isMuted
        controls?.setMuted(action.isMuted)
      }
      action.fulfill()
      syncMute(call)
    default:
      action.fail()
    }
  }
}

// Deliver the manager's callbacks in order, including deactivation followed by a new activation.
extension SystemCall: ConversationManagerDelegate {
  nonisolated func conversationManagerDidBegin(_ manager: ConversationManager) {}

  nonisolated func conversationManagerDidReset(_ manager: ConversationManager) {
    DispatchQueue.main.async {
      if let call = self.current { self.systemEnded(call.id) }
    }
  }

  nonisolated func conversationManager(
    _ manager: ConversationManager, conversationChanged conversation: LiveCommunicationKit.Conversation
  ) {
    guard conversation.state == .left else { return }
    DispatchQueue.main.async { self.systemEnded(conversation.uuid) }
  }

  nonisolated func conversationManager(_ manager: ConversationManager, perform action: ConversationAction) {
    // LiveCommunicationKit hands the delegate a non-Sendable action to complete. Only the main actor touches it.
    nonisolated(unsafe) let received = action
    DispatchQueue.main.async { self.perform(received) }
  }

  nonisolated func conversationManager(_ manager: ConversationManager, timedOutPerforming action: ConversationAction) {
    let id = action.conversationUUID
    DispatchQueue.main.async { self.systemEnded(id) }
  }

  nonisolated func conversationManager(_ manager: ConversationManager, didActivate audioSession: AVAudioSession) {
    DispatchQueue.main.async { self.audioActive(true) }
  }

  nonisolated func conversationManager(_ manager: ConversationManager, didDeactivate audioSession: AVAudioSession) {
    DispatchQueue.main.async { self.audioActive(false) }
  }
}
