import Foundation

nonisolated enum CallerIdentity {
  static let name = "Noberro"
  // Reserved in the North American Numbering Plan only. This matches the card, not a dialing destination.
  static let phoneNumber = "5550100"

  // Change this marker when the bundled card's fields or photo change.
  static let generation = Data("noberro-3".utf8)
}
