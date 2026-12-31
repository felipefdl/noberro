import XCTest

/// Two computers against two of `noberro-remote`'s loopback listeners, named Studio and Office: pairs both (Office
/// last, so it is selected), switches to Studio in Settings, talks with it, finds the computer rows disabled while
/// live, ends, keeps the selection across a relaunch, and unpairs Studio, leaving Office.
///
/// Skipped unless `NOBERRO_UI_STUDIO_URI` and `NOBERRO_UI_OFFICE_URI` hold unused offers from a listener started
/// with `--name Studio` and one with `--name Office` (pass them as `TEST_RUNNER_NOBERRO_UI_STUDIO_URI` and
/// `TEST_RUNNER_NOBERRO_UI_OFFICE_URI`). With `NOBERRO_UI_SCREENSHOTS` naming a folder on the host, each step saves
/// a screenshot there. The watch simulator has no microphone, so it talks with `-NoberroPlaybackOnly YES`.
final class MultiComputerUITests: XCTestCase {
  private let environment = ProcessInfo.processInfo.environment

  override func setUpWithError() throws {
    continueAfterFailure = false
  }

  @MainActor
  func testPairsTwoComputersSwitchesTalksAndUnpairs() throws {
    guard let studio = environment["NOBERRO_UI_STUDIO_URI"], let office = environment["NOBERRO_UI_OFFICE_URI"],
      !studio.isEmpty, !office.isEmpty
    else {
      throw XCTSkip(
        "Set TEST_RUNNER_NOBERRO_UI_STUDIO_URI and TEST_RUNNER_NOBERRO_UI_OFFICE_URI to unused offers from two listeners."
      )
    }
    let app = XCUIApplication()
    app.launchArguments = [
      "-NoberroForget", "YES", "-NoberroPairingURI", "\(studio) \(office)", "-NoberroPlaybackOnly", "YES",
    ]
    app.launch()

    // Both paired; the one paired last is selected.
    let status = app.staticTexts["status"]
    let talk = app.buttons["talk"]
    XCTAssertTrue(talk.waitForExistence(timeout: 30), "the watch did not pair")
    wait(for: status, label: "Office", timeout: 10)
    let titleFrame = status.frame
    let talkFrame = talk.frame
    snap("watch-1-office-selected")

    // Switch to Studio in Settings.
    openSettings(app)
    let rows = app.buttons.matching(identifier: "computerRow")
    XCTAssertEqual(rows.count, 2)
    XCTAssertTrue(row(rows, "Office").isSelected, "the selected computer is marked")
    XCTAssertFalse(row(rows, "Studio").isSelected)
    snap("watch-2-settings-two")
    row(rows, "Studio").tap()
    XCTAssertTrue(talk.waitForExistence(timeout: 5), "picking a computer returns to the talk screen")
    wait(for: status, label: "Studio", timeout: 5)
    // The title is centered, so its width follows the name; its row stays put.
    XCTAssertEqual(status.frame.origin.y, titleFrame.origin.y, "the title row stays put with another computer")
    XCTAssertEqual(status.frame.height, titleFrame.height)
    XCTAssertEqual(status.frame.midX, titleFrame.midX, accuracy: 0.5)
    XCTAssertEqual(talk.frame, talkFrame, "the talk control stays put with another computer")
    snap("watch-3-studio-selected")

    // Talk with Studio.
    talk.tap()
    wait(for: status, label: "Listening with Studio", timeout: 20)
    XCTAssertEqual(status.frame.origin.y, titleFrame.origin.y, "the title row stays put while live")
    XCTAssertEqual(status.frame.height, titleFrame.height, "the title row keeps its height while live")
    snap("watch-4-listening-studio")

    // The computer rows are disabled while live.
    openSettings(app)
    XCTAssertFalse(row(rows, "Office").isEnabled, "the selection does not change while live")
    XCTAssertFalse(row(rows, "Studio").isEnabled)
    XCTAssertFalse(app.buttons["pairAnother"].isEnabled)
    snap("watch-5-settings-live")
    goBack(app)

    let end = app.buttons["end"]
    XCTAssertTrue(end.waitForExistence(timeout: 5))
    end.tap()
    XCTAssertTrue(talk.waitForExistence(timeout: 15), "the conversation did not end")
    wait(for: status, label: "Studio", timeout: 5)
    snap("watch-6-ended")

    // The last used computer survives a relaunch.
    app.terminate()
    app.launchArguments = []
    app.launch()
    XCTAssertTrue(talk.waitForExistence(timeout: 15))
    wait(for: status, label: "Studio", timeout: 10)
    snap("watch-7-relaunched")

    // Unpairing Studio leaves Office, selected, on the talk screen.
    unpairSelected(app)
    XCTAssertTrue(talk.waitForExistence(timeout: 15), "the talk screen stays with a computer left")
    wait(for: status, label: "Office", timeout: 10)
    snap("watch-8-studio-unpaired")
    openSettings(app)
    XCTAssertEqual(rows.count, 1)
    XCTAssertTrue(row(rows, "Office").exists)
    snap("watch-9-settings-office")
    goBack(app)

    unpairSelected(app)
    XCTAssertTrue(app.buttons["pair"].waitForExistence(timeout: 15), "the watch did not return to pairing")
    snap("watch-10-unpaired")
  }

