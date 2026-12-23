import NoberroKit
import SwiftUI

struct AgentAlertSection: View {
  let setting: AgentAlertSetting

  var body: some View {
    Section {
      Toggle(
        "Agent notifications",
        isOn: Binding(get: { setting.enabled }) { enabled in
          Task { await setting.change(to: enabled) }
        }
      )
      .disabled(!setting.canChange)
      .accessibilityIdentifier("agentNotifications")
    } footer: {
      Text(setting.detail)
        .lineLimit(3, reservesSpace: true)
        .accessibilityIdentifier("agentNotificationsDetail")
    }
    .task(id: setting.computer) { await setting.load() }
  }
}
