//! Layer 3: rule-based Devanagari -> casual Roman transliteration for unknown words.
//!
//! Convention (documented in `plan.md` §6):
//! - inherent vowel `a`; आ `aa`, ि/ी `i`, ु/ू `u`, े `e`, ै `ai`, ो `o`, ौ `au`
//! - ड़ -> `d`, ढ़ -> `dh` (so लड़का -> ladka, पढ़ना -> padhna)
//! - anusvara -> `n`, or `m` before a labial (प फ ब भ म)
//! - final inherent schwa is dropped; medial inherent schwa is dropped when the next
//!   syllable has a vowel (कमल -> kamal, लड़का -> ladka, समझना -> samajhna)
//!
//! Common words and exceptions are handled by the dictionaries before this fallback runs.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Vowel {
    Inherent,
    Matra(&'static str),
    None,
}

#[derive(Debug, Clone)]
struct Syllable {
    onset: String,
    vowel: Vowel,
    nasal: bool,
    visarga: bool,
}

impl Syllable {
    fn new(onset: String, vowel: Vowel) -> Self {
        Self {
            onset,
            vowel,
            nasal: false,
            visarga: false,
        }
    }
}

fn independent_vowel(c: char) -> Option<&'static str> {
    Some(match c {
        'अ' => "a",
        'आ' => "aa",
        'इ' | 'ई' => "i",
        'उ' | 'ऊ' => "u",
        'ऋ' | 'ॠ' => "ri",
        'ऌ' => "li",
        'ए' | 'ऍ' | 'ऎ' => "e",
        'ऐ' => "ai",
        'ओ' | 'ऑ' | 'ऒ' => "o",
        'औ' => "au",
        _ => return None,
    })
}

fn matra(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{093E}' => "aa",
        '\u{093F}' | '\u{0940}' => "i",
        '\u{0941}' | '\u{0942}' => "u",
        '\u{0943}' | '\u{0944}' => "ri",
        '\u{0945}' | '\u{0946}' | '\u{0947}' => "e",
        '\u{0948}' => "ai",
        '\u{0949}' | '\u{094A}' | '\u{094B}' => "o",
        '\u{094C}' => "au",
        _ => return None,
    })
}

fn consonant(c: char) -> Option<&'static str> {
    Some(match c {
        'क' => "k",
        'ख' => "kh",
        'ग' => "g",
        'घ' => "gh",
        'ङ' => "ng",
        'च' => "ch",
        'छ' => "chh",
        'ज' => "j",
        'झ' => "jh",
        'ञ' => "ny",
        'ट' => "t",
        'ठ' => "th",
        'ड' => "d",
        'ढ' => "dh",
        'ण' => "n",
        'त' => "t",
        'थ' => "th",
        'द' => "d",
        'ध' => "dh",
        'न' => "n",
        'प' => "p",
        'फ' => "ph",
        'ब' => "b",
        'भ' => "bh",
        'म' => "m",
        'य' => "y",
        'र' => "r",
        'ल' => "l",
        'व' => "v",
        'श' => "sh",
        'ष' => "sh",
        'स' => "s",
        'ह' => "h",
        // Precomposed nukta consonants.
        'क़' => "q",
        'ख़' => "kh",
        'ग़' => "gh",
        'ज़' => "z",
        'ड़' => "d",
        'ढ़' => "dh",
        'फ़' => "f",
        'य़' => "y",
        _ => return None,
    })
}

fn nukta_form(base: &str) -> &'static str {
    match base {
        "k" => "q",
        "kh" => "kh",
        "g" => "gh",
        "j" => "z",
        "d" => "d",
        "dh" => "dh",
        "ph" => "f",
        "y" => "y",
        "r" => "r",
        "n" => "n",
        "l" => "l",
        "s" => "s",
        _ => "x",
    }
}

