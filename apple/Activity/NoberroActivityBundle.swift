import SwiftUI
import WidgetKit

@main
struct NoberroActivityBundle: WidgetBundle {
  var body: some Widget {
    ConversationActivityWidget()
    TalkControl()
  }
}
