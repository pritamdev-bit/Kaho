//! Text injection: direct typing via enigo (primary) and clipboard paste (fallback).
//!
//! Safety checks before any injection:
//! - foreground process blocklist (password managers, banking apps, …),
//! - UIPI pre-check: refuse when the foreground window has a higher integrity level,
//! - wait (bounded) until Ctrl/Alt/Shift/Win are physically released.

use std::time::{Duration, Instant};

use enigo::{Direction, Enigo, Key, Keyboard, Settings as EnigoSettings};

use crate::foreground;
use crate::state::AppOverride;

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
    Clipboard(String),
    Enigo(String),
    /// Wayland paste failed (e.g. no wtype and the RemoteDesktop portal was denied).
    #[cfg(target_os = "linux")]
    Wayland(String),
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
            InjectError::Clipboard(e) => format!("Clipboard: {e}"),
            InjectError::Enigo(e) => format!("Typing failed: {e}"),
            #[cfg(target_os = "linux")]
            InjectError::Wayland(e) => e.clone(),
        }
    }
}

/// Resolve the injection mode for the foreground app: a matching per-app override wins over the
/// global mode. Matching is case-insensitive on the executable name.
fn effective_mode<'a>(global: &'a str, exe: Option<&str>, overrides: &'a [AppOverride]) -> &'a str {
    if let Some(exe) = exe
        && let Some(o) = overrides.iter().find(|o| o.exe.eq_ignore_ascii_case(exe))
    {
        return o.mode.as_str();
    }
    global
}

