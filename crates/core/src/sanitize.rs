//! Transcript sanitiser (plan.md §9.1).
//!
//! This is the last gate before text injection and is load-bearing: `enigo` maps `\n` to
//! Return and `\t` to Tab on Windows, and Unicode bidi/zero-width controls can reorder or hide
//! injected text. Policy:
//! - NFC normalise.
//! - Map typographic quotes/dashes/ellipsis to ASCII.
//! - Replace all whitespace (including `\n`, `\r`, `\t`, U+2028/U+2029, NBSP, …) with a space.
//! - Drop C0/C1 controls, DEL, bidi controls, zero-width/BOM characters, soft hyphen,
//!   variation selectors and other format characters.
//! - Collapse whitespace, trim, cap length.

use unicode_normalization::UnicodeNormalization;

/// Default maximum length of injected text, in Unicode scalar values.
pub const DEFAULT_MAX_CHARS: usize = 4000;

/// Sanitise with the default length cap.
pub fn sanitize(text: &str) -> String {
    sanitize_with_limit(text, DEFAULT_MAX_CHARS)
}

/// Sanitise and cap the output to at most `max_chars` characters.
pub fn sanitize_with_limit(text: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max_chars.saturating_mul(4)));
    let mut last_space = true; // also trims leading whitespace
    let mut count = 0usize;

    for c in text.nfc() {
        if count >= max_chars {
            break;
        }
        // Whitespace (including \n, \r, \t, U+2028/U+2029, NEL) becomes a single space before
        // the control-character filter runs.
        if c.is_whitespace() || is_unicode_space(c) {
            if !last_space {
                out.push(' ');
                last_space = true;
                count += 1;
            }
            continue;
        }
        if is_forbidden(c) {
            continue;
        }
        let mapped = map_typographic(c);
        out.push(mapped);
        last_space = false;
        count += 1;
    }

    // Trim trailing space.
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Characters that must never reach the injector.
fn is_forbidden(c: char) -> bool {
    matches!(c,
        // C0 controls, DEL, C1 controls
        '\u{0000}'..='\u{001F}' | '\u{007F}'..='\u{009F}'
        // Bidi controls (Trojan Source, CVE-2021-42574) and directional marks
        | '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        // Zero-width characters, BOM, word joiner, invisible operators
        | '\u{200B}'..='\u{200D}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}'
        // Soft hyphen, Mongolian vowel separator, interlinear annotation controls
        | '\u{00AD}' | '\u{180E}' | '\u{FFF9}'..='\u{FFFB}'
        // Variation selectors (can hide content)
        | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}'
    )
}

/// Unicode space separators that `char::is_whitespace` already covers, kept explicit for
/// documentation and to catch any gaps.
fn is_unicode_space(c: char) -> bool {
    matches!(
        c,
        '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

fn map_typographic(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
        '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
        '\u{2026}' => '.',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_forbidden(s: &str) -> bool {
        s.chars()
            .any(|c| is_forbidden(c) || c == '\n' || c == '\r' || c == '\t')
    }

    #[test]
    fn newlines_tabs_and_cr_become_spaces() {
        assert_eq!(sanitize("hello\nworld\tfoo\r\nbar"), "hello world foo bar");
        assert_eq!(
            sanitize("line1\u{2028}line2\u{2029}line3"),
            "line1 line2 line3"
        );
    }

    #[test]
    fn c0_c1_and_del_are_dropped() {
        assert_eq!(
            sanitize("a\u{0000}b\u{0007}c\u{001B}d\u{007F}e\u{0081}f"),
            "abcdef"
        );
    }

    #[test]
    fn bidi_and_zero_width_are_dropped() {
        // Trojan Source style override between letters.
        assert_eq!(sanitize("abc\u{202E}def\u{202C}ghi"), "abcdefghi");
        assert_eq!(
            sanitize("a\u{2066}b\u{2069}c\u{200E}d\u{200F}e\u{061C}f"),
            "abcdef"
        );
        assert_eq!(sanitize("a\u{200B}b\u{200C}c\u{200D}d\u{FEFF}e"), "abcde");
        assert_eq!(sanitize("a\u{00AD}b"), "ab");
    }

    #[test]
    fn typographic_punctuation_maps_to_ascii() {
        assert_eq!(sanitize("“hello” ‘world’ — ok…"), "\"hello\" 'world' - ok.");
    }

    #[test]
    fn whitespace_is_collapsed_and_trimmed() {
        assert_eq!(sanitize("  hello   world  "), "hello world");
        assert_eq!(sanitize("a\u{00A0}\u{00A0}b"), "a b");
        assert_eq!(sanitize("   \n\t "), "");
    }

    #[test]
    fn length_is_capped() {
        let long = "a".repeat(100);
        assert_eq!(sanitize_with_limit(&long, 10).chars().count(), 10);
        assert_eq!(sanitize_with_limit("hello world", 5), "hello");
        assert_eq!(sanitize_with_limit("hello world", 0), "");
    }

    #[test]
    fn devanagari_and_roman_text_survive() {
        assert_eq!(
            sanitize("kal morning 10 baje meeting hai."),
            "kal morning 10 baje meeting hai."
        );
        assert_eq!(sanitize("कल मीटिंग है।"), "कल मीटिंग है।");
    }

    #[test]
    fn property_no_forbidden_characters_survive() {
        // Deterministic pseudo-random strings mixing letters, spaces, controls, bidi marks,
        // zero-width characters and punctuation.
        let alphabet: Vec<char> = vec![
            'a', 'Z', '0', ' ', '.', ',', '\'', '"', '-', 'क', 'ल', 'ह', 'ै', '\n', '\r', '\t',
            '\u{0000}', '\u{0007}', '\u{001B}', '\u{007F}', '\u{0085}', '\u{00A0}', '\u{00AD}',
            '\u{061C}', '\u{200B}', '\u{200C}', '\u{200D}', '\u{200E}', '\u{200F}', '\u{2028}',
            '\u{2029}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2060}',
            '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{FEFF}', '\u{FE0F}', '\u{201C}',
            '\u{201D}', '\u{2014}', '\u{2026}',
        ];
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        for _ in 0..2000 {
            let len = next() % 60;
            let input: String = (0..len)
                .map(|_| alphabet[next() % alphabet.len()])
                .collect();
            let out = sanitize_with_limit(&input, 40);
            assert!(!has_forbidden(&out), "forbidden char survived: {out:?}");
            assert!(out.chars().count() <= 40);
            assert!(!out.starts_with(' ') && !out.ends_with(' '));
            assert!(!out.contains("  "));
        }
    }
}
