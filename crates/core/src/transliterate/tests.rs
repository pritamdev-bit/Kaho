use super::*;

fn convert(text: &str) -> String {
    Converter::new().convert(text)
}

#[test]
fn plan_example_pair() {
    assert_eq!(
        convert("कल मॉर्निंग 10 बजे मीटिंग है"),
        "kal morning 10 baje meeting hai"
    );
}

#[test]
fn golden_convention_pairs() {
    let cases = [
        ("लड़का", "ladka"),
        ("कमल", "kamal"),
        ("नाम", "naam"),
        ("समझ", "samajh"),
        ("में", "mein"),
        ("नहीं", "nahi"),
        ("क्या", "kya"),
        ("है", "hai"),
        ("हैं", "hain"),
        ("और", "aur"),
        ("बजे", "baje"),
    ];
    for (input, expected) in cases {
        assert_eq!(convert(input), expected, "input: {input}");
    }
}

#[test]
fn english_passthrough_untouched() {
    let text = "please review mera pull request before deploy";
    assert_eq!(convert(text), text);
}

#[test]
fn mixed_sentence() {
    assert_eq!(
        convert("कल morning 10 बजे meeting hai"),
        "kal morning 10 baje meeting hai"
    );
}

#[test]
fn danda_and_devanagari_digits() {
    assert_eq!(convert("कल मिलते हैं।"), "kal milte hain.");
    assert_eq!(convert("१० बजे"), "10 baje");
    assert_eq!(convert("मीटिंग ११:३० पर है।"), "meeting 11:30 par hai.");
}

#[test]
fn zwj_zwnj_are_stripped() {
    // क्या with a ZWJ between क् and य
    assert_eq!(convert("क्\u{200D}या"), "kya");
    // ZWNJ inside a word
    assert_eq!(convert("मीट\u{200C}िंग"), "meeting");
}

#[test]
fn empty_and_whitespace() {
    assert_eq!(convert(""), "");
    assert_eq!(convert("   "), "");
}

#[test]
fn unknown_word_falls_back_to_rules() {
    // Not in either dictionary: rule-based fallback should still produce a Roman word.
    let out = convert("गिटार");
    assert_eq!(out, "gitaar");
}

#[test]
fn user_dictionary_overrides_devanagari_and_latin() {
    let conv = Converter::new().with_user_entries([
        ("कल", "KL"),
        ("miting", "meeting"),
        ("Rahul", "RAHUL"),
    ]);
    assert_eq!(conv.convert("कल miting Rahul"), "KL meeting RAHUL");
}

#[test]
fn output_modes() {
    let conv = Converter::new();
    assert_eq!(
        conv.convert_with_mode("कल मीटिंग है।", OutputMode::Devanagari),
        "कल मीटिंग है."
    );
    assert_eq!(
        conv.convert_with_mode("कल मीटिंग है।", OutputMode::Raw),
        "कल मीटिंग है।"
    );
}

#[test]
fn realistic_whisper_long_sentence() {
    let input = "कल सुबार 9 बजे से 11 बजे तक टीम के साथ sprint planning की meeting है और उसमें हम next release के tasks discuss करेंगे.";
    let expected = "kal subah 9 baje se 11 baje tak team ke saath sprint planning ki meeting hai aur usmein hum next release ke tasks discuss karenge.";
    assert_eq!(convert(input), expected);
}

#[test]
fn realistic_whisper_mixed_script_sentence() {
    let input =
        "आप चाहें तो मैं आज साम तक ये रिपोर्ट कम्पलीट करके आपको इमेल कर सकता हूँ. फिर आप कल सुभा रिव्यू कर लेना.";
    let expected = "aap chaahein to main aaj shaam tak ye report complete karke aapko email kar sakta hoon. phir aap kal subah review kar lena.";
    assert_eq!(convert(input), expected);
}

#[test]
fn realistic_whisper_english_heavy_sentence() {
    let input = "Please make sure कि deployment के बाद logs और metrics दोनो चेक हो जाएं और कोई alert fire हो तो तुरंत team को inform किया जाएं.";
    let expected = "Please make sure ki deployment ke baad logs aur metrics dono check ho jaayein aur koi alert fire ho to turant team ko inform kiya jaayein.";
    assert_eq!(convert(input), expected);
}
