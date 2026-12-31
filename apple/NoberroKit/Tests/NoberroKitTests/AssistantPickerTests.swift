import NoberroKit
import Testing

struct AssistantPickerTests {
  let coding = AssistantProfile(id: "coding", name: "Coding")
  let home = AssistantProfile(id: "home", name: "Home")

  @MainActor
  @Test func `a confirmed choice replaces the old route before the new buttons arrive`() async {
    let client = PickerComputer(current: coding, profiles: [coding, home])
    let selection = AssistantSelection(client: client)
    await selection.load(on: "studio")
    client.readingRoute = {
      let pending = selection.picker(live: false, liveRoute: nil)
      #expect(pending.title == "Home" && pending.active == "home" && !pending.canChoose)
      #expect(selection.route == nil)
    }
    await selection.choose(home.id, on: "studio")
    client.readingRoute = nil
    #expect(selection.route?.profile == home)

    // Another device switches after the list is read but before the route answers.
    client.readingRoute = { [weak client, coding] in client?.current = coding }
    await selection.load(on: "studio")
    let picker = selection.picker(live: false, liveRoute: nil)
    #expect(picker.title == "Coding" && picker.active == coding.id && picker.accepts(home.id))
  }

  @Test func `the latest route determines the checked assistant and name`() {
    let picker = AssistantPicker(
      list: AssistantProfiles(active: coding.id, profiles: [coding, home]),
      route: .available(home, buttons: []), live: false, saving: false)
    #expect(picker.title == "Home")
    #expect(picker.active == home.id)
    #expect(picker.profiles == [coding, home])
    #expect(picker.accepts(coding.id))
    #expect(!picker.accepts(home.id))
    #expect(!picker.accepts("removed"))
  }

  @Test func `voice and pending saves disable the menu without removing it`() {
    let list = AssistantProfiles(active: home.id, profiles: [coding, home])
    let live = AssistantPicker(list: list, route: .available(coding, buttons: []), live: true, saving: false)
    #expect(live.title == "Coding" && live.hasMenu && !live.accepts(home.id))
    let saving = AssistantPicker(list: list, route: nil, live: false, saving: true)
    #expect(saving.title == "Home" && saving.hasMenu && !saving.accepts(coding.id))
    let failed = AssistantPicker(list: list, route: nil, live: false, saving: false, failure: "Could not save.")
    #expect(failed.title == "Home" && failed.failure == "Could not save." && failed.accepts(coding.id))
  }

  @Test func `older computers and lists without a choice have a plain label`() {
    let older = AssistantPicker(list: nil, route: .available(home, buttons: []), live: false, saving: false)
    #expect(older.title == "Home" && !older.hasMenu)
    let single = AssistantPicker(
      list: AssistantProfiles(active: coding.id, profiles: [coding]), route: nil, live: false, saving: false)
    #expect(single.title == "Coding" && !single.hasMenu)
    let empty = AssistantPicker(
      list: AssistantProfiles(active: nil, profiles: []), route: nil, live: false, saving: false)
    #expect(empty.title == "No assistant" && !empty.hasMenu)
  }
}

@MainActor
private final class PickerComputer: AssistantClient {
  var current: AssistantProfile
  let profiles: [AssistantProfile]
  var readingRoute: (() -> Void)?

  init(current: AssistantProfile, profiles: [AssistantProfile]) {
    self.current = current
    self.profiles = profiles
  }

  func assistant(on id: PairedLink.ID) async -> AssistantRoute {
    readingRoute?()
    return .available(current, buttons: [])
  }

  func profiles(on id: PairedLink.ID) async -> AssistantProfiles? {
    AssistantProfiles(active: current.id, profiles: profiles)
  }

  func selectProfile(_ profile: String, on id: PairedLink.ID) async throws(PairingError) -> AssistantProfiles {
    guard let chosen = profiles.first(where: { $0.id == profile }) else { throw .invalidResponse }
    current = chosen
    return AssistantProfiles(active: chosen.id, profiles: profiles)
  }
}
