import ContactProvider
import Contacts
import Foundation
import Synchronization

nonisolated final class CallerEnumerator: ContactItemEnumerator, Sendable {
  private struct Card: Sendable {
    let identifier: String
    let name: String
    let phoneNumber: String
    let generation: Data

    func item() throws -> ContactItem {
      guard let photo = Bundle(for: CallerEnumerator.self).url(forResource: "CallerPhoto", withExtension: "png") else {
        throw ContactProviderError.cannotEnumerate
      }
      let contact = CNMutableContact()
      contact.contactType = .organization
      contact.organizationName = name
      contact.phoneNumbers = [
        CNLabeledValue(label: "Caller ID only, do not dial", value: CNPhoneNumber(stringValue: phoneNumber))
      ]
      contact.imageData = try Data(contentsOf: photo)
      return .contact(contact, .init(identifier))
    }
  }

  private let card = Mutex<Card?>(nil)

  func configure(domainID: String, name: String, phoneNumber: String, generation: Data) {
    let caller = Card(identifier: "\(domainID).voice", name: name, phoneNumber: phoneNumber, generation: generation)
    card.withLock { $0 = caller }
  }

  func invalidate() async {
    card.withLock { $0 = nil }
  }

  func enumerateContent(in page: ContactItemPage, for observer: any ContactItemContentObserver) async {
    do {
      let caller = try activeCard()
      // One item always fits on the initial page. We never issue a continuation.
      guard page == .initialPage else { throw ContactProviderError.pageExpired }
      let item = try caller.item()
      // Invalidation may have arrived during the photo read.
      _ = try activeCard()
      observer.didEnumerate([item])
      observer.didFinishEnumeratingContent(upTo: caller.generation)
    } catch {
      observer.didFinishEnumeratingContentWithError(error)
    }
  }

  func enumerateChanges(
    startingAt syncAnchor: ContactItemSyncAnchor, for observer: any ContactItemChangeObserver
  ) async {
    do {
      let caller = try activeCard()
      guard syncAnchor.generationMarker == caller.generation, syncAnchor.offset == 0 else {
        throw ContactProviderError.changeAnchorExpired
      }
      observer.didFinishEnumeratingChanges(upTo: syncAnchor, moreComing: false)
    } catch {
      observer.didFinishEnumeratingChangesWithError(error)
    }
  }

  private func activeCard() throws -> Card {
    try Task.checkCancellation()
    guard let caller = card.withLock({ $0 }) else { throw ContactProviderError.extensionInvalidated }
    return caller
  }
}
