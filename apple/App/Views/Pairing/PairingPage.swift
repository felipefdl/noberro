import AVFoundation
import SwiftUI
import UIKit

/// The pairing screen for a pairing status: how to pair, pairing's progress or failure, and the scan button.
struct PairingPage: View {
  let status: PairingStatus
  let camera: AVAuthorizationStatus
  /// The failure's way out: "Dismiss", or back to the paired computer.
  let leaveTitle: String
  /// While pairing another computer, the way back to the selected one.
  var backTitle: String?
  let scan: () -> Void
  let retry: () -> Void
  let leave: () -> Void
  var goBack: () -> Void = {}
  @Environment(\.openURL) private var openURL
  @ScaledMetric(relativeTo: .body) private var statusHeight = 132.0

  var body: some View {
    FillingScrollView {
      VStack(spacing: 28) {
        if let backTitle {
          Button(backTitle, systemImage: "chevron.backward", action: goBack)
            .buttonStyle(.glass)
            .disabled(status.isWorking)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("back")
        }

        MarkTile(heights: .resting)
          .frame(width: 88, height: 88)
          .accessibilityHidden(true)

        VStack(spacing: 12) {
          Text(backTitle == nil ? "Pair with your computer" : "Pair another computer")
            .font(.title.bold())
          Text(
            "On your computer, run `noberro pair` in Terminal, or open Noberro's Settings and choose Devices. Then scan the code it shows."
          )
          .font(.body)
          .foregroundStyle(.secondary)
        }
        .multilineTextAlignment(.center)

        statusRegion
          .frame(maxWidth: .infinity, minHeight: statusHeight)

        VStack(spacing: 14) {
          Button(action: scan) {
            Label("Scan code", systemImage: "qrcode.viewfinder")
              .frame(maxWidth: .infinity)
          }
          .buttonStyle(.glassProminent)
          .controlSize(.large)
          .disabled(status.isWorking || !CodeScanner.canScan)

          Text("The Camera app can scan the code too.")
            .font(.footnote)
            .foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
        }
      }
      .padding(.horizontal, 28)
      .padding(.vertical, 40)
      .frame(maxWidth: 520)
      .frame(maxWidth: .infinity)
    }
  }

  /// Progress, a failure, or what keeps the camera from scanning, in one reserved region.
  @ViewBuilder private var statusRegion: some View {
    switch status {
    case .pairing(let computerName), .waitingForLocalNetwork(let computerName):
      let isWaiting = status == .waitingForLocalNetwork(computerName: computerName)
      VStack(spacing: 12) {
        ProgressView()
        Text("Pairing with \(computerName)")
          .font(.headline)
        // Reserved while pairing, so the region does not grow when the system's alert comes up.
        Text("Waiting for you to allow local network access")
          .font(.callout)
          .foregroundStyle(.secondary)
          .multilineTextAlignment(.center)
          .opacity(isWaiting ? 1 : 0)
          .accessibilityHidden(!isWaiting)
      }
      .accessibilityElement(children: .combine)
    case .failed(let message, let canRetry, let needsSettings):
      VStack(spacing: 12) {
        Text(message)
          .font(.callout)
          .multilineTextAlignment(.center)
        ViewThatFits(in: .horizontal) {
          HStack(spacing: 12) { failureActions(canRetry: canRetry, needsSettings: needsSettings) }
          VStack(spacing: 12) { failureActions(canRetry: canRetry, needsSettings: needsSettings) }
        }
      }
    case .idle:
      if camera == .denied || camera == .restricted {
        VStack(spacing: 12) {
          Text("Noberro isn't allowed to use the camera. Turn it on in Settings, or scan the code with the Camera app.")
            .font(.callout)
            .multilineTextAlignment(.center)
          Button("Open Settings", action: openSettings)
            .buttonStyle(.glass)
        }
      } else if !CodeScanner.canScan {
        Text("This iPhone can't scan codes in Noberro right now. Scan the code with the Camera app.")
          .font(.callout)
          .foregroundStyle(.secondary)
          .multilineTextAlignment(.center)
      }
    }
  }

  @ViewBuilder private func failureActions(canRetry: Bool, needsSettings: Bool) -> some View {
    if needsSettings {
      Button("Open Settings", action: openSettings)
        .buttonStyle(.glass)
    }
    if canRetry {
      Button("Try again", action: retry)
        .buttonStyle(.glass)
    }
    Button(leaveTitle, action: leave)
      .buttonStyle(.glass)
  }

  private func openSettings() {
    if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
  }
}
