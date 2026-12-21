import Foundation
import NoberroKit
import Observation

/// One draft per computer. The text stays editable while the computer decides whether to accept the turn.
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
