//! IPC commands. Every command checks that it was invoked from the settings window; the
//! capability ACL (see `build.rs` + `capabilities/`) already prevents the pill from calling
//! them, and this is defence in depth.

use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

use hinglish_core::models;

use crate::settings as settings_io;
use crate::state::{AppState, ModelInfo, Settings, StatusInfo, WorkerCommand};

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
    let new_shortcut: Shortcut = settings
        .hotkey
        .parse()
        .map_err(|e| format!("invalid hotkey: {e}"))?;

    // Re-register the PTT shortcut if it changed; restore the old one on failure.
    let old_shortcut = state
        .ptt_shortcut
        .lock()
        .map(|s| *s)
        .map_err(|_| "state unavailable".to_string())?;
    if old_shortcut != new_shortcut {
        let gs = app.global_shortcut();
        let _ = gs.unregister(old_shortcut);
        if let Err(e) = gs.register(new_shortcut) {
            let _ = gs.register(old_shortcut);
            return Err(format!(
                "could not register hotkey `{}`: {e}",
                settings.hotkey
            ));
        }
        if let Ok(mut slot) = state.ptt_shortcut.lock() {
            *slot = new_shortcut;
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
    let path = tauri::async_runtime::spawn_blocking(move || {
        models::download_model(spec, &dir, |_, _| {})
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
    app.exit(0);
    Ok(())
}
