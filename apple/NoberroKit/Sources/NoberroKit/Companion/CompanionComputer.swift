/// A computer the iPhone is paired with, as it tells the watch: its id (`PairedLink.id`, the same on both devices
/// for the same computer) and its name.
public struct CompanionComputer: Equatable, Hashable, Sendable, Identifiable {
  public let id: PairedLink.ID
  public let name: String

  public init(id: PairedLink.ID, name: String) {
    self.id = id
    self.name = name
  }

  init(_ link: PairedLink) {
    self.init(id: link.id, name: link.computerName)
  }
}
