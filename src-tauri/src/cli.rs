//! Local CLI control channel for desktop keybindings:
//! `hinglish-voice-agent dictation start|stop|toggle|cancel`.
//!
//! This is the portable fallback for Wayland desktops without a GlobalShortcuts portal (Sway,
//! Hyprland, GNOME 46 and older) and also works on X11. The running app listens on an
//! owner-only Unix socket in `$XDG_RUNTIME_DIR` (or the temp directory).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

use tauri::AppHandle;

use crate::state::WorkerCommand;

pub fn socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir).join("kaho.sock");
    }
    std::env::temp_dir().join("kaho.sock")
}

/// Handle a CLI invocation before starting the GUI. Returns `Some(exit_code)` when this process
/// was a CLI command, or `None` to start the app normally.
pub fn try_run_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("dictation") {
        return None;
    }
    let Some(sub) = args.get(1).map(String::as_str) else {
        eprintln!("usage: hinglish-voice-agent dictation <start|stop|toggle|cancel>");
        return Some(2);
    };
    if !matches!(sub, "start" | "stop" | "toggle" | "cancel") {
        eprintln!("unknown dictation command `{sub}` (expected start, stop, toggle or cancel)");
        return Some(2);
    }
    match send_command(&format!("dictation {sub}")) {
        Ok(response) => {
            println!("{response}");
            Some(0)
        }
        Err(e) => {
            eprintln!("kaho: {e}");
            Some(1)
        }
    }
}

fn send_command(cmd: &str) -> Result<String, String> {
    let path = socket_path();
    let mut stream =
        UnixStream::connect(&path).map_err(|e| format!("Kaho is not running ({e})"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    stream
        .write_all(cmd.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.write_all(b"\n").map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    let line = line.trim().to_string();
    if line.is_empty() {
        Err("no response from Kaho".to_string())
    } else {
        Ok(line)
    }
}

/// Start the local control socket listener (called once from app setup).
pub fn start_listener(app: AppHandle) {
    let path = socket_path();
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => {
            crate::debug::log(&format!("cli socket bind failed ({}): {e}", path.display()));
            return;
        }
    };
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    crate::debug::log(&format!("cli socket listening at {}", path.display()));
    let _ = std::thread::Builder::new()
        .name("cli-listener".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                let mut reader = match stream.try_clone() {
                    Ok(clone) => BufReader::new(clone),
                    Err(_) => continue,
                };
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let response = match line.trim() {
                    "dictation start" => {
                        crate::send_worker(&app, WorkerCommand::StartRecording);
                        "ok"
                    }
                    "dictation stop" => {
                        crate::send_worker(&app, WorkerCommand::StopAndTranscribe);
                        "ok"
                    }
                    "dictation toggle" => {
                        crate::send_worker(&app, WorkerCommand::ToggleRecording);
                        "ok"
                    }
                    "dictation cancel" => {
                        crate::send_worker(&app, WorkerCommand::Cancel);
                        "ok"
                    }
                    _ => "unknown command",
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(b"\n");
            }
        });
}

/// Remove the socket file on graceful quit.
pub fn remove_socket() {
    let _ = std::fs::remove_file(socket_path());
}
