//! Final output formatting: optional punctuation removal, fragment-aware trailing full stops
//! and sentence capitalisation.
//!
//! Applied after conversion and the word bank, just before injection.

use crate::sanitize::sanitize;
use crate::transliterate::capitalize_sentences;

/// Word-count threshold at or below which a single utterance is treated as a fragment and a
/// trailing full stop is dropped. Questions/exclamations are left untouched.
const FRAGMENT_MAX_WORDS: usize = 3;

/// Apply the user's output formatting to the final text.
pub fn finalize_text(text: &str, capitalize: bool, punctuation: bool) -> String {
    let mut out = if punctuation {
        trim_fragment_period(text)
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

/// Drop a single trailing full stop when the utterance looks like a short fragment or an
/// incomplete sentence; leave punctuation untouched for complete sentences and multi-sentence
/// text. Only `.` is affected - `?`, `!`, Devanagari danda `।` and internal punctuation stay.
///
/// Fragment rules (applied only to one sentence ending in a period):
/// - 1-3 words (e.g. `Haan.`, `Theek hai.`, `Thank you.`) -> drop the period;
/// - 4+ words without a clear finite verb/copula/auxiliary -> drop the period (e.g.
///   `Kal morning 10 baje meeting.`, `Mera naam Pritam Mandal.`);
/// - a sentence containing a Hinglish finite verb/copula, an English auxiliary/contraction,
///   an English imperative first word, or an English subject + verb -> keep the period;
/// - text with an internal sentence break (`hai. phir ...`, `Haan! ...`, `...? ...`) is
///   multi-sentence and always keeps its punctuation.
pub fn trim_fragment_period(text: &str) -> String {
    let Some(dot_idx) = trailing_period_index(text) else {
        return text.to_string();
    };
    let body = &text[..dot_idx];
    if has_internal_sentence_end(body) {
        return text.to_string();
    }
    let tokens = words(body);
    if tokens.len() <= FRAGMENT_MAX_WORDS || !looks_complete(&tokens) {
        let mut out = String::with_capacity(text.len().saturating_sub(1));
        out.push_str(body);
        out.push_str(&text[dot_idx + 1..]);
        out
    } else {
        text.to_string()
    }
}

/// Byte index of a single trailing sentence-final `.`, skipping trailing whitespace and closing
/// quotes/brackets. Ellipses (`...`) are left alone.
fn trailing_period_index(text: &str) -> Option<usize> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut end = chars.len();
    while end > 0 {
        let c = chars[end - 1].1;
        if c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | '}' | '»' | '”' | '’') {
            end -= 1;
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    let (idx, c) = chars[end - 1];
    if c != '.' {
        return None;
    }
    // Keep ellipses intact (the sanitiser maps `…` to a single `.` before this runs).
    if end >= 2 && matches!(chars[end - 2].1, '.' | '…') {
        return None;
    }
    Some(idx)
}

/// True when `body` already contains a sentence boundary before its end (not counting decimal
/// points or unspaced abbreviations). That means there are two or more sentences, so the
/// final period is kept.
fn has_internal_sentence_end(body: &str) -> bool {
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '!' | '?' | '।') {
            return true;
        }
        if c == '.' {
            let mut look = chars.clone();
            if look.peek().is_some_and(|n| n.is_whitespace()) {
                look.next();
                if look.any(|n| n.is_alphanumeric()) {
                    return true;
                }
            }
        }
    }
    false
}

/// Lower-case word tokens with surrounding punctuation removed (apostrophes kept so
/// contractions like `it's`/`let's` are recognisable; digits and Devanagari count as words).
fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|token| {
            token
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')
                .to_lowercase()
        })
        .filter(|token| !token.is_empty())
        .collect()
}

fn any_token(tokens: &[String], set: &[&str]) -> bool {
    tokens.iter().any(|t| set.contains(&t.as_str()))
}

/// Heuristic completeness check for a single sentence ending in `.`.
fn looks_complete(tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return false;
    }
    if any_token(tokens, HINGLISH_COMPLETE) || any_token(tokens, ENGLISH_AUX) {
        return true;
    }
    // Generic English contractions (`doesn't`, `won't`, `shouldn't`, ...).
    if tokens.iter().any(|t| t.ends_with("n't")) {
        return true;
    }
    // Imperatives starting with an English verb: `Open the settings page.`
    if tokens
        .first()
        .is_some_and(|first| ENGLISH_VERBS.contains(&first.as_str()))
    {
        return true;
    }
    // English subject + lexical verb: `Please send me the report.`, `I report the issue.`
    if any_token(tokens, ENGLISH_SUBJECTS) && any_token(tokens, ENGLISH_VERBS) {
        return true;
    }
    // Article/possessive + linking verb: `The report looks good.`
    if any_token(tokens, ENGLISH_DETERMINERS) && any_token(tokens, ENGLISH_LINKING) {
        return true;
    }
    false
}

