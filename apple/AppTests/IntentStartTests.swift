import AppIntents
import Foundation
import Intents
import NoberroKit
import Synchronization
import Testing
import UIKit

@testable import Noberro

/// A phone that can talk at once, and keeps the calls the intents ask of it.
private final class PairedPhone: ConversationCommands {
  nonisolated struct Call: Equatable, Sendable {
    let mode: ConversationStart
    let computer: PairedLink
  }

  let pairedComputers: [PairedLink]
  let selectedComputer: PairedLink?
  let liveComputer: PairedLink? = nil
  let needsForegroundToStart = false
  private(set) var calls: [Call] = []

  init(computers: [PairedLink], selected: PairedLink) {
    pairedComputers = computers
    selectedComputer = selected
  }

  func startFromIntent(_ mode: ConversationStart, with computer: PairedLink) async throws {
    calls.append(Call(mode: mode, computer: computer))
  }

  func endConversation() async {}

  func setMutedShowingActivity(_ muted: Bool) async {}
}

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

  @Test func `button suggestions keep profile order and saved ids use the current names`() async throws {
    let query = ButtonQuery {
      [
        AssistantButton(id: "news", name: "Daily news"), AssistantButton(id: "lights", name: "Lights"),
        AssistantButton(id: "music", name: "Music"),
      ]
    }
    #expect(try await query.suggestedEntities().map(\.id) == ["news", "lights", "music"])
    #expect(try await query.entities(for: ["music", "news"]).map(\.name) == ["Music", "Daily news"])
    let empty = ButtonQuery { [] }
    #expect(try await empty.suggestedEntities().isEmpty)
    await #expect(throws: ConversationIntentError.buttonUnavailable) {
      try await empty.entities(for: ["news"])
    }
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

  // One test for both runs: they share `IntentHost`, and tests run in parallel.
  @Test func `Talk calls the computer last used, or the one saved in the shortcut`() async throws {
    let phone = PairedPhone(computers: [office, studio], selected: studio)
    let app = IntentHost.commands
    IntentHost.commands = phone
    defer { IntentHost.commands = app }

    _ = try await StartConversationIntent().perform()
    #expect(phone.calls == [.init(mode: .talk, computer: studio)])

    let saved = StartConversationIntent()
    saved.computer = ComputerEntity(office)
    _ = try await saved.perform()
    #expect(phone.calls.dropFirst() == [.init(mode: .talk, computer: office)])

    let run = RunButtonIntent()
    run.button = ButtonEntity(AssistantButton(id: "summary", name: "Summary"))
    _ = try await run.perform()
    #expect(phone.calls.last == .init(mode: .button("summary"), computer: studio))
  }

  @Test func `Talk is an audio call to Noberro without being asked`() {
    let intent = StartConversationIntent()
    let person =
      switch intent.destination {
      case .person(let recipient): recipient.person
      }
    #expect(intent.audioVisualMode == .audio)
    #expect(person.name == .displayName(CallerIdentity.name))
    #expect(person.identifier == .applicationDefined("noberro"))
    #expect(person.handle == nil)
    #expect(person.aliases.isEmpty)
  }

  @Test func `ending during startup doesn't show a shortcut error`() {
    #expect(VoiceStartError(ConversationEnd(reason: .hangup), computerName: studio.computerName) == nil)
    #expect(VoiceStartError(ConversationEnd(reason: .ended), computerName: studio.computerName) == nil)
  }

  @Test func `an audio failure reaches the shortcut with its explanation`() throws {
    let failure = ConversationEnd(reason: .audioFailed, message: "Microphone unavailable.")
    let error = try #require(VoiceStartError(failure, computerName: studio.computerName))
    #expect(String(localized: error.localizedStringResource).contains("Microphone unavailable."))
  }

  private func person(
    _ handle: String, _ type: INPersonHandleType = .unknown, displayName: String? = nil
  ) -> INPerson {
    INPerson(
      personHandle: INPersonHandle(value: handle, type: type), nameComponents: nil, displayName: displayName,
      image: nil, contactIdentifier: nil, customIdentifier: nil)
  }

  private func call(
    _ contacts: [INPerson]?, callingBack record: INCallRecord? = nil, capability: INCallCapability = .audioCall
  ) -> INStartCallIntent {
    INStartCallIntent(
      callRecordFilter: nil, callRecordToCallBack: record, audioRoute: .unknown, destinationType: .normal,
      contacts: contacts, callCapability: capability)
  }

  private func hasAudioContact(_ contacts: [INPerson]?) -> Bool {
    INInteraction(intent: call(contacts), response: nil).hasNoberroAudioContact
  }

  private nonisolated struct CallOutcome: Equatable, Sendable {
    let code: INStartCallIntentResponseCode
    let activityType: String?

    static let continuesInApp = CallOutcome(
      code: .continueInApp, activityType: NSStringFromClass(INStartCallIntent.self))
    static let fails = CallOutcome(code: .failure, activityType: nil)
  }

  /// Every response the app's own handler gives before returning; empty when it never answers.
  private func outcomes(of intent: INStartCallIntent) throws -> [CallOutcome] {
    let app = UIApplication.shared
    let dispatched = app.delegate?.application?(app, handlerFor: intent)
    let handler = try #require(dispatched as? any INStartCallIntentHandling)
    let outcomes = Mutex<[CallOutcome]>([])
    handler.handle(intent: intent) { @Sendable response in
      let outcome = CallOutcome(code: response.code, activityType: response.userActivity?.activityType)
      outcomes.withLock { $0.append(outcome) }
    }
    return outcomes.withLock { $0 }
  }

  @Test(
    arguments: [
      (CallerIdentity.name, .unknown),
      (CallerIdentity.phoneNumber, .phoneNumber),
      ("\(CallerIdentity.phoneNumber.prefix(3))-\(CallerIdentity.phoneNumber.dropFirst(3))", .phoneNumber),
    ] as [(String, INPersonHandleType)])
  func `a Noberro entry in Recents redials Noberro`(handle: String, type: INPersonHandleType) throws {
    let noberro = person(handle, type)
    #expect(try outcomes(of: call([noberro])) == [.continuesInApp])
    #expect(hasAudioContact([noberro]))

    let record = INCallRecord(
      __identifier: "recent", dateCreated: nil, callRecordType: .outgoing, callCapability: .audioCall,
      callDuration: nil, unseen: nil, participants: [noberro], numberOfCalls: nil, isCallerIdBlocked: nil)
    #expect(try outcomes(of: call(nil, callingBack: record)) == [.continuesInApp])
  }

  @Test func `another number named Noberro is not a redial`() throws {
    let other = person("5550101", .phoneNumber, displayName: CallerIdentity.name)
    #expect(try outcomes(of: call([other])) == [.fails])
    #expect(!hasAudioContact([other]))
  }

  @Test func `a call without exactly one target is not a redial`() throws {
    let noberro = person(CallerIdentity.name)
    #expect(try outcomes(of: call(nil)) == [.fails])
    #expect(try outcomes(of: call([])) == [.fails])
    #expect(try outcomes(of: call([noberro, person("5550101", .phoneNumber)])) == [.fails])
    #expect(!hasAudioContact(nil))
    #expect(!hasAudioContact([]))
    #expect(!hasAudioContact([noberro, person("5550101", .phoneNumber)]))
  }

  @Test func `a video call is not a redial`() throws {
    #expect(try outcomes(of: call([person(CallerIdentity.name)], capability: .videoCall)) == [.fails])
  }
}
