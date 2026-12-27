//! IPC commands. Every command checks that it was invoked from the settings window; the
//! capability ACL (see `build.rs` + `capabilities/`) already prevents the pill from calling
//! them, and this is defence in depth.

use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

use hinglish_core::models;

use crate::hotkey::PttKey;
use crate::settings as settings_io;
use crate::state::{
    AppState, ModelDownloadProgress, ModelInfo, Settings, StatusInfo, WorkerCommand,
};

fn ensure_settings_window(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "settings" {
        Ok(())
    } else {
        Err("command not allowed from this window".to_string())
    }
}

#[tauri::command]
pub fn get_status(state: State<AppState>) -> StatusInfo {
    state.status.lock().map(|s| s.clone()).unwrap_or(StatusInfo {
        state: "Error".to_string(),
        message: "status unavailable".to_string(),
        model: String::new(),
        model_path: String::new(),
        model_ready: false,
    })
}

#[tauri::command]
pub fn get_settings(window: WebviewWindow, state: State<AppState>) -> Result<Settings, String> {
    ensure_settings_window(&window)?;
    state
        .settings
        .lock()
        .map(|s| s.clone())
        .map_err(|_| "settings unavailable".to_string())
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    window: WebviewWindow,
    state: State<AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    ensure_settings_window(&window)?;
    let settings = settings.validate();
    let new_binding = crate::hotkey::parse_hotkey(&settings.hotkey)
        .map_err(|e| format!("invalid hotkey: {e}"))?;
    let new_undo: Shortcut = settings
        .undo_hotkey
        .parse()
        .map_err(|e| format!("invalid undo hotkey: {e}"))?;
    let new_cancel: Shortcut = settings
        .cancel_hotkey
        .parse()
        .map_err(|e| format!("invalid cancel hotkey: {e}"))?;

    if new_undo == new_cancel {
        return Err("Undo and cancel shortcuts must be different".to_string());
    }
    if let PttKey::Combo(ptt) = new_binding
        && (ptt == new_undo || ptt == new_cancel)
    {
        return Err("Push-to-talk, undo and cancel shortcuts must be different".to_string());
    }

    let old_binding = *state
        .ptt_binding
        .lock()
        .map_err(|_| "state unavailable".to_string())?;
    let old_undo = *state
        .undo_shortcut
        .lock()
        .map_err(|_| "state unavailable".to_string())?;
    let old_cancel = *state
        .cancel_shortcut
        .lock()
        .map_err(|_| "state unavailable".to_string())?;

    let mut old_combos = vec![old_undo, old_cancel];
    if let PttKey::Combo(c) = old_binding {
        old_combos.push(c);
    }
    let mut new_combos = vec![new_undo, new_cancel];
    if let PttKey::Combo(c) = new_binding {
        new_combos.push(c);
    }

    // Re-register the global shortcuts as one transaction: unregister combos that are no longer
    // used, register new ones, and roll everything back if a registration fails.
    let gs = app.global_shortcut();
    for old in &old_combos {
        if !new_combos.contains(old) {
            let _ = gs.unregister(*old);
        }
    }
    let mut registered: Vec<Shortcut> = Vec::new();
    for new in &new_combos {
        if !old_combos.contains(new) {
            if let Err(e) = gs.register(*new) {
                for r in &registered {
                    let _ = gs.unregister(*r);
                }
                for old in &old_combos {
                    if !new_combos.contains(old) {
                        let _ = gs.register(*old);
                    }
                }
                let label = if *new == new_undo {
                    &settings.undo_hotkey
                } else if *new == new_cancel {
                    &settings.cancel_hotkey
                } else {
                    &settings.hotkey
                };
                return Err(format!("could not register hotkey `{label}`: {e}"));
            }
            registered.push(*new);
        }
    }

    if let Ok(mut slot) = state.ptt_binding.lock() {
        *slot = new_binding;
    }
    if let Ok(mut slot) = state.undo_shortcut.lock() {
        *slot = new_undo;
    }
    if let Ok(mut slot) = state.cancel_shortcut.lock() {
        *slot = new_cancel;
    }

    settings_io::save_settings(&state.settings_path, &settings)
        .map_err(|e| format!("failed to save settings: {e}"))?;
    if let Ok(mut slot) = state.settings.lock() {
        *slot = settings.clone();
    }
    if let Ok(tx_guard) = state.worker_tx.lock()
        && let Some(tx) = tx_guard.as_ref()
    {
        let _ = tx.try_send(WorkerCommand::ReloadSettings(Box::new(settings.clone())));
    }
    Ok(settings)
}

