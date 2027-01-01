import NoberroKit
import Testing
import UIKit

@testable import Noberro

struct AppSurfacesTests {
  @Test(arguments: [false, true])
  func `connecting CarPlay changes only the voice surface`(carConnected: Bool) {
    let phone = AppSurfaces(idiom: .phone, carConnected: carConnected)
    #expect(phone.chat == .iPhone)
    #expect(phone.voice == (carConnected ? .carPlay : .iPhone))

    let tablet = AppSurfaces(idiom: .pad, carConnected: carConnected)
    #expect(tablet.chat == .iPad)
    #expect(tablet.voice == (carConnected ? .carPlay : .iPad))
  }
}
