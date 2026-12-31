import Foundation
import NoberroKit

/// What the CarPlay screen shows for the app's state, as plain values `CarPlayScreen` draws with templates.
///
/// The category's rules live here, where tests reach them: the voice control template is up exactly while a
/// conversation is open, which is also exactly while the audio session is active; it shows status, never what was
/// said; nothing in it asks for the iPhone.
struct CarPlayPlan: Equatable {
  /// The voice control template's state while a conversation is open, or nil.
  var voice: CarPlayVoiceState?
  /// The list under it, to start a conversation. Empty when no computer is paired, which the list's empty view says.
  var items: [Item]
  /// With two or more computers, the list's second section: every computer, the selected one marked. Choosing one
  /// selects it for Talk and assistant buttons. Empty with one computer or none.
  var computers: [Computer]
  var assistants: [Assistant] = []

  struct Assistant: Equatable {
    let computer: PairedLink.ID
    let profile: AssistantProfile
    let isSelected: Bool
    let enabled: Bool

    var symbol: String { isSelected ? "checkmark.circle.fill" : "person" }
  }

  enum Button: Equatable {
    case mute
    case unmute
    case end

    var title: String {
      switch self {
      case .mute: "Mute"
      case .unmute: "Unmute"
      case .end: "End"
      }
    }

    var symbol: String {
      switch self {
      case .mute: "mic.fill"
      case .unmute: "mic.slash.fill"
      case .end: "phone.down.fill"
      }
    }
  }

  struct Item: Equatable {
    var title: String
    var detail: String?
    var symbol: String
    var start: ConversationStart
    var enabled = true
  }

  struct Computer: Equatable {
    var id: PairedLink.ID
    var title: String
    /// The first address, when another computer has the same name.
    var detail: String?
    var isSelected: Bool

    var symbol: String { isSelected ? "checkmark.circle.fill" : "desktopcomputer" }
  }

  /// The microphone permission, which CarPlay never asks for: the prompt would be on the iPhone.
  enum Microphone: Equatable {
    case granted
    case undetermined
    case denied
  }

  static let emptyTitle = "Not paired"
  static let emptySubtitle = "Noberro isn't paired with a computer yet."
  static let computersHeader = "Computers"
  static let assistantsHeader = "Assistants"

  /// `conversationComputer`: the computer of the current or last conversation. Why it ended shows only while that
  /// computer is still the selected one.
  init(
    state: ConversationState, isMuted: Bool, conversationComputer: PairedLink.ID?, computers list: ComputerList,
    microphone: Microphone, assistant: AssistantRoute?, picker: AssistantPicker? = nil, maximumItems: Int = .max
  ) {
    voice = state.isLive ? CarPlayVoiceState(state, isMuted: isMuted) : nil
    guard let selected = list.selected else {
      items = []
      computers = []
      return
    }
    let computerName = selected.computerName
    computers =
      list.links.count < 2
      ? []
      : list.choices.map { Computer(id: $0.id, title: $0.name, detail: $0.address, isSelected: $0.isSelected) }
    if !state.isLive, let picker, picker.hasMenu {
      assistants = picker.profiles.prefix(maximumItems).map {
        Assistant(computer: selected.id, profile: $0, isSelected: $0.id == picker.active, enabled: picker.canChoose)
      }
    }
    var detail: String?
    if let failure = picker?.failure {
      detail = failure
    } else if microphone != .granted {
      detail = "Microphone not allowed"
    } else if case .ended(let end) = state, conversationComputer == selected.id {
      detail = ConversationWording.endReason(end, computerName: computerName)
    }
    if let assistant, assistant.profile == nil {
      items = [
        Item(
          title: assistant.title, detail: picker?.failure ?? computerName, symbol: "waveform", start: .talk,
          enabled: false)
      ]
      return
    }
    let confirmedName = picker.flatMap { $0.active == nil ? nil : $0.title }
    let name = assistant?.profile?.name ?? confirmedName ?? computerName
    items = [Item(title: "Talk to \(name)", detail: detail, symbol: "waveform", start: .talk)]
    for button in assistant?.buttons ?? [] {
      items.append(Item(title: button.name, detail: nil, symbol: "play.fill", start: .button(button.id)))
    }
  }

  /// Whether the audio session belongs to an open conversation, the only time the category allows it.
  var holdsAudioSession: Bool { voice != nil }

  /// Opening Noberro in CarPlay starts a conversation at once, when one can start without the iPhone.
  static func startsOnConnect(state: ConversationState, isPaired: Bool, microphone: Microphone) -> Bool {
    isPaired && microphone == .granted && !state.isLive
  }

  /// A start chosen from the list goes ahead only when it needs nothing from the iPhone.
  static func canStart(isPaired: Bool, microphone: Microphone) -> Bool {
    isPaired && microphone == .granted
  }
}

/// The voice control template's five states. CarPlay reads a state's buttons once, before the template is on screen,
/// so what the buttons offer follows from the state alone: muted is a state of its own, whatever the voice does.
enum CarPlayVoiceState: String, CaseIterable {
  case connecting
  case listening
  case muted
  case thinking
  case speaking

  init(_ state: ConversationState, isMuted: Bool) {
    switch state {
    case .active(.listening): self = isMuted ? .muted : .listening
    case .active(.thinking): self = isMuted ? .muted : .thinking
    case .active(.speaking): self = isMuted ? .muted : .speaking
    default: self = .connecting
    }
  }

  var buttons: [CarPlayPlan.Button] {
    switch self {
    case .connecting: [.end]
    case .listening, .thinking, .speaking: [.mute, .end]
    case .muted: [.unmute, .end]
    }
  }

  var titleVariants: [String] {
    switch self {
    case .connecting: ["Connecting"]
    case .listening: ["Listening"]
    case .muted: ["Muted"]
    case .thinking: ["Thinking"]
    case .speaking: ["Speaking"]
    }
  }

  /// The waveform mark's frames for the state's animated image.
  var frames: [BarHeights] {
    switch self {
    case .connecting: [0.3, 0.4, 0.5, 0.4].map(BarHeights.scaled)
    case .listening: [0.4, 0.7, 1, 0.6, 0.8, 0.5].map(BarHeights.scaled)
    case .muted: [.flat]
    case .thinking:
      (0..<6).map { step in
        let wave = (0..<5).map { index in 0.1 + 0.2 * (0.5 + 0.5 * sin(Double(step - index) * 1.05)) }
        return BarHeights(first: wave[0], second: wave[1], middle: wave[2], fourth: wave[3], fifth: wave[4])
      }
    case .speaking: [0.6, 1, 0.75, 0.9, 0.5, 0.85].map(BarHeights.scaled)
    }
  }
}
