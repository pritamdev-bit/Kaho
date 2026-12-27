//! Settings persistence: validated JSON in the per-user app data directory, written atomically.

use std::fs;
use std::io::Write;
use std::path::Path;

use crate::state::Settings;

const MAX_SETTINGS_BYTES: u64 = 64 * 1024;

/// Load settings, falling back to defaults on missing/corrupt/oversized files.
pub fn load_settings(path: &Path) -> Settings {
    let Ok(meta) = fs::metadata(path) else {
        return Settings::default();
    };
    if meta.len() > MAX_SETTINGS_BYTES {
        return Settings::default();
    }
    let Ok(text) = fs::read_to_string(path) else {
        return Settings::default();
    };
    match serde_json::from_str::<Settings>(&text) {
        Ok(settings) => settings.validate(),
        Err(_) => Settings::default(),
    }
}

/// Write settings atomically (temp file in the same directory, then rename).
pub fn save_settings(path: &Path, settings: &Settings) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let data = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(&data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_validation() {
        let dir = std::env::temp_dir().join("hinglish-settings-test");
        let path = dir.join("settings.json");
        let s = Settings {
            max_seconds: 9999,
            language: "fr".into(),
            injection_mode: "bogus".into(),
            hotkey: "not a hotkey".into(),
            ..Settings::default()
        };
        let s = s.validate();
        assert_eq!(s.max_seconds, 120);
        assert_eq!(s.language, "hi");
        assert_eq!(s.injection_mode, "type");
        assert_eq!(s.hotkey, crate::state::DEFAULT_HOTKEY);
        save_settings(&path, &s).unwrap();
        let loaded = load_settings(&path);
        assert_eq!(loaded.max_seconds, 120);
        assert_eq!(loaded.model, s.model);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn corrupt_file_falls_back_to_defaults() {
        let dir = std::env::temp_dir().join("hinglish-settings-test");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("corrupt.json");
        fs::write(&path, "{ not json").unwrap();
        let loaded = load_settings(&path);
        assert_eq!(loaded.hotkey, crate::state::DEFAULT_HOTKEY);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn settings_serializes_word_bank() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert!(json.contains("\"word_bank\":[]"), "{json}");
        assert!(json.contains("\"onboarding_completed\":false"), "{json}");
    }

    #[test]
    fn onboarding_flag_roundtrips_and_defaults_false() {
        let s = Settings {
            onboarding_completed: true,
            ..Settings::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        let loaded: Settings = serde_json::from_str(&json).unwrap();
        assert!(loaded.onboarding_completed);
        // Older settings files without the field keep onboarding pending.
        let legacy: Settings = serde_json::from_str("{}").unwrap();
        assert!(!legacy.onboarding_completed);
    }

    #[test]
    fn new_settings_are_validated() {
        use crate::state::AppOverride;

        let s = Settings {
            ptt_mode: "bogus".into(),
            output_mode: "bogus".into(),
            vad_threshold: 9.0,
            input_device: "  Mic  ".into(),
            app_overrides: vec![
                AppOverride {
                    exe: " WINWORD.EXE ".into(),
                    mode: " PASTE ".into(),
                },
                AppOverride {
                    exe: "".into(),
                    mode: "paste".into(),
                },
                AppOverride {
                    exe: "foo.exe".into(),
                    mode: "bogus".into(),
                },
                AppOverride {
                    exe: "winword.exe".into(),
                    mode: "type".into(),
                },
            ],
            undo_hotkey: "not a hotkey".into(),
            cancel_hotkey: "Ctrl+Alt+X".into(),
            ..Settings::default()
        }
        .validate();
        assert_eq!(s.ptt_mode, crate::state::DEFAULT_PTT_MODE);
        assert_eq!(s.output_mode, "roman");
        assert_eq!(s.vad_threshold, 0.9);
        assert_eq!(s.input_device, "Mic");
        assert_eq!(s.app_overrides.len(), 1);
        assert_eq!(s.app_overrides[0].exe, "winword.exe");
        assert_eq!(s.app_overrides[0].mode, "type");
        assert_eq!(s.undo_hotkey, crate::state::DEFAULT_UNDO_HOTKEY);
        assert_eq!(s.cancel_hotkey, "Ctrl+Alt+X");
    }

    #[test]
    fn word_bank_roundtrip_and_validation() {
        use hinglish_core::wordbank::WordBankEntry;

        let dir = std::env::temp_dir().join("hinglish-settings-test");
        let path = dir.join("wordbank.json");
        let s = Settings {
            word_bank: vec![
                WordBankEntry {
                    from: "  kaaphi ".into(),
                    to: " kaafi ".into(),
                },
                WordBankEntry {
                    from: "".into(),
                    to: "x".into(),
                },
                WordBankEntry {
                    from: "Kaaphi".into(),
                    to: "kaafi2".into(),
                },
                WordBankEntry {
                    from: "do tin".into(),
                    to: "2-3".into(),
                },
            ],
            ..Settings::default()
        }
        .validate();
        assert_eq!(s.word_bank.len(), 2);
        assert_eq!(s.word_bank[0].from, "Kaaphi");
        assert_eq!(s.word_bank[0].to, "kaafi2");
        assert_eq!(s.word_bank[1].from, "do tin");
        save_settings(&path, &s).unwrap();
        let loaded = load_settings(&path);
        assert_eq!(loaded.word_bank, s.word_bank);
        let _ = fs::remove_file(&path);
    }
}
