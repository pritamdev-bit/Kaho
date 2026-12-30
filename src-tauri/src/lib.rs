#[cfg(target_os = "linux")]
pub mod cli;
mod commands;
mod debug;
mod foreground;
mod hotkey;
mod injector;
mod settings;
mod state;
mod system;
#[cfg(target_os = "linux")]
pub mod wayland;
mod worker;

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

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

/// Start a graceful quit: block new work, clear history, signal the worker, unregister global
/// shortcuts and wait (briefly) for the worker to drop the engine and microphone before exiting.
/// Safe to call from any thread: tray menu handlers run on the main thread, so the blocking
/// shortcut/worker cleanup runs on a short-lived helper thread.
pub(crate) fn quit(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    if state.exit_requested.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::debug::log("quit: requested");
    clear_history(app);
    send_worker(app, WorkerCommand::Shutdown);
    // Drop the sender so the worker's channel disconnects even if the bounded queue was full.
    if let Ok(mut tx) = state.worker_tx.lock() {
        tx.take();
    }
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("quit-cleanup".into())
        .spawn(move || cleanup_and_exit(app));
}

fn cleanup_and_exit(app: tauri::AppHandle) {
    let state = app.state::<AppState>();
    // Unregister every global shortcut (PTT combo, undo, cancel) before exiting. If a cancel
    // chord is still marked active (the worker has not dropped its guard yet), claim it here so
    // it is logged as unregistered exactly once; the worker's guard drop becomes a no-op.
    if let Ok(mut active) = state.active_cancel.lock()
        && let Some(shortcut) = active.take()
    {
        crate::debug::log(&format!("cancel chord {shortcut:?} unregistered"));
    }
    let _ = app.global_shortcut().unregister_all();
    if let Some(pill) = app.get_webview_window("pill") {
        let _ = pill.hide();
    }
    // Wait for the worker to drop the capture stream and Whisper engine (state before context)
    // and zeroize its buffers. If a long transcription is still running, exit anyway after a
    // bounded wait; process teardown releases the remaining memory.
    let handle = state.worker_handle.lock().ok().and_then(|mut h| h.take());
    if let Some(handle) = handle {
        let started = Instant::now();
        while !handle.is_finished() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(15));
        }
        if handle.is_finished() {
            let _ = handle.join();
            crate::debug::log("quit: worker stopped");
        } else {
            crate::debug::log("quit: worker still busy; exiting");
        }
    }
    clear_history(&app);
    #[cfg(target_os = "linux")]
    {
        crate::cli::remove_socket();
        crate::wayland::shutdown();
    }
    crate::debug::log("quit: exiting");
    app.exit(0);
}

/// Registers the cancel chord for the duration of one recording/transcribing session and
/// unregisters it when dropped (every exit path, including errors and cancel).
pub(crate) struct CancelGuard {
    app: tauri::AppHandle,
}

impl CancelGuard {
    pub(crate) fn activate(app: &tauri::AppHandle) -> Self {
        let guard = Self { app: app.clone() };
        let state = app.state::<AppState>();
        if state.exit_requested.load(Ordering::SeqCst) || state.wayland {
            // Wayland has no X11 global shortcut grabs; use `dictation cancel` via CLI instead.
            return guard;
        }
        let already_active = state
            .active_cancel
            .lock()
            .map(|a| a.is_some())
            .unwrap_or(true);
        if already_active {
            return guard;
        }
        let Some(shortcut) = state.cancel_shortcut.lock().ok().map(|s| *s) else {
            return guard;
        };
        let gs = app.global_shortcut();
        if gs.is_registered(shortcut) {
            // Already bound to another action (should be prevented by validation); do not
            // register a duplicate.
            return guard;
        }
        match gs.register(shortcut) {
            Ok(()) => {
                if let Ok(mut active) = state.active_cancel.lock() {
                    *active = Some(shortcut);
                }
                crate::debug::log(&format!("cancel chord {shortcut:?} registered"));
            }
            Err(e) => {
                crate::debug::log(&format!("cancel chord registration failed: {e}"));
            }
        }
        guard
    }
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        deactivate_cancel(&self.app);
    }
}

pub(crate) fn deactivate_cancel(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    let shortcut = state.active_cancel.lock().ok().and_then(|mut a| a.take());
    if let Some(shortcut) = shortcut {
        let _ = app.global_shortcut().unregister(shortcut);
        crate::debug::log(&format!("cancel chord {shortcut:?} unregistered"));
    }
}

/// Handle a push-to-talk press (single key poll or combo Pressed event).
pub(crate) fn ptt_pressed(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    if state.exit_requested.load(Ordering::SeqCst) {
        return;
    }
    if state.ptt_toggle.load(Ordering::SeqCst) {
        let was_active = state.toggle_active.fetch_xor(true, Ordering::SeqCst);
        if was_active {
            crate::debug::log("ptt toggle stop");
            send_worker(app, WorkerCommand::StopAndTranscribe);
        } else {
            crate::debug::log("ptt toggle start");
            send_worker(app, WorkerCommand::StartRecording);
        }
    } else {
        send_worker(app, WorkerCommand::StartRecording);
    }
}

/// Handle a push-to-talk release. Ignored in toggle mode.
pub(crate) fn ptt_released(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    if state.ptt_toggle.load(Ordering::SeqCst) || state.exit_requested.load(Ordering::SeqCst) {
        return;
    }
    send_worker(app, WorkerCommand::StopAndTranscribe);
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
                if app
                    .state::<AppState>()
                    .exit_requested
                    .load(Ordering::SeqCst)
                {
                    break;
                }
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
                    ptt_pressed(&app);
                } else if !down && was_down {
                    if let Some(vk) = vk {
                        crate::debug::log(&format!("ptt single key {vk:#06x} Released"));
                    }
                    ptt_released(&app);
                }
                was_down = down;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });
}

