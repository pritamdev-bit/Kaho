//! Dictation worker thread: owns the Whisper engine, recorder, converter and history.
//!
//! The global-shortcut handler only sends commands over a bounded channel; all blocking work
//! (recording, VAD, inference, conversion, injection) happens here.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use hinglish_core::audio::{AudioError, RecordedAudio, Recorder};
use hinglish_core::format;
use hinglish_core::models;
use hinglish_core::sanitize;
use hinglish_core::stt::{SttConfig, SttEngine, VadConfig};
use hinglish_core::transliterate::{Converter, OutputMode};
use hinglish_core::wordbank;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::foreground;
use crate::injector;
use crate::state::{AppState, PillStatus, Settings, WorkerCommand};

#[derive(Clone, Serialize)]
struct DictationResult {
    raw: String,
    converted: String,
    #[serde(rename = "final")]
    final_text: String,
}

enum SessionEnd {
    Done { reload: bool },
    Exit,
}

/// How long an idle microphone stream is kept open before it is released. Keeping it open
/// between dictations avoids the ~1 s Bluetooth/WASAPI startup latency on every press, while
/// still releasing the device (and the headset's call mode) after a couple of minutes.
const WARM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

struct WarmMic {
    rec: Recorder,
    idle_since: Instant,
}

/// Open a recorder for the configured input device, falling back to the system default when the
/// selected device is missing.
fn open_recorder(settings: &Settings, paused: bool) -> Result<Recorder, AudioError> {
    let max_seconds = settings.max_seconds as f32;
    let device = settings.input_device.trim();
    let device = if device.is_empty() {
        None
    } else {
        Some(device)
    };
    let try_open = |device: Option<&str>| {
        if paused {
            Recorder::open_paused(device, max_seconds)
        } else {
            Recorder::start(device, max_seconds)
        }
    };
    match try_open(device) {
        Ok(rec) => {
            crate::debug::log(&format!("input device opened: {}", rec.device_name()));
            Ok(rec)
        }
        Err(AudioError::DeviceNotFound(name)) => {
            crate::debug::log(&format!(
                "input device `{name}` not found; falling back to the system default"
            ));
            let rec = try_open(None)?;
            crate::debug::log(&format!(
                "input device opened (system default fallback): {}",
                rec.device_name()
            ));
            Ok(rec)
        }
        Err(e) => Err(e),
    }
}

/// Open the microphone stream ahead of time and wait until it is actually delivering audio.
/// Returns `None` if the device cannot be opened or delivers no samples.
fn open_warm_mic(settings: &Settings) -> Option<WarmMic> {
    let started = Instant::now();
    let rec = match open_recorder(settings, true) {
        Ok(r) => r,
        Err(e) => {
            crate::debug::log(&format!("warm mic open error: {e}"));
            return None;
        }
    };
    // Start capturing briefly to confirm the stream is live (Bluetooth can take ~1-1.5 s),
    // then pause and discard the test audio.
    rec.begin();
    let wait_started = Instant::now();
    while rec.captured_seconds() <= 0.0 && wait_started.elapsed() < Duration::from_millis(2500) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let captured = rec.captured_seconds();
    rec.pause();
    if captured <= 0.0 {
        crate::debug::log("warm mic open: no audio samples within 2.5 s");
        return None;
    }
    crate::debug::log(&format!(
        "warm mic ready after {} ms (captured={:.2}s, device={})",
        started.elapsed().as_millis(),
        captured,
        rec.device_name()
    ));
    Some(WarmMic {
        rec,
        idle_since: Instant::now(),
    })
}

pub fn spawn(
    app: AppHandle,
    rx: Receiver<WorkerCommand>,
    models_dir: PathBuf,
    initial: Settings,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("dictation-worker".into())
        .spawn(move || worker_main(app, rx, models_dir, initial))
        .ok()
}

fn is_exiting(app: &AppHandle) -> bool {
    app.state::<AppState>()
        .exit_requested
        .load(Ordering::SeqCst)
}

