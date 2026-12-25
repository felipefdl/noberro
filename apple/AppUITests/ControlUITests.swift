import XCTest

/// Exercises the Action button's Talk intent through the same system control in Control Center.
///
/// Needs a paired app: it pairs with `NOBERRO_UI_LOOPBACK_URI` when the app is not paired yet, and is skipped when
/// neither is the case. `NOBERRO_UI_SCREENSHOTS` works as in `NoberroUITests`.
@MainActor
final class ControlUITests: XCTestCase {
  private let app = XCUIApplication()
  private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
  private let screenshots = ProcessInfo.processInfo.environment["NOBERRO_UI_SCREENSHOTS"]
  private let controlID = "git.felipefdl.noberro.talk"

  override func setUp() async throws {
    continueAfterFailure = false
  }

  private func launchPairedApp() throws {
    app.launch()
    if !app.buttons["settings"].waitForExistence(timeout: 3) {
      guard let uri = ProcessInfo.processInfo.environment["NOBERRO_UI_LOOPBACK_URI"], let link = URL(string: uri)
      else { throw XCTSkip("The app is not paired; set TEST_RUNNER_NOBERRO_UI_LOOPBACK_URI.") }
      app.open(link)
      let confirm = springboard.buttons["Open"]
      if confirm.waitForExistence(timeout: 3) { confirm.tap() }
      XCTAssertTrue(app.buttons["settings"].waitForExistence(timeout: 20))
    }
  }

  func testControlStartsTalkAfterTheAppQuits() throws {
    try launchPairedApp()
    app.terminate()
    startFromControlCenter()
  }

  func testControlStartsAConversationInTheBackground() throws {
    try launchPairedApp()
    XCUIDevice.shared.press(.home)
    startFromControlCenter()
  }

  private func startFromControlCenter() {
    openControlCenter()
    let control = springboard.buttons[controlID].firstMatch
    if !control.waitForExistence(timeout: 2) {
      springboard.buttons["Add Controls"].tap()
      springboard.buttons["Add a Control"].firstMatch.tap()
      let inGallery = springboard.buttons[controlID].firstMatch
      XCTAssertTrue(inGallery.waitForExistence(timeout: 5), "the gallery offers Noberro's Talk control")
      snap("control-gallery")
      inGallery.tap()
      // Leave editing, then Control Center, and open it again with the control in place.
      springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.97)).tap()
      sleep(1)
      XCUIDevice.shared.press(.home)
      openControlCenter()
    }
    XCTAssertTrue(control.waitForExistence(timeout: 5))
    snap("control-center")

    control.tap()
    sleep(3)
    XCUIDevice.shared.press(.home)
    sleep(1)
    snap("control-started")
    XCTAssertEqual(app.state, .runningBackground, "the conversation runs without opening the app")

    app.activate()
    let phase = app.staticTexts["phase"]
    XCTAssertTrue(
      XCTWaiter().wait(
        for: [XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == 'Listening'"), object: phase)],
        timeout: 15) == .completed, "the control started a conversation")
    app.buttons["end"].tap()
  }

  private func openControlCenter() {
    springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.005))
      .press(forDuration: 0.1, thenDragTo: springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.7)))
    _ = springboard.buttons["Add Controls"].waitForExistence(timeout: 3)
  }

  private func snap(_ name: String) {
    guard let screenshots else { return }
    let url = URL(fileURLWithPath: screenshots).appendingPathComponent("\(name).png")
    try? XCUIScreen.main.screenshot().pngRepresentation.write(to: url)
  }
}
