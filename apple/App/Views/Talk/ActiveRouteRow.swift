import NoberroKit
import SwiftUI

/// Reserve the split-route layout even when one channel drops or both use the same route.
struct ActiveRouteRow: View {
  let chat: ConnectionRoute?
  let voice: ConnectionRoute?

  var body: some View {
    let route = ConversationWording.activeRoute(chat: chat, voice: voice)
    LabeledContent("Connected via") {
      ZStack(alignment: .trailing) {
        Text(ConversationWording.activeRoute(chat: .direct, voice: .tailcat)).hidden()
        Text(ConversationWording.activeRoute(chat: .tailcat, voice: .direct)).hidden()
        Text(ConversationWording.activeRoute(chat: nil, voice: nil)).hidden()
        Text(route)
      }
      .multilineTextAlignment(.trailing)
      .foregroundStyle(.secondary)
    }
    .accessibilityElement(children: .ignore)
    .accessibilityLabel("Connected via")
    .accessibilityValue(Text(route))
    .accessibilityIdentifier("activeRoute")
  }
}
