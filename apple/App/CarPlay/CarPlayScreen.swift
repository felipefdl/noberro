import AVFAudio
import CarPlay
import NoberroKit
import SwiftUI
import os

/// Noberro in CarPlay: draws `CarPlayPlan` with a list to start a conversation and, while one is open, the voice
/// control template over it.
final class CarPlayScreen: NSObject, CPInterfaceControllerDelegate {
  private let interface: CPInterfaceController
  private let model: AppModel
  private let list = CPListTemplate(title: "Noberro", sections: [])
  /// The voice control template, from when it is presented until it is closed.
  private var voice: CPVoiceControlTemplate?
  private var isVoiceOnScreen = false
  /// The start that waits for the voice control template to be on screen.
  private var starting: ConversationStart?
  /// The person closed the template, and its conversation is still ending: it does not bring the template back.
  private var isClosing = false
  private var following: Task<Void, Never>?
  private var routeUpdates: Task<Void, Never>?
  private var drawn: CarPlayPlan?

  private static let log = Logger(subsystem: "git.felipefdl.noberro", category: "carplay")

  init(interface: CPInterfaceController, model: AppModel) {
    self.interface = interface
    self.model = model
    super.init()
  }

  func connect() {
    interface.delegate = self
    interface.prefersDarkUserInterfaceStyle = true
    list.emptyViewTitleVariants = [CarPlayPlan.emptyTitle]
    list.emptyViewSubtitleVariants = [CarPlayPlan.emptySubtitle]
    interface.setRootTemplate(list, animated: false) { [weak self] isInstalled, error in
      guard isInstalled else {
        Self.log.error("installing the list failed: \(error?.localizedDescription ?? "no reason", privacy: .public)")
        return
      }
      self?.follow()
    }
    model.carConnected = true
  }

  private func follow() {
    if CarPlayPlan.startsOnConnect(
      state: model.conversation.state, isPaired: model.isPaired, microphone: Self.microphone)
    {
      start(.talk)
    }
    let model = model
    routeUpdates = Task {
      for await id in Observations({ model.conversation.state.isLive ? nil : model.selected?.id }) {
        if id != nil { model.refreshProfiles() }
      }
    }
    following = Task { [weak self] in
      for await plan in Observations({ Self.plan(for: model) }) {
        self?.draw(plan)
      }
    }
  }

  func disconnect() {
    model.carConnected = false
    routeUpdates?.cancel()
    routeUpdates = nil
    following?.cancel()
    following = nil
    starting = nil
  }

  private static func plan(for model: AppModel) -> CarPlayPlan {
    CarPlayPlan(
      state: model.conversation.state, isMuted: model.conversation.isMuted,
      conversationComputer: model.conversation.computerID, computers: model.computers, microphone: microphone,
      assistant: model.assistant, picker: model.assistantPicker, maximumItems: CPListTemplate.maximumItemCount)
  }

  private static var microphone: CarPlayPlan.Microphone {
    switch AVAudioApplication.shared.recordPermission {
    case .granted: .granted
    case .undetermined: .undetermined
    default: .denied
    }
  }

  private func draw(_ plan: CarPlayPlan) {
    if plan.items != drawn?.items || plan.computers != drawn?.computers {
      drawList(plan.items, computers: plan.computers)
    }
    if plan.assistants != drawn?.assistants {
      drawAssistants(plan.assistants)
    }
    drawn = plan
    guard let state = plan.voice else {
      isClosing = false
      if starting != nil { startWhenReady() } else if voice != nil { dismissVoice() }
      return
    }
    guard !isClosing else { return }
    let template = voice ?? presentVoice()
    if template.activeStateIdentifier != state.rawValue {
      template.activateVoiceControlState(withIdentifier: state.rawValue)
    }
  }

