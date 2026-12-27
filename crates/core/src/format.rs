//! Final output formatting: optional punctuation removal and sentence capitalisation.
//!
//! Applied after conversion and the word bank, just before injection.

use crate::sanitize::sanitize;
use crate::transliterate::capitalize_sentences;

/// Apply the user's output formatting to the final text.
pub fn finalize_text(text: &str, capitalize: bool, punctuation: bool) -> String {
    let mut out = if punctuation {
        text.to_string()
    } else {
        strip_punctuation(text)
    };
    if capitalize {
        out = capitalize_sentences(&out);
    }
    sanitize(&out)
}

/// Remove sentence punctuation while keeping apostrophes (`it's`), hyphens (`2-3`) and digits.
pub fn strip_punctuation(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '.' | ',' | '!' | '?' | ';' | ':') {
            continue;
        }
        out.push(c);
    }
    sanitize(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punctuation_can_be_removed() {
        assert_eq!(
            finalize_text("Kal morning, das baje meeting hai!", false, false),
            "Kal morning das baje meeting hai"
        );
        assert_eq!(
            finalize_text("It's 2-3 years, right?", false, false),
            "It's 2-3 years right"
        );
        assert_eq!(
            finalize_text("Kal morning, das baje meeting hai!", false, true),
            "Kal morning, das baje meeting hai!"
        );
    }

    #[test]
    fn capitalisation_is_optional_and_sentence_aware() {
        assert_eq!(
            finalize_text("kal morning hai. phir meeting hai!", true, true),
            "Kal morning hai. Phir meeting hai!"
        );
        assert_eq!(
            finalize_text("kal morning hai. phir meeting hai!", false, true),
            "kal morning hai. phir meeting hai!"
        );
        // A sentence starting with a digit is not altered.
        assert_eq!(
            finalize_text("2-3 years mein badal jayega.", true, true),
            "2-3 years mein badal jayega."
        );
        // Leading quotes are skipped.
        assert_eq!(
            finalize_text("\"kal morning\" hai.", true, true),
            "\"Kal morning\" hai."
        );
    }

    #[test]
    fn devanagari_is_untouched_by_capitalisation() {
        assert_eq!(
            finalize_text("कल मॉर्निंग 10 बजे मीटिंग है।", true, true),
            "कल मॉर्निंग 10 बजे मीटिंग है।"
        );
    }
}
