import Foundation
import LiveCommunicationKit
import NoberroKit
import Testing

@testable import Noberro

@MainActor
struct SystemCallTests {
  /// Deliver real framework actions in a chosen order without placing a call from the test host.
  private final class Phone: SystemCallControls {
    var actions: [ConversationAction] = []
    var events: [LiveCommunicationKit.Conversation.Event] = []
    var ends = 0
    var mutes: [Bool] = []
    var audio: [Bool] = []
    var failActivation = false
    var activations = 0
    var failures: [any Error] = []
    var rejectRequests = false
    var photoEnabled = false
    lazy var call: SystemCall = {
      let call = SystemCall(
        send: { [unowned self] command in
          switch command {
          case .request(let action, let onFailure):
            if rejectRequests {
              onFailure(CocoaError(.featureUnsupported))
            } else {
              actions.append(action)
            }
          case .report(_, let event): events.append(event)
          }
        },
        setAudioActive: { [unowned self] active in
          if active, failActivation { throw CocoaError(.featureUnsupported) }
          audio.append(active)
        },
        callerPhotoEnabled: { [unowned self] in photoEnabled })
      call.controls = self
      return call
    }()

    func end() {
      ends += 1
      call.end(.hangup)
    }

    func callAudioActivated() {
      activations += 1
    }

    /// The conversation ends itself with this reason, which reaches the call again.
    func callAudioFailed(_ error: any Error) {
      failures.append(error)
      call.end(.audioFailed)
    }

    func setMuted(_ muted: Bool) {
      mutes.append(muted)
      call.setMuted(muted)
    }

    func next<Action: ConversationAction>(_ type: Action.Type) throws -> Action {
      let action = try #require(actions.first as? Action)
      actions.removeFirst()
      return action
    }

    func start(muted: Bool = false) async throws -> UUID {
      let task = Task.immediate { try await call.start(muted: muted) }
      let action = try next(StartConversationAction.self)
      call.perform(action)
      try await task.value
      return action.conversationUUID
    }
  }

  @Test func `only calls made while the Noberro card is enabled use its phone number`() async throws {
    let phone = Phone()
    let supported = SystemCall.makeConfiguration().supportedHandleTypes
    for enabled in [false, true, false] {
      phone.photoEnabled = enabled
      let task = Task.immediate { try await phone.call.start(muted: false) }
      let start = try phone.next(StartConversationAction.self)
      #expect(start.handles.count == 1)
      let handle = try #require(start.handles.first)
      #expect(supported.contains(handle.type))
      #expect(handle.type == (enabled ? .phoneNumber : .generic))
      #expect(handle.value == (enabled ? CallerIdentity.phoneNumber : "Noberro"))
      #expect(handle.displayName == "Noberro")
      phone.call.perform(start)
      try await task.value
      phone.call.systemEnded(start.conversationUUID)
    }
  }

  @Test func `a call keeps the identity it dialed when the card changes before audio starts`() async throws {
    for enabled in [false, true] {
      let phone = Phone()
      phone.photoEnabled = enabled
      _ = try await phone.start()
      phone.photoEnabled = !enabled
      phone.call.connected()
      #expect(phone.audio.isEmpty)
      phone.call.audioActive(true)
      #expect(phone.audio == [true])
      #expect(phone.actions.isEmpty)
      #expect(phone.ends == 0)
      guard phone.events.count == 3, case .conversationStartedConnecting = phone.events[0],
        case .conversationUpdated(let update) = phone.events[1], case .conversationConnected = phone.events[2]
      else {
        Issue.record("Expected one connected call with a single capabilities update")
        return
      }
      #expect(update.localMember == nil && update.members == nil && update.activeRemoteMembers == nil)
    }
  }

  @Test func `an approved call offers no hold, keypad, merge or video controls`() async throws {
    let phone = Phone()
    _ = try await phone.start()
    let updates = phone.events.compactMap { event -> LiveCommunicationKit.Conversation.Update? in
      if case .conversationUpdated(let update) = event { update } else { nil }
    }
    #expect(updates.count == 1)
    let capabilities = try #require(updates.first?.capabilities)
    #expect(!capabilities.contains(.pausing))
    #expect(capabilities.isEmpty)
  }

  @Test func `only a granted activation of the current call reports working audio`() async throws {
    let phone = Phone()
    let task = Task.immediate { try await phone.call.start(muted: false) }
    let start = try phone.next(StartConversationAction.self)
    phone.call.audioActive(true)
    #expect(phone.activations == 0)
    phone.call.perform(start)
    try await task.value
    #expect(phone.activations == 0)
    phone.call.audioActive(true)
    #expect(phone.activations == 1)
    phone.call.audioActive(false)
    #expect(phone.activations == 1)
    phone.call.audioActive(true)
    #expect(phone.activations == 2)
    phone.call.systemEnded(start.conversationUUID)
    phone.call.audioActive(true)
    #expect(phone.activations == 2)
    #expect(phone.failures.isEmpty)
  }

