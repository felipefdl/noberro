import AppIntents
import NoberroKit

/// A paired computer as the intents and App Shortcuts name it. Its id is the pairing's, which stays the same when
/// the computer is paired again.
nonisolated struct ComputerEntity: AppEntity, Equatable {
  static let typeDisplayRepresentation: TypeDisplayRepresentation = "Computer"
  static let defaultQuery = ComputerQuery()

  let id: PairedLink.ID
  let name: String
  /// The first address, which tells apart two computers with the same name.
  let address: String?

  init(_ link: PairedLink) {
    id = link.id
    name = link.computerName
    address = link.hosts.first
  }

  var displayRepresentation: DisplayRepresentation {
    if let address {
      DisplayRepresentation(title: "\(name)", subtitle: "\(address)")
    } else {
      DisplayRepresentation(title: "\(name)")
    }
  }
}

/// The paired computers, read from this app's keychain, which both apps keep their pairings in: the same answer the
/// app's model has, also before the model exists.
nonisolated struct ComputerQuery: EntityQuery {
  func entities(for identifiers: [ComputerEntity.ID]) async throws -> [ComputerEntity] {
    try paired().filter { identifiers.contains($0.id) }
  }

  func suggestedEntities() async throws -> [ComputerEntity] {
    try paired()
  }

  private func paired() throws -> [ComputerEntity] {
    try DeviceKeychain().links().map(ComputerEntity.init)
  }
}
