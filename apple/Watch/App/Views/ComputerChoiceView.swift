import NoberroKit
import SwiftUI

/// The iPhone's computers this watch does not have yet, when there are several: tapping one pairs with it.
struct ComputerChoiceView: View {
  let model: WatchModel

  var body: some View {
    List {
      Section {
        ForEach(candidates) { computer in
          Button(computer.name) {
            Task { await model.pair(computer) }
          }
          .accessibilityIdentifier("candidate")
        }
      } header: {
        Text("Pair with")
      }
    }
    .navigationTitle("Computers")
  }

  private var candidates: [CompanionComputer] {
    if case .choosing(let candidates) = model.pairing { candidates } else { [] }
  }
}
