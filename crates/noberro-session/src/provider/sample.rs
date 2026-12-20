//! Voice samples: a short fixed sentence per language, spoken by a provider's voice so the voice can be heard
//! without a conversation, and the cache that keeps each sample for the life of the process.
//!
//! The sentence is fixed rather than something the assistant said: it is known to be in the chosen language, and
//! every voice says the same words, so walking the voices compares only the voices.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use super::CatalogError;
use crate::audio::Pcm;
use crate::util::BoxFuture;

/// The sentence a voice sample speaks, in one language.
#[derive(Debug, PartialEq, Eq)]
pub struct SampleText {
  /// Its BCP-47 code, as the provider gets it.
  pub language: &'static str,
  /// The language's name, for people.
  pub name: &'static str,
  /// The sentence: about four seconds of speech.
  pub text: &'static str,
}

/// The English sentence, also played for a language with no sentence of its own.
pub const ENGLISH: SampleText = SampleText {
  language: "en",
  name: "English",
  text: "Hi, I'm the voice you picked. This is how I'll sound when we talk.",
};

/// Every sample sentence, English first. A language matches by its full code, else by its first subtag, the first
/// entry winning: plain `pt` is Brazilian Portuguese.
pub const SAMPLE_TEXTS: &[SampleText] = &[
  ENGLISH,
  SampleText {
    language: "pt-BR",
    name: "Portuguese (Brazil)",
    text: "Oi, eu sou a voz que você escolheu. É assim que vou soar quando a gente conversar.",
  },
  SampleText {
    language: "pt-PT",
    name: "Portuguese (Portugal)",
    text: "Olá, sou a voz que escolheste. É assim que vou soar quando falarmos.",
  },
  SampleText {
    language: "es",
    name: "Spanish",
    text: "Hola, soy la voz que elegiste. Así es como sonaré cuando hablemos.",
  },
  SampleText {
    language: "fr",
    name: "French",
    text: "Salut, je suis la voix que tu as choisie. Voilà comment je parlerai quand on discutera.",
  },
  SampleText {
    language: "de",
    name: "German",
    text: "Hallo, ich bin die Stimme, die du gewählt hast. So klinge ich, wenn wir uns unterhalten.",
  },
  SampleText {
    language: "it",
    name: "Italian",
    text: "Ciao, sono la voce che hai scelto. Ecco come suonerò quando parleremo.",
  },
  SampleText {
    language: "nl",
    name: "Dutch",
    text: "Hoi, ik ben de stem die je hebt gekozen. Zo klink ik als we met elkaar praten.",
  },
  SampleText {
    language: "ru",
    name: "Russian",
    text: "Привет, это голос, который вы выбрали. Так я буду звучать, когда мы будем разговаривать.",
  },
  SampleText {
    language: "tr",
    name: "Turkish",
    text: "Merhaba, seçtiğin ses benim. Konuştuğumuzda sesim böyle olacak.",
  },
  SampleText {
    language: "ar",
    name: "Arabic",
    text: "مرحبًا، أنا الصوت الذي اخترته. هكذا سيبدو صوتي عندما نتحدث.",
  },
  SampleText {
    language: "hi",
    name: "Hindi",
    text: "नमस्ते, मैं वह आवाज़ हूँ जो आपने चुनी है। जब हम बात करेंगे, तो मेरी आवाज़ ऐसी ही सुनाई देगी।",
  },
  SampleText {
    language: "bn",
    name: "Bengali",
    text: "হ্যালো, আমি সেই কণ্ঠ যা আপনি বেছে নিয়েছেন। আমরা কথা বললে আমাকে এমনই শোনাবে।",
  },
  SampleText {
    language: "id",
    name: "Indonesian",
    text: "Halo, aku suara yang kamu pilih. Beginilah suaraku saat kita mengobrol.",
  },
  SampleText {
    language: "vi",
    name: "Vietnamese",
    text: "Xin chào, tôi là giọng nói bạn đã chọn. Khi chúng ta trò chuyện, tôi sẽ nghe như thế này.",
  },
  SampleText {
    language: "ja",
    name: "Japanese",
    text: "こんにちは、あなたが選んだ声です。話すときは、こんなふうに聞こえます。",
  },
  SampleText {
    language: "ko",
    name: "Korean",
    text: "안녕하세요, 당신이 고른 목소리예요. 우리가 대화할 때 이렇게 들릴 거예요.",
  },
  SampleText {
    language: "zh",
    name: "Chinese",
    text: "你好，我是你选的声音。我们聊天的时候，我就是这样说话的。",
  },
];

