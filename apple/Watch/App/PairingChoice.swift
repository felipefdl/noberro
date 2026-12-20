import NoberroKit

/// What pairing through the iPhone does with the computers the iPhone is paired with: the ones this watch does not
/// have yet are the candidates.
enum PairingChoice: Equatable {
  /// One candidate: pair with it at once.
  case pair(CompanionComputer)
  /// Several candidates, in the iPhone's order (by name): the person picks one.
  case choose([CompanionComputer])
  /// The iPhone is not paired with any computer.
  case phoneHasNone
  /// This watch already has every computer the iPhone is paired with.
  case allPaired

  init(phone: [CompanionComputer], paired: [PairedLink]) {
    guard !phone.isEmpty else {
      self = .phoneHasNone
      return
    }
    let known = Set(paired.map(\.id))
    let candidates = phone.filter { !known.contains($0.id) }
    switch candidates.count {
    case 0: self = .allPaired
    case 1: self = .pair(candidates[0])
    default: self = .choose(candidates)
    }
  }
}
