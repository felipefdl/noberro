import Foundation

extension Data {
  /// Decodes base64url without padding, rejecting any other alphabet or padding.
  init?(base64URLUnpadded text: String) {
    let allowed = Set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_")
    guard text.allSatisfy(allowed.contains), text.count % 4 != 1 else { return nil }
    var standard = text.replacing("-", with: "+").replacing("_", with: "/")
    standard.append(String(repeating: "=", count: (4 - standard.count % 4) % 4))
    self.init(base64Encoded: standard)
  }

  /// Encodes as base64url without padding.
  var base64URLUnpadded: String {
    base64EncodedString().replacing("+", with: "-").replacing("/", with: "_").replacing("=", with: "")
  }
}
