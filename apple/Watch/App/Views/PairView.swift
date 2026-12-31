import NoberroKit
import SwiftUI

/// Pairing through the iPhone: the unpaired screen, and the screen for pairing another computer from Settings. The
/// watch has no camera, so it asks the iPhone which computers it is paired with, then pairs with one of them using
/// its own key; with several new ones it asks which.
struct PairView: View {
  @Bindable var model: WatchModel
  /// Pairing another computer from Settings, rather than the first one.
  let isAddingComputer: Bool

  @Environment(\.dynamicTypeSize) private var typeSize
  @ScaledMetric(relativeTo: .title2) private var markSize = 24.0
  @ScaledMetric(relativeTo: .footnote) private var messageHeight = 50.0

  var body: some View {
    Group {
      if typeSize.isAccessibilitySize {
        ScrollView { content.scenePadding(.bottom) }
      } else {
        content
      }
    }
    .navigationTitle(isAddingComputer ? "Pair another" : "Noberro")
    .navigationBarTitleDisplayMode(.inline)
    .sheet(isPresented: $model.isChoosingComputer) {
      ComputerChoiceView(model: model)
    }
  }

  private var content: some View {
    VStack(spacing: 8) {
      NoberroMark()
        .frame(height: markSize)
      let notice = Text(message)
        .font(.footnote)
        .foregroundStyle(failure == nil ? .primary : Palette.ready)
        .multilineTextAlignment(.center)
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityLabel(message)
        .accessibilityIdentifier(failure == nil ? "pairingNotice" : "pairingFailure")
      if typeSize.isAccessibilitySize {
        notice
      } else {
        // Keep Pair in place while a step or a long failure replaces the intro.
        ScrollView { notice.frame(maxWidth: .infinity) }
          .contentMargins(.vertical, 0, for: .scrollContent)
          .defaultScrollAnchor(.center, for: .alignment)
          .scrollBounceBehavior(.basedOnSize)
          .frame(maxHeight: messageHeight)
          .id(message)
      }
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
                .fixedSize()
                .accessibilityHidden(true)
              Text("Cancel")
            }
          } else if failure != nil {
            Text("Retry")
          } else {
            Text("Pair with iPhone")
          }
        }
        .lineLimit(nil)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity)
      }
      .tint(Palette.ready)
      .accessibilityIdentifier("pair")
      .handGestureShortcut(.primaryAction)
    }
    .scenePadding(.horizontal)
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
