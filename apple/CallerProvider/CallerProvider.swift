import ContactProvider
import ExtensionFoundation

@main
nonisolated final class CallerProvider: ContactProviderExtension {
  private let root = CallerEnumerator()

  func configure(for domain: any ContactProviderDomain) {
    root.configure(
      domainID: domain.identifier,
      name: CallerIdentity.name,
      phoneNumber: CallerIdentity.phoneNumber,
      generation: CallerIdentity.generation
    )
  }

  func enumerator(for collection: ContactItem.Identifier) -> any ContactItemEnumerator {
    root
  }

  func invalidate() async {
    await root.invalidate()
  }
}