pub(crate) fn send_worker(app: &tauri::AppHandle, cmd: WorkerCommand) {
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
                    // Runs on the platform event thread: only update flags and send to the
                    // worker, never block.
                    crate::debug::log(&format!("shortcut {shortcut:?} {:?}", event.state));
                    let state = app.state::<AppState>();
                    if state.exit_requested.load(Ordering::SeqCst) {
                        return;
                    }
                    let ptt = state.ptt_binding.lock().ok().map(|b| *b);
                    let undo = state.undo_shortcut.lock().ok().map(|s| *s);
                    let cancel = state.cancel_shortcut.lock().ok().map(|s| *s);
                    if let Some(hotkey::PttKey::Combo(ptt)) = ptt
                        && &ptt == shortcut
                    {
                        match event.state {
                            ShortcutState::Pressed => ptt_pressed(app),
                            ShortcutState::Released => ptt_released(app),
                        }
                    } else if cancel.as_ref() == Some(shortcut)
                        && event.state == ShortcutState::Pressed
                    {
                        state.cancel_requested.store(true, Ordering::SeqCst);
                        send_worker(app, WorkerCommand::Cancel);
                    } else if undo.as_ref() == Some(shortcut)
                        && event.state == ShortcutState::Pressed
                    {
                        send_worker(app, WorkerCommand::UndoLast);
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
            commands::set_input_device,
            commands::clear_history,
            commands::quit_app,
            commands::get_platform_info,
            commands::check_system,
            commands::finish_onboarding,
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
            #[cfg(target_os = "linux")]
            let on_wayland = wayland::is_wayland();
            #[cfg(not(target_os = "linux"))]
            let on_wayland = false;
            #[cfg(target_os = "linux")]
            let effective_hotkey = if on_wayland {
                let effective = wayland::effective_hotkey(&settings.hotkey);
                if effective != settings.hotkey {
                    crate::debug::log(&format!(
                        "wayland: hotkey `{}` is modifier-only; using `{effective}`",
                        settings.hotkey
                    ));
                }
                effective
            } else {
                settings.hotkey.clone()
            };
            #[cfg(not(target_os = "linux"))]
            let effective_hotkey = settings.hotkey.clone();
            let ptt_binding = hotkey::parse_hotkey(&effective_hotkey).unwrap_or_else(|_| {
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
                worker_handle: Mutex::new(None),
                ptt_binding: Mutex::new(ptt_binding),
                ptt_toggle: AtomicBool::new(settings.ptt_mode == "toggle"),
                toggle_active: AtomicBool::new(false),
                undo_shortcut: Mutex::new(undo),
                cancel_shortcut: Mutex::new(cancel),
                active_cancel: Mutex::new(None),
                cancel_requested: AtomicBool::new(false),
                exit_requested: AtomicBool::new(false),
                history: Mutex::new(hinglish_core::history::History::new()),
                pill_generation: AtomicU64::new(0),
                models_dir: models_dir.clone(),
                settings_path,
                wayland: on_wayland,
                portal_status: Mutex::new(if on_wayland {
                    "starting…".to_string()
                } else {
                    "n/a".to_string()
                }),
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
                    "quit" => crate::quit(app),
                    _ => {}
                })
                .build(app)?;

            // Register global shortcuts: PTT combo (if the binding is a combo) + undo. Single-key
            // PTT bindings are watched by the polling thread; the cancel chord is only registered
            // while recording/transcribing (see CancelGuard). On Wayland the global-shortcut
            // plugin is X11-only, so the GlobalShortcuts portal / CLI commands are used instead.
            if !on_wayland {
                let gs = app.global_shortcut();
                if let hotkey::PttKey::Combo(shortcut) = ptt_binding
                    && let Err(e) = gs.register(shortcut)
                {
                    eprintln!(
                        "failed to register PTT shortcut `{}`: {e}",
                        effective_hotkey
                    );
                }
                if let Err(e) = gs.register(undo) {
                    eprintln!(
                        "failed to register undo shortcut `{}`: {e}",
                        settings.undo_hotkey
                    );
                }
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

            // Local CLI control socket (`dictation start|stop|toggle|cancel`) for desktop
            // keybindings, especially on Wayland desktops without a GlobalShortcuts portal.
            #[cfg(target_os = "linux")]
            cli::start_listener(handle.clone());

            // Watch single-key PTT bindings on X11/Windows; on Wayland bind the shortcut through
            // the GlobalShortcuts portal (or fall back to the CLI commands).
            #[cfg(target_os = "linux")]
            if on_wayland {
                match wayland::portal_trigger(&effective_hotkey) {
                    Some(trigger) => wayland::start_shortcut_portal(handle.clone(), trigger),
                    None => {
                        crate::debug::log(&format!(
                            "wayland: hotkey `{effective_hotkey}` has no portal trigger; bind `hinglish-voice-agent dictation toggle` in your desktop settings"
                        ));
                        if let Ok(mut slot) = app.state::<AppState>().portal_status.lock() {
                            *slot = "no portal trigger for this hotkey".to_string();
                        }
                    }
                }
            } else {
                spawn_ptt_poll(handle.clone());
            }
            #[cfg(not(target_os = "linux"))]
            spawn_ptt_poll(handle.clone());

            let worker_handle = worker::spawn(handle, rx, models_dir, settings);
            if let Ok(mut slot) = app.state::<AppState>().worker_handle.lock() {
                *slot = worker_handle;
            }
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
