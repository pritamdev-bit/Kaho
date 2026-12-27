//! User word bank: post-processing replacements for words/phrases the model often misspells.
//!
//! Entries are applied to the final Roman transcript (after conversion and sanitisation) in a
//! single left-to-right pass, longest phrase first at each position. Matching is whole-word and
//! case-insensitive; punctuation and spacing around a match are preserved. Replacements are not
//! re-scanned, so entries cannot chain into each other.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordBankEntry {
    /// The word or phrase as the model writes it (e.g. `kaaphi`, `do tin`).
    pub from: String,
    /// The replacement (e.g. `kaafi`, `2-3`). Empty means delete the matched words.
    pub to: String,
}

/// Apply the word bank to `text`.
pub fn apply_word_bank(text: &str, entries: &[WordBankEntry]) -> String {
    if text.is_empty() || entries.is_empty() {
        return text.to_string();
    }

    // Parse entries into normalized word sequences; skip empty and no-op entries.
    let mut parsed: Vec<ParsedEntry> = Vec::new();
    for entry in entries {
        let from_words = words_of(&entry.from);
        if from_words.is_empty() {
            continue;
        }
        let to = entry.to.trim();
        if from_words == words_of(to) && entry.from.trim() == to {
            continue;
        }
        parsed.push(ParsedEntry {
            words: from_words,
            to: to.to_string(),
        });
    }
    if parsed.is_empty() {
        return text.to_string();
    }
    // Longest phrase first so "do tin" wins over "do" at the same position.
    parsed.sort_by(|a, b| {
        b.words
            .len()
            .cmp(&a.words.len())
            .then_with(|| b.words.join(" ").len().cmp(&a.words.join(" ").len()))
    });

    let tokens = tokenize(text);
    if tokens.is_empty() {
        return text.to_string();
    }

    let mut out = String::with_capacity(text.len());
    let mut last_end = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        let mut matched: Option<(usize, &ParsedEntry)> = None;
        for entry in &parsed {
            if let Some(end_token) = match_at(&tokens, i, &entry.words, text) {
                matched = Some((end_token, entry));
                break;
            }
        }
        if let Some((end_token, entry)) = matched {
            let start_byte = tokens[i].start;
            let end_byte = tokens[end_token].end;
            out.push_str(&text[last_end..start_byte]);
            let replacement = match_case(&text[start_byte..end_byte], &entry.to);
            out.push_str(&replacement);
            last_end = end_byte;
            i = end_token + 1;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[last_end..]);
    out
}

struct ParsedEntry {
    words: Vec<String>,
    to: String,
}

#[derive(Debug, Clone)]
struct Token {
    start: usize,
    end: usize,
    norm: String,
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric()
        || (('\u{0900}'..='\u{097F}').contains(&c)
            && !matches!(c, '\u{0964}' | '\u{0965}' | '\u{0970}' | '\u{0971}'))
        || ('\u{A8E0}'..='\u{A8FF}').contains(&c)
        || c == '\''
        || c == '\u{2019}'
}

fn normalize(s: &str) -> String {
    s.nfc().collect::<String>().to_lowercase()
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, c) in text.char_indices() {
        if is_word_char(c) {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            tokens.push(Token {
                start: s,
                end: idx,
                norm: normalize(&text[s..idx]),
            });
        }
    }
    if let Some(s) = start {
        tokens.push(Token {
            start: s,
            end: text.len(),
            norm: normalize(&text[s..]),
        });
    }
    tokens
}

fn words_of(s: &str) -> Vec<String> {
    tokenize(s).into_iter().map(|t| t.norm).collect()
}

/// Try to match `words` starting at token `i`. Returns the index of the last matched token.
fn match_at(tokens: &[Token], i: usize, words: &[String], text: &str) -> Option<usize> {
    if i + words.len() > tokens.len() || tokens[i].norm != words[0] {
        return None;
    }
    for k in 1..words.len() {
        let prev = &tokens[i + k - 1];
        let cur = &tokens[i + k];
        if cur.norm != words[k] {
            return None;
        }
        // Only whitespace may separate the words of a phrase (no punctuation).
        if !text[prev.end..cur.start].chars().all(char::is_whitespace) {
            return None;
        }
    }
    Some(i + words.len() - 1)
}

