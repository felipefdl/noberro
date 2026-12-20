//! Matching a name as it was heard to the names the tools know.
//!
//! Speech recognition gets made-up names wrong: `xvan` comes back as "X-Men", "x man", "ex van", or "expand", and
//! `noberro` as "hurler". A lookup takes the exact name, then the name ignoring case, punctuation, and
//! spaces; otherwise it scores every known name by how close it looks and sounds and takes the best one when it is
//! close enough and clearly ahead of the next.

/// How a heard name matched the known ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameMatch<'a> {
  /// The name itself, or the same ignoring case, punctuation, and spaces.
  Same(&'a str),
  /// Not the same, but clearly the closest: use it and say so.
  Close(&'a str),
  /// Several names are about as close, closest first: ask which one.
  Several(Vec<&'a str>),
  /// Nothing is near.
  Nothing,
}

/// The lowest score a guess may have.
const FLOOR: f64 = 0.55;
/// How far the best guess must lead the next one to be used without asking.
const MARGIN: f64 = 0.12;

/// Matches `heard` against `names` (duplicates are fine).
pub fn best<'a>(heard: &str, names: &[&'a str]) -> NameMatch<'a> {
  let heard = heard.trim();
  if let Some(name) = names.iter().find(|name| **name == heard) {
    return NameMatch::Same(name);
  }
  let distinct = distinct(names);
  let key = normalize(heard);
  let same: Vec<&'a str> = distinct.iter().copied().filter(|name| normalize(name) == key).collect();
  match same.as_slice() {
    [name] => return NameMatch::Same(name),
    [_, _, ..] => return NameMatch::Several(same),
    [] => {}
  }
  if key.chars().count() < 3 {
    return NameMatch::Nothing;
  }
  let scored = scored(&key, &distinct);
  let Some((top, _)) = scored.first() else {
    return NameMatch::Nothing;
  };
  let near: Vec<&'a str> = scored
    .iter()
    .filter(|(score, _)| *score >= FLOOR && top - score < MARGIN)
    .map(|(_, name)| *name)
    .collect();
  match near.as_slice() {
    [] => NameMatch::Nothing,
    [name] => NameMatch::Close(name),
    _ => NameMatch::Several(near),
  }
}

/// `names` (without duplicates) from the closest to `heard` to the farthest.
pub fn ranked<'a>(heard: &str, names: &[&'a str]) -> Vec<&'a str> {
  scored(&normalize(heard), &distinct(names))
    .into_iter()
    .map(|(_, name)| name)
    .collect()
}

fn distinct<'a>(names: &[&'a str]) -> Vec<&'a str> {
  let mut distinct: Vec<&'a str> = Vec::with_capacity(names.len());
  for name in names {
    if !distinct.contains(name) {
      distinct.push(name);
    }
  }
  distinct
}

/// Every name with its score against the normalized `key`, best first (ties keep the given order).
fn scored<'a>(key: &str, names: &[&'a str]) -> Vec<(f64, &'a str)> {
  let mut scored: Vec<(f64, &'a str)> = names.iter().map(|name| (score(key, &normalize(name)), *name)).collect();
  scored.sort_by(|a, b| b.0.total_cmp(&a.0));
  scored
}

/// How close two normalized names look and sound, 0 to 1: mostly their spelling, then their consonants after
/// folding sounds alike, then whether they start with the same sound.
fn score(heard: &str, name: &str) -> f64 {
  let (heard, name) = (spoken(heard), spoken(name));
  let spelling = similarity(&heard, &name);
  let consonants = similarity(&skeleton(&heard), &skeleton(&name));
  let start = if heard.chars().next() == name.chars().next() {
    1.0
  } else {
    0.0
  };
  0.5f64.mul_add(spelling, 0.35f64.mul_add(consonants, 0.15 * start))
}

/// 1 minus the edit distance over the longer length.
fn similarity(a: &str, b: &str) -> f64 {
  let longest = a.chars().count().max(b.chars().count());
  if longest == 0 {
    return 1.0;
  }
  1.0 - ratio(strsim::osa_distance(a, b), longest)
}

#[expect(
  clippy::as_conversions,
  clippy::cast_precision_loss,
  reason = "name lengths are tiny, far below f64's exact integer range"
)]
fn ratio(part: usize, whole: usize) -> f64 {
  part as f64 / whole as f64
}

/// Lowercase letters and digits only: "Hurl-Eur" and "hurl eur" are both `noberro`.
fn normalize(name: &str) -> String {
  name
    .chars()
    .filter(|c| c.is_alphanumeric())
    .flat_map(char::to_lowercase)
    .collect()
}

/// A normalized name as it sounds when spelled out: a leading "ex" or "eks" is the letter x.
fn spoken(name: &str) -> String {
  ["eks", "ecs", "ex"]
    .iter()
    .find_map(|prefix| name.strip_prefix(prefix).map(|rest| format!("x{rest}")))
    .unwrap_or_else(|| name.to_owned())
}

/// The consonants after folding sounds alike (voiced and unvoiced pairs, c/k/q, z/s, w/v), with the first letter
/// kept whatever it is and repeats collapsed.
fn skeleton(name: &str) -> String {
  let mut key = String::new();
  for (index, c) in name.chars().enumerate() {
    let folded = match c {
      'c' | 'k' | 'q' | 'g' => 'k',
      'z' | 's' => 's',
      'w' | 'v' | 'f' => 'f',
      'b' | 'p' => 'p',
      'd' | 't' => 't',
      'y' => 'i',
      other => other,
    };
    if index > 0 && matches!(folded, 'a' | 'e' | 'i' | 'o' | 'u') {
      continue;
    }
    if !key.ends_with(folded) {
      key.push(folded);
    }
  }
  key
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Project names as the person has them.
  const PROJECTS: [&str; 6] = ["xvan", "working", "noberro", "bluejay-agent", "admin", "skills"];

  #[test]
  fn bad_transcriptions_of_short_made_up_names_resolve_to_the_clear_nearest() {
    for heard in ["xmen", "X-Men", "x man", "xman", "ex van", "expand"] {
      assert_eq!(best(heard, &PROJECTS), NameMatch::Close("xvan"), "{heard}");
    }
    assert_eq!(best("nobero", &PROJECTS), NameMatch::Close("noberro"));
    assert_eq!(best("skill", &PROJECTS), NameMatch::Close("skills"));
    assert_eq!(best("blue jay agent", &PROJECTS), NameMatch::Same("bluejay-agent"));
    assert_eq!(best("Working", &PROJECTS), NameMatch::Same("working"));
  }

  #[test]
  fn names_about_as_close_are_all_returned_and_far_ones_never_match() {
    assert_eq!(
      best("xman", &["xvan", "xmas"]),
      NameMatch::Several(vec!["xvan", "xmas"])
    );
    for far in ["kiwi", "server", "documentation", "banana"] {
      assert_eq!(best(far, &PROJECTS), NameMatch::Nothing, "{far}");
    }
    assert_eq!(best("xb", &PROJECTS), NameMatch::Nothing, "too short to guess");
    assert_eq!(best("Api", &["api", "API"]), NameMatch::Several(vec!["api", "API"]));
  }

  #[test]
  fn candidates_come_closest_first() {
    assert_eq!(ranked("X-Men", &PROJECTS).first(), Some(&"xvan"));
    assert_eq!(ranked("nober", &PROJECTS).first(), Some(&"noberro"));
    assert_eq!(ranked("kiwi", &PROJECTS).len(), PROJECTS.len());
  }
}
