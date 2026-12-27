//! WER/CER with a Hinglish-aware normaliser.
//!
//! Normalisation: NFC, lower-case, keep letters/digits and Devanagari characters (including
//! matras, which live in U+0900..=U+097F), replace everything else (punctuation, danda, quotes,
//! dashes) with a space, collapse whitespace. Devanagari digits are mapped to ASCII digits so
//! `१०` and `10` compare equal.

use hinglish_core::script::is_devanagari;
use unicode_normalization::UnicodeNormalization;

pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.nfc().flat_map(|c| c.to_lowercase()) {
        let mapped = match c {
            '\u{0966}'..='\u{096F}' => Some(char::from(b'0' + (c as u32 - 0x0966) as u8)),
            _ => None,
        };
        if let Some(d) = mapped {
            out.push(d);
        } else if c.is_alphanumeric()
            || (is_devanagari(c) && !matches!(c, '\u{0964}' | '\u{0965}' | '\u{0970}' | '\u{0971}'))
        {
            out.push(c);
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace()
        .map(|tok| number_word_to_digits(tok).unwrap_or(tok))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Map standalone English number words to digits so `ten` and `10` compare equal. Hindi
/// number words (`ek`, `do`, `teen`, `das`, …) are intentionally left alone.
fn number_word_to_digits(tok: &str) -> Option<&'static str> {
    Some(match tok {
        "zero" => "0",
        "one" => "1",
        "two" => "2",
        "three" => "3",
        "four" => "4",
        "five" => "5",
        "six" => "6",
        "seven" => "7",
        "eight" => "8",
        "nine" => "9",
        "ten" => "10",
        "eleven" => "11",
        "twelve" => "12",
        "thirteen" => "13",
        "fourteen" => "14",
        "fifteen" => "15",
        "sixteen" => "16",
        "seventeen" => "17",
        "eighteen" => "18",
        "nineteen" => "19",
        "twenty" => "20",
        "thirty" => "30",
        "forty" => "40",
        "fifty" => "50",
        "sixty" => "60",
        "seventy" => "70",
        "eighty" => "80",
        "ninety" => "90",
        "hundred" => "100",
        "thousand" => "1000",
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WerResult {
    pub wer: f64,
    pub substitutions: usize,
    pub deletions: usize,
    pub insertions: usize,
    pub ref_words: usize,
    pub hyp_words: usize,
}

/// Word error rate on normalised text. If the reference has no words, WER is 0 for an empty
/// hypothesis and 1 otherwise.
pub fn wer(reference: &str, hypothesis: &str) -> WerResult {
    let ref_norm = normalize(reference);
    let hyp_norm = normalize(hypothesis);
    let r: Vec<&str> = ref_norm.split_whitespace().collect();
    let h: Vec<&str> = hyp_norm.split_whitespace().collect();
    let (substitutions, deletions, insertions) = edit_ops(&r, &h);
    let ref_words = r.len();
    let wer = if ref_words == 0 {
        if h.is_empty() { 0.0 } else { 1.0 }
    } else {
        (substitutions + deletions + insertions) as f64 / ref_words as f64
    };
    WerResult {
        wer,
        substitutions,
        deletions,
        insertions,
        ref_words,
        hyp_words: h.len(),
    }
}

/// Character error rate on normalised text with whitespace removed.
pub fn cer(reference: &str, hypothesis: &str) -> f64 {
    let r: Vec<char> = normalize(reference)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let h: Vec<char> = normalize(hypothesis)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if r.is_empty() {
        return if h.is_empty() { 0.0 } else { 1.0 };
    }
    levenshtein(&r, &h) as f64 / r.len() as f64
}

fn edit_ops(a: &[&str], b: &[&str]) -> (usize, usize, usize) {
    let n = a.len();
    let m = b.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in dp.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in dp[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            dp[i][j] = (dp[i - 1][j - 1] + cost)
                .min(dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1);
        }
    }
    let (mut i, mut j) = (n, m);
    let (mut s, mut d, mut ins) = (0usize, 0usize, 0usize);
    while i > 0 || j > 0 {
        if i > 0 && j > 0 {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            if dp[i][j] == dp[i - 1][j - 1] + cost {
                if cost == 1 {
                    s += 1;
                }
                i -= 1;
                j -= 1;
                continue;
            }
        }
        if i > 0 && dp[i][j] == dp[i - 1][j] + 1 {
            d += 1;
            i -= 1;
        } else {
            ins += 1;
            j -= 1;
        }
    }
    (s, d, ins)
}

fn levenshtein<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let n = a.len();
    let m = b.len();
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        cur[0] = i;
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j - 1] + cost).min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[m]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_case_and_punctuation() {
        assert_eq!(normalize("Kal, Morning! 10 baje."), "kal morning 10 baje");
        assert_eq!(normalize("कल मॉर्निंग।"), "कल मॉर्निंग");
        assert_eq!(normalize("  "), "");
    }

    #[test]
    fn normalise_devanagari_digits() {
        assert_eq!(normalize("१० बजे"), "10 बजे");
    }

    #[test]
    fn normalise_english_number_words() {
        assert_eq!(
            normalize("meeting kal morning ten baje hai"),
            "meeting kal morning 10 baje hai"
        );
        assert_eq!(normalize("ek minute ruko"), "ek minute ruko");
        assert_eq!(normalize("one minute"), "1 minute");
    }

    #[test]
    fn perfect_match_is_zero() {
        let r = wer(
            "kal morning 10 baje meeting hai",
            "Kal morning 10 baje meeting hai.",
        );
        assert_eq!(r.wer, 0.0);
        assert_eq!(cer("kal morning", "kal morning"), 0.0);
    }

    #[test]
    fn one_substitution() {
        let r = wer("kal morning meeting hai", "kal morning miting hai");
        assert_eq!(r.substitutions, 1);
        assert_eq!(r.deletions, 0);
        assert_eq!(r.insertions, 0);
        assert!((r.wer - 0.25).abs() < 1e-9);
    }

    #[test]
    fn deletion_and_insertion() {
        let r = wer("a b c d", "a c d e");
        assert_eq!(r.substitutions + r.deletions + r.insertions, 2);
        assert!((r.wer - 0.5).abs() < 1e-9);
    }

    #[test]
    fn empty_reference() {
        assert_eq!(wer("", "").wer, 0.0);
        assert_eq!(wer("", "something").wer, 1.0);
    }

    #[test]
    fn cer_counts_characters() {
        // "ladka" vs "larka": one substitution out of 5 chars.
        let c = cer("ladka", "larka");
        assert!((c - 0.2).abs() < 1e-9);
    }
}