/// Keep the original's capitalisation: `Vaise` -> `Waise`, `AI` -> `AI`.
fn match_case(original: &str, replacement: &str) -> String {
    if replacement.is_empty() {
        return String::new();
    }
    let orig_alpha: Vec<char> = original.chars().filter(|c| c.is_alphabetic()).collect();
    if orig_alpha.len() > 1 && orig_alpha.iter().all(|c| c.is_uppercase()) {
        return replacement.to_uppercase();
    }
    let first_orig = original.chars().next();
    let mut rep_chars = replacement.chars();
    let Some(first_rep) = rep_chars.next() else {
        return String::new();
    };
    if first_orig.is_some_and(|c| c.is_uppercase()) && first_rep.is_lowercase() {
        let mut out = String::with_capacity(replacement.len());
        out.extend(first_rep.to_uppercase());
        out.push_str(rep_chars.as_str());
        out
    } else {
        replacement.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(from: &str, to: &str) -> WordBankEntry {
        WordBankEntry {
            from: from.to_string(),
            to: to.to_string(),
        }
    }

    #[test]
    fn replaces_whole_words_case_insensitively() {
        let bank = vec![entry("kaaphi", "kaafi"), entry("nahin", "nahi")];
        assert_eq!(
            apply_word_bank("Yeh kaaphi interesting hai, par nahin.", &bank),
            "Yeh kaafi interesting hai, par nahi."
        );
        // Whole-word only: "nahin" must not be touched by the "nahi" entry, and "nahi" inside
        // another word must not be replaced.
        let bank = vec![entry("nahi", "NA")];
        assert_eq!(apply_word_bank("nahin nahi nahiX", &bank), "nahin NA nahiX");
    }

    #[test]
    fn preserves_punctuation_and_spacing() {
        let bank = vec![entry("kaaphi", "kaafi")];
        assert_eq!(
            apply_word_bank("kaaphi, (kaaphi) \"kaaphi\"!", &bank),
            "kaafi, (kaafi) \"kaafi\"!"
        );
    }

    #[test]
    fn phrase_replacement_and_longest_match() {
        let bank = vec![
            entry("yah", "yeh"),
            entry("yah ek", "AI ka"),
            entry("do tin", "2-3"),
        ];
        assert_eq!(
            apply_word_bank("aajkal yah ek scene hai, next do tin year", &bank),
            "aajkal AI ka scene hai, next 2-3 year"
        );
        assert_eq!(apply_word_bank("yah baat", &bank), "yeh baat");
    }

    #[test]
    fn phrase_does_not_match_across_punctuation() {
        let bank = vec![entry("do tin", "2-3")];
        assert_eq!(apply_word_bank("do, tin", &bank), "do, tin");
        assert_eq!(apply_word_bank("do  tin", &bank), "2-3");
    }

    #[test]
    fn preserves_capitalisation() {
        let bank = vec![entry("vaise", "waise"), entry("ai", "AI")];
        assert_eq!(
            apply_word_bank("Vaise yaar, AI scene", &bank),
            "Waise yaar, AI scene"
        );
        assert_eq!(apply_word_bank("vaise yaar", &bank), "waise yaar");
    }

    #[test]
    fn empty_replacement_deletes_the_word() {
        let bank = vec![entry("matlab", "")];
        assert_eq!(apply_word_bank("yeh matlab kya hai", &bank), "yeh  kya hai");
    }

    #[test]
    fn replacements_do_not_chain() {
        let bank = vec![entry("a", "b"), entry("b", "c")];
        assert_eq!(apply_word_bank("a b", &bank), "b c");
    }

    #[test]
    fn devanagari_entries_work() {
        let bank = vec![entry("कल", "kal")];
        assert_eq!(apply_word_bank("कल morning", &bank), "kal morning");
    }

    #[test]
    fn empty_or_noop_bank_returns_text_unchanged() {
        let text = "Vaise yaar, kaaphi interesting.";
        assert_eq!(apply_word_bank(text, &[]), text);
        let bank = vec![entry("kaaphi", "kaaphi"), entry("", "x")];
        assert_eq!(apply_word_bank(text, &bank), text);
    }

    #[test]
    fn user_example_corrections() {
        let bank = vec![
            entry("vaise", "waise"),
            entry("yah ek", "AI ka"),
            entry("kaaphi", "kaafi"),
            entry("pahle", "pehle"),
            entry("sirph", "sirf"),
            entry("aaega", "aayega"),
            entry("nahin", "nahi"),
            entry("do tin", "2-3"),
            entry("vaali", "wali"),
            entry("zyaada", "zyada"),
            entry("vah", "woh"),
            entry("donon", "dono"),
            entry("specially", "especially"),
            entry("english bol raha hoon", "Hinglish mein bol raha hoon"),
            entry("jo message", "jo bhi message"),
            entry("hindi", "Hindi"),
        ];
        let input = "Vaise yaar aajkal yah ek scene kaaphi interesting ho gaya hai. Pahle lagta tha AI sirph question answer karne ya image generate karne mein kaam aaega, par ab to literally coding, video editing, voice cloning aur pata nahin kya kya kar raha hai. Mujhe personally lagta hai ki next do tin year mein technology kaaphi change hone vaali hai. Specially voice interfaces because typing karne se zyaada natural to bolna hi hai. Aur by the way tum log abhi jo message padh rahe ho na, vah actually meri voice typing app se type ho raha hai. Main bas normally English bol raha hoon aur yah automatically hindi aur English donon ko recognize karke text mein convert kar raha hai. Koi manually language switch nahin, koi keyboard setting change nahin, bas bolo aur text ready. Pretty cool, right?";
        let out = apply_word_bank(input, &bank);
        assert!(out.starts_with("Waise yaar aajkal AI ka scene kaafi interesting"));
        assert!(out.contains("Pehle lagta tha AI sirf"));
        assert!(out.contains("kaam aayega"));
        assert!(out.contains("pata nahi"));
        assert!(out.contains("next 2-3 year"));
        assert!(out.contains("kaafi change hone wali hai"));
        assert!(out.contains("Especially voice interfaces"));
        assert!(out.contains("zyada natural"));
        assert!(out.contains("jo bhi message"));
        assert!(!out.contains("vah actually"));
        assert!(out.contains("woh actually"));
        assert!(out.contains("Hinglish mein bol raha hoon"));
        assert!(out.contains("Hindi aur English dono"));
        assert!(out.contains("switch nahi"));
    }
}
