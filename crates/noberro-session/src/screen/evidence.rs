//! Whether the words a model quotes to justify a screen call were said. What they ask for is not judged here.

/// Whether `quote` is a run of whole words of `request`. Case, spacing, and punctuation may differ: a transcript and
/// a model's quote of it differ in those.
pub fn quoted(quote: &str, request: &str) -> bool {
  let quote = words(quote);
  !quote.is_empty() && words(request).windows(quote.len()).any(|said| said == quote)
}

/// The words of `text` in lower case, without punctuation. In scripts written without spaces between words, each
/// character is a word.
fn words(text: &str) -> Vec<String> {
  let mut words = Vec::new();
  let mut current = String::new();
  for c in text.chars().flat_map(char::to_lowercase) {
    let unspaced = is_unspaced(c);
    if !unspaced && !is_separator(c) {
      current.push(c);
      continue;
    }
    if !current.is_empty() {
      words.push(std::mem::take(&mut current));
    }
    if unspaced {
      words.push(c.to_string());
    }
  }
  if !current.is_empty() {
    words.push(current);
  }
  words
}

/// Thai, Lao, Myanmar, Khmer, kana, and Han.
const fn is_unspaced(c: char) -> bool {
  matches!(
    c,
    '\u{e00}'..='\u{eff}'
      | '\u{1000}'..='\u{109f}'
      | '\u{1780}'..='\u{17ff}'
      | '\u{3040}'..='\u{30ff}'
      | '\u{3400}'..='\u{4dbf}'
      | '\u{4e00}'..='\u{9fff}'
      | '\u{f900}'..='\u{faff}'
      | '\u{20000}'..='\u{3ffff}'
  )
}

/// Not "anything but letters and digits": the vowel signs and joiners of many scripts are neither.
const fn is_separator(c: char) -> bool {
  c.is_whitespace()
    || c.is_ascii_punctuation()
    || matches!(
      c,
      '¿' | '¡' | '«' | '»' | '·' | '،' | '؛' | '؟' | '۔' | '।' | '॥'
        | '\u{2000}'..='\u{200b}' | '\u{2010}'..='\u{206f}' | '\u{3000}'..='\u{303f}'
        | '\u{ff00}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff20}'
    )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_run_of_whole_words_is_quoted_whatever_its_case_spacing_and_punctuation() {
    for (quote, request) in [
      ("my screen", "Look at my screen and tell me what's wrong."),
      ("“Look at  MY screen…”", "Hey, look at my screen."),
      ("what’s wrong", "Look at my screen and tell me what's wrong."),
      ("Não, olha a minha tela", "não olha a minha tela, por favor"),
      ("мой экран", "Посмотри на Мой экран!"),
      ("मेरी स्क्रीन", "मेरी स्क्रीन देखो।"),
      ("شاشتي", "انظر إلى شاشتي؟"),
      ("내 화면", "내 화면 좀 봐줘"),
      ("我的屏幕", "看一下我的屏幕。"),
      ("この画面", "ねえ、この画面を見て"),
      ("หน้าจอ", "ดูหน้าจอของฉัน"),
    ] {
      assert!(quoted(quote, request), "{quote:?} in {request:?}");
    }
  }

  #[test]
  fn words_that_were_not_said_together_are_not_quoted() {
    for (quote, request) in [
      ("", "Look at my screen."),
      (" … ", "Look at my screen."),
      ("my screen", ""),
      ("my screen", "How are the agents doing?"),
      ("creen", "Look at my screen."),
      ("look my screen", "Look at my screen."),
      ("screen my", "Look at my screen."),
      ("look at my screen now", "Look at my screen."),
      ("स्क्री", "मेरी स्क्रीन देखो"),
      ("你的屏幕", "看一下我的屏幕。"),
    ] {
      assert!(!quoted(quote, request), "{quote:?} in {request:?}");
    }
  }
}