/// Hinglish copulas, auxiliaries and finite/imperative verb forms. Deliberately excludes
/// ambiguous particles/nouns that are also common in sentence fragments (`ki`, `do`, `na`,
/// `ne`, `se`, `the` [English article], ...).
const HINGLISH_COMPLETE: &[&str] = &[
    // copulas / auxiliaries
    "hai",
    "hain",
    "ho",
    "hoon",
    "hun",
    "hu",
    "tha",
    "thi",
    "hua",
    "hui",
    "hue",
    "huye",
    "hoga",
    "hogi",
    "honge",
    "raha",
    "rahi",
    "rahe",
    "rahega",
    "rahegi",
    "rahenge",
    "chahiye",
    "chaiye",
    "sakta",
    "sakti",
    "sakte",
    "sakunga",
    "sakungi",
    "sakoge",
    "payega",
    "payegi",
    "payenge",
    "padega",
    "padegi",
    "padenge",
    "parega",
    "padta",
    "padti",
    "padte",
    // common finite / habitual forms (infinitives like jana/aana/bolna are deliberately not
    // treated as complete: "Mujhe kal office jana" is a fragment unless an auxiliary is present)
    "karta",
    "karti",
    "karte",
    "kiya",
    "kiye",
    "karunga",
    "karungi",
    "karenge",
    "karega",
    "karegi",
    "karo",
    "kar",
    "kije",
    "kijiye",
    "diya",
    "diye",
    "denge",
    "dega",
    "degi",
    "de",
    "dedo",
    "liya",
    "liye",
    "lenge",
    "lega",
    "legi",
    "le",
    "ja",
    "gaya",
    "gayi",
    "gaye",
    "jayega",
    "jayegi",
    "jayenge",
    "jao",
    "jaye",
    "chalo",
    "chaliye",
    "chala",
    "chali",
    "chale",
    "chalega",
    "chalegi",
    "chalenge",
    "chalti",
    "chalte",
    "chalta",
    "aaya",
    "aayi",
    "aaye",
    "aayega",
    "aayegi",
    "aayenge",
    "aao",
    "aaiye",
    "aata",
    "aati",
    "aate",
    "jaata",
    "jaati",
    "jaate",
    // speech / commands
    "bola",
    "boli",
    "bole",
    "bolega",
    "bolegi",
    "bolenge",
    "bolo",
    "bol",
    "boliye",
    "suna",
    "suni",
    "sune",
    "sunega",
    "sunegi",
    "sunenge",
    "suno",
    "sun",
    "suniye",
    "dekha",
    "dekhi",
    "dekhe",
    "dekhega",
    "dekhegi",
    "dekhenge",
    "dekho",
    "dekh",
    "dekhiye",
    "dekhta",
    "dekhti",
    "dekhte",
    "dikha",
    "dikhi",
    "dikhe",
    "dikhao",
    "dikhaya",
    "dikhayi",
    "dikhaye",
    "batao",
    "bataya",
    "batayi",
    "bataye",
    "batata",
    "batati",
    "batate",
    "bata",
    "bataiye",
    "samjho",
    "samjha",
    "samjhi",
    "samjhe",
    "samjhao",
    "samjhaya",
    "kholo",
    "khola",
    "kholi",
    "khole",
    "khol",
    "chalao",
    "chalaya",
    "ruko",
    "ruka",
    "ruki",
    "ruke",
    "ruk",
    "likho",
    "likha",
    "likhi",
    "likhe",
    "likh",
    "padho",
    "padha",
    "padhi",
    "padhe",
    "padh",
    "chuno",
    "chuna",
    "chuni",
    "chune",
    "chun",
    "bhejo",
    "bheja",
    "bheji",
    "bheje",
    "bhej",
    "lao",
    "laya",
    "layi",
    "laye",
    "la",
    "rakho",
    "rakha",
    "rakhi",
    "rakhe",
    "rakh",
    "chhodo",
    "chhoda",
    "chhodi",
    "chhode",
    "chhod",
    "lagao",
    "lagaya",
    "lagayi",
    "lagaye",
    "banao",
    "banaya",
    "banayi",
    "banaye",
    "kharido",
    "kharida",
    "kharidi",
    "becho",
    "becha",
    "bechi",
    "laga",
    "lagi",
    "lage",
    "lagega",
    "lagegi",
    "lagenge",
    "lagta",
    "lagti",
    "lagte",
    "milta",
    "milti",
    "milte",
    "mila",
    "mili",
    "mile",
    "milega",
    "milegi",
    "milenge",
    "banta",
    "banti",
    "bante",
    "bana",
    "bani",
    "bane",
    "banega",
    "banegi",
    "banenge",
    "dikhta",
    "dikhti",
    "dikhte",
    "rehta",
    "rehti",
    "rehte",
    "samajh",
    "samjha",
    "pahuncha",
    "pahunchi",
    "pahunche",
    "pahunchega",
    "pahunchegi",
    "pahunchenge",
];

