//! Text injection: direct typing via enigo (primary) and clipboard paste (fallback).
//!
//! Safety checks before any injection:
//! - foreground process blocklist (password managers, banking apps, …),
//! - UIPI pre-check: refuse when the foreground window has a higher integrity level,
//! - wait (bounded) until Ctrl/Alt/Shift/Win are physically released.

use std::time::{Duration, Instant};

use enigo::{Direction, Enigo, Key, Keyboard, Settings as EnigoSettings};

use crate::foreground;

#[derive(Debug)]
pub enum InjectError {
    Empty,
    Blocked(String),
    Elevated,
    ModifiersStuck,
    /// The foreground window belongs to this app (settings/pill); never type into ourselves.
    OwnWindow,
    /// Test-only guard (`HINGLISH_TEST_TARGET_EXE`): the foreground app is not the expected
    /// E2E target, so injection is refused instead of typing into an unrelated window.
    TestTargetMismatch(String),
    Enigo(String),
}

impl InjectError {
    /// Short message suitable for the pill.
    pub fn user_message(&self) -> String {
        match self {
            InjectError::Empty => "Nothing to type".to_string(),
            InjectError::Blocked(exe) => format!("Blocked app: {exe}"),
            InjectError::Elevated => "Cannot type into an elevated window".to_string(),
            InjectError::ModifiersStuck => "Release Ctrl/Alt and try again".to_string(),
            InjectError::OwnWindow => "Refusing to type into the app's own window".to_string(),
            InjectError::TestTargetMismatch(exe) => format!("Test target mismatch: {exe}"),
            InjectError::Enigo(e) => format!("Typing failed: {e}"),
        }
    }
}

/// Inject already-sanitised text into the foreground window.
pub fn inject(text: &str, mode: &str, blocklist: &[String]) -> Result<(), InjectError> {
    if text.is_empty() {
        return Err(InjectError::Empty);
    }

    // 1. Foreground process blocklist + UIPI pre-check.
    let fg = foreground::foreground_info();
    if let Some(info) = &fg {
        // Never type into our own settings/pill window (would toggle checkboxes/dropdowns).
        if info.pid == std::process::id() {
            return Err(InjectError::OwnWindow);
        }
        // Test-only guard: refuse to type unless the expected E2E target is in front.
        if let Ok(expected) = std::env::var("HINGLISH_TEST_TARGET_EXE")
            && !expected.trim().is_empty()
            && !info.exe_name.eq_ignore_ascii_case(expected.trim())
        {
            return Err(InjectError::TestTargetMismatch(info.exe_name.clone()));
        }
        let exe = info.exe_name.to_lowercase();
        if !exe.is_empty()
            && blocklist
                .iter()
                .any(|b| !b.is_empty() && exe.contains(&b.to_lowercase()))
        {
            return Err(InjectError::Blocked(info.exe_name.clone()));
        }
        if let (Some(target), Some(current)) = (info.integrity, foreground::current_integrity())
            && target > current
        {
            return Err(InjectError::Elevated);
        }
    }

    // 2. Wait for modifiers to be released (the PTT key may still be physically down).
    let started = Instant::now();
    while foreground::modifiers_down() && started.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(15));
    }
    if foreground::modifiers_down() {
        return Err(InjectError::ModifiersStuck);
    }
    crate::debug::log(&format!(
        "inject: modifiers released after {} ms",
        started.elapsed().as_millis()
    ));

    // 3. Paste mode uses the clipboard.
    if mode == "paste" {
        let mut enigo =
            Enigo::new(&EnigoSettings::default()).map_err(|e| InjectError::Enigo(e.to_string()))?;
        return paste_via_clipboard(&mut enigo, text);
    }

    // 4. Windows 11 Notepad (WinUI / RichEditD2DPT) corrupts rapid KEYEVENTF_UNICODE
    // SendInput: characters repeat and the rest turn into '?'. Sending WM_CHAR directly to
    // its focused editor is instant and reliable. Other apps keep using SendInput.
    #[cfg(windows)]
    if fg
        .as_ref()
        .is_some_and(|f| f.exe_name.eq_ignore_ascii_case("notepad.exe"))
        && type_via_wm_char(text)?
    {
        crate::debug::log("inject: used WM_CHAR (Notepad)");
        return Ok(());
    }

    // 5. Direct typing via SendInput in small chunks.
    let mut enigo =
        Enigo::new(&EnigoSettings::default()).map_err(|e| InjectError::Enigo(e.to_string()))?;
    type_in_chunks(&mut enigo, text)
}

