import NoberroKit
import SwiftUI

/// The selected computer's speaking speeds to pick from, the one in effect marked. A pick is saved to the computer;
/// once it has it, the screen returns to Settings. A failed save stays here and says why, with the mark still on
/// the speed the computer has.
struct SpeedChoiceView: View {
  let model: WatchModel

  @Environment(\.dismiss) private var dismiss

  var body: some View {
    let speed = model.speed
    List {
      Section {
        ForEach(speed.choices, id: \.self) { value in
          Button {
            Task {
              if await speed.save(value) { dismiss() }
            }
          } label: {
            HStack {
              Text(SpeakingSpeed.label(value))
              Spacer(minLength: 4)
              // One slot for the mark and the progress, so the label keeps its place in every state.
              ZStack {
                Image(systemName: "checkmark")
                  .foregroundStyle(Palette.ready)
                  .opacity(speed.isCurrent(value) && speed.saving == nil ? 1 : 0)
                ProgressView()
                  .opacity(speed.saving.map { SpeakingSpeed.same($0, value) } == true ? 1 : 0)
              }
              .frame(width: 22, height: 22)
              .accessibilityHidden(true)
            }
          }
          .disabled(speed.saving != nil)
          .accessibilityAddTraits(speed.isCurrent(value) ? .isSelected : [])
          .accessibilityIdentifier("speedChoice")
        }
      } footer: {
        Text(speed.saveFailure ?? "Changes the speed on \(model.computerName) for every device.")
          .accessibilityIdentifier(speed.saveFailure == nil ? "speedFooter" : "speedFailure")
      }
    }
    .navigationTitle("Speaking speed")
  }
}