/// The sample sentence for `language` (a BCP-47 code such as `pt-BR`, or a system locale such as `pt_BR`); `None`
/// when no sentence is written for it.
pub fn sample_text(language: &str) -> Option<&'static SampleText> {
  let code = language.trim().replace('_', "-");
  let primary = code.split('-').next().unwrap_or_default();
  SAMPLE_TEXTS
    .iter()
    .find(|sample| sample.language.eq_ignore_ascii_case(&code))
    .or_else(|| {
      SAMPLE_TEXTS.iter().find(|sample| {
        sample
          .language
          .split('-')
          .next()
          .is_some_and(|subtag| subtag.eq_ignore_ascii_case(primary))
      })
    })
}

/// Fetches one sample: provider, API key, voice, sentence.
type Fetch = Arc<
  dyn Fn(String, String, String, &'static SampleText) -> BoxFuture<'static, Result<Pcm, CatalogError>> + Send + Sync,
>;

/// What a sample is kept by: provider, voice, and the language of its sentence.
type Key = (String, String, &'static str);

/// Voice samples kept in memory by provider, voice, and language, so playing one again costs no request. Failures
/// are not kept.
pub struct VoiceSamples {
  kept: Mutex<HashMap<Key, Arc<Pcm>>>,
  fetch: Fetch,
}

impl Default for VoiceSamples {
  fn default() -> Self {
    Self::with_fetch(Arc::new(|provider, api_key, voice, text| {
      Box::pin(async move { super::voice_sample(&provider, &api_key, &voice, text).await })
    }))
  }
}

impl std::fmt::Debug for VoiceSamples {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("VoiceSamples").finish_non_exhaustive()
  }
}

impl VoiceSamples {
  fn with_fetch(fetch: Fetch) -> Self {
    Self {
      kept: Mutex::new(HashMap::new()),
      fetch,
    }
  }

  /// `voice` of `provider` speaking `text`: the kept sample, else a new one from the provider.
  pub async fn get(
    &self,
    provider: &str,
    api_key: &str,
    voice: &str,
    text: &'static SampleText,
  ) -> Result<Arc<Pcm>, CatalogError> {
    let key = (provider.to_owned(), voice.to_owned(), text.language);
    if let Some(kept) = self.kept.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
      return Ok(Arc::clone(kept));
    }
    let pcm = Arc::new((self.fetch)(provider.to_owned(), api_key.to_owned(), voice.to_owned(), text).await?);
    self
      .kept
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(key, Arc::clone(&pcm));
    Ok(pcm)
  }
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::{AtomicUsize, Ordering};

  use super::*;

  #[test]
  fn languages_match_by_code_then_by_first_subtag() {
    let language = |code: &str| sample_text(code).map(|sample| sample.language);
    assert_eq!(language("pt-BR"), Some("pt-BR"));
    assert_eq!(language("pt_PT"), Some("pt-PT"));
    assert_eq!(language("pt"), Some("pt-BR"));
    assert_eq!(language("EN-gb"), Some("en"));
    assert_eq!(language("es-MX"), Some("es"));
    assert_eq!(language("sv"), None);
  }

  #[tokio::test]
  async fn a_sample_is_fetched_once_per_voice_and_language() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let samples = VoiceSamples::with_fetch(Arc::new(move |_, _, voice, _| {
      counted.fetch_add(1, Ordering::Relaxed);
      Box::pin(async move {
        if voice == "nobody" {
          Err(CatalogError("unknown voice".to_owned()))
        } else {
          Ok(vec![1, 2, 3])
        }
      })
    }));
    let english = sample_text("en").unwrap();
    let portuguese = sample_text("pt-BR").unwrap();
    let first = samples.get("xai", "k", "eve", english).await.unwrap();
    let again = samples.get("xai", "k", "eve", english).await.unwrap();
    assert_eq!(*again, vec![1, 2, 3]);
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(calls.load(Ordering::Relaxed), 1, "the second play costs no request");
    samples.get("xai", "k", "eve", portuguese).await.unwrap();
    samples.get("openai", "k", "eve", english).await.unwrap();
    assert_eq!(
      calls.load(Ordering::Relaxed),
      3,
      "another language or provider is another sample"
    );
    assert!(samples.get("xai", "k", "nobody", english).await.is_err());
    assert!(samples.get("xai", "k", "nobody", english).await.is_err());
    assert_eq!(calls.load(Ordering::Relaxed), 5, "a failure is asked again");
  }
}
