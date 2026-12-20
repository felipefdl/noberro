import NoberroKit
import Testing

struct ComputerListTests {
  private let office = PairedLink(
    id: "office", computerName: "Office", hosts: ["office.local"], port: 7457, deviceID: "a")
  private let studio = PairedLink(
    id: "studio", computerName: "Studio", hosts: ["studio.local"], port: 7457, deviceID: "b")

  @Test func `the selection is the stored one while it is paired`() {
    #expect(ComputerList(links: [office, studio], selectedID: "studio").selected == studio)
  }

  @Test func `a selection that is gone falls back to the first computer`() {
    #expect(ComputerList(links: [office, studio], selectedID: "attic").selected == office)
    #expect(ComputerList(links: [office, studio], selectedID: nil).selected == office)
    #expect(ComputerList(links: [], selectedID: "studio").selected == nil)
  }

  @Test func `the switcher keeps the keychain's order and marks the selected computer`() {
    let choices = ComputerList(links: [office, studio], selectedID: "studio").choices
    #expect(choices.map(\.title) == ["Office", "Studio"])
    #expect(choices.map(\.isSelected) == [false, true])
  }

  @Test func `two computers with the same name are told apart by their first address`() {
    let other = PairedLink(
      id: "other", computerName: "Studio", hosts: ["10.0.0.8", "studio-2.local"], port: 7457, deviceID: "c")
    let choices = ComputerList(links: [office, studio, other], selectedID: nil).choices
    #expect(choices.map(\.title) == ["Office", "Studio (studio.local)", "Studio (10.0.0.8)"])
  }
}
