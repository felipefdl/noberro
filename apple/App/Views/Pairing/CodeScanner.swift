import SwiftUI
import VisionKit

/// The camera looking for a Noberro pairing code. Calls `found` once with the first code's text.
struct CodeScanner: UIViewControllerRepresentable {
  let found: (String) -> Void

  /// The camera can scan on this device and is not restricted.
  static var canScan: Bool {
    DataScannerViewController.isSupported && DataScannerViewController.isAvailable
  }

  func makeUIViewController(context: Context) -> DataScannerViewController {
    let scanner = DataScannerViewController(
      recognizedDataTypes: [.barcode(symbologies: [.qr])], qualityLevel: .balanced, isHighlightingEnabled: true)
    scanner.delegate = context.coordinator
    return scanner
  }

  func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {
    context.coordinator.found = found
    if !scanner.isScanning {
      try? scanner.startScanning()
    }
  }

  static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
    scanner.stopScanning()
  }

  func makeCoordinator() -> Coordinator {
    Coordinator(found: found)
  }

  final class Coordinator: NSObject, DataScannerViewControllerDelegate {
    var found: (String) -> Void
    private var reported = false

    init(found: @escaping (String) -> Void) {
      self.found = found
    }

    func dataScanner(
      _ dataScanner: DataScannerViewController, didAdd addedItems: [RecognizedItem], allItems: [RecognizedItem]
    ) {
      guard !reported else { return }
      for item in addedItems {
        guard case .barcode(let code) = item, let text = code.payloadStringValue,
          text.lowercased().hasPrefix("noberro://pair")
        else { continue }
        reported = true
        dataScanner.stopScanning()
        found(text)
        return
      }
    }
  }
}