  // MARK: Helpers

  /// The Settings row of a computer, by its name.
  @MainActor
  private func row(_ rows: XCUIElementQuery, _ name: String) -> XCUIElement {
    rows.matching(NSPredicate(format: "label == %@", name)).firstMatch
  }

  @MainActor
  private func openSettings(_ app: XCUIApplication) {
    let settings = app.buttons["settings"].firstMatch
    XCTAssertTrue(settings.waitForExistence(timeout: 10))
    settings.tap()
    XCTAssertTrue(app.buttons["pairAnother"].waitForExistence(timeout: 5))
  }

  @MainActor
  private func goBack(_ app: XCUIApplication) {
    let back = app.navigationBars.buttons.firstMatch
    XCTAssertTrue(back.waitForExistence(timeout: 5))
    back.tap()
    XCTAssertTrue(app.buttons["settings"].firstMatch.waitForExistence(timeout: 5))
  }

  @MainActor
  private func unpairSelected(_ app: XCUIApplication) {
    openSettings(app)
    // Unpair is below the computers: scroll until the list shows it.
    let unpair = app.buttons["unpair"]
    for _ in 0..<5 where !(unpair.exists && unpair.isHittable) {
      app.swipeUp()
    }
    XCTAssertTrue(unpair.exists && unpair.isHittable)
    unpair.tap()
    let confirm = app.buttons.matching(NSPredicate(format: "label == 'Unpair' AND identifier != 'unpair'")).firstMatch
    XCTAssertTrue(confirm.waitForExistence(timeout: 5))
    confirm.tap()
  }

  @MainActor
  private func snap(_ name: String) {
    let screenshot = XCUIScreen.main.screenshot()
    let attachment = XCTAttachment(screenshot: screenshot)
    attachment.name = name
    attachment.lifetime = .keepAlways
    add(attachment)
    guard let folder = environment["NOBERRO_UI_SCREENSHOTS"] else { return }
    try? screenshot.pngRepresentation.write(to: URL(filePath: folder).appending(path: "\(name).png"))
  }

  @MainActor
  private func wait(
    for element: XCUIElement, label: String, timeout: TimeInterval, file: StaticString = #filePath, line: UInt = #line
  ) {
    let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: "label == %@", label), object: element)
    let result = XCTWaiter().wait(for: [expectation], timeout: timeout)
    XCTAssertEqual(result, .completed, "expected \(label), saw \(element.label)", file: file, line: line)
  }
}