/// Clear the per-session flags (toggle state and pending cancel) once a session has ended.
fn reset_session_flags(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.toggle_active.store(false, Ordering::SeqCst);
    state.cancel_requested.store(false, Ordering::SeqCst);
}

fn worker_main(
    app: AppHandle,
    rx: Receiver<WorkerCommand>,
    models_dir: PathBuf,
    mut settings: Settings,
) {
    let converter = Converter::new();
    let mut engine: Option<SttEngine> = None;
    let mut warm: Option<WarmMic> = None;
    // Test hook: when set, "recording" uses this WAV instead of the microphone. Used by
    // scripts/e2e-test.ps1 to exercise the full hotkey -> worker -> inject path automatically.
    let test_wav = std::env::var_os("HINGLISH_TEST_WAV").map(PathBuf::from);
    load_and_warm(&app, &settings, &models_dir, &mut engine);
    if test_wav.is_none() && engine.is_some() && !is_exiting(&app) {
        warm = open_warm_mic(&settings);
    }

    loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(WorkerCommand::StartRecording) | Ok(WorkerCommand::ToggleRecording) => {
                if is_exiting(&app) {
                    break;
                }
                match record_session(
                    &app,
                    &rx,
                    &mut settings,
                    &mut engine,
                    &converter,
                    &models_dir,
                    test_wav.as_deref(),
                    &mut warm,
                ) {
                    SessionEnd::Done { reload } => {
                        // Drop any Start/Stop/Cancel commands that arrived while we were busy
                        // transcribing or injecting, so a press during that window cannot start
                        // a stale recording. Settings reloads are still applied.
                        let mut reload = reload;
                        let mut input_changed = false;
                        while let Ok(cmd) = rx.try_recv() {
                            if let WorkerCommand::ReloadSettings(new_settings) = cmd {
                                let new_settings = *new_settings;
                                if engine_affecting_changed(&settings, &new_settings)
                                    || (engine.is_none()
                                        && model_installed(&new_settings, &models_dir))
                                {
                                    reload = true;
                                }
                                if settings.input_device != new_settings.input_device {
                                    input_changed = true;
                                    warm = None;
                                }
                                if settings.max_seconds != new_settings.max_seconds {
                                    warm = None;
                                }
                                settings = new_settings;
                            }
                        }
                        reset_session_flags(&app);
                        if is_exiting(&app) {
                            break;
                        }
                        if reload {
                            load_and_warm(&app, &settings, &models_dir, &mut engine);
                        }
                        if input_changed && test_wav.is_none() && engine.is_some() {
                            warm = open_warm_mic(&settings);
                        }
                    }
                    SessionEnd::Exit => break,
                }
            }
            Ok(WorkerCommand::ReloadSettings(new_settings)) => {
                let new_settings = *new_settings;
                let input_changed = settings.input_device != new_settings.input_device;
                if settings.max_seconds != new_settings.max_seconds || input_changed {
                    // Close the old capture stream before opening the new device.
                    warm = None;
                }
                let needs_reload = engine_affecting_changed(&settings, &new_settings)
                    || (engine.is_none() && model_installed(&new_settings, &models_dir));
                settings = new_settings;
                if needs_reload && !is_exiting(&app) {
                    load_and_warm(&app, &settings, &models_dir, &mut engine);
                }
                if input_changed && test_wav.is_none() && engine.is_some() && !is_exiting(&app) {
                    // Apply the new microphone immediately so the next dictation uses it and
                    // the debug log shows the device that was actually opened.
                    warm = open_warm_mic(&settings);
                }
            }
            Ok(WorkerCommand::UndoLast) => {
                if !is_exiting(&app) {
                    undo_last(&app);
                }
            }
            Ok(WorkerCommand::StopAndTranscribe) | Ok(WorkerCommand::Cancel) => {}
            Ok(WorkerCommand::Shutdown) => break,
            Err(RecvTimeoutError::Timeout) => {
                clear_history_if_focus_changed(&app);
                if let Some(w) = &warm
                    && w.idle_since.elapsed() >= WARM_IDLE_TIMEOUT
                {
                    crate::debug::log("warm mic closed after idle");
                    warm = None;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    // Quit path cleanup: stop capture, drop engine state then context, zeroize history.
    reset_session_flags(&app);
    drop(warm);
    drop(engine);
    crate::clear_history(&app);
    crate::debug::log("worker stopped");
}

fn engine_affecting_changed(a: &Settings, b: &Settings) -> bool {
    a.model != b.model
        || a.language != b.language
        || a.vad != b.vad
        || a.vad_threshold != b.vad_threshold
}

/// True when the configured model file exists (so a worker without a loaded engine can retry
/// loading, e.g. right after the first-run download finishes).
fn model_installed(settings: &Settings, models_dir: &Path) -> bool {
    models::find_model(&settings.model)
        .is_some_and(|spec| models_dir.join(spec.file_name).is_file())
}

/// Undo the last dictation by sending Backspaces, but only if the same window is still in front
/// and the entry is recent (plan.md §9.8).
fn undo_last(app: &AppHandle) {
    if is_exiting(app) {
        return;
    }
    let fg = foreground::foreground_info();
    let current_window = fg.as_ref().map(|f| f.window);
    let count = {
        let state = app.state::<AppState>();
        let Ok(mut history) = state.history.lock() else {
            return;
        };
        history.take_undo_count(current_window, Duration::from_secs(60))
    };
    let Some(count) = count else {
        crate::debug::log("undo: nothing to undo in this window");
        set_status(app, "Error", "Nothing to undo here", true);
        show_pill(app);
        emit_pill(app, "error", "Nothing to undo here", 0.0);
        hide_pill_later(app);
        return;
    };

    // The undo chord (Ctrl+Alt+Z) may still be held; wait for modifiers to be released so the
    // Backspaces are not turned into Ctrl+Backspace / Alt+Backspace.
    let started = Instant::now();
    while foreground::modifiers_down() && started.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(15));
    }
    if foreground::modifiers_down() {
        set_status(app, "Error", "Release Ctrl/Alt and try again", true);
        show_pill(app);
        emit_pill(app, "error", "Release Ctrl/Alt and try again", 0.0);
        hide_pill_later(app);
        return;
    }

    match injector::send_backspaces(count) {
        Ok(()) => {
            crate::debug::log(&format!("undo: sent {count} backspaces"));
            set_status(app, "Idle", "Undone", true);
            show_pill(app);
            emit_pill(app, "idle", "Undone", 0.0);
            hide_pill_later(app);
        }
        Err(e) => {
            let msg = e.user_message();
            crate::debug::log(&format!("undo error: {msg}"));
            set_status(app, "Error", &msg, true);
            show_pill(app);
            emit_pill(app, "error", "Undo failed", 0.0);
            hide_pill_later(app);
        }
    }
}