/// Inject already-sanitised text into the foreground window.
pub fn inject(
    text: &str,
    mode: &str,
    blocklist: &[String],
    app_overrides: &[AppOverride],
    paste_delay_ms: u64,
) -> Result<(), InjectError> {
    if text.is_empty() {
        return Err(InjectError::Empty);
    }

    // Wayland: no global key state / XTEST injection. Copy with wl-copy and send Ctrl+V via
    // wtype (wlroots/niri) or the RemoteDesktop portal (KDE/GNOME).
    #[cfg(target_os = "linux")]
    if crate::wayland::is_wayland() {
        return crate::wayland::paste_text(text, paste_delay_ms);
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

    let mode = effective_mode(
        mode,
        fg.as_ref().map(|f| f.exe_name.as_str()),
        app_overrides,
    );
    crate::debug::log(&format!("inject: effective mode={mode}"));

    // 3. Paste mode uses the clipboard.
    if mode == "paste" {
        let mut enigo =
            Enigo::new(&EnigoSettings::default()).map_err(|e| InjectError::Enigo(e.to_string()))?;
        return paste_via_clipboard(&mut enigo, text, paste_delay_ms);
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
        GUITHREADINFO, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
        GetWindowThreadProcessId, SendMessageW, WM_CHAR,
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
        let len = GetClassNameW(
            gti.hwndFocus,
            class_buf.as_mut_ptr(),
            class_buf.len() as i32,
        );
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

/// Send `count` Backspace key presses (used by undo last dictation).
pub fn send_backspaces(count: usize) -> Result<(), InjectError> {
    if count == 0 {
        return Ok(());
    }
    let mut enigo =
        Enigo::new(&EnigoSettings::default()).map_err(|e| InjectError::Enigo(e.to_string()))?;
    for i in 0..count {
        enigo
            .key(Key::Backspace, Direction::Click)
            .map_err(|e| InjectError::Enigo(e.to_string()))?;
        if i % 20 == 19 {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    Ok(())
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

/// Clipboard fallback: write the text with Windows clipboard-history/cloud exclusion formats,
/// paste, then restore the previous text only if the clipboard sequence number is unchanged.
///
/// If the clipboard currently holds non-text data (image, files, …) we refuse instead of
/// destroying it with a text-only backup (plan.md §9.5).
fn paste_via_clipboard(enigo: &mut Enigo, text: &str, delay_ms: u64) -> Result<(), InjectError> {
    #[cfg(windows)]
    let backup = win_clipboard::write_with_exclusions(text).map_err(InjectError::Clipboard)?;

    #[cfg(not(windows))]
    let (mut clipboard, previous) = {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| InjectError::Clipboard(e.to_string()))?;
        let previous = clipboard.get_text().ok().map(zeroize::Zeroizing::new);
        clipboard
            .set_text(text.to_string())
            .map_err(|e| InjectError::Clipboard(e.to_string()))?;
        (clipboard, previous)
    };

    std::thread::sleep(Duration::from_millis(80));

    #[cfg(target_os = "macos")]
    let modifier = Key::Meta;
    #[cfg(not(target_os = "macos"))]
    let modifier = Key::Control;

    let paste_result = (|| -> Result<(), InjectError> {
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
        Ok(())
    })();

    // Give the target app time to read the clipboard before restoring it.
    std::thread::sleep(Duration::from_millis(delay_ms));

    #[cfg(windows)]
    win_clipboard::restore_if_unchanged(backup);

    #[cfg(not(windows))]
    {
        if let Some(prev) = previous {
            let _ = clipboard.set_text(prev.to_string());
        }
    }

    paste_result
}

/// Raw Win32 clipboard access for the paste fallback (plan.md §9.5).
#[cfg(windows)]
mod win_clipboard {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
        GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    use zeroize::Zeroizing;

    const CF_TEXT: u32 = 1;
    const CF_OEMTEXT: u32 = 7;
    const CF_LOCALE: u32 = 16;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn open_clipboard() -> Result<(), String> {
        for _ in 0..20 {
            // SAFETY: OpenClipboard with a null owner is valid.
            if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        Err("could not open the clipboard (another app is using it)".to_string())
    }

    fn alloc_global(bytes: &[u8]) -> Result<HGLOBAL, String> {
        // SAFETY: GlobalAlloc with GMEM_MOVEABLE and a non-zero size.
        let h = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) };
        if h.is_null() {
            return Err("GlobalAlloc failed".to_string());
        }
        // SAFETY: h is a valid HGLOBAL; the pointer is valid until GlobalUnlock.
        let p = unsafe { GlobalLock(h) };
        if p.is_null() {
            unsafe { GlobalFree(h) };
            return Err("GlobalLock failed".to_string());
        }
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
            GlobalUnlock(h);
        }
        Ok(h)
    }

    fn set_format(format: u32, bytes: &[u8]) -> Result<(), String> {
        let h = alloc_global(bytes)?;
        // SAFETY: h is a valid movable global block; SetClipboardData takes ownership on success.
        let res = unsafe { SetClipboardData(format, h) };
        if res.is_null() {
            unsafe { GlobalFree(h) };
            return Err(format!("SetClipboardData({format}) failed"));
        }
        Ok(())
    }

    fn set_unicode_text(text: &str) -> Result<(), String> {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        // SAFETY: units is a live Vec<u16>; the slice is only read inside set_format.
        let bytes =
            unsafe { std::slice::from_raw_parts(units.as_ptr() as *const u8, units.len() * 2) };
        set_format(CF_UNICODETEXT as u32, bytes)
    }

    fn set_dword(format: u32, value: u32) -> Result<(), String> {
        set_format(format, &value.to_le_bytes())
    }

    fn read_unicode_text() -> Option<String> {
        // SAFETY: GetClipboardData returns a HANDLE to global memory for the format.
        let h = unsafe { GetClipboardData(CF_UNICODETEXT as u32) };
        if h.is_null() {
            return None;
        }
        // SAFETY: h is a valid HGLOBAL while the clipboard is open.
        let p = unsafe { GlobalLock(h) };
        if p.is_null() {
            return None;
        }
        let size = unsafe { GlobalSize(h) };
        if size < 2 {
            unsafe { GlobalUnlock(h) };
            return None;
        }
        // SAFETY: GlobalSize gives the byte size of the locked block.
        let units = unsafe { std::slice::from_raw_parts(p as *const u16, size / 2) };
        let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..len]);
        unsafe { GlobalUnlock(h) };
        Some(text)
    }

    fn exclusion_formats() -> (u32, u32, u32) {
        // SAFETY: RegisterClipboardFormatW only reads the null-terminated wide string.
        unsafe {
            (
                RegisterClipboardFormatW(
                    wide("ExcludeClipboardContentFromMonitorProcessing").as_ptr(),
                ),
                RegisterClipboardFormatW(wide("CanIncludeInClipboardHistory").as_ptr()),
                RegisterClipboardFormatW(wide("CanUploadToCloudClipboard").as_ptr()),
            )
        }
    }

    fn has_non_text_formats(exclude: u32, history: u32, cloud: u32) -> bool {
        let mut format = 0u32;
        loop {
            // SAFETY: EnumClipboardFormats(0) starts enumeration; pass the previous format to continue.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            let known = format == CF_UNICODETEXT as u32
                || format == CF_TEXT
                || format == CF_OEMTEXT
                || format == CF_LOCALE
                || (exclude != 0 && format == exclude)
                || (history != 0 && format == history)
                || (cloud != 0 && format == cloud);
            if !known {
                return true;
            }
        }
        false
    }

    pub struct Backup {
        text: Option<Zeroizing<String>>,
        seq_after_write: u32,
    }

    /// Write `text` with the Windows clipboard-history/cloud exclusion formats. Returns a backup
    /// that can be restored if the clipboard sequence number is unchanged.
    pub fn write_with_exclusions(text: &str) -> Result<Backup, String> {
        let (exclude, history, cloud) = exclusion_formats();
        open_clipboard()?;
        let result = (|| -> Result<Option<Zeroizing<String>>, String> {
            if has_non_text_formats(exclude, history, cloud) {
                return Err("clipboard contains non-text data; not overwriting it".to_string());
            }
            let previous = read_unicode_text().map(Zeroizing::new);
            // SAFETY: the clipboard is open; EmptyClipboard clears it.
            if unsafe { EmptyClipboard() } == 0 {
                return Err("EmptyClipboard failed".to_string());
            }
            if let Err(e) = set_unicode_text(text) {
                if let Some(prev) = &previous {
                    let _ = set_unicode_text(prev);
                }
                return Err(e);
            }
            if exclude != 0 {
                let _ = set_dword(exclude, 1);
            }
            if history != 0 {
                let _ = set_dword(history, 0);
            }
            if cloud != 0 {
                let _ = set_dword(cloud, 0);
            }
            Ok(previous)
        })();
        // SAFETY: the clipboard was opened above.
        unsafe { CloseClipboard() };
        let previous = result?;
        // Record the sequence number after closing the clipboard: the number can change when the
        // clipboard is committed, and we must compare against the final value.
        // SAFETY: GetClipboardSequenceNumber is safe to call at any time.
        let seq_after_write = unsafe { GetClipboardSequenceNumber() };
        Ok(Backup {
            text: previous,
            seq_after_write,
        })
    }

    /// Restore the previous text only if nobody changed the clipboard since our write.
    pub fn restore_if_unchanged(backup: Backup) {
        // SAFETY: GetClipboardSequenceNumber is safe to call at any time.
        if unsafe { GetClipboardSequenceNumber() } != backup.seq_after_write {
            return;
        }
        if open_clipboard().is_err() {
            return;
        }
        // SAFETY: the clipboard is open.
        unsafe {
            EmptyClipboard();
            if let Some(text) = &backup.text {
                let _ = set_unicode_text(text);
            }
            CloseClipboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ov(exe: &str, mode: &str) -> AppOverride {
        AppOverride {
            exe: exe.to_string(),
            mode: mode.to_string(),
        }
    }

    #[test]
    fn per_app_override_wins_case_insensitively() {
        let overrides = vec![ov("WINWORD.EXE", "paste"), ov("notepad.exe", "type")];
        assert_eq!(
            effective_mode("type", Some("winword.exe"), &overrides),
            "paste"
        );
        assert_eq!(
            effective_mode("paste", Some("Notepad.exe"), &overrides),
            "type"
        );
        assert_eq!(
            effective_mode("type", Some("opencode-desktop.exe"), &overrides),
            "type"
        );
        assert_eq!(effective_mode("paste", None, &overrides), "paste");
    }
}
