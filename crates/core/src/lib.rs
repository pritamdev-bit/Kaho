//! Tauri-free core for the Hinglish voice typing app.
//!
//! Phase 0a currently provides:
//! - [`audio`]: microphone capture (cpal), resampling to 16 kHz mono (rubato) and WAV writing.
//! - [`models`]: pinned model manifest, SHA-256 verification and verified downloads.
//! - [`script`]: script-mix analysis (Devanagari vs Latin) for raw Whisper output.
//! - [`stt`]: whisper-rs engine wrapper (one context, one reused state, one `FullParams` template).
//! - [`transliterate`]: three-layer Devanagari -> casual Roman Hinglish converter.
//! - [`sanitize`]: last-gate character policy before text injection.
//! - [`state`]: pure push-to-talk state machine.
//! - [`history`]: zeroized last-dictation buffer for best-effort undo.
//! - [`wordbank`]: user-defined word/phrase replacements for common misspellings.

pub mod audio;
pub mod format;
pub mod history;
pub mod models;
pub mod sanitize;
pub mod script;
pub mod state;
pub mod stt;
pub mod transliterate;
pub mod wordbank;
