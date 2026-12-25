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
  @ScaledMetric(relativeTo: .footnote) private var messageHeight = 64.0
  @ScaledMetric(relativeTo: .title2) private var markSize = 32.0

  var body: some View {
    ScrollView {
      VStack(spacing: 6) {
        NoberroMark()
          .frame(width: markSize, height: markSize)
        // One text slot, sized for the longest failure, so the button stays put when a pairing step or a failure
        // replaces the intro. A long computer name truncates within it; VoiceOver still reads all of it.
        Text(message)
          .font(.footnote)
          .foregroundStyle(failure == nil ? .primary : Palette.ready)
          .multilineTextAlignment(.center)
          .lineLimit(isWorking ? 4 : nil)
          .frame(maxWidth: .infinity, minHeight: messageHeight, alignment: .top)
          .accessibilityLabel(message)
          .accessibilityIdentifier(failure == nil ? "pairingNotice" : "pairingFailure")
        Button {
          if isWorking {
            model.cancelPairing()
          } else {
            Task { await model.pairThroughPhone() }
          }
        } label: {
          ZStack {
            Text("Pair with iPhone").hidden()
            if isWorking {
              HStack(spacing: 6) {
                ProgressView()
                  .controlSize(.small)
                  .frame(width: 16, height: 16)
                  .accessibilityHidden(true)
                Text("Cancel")
              }
            } else if failure != nil {
              Text("Retry")
            } else {
              Text("Pair with iPhone")
            }
          }
          .frame(maxWidth: .infinity)
        }
        .tint(Palette.ready)
        .accessibilityIdentifier("pair")
        .handGestureShortcut(.primaryAction)
      }
    }
    .navigationTitle(isAddingComputer ? "Pair another" : "Noberro")
    .sheet(isPresented: $model.isChoosingComputer) {
      ComputerChoiceView(model: model)
    }
  }

  private var message: String { failure ?? model.pairing.status ?? intro }

  private var intro: String {
    if isAddingComputer {
      "Pair another computer your iPhone is paired with."
    } else {
      model.pairingNotice ?? "Pair this watch with your computer through your iPhone."
    }
  }

  private var isWorking: Bool { model.pairing.isWorking }

  private var failure: String? {
    if case .failed(let message) = model.pairing { message } else { nil }
  }
}
