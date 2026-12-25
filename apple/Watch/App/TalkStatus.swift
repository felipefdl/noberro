import NoberroKit

/// What the talk screen shows for a conversation state: a short title, a symbol and what it does, and a tone for
/// color.
struct TalkStatus: Equatable {
  /// The color family of a state. The title and symbol carry the same meaning without color.
  enum Tone: Equatable, CaseIterable {
    case ready
    case waiting
    case listening
    case thinking
    case speaking
  }

  /// What the symbol does while the screen animates. Phases with a meter keep it still: the orb's level moves
  /// instead, so one thing moves at a time.
  enum SymbolMotion: Equatable {
    case still
    /// The symbol's layers light up in turn: waiting for the computer.
    case progress
    /// The symbol turns: finding the computer again.
    case rotate
    /// The symbol breathes: the computer is working on an answer.
    case breathe
  }

  let title: String
  let symbol: String
  let symbolMotion: SymbolMotion
  let tone: Tone
  /// A conversation is open or opening.
  let isLive: Bool
  /// Which level drives the meter: the microphone while listening unmuted, the voice while speaking.
  let meter: Meter

  enum Meter: Equatable {
    case none
    case input
    case output
  }

  /// Muting changes only the listening phase: the other phases don't show the microphone.
  init(_ state: ConversationState, isMuted: Bool = false) {
    switch state {
    case .idle, .ended:
      self.init(title: "Talk", symbol: "waveform", motion: .still, tone: .ready, isLive: false, meter: .none)
    case .connecting, .active(.connecting):
      self.init(title: "Connecting", symbol: "ellipsis", motion: .progress, tone: .waiting, isLive: true, meter: .none)
    case .reconnecting, .active(.reconnecting):
      self.init(
        title: "Reconnecting", symbol: "arrow.clockwise", motion: .rotate, tone: .waiting, isLive: true, meter: .none)
    case .active(.listening) where isMuted:
      self.init(title: "Muted", symbol: "mic.slash.fill", motion: .still, tone: .waiting, isLive: true, meter: .none)
    case .active(.listening):
      self.init(title: "Listening", symbol: "mic.fill", motion: .still, tone: .listening, isLive: true, meter: .input)
    case .active(.thinking):
      self.init(title: "Thinking", symbol: "sparkles", motion: .breathe, tone: .thinking, isLive: true, meter: .none)
    case .active(.speaking):
      self.init(
        title: "Speaking", symbol: "speaker.wave.2.fill", motion: .still, tone: .speaking, isLive: true, meter: .output)
    }
  }

  private init(title: String, symbol: String, motion: SymbolMotion, tone: Tone, isLive: Bool, meter: Meter) {
    self.title = title
    self.symbol = symbol
    self.symbolMotion = motion
    self.tone = tone
    self.isLive = isLive
    self.meter = meter
  }

  /// The meter's level for these levels, 0...1.
  func level(_ levels: AudioLevels) -> Double {
    switch meter {
    case .none: 0
    case .input: Double(levels.input)
    case .output: Double(levels.output)
    }
  }
}