  @Test func `a system hangup stops audio and ends voice once without requesting another end`() async throws {
    let phone = Phone()
    let id = try await phone.start()
    #expect(SystemCall.makeConfiguration().includesConversationInRecents)
    #expect(phone.audio.isEmpty)
    phone.call.connected()
    phone.call.audioActive(true)
    phone.call.perform(EndConversationAction(conversationUUID: id))
    phone.call.systemEnded(id)
    phone.call.audioActive(true)
    #expect(phone.actions.isEmpty)
    #expect(phone.audio == [true, false])
    #expect(phone.ends == 1)
    _ = try await phone.start()
    phone.call.perform(EndConversationAction(conversationUUID: id))
    #expect(phone.ends == 1)
  }

  @Test func `a rejected start lets the next voice conversation place a fresh call`() async throws {
    let phone = Phone()
    phone.rejectRequests = true
    await #expect(throws: CocoaError.self) { try await phone.call.start(muted: false) }
    #expect(phone.audio.isEmpty)
    #expect(phone.events.isEmpty)
    phone.rejectRequests = false
    let id = try await phone.start()
    phone.call.perform(EndConversationAction(conversationUUID: id))
    #expect(phone.ends == 1)
  }

  @Test func `an app hangup can finish in iOS after the next conversation starts`() async throws {
    let phone = Phone()
    let first = try await phone.start()
    phone.call.end(.hangup)
    let end = try phone.next(EndConversationAction.self)
    #expect(end.conversationUUID == first)
    let second = try await phone.start()
    phone.call.perform(end)
    phone.call.perform(MuteConversationAction(conversationUUID: first, isMuted: true))
    #expect(phone.ends == 0)
    #expect(phone.mutes.isEmpty)
    phone.call.perform(EndConversationAction(conversationUUID: second))
    #expect(phone.ends == 1)
  }

  @Test func `hanging up before start approval cancels dialing and rejects late approval`() async throws {
    let phone = Phone()
    let task = Task.immediate { try await phone.call.start(muted: false) }
    let start = try phone.next(StartConversationAction.self)
    phone.call.end(.hangup)
    await #expect(throws: CancellationError.self) { try await task.value }
    phone.call.perform(start)
    phone.call.audioActive(true)
    #expect(phone.events.isEmpty)
    #expect(phone.audio.isEmpty)
  }

  @Test func `mute from the system does not echo and a late unmute cannot open the mic`() async throws {
    let phone = Phone()
    let id = try await phone.start()
    phone.call.perform(MuteConversationAction(conversationUUID: id, isMuted: true))
    #expect(phone.mutes == [true])
    phone.call.setMuted(false)
    let unmute = try phone.next(MuteConversationAction.self)
    #expect(!unmute.isMuted)
    phone.call.setMuted(true)
    phone.call.perform(unmute)
    let mute = try phone.next(MuteConversationAction.self)
    #expect(mute.isMuted)
    phone.call.perform(mute)
    #expect(phone.mutes == [true])
    phone.call.perform(MuteConversationAction(conversationUUID: id, isMuted: false))
    #expect(phone.mutes == [true, false])
  }

  @Test func `an interruption pauses audio but only the computer ending the stream closes the call`() async throws {
    let phone = Phone()
    let id = try await phone.start(muted: true)
    let mute = try phone.next(MuteConversationAction.self)
    #expect(mute.conversationUUID == id && mute.isMuted)
    phone.call.perform(mute)
    phone.call.audioActive(true)
    phone.call.connected()
    phone.call.audioActive(false)
    phone.call.audioActive(true)
    phone.call.end(.ended)
    #expect(phone.audio == [true, false, true, false])
    #expect(phone.ends == 0)
    guard phone.events.count == 4, case .conversationStartedConnecting = phone.events[0],
      case .conversationUpdated = phone.events[1], case .conversationConnected = phone.events[2],
      case .conversationEnded(_, .remoteEnded) = phone.events[3]
    else {
      Issue.record("Expected one outgoing call ending remotely")
      return
    }
  }

  @Test func `a failed engine activation ends the call once and hands over the original error`() async throws {
    for resumed in [false, true] {
      let phone = Phone()
      let id = try await phone.start()
      if resumed {
        phone.call.audioActive(true)
        phone.call.audioActive(false)
      }
      phone.failActivation = true
      phone.call.audioActive(true)
      phone.call.audioActive(true)
      phone.call.systemEnded(id)
      #expect(phone.failures.count == 1)
      #expect((phone.failures.first as? CocoaError)?.code == .featureUnsupported)
      #expect(phone.activations == (resumed ? 1 : 0))
      #expect(phone.ends == 0)
      #expect(phone.actions.isEmpty)
      #expect(phone.audio.last == false)
      let endings = phone.events.filter { if case .conversationEnded = $0 { true } else { false } }
      #expect(endings.count == 1)
      guard case .conversationEnded(_, .failed) = endings.first else {
        Issue.record("Expected a failed call")
        return
      }
    }
  }
}
