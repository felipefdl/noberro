import Foundation

/// The computer's addresses as the settings sheet edits them.
enum HostList {
  /// Why an edited list cannot be saved.
  enum Problem: Equatable {
    case empty
    case invalid(String)

    var message: String {
      switch self {
      case .empty: "Add at least one address."
      case .invalid(let host): "\"\(host)\" isn't a name or IP address. Leave out http:// and the port."
      }
    }
  }

  /// The addresses to save: trimmed, blanks dropped, duplicates removed, in the order given.
  static func normalized(_ hosts: [String]) -> [String] {
    var seen = Set<String>()
    return hosts.compactMap { host in
      let trimmed = host.trimmingCharacters(in: .whitespacesAndNewlines)
      guard !trimmed.isEmpty, seen.insert(trimmed.lowercased()).inserted else { return nil }
      return trimmed
    }
  }

  /// The first problem in an edited list, or nil when it can be saved.
  static func problem(in hosts: [String]) -> Problem? {
    let hosts = normalized(hosts)
    guard !hosts.isEmpty else { return .empty }
    return hosts.first { !isHost($0) }.map(Problem.invalid)
  }

  /// A DNS name, an IPv4 address, or an IPv6 address (bracketed or not); no scheme, port, path, or spaces.
  static func isHost(_ host: String) -> Bool {
    var host = Substring(host)
    if host.hasPrefix("["), host.hasSuffix("]") {
      host = host.dropFirst().dropLast()
    }
    guard !host.isEmpty, host.count <= 253 else { return false }
    if host.contains(":") {
      return host.allSatisfy { $0.isHexDigit || $0 == ":" || $0 == "." || $0 == "%" }
        && host.filter { $0 == ":" }.count >= 2
    }
    return host.split(separator: ".", omittingEmptySubsequences: false).allSatisfy { label in
      (1...63).contains(label.count) && label.first != "-" && label.last != "-"
        && label.allSatisfy { ($0.isASCII && ($0.isLetter || $0.isNumber)) || $0 == "-" }
    }
  }
}
