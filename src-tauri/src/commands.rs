//! IPC commands. Every command checks that it was invoked from the settings window; the
//! capability ACL (see `build.rs` + `capabilities/`) already prevents the pill from calling
//! them, and this is defence in depth.

use tauri::{AppHandle, Emitter, State, WebviewWindow};
use tauri_plugin_global_shortcut::GlobalShortcutExt;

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

    // Re-register the PTT binding if it changed. Combos live in the global-shortcut plugin;
    // single keys are watched by the polling thread. Restore the old combo on failure.
    let old_binding = state
        .ptt_binding
        .lock()
        .map(|b| *b)
        .map_err(|_| "state unavailable".to_string())?;
    if old_binding != new_binding {
        let gs = app.global_shortcut();
        match (old_binding, new_binding) {
            (PttKey::Combo(old), PttKey::Combo(new)) => {
                let _ = gs.unregister(old);
                if let Err(e) = gs.register(new) {
                    let _ = gs.register(old);
                    return Err(format!(
                        "could not register hotkey `{}`: {e}",
                        settings.hotkey
                    ));
                }
            }
            (PttKey::Combo(old), PttKey::Single(_)) => {
                let _ = gs.unregister(old);
            }
            (PttKey::Single(_), PttKey::Combo(new)) => {
                if let Err(e) = gs.register(new) {
                    return Err(format!(
                        "could not register hotkey `{}`: {e}",
                        settings.hotkey
                    ));
                }
            }
            (PttKey::Single(_), PttKey::Single(_)) => {}
        }
        if let Ok(mut slot) = state.ptt_binding.lock() {
            *slot = new_binding;
        }
    }

    settings_io::save_settings(&state.settings_path, &settings)
        .map_err(|e| format!("failed to save settings: {e}"))?;
    if let Ok(mut slot) = state.settings.lock() {
        *slot = settings.clone();
    }
    if let Ok(tx_guard) = state.worker_tx.lock()
        && let Some(tx) = tx_guard.as_ref()
    {
        let _ = tx.try_send(WorkerCommand::ReloadSettings(settings.clone()));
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
pub fn quit_app(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    ensure_settings_window(&window)?;
    crate::clear_history(&app);
    app.exit(0);
    Ok(())
}