/// Send text directly to the focused edit control with `WM_CHAR`. Returns `Ok(false)` if the
/// focused control is not a RichEdit/Edit control, in which case the caller falls back to
/// SendInput.
#[cfg(windows)]
fn type_via_wm_char(text: &str) -> Result<bool, InjectError> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
        GUITHREADINFO, SendMessageW, WM_CHAR,
    };

    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return Ok(false);
        }
        let mut pid = 0u32;
        let tid = GetWindowThreadProcessId(fg, &mut pid);
        if tid == 0 {
            return Ok(false);
        }
        let mut gti: GUITHREADINFO = std::mem::zeroed();
        gti.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(tid, &mut gti) == 0 || gti.hwndFocus.is_null() {
            return Ok(false);
        }
        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(gti.hwndFocus, class_buf.as_mut_ptr(), class_buf.len() as i32);
        if len <= 0 {
            return Ok(false);
        }
        let class = String::from_utf16_lossy(&class_buf[..len as usize]);
        if class != "Edit" && !class.starts_with("RichEdit") {
            return Ok(false);
        }
        for unit in text.encode_utf16() {
            SendMessageW(gti.hwndFocus, WM_CHAR, unit as usize, 1);
        }
        Ok(true)
    }
}

/// Type text in small chunks with a short pause between them. Sending hundreds of Unicode
/// events in one `SendInput` call can overwhelm slower apps (Word, terminals, remote desktops)
/// and drop or reorder characters. Before each chunk we also re-check that no modifier key
/// became held, so a stray Ctrl/Alt cannot turn the rest of the text into shortcuts.
fn type_in_chunks(enigo: &mut Enigo, text: &str) -> Result<(), InjectError> {
    const CHUNK_CHARS: usize = 24;
    let chars: Vec<char> = text.chars().collect();
    for chunk in chars.chunks(CHUNK_CHARS) {
        if foreground::modifiers_down() {
            return Err(InjectError::ModifiersStuck);
        }
        let piece: String = chunk.iter().collect();
        enigo
            .text(&piece)
            .map_err(|e| InjectError::Enigo(e.to_string()))?;
        std::thread::sleep(Duration::from_millis(6));
    }
    Ok(())
}

/// Clipboard fallback: back up the text clipboard, paste, then restore the previous text.
///
/// TODO(security): on Windows use raw Win32 clipboard calls with the
/// `ExcludeClipboardContentFromMonitorProcessing` / `CanIncludeInClipboardHistory=0` /
/// `CanUploadToCloudClipboard=0` formats and restore only when `GetClipboardSequenceNumber`
/// is unchanged (plan.md §9.5). This basic version is only for the fallback path.
fn paste_via_clipboard(enigo: &mut Enigo, text: &str) -> Result<(), InjectError> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| InjectError::Enigo(e.to_string()))?;
    let previous = clipboard.get_text().ok();
    clipboard
        .set_text(text.to_string())
        .map_err(|e| InjectError::Enigo(e.to_string()))?;
    std::thread::sleep(Duration::from_millis(80));

    #[cfg(target_os = "macos")]
    let modifier = Key::Meta;
    #[cfg(not(target_os = "macos"))]
    let modifier = Key::Control;

    enigo
        .key(modifier, Direction::Press)
        .map_err(|e| InjectError::Enigo(e.to_string()))?;
    let v = enigo
        .key(Key::Unicode('v'), Direction::Click)
        .map_err(|e| InjectError::Enigo(e.to_string()));
    let release = enigo
        .key(modifier, Direction::Release)
        .map_err(|e| InjectError::Enigo(e.to_string()));
    v?;
    release?;

    std::thread::sleep(Duration::from_millis(250));
    if let Some(prev) = previous {
        let _ = clipboard.set_text(prev);
    }
    Ok(())
}
