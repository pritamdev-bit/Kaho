//! IPC commands. Every command checks that it was invoked from the settings window; the
//! capability ACL (see `build.rs` + `capabilities/`) already prevents the pill from calling
//! them, and this is defence in depth.

use std::sync::atomic::Ordering;

use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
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
    state
        .status
        .lock()
        .map(|s| s.clone())
        .unwrap_or(StatusInfo {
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
    let was_onboarded = state
        .settings
        .lock()
        .map(|s| s.onboarding_completed)
        .unwrap_or(false);
    let mut settings = settings.validate();
    // Onboarding is only changed by `finish_onboarding`; saving the Settings form must never
    // reset it.
    settings.onboarding_completed = was_onboarded;
    let wayland = state.wayland;
    let parsed_hotkey = crate::hotkey::parse_hotkey(&settings.hotkey)
        .map_err(|e| format!("invalid hotkey: {e}"))?;
    if wayland
        && let PttKey::Single(vk) = parsed_hotkey
        && crate::hotkey::is_modifier_only(vk)
    {
        return Err(
            "Right Ctrl / Right Alt are modifier-only and cannot be used on Wayland; choose F8, F9, F10, End or a combo"
                .to_string(),
        );
    }
    let new_binding = parsed_hotkey;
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
    let old_active_cancel: Option<Shortcut> = *state
        .active_cancel
        .lock()
        .map_err(|_| "state unavailable".to_string())?;
    let cancel_active = old_active_cancel.is_some();

    if wayland {
        // Wayland has no X11 global shortcut grabs: update state and rebind the portal shortcut
        // when the effective binding changes.
        if let Ok(mut slot) = state.ptt_binding.lock() {
            *slot = new_binding;
        }
        if let Ok(mut slot) = state.undo_shortcut.lock() {
            *slot = new_undo;
        }
        if let Ok(mut slot) = state.cancel_shortcut.lock() {
            *slot = new_cancel;
        }
        state
            .ptt_toggle
            .store(settings.ptt_mode == "toggle", Ordering::SeqCst);
        #[cfg(target_os = "linux")]
        if new_binding != old_binding {
            match crate::wayland::portal_trigger(&settings.hotkey) {
                Some(trigger) => crate::wayland::rebind_shortcut(&app, trigger),
                None => crate::debug::log(&format!(
                    "wayland: hotkey `{}` has no portal trigger",
                    settings.hotkey
                )),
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
            let _ = tx.try_send(WorkerCommand::ReloadSettings(Box::new(settings.clone())));
        }
        return Ok(settings);
    }

    // The cancel chord is only registered while a recording/transcribing session is active;
    // undo and the PTT combo are always registered.
    let mut old_combos: Vec<Shortcut> = vec![old_undo];
    if let Some(c) = old_active_cancel
        && !old_combos.contains(&c)
    {
        old_combos.push(c);
    }
    if let PttKey::Combo(c) = old_binding
        && !old_combos.contains(&c)
    {
        old_combos.push(c);
    }
    let mut new_combos: Vec<Shortcut> = vec![new_undo];
    if cancel_active && !new_combos.contains(&new_cancel) {
        new_combos.push(new_cancel);
    }
    if let PttKey::Combo(c) = new_binding
        && !new_combos.contains(&c)
    {
        new_combos.push(c);
    }

    // Re-register the global shortcuts as one transaction: unregister combos that are no longer
    // used, register new ones, and roll everything back if a registration fails.
    let gs = app.global_shortcut();
    let to_unregister: Vec<Shortcut> = old_combos
        .iter()
        .copied()
        .filter(|s| !new_combos.contains(s))
        .collect();
    let to_register: Vec<Shortcut> = new_combos
        .iter()
        .copied()
        .filter(|s| !old_combos.contains(s))
        .collect();
    for old in &to_unregister {
        let _ = gs.unregister(*old);
    }
    let mut registered: Vec<Shortcut> = Vec::new();
    for new in &to_register {
        if let Err(e) = gs.register(*new) {
            for r in &registered {
                let _ = gs.unregister(*r);
            }
            for old in &to_unregister {
                let _ = gs.register(*old);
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

    if let Ok(mut slot) = state.ptt_binding.lock() {
        *slot = new_binding;
    }
    if let Ok(mut slot) = state.undo_shortcut.lock() {
        *slot = new_undo;
    }
    if let Ok(mut slot) = state.cancel_shortcut.lock() {
        *slot = new_cancel;
    }
    if cancel_active
        && let Ok(mut slot) = state.active_cancel.lock()
        && slot.is_some()
    {
        *slot = Some(new_cancel);
    }
    state
        .ptt_toggle
        .store(settings.ptt_mode == "toggle", Ordering::SeqCst);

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
pub fn list_models(
    window: WebviewWindow,
    state: State<AppState>,
) -> Result<Vec<ModelInfo>, String> {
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
    app: AppHandle,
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
    // If the downloaded model is the one currently configured, ask the worker to load it (it
    // may have failed at startup because the file was missing).
    let current = app
        .state::<AppState>()
        .settings
        .lock()
        .ok()
        .map(|s| s.clone());
    if let Some(current) = current
        && current.model == spec.id
    {
        crate::send_worker(&app, WorkerCommand::ReloadSettings(Box::new(current)));
    }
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

/// Apply a microphone choice immediately: persist it, clear the worker's warm stream and
/// reopen the newly selected device. Used when the microphone dropdown changes so users do not
/// have to remember Save Settings for the picker to take effect.
#[tauri::command]
pub fn set_input_device(
    app: AppHandle,
    window: WebviewWindow,
    state: State<AppState>,
    device: String,
) -> Result<Settings, String> {
    ensure_settings_window(&window)?;
    let device: String = device.trim().chars().take(512).collect();
    if !device.is_empty() {
        let devices = hinglish_core::audio::list_input_devices().map_err(|e| e.to_string())?;
        let available = devices
            .iter()
            .any(|d| d.id == device || d.name.eq_ignore_ascii_case(&device));
        if !available {
            return Err(format!("microphone `{device}` is not available"));
        }
    }
    let mut settings = state
        .settings
        .lock()
        .map_err(|_| "settings unavailable".to_string())?
        .clone();
    if settings.input_device == device {
        return Ok(settings);
    }
    settings.input_device = device;
    let settings = settings.validate();
    settings_io::save_settings(&state.settings_path, &settings)
        .map_err(|e| format!("failed to save settings: {e}"))?;
    if let Ok(mut slot) = state.settings.lock() {
        *slot = settings.clone();
    }
    crate::debug::log(&format!(
        "input device changed: {}",
        if settings.input_device.is_empty() {
            "system default".to_string()
        } else {
            settings.input_device.clone()
        }
    ));
    crate::send_worker(
        &app,
        WorkerCommand::ReloadSettings(Box::new(settings.clone())),
    );
    Ok(settings)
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
    crate::quit(&app);
    Ok(())
}

#[tauri::command]
pub fn check_system(
    window: WebviewWindow,
    state: State<AppState>,
) -> Result<crate::system::SystemReport, String> {
    ensure_settings_window(&window)?;
    Ok(crate::system::detect(&state.models_dir))
}

/// Finish (or skip) the first-run Getting Started wizard: persist the chosen model and the
/// completed flag, then ask the worker to load the model. Allowed even when the model file is
/// missing so a user who is offline can skip and download from Settings → Models later.
#[tauri::command]
pub fn finish_onboarding(
    app: AppHandle,
    window: WebviewWindow,
    state: State<AppState>,
    model: String,
) -> Result<Settings, String> {
    ensure_settings_window(&window)?;
    let requested = model.trim();
    let spec = if requested.is_empty() {
        models::find_model(crate::state::DEFAULT_MODEL)
    } else {
        models::find_model(requested)
    }
    .filter(|m| m.kind == models::ModelKind::Whisper)
    .ok_or_else(|| format!("unknown model id `{model}`"))?;
    let mut settings = state
        .settings
        .lock()
        .map_err(|_| "settings unavailable".to_string())?
        .clone();
    settings.model = spec.id.to_string();
    settings.onboarding_completed = true;
    let settings = settings.validate();
    settings_io::save_settings(&state.settings_path, &settings)
        .map_err(|e| format!("failed to save settings: {e}"))?;
    if let Ok(mut slot) = state.settings.lock() {
        *slot = settings.clone();
    }
    if let Ok(mut status) = state.status.lock() {
        status.model = settings.model.clone();
        status.model_path = state.models_dir.join(spec.file_name).display().to_string();
    }
    crate::send_worker(
        &app,
        WorkerCommand::ReloadSettings(Box::new(settings.clone())),
    );
    Ok(settings)
}

#[derive(serde::Serialize)]
pub struct PlatformInfo {
    pub os: String,
    pub wayland: bool,
    pub effective_hotkey: String,
    pub portal_status: String,
    pub wtype_available: bool,
    pub wl_copy_available: bool,
}

#[tauri::command]
pub fn get_platform_info(
    window: WebviewWindow,
    state: State<AppState>,
) -> Result<PlatformInfo, String> {
    ensure_settings_window(&window)?;
    let settings = state
        .settings
        .lock()
        .map_err(|_| "settings unavailable".to_string())?;
    let wayland = state.wayland;
    #[cfg(target_os = "linux")]
    let effective_hotkey = if wayland {
        crate::wayland::effective_hotkey(&settings.hotkey)
    } else {
        settings.hotkey.clone()
    };
    #[cfg(not(target_os = "linux"))]
    let effective_hotkey = settings.hotkey.clone();
    let portal_status = state
        .portal_status
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    #[cfg(target_os = "linux")]
    let (wtype_available, wl_copy_available) = if wayland {
        (
            crate::wayland::command_in_path("wtype"),
            crate::wayland::command_in_path("wl-copy"),
        )
    } else {
        (false, false)
    };
    #[cfg(not(target_os = "linux"))]
    let (wtype_available, wl_copy_available) = (false, false);
    Ok(PlatformInfo {
        os: std::env::consts::OS.to_string(),
        wayland,
        effective_hotkey,
        portal_status,
        wtype_available,
        wl_copy_available,
    })
}
