import ContactProvider
import Contacts
import CoreGraphics
import Foundation
import ImageIO
import Testing

@testable import Noberro

nonisolated struct CallerEnumeratorTests {
  private enum Finish: Equatable {
    case content(Data)
    case changes(ContactItemSyncAnchor, moreComing: Bool)
    case failure(ContactProviderError)
  }

  private final class Observer: ContactItemContentObserver, ContactItemChangeObserver {
    let suggestedPageSize = 1
    let suggestedBatchSize = 1
    var items: [ContactItem] = []
    var finishes: [Finish] = []

    func didEnumerate(_ items: [ContactItem]) { self.items.append(contentsOf: items) }
    func didFinishEnumeratingPage(upTo nextPage: ContactItemPage) { Issue.record("Unexpected second page") }
    func didFinishEnumeratingContent(upTo generationMarker: Data) { finishes.append(.content(generationMarker)) }
    func didFinishEnumeratingContentWithError(_ error: any Error) { fail(error) }
    func didUpdate(_ items: [ContactItem]) { Issue.record("Unexpected update") }
    func didDelete(_ identifiers: [ContactItem.Identifier]) { Issue.record("Unexpected deletion") }
    func didFinishEnumeratingChangesWithError(_ error: any Error) { fail(error) }

    func didFinishEnumeratingChanges(upTo syncAnchor: ContactItemSyncAnchor, moreComing: Bool) {
      finishes.append(.changes(syncAnchor, moreComing: moreComing))
    }

    private func fail(_ error: any Error) {
      guard let error = error as? ContactProviderError else {
        Issue.record(error)
        return
      }
      finishes.append(.failure(error))
    }
  }

  private func provider() -> CallerEnumerator {
    let root = CallerEnumerator()
    root.configure(
      domainID: DefaultContactProviderDomain.identifier,
      name: CallerIdentity.name,
      phoneNumber: CallerIdentity.phoneNumber,
      generation: CallerIdentity.generation
    )
    return root
  }

  @Test func `a full sync supplies one organization with a reserved caller number and a color photo`() async throws {
    let observer = Observer()
    await provider().enumerateContent(in: .initialPage, for: observer)
    #expect(observer.items.count == 1)
    switch try #require(observer.items.first) {
    case .contact(let contact, let identifier):
      #expect(!identifier.value.isEmpty)
      #expect(contact.contactType == .organization)
      #expect(contact.organizationName == CallerIdentity.name)
      #expect(contact.emailAddresses.isEmpty)
      #expect(contact.phoneNumbers.count == 1)
      let number = try #require(contact.phoneNumbers.first)
      #expect(number.label?.localizedCaseInsensitiveContains("do not dial") == true)
      #expect(number.value.stringValue == CallerIdentity.phoneNumber)
      // Seven digits, with no country or area code. NANPA reserves 555-0100 through 555-0199.
      #expect(number.value.stringValue.wholeMatch(of: /55501[0-9]{2}/) != nil)
      let data = try #require(contact.imageData)
      let source = try #require(CGImageSourceCreateWithData(data as CFData, nil))
      let photo = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
      #expect(photo.colorSpace?.model == .rgb)
      #expect(photo.width == photo.height)
      #expect(photo.width >= 400)
    @unknown default:
      Issue.record("Expected an organization card")
    }
  }

  @Test func `a fresh provider resumes the saved generation without sending a duplicate card`() async throws {
    let observer = Observer()
    await provider().enumerateContent(in: .initialPage, for: observer)
    guard case .content(let marker) = try #require(observer.finishes.first) else {
      Issue.record("Missing full sync completion")
      return
    }
    #expect(marker == CallerIdentity.generation)
    let anchor = ContactItemSyncAnchor(generationMarker: marker, offset: 0)
    await provider().enumerateChanges(startingAt: anchor, for: observer)
    #expect(observer.items.count == 1)
    #expect(observer.finishes == [.content(marker), .changes(anchor, moreComing: false)])
  }

  @Test(arguments: ["noberro-1", "noberro-2"])
  func `updating the caller ID or its warning replaces the same organization`(previous: String) async {
    let observer = Observer()
    let anchor = ContactItemSyncAnchor(generationMarker: Data(previous.utf8), offset: 0)
    await provider().enumerateChanges(startingAt: anchor, for: observer)
    await provider().enumerateContent(in: .initialPage, for: observer)
    await provider().enumerateContent(in: .initialPage, for: observer)
    #expect(
      observer.finishes == [
        .failure(.changeAnchorExpired),
        .content(CallerIdentity.generation), .content(CallerIdentity.generation),
      ])
    let identifiers = observer.items.map { item -> String? in
      guard case .contact(_, let identifier) = item else { return nil }
      return identifier.value
    }
    // Installed cards already use this identifier. Changing it would add a second contact.
    let installed = "\(DefaultContactProviderDomain.identifier).voice"
    #expect(identifiers == [installed, installed])
  }

  @Test func `an unknown generation restarts the full sync and invalidation stops delivery`() async {
    let root = provider()
    let observer = Observer()
    let stale = Data("old".utf8)
    let page = ContactItemPage(generationMarker: stale, offset: 1)
    let anchor = ContactItemSyncAnchor(generationMarker: stale, offset: 0)
    await root.enumerateContent(in: page, for: observer)
    await root.enumerateChanges(startingAt: anchor, for: observer)
    await root.invalidate()
    await root.enumerateContent(in: .initialPage, for: observer)
    await root.enumerateChanges(startingAt: anchor, for: observer)
    #expect(observer.items.isEmpty)
    #expect(
      observer.finishes == [
        .failure(.pageExpired), .failure(.changeAnchorExpired),
        .failure(.extensionInvalidated), .failure(.extensionInvalidated),
      ])
  }
}
