import NoberroKit
import SwiftUI

/// Pairing through the iPhone: the unpaired screen, and the screen for pairing another computer from Settings. The
/// watch has no camera, so it asks the iPhone which computers it is paired with, then pairs with one of them using
/// its own key; with several new ones it asks which.
struct PairView: View {
  @Bindable var model: WatchModel
  /// Pairing another computer from Settings, rather than the first one.
  let isAddingComputer: Bool

  /// Four lines of footnote text: the longest failure on the smallest watch.
  @ScaledMetric(relativeTo: .footnote) private var messageHeight = 72.0
  @ScaledMetric(relativeTo: .title2) private var markSize = 40.0

  var body: some View {
    ScrollView {
      VStack(spacing: 10) {
        NoberroMark()
          .frame(width: markSize, height: markSize)
        // One text slot, sized for the longest failure, so the button stays put when a failure replaces the intro.
        Text(failure ?? intro)
          .font(.footnote)
          .foregroundStyle(failure == nil ? .primary : Palette.ready)
          .multilineTextAlignment(.center)
          .frame(maxWidth: .infinity, minHeight: messageHeight, alignment: .top)
          .accessibilityIdentifier(failure == nil ? "pairingNotice" : "pairingFailure")
        Button {
          Task { await model.pairThroughPhone() }
        } label: {
          ZStack {
            Text("Pair with iPhone")
              .opacity(isWorking ? 0 : 1)
            ProgressView()
              .opacity(isWorking ? 1 : 0)
              .accessibilityLabel("Pairing")
          }
          .frame(maxWidth: .infinity)
        }
        .tint(Palette.ready)
        .disabled(isWorking)
        .accessibilityIdentifier("pair")
        .handGestureShortcut(.primaryAction)
      }
    }
    .navigationTitle(isAddingComputer ? "Pair another" : "Noberro")
    .sheet(isPresented: $model.isChoosingComputer) {
      ComputerChoiceView(model: model)
    }
  }

  private var intro: String {
    if isAddingComputer {
      "Pair another computer your iPhone is paired with."
    } else {
      model.pairingNotice ?? "Pair this watch with your computer through your iPhone."
    }
  }

  private var isWorking: Bool { model.pairing == .working }

  private var failure: String? {
    if case .failed(let message) = model.pairing { message } else { nil }
  }
}
