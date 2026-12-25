import AppIntents

@UnionValue
enum CallDestination: Sendable {
  case person(NoberroRecipient)
}

nonisolated extension CallDestination {
  static var typeDisplayRepresentation: TypeDisplayRepresentation { "Call Destination" }
  static var caseDisplayRepresentations: [Cases: DisplayRepresentation] { [.person: "Person"] }
}

/// Noberro, the one party the app calls. It has no phone number or address, so nothing else can dial it.
@AppEntity(schema: .phone.phonePerson)
struct NoberroRecipient: AppEntity {
  /// Saved shortcuts keep this identifier, so it must not change.
  static let identifier = "noberro"
  static let defaultQuery = NoberroRecipientQuery()

  let id: String
  var person: IntentPerson

  init() {
    id = Self.identifier
    person = IntentPerson(
      identifier: .applicationDefined(Self.identifier), name: .displayName(CallerIdentity.name), handle: nil)
  }

  var displayRepresentation: DisplayRepresentation {
    DisplayRepresentation(title: "\(CallerIdentity.name)")
  }
}

/// Finds only Noberro: any other identifier or name has no match, and contacts are never searched.
nonisolated struct NoberroRecipientQuery: EntityStringQuery {
  func entities(for identifiers: [NoberroRecipient.ID]) async throws -> [NoberroRecipient] {
    identifiers.contains(NoberroRecipient.identifier) ? [NoberroRecipient()] : []
  }

  func entities(matching string: String) async throws -> [NoberroRecipient] {
    string.localizedCaseInsensitiveCompare(CallerIdentity.name) == .orderedSame ? [NoberroRecipient()] : []
  }

  func suggestedEntities() async throws -> [NoberroRecipient] {
    [NoberroRecipient()]
  }

  func defaultResult() async -> NoberroRecipient? {
    NoberroRecipient()
  }
}

/// The schema requires both modes. Noberro's calls are voice only.
@AppEnum(schema: .phone.audioVisualMode)
nonisolated enum CallMode: String {
  case audio
  case video

  static let caseDisplayRepresentations: [Self: DisplayRepresentation] = [.audio: "Audio", .video: "Video"]
}
