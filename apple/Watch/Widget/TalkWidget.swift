import SwiftUI
import WidgetKit

@main
struct NoberroWatchWidgets: WidgetBundle {
  var body: some Widget {
    TalkWidget()
  }
}

/// A complication and Smart Stack widget that opens Noberro straight into a conversation.
struct TalkWidget: Widget {
  var body: some WidgetConfiguration {
    StaticConfiguration(kind: "git.felipefdl.noberro.talk", provider: TalkProvider()) { _ in
      TalkWidgetView()
    }
    .configurationDisplayName("Talk")
    .description("Opens Noberro and starts a conversation with your computer.")
    .supportedFamilies([.accessoryCircular, .accessoryCorner, .accessoryRectangular, .accessoryInline])
  }
}

nonisolated struct TalkEntry: TimelineEntry {
  let date: Date
}

/// The widget never changes, so it has one entry and no refresh.
nonisolated struct TalkProvider: TimelineProvider {
  func placeholder(in context: Context) -> TalkEntry {
    TalkEntry(date: .now)
  }

  func getSnapshot(in context: Context, completion: @escaping (TalkEntry) -> Void) {
    completion(TalkEntry(date: .now))
  }

  func getTimeline(in context: Context, completion: @escaping (Timeline<TalkEntry>) -> Void) {
    completion(Timeline(entries: [TalkEntry(date: .now)], policy: .never))
  }
}

struct TalkWidgetView: View {
  @Environment(\.widgetFamily) private var family

  var body: some View {
    content
      .containerBackground(for: .widget) { Color.clear }
      .widgetURL(URL(string: "noberro://talk"))
      .accessibilityLabel("Talk to your computer with Noberro")
  }

  @ContentBuilder
  private var content: some View {
    switch family {
    case .accessoryCircular:
      ZStack {
        AccessoryWidgetBackground()
        Image(systemName: "waveform")
          .font(.title2)
          .widgetAccentable()
      }
    case .accessoryCorner:
      Image(systemName: "waveform")
        .font(.title3)
        .widgetAccentable()
        .widgetLabel("Talk")
    case .accessoryInline:
      Label("Talk to Noberro", systemImage: "waveform")
    default:
      HStack(spacing: 8) {
        Image(systemName: "waveform")
          .font(.title2)
          .widgetAccentable()
        VStack(alignment: .leading) {
          Text("Noberro")
            .font(.headline)
            .widgetAccentable()
          Text("Talk to your computer")
            .font(.footnote)
            .foregroundStyle(.secondary)
        }
      }
      .frame(maxWidth: .infinity, alignment: .leading)
    }
  }
}

#Preview("Rectangular", as: .accessoryRectangular) {
  TalkWidget()
} timeline: {
  TalkEntry(date: .now)
}
