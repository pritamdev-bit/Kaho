//! Three-layer Devanagari -> casual Roman Hinglish converter (plan.md §6).
//!
//! Pipeline: normalise (NFC, strip ZWJ/ZWNJ, map danda/digits/quotes) -> tokenise into
//! Devanagari words and other tokens -> user dictionary -> loanwords -> common words ->
//! rule-based fallback -> cleanup.
//!
//! Non-Devanagari text (English words, digits, punctuation) passes through unchanged, except
//! that the user dictionary can also replace Latin tokens (case-insensitive, whole word).

pub mod dictionary;
pub mod rules;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    /// Convert Devanagari to casual Roman Hinglish (default).
    Roman,
    /// Leave Devanagari as-is; only normalise punctuation/digits and whitespace.
    Devanagari,
    /// Return the input untouched (debugging).
    Raw,
}

/// Converter with an optional user dictionary (names, jargon, brand terms).
#[derive(Debug, Clone, Default)]
pub struct Converter {
    /// Keys are normalised (NFC, no ZWJ/ZWNJ). Devanagari keys match Devanagari words;
    /// lower-case Latin keys match Latin words case-insensitively.
    user: HashMap<String, String>,
}

impl Converter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add user-dictionary entries (Devanagari or Latin keys).
    pub fn with_user_entries<I, K, V>(mut self, entries: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        for (k, v) in entries {
            self.insert_user(k.into(), v.into());
        }
        self
    }

    pub fn insert_user(&mut self, key: String, value: String) {
        let k = normalize_key(&key);
        // Latin keys are matched case-insensitively (see `convert_roman`).
        let k = if k.is_ascii() { k.to_lowercase() } else { k };
        let v = value.trim().to_string();
        if !k.is_empty() && !v.is_empty() {
            self.user.insert(k, v);
        }
    }

    pub fn convert(&self, text: &str) -> String {
        self.convert_with_mode(text, OutputMode::Roman)
    }

    pub fn convert_with_mode(&self, text: &str, mode: OutputMode) -> String {
        match mode {
            OutputMode::Raw => text.to_string(),
            OutputMode::Devanagari => {
                let normalized: String = text
                    .nfc()
                    .filter(|c| *c != '\u{200C}' && *c != '\u{200D}')
                    .map(map_char)
                    .collect();
                cleanup(&normalized, false)
            }
            OutputMode::Roman => self.convert_roman(text),
        }
    }

    fn convert_roman(&self, text: &str) -> String {
        let normalized: String = text
            .nfc()
            .filter(|c| *c != '\u{200C}' && *c != '\u{200D}')
            .map(map_char)
            .collect();
        let chars: Vec<char> = normalized.chars().collect();
        let mut out = String::with_capacity(normalized.len() * 2);
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if is_devanagari_word_char(c) {
                let start = i;
                while i < chars.len() && is_devanagari_word_char(chars[i]) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                out.push_str(&self.convert_devanagari_word(&word));
            } else if c.is_ascii_alphabetic() {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '\'') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let key = word.to_lowercase();
                if let Some(rep) = self.user.get(&key) {
                    out.push_str(rep);
                } else {
                    out.push_str(&word);
                }
            } else {
                out.push(c);
                i += 1;
            }
        }
        cleanup(&out, false)
    }

    fn convert_devanagari_word(&self, word: &str) -> String {
        let key = normalize_key(word);
        if let Some(rep) = self.user.get(&key) {
            return rep.clone();
        }
        if let Some(rep) = dictionary::loanwords().get(key.as_str()) {
            return (*rep).to_string();
        }
        if let Some(rep) = dictionary::common_words().get(key.as_str()) {
            return (*rep).to_string();
        }
        rules::transliterate_word(&key)
    }
}

fn normalize_key(s: &str) -> String {
    s.nfc()
        .filter(|c| *c != '\u{200C}' && *c != '\u{200D}')
        .collect()
}

fn is_devanagari_word_char(c: char) -> bool {
    (('\u{0900}'..='\u{097F}').contains(&c)
        && !matches!(c, '\u{0964}' | '\u{0965}' | '\u{0970}' | '\u{0971}'))
        || ('\u{A8E0}'..='\u{A8FF}').contains(&c)
}

/// Map Devanagari punctuation/digits and typographic punctuation to ASCII equivalents.
fn map_char(c: char) -> char {
    match c {
        '\u{0964}' | '\u{0965}' => '.',
        '\u{0966}'..='\u{096F}' => char::from(b'0' + (c as u32 - 0x0966) as u8),
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201C}' | '\u{201D}' => '"',
        '\u{2013}' | '\u{2014}' => '-',
        '\u{2026}' => '.',
        _ => c,
    }
}

fn cleanup(s: &str, capitalize: bool) -> String {
    // Collapse whitespace runs.
    let mut collapsed = String::with_capacity(s.len());
    let mut last_space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !last_space && !collapsed.is_empty() {
                collapsed.push(' ');
                last_space = true;
            }
        } else {
            collapsed.push(c);
            last_space = false;
        }
    }
    // Drop spaces before closing punctuation.
    let mut out = String::with_capacity(collapsed.len());
    let mut chars = collapsed.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ' '
            && let Some(&next) = chars.peek()
            && matches!(next, '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']' | '}')
        {
            continue;
        }
        out.push(c);
    }
    let out = out.trim().to_string();
    if capitalize {
        capitalize_sentences(&out)
    } else {
        out
    }
}

/// Capitalise the first letter of each sentence. Leading quotes/brackets are skipped, and a
/// sentence that starts with a digit (e.g. `2-3 years`) is left alone.
pub fn capitalize_sentences(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start_of_sentence = true;
    for c in s.chars() {
        if start_of_sentence {
            if c.is_whitespace() || matches!(c, '"' | '\'' | '(' | '[' | '“' | '‘') {
                out.push(c);
                continue;
            }
            if c.is_alphabetic() {
                out.extend(c.to_uppercase());
                start_of_sentence = false;
                continue;
            }
            // Digit or other punctuation at the start: do not capitalise the next letter.
            start_of_sentence = false;
            out.push(c);
            continue;
        }
        out.push(c);
        if matches!(c, '.' | '!' | '?') {
            start_of_sentence = true;
        }
    }
    out
}
