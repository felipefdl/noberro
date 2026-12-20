import NoberroKit
import Testing

@testable import Noberro

struct IntentStartTests {
  private let office = PairedLink(
    id: "office", computerName: "Office", hosts: ["office.local"], port: 7457, deviceID: "a")
  private let studio = PairedLink(
    id: "studio", computerName: "Studio", hosts: ["studio.local"], port: 7457, deviceID: "b")

  private func choose(
    _ requested: PairedLink?, computers: [PairedLink]? = nil, selected: PairedLink? = nil, live: PairedLink? = nil
  ) throws(ConversationIntentError) -> IntentStart {
    let computers = computers ?? [office, studio]
    return try IntentStart.choose(
      requested.map(ComputerEntity.init), computers: computers, selected: selected ?? computers.first, live: live)
  }

  @Test func `no computer named starts with the one last used`() throws {
    #expect(try choose(nil, selected: studio) == .start(studio))
  }

  @Test func `a named computer is the one started`() throws {
    #expect(try choose(office, selected: studio) == .start(office))
  }

  @Test func `nothing paired leaves pairing to the app`() throws {
    #expect(try choose(nil, computers: []) == .notPaired)
  }

  @Test func `a conversation already open with the computer is left as it is`() throws {
    #expect(try choose(nil, selected: studio, live: studio) == .alreadyLive)
    #expect(try choose(studio, selected: studio, live: studio) == .alreadyLive)
  }

  @Test func `a computer no longer paired fails naming it`() {
    #expect(throws: ConversationIntentError.computerNotPaired("Office")) {
      try choose(office, computers: [studio])
    }
  }

  @Test func `another computer while one is open fails naming the one being talked with`() {
    #expect(throws: ConversationIntentError.talkingWith("Studio")) {
      try choose(office, selected: studio, live: studio)
    }
  }
}