/// Transliterate a single Devanagari word (no punctuation/digits) to casual Roman.
pub fn transliterate_word(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut syllables: Vec<Syllable> = Vec::new();
    let mut pending = String::new();
    // True right after a virama joined the next consonant into the same onset.
    let mut conjunct = false;
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];

        if let Some(v) = independent_vowel(c) {
            if !pending.is_empty() {
                syllables.push(Syllable::new(std::mem::take(&mut pending), Vowel::None));
            }
            conjunct = false;
            syllables.push(Syllable::new(String::new(), Vowel::Matra(v)));
            i += 1;
            continue;
        }

        if let Some(cons) = consonant(c) {
            // A consonant directly after another consonant (no virama) means the previous
            // consonant carried its inherent vowel: ज़ + र -> za + ra.
            if !pending.is_empty() && !conjunct {
                syllables.push(Syllable::new(std::mem::take(&mut pending), Vowel::Inherent));
            }
            conjunct = false;
            pending.push_str(cons);
            i += 1;
            // Combining nukta modifies the consonant just appended.
            if i < chars.len() && chars[i] == '\u{093C}' {
                let nukta = nukta_form(cons);
                let new_len = pending.len() - cons.len();
                pending.truncate(new_len);
                pending.push_str(nukta);
                i += 1;
            }
            continue;
        }

        match c {
            // Virama: join the next consonant into the same onset (conjunct).
            '\u{094D}' => {
                i += 1;
                let next_is_consonant = i < chars.len() && consonant(chars[i]).is_some();
                if !next_is_consonant && !pending.is_empty() {
                    syllables.push(Syllable::new(std::mem::take(&mut pending), Vowel::None));
                } else if pending == "j" && i < chars.len() && chars[i] == 'ञ' {
                    // ज्ञ -> gya (casual), not jnya.
                    pending.clear();
                    pending.push_str("gy");
                    i += 1;
                } else if next_is_consonant {
                    conjunct = true;
                }
            }
            // Dependent vowel signs (matras).
            '\u{093E}'..='\u{094C}' => {
                let v = matra(c).unwrap_or("a");
                conjunct = false;
                syllables.push(Syllable::new(std::mem::take(&mut pending), Vowel::Matra(v)));
                i += 1;
            }
            // Anusvara / chandrabindu.
            '\u{0901}' | '\u{0902}' => {
                conjunct = false;
                if !pending.is_empty() {
                    syllables.push(Syllable::new(std::mem::take(&mut pending), Vowel::Inherent));
                }
                if let Some(last) = syllables.last_mut() {
                    last.nasal = true;
                }
                i += 1;
            }
            // Visarga.
            '\u{0903}' => {
                conjunct = false;
                if !pending.is_empty() {
                    syllables.push(Syllable::new(std::mem::take(&mut pending), Vowel::Inherent));
                }
                if let Some(last) = syllables.last_mut() {
                    last.visarga = true;
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    if !pending.is_empty() {
        syllables.push(Syllable::new(pending, Vowel::Inherent));
    }

    // Final inherent schwa deletion: कमल -> kamal, नाम -> naam.
    // A word-final long आ is written as casual `a`: लड़का -> ladka, बड़ा -> bada, क्या -> kya.
    if let Some(last) = syllables.last_mut() {
        match last.vowel {
            Vowel::Inherent => last.vowel = Vowel::None,
            Vowel::Matra("aa") => last.vowel = Vowel::Matra("a"),
            _ => {}
        }
    }

    // Medial inherent schwa deletion, right to left: लड़का -> ladka, समझना -> samajhna.
    let n = syllables.len();
    for idx in (1..n.saturating_sub(1)).rev() {
        if syllables[idx].vowel == Vowel::Inherent && syllables[idx + 1].vowel != Vowel::None {
            syllables[idx].vowel = Vowel::None;
        }
    }

    let mut out = String::new();
    for (idx, s) in syllables.iter().enumerate() {
        out.push_str(&s.onset);
        match s.vowel {
            Vowel::Inherent => out.push('a'),
            Vowel::Matra(v) => out.push_str(v),
            Vowel::None => {}
        }
        if s.nasal {
            let next_onset = syllables
                .get(idx + 1)
                .map(|n| n.onset.as_str())
                .unwrap_or("");
            let labial = next_onset.starts_with('p')
                || next_onset.starts_with("bh")
                || next_onset.starts_with('b')
                || next_onset.starts_with("ph")
                || next_onset.starts_with('m');
            out.push(if labial { 'm' } else { 'n' });
        }
        if s.visarga {
            out.push('h');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schwa_deletion_examples() {
        assert_eq!(transliterate_word("कमल"), "kamal");
        assert_eq!(transliterate_word("नाम"), "naam");
        assert_eq!(transliterate_word("लड़का"), "ladka");
        assert_eq!(transliterate_word("समझ"), "samajh");
        assert_eq!(transliterate_word("समझना"), "samajhna");
        assert_eq!(transliterate_word("करना"), "karna");
        assert_eq!(transliterate_word("बोलना"), "bolna");
        assert_eq!(transliterate_word("पढ़ना"), "padhna");
        assert_eq!(transliterate_word("घर"), "ghar");
        assert_eq!(transliterate_word("कल"), "kal");
    }

    #[test]
    fn vowels_and_matras() {
        assert_eq!(transliterate_word("आज"), "aaj");
        assert_eq!(transliterate_word("और"), "aur");
        assert_eq!(transliterate_word("एक"), "ek");
        assert_eq!(transliterate_word("पानी"), "paani");
        assert_eq!(transliterate_word("सूरज"), "suraj");
    }

    #[test]
    fn nasals_and_conjuncts() {
        assert_eq!(transliterate_word("हिंदी"), "hindi");
        assert_eq!(transliterate_word("कंप्यूटर"), "kampyutar");
        assert_eq!(transliterate_word("क्या"), "kya");
        assert_eq!(transliterate_word("क्षमा"), "kshama");
        assert_eq!(transliterate_word("ज्ञान"), "gyaan");
        assert_eq!(transliterate_word("त्रिशूल"), "trishul");
    }

    #[test]
    fn nukta_letters() {
        assert_eq!(transliterate_word("ज़रूरत"), "zarurat");
        assert_eq!(transliterate_word("फ़ोन"), "fon");
        assert_eq!(transliterate_word("बड़ा"), "bada");
    }
}
