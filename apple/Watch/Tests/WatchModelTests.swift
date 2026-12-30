import Foundation
import NoberroKit
import Testing

@testable import NoberroWatch

@MainActor
struct WatchModelTests {
  @Test func `the watch reads assistant buttons before opening voice and forgets it on selection`() async {
    let client = FakePairingClient([Sample.studio, Sample.office], selected: Sample.studio)
    let model = Sample.model(client: client)
    await model.refreshAssistant()
    #expect(model.assistant?.buttons == [AssistantButton(id: "summary", name: "Summary")])
    model.select(Sample.office.id)
    #expect(model.assistant == nil)
    client.route = .noAssistant
    await model.refreshAssistant()
    #expect(model.assistant == .noAssistant)
    #expect(!model.isLive && model.selected == Sample.office)
  }

  // MARK: Pairing the first computer

  @Test func `pairing through the iPhone stores the computer and selects it`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneStudio]
    let model = Sample.model(client: client)

    await model.pairThroughPhone()

    #expect(model.selected?.computerName == "Studio")
    #expect(model.pairing == .idle)
    #expect(client.offerRequests == [Sample.studio.id])
    #expect(client.pairedOffers.map(\.hosts) == [["studio.local"]])
  }

  @Test func `an unreachable computer is named in the failure`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneStudio]
    client.pairError = PairingError.unreachable("timed out")
    let model = Sample.model(client: client)

    await model.pairThroughPhone()

    #expect(model.selected == nil)
    #expect(
      model.pairing
        == .failed(
          "This watch can't reach Studio. Join the watch to the computer's network, or keep your iPhone nearby."))
  }

  @Test func `a phone without the app is told apart from an unreachable phone`() async {
    let client = FakePairingClient()
    client.phoneError = CompanionPairingError.phoneUnreachable
    client.isPhoneAppInstalled = false
    let model = Sample.model(client: client)

    await model.pairThroughPhone()

    #expect(model.pairing == .failed("Install Noberro on your iPhone and pair it with your computer first."))
  }

  @Test func `an iPhone without local network access says so, and pairing again works once it is on`() async {
    let client = FakePairingClient()
    client.phoneError = CompanionPairingError.phoneLocalNetworkDenied
    let model = Sample.model(client: client)

    await model.pairThroughPhone()

    guard case .failed(let message) = model.pairing else {
      Issue.record("expected a failure")
      return
    }
    #expect(message.contains("Settings, Privacy & Security, Local Network"))

    client.phoneError = nil
    client.phone = [Sample.phoneStudio]
    await model.pairThroughPhone()
    #expect(model.selected?.computerName == "Studio")
    #expect(model.pairing == .idle)
  }

  // MARK: Pairing another computer

  @Test func `one new computer on the iPhone is paired at once and selected`() async {
    let client = FakePairingClient([Sample.studio], selected: Sample.studio)
    client.phone = [Sample.phoneOffice, Sample.phoneStudio]
    let changes = Tally()
    let model = Sample.model(client: client) { changes.count += 1 }

    await model.pairThroughPhone()

    #expect(client.offerRequests == [Sample.office.id])
    #expect(model.selected == Sample.office)
    #expect(model.computers.links.map(\.computerName) == ["Office", "Studio"])
    #expect(model.pairing == .idle)
    #expect(changes.count == 2, "at launch and when Office was added")
  }

  @Test func `several new computers are offered by name, and the one picked is paired`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneOffice, Sample.phoneStudio]
    let model = Sample.model(client: client)

    await model.pairThroughPhone()
    #expect(model.pairing == .choosing([Sample.phoneOffice.computer, Sample.phoneStudio.computer]))
    #expect(model.isChoosingComputer)
    #expect(client.offerRequests.isEmpty)

    await model.pair(Sample.phoneStudio.computer)
    #expect(client.offerRequests == [Sample.studio.id])
    #expect(model.selected == Sample.studio)
    #expect(model.computers.links == [Sample.studio])
    #expect(!model.isChoosingComputer)
  }

  @Test func `closing the choice pairs nothing`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneOffice, Sample.phoneStudio]
    let model = Sample.model(client: client)

    await model.pairThroughPhone()
    model.isChoosingComputer = false

    #expect(model.pairing == .idle)
    #expect(model.selected == nil)
  }

  @Test func `no new computer on the iPhone says what to do`() async {
    let client = FakePairingClient([Sample.studio], selected: Sample.studio)
    client.phone = [Sample.phoneStudio]
    let model = Sample.model(client: client)

    await model.pairThroughPhone()
    #expect(model.pairing == .failed(Messages.allComputersPaired))

    client.phone = []
    await model.pairThroughPhone()
    #expect(
      model.pairing == .failed("Noberro on your iPhone isn't paired with a computer. Pair it first, then try again."))
    #expect(model.selected == Sample.studio)
  }

  @Test func `a failure while paired keeps the selected computer and can be left`() async {
    let client = FakePairingClient([Sample.studio], selected: Sample.studio)
    client.phone = [Sample.phoneStudio, Sample.phoneOffice]
    client.pairError = PairingError.unreachable("timed out")
    let model = Sample.model(client: client)

    await model.pairThroughPhone()

    #expect(
      model.pairing
        == .failed(
          "This watch can't reach Office. Join the watch to the computer's network, or keep your iPhone nearby."))
    #expect(model.selected == Sample.studio)
    model.cancelPairing()
    #expect(model.pairing == .idle)
  }

  @Test func `a computer the iPhone no longer has is named`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneOffice, Sample.phoneStudio]
    let model = Sample.model(client: client)
    await model.pairThroughPhone()
    client.phone = [Sample.phoneOffice]

    await model.pair(Sample.phoneStudio.computer)

    #expect(
      model.pairing
        == .failed("Noberro on your iPhone is no longer paired with Studio. Pair it there again, then try again."))
  }

  // MARK: Cancelling

  @Test(.timeLimit(.minutes(1)))
  func `cancelling while the iPhone lists its computers pairs nothing, even when the list still arrives`() async {
    let client = FakePairingClient([Sample.studio], selected: Sample.studio)
    client.phone = [Sample.phoneOffice, Sample.phoneStudio]
    let list = HeldReply<[CompanionComputer]>()
    client.heldComputers = [list]
    let model = Sample.model(client: client)

    let attempt = Task { await model.pairThroughPhone() }
    await list.requested()
    #expect(model.pairing == .askingPhone)
    model.cancelPairing()
    #expect(model.pairing == .idle)
    #expect(model.selected == Sample.studio)

    list.answer(.success(client.phone.map(\.computer)))
    await attempt.value
    #expect(model.pairing == .idle)
    #expect(client.offerRequests.isEmpty)
    #expect(model.selected == Sample.studio)
    #expect(model.computers.links == [Sample.studio])
  }

  @Test(.timeLimit(.minutes(1)))
  func `cancelling while the iPhone gets an offer pairs nothing, even when the offer still arrives`() async {
    let client = FakePairingClient([Sample.studio], selected: Sample.studio)
    client.phone = [Sample.phoneOffice, Sample.phoneStudio]
    let offer = HeldReply<String>()
    client.heldOffers = [offer]
    let model = Sample.model(client: client)

    let attempt = Task { await model.pairThroughPhone() }
    await offer.requested()
    #expect(client.offerRequests == [Sample.office.id])
    #expect(model.pairing == .gettingCode(computer: "Office"))
    model.cancelPairing()
    #expect(model.pairing == .idle)
    #expect(model.selected == Sample.studio)

    offer.answer(.success(Sample.phoneOffice.offerURI))
    await attempt.value
    #expect(model.pairing == .idle)
    #expect(client.pairedOffers.isEmpty)
    #expect(model.selected == Sample.studio)
    #expect(model.computers.links == [Sample.studio])
  }

  @Test(.timeLimit(.minutes(1)))
  func `a cancelled request that ends with an error shows no failure`() async {
    let client = FakePairingClient([Sample.studio], selected: Sample.studio)
    let list = HeldReply<[CompanionComputer]>()
    client.heldComputers = [list]
    let model = Sample.model(client: client)

    let attempt = Task { await model.pairThroughPhone() }
    await list.requested()
    model.cancelPairing()
    list.answer(.failure(CancellationError()))
    await attempt.value

    #expect(model.pairing == .idle)
    #expect(model.selected == Sample.studio)
  }

  @Test(.timeLimit(.minutes(1)))
  func `a list from a cancelled attempt does not replace the retry under way`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneStudio]
    let late = HeldReply<[CompanionComputer]>()
    let current = HeldReply<[CompanionComputer]>()
    client.heldComputers = [late, current]
    let model = Sample.model(client: client)

    let cancelled = Task { await model.pairThroughPhone() }
    await late.requested()
    model.cancelPairing()
    let retry = Task { await model.pairThroughPhone() }
    await current.requested()

    late.answer(.success([Sample.phoneOffice.computer, Sample.phoneStudio.computer]))
    await cancelled.value
    #expect(model.pairing == .askingPhone)
    #expect(client.offerRequests.isEmpty)

    current.answer(.success([Sample.phoneStudio.computer]))
    await retry.value
    #expect(model.pairing == .idle)
    #expect(model.selected == Sample.studio)
    #expect(client.offerRequests == [Sample.studio.id])
  }

  @Test(.timeLimit(.minutes(1)))
  func `an offer from a cancelled attempt is not used while another computer is being paired`() async {
    let client = FakePairingClient()
    let late = HeldReply<String>()
    let current = HeldReply<String>()
    client.heldOffers = [late, current]
    let model = Sample.model(client: client)

    let cancelled = Task { await model.pair(Sample.phoneOffice.computer) }
    await late.requested()
    model.cancelPairing()
    let retry = Task { await model.pair(Sample.phoneStudio.computer) }
    await current.requested()

    late.answer(.success(Sample.phoneOffice.offerURI))
    await cancelled.value
    #expect(model.pairing == .gettingCode(computer: "Studio"))
    #expect(client.pairedOffers.isEmpty)
    #expect(model.selected == nil)

    current.answer(.success(Sample.phoneStudio.offerURI))
    await retry.value
    #expect(model.pairing == .idle)
    #expect(model.selected == Sample.studio)
    #expect(model.computers.links == [Sample.studio])
  }

  @Test(.timeLimit(.minutes(1)))
  func `a late error from a cancelled list request leaves the successful retry alone`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneStudio]
    let late = HeldReply<[CompanionComputer]>()
    client.heldComputers = [late]
    let model = Sample.model(client: client)

    let cancelled = Task { await model.pairThroughPhone() }
    await late.requested()
    model.cancelPairing()
    await model.pairThroughPhone()
    #expect(model.selected == Sample.studio)

    late.answer(.failure(CompanionPairingError.phoneUnreachable))
    await cancelled.value
    #expect(model.pairing == .idle)
    #expect(model.selected == Sample.studio)
  }

  @Test(.timeLimit(.minutes(1)))
  func `a late error from a cancelled offer request leaves the successful retry alone`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneStudio]
    let late = HeldReply<String>()
    client.heldOffers = [late]
    let model = Sample.model(client: client)

    let cancelled = Task { await model.pairThroughPhone() }
    await late.requested()
    model.cancelPairing()
    await model.pairThroughPhone()
    #expect(model.selected == Sample.studio)

    late.answer(.failure(CompanionPairingError.phoneUnreachable))
    await cancelled.value
    #expect(model.pairing == .idle)
    #expect(model.selected == Sample.studio)
  }

  @Test(.timeLimit(.minutes(1)))
  func `the choice closing after a computer was picked does not cancel its pairing`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneOffice, Sample.phoneStudio]
    let offer = HeldReply<String>()
    client.heldOffers = [offer]
    let model = Sample.model(client: client)
    await model.pairThroughPhone()
    #expect(model.isChoosingComputer)

    let attempt = Task { await model.pair(Sample.phoneOffice.computer) }
    await offer.requested()
    // The sheet writes false as it goes away.
    model.isChoosingComputer = false
    #expect(model.pairing == .gettingCode(computer: "Office"))

    offer.answer(.success(Sample.phoneOffice.offerURI))
    await attempt.value
    #expect(model.pairing == .idle)
    #expect(model.selected == Sample.office)
  }

  // MARK: Progress

  @Test(.timeLimit(.minutes(1)))
  func `a retry says what each step waits for, then nothing once paired`() async {
    let client = FakePairingClient()
    client.phoneError = CompanionPairingError.phoneUnreachable
    let model = Sample.model(client: client)
    #expect(model.pairing.status == nil)
    await model.pairThroughPhone()
    #expect(model.pairing.status == nil, "a failure has its own message")

    let list = HeldReply<[CompanionComputer]>()
    let offer = HeldReply<String>()
    let pairing = HeldReply<Void>()
    client.heldComputers = [list]
    client.heldOffers = [offer]
    client.heldPairings = [pairing]

    let attempt = Task { await model.pairThroughPhone() }
    await list.requested()
    #expect(model.pairing.status == "Asking your iPhone for computers")

    list.answer(.success([Sample.phoneStudio.computer]))
    await offer.requested()
    #expect(model.pairing.status == "Getting a pairing code for Studio")

    offer.answer(.success(Sample.phoneStudio.offerURI))
    await pairing.requested()
    #expect(model.pairing.status == "Pairing with Studio")

    pairing.answer(.success(()))
    await attempt.value
    #expect(model.pairing == .idle)
    #expect(model.pairing.status == nil)
    #expect(model.selected == Sample.studio)
  }

  @Test(.timeLimit(.minutes(1)))
  func `cancelling while the computer pairs clears the step, and its late error leaves the retry's step alone`() async {
    let client = FakePairingClient()
    client.phone = [Sample.phoneStudio]
    let late = HeldReply<Void>()
    client.heldPairings = [late]
    let model = Sample.model(client: client)

    let cancelled = Task { await model.pairThroughPhone() }
    await late.requested()
    #expect(model.pairing == .registering(computer: "Studio"))
    model.cancelPairing()
    #expect(model.pairing == .idle)

    let list = HeldReply<[CompanionComputer]>()
    client.heldComputers = [list]
    let retry = Task { await model.pairThroughPhone() }
    await list.requested()
    late.answer(.failure(PairingError.unreachable("timed out")))
    await cancelled.value
    #expect(model.pairing == .askingPhone)

    list.answer(.success([Sample.phoneStudio.computer]))
    await retry.value
    #expect(model.pairing == .idle)
    #expect(model.selected == Sample.studio)
  }

  // MARK: Selecting

  @Test func `picking a computer selects it, but not while a conversation is live`() async throws {
    let client = FakePairingClient([Sample.office, Sample.studio], selected: Sample.studio)
    let transport = SilentTransport()
    let changes = Tally()
    let model = Sample.model(client: client, transport: transport) { changes.count += 1 }

    model.select(Sample.office.id)
    #expect(model.selected == Sample.office)

    model.start()
    try await waitUntil { !transport.computers.isEmpty }
    model.select(Sample.studio.id)
    #expect(model.selected == Sample.office)
    #expect(transport.computers == [Sample.office.id])
    #expect(model.computerName == "Office")
    #expect(changes.count == 1, "only at launch: selecting does not change the list")

    model.end()
    try await waitUntil { !model.isLive }
    model.select(Sample.studio.id)
    #expect(model.selected == Sample.studio)
  }

  @Test func `switching computers drops the last one's notice, but a selection that changes nothing keeps it`() {
    let client = FakePairingClient([Sample.office, Sample.studio], selected: Sample.studio)
    let model = Sample.model(client: client)
    model.conversationChanged(.ended(ConversationEnd(reason: .connectionLost)))
    let notice = "Lost the connection to Studio."
    #expect(model.endNotice == notice)

    model.select(Sample.studio.id)
    #expect(model.endNotice == notice)
    model.select("not paired")
    #expect(model.selected == Sample.studio)
    #expect(model.endNotice == notice)

    model.select(Sample.office.id)
    #expect(model.selected == Sample.office)
    #expect(model.endNotice == nil)
  }

  @Test func `starting is ignored while unpaired`() {
    let model = Sample.model(client: FakePairingClient())

    model.primaryAction()

    #expect(model.conversation.state == .idle)
  }

  // MARK: Removing

  @Test func `removing the selected computer selects the next and keeps the talk screen`() throws {
    let client = FakePairingClient([Sample.office, Sample.studio], selected: Sample.office)
    let changes = Tally()
    let model = Sample.model(client: client) { changes.count += 1 }

    try model.forgetHere()

    #expect(client.forgotten == [Sample.office.id])
    #expect(model.selected == Sample.studio)
    #expect(changes.count == 2)

    try model.forgetHere()
    #expect(model.selected == nil)
  }

  @Test func `unpairing tells the computer the watch is paired with`() async throws {
    let client = FakePairingClient([Sample.office, Sample.studio], selected: Sample.studio)
    let model = Sample.model(client: client)

    try await model.unpair()

    #expect(client.unpaired == [Sample.studio.id])
    #expect(model.selected == Sample.office)
  }

  @Test func `a failed unpair keeps the pairing until it is removed here`() async throws {
    let client = FakePairingClient([Sample.link], selected: Sample.link)
    client.unpairError = PairingError.unreachable("no route")
    let model = Sample.model(client: client)

    await #expect(throws: PairingError.self) { try await model.unpair() }
    #expect(model.selected == Sample.link)

    try model.forgetHere()
    #expect(model.selected == nil)
    #expect(client.forgotten == [Sample.link.id])
    #expect(client.unpaired.isEmpty)
  }

  @Test func `the only computer unpairing the watch returns it to pairing`() async throws {
    let client = FakePairingClient([Sample.link], selected: Sample.link)
    let model = Sample.model(client: client, failing: TalkError.rejected(status: 401, message: nil))

    model.primaryAction()
    try await waitUntil { model.selected == nil }

    #expect(client.forgotten == [Sample.link.id])
    #expect(model.pairingNotice == "Studio unpaired this watch. Pair again through your iPhone.")
    #expect(model.endNotice == nil)
  }

  @Test func `a computer unpairing the watch with others left keeps the talk screen and says which`() async throws {
    let client = FakePairingClient([Sample.office, Sample.studio], selected: Sample.studio)
    let model = Sample.model(client: client, failing: TalkError.rejected(status: 401, message: nil))

    model.start()
    try await waitUntil { model.selected == Sample.office }

    #expect(client.forgotten == [Sample.studio.id])
    #expect(model.endNotice == "Studio unpaired this watch. Pair again through your iPhone.")
    #expect(model.pairingNotice == nil)
    #expect(model.computerName == "Office")
  }

  @Test func `a removed history stream cannot unpair a different computer after a switch`() {
    let client = FakePairingClient([Sample.office, Sample.studio], selected: Sample.studio)
    let model = Sample.model(client: client)
    model.select(Sample.office.id)
    model.chatRemoved(Sample.studio.id)
    #expect(client.forgotten.isEmpty)
    model.chatRemoved(Sample.office.id)
    #expect(client.forgotten == [Sample.office.id])
    #expect(model.selected == Sample.studio)
    #expect(model.endNotice?.contains("Office") == true)
  }

  // MARK: Talking

  @Test func `talk goes to the selected computer; an unreachable one ends with a reason and keeps the pairing`()
    async throws
  {
    let client = FakePairingClient([Sample.link], selected: Sample.link)
    let transport = FailingTransport(error: TalkError.unreachable("no route"))
    let model = Sample.model(client: client, transport: transport)

    model.start()
    try await waitUntil { model.endNotice != nil }

    #expect(transport.computers == [Sample.link.id])
    #expect(model.selected == Sample.link)
    #expect(
      model.endNotice
        == "Can't reach Studio. Join the watch to the computer's network, or keep your iPhone nearby.")
  }

  @Test func `local network access turned off ends talk with that reason and keeps the pairing`() async throws {
    let client = FakePairingClient([Sample.link], selected: Sample.link)
    let model = Sample.model(client: client, failing: TalkError.localNetworkDenied)

    model.start()
    try await waitUntil { model.endNotice != nil }

    #expect(model.selected == Sample.link)
    #expect(model.endNotice == "Noberro isn't allowed on the local network, so it can't reach Studio.")
  }

  @Test func `a plain ending shows nothing`() {
    let model = Sample.model(client: FakePairingClient([Sample.link], selected: Sample.link))

    model.conversationChanged(.ended(ConversationEnd(reason: .hangup)))

    #expect(model.endNotice == nil)
    #expect(model.selected == Sample.link)
  }

  // MARK: Intents

  @Test func `an intent without a computer talks with the one last used`() async throws {
    let client = FakePairingClient([Sample.office, Sample.studio], selected: Sample.studio)
    let transport = SilentTransport()
    let model = Sample.model(client: client, transport: transport)

    try model.start(.talk, requested: nil)
    try await waitUntil { !transport.computers.isEmpty }

    #expect(transport.computers == [Sample.studio.id])
    model.end()
  }

  @Test func `an intent naming a computer selects it and talks with it`() async throws {
    let client = FakePairingClient([Sample.office, Sample.studio], selected: Sample.studio)
    let transport = SilentTransport()
    let model = Sample.model(client: client, transport: transport)

    try model.start(.talk, requested: ComputerEntity(Sample.office))
    try await waitUntil { !transport.computers.isEmpty }

    #expect(model.selected == Sample.office)
    #expect(transport.computers == [Sample.office.id])

    // The same computer again while live changes nothing; another one fails and names the one being talked with.
    try model.start(.talk, requested: ComputerEntity(Sample.office))
    #expect(throws: ConversationIntentError.talkingWith("Office")) {
      try model.start(.talk, requested: ComputerEntity(Sample.studio))
    }
    try await Task.sleep(for: .milliseconds(50))
    #expect(transport.computers == [Sample.office.id])
    #expect(model.selected == Sample.office)
    model.end()
  }

  @Test func `an intent naming a computer this watch no longer has fails and names it`() {
    let client = FakePairingClient([Sample.studio], selected: Sample.studio)
    let model = Sample.model(client: client)

    #expect(throws: ConversationIntentError.computerNotPaired("Office")) {
      try model.start(.talk, requested: ComputerEntity(Sample.office))
    }
    #expect(model.conversation.state == .idle)
  }

  @Test func `the intents' errors speak of this watch`() {
    #expect(
      String(localized: ConversationIntentError.computerNotPaired("Office").localizedStringResource)
        == "This watch is no longer paired with Office. Pair it again through your iPhone.")
    #expect(
      String(localized: ConversationIntentError.talkingWith("Office").localizedStringResource)
        == "Noberro is talking with Office. End that conversation first.")
  }

  /// Waits for the conversation's end to reach the model through observation.
  private func waitUntil(_ condition: () -> Bool) async throws {
    for _ in 0..<200 where !condition() {
      try await Task.sleep(for: .milliseconds(10))
    }
    #expect(condition())
  }
}
