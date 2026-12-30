import Foundation

/// How a conversation opens.
public enum ConversationStart: Equatable, Sendable {
  /// Opens a conversation, or takes over the one open at the computer.
  case talk
  /// Like `talk`, and runs a button on the active assistant.
  case button(String)

  var hello: HelloStart {
    switch self {
    case .talk: .talk
    case .button(let id): .button(id)
    }
  }
}

/// Where a conversation is.
public enum ConversationState: Equatable, Sendable {
  /// No conversation yet.
  case idle
  /// Opening the stream to the computer.
  case connecting
  /// The conversation is this device's; the session is in this phase.
  case active(SessionPhase)
  /// The stream dropped; resuming the conversation for up to 20 s.
  case reconnecting
  /// The conversation is over.
  case ended(ConversationEnd)

  /// A conversation is open or opening: `start` is ignored and `end` hangs up.
  public var isLive: Bool {
    switch self {
    case .connecting, .active, .reconnecting: true
    case .idle, .ended: false
    }
  }
}

/// A clock reduced to offsets from when the conversation model was made, so any `Clock<Duration>` drives it.
struct Ticker: Sendable {
  let now: @Sendable () -> Duration
  let sleepUntil: @Sendable (Duration) async throws -> Void

  init<C: Clock<Duration>>(_ clock: C) {
    let origin = clock.now
    now = { origin.duration(to: clock.now) }
    sleepUntil = { deadline in try await clock.sleep(until: origin.advanced(by: deadline), tolerance: nil) }
  }
}

extension Array where Element == TranscriptLine {
  /// Replaces the line with the same id or inserts it in id order, keeping the newest 200. A person's words can
  /// arrive after the answer to them.
  mutating func record(_ line: TranscriptLine) {
    let previous = lastIndex { $0.id <= line.id }
    if let previous, self[previous].id == line.id {
      self[previous] = line
    } else {
      insert(line, at: previous.map { $0 + 1 } ?? 0)
      if count > 200 { removeFirst() }
    }
  }
}

/// The current answer on the device's playback clock. A slow uplink must not stall the caption.
struct SpokenCaption {
  let start: UInt64
  private(set) var line: TranscriptLine?
  private var length = 0
  private var shown = 0

  init(start: UInt64) {
    self.start = start
  }

  mutating func record(_ line: TranscriptLine) {
    if self.line?.id != line.id { shown = 0 }
    self.line = line
    length = line.text.count
  }

  /// Return a new prefix only when another word has been heard. Until the final transcript, estimate
  /// the remaining speech at the same 15 characters per second as the computer.
  mutating func advance(to position: UInt64, received: UInt64) -> TranscriptLine? {
    guard let line, position > start else { return nil }
    let estimate = line.isFinal ? 0 : UInt64(length * PlaybackQueue.sampleRate / 15)
    let duration = max(received - start, estimate)
    let count = Int(UInt64(length) * (position - start) / duration)
    guard count > shown else { return nil }
    let text = line.text
    var end = text.index(text.startIndex, offsetBy: count)
    shown = count
    while end < text.endIndex, !text[end].isWhitespace {
      text.formIndex(after: &end)
      shown += 1
    }
    return TranscriptLine(id: line.id, role: line.role, text: String(text[..<end]), isFinal: false)
  }
}

/// A voice or chat stream that stops answering must close, even if the network never reports a failure.
@MainActor
final class StreamWatchdog {
  private let ticker: Ticker
  private var lastHeard: Duration

  init(_ ticker: Ticker) {
    self.ticker = ticker
    lastHeard = ticker.now()
  }

  func heard() {
    lastHeard = ticker.now()
  }

  func watch(_ opened: any TalkChannel) async {
    while !Task.isCancelled {
      do {
        try await ticker.sleepUntil(lastHeard + Conversation.silenceLimit)
      } catch {
        return
      }
      if ticker.now() - lastHeard >= Conversation.silenceLimit {
        opened.close()
        return
      }
    }
  }
}
