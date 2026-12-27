mod commands;
mod debug;
mod foreground;
mod hotkey;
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
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::state::{AppState, StatusInfo, WorkerCommand};

/// Clear the last-dictation buffer (zeroizes the stored text) on quit paths.
pub(crate) fn clear_history(app: &tauri::AppHandle) {
    if let Ok(mut history) = app.state::<AppState>().history.lock() {
        history.clear();
    }
}

/// Poll the single-key PTT binding (e.g. hold Right Ctrl). Windows' `RegisterHotKey` cannot
/// register a modifier key on its own, so a 10 ms `GetAsyncKeyState` poll is used instead.
fn spawn_ptt_poll(app: tauri::AppHandle) {
    let _ = std::thread::Builder::new()
        .name("ptt-poll".into())
        .spawn(move || {
            let mut was_down = false;
            let mut last_vk: Option<u16> = None;
            loop {
                let vk = app
                    .state::<AppState>()
                    .ptt_binding
                    .lock()
                    .ok()
                    .and_then(|b| match *b {
                        hotkey::PttKey::Single(vk) => Some(vk),
                        hotkey::PttKey::Combo(_) => None,
                    });
                if vk != last_vk {
                    if was_down {
                        // The binding changed while the old key was held: stop that recording.
                        send_worker(&app, WorkerCommand::StopAndTranscribe);
                    }
                    was_down = false;
                    last_vk = vk;
                }
                let down = vk.is_some_and(foreground::key_down);
                if down && !was_down {
                    if let Some(vk) = vk {
                        crate::debug::log(&format!("ptt single key {vk:#06x} Pressed"));
                    }
                    send_worker(&app, WorkerCommand::StartRecording);
                } else if !down && was_down {
                    if let Some(vk) = vk {
                        crate::debug::log(&format!("ptt single key {vk:#06x} Released"));
                    }
                    send_worker(&app, WorkerCommand::StopAndTranscribe);
                }
                was_down = down;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });
}

fn send_worker(app: &tauri::AppHandle, cmd: WorkerCommand) {
    let state = app.state::<AppState>();
    if let Ok(tx_guard) = state.worker_tx.lock()
        && let Some(tx) = tx_guard.as_ref()
    {
        let _ = tx.try_send(cmd);
    }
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
                    let ptt = state.ptt_binding.lock().ok().map(|b| *b);
                    let undo = state.undo_shortcut.lock().ok().map(|s| *s);
                    let cancel = state.cancel_shortcut.lock().ok().map(|s| *s);
                    if let Some(hotkey::PttKey::Combo(ptt)) = ptt
                        && &ptt == shortcut
                    {
                        match event.state {
                            ShortcutState::Pressed => {
                                let _ = tx.try_send(WorkerCommand::StartRecording);
                            }
                            ShortcutState::Released => {
                                let _ = tx.try_send(WorkerCommand::StopAndTranscribe);
                            }
                        }
                    } else if cancel.as_ref() == Some(shortcut)
                        && event.state == ShortcutState::Pressed
                    {
                        let _ = tx.try_send(WorkerCommand::Cancel);
                    } else if undo.as_ref() == Some(shortcut)
                        && event.state == ShortcutState::Pressed
                    {
                        let _ = tx.try_send(WorkerCommand::UndoLast);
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
            commands::list_input_devices,
            commands::clear_history,
            commands::quit_app,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let models_dir = resolve_models_dir(&handle);
            // Test hook: use a throwaway settings file so E2E runs are not affected by the
            // user's saved word bank / hotkey / model choices.
            let settings_path = match std::env::var("HINGLISH_TEST_SETTINGS") {
                Ok(p) if !p.trim().is_empty() => PathBuf::from(p),
                _ => handle.path().app_data_dir()?.join("settings.json"),
            };
            let mut settings = settings::load_settings(&settings_path);
            // Test hook: override the PTT binding without touching the saved settings.
            if let Ok(test_hotkey) = std::env::var("HINGLISH_TEST_HOTKEY")
                && !test_hotkey.trim().is_empty()
            {
                settings.hotkey = test_hotkey.trim().to_string();
            }
            // Test hook: override the word bank for a test run (format: `from=to;from2=to2`).
            if let Ok(spec) = std::env::var("HINGLISH_TEST_WORD_BANK")
                && !spec.trim().is_empty()
            {
                let entries: Vec<hinglish_core::wordbank::WordBankEntry> = spec
                    .split(';')
                    .filter_map(|pair| {
                        let (from, to) = pair.split_once('=')?;
                        let from = from.trim();
                        if from.is_empty() {
                            return None;
                        }
                        Some(hinglish_core::wordbank::WordBankEntry {
                            from: from.to_string(),
                            to: to.trim().to_string(),
                        })
                    })
                    .collect();
                if !entries.is_empty() {
                    settings.word_bank = entries;
                }
            }
            let settings = settings.validate();
            let ptt_binding = hotkey::parse_hotkey(&settings.hotkey).unwrap_or_else(|_| {
                hotkey::parse_hotkey(state::DEFAULT_HOTKEY).expect("default hotkey must parse")
            });
            let undo: Shortcut = settings.undo_hotkey.parse().unwrap_or_else(|_| {
                state::DEFAULT_UNDO_HOTKEY
                    .parse()
                    .expect("default undo hotkey must parse")
            });
            let cancel: Shortcut = settings.cancel_hotkey.parse().unwrap_or_else(|_| {
                state::DEFAULT_CANCEL_HOTKEY
                    .parse()
                    .expect("default cancel hotkey must parse")
            });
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
                ptt_binding: Mutex::new(ptt_binding),
                undo_shortcut: Mutex::new(undo),
                cancel_shortcut: Mutex::new(cancel),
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
                .tooltip("कaho — Hinglish Voice Typing")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "settings" => {
                        if let Some(w) = app.get_webview_window("settings") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "quit" => {
                        clear_history(app);
                        app.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;

            // Register global shortcuts: PTT combo (if the binding is a combo) + undo/cancel
            // chords. Single-key PTT bindings are watched by the polling thread instead.
            let gs = app.global_shortcut();
            if let hotkey::PttKey::Combo(shortcut) = ptt_binding
                && let Err(e) = gs.register(shortcut)
            {
                eprintln!("failed to register PTT shortcut `{}`: {e}", settings.hotkey);
            }
            if let Err(e) = gs.register(cancel) {
                eprintln!(
                    "failed to register cancel shortcut `{}`: {e}",
                    settings.cancel_hotkey
                );
            }
            if let Err(e) = gs.register(undo) {
                eprintln!(
                    "failed to register undo shortcut `{}`: {e}",
                    settings.undo_hotkey
                );
            }

            // Pill: click-through, fully transparent webview background (otherwise Windows
            // paints a grey rectangle around the rounded pill) and bottom-centre of the primary
            // monitor, just above the taskbar, so the "Starting mic…" -> "Listening…" state is
            // actually visible.
            if let Some(pill) = app.get_webview_window("pill") {
                let _ = pill.set_background_color(Some(tauri::window::Color(0, 0, 0, 0)));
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

            // Watch single-key PTT bindings (e.g. hold Right Ctrl) and start the worker.
            spawn_ptt_poll(handle.clone());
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
