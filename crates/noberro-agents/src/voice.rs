//! Whether text meant for an agent is written in the person's own voice.
//!
//! `send_message` and `start_agent` type text into an agent as if the person had typed it. A model sometimes writes
//! a report about the person instead ("The user wants…"), and once it does, its later messages copy the slip, so
//! `Agents::call` refuses such text from external clients. Noberro's own session is never refused for its wording.

/// Words after "The user" or "The person" that make the sentence a report about them.
const REPORTING: [&str; 23] = [
  "is",
  "was",
  "has",
  "wants",
  "wanted",
  "would",
  "asks",
  "asked",
  "needs",
  "needed",
  "noticed",
  "says",
  "said",
  "decided",
  "prefers",
  "thinks",
  "mentioned",
  "clarified",
  "requested",
  "reports",
  "reported",
  "just",
  "also",
];

/// Whether `text` reports on the person rather than speaking as them.
///
/// A report is a sentence that begins with exactly "The user" or "The person" followed by a reporting word ("is",
/// "wants", "asked", …). A sentence begins at the start of the text, after ". ", "? ", "! ", or ": ", or after a line
/// break; leading whitespace and an opening quote are skipped. Lowercase or mid-sentence mentions ("When the user
/// connects", "The user table") are not reports.
pub fn reports_on_person(text: &str) -> bool {
  let mut chars = text.char_indices().peekable();
  let mut starts = vec![0];
  while let Some((index, char)) = chars.next() {
    match char {
      '\n' => starts.push(index + 1),
      '.' | '?' | '!' | ':' if chars.peek().is_some_and(|(_, next)| *next == ' ') => starts.push(index + 2),
      _ => {}
    }
  }
  starts
    .into_iter()
    .any(|start| text.get(start..).is_some_and(begins_report))
}

/// Whether `sentence` begins with "The user" or "The person" and a reporting word.
fn begins_report(sentence: &str) -> bool {
  let sentence = sentence.trim_start();
  let sentence = sentence
    .strip_prefix(['"', '\'', '\u{201c}', '\u{2018}'])
    .unwrap_or(sentence);
  let Some(rest) = sentence
    .strip_prefix("The user ")
    .or_else(|| sentence.strip_prefix("The person "))
  else {
    return false;
  };
  let word = rest
    .split(|char: char| !char.is_alphabetic())
    .next()
    .unwrap_or_default();
  REPORTING.contains(&word)
}

#[cfg(test)]
mod tests {
  use super::reports_on_person;

  #[test]
  fn sentences_that_report_on_the_person_are_caught() {
    for text in [
      "The user noticed the app starts with 16k.",
      "The user is clarifying: 16k means characters.",
      "The user wants to discuss the release system. They want you to copy it.",
      "Show only the character count. The user wants to remove the token estimate.",
      "The person asked whether the build passed.",
      "Done?\n  \"The user also wants a changelog.",
    ] {
      assert!(reports_on_person(text), "{text}");
    }
  }

  #[test]
  fn requests_and_text_about_a_products_users_pass() {
    for text in [
      "When the user connects, read the device parameter.",
      "The user table has a duplicate index.",
      "Check whether the user's Apple ID is in the group.",
      "the user wants to opt out",
      "I want to remove the token estimate.",
      "The users wants a newer list.",
      "The user isolation test fails.",
    ] {
      assert!(!reports_on_person(text), "{text}");
    }
  }
}
