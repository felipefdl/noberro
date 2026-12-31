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
  @Environment(\.horizontalSizeClass) private var widthClass
  @Environment(\.verticalSizeClass) private var heightClass
  @ScaledMetric(relativeTo: .body) private var statusHeight = 132.0

  var body: some View {
    let compact = heightClass == .compact
    let layout = compact ? AnyLayout(HStackLayout(spacing: 28)) : AnyLayout(VStackLayout(spacing: 20))
    FillingScrollView {
      VStack(spacing: 20) {
        if let backTitle {
          Button(backTitle, systemImage: "chevron.backward", action: goBack)
            .buttonStyle(.glass)
            .disabled(status.isWorking)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("back")
        }

        layout {
          VStack(spacing: 16) {
            MarkTile(heights: .resting)
              .aspectRatio(1, contentMode: .fit)
              .frame(height: compact ? 64 : 88)
              .accessibilityHidden(true)
            VStack(spacing: 10) {
              Text(backTitle == nil ? "Pair with your computer" : "Pair another computer")
                .font(compact ? .title2.bold() : .title.bold())
              Text("Scan the QR code on your Mac. With Tailcat enabled, you can pair from anywhere.")
                .foregroundStyle(.secondary)
            }
          }
          .frame(maxWidth: .infinity)

          VStack(spacing: 16) {
            statusRegion
              .frame(maxWidth: .infinity, minHeight: statusHeight)
            scanControls
          }
          .frame(maxWidth: .infinity)
        }
        .multilineTextAlignment(.center)
      }
      .padding(.horizontal, 24)
      .padding(.vertical, compact ? 16 : 32)
      .containerRelativeFrame(.horizontal) { width, _ in
        widthClass == .regular && !compact ? width * 0.6 : width
      }
    }
  }

  private var scanControls: some View {
    VStack(spacing: 14) {
      Button(action: scan) {
        Label("Scan code", systemImage: "qrcode.viewfinder")
      }
      .buttonStyle(.glassProminent)
      .controlSize(.large)
      .disabled(status.isWorking || !CodeScanner.canScan)

      Text("The Camera app can scan the code too.")
        .font(.footnote)
        .foregroundStyle(.secondary)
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
          Text("Allow camera access in Settings to scan with Noberro.")
            .font(.callout)
            .multilineTextAlignment(.center)
          Button("Open Settings", action: openSettings)
            .buttonStyle(.glass)
        }
      } else if !CodeScanner.canScan {
        Text("Noberro can't scan codes on this device right now.")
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
