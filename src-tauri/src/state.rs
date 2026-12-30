use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::mpsc::SyncSender;
use std::thread::JoinHandle;

use hinglish_core::history::History;
use hinglish_core::wordbank::WordBankEntry;
use serde::{Deserialize, Serialize};
use tauri_plugin_global_shortcut::Shortcut;

use crate::hotkey::PttKey;

pub const DEFAULT_HOTKEY: &str = "RightCtrl";
pub const DEFAULT_MODEL: &str = "apex-hinglish-q8_0";
pub const DEFAULT_UNDO_HOTKEY: &str = "Ctrl+Alt+Z";
pub const DEFAULT_CANCEL_HOTKEY: &str = "Ctrl+Alt+Esc";
pub const DEFAULT_PTT_MODE: &str = "hold";

/// Per-app injection override: when the foreground executable matches `exe` (case-insensitive),
/// use `mode` (`type` or `paste`) instead of the global injection mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppOverride {
    pub exe: String,
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hotkey: String,
    /// `hold` (push-to-talk) or `toggle` (press once to start, again to stop).
    pub ptt_mode: String,
    pub undo_hotkey: String,
    pub cancel_hotkey: String,
    pub model: String,
    pub language: String,
    pub max_seconds: u32,
    pub vad: bool,
    /// Silero VAD speech threshold (0.1–0.9; higher = stricter).
    pub vad_threshold: f32,
    /// Input device name; empty means the system default.
    pub input_device: String,
    /// Output script: `roman` (default) or `devanagari` (keep the model's raw script).
    pub output_mode: String,
    /// Capitalise sentence starts in the final text.
    pub capitalize: bool,
    /// Keep sentence punctuation in the final text.
    pub punctuation: bool,
    pub injection_mode: String,
    /// How long to wait after Ctrl+V before restoring the previous clipboard (ms).
    pub paste_delay_ms: u32,
    /// Per-app injection overrides (exe name -> type/paste).
    pub app_overrides: Vec<AppOverride>,
    pub blocklist: Vec<String>,
    pub history_enabled: bool,
    /// User-defined replacements applied to the final transcript (wrong -> correct).
    pub word_bank: Vec<WordBankEntry>,
    /// True once the first-run Getting Started wizard has been finished (or skipped).
    pub onboarding_completed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: DEFAULT_HOTKEY.to_string(),
            ptt_mode: DEFAULT_PTT_MODE.to_string(),
            undo_hotkey: DEFAULT_UNDO_HOTKEY.to_string(),
            cancel_hotkey: DEFAULT_CANCEL_HOTKEY.to_string(),
            model: DEFAULT_MODEL.to_string(),
            language: "hi".to_string(),
            max_seconds: 60,
            vad: true,
            vad_threshold: 0.5,
            input_device: String::new(),
            output_mode: "roman".to_string(),
            capitalize: true,
            punctuation: true,
            injection_mode: "type".to_string(),
            paste_delay_ms: 250,
            app_overrides: Vec::new(),
            blocklist: vec![
                "keepass".to_string(),
                "1password".to_string(),
                "bitwarden".to_string(),
            ],
            history_enabled: false,
            word_bank: Vec::new(),
            onboarding_completed: false,
        }
    }
}

