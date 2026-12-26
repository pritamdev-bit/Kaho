mod commands;
mod debug;
mod foreground;
mod injector;
mod settings;
mod state;
mod worker;

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::sync_channel;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager, WindowEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use crate::state::{AppState, StatusInfo, WorkerCommand};

fn cancel_shortcut() -> Shortcut {
    Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Escape)
}

fn default_ptt_shortcut() -> Shortcut {
    Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space)
}

/// Models live in `$HINGLISH_MODELS_DIR`, `<app_data_dir>/models`, or (for development) a
/// `models/` directory next to the project.
fn resolve_models_dir(app: &tauri::AppHandle) -> PathBuf {
    if let Ok(dir) = std::env::var("HINGLISH_MODELS_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    let app_dir = app
        .path()
        .app_data_dir()
        .map(|d| d.join("models"))
        .unwrap_or_else(|_| PathBuf::from("models"));
    let candidates = [
        app_dir.clone(),
        PathBuf::from("../models"),
        PathBuf::from("models"),
        PathBuf::from("../../models"),
    ];
    for candidate in &candidates {
        if candidate.join("ggml-apex-hinglish-q8_0.bin").is_file()
            || candidate.join("ggml-large-v3-turbo-q8_0.bin").is_file()
            || candidate.join("ggml-small-q8_0.bin").is_file()
        {
            return candidate.clone();
        }
    }
    app_dir
}

pub fn run() {
    tauri::Builder::default()
        // single-instance must be registered first.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(w) = app.get_webview_window("settings") {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    // Runs on the platform event thread: only send to the worker, never block.
                    crate::debug::log(&format!("shortcut {shortcut:?} {:?}", event.state));
                    let state = app.state::<AppState>();
                    let Ok(tx_guard) = state.worker_tx.lock() else {
                        return;
                    };
                    let Some(tx) = tx_guard.as_ref() else {
                        return;
                    };
                    let ptt = state.ptt_shortcut.lock().ok().map(|s| *s);
                    if ptt.as_ref() == Some(shortcut) {
                        match event.state {
                            ShortcutState::Pressed => {
                                let _ = tx.try_send(WorkerCommand::StartRecording);
                            }
                            ShortcutState::Released => {
                                let _ = tx.try_send(WorkerCommand::StopAndTranscribe);
                            }
                        }
                    } else if shortcut == &cancel_shortcut()
                        && event.state == ShortcutState::Pressed
                    {
                        let _ = tx.try_send(WorkerCommand::Cancel);
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::get_settings,
            commands::save_settings,
            commands::list_models,
            commands::download_model,
            commands::delete_model,
            commands::quit_app,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let models_dir = resolve_models_dir(&handle);
            let settings_path = handle.path().app_data_dir()?.join("settings.json");
            let settings = settings::load_settings(&settings_path);
            let ptt: Shortcut = settings
                .hotkey
                .parse()
                .unwrap_or_else(|_| default_ptt_shortcut());
            let (tx, rx) = sync_channel::<WorkerCommand>(8);

            let status = StatusInfo {
                state: "LoadingModel".to_string(),
                message: "Loading model…".to_string(),
                model: settings.model.clone(),
                model_path: hinglish_core::models::find_model(&settings.model)
                    .map(|m| models_dir.join(m.file_name).display().to_string())
                    .unwrap_or_default(),
                model_ready: false,
            };

            app.manage(AppState {
                settings: Mutex::new(settings.clone()),
                status: Mutex::new(status),
                worker_tx: Mutex::new(Some(tx)),
                ptt_shortcut: Mutex::new(ptt),
                history: Mutex::new(hinglish_core::history::History::new()),
                pill_generation: AtomicU64::new(0),
                models_dir: models_dir.clone(),
                settings_path,
            });

            // Tray icon: Settings / Quit.
            let settings_item = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&settings_item, &quit_item])?;
            let icon = app
                .default_window_icon()
                .cloned()
                .ok_or("missing default window icon")?;
            TrayIconBuilder::with_id("main")
                .icon(icon)
                .tooltip("Hinglish Voice Agent")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "settings" => {
                        if let Some(w) = app.get_webview_window("settings") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            // Register global shortcuts: PTT + cancel chord.
            let gs = app.global_shortcut();
            if let Err(e) = gs.register(ptt) {
                eprintln!("failed to register PTT shortcut `{}`: {e}", settings.hotkey);
            }
            if let Err(e) = gs.register(cancel_shortcut()) {
                eprintln!("failed to register cancel shortcut: {e}");
            }

            // Pill: click-through and bottom-centre of the primary monitor, just above the
            // taskbar, so the "Starting mic..." -> "Listening..." state is actually visible.
            if let Some(pill) = app.get_webview_window("pill") {
                let _ = pill.set_ignore_cursor_events(true);
                if let Ok(Some(monitor)) = pill.primary_monitor() {
                    let scale = monitor.scale_factor();
                    let size = monitor.size();
                    let pill_w = (180.0 * scale) as i32;
                    let pill_h = (44.0 * scale) as i32;
                    let x = (size.width as i32 - pill_w) / 2;
                    let y = size.height as i32 - pill_h - (72.0 * scale) as i32;
                    let _ = pill.set_position(tauri::Position::Physical(
                        tauri::PhysicalPosition::new(x.max(0), y.max(0)),
                    ));
                }
            }

            // Start the dictation worker (loads + warms the model).
            worker::spawn(handle, rx, models_dir, settings);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "settings"
            {
                api.prevent_close();
                let _ = window.hide();
                let _ = window.emit("scratchpad-clear", ());
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
