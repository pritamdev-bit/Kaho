//! Compiled-in dictionaries for the converter.
//!
//! - `data/loanwords.tsv`: Devanagari -> English loanword spelling (Layer 1).
//! - `data/hinglish_words.tsv`: Devanagari -> casual Roman Hinglish (Layer 2).
//!
//! Both files are parsed once on first use. Keys are NFC Devanagari without ZWJ/ZWNJ.

use std::collections::HashMap;
use std::sync::OnceLock;

static LOANWORDS: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
static COMMON_WORDS: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

fn parse_tsv(src: &'static str) -> HashMap<&'static str, &'static str> {
    let mut map = HashMap::new();
    for line in src.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, '\t');
        if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty() && !v.is_empty() {
                map.insert(k, v);
            }
        }
    }
    map
}

pub fn loanwords() -> &'static HashMap<&'static str, &'static str> {
    LOANWORDS.get_or_init(|| parse_tsv(include_str!("../../data/loanwords.tsv")))
}

pub fn common_words() -> &'static HashMap<&'static str, &'static str> {
    COMMON_WORDS.get_or_init(|| parse_tsv(include_str!("../../data/hinglish_words.tsv")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionaries_load_and_are_sane() {
        let loan = loanwords();
        let common = common_words();
        assert!(loan.len() > 100, "loanwords too small: {}", loan.len());
        assert!(
            common.len() > 100,
            "common words too small: {}",
            common.len()
        );
        assert_eq!(loan.get("मीटिंग"), Some(&"meeting"));
        assert_eq!(common.get("है"), Some(&"hai"));
        assert_eq!(common.get("में"), Some(&"mein"));
        for (k, v) in loan.iter().chain(common.iter()) {
            assert!(
                k.chars().all(|c| ('\u{0900}'..='\u{097F}').contains(&c)),
                "non-Devanagari key: {k:?}"
            );
            assert!(
                v.chars().all(|c| c.is_ascii_graphic() || c == ' '),
                "non-ASCII value for {k:?}: {v:?}"
            );
        }
    }
}
