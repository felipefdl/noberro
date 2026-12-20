import NoberroKit

/// What the talk screen shows for a conversation state: a short title, a symbol, and a tone for color.
struct TalkStatus: Equatable {
  /// The color family of a state. The title and symbol carry the same meaning without color.
  enum Tone: Equatable {
    case ready
    case waiting
    case listening
    case thinking
    case speaking
  }

  let title: String
  let symbol: String
  let tone: Tone
  /// A conversation is open or opening.
  let isLive: Bool
  /// Which level drives the meter: the microphone while listening, the voice while speaking.
  let meter: Meter

  enum Meter: Equatable {
    case none
    case input
    case output
  }

  init(_ state: ConversationState) {
    switch state {
    case .idle, .ended:
      self.init(title: "Talk", symbol: "waveform", tone: .ready, isLive: false, meter: .none)
    case .connecting, .active(.connecting):
      self.init(title: "Connecting", symbol: "ellipsis", tone: .waiting, isLive: true, meter: .none)
    case .reconnecting, .active(.reconnecting):
      self.init(title: "Reconnecting", symbol: "arrow.clockwise", tone: .waiting, isLive: true, meter: .none)
    case .active(.listening):
      self.init(title: "Listening", symbol: "mic.fill", tone: .listening, isLive: true, meter: .input)
    case .active(.thinking):
      self.init(title: "Thinking", symbol: "sparkles", tone: .thinking, isLive: true, meter: .none)
    case .active(.speaking):
      self.init(title: "Speaking", symbol: "speaker.wave.2.fill", tone: .speaking, isLive: true, meter: .output)
    }
  }

  private init(title: String, symbol: String, tone: Tone, isLive: Bool, meter: Meter) {
    self.title = title
    self.symbol = symbol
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
