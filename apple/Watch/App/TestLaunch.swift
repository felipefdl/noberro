#if DEBUG
  import SwiftUI

  /// Launch arguments for tests and screenshots, in debug builds only, so a simulator reaches each screen without a
  /// phone: `-NoberroForget YES` forgets every computer, `-NoberroPairingURI "<noberro://pair?...> ..."` pairs with
  /// each offer in it (separated by spaces, the last one ends up selected) when the watch has no computer,
  /// `-NoberroStart talk|brief` starts a conversation with the selected computer, and `-NoberroLuminanceReduced YES`
  /// draws the always-on look, which a simulator without a window cannot show.
  enum TestLaunch {
    static func apply(to model: WatchModel) async {
      let defaults = UserDefaults.standard
      if defaults.bool(forKey: "NoberroForget") {
        try? model.forgetAll()
      }
      if model.selected == nil, let uris = defaults.string(forKey: "NoberroPairingURI") {
        for uri in uris.split(separator: " ") {
          await model.pair(offerURI: String(uri))
        }
      }
      switch defaults.string(forKey: "NoberroStart") {
      case "talk": model.start(.talk)
      case "brief": model.start(.brief)
      default: break
      }
    }

    struct LuminanceOverride: ViewModifier {
      func body(content: Content) -> some View {
        if UserDefaults.standard.bool(forKey: "NoberroLuminanceReduced") {
          content.environment(\.isLuminanceReduced, true)
        } else {
          content
        }
      }
    }
  }
#endif