const ENGLISH_AUX: &[&str] = &[
    "is",
    "are",
    "was",
    "were",
    "am",
    "be",
    "been",
    "being",
    "has",
    "have",
    "had",
    "can",
    "could",
    "will",
    "would",
    "shall",
    "should",
    "may",
    "might",
    "must",
    "isn't",
    "aren't",
    "wasn't",
    "weren't",
    "haven't",
    "hasn't",
    "hadn't",
    "can't",
    "couldn't",
    "won't",
    "wouldn't",
    "shouldn't",
    "ain't",
    "i'm",
    "i've",
    "i'll",
    "i'd",
    "you're",
    "you've",
    "you'll",
    "you'd",
    "we're",
    "we've",
    "we'll",
    "we'd",
    "they're",
    "they've",
    "they'll",
    "they'd",
    "he's",
    "she's",
    "it's",
    "that's",
    "there's",
    "let's",
    "doesn't",
    "didn't",
    "don't",
];

/// Words that strongly mark an English clause subject/imperative; with these present, a
/// lexical verb in `ENGLISH_VERBS` makes the utterance count as a complete sentence.
const ENGLISH_SUBJECTS: &[&str] = &[
    "i", "you", "we", "they", "he", "she", "it", "this", "that", "these", "those", "there",
    "please", "let's",
];

const ENGLISH_DETERMINERS: &[&str] = &[
    "the", "a", "an", "my", "your", "his", "her", "its", "our", "their",
];

const ENGLISH_LINKING: &[&str] = &[
    "looks", "look", "seems", "seem", "sounds", "sound", "feels", "feel", "becomes", "become",
    "became",
];

