import Foundation
import Security
import Testing

@testable import NoberroKit

/// Several paired computers against a scripted computer at studio.local and office.local, with no network: what
/// each pairing keeps, which computer is selected, and that changing one computer leaves the others alone.
@MainActor
struct PairingsTests {
  let store = MemoryPairingStore(fixedKey: PairingFixture.key)

  func service(_ computer: ScriptedComputer) -> PairingService {
    PairingService(store: store, localNetwork: LocalNetworkAccess(heldBack: { _ in false }), requester: computer)
  }

  /// A computer for each fixture CA, answering `/v1/pair` and then `next` at its host.
  func computer(then next: ScriptedComputer.Answer? = nil) -> ScriptedComputer {
    ScriptedComputer(
      clock: ManualClock(),
      script: [
        "studio.local": [.pair(.studio)] + (next.map { [$0] } ?? []),
        "office.local": [.pair(.office)] + (next.map { [$0] } ?? []),
      ])
  }

  func pair(_ computer: PairingFixture.Computer, with scripted: ScriptedComputer) async throws -> PairedLink {
    let host = "\(computer.name.lowercased()).local"
    let offer = try PairingFixture.offer(hosts: [host], from: computer)
    return try await service(scripted).pair(with: offer, deviceName: "Jordan's iPhone")
  }

  /// A stored pairing with no key behind it, for the selection and ordering rules.
  func record(_ name: String, id: String) -> StoredPairing {
    StoredPairing(
      link: PairedLink(id: id, computerName: name, hosts: ["\(id).local"], port: 3440, deviceID: "device-\(id)"),
      keyTag: "key-\(id)", certificate: Data(), caCertificate: Data())
  }

  @Test func `two computers are listed by name, the newest selected, each with its own key and CA`() async throws {
    let scripted = computer()
    let studio = try await pair(.studio, with: scripted)
    let office = try await pair(.office, with: scripted)

    #expect(studio.id == PairingFixture.Computer.studio.id)
    #expect(office.id == PairingFixture.Computer.office.id)
    #expect(try store.sortedLinks() == [office, studio])
    #expect(try store.selected()?.link == office)

    let studioPairing = try #require(try store.pairing(studio.id))
    let officePairing = try #require(try store.pairing(office.id))
    #expect(studioPairing.keyTag != officePairing.keyTag)
    #expect(store.keyTags == [studioPairing.keyTag, officePairing.keyTag])
    let studioCA = try store.credentials(for: studioPairing).ca
    let officeCA = try store.credentials(for: officePairing).ca
    #expect(SecCertificateCopyData(studioCA) as Data == PairingFixture.data(PairingFixture.studioCA))
    #expect(SecCertificateCopyData(officeCA) as Data == PairingFixture.data(PairingFixture.officeCA))
  }

  @Test func `pairing again with a computer replaces only that computer's pairing and key`() async throws {
    let scripted = computer()
    let studio = try await pair(.studio, with: scripted)
    let office = try await pair(.office, with: scripted)
    let oldStudioKey = try #require(try store.pairing(studio.id)).keyTag
    let officeKey = try #require(try store.pairing(office.id)).keyTag

    let again = try await pair(.studio, with: scripted)

    #expect(again.id == studio.id)
    #expect(try store.pairings().count == 2)
    let newStudioKey = try #require(try store.pairing(studio.id)).keyTag
    #expect(newStudioKey != oldStudioKey)
    #expect(store.keyTags == [newStudioKey, officeKey])
    #expect(try store.pairing(office.id)?.link == office)
    #expect(try store.selected()?.link == again)
  }

