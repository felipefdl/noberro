import NoberroKit
import Testing

@testable import Noberro

struct PairingMessageTests {
  @Test func `an unreachable computer and local network access can be tried again, a used code cannot`() {
    #expect(PairingMessage.canRetry(PairingError.unreachable("timed out")))
    #expect(PairingMessage.canRetry(PairingError.localNetworkDenied))
    #expect(!PairingMessage.canRetry(PairingError.rejected(status: 403, message: nil)))
    #expect(!PairingMessage.canRetry(PairingOfferError.invalidToken))
  }

  @Test func `local network access is not reported as an unreachable computer`() {
    let text = PairingMessage.text(for: PairingError.localNetworkDenied)
    #expect(text.contains("Settings, Privacy & Security, Local Network"))
    #expect(!text.hasPrefix("Couldn't reach"))
    #expect(PairingMessage.needsSettings(PairingError.localNetworkDenied))
    #expect(!PairingMessage.needsSettings(PairingError.unreachable("timed out")))
  }

  @Test func `connection setup never displays raw server or transport details`() {
    let errors: [PairingError] = [
      .rejected(status: 409, message: "private detail"), .rejected(status: 503, message: "private detail"),
      .unreachable("private detail"), .keyCreation("private detail"),
    ]
    for error in errors {
      #expect(!PairingMessage.connectionFailure(error).contains("private detail"))
    }
  }

  @Test func `failures read as plain words`() {
    #expect(
      PairingMessage.connectionFailure(.keyCreation("private detail"))
        == "This device couldn't save the connection. Unlock it and try again.")
    #expect(
      PairingMessage.text(for: PairingError.unreachable("NSURLErrorDomain -1004")).hasPrefix(
        "Couldn't reach the computer."))
    #expect(
      PairingMessage.text(for: PairingError.rejected(status: 403, message: nil))
        == "The pairing code has expired or was already used. Make a new one.")
    #expect(PairingMessage.text(for: PairingOfferError.notAPairingOffer) == "This is not a Noberro pairing code.")
  }
}
