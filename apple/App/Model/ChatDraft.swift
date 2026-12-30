import Foundation
import NoberroKit
import Observation

/// An unacknowledged send keeps its original draft, even if another assistant is selected before it returns.
@MainActor
final class ChatDrafts {
  private struct Key: Hashable {
    let computer: PairedLink.ID
    let profile: AssistantProfile.ID
  }

  private var drafts: [Key: ChatDraft] = [:]
  private let disconnected = ChatDraft()

  func draft(computer: PairedLink.ID?, profile: AssistantProfile.ID?) -> ChatDraft {
    guard let computer, let profile else { return disconnected }
    let key = Key(computer: computer, profile: profile)
    if let draft = drafts[key] { return draft }
    let draft = ChatDraft()
    drafts[key] = draft
    return draft
  }

  func retain(_ computers: ComputerList) {
    drafts = drafts.filter { computers.link($0.key.computer) != nil }
  }
}

/// The text stays editable while the computer decides whether to accept the turn.
@MainActor
@Observable
final class ChatDraft {
  var text = "" {
    didSet { failure = nil }
  }
  private(set) var isSending = false
  private(set) var failure: String?

  var isTooLong: Bool { text.utf8.count > 8192 }

  var canSubmit: Bool {
    !isSending && !isTooLong && text.unicodeScalars.contains { !$0.properties.isWhitespace }
  }

  func canSend(to chat: Chat) -> Bool {
    chat.isReady && !chat.isBusy && canSubmit
  }

  func send(using send: (String) async throws -> Void) async {
    guard canSubmit else { return }
    let submitted = text
    isSending = true
    failure = nil
    defer { isSending = false }
    do {
      try await send(submitted)
      if text == submitted { text = "" }
    } catch {
      failure = error.localizedDescription
    }
  }
}