  @Test func `computers sort by name as a person reads it, then by id`() throws {
    for (name, id) in [("Studio 10", "d"), ("Studio 9", "c"), ("office", "b"), ("Studio 9", "a")] {
      try store.save(record(name, id: id))
    }
    #expect(
      try store.sortedLinks().map { "\($0.computerName)/\($0.id)" } == [
        "office/b", "Studio 9/a", "Studio 9/c", "Studio 10/d",
      ])
  }

  @Test func `selection follows select and falls back to the first by name when its computer is forgotten`() throws {
    #expect(try store.selected() == nil)
    for (name, id) in [("Studio", "s"), ("Office", "o"), ("Attic", "a")] {
      try store.save(record(name, id: id))
    }
    #expect(try store.selected()?.link.id == "a")

    try store.selectPairing("o")
    #expect(try store.selected()?.link.id == "o")

    #expect(throws: PairingError.notPaired) { try store.selectPairing("gone") }
    #expect(try store.selected()?.link.id == "o")

    try store.forgetPairing("o")
    #expect(try store.selected()?.link.id == "a")
    try store.forgetPairing("a")
    #expect(try store.selected()?.link.id == "s")
  }

  @Test func `hosts, working hosts, unpairing, and forgetting touch only the named computer`() async throws {
    let scripted = computer(then: .accept)
    let studio = try await pair(.studio, with: scripted)
    let office = try await pair(.office, with: scripted)

    try store.replaceHosts([" 100.64.0.2 ", "office.local", ""], for: office.id)
    #expect(try store.pairing(office.id)?.link.hosts == ["100.64.0.2", "office.local"])
    #expect(try store.pairing(studio.id)?.link == studio)
    #expect(throws: PairingError.noHosts) { try store.replaceHosts([" "], for: office.id) }
    #expect(throws: PairingError.notPaired) { try store.replaceHosts(["attic.local"], for: "attic") }

    store.recordWorkingHost("100.64.0.2", for: office.id)
    #expect(try store.pairing(office.id)?.link.lastHost == "100.64.0.2")
    #expect(try store.pairing(studio.id)?.link.lastHost == "studio.local")

    try await service(scripted).unpair(studio.id)
    #expect(scripted.attempts.last == "studio.local")
    #expect(try store.sortedLinks().map(\.id) == [office.id])
    let officeKey = try #require(try store.pairing(office.id)).keyTag
    #expect(store.keyTags == [officeKey])
    await #expect(throws: PairingError.notPaired) { try await service(scripted).unpair(studio.id) }

    try store.forgetPairing(office.id)
    #expect(try store.pairings().isEmpty)
    #expect(store.keyTags.isEmpty)
    #expect(try store.selectedID() == nil)
  }

  @Test func `the iPhone answers the watch with its computers and an offer from the one named`() async throws {
    let scripted = computer(then: .offer)
    let studio = try await pair(.studio, with: scripted)
    let office = try await pair(.office, with: scripted)
    let phone = service(scripted)

    let list = await CompanionMessage.answer(CompanionMessage.encode(.computers), with: phone)
    #expect(
      try CompanionMessage.parseComputers(list) == [
        CompanionComputer(id: office.id, name: "Office"), CompanionComputer(id: studio.id, name: "Studio"),
      ])

    // The offer comes from the computer named, whichever is selected.
    let offer = await CompanionMessage.answer(CompanionMessage.encode(.offer(studio.id)), with: phone)
    #expect(try CompanionMessage.parseOffer(offer) == "offer from studio.local")
    #expect(try await phone.companionOfferURI(for: office.id) == "offer from office.local")
  }

  @Test func `the iPhone answers not paired for a computer it does not have, and an empty list when it has none`()
    async throws
  {
    let phone = service(computer(then: .offer))
    let offer = await CompanionMessage.answer(CompanionMessage.encode(.offer("attic")), with: phone)
    #expect(throws: CompanionPairingError.phoneNotPaired) { try CompanionMessage.parseOffer(offer) }
    await #expect(throws: PairingError.notPaired) { try await phone.companionOfferURI(for: "attic") }

    let list = await CompanionMessage.answer(CompanionMessage.encode(.computers), with: phone)
    #expect(try CompanionMessage.parseComputers(list).isEmpty)

    let unknown = await CompanionMessage.answer(Data(#"{"request":"other"}"#.utf8), with: phone)
    #expect(throws: CompanionPairingError.phone("The request was not understood.")) {
      try CompanionMessage.parseComputers(unknown)
    }
  }
}
