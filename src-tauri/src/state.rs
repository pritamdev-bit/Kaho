use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::SyncSender;

use hinglish_core::history::History;
use serde::{Deserialize, Serialize};
use tauri_plugin_global_shortcut::Shortcut;

pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+Space";
pub const DEFAULT_MODEL: &str = "apex-hinglish-q8_0";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hotkey: String,
    pub model: String,
    pub language: String,
    pub max_seconds: u32,
    pub vad: bool,
    pub injection_mode: String,
    pub blocklist: Vec<String>,
    pub history_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: DEFAULT_HOTKEY.to_string(),
            model: DEFAULT_MODEL.to_string(),
            language: "hi".to_string(),
            max_seconds: 60,
            vad: true,
            injection_mode: "type".to_string(),
            blocklist: vec![
                "keepass".to_string(),
                "1password".to_string(),
                "bitwarden".to_string(),
            ],
            history_enabled: false,
        }
    }
}

impl Settings {
    /// Clamp and sanitise values loaded from disk or sent by the frontend.
    pub fn validate(mut self) -> Self {
        self.hotkey = self.hotkey.trim().to_string();
        if self.hotkey.is_empty() || self.hotkey.parse::<Shortcut>().is_err() {
            self.hotkey = DEFAULT_HOTKEY.to_string();
        }
        self.model = self.model.trim().to_string();
        if self.model.is_empty() {
            self.model = DEFAULT_MODEL.to_string();
        }
        if !matches!(self.language.as_str(), "hi" | "en" | "auto") {
            self.language = "hi".to_string();
        }
        self.max_seconds = self.max_seconds.clamp(5, 120);
        if self.injection_mode != "type" && self.injection_mode != "paste" {
            self.injection_mode = "type".to_string();
        }
        self.blocklist = self
            .blocklist
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s.chars().count() <= 100)
            .take(100)
            .collect();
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
}

#[derive(Debug, Clone)]
pub enum WorkerCommand {
    StartRecording,
    StopAndTranscribe,
    Cancel,
    ReloadSettings(Settings),
}

pub struct AppState {
    pub settings: Mutex<Settings>,
    pub status: Mutex<StatusInfo>,
    pub worker_tx: Mutex<Option<SyncSender<WorkerCommand>>>,
    pub ptt_shortcut: Mutex<Shortcut>,
    pub history: Mutex<History>,
    /// Incremented every time the pill is shown; a delayed hide only runs if it still matches.
    pub pill_generation: AtomicU64,
    pub models_dir: PathBuf,
    pub settings_path: PathBuf,
}