/// Clear the last-dictation buffer when the foreground window changes, so the text is not kept
/// in memory longer than needed (plan.md §9.8).
fn clear_history_if_focus_changed(app: &AppHandle) {
    let current = foreground::foreground_info().map(|f| f.window);
    let state = app.state::<AppState>();
    let Ok(mut history) = state.history.lock() else {
        return;
    };
    let Some(entry) = history.last() else {
        return;
    };
    if entry.window().is_some() && entry.window() != current {
        history.clear();
        crate::debug::log("history cleared on focus change");
    }
}

fn load_and_warm(
    app: &AppHandle,
    settings: &Settings,
    models_dir: &Path,
    engine: &mut Option<SttEngine>,
) {
    // Drop the old engine first so peak memory is not old + new.
    *engine = None;
    {
        let app_state = app.state::<AppState>();
        if let Ok(mut s) = app_state.status.lock() {
            s.model = settings.model.clone();
            s.model_path = models::find_model(&settings.model)
                .map(|m| models_dir.join(m.file_name).display().to_string())
                .unwrap_or_default();
        }
    }
    set_status(app, "LoadingModel", "Loading model…", false);
    crate::debug::log(&format!("load_and_warm start model={}", settings.model));
    match load_engine(settings, models_dir) {
        Ok(mut e) => {
            let _ = e.warm_up();
            *engine = Some(e);
            set_status(app, "Idle", "Ready", true);
            crate::debug::log("load_and_warm done");
        }
        Err(e) => {
            crate::debug::log(&format!("load_and_warm error: {e}"));
            set_status(app, "Error", &e, false);
        }
    }
}

