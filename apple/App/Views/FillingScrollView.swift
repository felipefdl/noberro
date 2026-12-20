import SwiftUI

/// A scroll view whose content is at least as tall as the screen: centered and still when it fits, scrolling at the
/// largest text sizes when it does not.
struct FillingScrollView<Content: View>: View {
  @ViewBuilder var content: Content

  var body: some View {
    GeometryReader { proxy in
      ScrollView {
        content
          .frame(maxWidth: .infinity, minHeight: proxy.size.height)
      }
      .scrollBounceBehavior(.basedOnSize)
    }
  }
}
