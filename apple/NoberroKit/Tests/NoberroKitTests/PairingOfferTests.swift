import Foundation
import Testing

@testable import NoberroKit

struct PairingOfferTests {
  static let fingerprint = Data(repeating: 0xAB, count: 32)
  static let token = Data((0..<32).map { UInt8($0) }).base64URLUnpadded

  static func uri(
    scheme: String = "noberro", version: String = String(remoteProtocolVersion), name: String = "Studio",
    port: String = "3440",
    hosts: [String] = ["192.168.1.20", "studio.local"], ca: String = fingerprint.base64URLUnpadded,
    token: String = token
  ) -> String {
    let hostItems = hosts.map { "h=\($0)" }.joined(separator: "&")
    return "\(scheme)://pair?v=\(version)&n=\(name)&p=\(port)&\(hostItems)&ca=\(ca)&t=\(token)"
  }

  @Test func `parses every field with hosts in order`() throws {
    let offer = try PairingOffer(uri: Self.uri(name: "Jordan%27s%20Studio"))
    #expect(offer.computerName == "Jordan's Studio")
    #expect(offer.port == 3440)
    #expect(offer.hosts == ["192.168.1.20", "studio.local"])
    #expect(offer.caFingerprint == Self.fingerprint)
    #expect(offer.token == Self.token)
  }

  @Test func `parses an opened URL`() throws {
    let url = try #require(URL(string: Self.uri()))
    #expect(try PairingOffer(url: url) == PairingOffer(uri: Self.uri()))
  }

  @Test func `keeps IPv6 hosts`() throws {
    let offer = try PairingOffer(uri: Self.uri(hosts: ["fd7a:115c:a1e0::1"]))
    #expect(offer.hosts == ["fd7a:115c:a1e0::1"])
    #expect(
      PairedLink.url(host: offer.hosts[0], port: offer.port, path: "/v1/talk")?.absoluteString
        == "https://[fd7a:115c:a1e0::1]:3440/v1/talk")
  }

  @Test(arguments: [
    (uri(scheme: "https"), PairingOfferError.notAPairingOffer),
    ("noberro://other?v=1", .notAPairingOffer),
    (uri(version: "1"), .unsupportedVersion("1")),
    (uri(name: ""), .missingField("n")),
    (uri(port: "0"), .invalidPort),
    (uri(port: "70000"), .invalidPort),
    (uri(hosts: []), .missingField("h")),
    (uri(hosts: ["%20%20"]), .missingField("h")),
    (uri(ca: Data(repeating: 1, count: 31).base64URLUnpadded), .invalidFingerprint),
    (uri(ca: Data(repeating: 1, count: 32).base64EncodedString()), .invalidFingerprint),
    (uri(token: "short"), .invalidToken),
  ])
  func `rejects a damaged offer`(uri: String, error: PairingOfferError) {
    #expect(throws: error) { try PairingOffer(uri: uri) }
  }

  @Test func `base64url round trips without padding`() throws {
    let data = Data([0xFB, 0xFF, 0xBF, 0x00, 0x01])
    let text = data.base64URLUnpadded
    #expect(!text.contains("=") && !text.contains("+") && !text.contains("/"))
    #expect(Data(base64URLUnpadded: text) == data)
    #expect(Data(base64URLUnpadded: text + "=") == nil)
  }
}

struct PairedLinkTests {
  @Test func `tries the last working host first`() {
    var link = PairedLink(id: "studio", computerName: "Studio", hosts: ["a", "b", "c"], port: 3440, deviceID: "id")
    #expect(link.orderedHosts == ["a", "b", "c"])
    link.lastHost = "c"
    #expect(link.orderedHosts == ["c", "a", "b"])
    link.lastHost = "gone"
    #expect(link.orderedHosts == ["a", "b", "c"])
  }

  @Test func `normalizes edited hosts`() {
    #expect(
      PairedLink.normalized([" 100.64.0.2 ", "", "studio.local", "100.64.0.2"]) == ["100.64.0.2", "studio.local"])
  }
}

struct PairResponseTests {
  static let ca = Data("a CA certificate".utf8)

  static func body(ca: Data = ca, certificate: String = selfSignedCertificate) -> Data {
    let object: [String: String] = [
      "device_id": "5f0c6a6e-3b1f-4f43-9d0e-6a2d0f7d1c11", "certificate": certificate,
      "ca": ca.base64EncodedString(), "server": "Studio",
    ]
    return (try? JSONSerialization.data(withJSONObject: object)) ?? Data()
  }

  @Test func `accepts a CA that matches the offer`() throws {
    let response = try PairResponse.validate(Self.body(), fingerprint: sha256(Self.ca))
    #expect(response.deviceID == "5f0c6a6e-3b1f-4f43-9d0e-6a2d0f7d1c11")
    #expect(response.server == "Studio")
    #expect(response.ca == Self.ca)
  }

  @Test func `refuses a CA that does not match the offer`() {
    #expect(throws: PairingError.untrustedComputer) {
      try PairResponse.validate(Self.body(), fingerprint: sha256(Data("another CA".utf8)))
    }
  }

  @Test func `refuses a certificate that does not parse`() {
    #expect(throws: PairingError.invalidResponse) {
      try PairResponse.validate(
        Self.body(certificate: Data("junk".utf8).base64EncodedString()), fingerprint: sha256(Self.ca))
    }
  }

  @Test func `encodes the pair request with the wire names`() throws {
    let data = try PairRequest.encode(PairRequest(token: "t", name: "Jordan's iPhone", platform: "ios", publicKey: "k"))
    let object = try #require(try JSONSerialization.jsonObject(with: data) as? [String: String])
    #expect(object == ["token": "t", "name": "Jordan's iPhone", "platform": "ios", "public_key": "k"])
  }

  /// A self-signed P-256 certificate for `CN=noberro-test`, only parsed here.
  static let selfSignedCertificate = [
    "MIIBYjCCAQigAwIBAgIUa6r4yiBRzWBRWPNxzy/7Ikg3zogwCgYIKoZIzj0EAwIwFzEVMBMGA1UEAwwMbm9iZXJyby10ZXN0MB4X",
    "DTI2MTIxNzA1MTMyOVoXDTM2MTIxNDA1MTMyOVowFzEVMBMGA1UEAwwMbm9iZXJyby10ZXN0MFkwEwYHKoZIzj0CAQYIKoZIzj0D",
    "AQcDQgAEZd2Fs48FEG8FdGhp+QvLjubAHEcrCAsWyA9PhfQsh74CJsP9vhyTqBP0ZXjaF6ACMUzR4Ag7lFnuGeoOv0Mzp6MyMDAw",
    "HQYDVR0OBBYEFHDGxLTO3O36cy9hf6FRuaff80TJMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSAAwRQIgP6YjztkmFxlO",
    "MksHFjr77xe0DgTDrAtLSdnm2fuEA6ICIQCJzzTa72H2IX2pqdOlNGuRwO+DtQc7YdbMlIlx92OgsA==",
  ].joined()
}
