/// The latest route identifies the assistant a new stream joins. Between a confirmed choice and the
/// next route, the computer's returned list supplies both the name and the checkmark.
public struct AssistantPicker: Sendable {
  public let title: String
  public let profiles: [AssistantProfile]
  public let active: String?
  public let canChoose: Bool
  public let failure: String?

  public init(list: AssistantProfiles?, route: AssistantRoute?, live: Bool, saving: Bool, failure: String? = nil) {
    profiles = list?.profiles ?? []
    if let route, route != .unavailable || list == nil {
      active = route.profile?.id
      title = route.title
    } else if let list {
      active = list.active
      title = list.profiles.first { $0.id == list.active }?.name ?? AssistantRoute.noAssistant.title
    } else {
      active = nil
      title = ""
    }
    canChoose = profiles.count > 1 && !live && !saving
    self.failure = failure
  }

  public var hasMenu: Bool { profiles.count > 1 }

  public func accepts(_ id: String) -> Bool {
    canChoose && id != active && profiles.contains { $0.id == id }
  }
}
