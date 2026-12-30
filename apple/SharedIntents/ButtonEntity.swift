import AppIntents
import NoberroKit

nonisolated struct ButtonEntity: AppEntity {
  static let typeDisplayRepresentation: TypeDisplayRepresentation = "Assistant button"
  static let defaultQuery = ButtonQuery()

  let id: String
  let name: String

  init(_ button: AssistantButton) {
    id = button.id
    name = button.name
  }

  var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)") }
}

/// Shortcuts can ask before the app's model exists. Resolve saved ids against the same live list as the picker.
nonisolated struct ButtonQuery: EntityQuery {
  private let load: @Sendable () async throws -> [AssistantButton]

  init() {
    self.init {
      let keychain = DeviceKeychain()
      guard let selected = try keychain.selectedLink() else { return [] }
      return try await PairingService(keychain: keychain).assistant(on: selected.id).buttons
    }
  }

  init(load: @escaping @Sendable () async throws -> [AssistantButton]) {
    self.load = load
  }

  func entities(for identifiers: [ButtonEntity.ID]) async throws -> [ButtonEntity] {
    guard !identifiers.isEmpty else { return [] }
    let buttons = try await load()
    return try identifiers.map { id in
      guard let button = buttons.first(where: { $0.id == id }) else {
        throw ConversationIntentError.buttonUnavailable
      }
      return ButtonEntity(button)
    }
  }

  func suggestedEntities() async throws -> [ButtonEntity] {
    try await load().map(ButtonEntity.init)
  }
}
