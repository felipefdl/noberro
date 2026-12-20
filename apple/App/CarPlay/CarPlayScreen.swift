import AVFAudio
import CarPlay
import NoberroKit
import SwiftUI

/// Noberro in CarPlay: draws `CarPlayPlan` with a list to start a conversation and, while one is open, the voice
/// control template over it.
final class CarPlayScreen {
  private let interface: CPInterfaceController
  private let model: AppModel
  private let list = CPListTemplate(title: "Noberro", sections: [])
  private var voice: CPVoiceControlTemplate?
  private var voiceStates: [CPVoiceControlState] = []
  private var following: Task<Void, Never>?
  private var drawn: CarPlayPlan?

  init(interface: CPInterfaceController, model: AppModel) {
    self.interface = interface
    self.model = model
  }

  func connect() {
    interface.prefersDarkUserInterfaceStyle = true
    list.emptyViewTitleVariants = [CarPlayPlan.emptyTitle]
    list.emptyViewSubtitleVariants = [CarPlayPlan.emptySubtitle]
    interface.setRootTemplate(list, animated: false, completion: nil)
    if CarPlayPlan.startsOnConnect(
      state: model.conversation.state, isPaired: model.isPaired, microphone: Self.microphone)
    {
      model.start(.talk)
    }
    let model = model
    following = Task { [weak self] in
      for await plan in Observations({ Self.plan(for: model) }) {
        self?.draw(plan)
      }
    }
  }

  func disconnect() {
    following?.cancel()
    following = nil
  }

  private static func plan(for model: AppModel) -> CarPlayPlan {
    CarPlayPlan(
      state: model.conversation.state, isMuted: model.conversation.isMuted,
      conversationComputer: model.conversation.computerID, computers: model.computers, microphone: microphone)
  }

  private static var microphone: CarPlayPlan.Microphone {
    switch AVAudioApplication.shared.recordPermission {
    case .granted: .granted
    case .undetermined: .undetermined
    default: .denied
    }
  }

  private func draw(_ plan: CarPlayPlan) {
    defer { drawn = plan }
    if plan.items != drawn?.items || plan.computers != drawn?.computers {
      drawList(plan.items, computers: plan.computers)
    }
    if let voice = plan.voice {
      showVoice(voice)
    } else if voice != nil {
      self.voice = nil
      voiceStates = []
      interface.dismissTemplate(animated: true, completion: nil)
    }
  }

  private func drawList(_ items: [CarPlayPlan.Item], computers: [CarPlayPlan.Computer]) {
    let rows = items.map { item in
      let row = CPListItem(text: item.title, detailText: item.detail, image: UIImage(systemName: item.symbol))
      row.handler = { [weak self] _, completion in
        self?.start(item.start)
        completion()
      }
      return row
    }
    let computerRows = computers.map { computer in
      let row = CPListItem(
        text: computer.title, detailText: computer.detail, image: UIImage(systemName: computer.symbol))
      row.handler = { [weak self] _, completion in
        self?.model.select(computer.id)
        completion()
      }
      return row
    }
    var sections: [CPListSection] = []
    if !rows.isEmpty { sections.append(CPListSection(items: rows)) }
    if !computerRows.isEmpty {
      sections.append(
        CPListSection(items: computerRows, header: CarPlayPlan.computersHeader, sectionIndexTitle: nil))
    }
    list.updateSections(sections)
  }

  private func start(_ mode: ConversationStart) {
    guard CarPlayPlan.canStart(isPaired: model.isPaired, microphone: Self.microphone) else { return }
    model.start(mode)
  }

  private func showVoice(_ plan: CarPlayPlan.Voice) {
    let template = voice ?? presentVoice()
    if plan.buttons != drawn?.voice?.buttons {
      let buttons = plan.buttons.prefix(CPVoiceControlState.maximumActionButtonCount).map(makeButton)
      for state in voiceStates { state.actionButtons = buttons }
    }
    if template.activeStateIdentifier != plan.state.rawValue {
      template.activateVoiceControlState(withIdentifier: plan.state.rawValue)
    }
  }

  private func presentVoice() -> CPVoiceControlTemplate {
    voiceStates = CarPlayVoiceState.allCases.map { state in
      CPVoiceControlState(
        identifier: state.rawValue, titleVariants: state.titleVariants, image: Self.image(state.frames), repeats: true)
    }
    let template = CPVoiceControlTemplate(voiceControlStates: voiceStates)
    voice = template
    interface.presentTemplate(template, animated: true, completion: nil)
    return template
  }

  private func makeButton(_ button: CarPlayPlan.Button) -> CPButton {
    let configuration = UIImage.SymbolConfiguration(pointSize: 22, weight: .semibold)
    let image = UIImage(systemName: button.symbol, withConfiguration: configuration) ?? UIImage()
    let made = CPButton(image: image) { [weak self] _ in
      guard let self else { return }
      switch button {
      case .mute: model.setMuted(true)
      case .unmute: model.setMuted(false)
      case .end: model.end()
      }
    }
    made.title = button.title
    return made
  }

  /// The waveform mark, animated through `frames`. The template allows 150 by 150 points.
  private static func image(_ frames: [BarHeights]) -> UIImage? {
    let images = frames.compactMap { heights in
      let renderer = ImageRenderer(content: MarkTile(heights: heights).frame(width: 150, height: 150))
      renderer.scale = 3
      return renderer.uiImage
    }
    guard images.count > 1 else { return images.first }
    return UIImage.animatedImage(with: images, duration: Double(images.count) * 0.2)
  }
}