fn model_recommendation(id: &str) -> &'static str {
    match id {
        "apex-hinglish-q8_0" => "Recommended — best Hinglish accuracy (GPU, ~4 GB VRAM)",
        "large-v3-turbo-q8_0" => "Fallback — needs the Devanagari→Roman converter (GPU)",
        "large-v3-turbo-q5_0" => "Smaller turbo fallback (GPU)",
        "large-v3-q5_0" => "Quality mode — slower, ~1.2 GB RAM (GPU)",
        "medium-q8_0" => "CPU-only — slower (~8 s for 5 s audio)",
        "small-q8_0" => "CPU-only fallback — lower accuracy",
        "base-q8_0" | "tiny-q8_0" => "Tiny/CPU — lowest accuracy, for testing",
        _ => "",
    }
}

#[tauri::command]
pub fn list_models(window: WebviewWindow, state: State<AppState>) -> Result<Vec<ModelInfo>, String> {
    ensure_settings_window(&window)?;
    Ok(models::MODELS
        .iter()
        .map(|m| ModelInfo {
            id: m.id.to_string(),
            file_name: m.file_name.to_string(),
            size_mb: m.size_bytes as f64 / (1024.0 * 1024.0),
            installed: state.models_dir.join(m.file_name).is_file(),
            licence: m.licence.to_string(),
            kind: match m.kind {
                models::ModelKind::Whisper => "whisper",
                models::ModelKind::Vad => "vad",
            }
            .to_string(),
            url: m.url.to_string(),
            sha256: m.sha256.chars().take(12).collect(),
            recommendation: model_recommendation(m.id).to_string(),
        })
        .collect())
}

#[tauri::command]
pub async fn download_model(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    ensure_settings_window(&window)?;
    let spec = models::find_model(&id).ok_or_else(|| format!("unknown model id `{id}`"))?;
    let dir = state.models_dir.clone();
    let progress_window = window.clone();
    let model_id = spec.id.to_string();
    let path = tauri::async_runtime::spawn_blocking(move || {
        models::download_model(spec, &dir, |downloaded, total| {
            let _ = progress_window.emit(
                "model-download-progress",
                ModelDownloadProgress {
                    id: model_id.clone(),
                    downloaded,
                    total,
                },
            );
        })
    })
    .await
    .map_err(|e| format!("download task failed: {e}"))?
    .map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub fn delete_model(
    window: WebviewWindow,
    state: State<AppState>,
    id: String,
) -> Result<(), String> {
    ensure_settings_window(&window)?;
    let spec = models::find_model(&id).ok_or_else(|| format!("unknown model id `{id}`"))?;
    let path = state.models_dir.join(spec.file_name);
    if path.is_file() {
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn list_input_devices(
    window: WebviewWindow,
) -> Result<Vec<hinglish_core::audio::CaptureDeviceInfo>, String> {
    ensure_settings_window(&window)?;
    hinglish_core::audio::list_input_devices().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clear_history(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    ensure_settings_window(&window)?;
    crate::clear_history(&app);
    Ok(())
}

#[tauri::command]
pub fn quit_app(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    ensure_settings_window(&window)?;
    crate::clear_history(&app);
    app.exit(0);
    Ok(())
}
