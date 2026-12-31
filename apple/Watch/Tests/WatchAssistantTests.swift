import NoberroKit
import Testing

@testable import NoberroWatch

@MainActor
struct WatchAssistantTests {
  let coding = AssistantProfile(id: "coding", name: "Coding")
  let home = AssistantProfile(id: "home", name: "Home")
  var list: AssistantProfiles { AssistantProfiles(active: coding.id, profiles: [coding, home]) }

  @Test func `choosing refreshes buttons and changing computers clears the choice`() async {
    let client = FakePairingClient([Sample.studio, Sample.office], selected: Sample.studio)
    client.profileList = list
    let model = Sample.model(client: client)
    await model.refreshAssistant()
    client.profileResult = .success(AssistantProfiles(active: home.id, profiles: list.profiles))
    client.route = .available(home, buttons: [])
    await model.selectProfile(home.id, on: Sample.studio.id)
    #expect(model.assistantPicker.title == "Home" && model.assistant?.buttons == [])
    model.select(Sample.office.id)
    #expect(!model.assistantPicker.hasMenu && model.assistantPicker.title.isEmpty)
  }

  @Test func `a failed save keeps the choice and a removed profile reloads without retrying`() async {
    let client = FakePairingClient([Sample.studio], selected: Sample.studio)
    client.profileList = list
    let model = Sample.model(client: client)
    await model.refreshAssistant()
    client.profileResult = .failure(.rejected(status: 500, message: "Could not save."))
    await model.selectProfile(home.id, on: Sample.studio.id)
    #expect(model.assistantPicker.active == coding.id && model.endNotice == "Could not save.")
    client.profileResult = .failure(.routeConflict("unknown_profile", message: "Assistant removed."))
    client.profileList = AssistantProfiles(active: coding.id, profiles: [coding])
    await model.selectProfile(home.id, on: Sample.studio.id)
    #expect(!model.assistantPicker.hasMenu && model.endNotice == "Assistant removed.")
    #expect(client.profileWrites == [home.id, home.id])
  }
}