/// Common English lexical verbs and inflections. Used only with a subject/imperative marker
/// (or as the first word) so noun/verb homographs in fragments (`report`, `work`, `call`, ...)
/// do not make a fragment look complete on their own.
const ENGLISH_VERBS: &[&str] = &[
    "ask",
    "asked",
    "answer",
    "answered",
    "add",
    "added",
    "book",
    "booked",
    "bring",
    "brought",
    "build",
    "built",
    "buy",
    "bought",
    "call",
    "called",
    "change",
    "changed",
    "check",
    "checked",
    "choose",
    "chose",
    "clean",
    "cleaned",
    "close",
    "closed",
    "come",
    "came",
    "complete",
    "completed",
    "continue",
    "continued",
    "cook",
    "cooked",
    "create",
    "created",
    "decide",
    "decided",
    "delete",
    "deleted",
    "discuss",
    "discussed",
    "drink",
    "drank",
    "drive",
    "drove",
    "eat",
    "ate",
    "explain",
    "explained",
    "feel",
    "felt",
    "find",
    "found",
    "finish",
    "finished",
    "fix",
    "fixed",
    "follow",
    "followed",
    "forget",
    "forgot",
    "get",
    "got",
    "give",
    "gave",
    "go",
    "went",
    "happen",
    "happened",
    "help",
    "helped",
    "keep",
    "kept",
    "know",
    "knew",
    "learn",
    "learned",
    "leave",
    "left",
    "let",
    "like",
    "liked",
    "listen",
    "listened",
    "live",
    "lived",
    "look",
    "looked",
    "lose",
    "lost",
    "love",
    "loved",
    "make",
    "made",
    "meet",
    "met",
    "move",
    "moved",
    "need",
    "needed",
    "open",
    "opened",
    "order",
    "ordered",
    "pay",
    "paid",
    "play",
    "played",
    "put",
    "read",
    "remember",
    "remembered",
    "remove",
    "removed",
    "reply",
    "replied",
    "report",
    "reported",
    "run",
    "ran",
    "say",
    "said",
    "see",
    "saw",
    "sell",
    "sold",
    "send",
    "sent",
    "set",
    "share",
    "shared",
    "show",
    "showed",
    "sleep",
    "slept",
    "speak",
    "spoke",
    "start",
    "started",
    "stop",
    "stopped",
    "study",
    "studied",
    "take",
    "took",
    "talk",
    "talked",
    "teach",
    "taught",
    "tell",
    "told",
    "think",
    "thought",
    "try",
    "tried",
    "turn",
    "turned",
    "understand",
    "understood",
    "update",
    "updated",
    "use",
    "used",
    "wait",
    "waited",
    "wake",
    "woke",
    "want",
    "wanted",
    "wash",
    "washed",
    "watch",
    "watched",
    "win",
    "won",
    "work",
    "worked",
    "write",
    "wrote",
];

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
    fn capitalization_is_optional_and_sentence_aware() {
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
            finalize_text("\"kal morning\" meeting hai.", true, true),
            "\"Kal morning\" meeting hai."
        );
    }

    #[test]
    fn devanagari_is_untouched_by_capitalisation() {
        assert_eq!(
            finalize_text("कल मॉर्निंग 10 बजे मीटिंग है।", true, true),
            "कल मॉर्निंग 10 बजे मीटिंग है।"
        );
    }

    #[test]
    fn short_fragments_drop_the_trailing_full_stop() {
        assert_eq!(finalize_text("Haan.", true, true), "Haan");
        assert_eq!(finalize_text("Theek hai.", true, true), "Theek hai");
        assert_eq!(finalize_text("Thank you.", true, true), "Thank you");
        assert_eq!(
            finalize_text("Kal milte hain.", true, true),
            "Kal milte hain"
        );
        assert_eq!(
            finalize_text("Kal morning 10 baje meeting.", true, true),
            "Kal morning 10 baje meeting"
        );
        assert_eq!(
            finalize_text("Mera naam Pritam Mandal.", true, true),
            "Mera naam Pritam Mandal"
        );
        assert_eq!(
            finalize_text("Yeh mera monthly report.", true, true),
            "Yeh mera monthly report"
        );
        assert_eq!(
            finalize_text("The monthly report ready.", true, true),
            "The monthly report ready"
        );
        // A closing quote stays balanced when the period inside it is removed.
        assert_eq!(
            finalize_text("\"theek hai.\"", false, true),
            "\"theek hai\""
        );
    }

    #[test]
    fn complete_sentences_keep_the_trailing_full_stop() {
        assert_eq!(
            finalize_text("Kal morning das baje meeting hai.", true, true),
            "Kal morning das baje meeting hai."
        );
        assert_eq!(
            finalize_text("Mera naam Pritam Mandal hai.", true, true),
            "Mera naam Pritam Mandal hai."
        );
        assert_eq!(
            finalize_text("Chalo kal milte hain.", true, true),
            "Chalo kal milte hain."
        );
        assert_eq!(
            finalize_text("Please send me the report.", true, true),
            "Please send me the report."
        );
        assert_eq!(
            finalize_text("Open the settings page.", true, true),
            "Open the settings page."
        );
        assert_eq!(
            finalize_text("The report looks good.", true, true),
            "The report looks good."
        );
        assert_eq!(
            finalize_text("I will call you tomorrow.", true, true),
            "I will call you tomorrow."
        );
        assert_eq!(
            finalize_text("Maine kal email bheja.", true, true),
            "Maine kal email bheja."
        );
    }

    #[test]
    fn multiple_sentences_and_other_marks_keep_punctuation() {
        assert_eq!(
            finalize_text("haan. theek hai.", true, true),
            "Haan. Theek hai."
        );
        assert_eq!(
            finalize_text("Haan! Kal milte hain.", true, true),
            "Haan! Kal milte hain."
        );
        assert_eq!(finalize_text("Theek hai!", true, true), "Theek hai!");
        assert_eq!(
            finalize_text("Kya kar rahe ho?", true, true),
            "Kya kar rahe ho?"
        );
    }

    #[test]
    fn punctuation_off_still_strips_everything() {
        assert_eq!(finalize_text("Theek hai.", false, false), "Theek hai");
        assert_eq!(
            finalize_text("Kal morning hai. Phir meeting hai.", false, false),
            "Kal morning hai Phir meeting hai"
        );
    }
}
