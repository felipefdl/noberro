import AVFoundation
import SwiftUI

/// How to pair: the code from the computer, scanned here or opened from the Camera app, and pairing's progress.
struct PairingView: View {
  @Environment(AppModel.self) private var model
  @State private var camera = AVCaptureDevice.authorizationStatus(for: .video)
  @State private var isScanning = false

  var body: some View {
    // Pairing another computer has its own way back, so a failure only leaves the error.
    let back = model.isAddingComputer && !model.computers.isEmpty ? "Back to \(model.computerName)" : nil
    PairingPage(
      status: model.pairing, camera: camera,
      leaveTitle: model.computers.isEmpty || back != nil ? "Dismiss" : "Back to \(model.computerName)",
      backTitle: back,
      scan: scan,
      retry: { Task { await model.retryPairing() } },
      leave: { model.dismissPairingError() },
      goBack: { model.stopAddingComputer() }
    )
    .fullScreenCover(isPresented: $isScanning) {
      ScannerScreen { uri in
        isScanning = false
        Task { await model.pair(uri: uri) }
      }
    }
  }

  private func scan() {
    switch camera {
    case .authorized:
      isScanning = true
    case .notDetermined:
      Task {
        let granted = await AVCaptureDevice.requestAccess(for: .video)
        camera = AVCaptureDevice.authorizationStatus(for: .video)
        isScanning = granted
      }
    default:
      camera = AVCaptureDevice.authorizationStatus(for: .video)
    }
  }
}

/// The scanner filling the screen, with a way out.
private struct ScannerScreen: View {
  let found: (String) -> Void
  @Environment(\.dismiss) private var dismiss

  var body: some View {
    ZStack(alignment: .bottom) {
      CodeScanner(found: found)
        .ignoresSafeArea()
      ViewThatFits(in: .vertical) {
        instructions
        ScrollView {
          instructions.frame(maxWidth: .infinity)
        }
        .defaultScrollAnchor(.bottom)
      }
    }
  }

  private var instructions: some View {
    VStack(spacing: 16) {
      Text("Point the camera at the code on your computer.")
        .font(.headline)
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .glassEffect(.regular, in: .rect(cornerRadius: 16))
      Button("Cancel") { dismiss() }
        .buttonStyle(.glass)
        .controlSize(.large)
    }
    .padding(24)
  }
}