fn load_engine(settings: &Settings, models_dir: &Path) -> Result<SttEngine, String> {
    let spec = models::find_model(&settings.model)
        .ok_or_else(|| format!("unknown model `{}`", settings.model))?;
    let path = models_dir.join(spec.file_name);
    if !path.is_file() {
        return Err(format!(
            "model `{}` is not downloaded ({})",
            spec.id,
            path.display()
        ));
    }
    // Verify the pinned SHA-256 again before loading (defence in depth).
    models::verify_file(&path, spec).map_err(|e| format!("model verification failed: {e}"))?;
    let mut config = SttConfig::new(&path);
    config.language = settings.language.clone();
    config.flash_attn = true;
    config.n_threads = Some(8);
    if settings.vad
        && let Some(vad_spec) = models::find_model("silero-v6.2.0")
    {
        // The Silero VAD model is tiny (~885 KB) and is required for the silence gate. Download
        // it automatically on first use (SHA-256 verified) instead of silently running without
        // VAD, which makes Whisper hallucinate "nan"/"ja ja ja" on silence. A short timeout keeps
        // startup responsive when offline; the post-decode guards still apply without VAD.
        let vad_path = match models::download_model_with_timeout(
            vad_spec,
            models_dir,
            Duration::from_secs(15),
            |_, _| {},
        ) {
            Ok(path) => Some(path),
            Err(e) => {
                crate::debug::log(&format!("VAD model unavailable: {e}"));
                None
            }
        };
        if let Some(vad_path) = vad_path {
            let mut vad = VadConfig::new(vad_path);
            vad.threshold = settings.vad_threshold;
            config.vad = Some(vad);
        }
    }
    SttEngine::new(config).map_err(|e| e.to_string())
}

