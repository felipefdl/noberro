import NoberroKit
import Testing

@testable import NoberroWatch

struct PairingChoiceTests {
  private let office = CompanionComputer(id: Sample.office.id, name: "Office")
  private let studio = CompanionComputer(id: Sample.studio.id, name: "Studio")
  private let attic = CompanionComputer(id: "attic", name: "Attic")

  @Test func `the one computer this watch does not have is paired at once`() {
    #expect(PairingChoice(phone: [office, studio], paired: [Sample.studio]) == .pair(office))
    #expect(PairingChoice(phone: [studio], paired: []) == .pair(studio))
  }

  @Test func `several new computers are offered in the iPhone's order`() {
    #expect(PairingChoice(phone: [attic, office, studio], paired: [Sample.office]) == .choose([attic, studio]))
  }

  @Test func `an iPhone with no computers is told apart from one whose computers are all here`() {
    #expect(PairingChoice(phone: [], paired: [Sample.studio]) == .phoneHasNone)
    #expect(PairingChoice(phone: [studio], paired: [Sample.studio, Sample.office]) == .allPaired)
  }
}
