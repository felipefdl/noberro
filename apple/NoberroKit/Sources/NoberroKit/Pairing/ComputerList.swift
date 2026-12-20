/// The paired computers as an app shows them, and the selected one: the computer the talk screen, its shortcuts,
/// and an intent with no computer named use.
public struct ComputerList: Equatable, Sendable {
  /// Every paired computer, in the keychain's order (by name).
  public var links: [PairedLink]
  /// The keychain's selection.
  public var selectedID: PairedLink.ID?

  public init(links: [PairedLink] = [], selectedID: PairedLink.ID? = nil) {
    self.links = links
    self.selectedID = selectedID
  }

  /// The selected computer: the selection while it is still in the list, else the first computer.
  public var selected: PairedLink? {
    link(selectedID) ?? links.first
  }

  public var isEmpty: Bool { links.isEmpty }

  public func link(_ id: PairedLink.ID?) -> PairedLink? {
    guard let id else { return nil }
    return links.first { $0.id == id }
  }

  /// One entry per computer for a switcher, in the list's order.
  public var choices: [Choice] {
    let selectedID = selected?.id
    return links.map { link in
      let sharesName = links.contains { $0.id != link.id && $0.computerName == link.computerName }
      return Choice(
        id: link.id, name: link.computerName, address: sharesName ? link.hosts.first : nil,
        isSelected: link.id == selectedID)
    }
  }

  /// A computer as a switcher lists it.
  public struct Choice: Equatable, Sendable, Identifiable {
    public let id: PairedLink.ID
    public let name: String
    /// The first address, only when another computer has the same name, so the two can be told apart.
    public let address: String?
    public let isSelected: Bool

    public init(id: PairedLink.ID, name: String, address: String?, isSelected: Bool) {
      self.id = id
      self.name = name
      self.address = address
      self.isSelected = isSelected
    }

    /// The name, with the address when it is needed.
    public var title: String {
      guard let address else { return name }
      return "\(name) (\(address))"
    }
  }
}

extension DeviceKeychain {
  /// The paired computers and the selection, read together.
  public func computers() throws(PairingError) -> ComputerList {
    ComputerList(links: try links(), selectedID: try selectedLink()?.id)
  }
}
