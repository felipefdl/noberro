import NoberroKit
import Testing

@testable import Noberro

struct CarPlayPlanTests {
  private let studio = PairedLink(
    id: "studio", computerName: "Studio", hosts: ["studio.local"], port: 7457, deviceID: "a")
  private let office = PairedLink(
    id: "office", computerName: "Office", hosts: ["office.local"], port: 7457, deviceID: "b")

  private func plan(
    _ state: ConversationState, muted: Bool = false, paired: Bool = true,
    microphone: CarPlayPlan.Microphone = .granted
  ) -> CarPlayPlan {
    CarPlayPlan(
      state: state, isMuted: muted, conversationComputer: "studio",
      computers: ComputerList(links: paired ? [studio] : [], selectedID: "studio"), microphone: microphone,
      assistant: .available(
        AssistantProfile(id: "coding", name: "Coding"),
        buttons: [
          AssistantButton(id: "summary", name: "Summary"), AssistantButton(id: "news", name: "News"),
          AssistantButton(id: "schedule", name: "Schedule"),
        ]))
  }

  @Test func `the voice control template and the audio session are up exactly while a conversation is open`() {
    for state: ConversationState in [.connecting, .reconnecting, .active(.listening), .active(.speaking)] {
      #expect(plan(state).voice != nil)
      #expect(plan(state).holdsAudioSession)
    }
    for state: ConversationState in [.idle, .ended(ConversationEnd(reason: .hangup))] {
      #expect(plan(state).voice == nil)
      #expect(!plan(state).holdsAudioSession)
    }
  }

  @Test func `the voice states follow the session and the mute`() {
    #expect(plan(.connecting).voice == .connecting)
    #expect(plan(.active(.connecting)).voice == .connecting)
    #expect(plan(.reconnecting).voice == .connecting)
    #expect(plan(.active(.listening)).voice == .listening)
    #expect(plan(.active(.thinking)).voice == .thinking)
    #expect(plan(.active(.speaking)).voice == .speaking)
    for phase: ConversationState in [.active(.listening), .active(.thinking), .active(.speaking)] {
      #expect(plan(phase, muted: true).voice == .muted, "only the muted state offers Unmute")
    }
    #expect(CarPlayVoiceState.allCases.count <= 5, "the template takes five states at most")
  }

  @Test func `the voice template offers mute or unmute, then end`() {
    #expect(plan(.active(.listening)).voice?.buttons == [.mute, .end])
    #expect(plan(.active(.speaking), muted: true).voice?.buttons == [.unmute, .end])
    #expect(plan(.connecting).voice?.buttons == [.end])
    #expect(CarPlayPlan.Button.end.symbol == "phone.down.fill")
  }

  @Test func `the list starts again and says why the last conversation ended`() {
    let ended = plan(.ended(ConversationEnd(reason: .connectionLost)))
    #expect(ended.items.map(\.start) == [.talk, .button("summary"), .button("news"), .button("schedule")])
    #expect(ended.items.first?.detail == "The connection to Studio was lost.")
    #expect(plan(.ended(ConversationEnd(reason: .hangup))).items.first?.detail == nil)
  }

  @Test func `an unpaired app shows the empty list and asks nothing of the driver`() {
    #expect(plan(.idle, paired: false).items.isEmpty)
    #expect(!CarPlayPlan.emptySubtitle.contains("iPhone"))
    #expect(!CarPlayPlan.startsOnConnect(state: .idle, isPaired: false, microphone: .granted))
  }

  @Test func `CarPlay starts by itself only when nothing on the iPhone is needed`() {
    #expect(CarPlayPlan.startsOnConnect(state: .idle, isPaired: true, microphone: .granted))
    #expect(!CarPlayPlan.startsOnConnect(state: .active(.listening), isPaired: true, microphone: .granted))
    #expect(!CarPlayPlan.startsOnConnect(state: .idle, isPaired: true, microphone: .undetermined))
    #expect(!CarPlayPlan.canStart(isPaired: true, microphone: .denied))
    #expect(plan(.idle, microphone: .undetermined).items.first?.detail == "Microphone not allowed")
  }

  @Test func `profiles without buttons offer only Talk`() {
    let list = ComputerList(links: [studio], selectedID: studio.id)
    let home = CarPlayPlan(
      state: .idle, isMuted: false, conversationComputer: nil, computers: list,
      microphone: .granted, assistant: .available(AssistantProfile(id: "home", name: "Home"), buttons: []))
    #expect(home.items.map(\.start) == [.talk])
    let empty = CarPlayPlan(
      state: .idle, isMuted: false, conversationComputer: nil, computers: list,
      microphone: .granted, assistant: .noAssistant)
    #expect(empty.items.first?.title == "No assistant")
    #expect(empty.items.first?.enabled == false)
  }

  @Test func `one computer lists no computers`() {
    #expect(plan(.idle).computers.isEmpty)
    #expect(plan(.idle).items.first?.title == "Talk to Coding")
  }

  @Test func `two computers are listed with the selected one marked, and Talk goes to it`() {
    let plan = CarPlayPlan(
      state: .idle, isMuted: false, conversationComputer: nil,
      computers: ComputerList(links: [office, studio], selectedID: "studio"), microphone: .granted, assistant: nil)
    #expect(plan.computers.map(\.title) == ["Office", "Studio"])
    #expect(plan.computers.map(\.isSelected) == [false, true])
    #expect(plan.items.first?.title == "Talk to Studio")
  }

  @Test func `why a conversation ended shows only with its computer selected`() {
    let lost = ConversationState.ended(ConversationEnd(reason: .connectionLost))
    let plan = CarPlayPlan(
      state: lost, isMuted: false, conversationComputer: "studio",
      computers: ComputerList(links: [office, studio], selectedID: "office"), microphone: .granted, assistant: nil)
    #expect(plan.items.first?.title == "Talk to Office")
    #expect(plan.items.first?.detail == nil)
  }
}