impl Settings {
    /// Clamp and sanitise values loaded from disk or sent by the frontend.
    pub fn validate(mut self) -> Self {
        self.hotkey = self.hotkey.trim().to_string();
        if crate::hotkey::parse_hotkey(&self.hotkey).is_err() {
            self.hotkey = DEFAULT_HOTKEY.to_string();
        }
        if !matches!(self.ptt_mode.as_str(), "hold" | "toggle") {
            self.ptt_mode = DEFAULT_PTT_MODE.to_string();
        }
        self.undo_hotkey = self.undo_hotkey.trim().to_string();
        if self.undo_hotkey.parse::<Shortcut>().is_err() {
            self.undo_hotkey = DEFAULT_UNDO_HOTKEY.to_string();
        }
        self.cancel_hotkey = self.cancel_hotkey.trim().to_string();
        if self.cancel_hotkey.parse::<Shortcut>().is_err() {
            self.cancel_hotkey = DEFAULT_CANCEL_HOTKEY.to_string();
        }
        self.model = self.model.trim().to_string();
        if self.model.is_empty() {
            self.model = DEFAULT_MODEL.to_string();
        }
        if !matches!(self.language.as_str(), "hi" | "en" | "auto") {
            self.language = "hi".to_string();
        }
        if !matches!(self.output_mode.as_str(), "roman" | "devanagari") {
            self.output_mode = "roman".to_string();
        }
        self.max_seconds = self.max_seconds.clamp(5, 120);
        self.vad_threshold = if self.vad_threshold.is_finite() {
            self.vad_threshold.clamp(0.1, 0.9)
        } else {
            0.5
        };
        // Stores a stable cpal device id (e.g. `wasapi:{...}`) or a legacy display name.
        self.input_device = self.input_device.trim().chars().take(512).collect();
        if self.injection_mode != "type" && self.injection_mode != "paste" {
            self.injection_mode = "type".to_string();
        }
        self.paste_delay_ms = self.paste_delay_ms.clamp(50, 2000);
        self.blocklist = self
            .blocklist
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s.chars().count() <= 100)
            .take(100)
            .collect();
        // App overrides: trim, keep only type/paste, dedupe by exe (case-insensitive, last wins).
        let mut cleaned_overrides: Vec<AppOverride> = self
            .app_overrides
            .into_iter()
            .filter_map(|o| {
                let exe = o.exe.trim().to_string();
                let mode = o.mode.trim().to_lowercase();
                if exe.is_empty()
                    || exe.chars().count() > 100
                    || (mode != "type" && mode != "paste")
                {
                    None
                } else {
                    Some(AppOverride { exe, mode })
                }
            })
            .collect();
        let mut seen_overrides = std::collections::HashSet::new();
        cleaned_overrides.reverse();
        cleaned_overrides.retain(|o| seen_overrides.insert(o.exe.to_lowercase()));
        cleaned_overrides.reverse();
        cleaned_overrides.truncate(100);
        self.app_overrides = cleaned_overrides;
        // Word bank: trim, drop empty/oversized entries, dedupe by `from` (case-insensitive,
        // keeping the last entry), cap at 500 entries.
        let mut cleaned: Vec<WordBankEntry> = self
            .word_bank
            .into_iter()
            .filter_map(|e| {
                let from = e.from.trim().to_string();
                let to = e.to.trim().to_string();
                if from.is_empty() || from.chars().count() > 100 || to.chars().count() > 100 {
                    None
                } else {
                    Some(WordBankEntry { from, to })
                }
            })
            .collect();
        let mut seen = std::collections::HashSet::new();
        cleaned.reverse();
        cleaned.retain(|e| seen.insert(e.from.to_lowercase()));
        cleaned.reverse();
        cleaned.truncate(500);
        self.word_bank = cleaned;
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusInfo {
    pub state: String,
    pub message: String,
    pub model: String,
    pub model_path: String,
    pub model_ready: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PillStatus {
    pub state: String,
    pub message: String,
    pub level: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub file_name: String,
    pub size_mb: f64,
    pub installed: bool,
    pub licence: String,
    pub kind: String,
    pub url: String,
    /// Short form (first 12 hex chars) of the pinned SHA-256.
    pub sha256: String,
    pub recommendation: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelDownloadProgress {
    pub id: String,
    pub downloaded: u64,
    pub total: u64,
}

#[derive(Debug, Clone)]
pub enum WorkerCommand {
    StartRecording,
    StopAndTranscribe,
    /// Start when idle, stop and transcribe when recording (used by the CLI `dictation toggle`).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    ToggleRecording,
    Cancel,
    UndoLast,
    ReloadSettings(Box<Settings>),
    /// Graceful quit: drop the engine/microphone and stop the worker thread.
    Shutdown,
}

pub struct AppState {
    pub settings: Mutex<Settings>,
    pub status: Mutex<StatusInfo>,
    pub worker_tx: Mutex<Option<SyncSender<WorkerCommand>>>,
    pub worker_handle: Mutex<Option<JoinHandle<()>>>,
    pub ptt_binding: Mutex<PttKey>,
    /// True when the PTT binding is configured as toggle (press to start/stop).
    pub ptt_toggle: AtomicBool,
    /// True between a toggle-mode start press and the end of that recording session.
    pub toggle_active: AtomicBool,
    pub undo_shortcut: Mutex<Shortcut>,
    pub cancel_shortcut: Mutex<Shortcut>,
    /// The cancel chord currently registered with the OS, or None when idle. The cancel chord
    /// is only registered while recording/transcribing and unregistered on every exit path.
    pub active_cancel: Mutex<Option<Shortcut>>,
    /// Set by the cancel shortcut so the worker can abort transcription before injecting.
    pub cancel_requested: AtomicBool,
    /// Set on quit so nothing new can start or inject while cleanup runs.
    pub exit_requested: AtomicBool,
    pub history: Mutex<History>,
    /// Incremented every time the pill is shown; a delayed hide only runs if it still matches.
    pub pill_generation: AtomicU64,
    pub models_dir: PathBuf,
    pub settings_path: PathBuf,
    /// True when running in a Linux Wayland session (global shortcuts/paste use portals + CLI).
    pub wayland: bool,
    /// Human-readable status of the Wayland GlobalShortcuts portal binding.
    pub portal_status: Mutex<String>,
}