#[allow(clippy::too_many_arguments)]
fn record_session(
    app: &AppHandle,
    rx: &Receiver<WorkerCommand>,
    settings: &mut Settings,
    engine: &mut Option<SttEngine>,
    converter: &Converter,
    models_dir: &Path,
    test_wav: Option<&Path>,
    warm: &mut Option<WarmMic>,
) -> SessionEnd {
    if is_exiting(app) {
        return SessionEnd::Exit;
    }
    if engine.is_none() {
        load_and_warm(app, settings, models_dir, engine);
        if engine.is_none() {
            emit_pill(app, "error", "Model not ready", 0.0);
            show_pill(app);
            hide_pill_later(app);
            return SessionEnd::Done { reload: false };
        }
    }

    // The cancel chord is registered only for the duration of this recording/transcribing
    // session; dropping the guard unregisters it on every exit path.
    let _cancel_guard = crate::CancelGuard::activate(app);
    let state = app.state::<AppState>();
    state.cancel_requested.store(false, Ordering::SeqCst);

    // Test hook: use a WAV file instead of the microphone (see scripts/e2e-test.ps1).
    if let Some(path) = test_wav {
        crate::debug::log(&format!(
            "record_session (test wav) start: {}",
            path.display()
        ));
        show_pill(app);
        emit_pill(app, "recording", "Listening…", 0.0);
        set_status(app, "Recording", "Listening…", engine.is_some());
        let started = Instant::now();
        loop {
            let cmd = match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => {
                    if state.cancel_requested.swap(false, Ordering::SeqCst) {
                        Some(WorkerCommand::Cancel)
                    } else if is_exiting(app) {
                        return SessionEnd::Exit;
                    } else if started.elapsed() >= Duration::from_secs(settings.max_seconds as u64)
                    {
                        // Simulate a missed release: stop at the configured maximum length.
                        Some(WorkerCommand::StopAndTranscribe)
                    } else {
                        None
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return SessionEnd::Exit,
            };
            match cmd {
                Some(WorkerCommand::StopAndTranscribe) | Some(WorkerCommand::ToggleRecording) => {
                    match hinglish_core::audio::read_wav_16k_mono(path) {
                        Ok(samples) => {
                            let duration_s = samples.len() as f64 / 16_000.0;
                            let audio = RecordedAudio {
                                samples,
                                device_name: "test-wav".to_string(),
                                device_rate: 16_000,
                                device_channels: 1,
                                duration_s,
                            };
                            transcribe_and_inject(app, engine, converter, settings, audio);
                        }
                        Err(e) => {
                            set_status(
                                app,
                                "Error",
                                &format!("Test WAV error: {e}"),
                                engine.is_some(),
                            );
                            emit_pill(app, "error", "Test WAV error", 0.0);
                            hide_pill_later(app);
                        }
                    }
                    break;
                }
                Some(WorkerCommand::Cancel) => {
                    state.cancel_requested.store(false, Ordering::SeqCst);
                    crate::debug::log("recording cancelled (test wav)");
                    set_status(app, "Idle", "Cancelled", engine.is_some());
                    emit_pill(app, "idle", "Cancelled", 0.0);
                    hide_pill_later(app);
                    break;
                }
                Some(WorkerCommand::ReloadSettings(new_settings)) => {
                    *settings = *new_settings;
                }
                Some(WorkerCommand::Shutdown) => return SessionEnd::Exit,
                Some(WorkerCommand::StartRecording) | Some(WorkerCommand::UndoLast) | None => {}
            }
        }
        return SessionEnd::Done { reload: false };
    }

    // Prefer the already-open ("warm") stream: it has no startup latency. If it is missing,
    // stale or dead (Bluetooth sleep/disconnect), open a fresh stream and wait for the first
    // callback before telling the user we are listening.
    let (rec, warm_start) = match warm.take() {
        Some(w) if w.rec.is_alive() => {
            crate::debug::log("record_session (mic warm) start");
            w.rec.begin();
            (w.rec, true)
        }
        Some(w) => {
            crate::debug::log("warm mic stale; reopening");
            drop(w);
            match open_fresh_mic(app, settings, engine) {
                Some(r) => (r, false),
                None => return SessionEnd::Done { reload: false },
            }
        }
        None => match open_fresh_mic(app, settings, engine) {
            Some(r) => (r, false),
            None => return SessionEnd::Done { reload: false },
        },
    };

    show_pill(app);
    if warm_start {
        emit_pill(app, "recording", "Listening…", 0.0);
        set_status(app, "Recording", "Listening…", engine.is_some());
    } else {
        // Show the pill immediately, but only switch to "Listening…" once the audio stream
        // is actually delivering samples. Opening a Bluetooth/WASAPI input can take ~0.5-1.5 s;
        // if we showed "Listening…" before the first callback, the user would start speaking
        // and the first word(s) would be lost.
        emit_pill(app, "recording", "Starting mic…", 0.0);
        set_status(app, "Recording", "Starting mic…", engine.is_some());
        let mic_started = Instant::now();
        while rec.captured_seconds() <= 0.0 && mic_started.elapsed() < Duration::from_millis(2500) {
            std::thread::sleep(Duration::from_millis(10));
        }
        crate::debug::log(&format!(
            "mic ready after {} ms (captured={:.2}s)",
            mic_started.elapsed().as_millis(),
            rec.captured_seconds()
        ));
        emit_pill(app, "recording", "Listening…", 0.0);
        set_status(app, "Recording", "Listening…", engine.is_some());
    }

    let mut rec = Some(rec);
    let mut reload_after = false;
    let mut warm_invalid = false;
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(WorkerCommand::StopAndTranscribe) | Ok(WorkerCommand::ToggleRecording) => {
                if let Some(r) = rec.take() {
                    // Short hangover after the key release so the last syllable is not clipped
                    // (plan review §3: 200-300 ms; VAD trims any trailing silence).
                    std::thread::sleep(Duration::from_millis(250));
                    finish_recording(app, r, engine, converter, settings, warm);
                }
                break;
            }
            Ok(WorkerCommand::Cancel) => {
                state.cancel_requested.store(false, Ordering::SeqCst);
                if let Some(r) = rec.take() {
                    r.pause();
                    *warm = Some(WarmMic {
                        rec: r,
                        idle_since: Instant::now(),
                    });
                }
                crate::debug::log("recording cancelled");
                set_status(app, "Idle", "Cancelled", engine.is_some());
                emit_pill(app, "idle", "Cancelled", 0.0);
                hide_pill_later(app);
                break;
            }
            Ok(WorkerCommand::Shutdown) => {
                // Returning drops `rec` (closing the capture stream); the worker loop then drops
                // the warm microphone and engine.
                return SessionEnd::Exit;
            }
            Ok(WorkerCommand::ReloadSettings(new_settings)) => {
                let new_settings = *new_settings;
                if engine_affecting_changed(settings, &new_settings) {
                    reload_after = true;
                }
                if settings.max_seconds != new_settings.max_seconds
                    || settings.input_device != new_settings.input_device
                {
                    warm_invalid = true;
                }
                *settings = new_settings;
            }
            Ok(WorkerCommand::StartRecording) | Ok(WorkerCommand::UndoLast) => {}
            Err(RecvTimeoutError::Timeout) => {
                if state.cancel_requested.swap(false, Ordering::SeqCst) {
                    if let Some(r) = rec.take() {
                        r.pause();
                        *warm = Some(WarmMic {
                            rec: r,
                            idle_since: Instant::now(),
                        });
                    }
                    crate::debug::log("recording cancelled");
                    set_status(app, "Idle", "Cancelled", engine.is_some());
                    emit_pill(app, "idle", "Cancelled", 0.0);
                    hide_pill_later(app);
                    break;
                }
                if is_exiting(app) {
                    return SessionEnd::Exit;
                }
                if let Some(r) = &rec {
                    let level = r.level();
                    emit_pill(app, "recording", "Listening…", level);
                    if r.captured_seconds() >= settings.max_seconds as f32
                        && let Some(r) = rec.take()
                    {
                        finish_recording(app, r, engine, converter, settings, warm);
                        break;
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => return SessionEnd::Exit,
        }
    }
    if warm_invalid {
        *warm = None;
    }
    SessionEnd::Done {
        reload: reload_after,
    }
}

/// Open a fresh microphone stream and show the error pill if that fails.
fn open_fresh_mic(
    app: &AppHandle,
    settings: &Settings,
    engine: &Option<SttEngine>,
) -> Option<Recorder> {
    crate::debug::log("record_session (mic) start");
    match open_recorder(settings, false) {
        Ok(r) => Some(r),
        Err(e) => {
            crate::debug::log(&format!("recorder error: {e}"));
            set_status(
                app,
                "Error",
                &format!("Microphone error: {e}"),
                engine.is_some(),
            );
            emit_pill(app, "error", "Microphone error", 0.0);
            show_pill(app);
            hide_pill_later(app);
            None
        }
    }
}

fn finish_recording(
    app: &AppHandle,
    rec: Recorder,
    engine: &mut Option<SttEngine>,
    converter: &Converter,
    settings: &Settings,
    warm: &mut Option<WarmMic>,
) {
    match rec.end() {
        Ok(audio) => {
            // Keep the stream open for the next dictation (it is released after the idle
            // timeout in the worker loop).
            *warm = Some(WarmMic {
                rec,
                idle_since: Instant::now(),
            });
            transcribe_and_inject(app, engine, converter, settings, audio);
        }
        Err(e) => {
            crate::debug::log(&format!("recording end error: {e}"));
            set_status(
                app,
                "Error",
                &format!("Recording failed: {e}"),
                engine.is_some(),
            );
            emit_pill(app, "error", "Recording failed", 0.0);
            hide_pill_later(app);
        }
    }
}

fn transcribe_and_inject(
    app: &AppHandle,
    engine: &mut Option<SttEngine>,
    converter: &Converter,
    settings: &Settings,
    audio: RecordedAudio,
) {
    let Some(engine) = engine.as_mut() else {
        emit_pill(app, "error", "Model not ready", 0.0);
        hide_pill_later(app);
        return;
    };

    let audio_rms = hinglish_core::audio::rms(&audio.samples);
    // Near-silence guard: even without VAD, never send digital silence / a very quiet room to
    // Whisper, which hallucinates short text ("nan", "ja ja ja", ...) on silent input.
    if audio_rms < 0.002 {
        crate::debug::log(&format!(
            "silence rejected before transcription: audio={:.2}s rms={:.4}",
            audio.duration_s, audio_rms
        ));
        set_status(app, "Idle", "No speech detected", true);
        emit_pill(app, "idle", "No speech detected", 0.0);
        hide_pill_later(app);
        return;
    }

    emit_pill(app, "transcribing", "Transcribing…", 0.0);
    set_status(app, "Transcribing", "Transcribing…", true);

    let transcript = match engine.transcribe(&audio.samples) {
        Ok(t) => t,
        Err(e) => {
            crate::debug::log(&format!("transcribe error: {e}"));
            set_status(app, "Error", &format!("Transcription failed: {e}"), true);
            emit_pill(app, "error", "Transcription failed", 0.0);
            hide_pill_later(app);
            return;
        }
    };
    if is_exiting(app) {
        crate::debug::log("transcription finished after quit was requested; not injecting");
        return;
    }
    // Cancel can be pressed while the (blocking) transcription runs. The cancel shortcut only
    // sets a flag then; honour it now, before converting/injecting anything.
    if app
        .state::<AppState>()
        .cancel_requested
        .swap(false, Ordering::SeqCst)
    {
        crate::debug::log("transcription cancelled");
        set_status(app, "Idle", "Cancelled", true);
        emit_pill(app, "idle", "Cancelled", 0.0);
        hide_pill_later(app);
        return;
    }
    crate::debug::log(&format!(
        "transcribed: audio={:.2}s rms={:.4} vad={:?} vad_speech_s={:?} no_speech={:.2} token_prob={:.2} raw_chars={} elapsed_ms={:.0}",
        audio.duration_s,
        audio_rms,
        transcript.vad_segments,
        transcript.vad_speech_s,
        transcript.max_no_speech_prob(),
        transcript.min_avg_token_prob(),
        transcript.text.chars().count(),
        transcript.elapsed_ms
    ));
    crate::debug::log_text(&format!("raw: {}", transcript.text));

    if transcript.text.trim().is_empty() {
        set_status(app, "Idle", "No speech detected", true);
        emit_pill(app, "idle", "No speech detected", 0.0);
        hide_pill_later(app);
        return;
    }
    if transcript.is_likely_hallucination(audio_rms) {
        crate::debug::log(&format!(
            "hallucination rejected: raw_chars={} rms={:.4} vad_speech_s={:?} no_speech={:.2} token_prob={:.2}",
            transcript.text.chars().count(),
            audio_rms,
            transcript.vad_speech_s,
            transcript.max_no_speech_prob(),
            transcript.min_avg_token_prob()
        ));
        set_status(app, "Idle", "No speech detected", true);
        emit_pill(app, "idle", "No speech detected", 0.0);
        hide_pill_later(app);
        return;
    }

    let converted = match settings.output_mode.as_str() {
        "devanagari" => converter.convert_with_mode(&transcript.text, OutputMode::Devanagari),
        _ => converter.convert(&transcript.text),
    };
    let sanitized = sanitize::sanitize(&converted);
    // Apply the user's word bank (wrong -> correct), then the output formatting options
    // (punctuation / sentence capitalisation) and a final sanitise.
    let wordbanked = wordbank::apply_word_bank(&sanitized, &settings.word_bank);
    let final_text = format::finalize_text(&wordbanked, settings.capitalize, settings.punctuation);
    crate::debug::log_text(&format!("converted: {converted}"));
    crate::debug::log_text(&format!("final: {final_text}"));
    let _ = app.emit_to(
        "settings",
        "dictation-result",
        DictationResult {
            raw: transcript.text.clone(),
            converted: converted.clone(),
            final_text: final_text.clone(),
        },
    );

    if final_text.is_empty() {
        set_status(app, "Idle", "Nothing to type", true);
        emit_pill(app, "idle", "Nothing to type", 0.0);
        hide_pill_later(app);
        return;
    }

    // The cancel chord is only active while recording/transcribing; unregister it before
    // injecting and honour a cancel that arrived just before injection.
    crate::deactivate_cancel(app);
    if is_exiting(app) {
        return;
    }
    if app
        .state::<AppState>()
        .cancel_requested
        .swap(false, Ordering::SeqCst)
    {
        crate::debug::log("cancel arrived before injection");
        set_status(app, "Idle", "Cancelled", true);
        emit_pill(app, "idle", "Cancelled", 0.0);
        hide_pill_later(app);
        return;
    }

    emit_pill(app, "injecting", "Typing…", 0.0);
    set_status(app, "Injecting", "Typing…", true);

    let fg = foreground::foreground_info();
    crate::debug::log(&format!(
        "injecting: mode={} chars={} fg={:?} title={:?}",
        settings.injection_mode,
        final_text.chars().count(),
        fg.as_ref().map(|f| f.exe_name.as_str()),
        fg.as_ref().map(|f| f.title.as_str())
    ));
    match injector::inject(
        &final_text,
        &settings.injection_mode,
        &settings.blocklist,
        &settings.app_overrides,
        settings.paste_delay_ms as u64,
    ) {
        Ok(()) => {
            crate::debug::log("inject ok");
            if let Ok(mut history) = app.state::<AppState>().history.lock() {
                history.record(&final_text, fg.map(|f| f.window));
            }
            set_status(app, "Idle", "Done", true);
            emit_pill(app, "idle", "Done", 0.0);
        }
        Err(e) => {
            let msg = e.user_message();
            crate::debug::log(&format!("inject error: {msg}"));
            set_status(app, "Error", &msg, true);
            emit_pill(app, "error", &msg, 0.0);
        }
    }
    hide_pill_later(app);
}

fn set_status(app: &AppHandle, state: &str, message: &str, model_ready: bool) {
    let app_state = app.state::<AppState>();
    let snapshot = {
        let Ok(mut s) = app_state.status.lock() else {
            return;
        };
        s.state = state.to_string();
        s.message = message.to_string();
        s.model_ready = model_ready;
        s.clone()
    };
    let _ = app.emit_to("settings", "status-changed", snapshot);
}

fn emit_pill(app: &AppHandle, state: &str, message: &str, level: f32) {
    let _ = app.emit_to(
        "pill",
        "pill-status",
        PillStatus {
            state: state.to_string(),
            message: message.to_string(),
            level,
        },
    );
}

fn show_pill(app: &AppHandle) {
    app.state::<AppState>()
        .pill_generation
        .fetch_add(1, Ordering::SeqCst);
    if let Some(w) = app.get_webview_window("pill") {
        let _ = w.show();
    }
}

fn hide_pill(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("pill") {
        let _ = w.hide();
    }
}

fn hide_pill_later(app: &AppHandle) {
    let generation = app
        .state::<AppState>()
        .pill_generation
        .load(Ordering::SeqCst);
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("pill-hide".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            // Only hide if the pill was not shown again in the meantime.
            if app
                .state::<AppState>()
                .pill_generation
                .load(Ordering::SeqCst)
                == generation
            {
                hide_pill(&app);
            }
        });
}
