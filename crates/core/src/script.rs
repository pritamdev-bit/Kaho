//! Script-mix analysis for raw Whisper output (Devanagari vs Latin).

use serde::Serialize;

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct ScriptStats {
    pub devanagari_chars: usize,
    pub latin_chars: usize,
    pub other_chars: usize,
    pub devanagari_words: usize,
    pub latin_words: usize,
    pub mixed_words: usize,
    pub total_words: usize,
}

impl ScriptStats {
    pub fn devanagari_char_ratio(&self) -> f64 {
        let total = self.devanagari_chars + self.latin_chars;
        if total == 0 {
            0.0
        } else {
            self.devanagari_chars as f64 / total as f64
        }
    }

    pub fn latin_char_ratio(&self) -> f64 {
        let total = self.devanagari_chars + self.latin_chars;
        if total == 0 {
            0.0
        } else {
            self.latin_chars as f64 / total as f64
        }
    }

    /// `empty`, `latin`, `devanagari` or `mixed`.
    pub fn script_label(&self) -> &'static str {
        if self.total_words == 0 {
            "empty"
        } else if self.devanagari_words == 0 && self.mixed_words == 0 {
            "latin"
        } else if self.latin_words == 0 && self.mixed_words == 0 {
            "devanagari"
        } else {
            "mixed"
        }
    }
}

pub fn is_devanagari(c: char) -> bool {
    ('\u{0900}'..='\u{097F}').contains(&c) || ('\u{A8E0}'..='\u{A8FF}').contains(&c)
}

pub fn is_latin(c: char) -> bool {
    c.is_ascii_alphabetic()
}

/// Count Devanagari/Latin characters and classify whitespace-separated words.
pub fn analyze(text: &str) -> ScriptStats {
    let mut stats = ScriptStats::default();
    for c in text.chars() {
        if is_devanagari(c) {
            stats.devanagari_chars += 1;
        } else if is_latin(c) {
            stats.latin_chars += 1;
        } else {
            stats.other_chars += 1;
        }
    }
    for word in text.split_whitespace() {
        let has_dev = word.chars().any(is_devanagari);
        let has_lat = word.chars().any(is_latin);
        if !has_dev && !has_lat {
            continue;
        }
        stats.total_words += 1;
        match (has_dev, has_lat) {
            (true, true) => stats.mixed_words += 1,
            (true, false) => stats.devanagari_words += 1,
            (false, true) => stats.latin_words += 1,
            (false, false) => {}
        }
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_devanagari() {
        let s = analyze("कल मॉर्निंग बजे");
        assert_eq!(s.script_label(), "devanagari");
        assert_eq!(s.devanagari_words, 3);
        assert_eq!(s.latin_words, 0);
        assert_eq!(s.mixed_words, 0);
    }

    #[test]
    fn pure_latin() {
        let s = analyze("kal morning 10 baje");
        assert_eq!(s.script_label(), "latin");
        assert_eq!(s.latin_words, 3);
        assert_eq!(s.total_words, 3);
    }

    #[test]
    fn mixed_sentence() {
        let s = analyze("कल morning 10 बजे meeting hai");
        assert_eq!(s.script_label(), "mixed");
        assert_eq!(s.devanagari_words, 2);
        assert_eq!(s.latin_words, 3);
        assert_eq!(s.total_words, 5);
        assert!(s.devanagari_char_ratio() > 0.0 && s.latin_char_ratio() > 0.0);
    }

    #[test]
    fn mixed_word_counts_as_mixed() {
        let s = analyze("मीटिंगmeeting");
        assert_eq!(s.mixed_words, 1);
        assert_eq!(s.script_label(), "mixed");
    }

    #[test]
    fn empty_text() {
        let s = analyze("   ");
        assert_eq!(s.script_label(), "empty");
        assert_eq!(s.total_words, 0);
    }
}