  private func drawList(_ items: [CarPlayPlan.Item], computers: [CarPlayPlan.Computer]) {
    let rows = items.map { item in
      let row = CPListItem(text: item.title, detailText: item.detail, image: UIImage(systemName: item.symbol))
      row.isEnabled = item.enabled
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

  private weak var assistantList: CPListTemplate?

  private func drawAssistants(_ choices: [CarPlayPlan.Assistant]) {
    guard let first = choices.first else {
      list.trailingNavigationBarButtons = []
      closeAssistants()
      return
    }
    let button = CPBarButton(title: CarPlayPlan.assistantsHeader) { [weak self] _ in
      guard let self, voice == nil, interface.topTemplate === list else { return }
      let template = CPListTemplate(title: CarPlayPlan.assistantsHeader, sections: [assistantSection(choices)])
      assistantList = template
      interface.pushTemplate(template, animated: true) { installed, error in
        guard !installed else { return }
        Self.log.error("opening assistants failed: \(error?.localizedDescription ?? "no reason", privacy: .public)")
      }
    }
    button.isEnabled = first.enabled
    list.trailingNavigationBarButtons = [button]
    assistantList?.updateSections([assistantSection(choices)])
  }

  private func assistantSection(_ choices: [CarPlayPlan.Assistant]) -> CPListSection {
    let rows = choices.map { choice in
      let row = CPListItem(text: choice.profile.name, detailText: nil, image: UIImage(systemName: choice.symbol))
      row.isEnabled = choice.enabled
      row.handler = { [weak self] _, completion in
        completion()
        guard let self, voice == nil else { return }
        closeAssistants()
        Task.immediate { await model.selectProfile(choice.profile.id, on: choice.computer) }
      }
      return row
    }
    return CPListSection(items: rows)
  }

  private func closeAssistants() {
    guard let assistantList, interface.topTemplate === assistantList else { return }
    self.assistantList = nil
    interface.popTemplate(animated: true) { popped, error in
      guard !popped else { return }
      Self.log.error("closing assistants failed: \(error?.localizedDescription ?? "no reason", privacy: .public)")
    }
  }

  /// Puts the voice control template up for a conversation, which starts once CarPlay shows it: recording is allowed
  /// only with the template on screen.
  private func start(_ mode: ConversationStart) {
    guard !model.assistantInactive else { return }
    if case .button(let id) = mode {
      guard model.assistant?.buttons.contains(where: { $0.id == id }) == true else { return }
    }
    guard voice == nil, CarPlayPlan.canStart(isPaired: model.isPaired, microphone: Self.microphone) else { return }
    starting = mode
    _ = presentVoice()
  }

  /// Starts the waiting conversation once the template is on screen and the one it closed before has ended.
  private func startWhenReady() {
    guard let mode = starting, isVoiceOnScreen, !isClosing else { return }
    starting = nil
    model.start(mode)
    draw(Self.plan(for: model))
  }

  private func presentVoice() -> CPVoiceControlTemplate {
    let states = CarPlayVoiceState.allCases.map { state in
      let made = CPVoiceControlState(
        identifier: state.rawValue, titleVariants: state.titleVariants, image: Self.image(state.frames), repeats: true)
      made.actionButtons = state.buttons.map(makeButton)
      return made
    }
    let template = CPVoiceControlTemplate(voiceControlStates: states)
    voice = template
    interface.presentTemplate(template, animated: true) { [weak self] isPresented, error in
      guard let self, voice === template else { return }
      if isPresented {
        isVoiceOnScreen = true
        startWhenReady()
      } else {
        Self.log.error("presenting the voice failed: \(error?.localizedDescription ?? "no reason", privacy: .public)")
        forgetVoice()
      }
    }
    return template
  }

  private func dismissVoice() {
    forgetVoice()
    interface.dismissTemplate(animated: true) { isDismissed, error in
      guard !isDismissed else { return }
      Self.log.error("dismissing the voice failed: \(error?.localizedDescription ?? "no reason", privacy: .public)")
    }
  }

  private func forgetVoice() {
    voice = nil
    isVoiceOnScreen = false
    starting = nil
  }

  /// CarPlay's own close button takes the template away without telling the app otherwise. The conversation ends with
  /// it. Leaving for another CarPlay app also makes the template disappear, but keeps it presented.
  func templateDidDisappear(_ template: CPTemplate, animated: Bool) {
    guard template === voice, interface.presentedTemplate !== template else { return }
    forgetVoice()
    guard model.conversation.state.isLive else { return }
    isClosing = true
    model.end()
  }

  private func makeButton(_ button: CarPlayPlan.Button) -> CPButton {
    let configuration = UIImage.SymbolConfiguration(pointSize: 22, weight: .semibold)
    let image = UIImage(systemName: button.symbol, withConfiguration: configuration) ?? UIImage()
    // CarPlay runs a voice control button's handler on its connection's queue, not on the main thread.
    let made = CPButton(image: image) { @Sendable [weak self] _ in
      Task { @MainActor [weak self] in self?.press(button) }
    }
    made.title = button.title
    return made
  }

  private func press(_ button: CarPlayPlan.Button) {
    switch button {
    case .mute: model.setMuted(true)
    case .unmute: model.setMuted(false)
    case .end: model.end()
    }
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
