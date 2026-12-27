//! Foreground window identity, process integrity level and modifier state.
//!
//! Used before injection to:
//! - apply the per-app blocklist (process executable name),
//! - refuse injection into a higher-integrity (elevated) window (UIPI fails silently),
//! - wait until Ctrl/Alt/Shift/Win are physically released.

#[derive(Debug, Clone)]
pub struct ForegroundInfo {
    /// Platform window handle (HWND on Windows).
    pub window: u64,
    /// Process id of the foreground window.
    pub pid: u32,
    /// Executable file name, e.g. `notepad.exe`.
    pub exe_name: String,
    /// Window title (for diagnostics).
    pub title: String,
    /// Windows integrity level RID (Medium = 0x2000, High = 0x3000).
    pub integrity: Option<u32>,
}

#[cfg(windows)]
mod imp {
    use super::ForegroundInfo;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenIntegrityLevel,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    };

    pub fn foreground_info() -> Option<ForegroundInfo> {
        // SAFETY: all handles are checked and closed; buffers are sized before use.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return None;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let exe_name =
                if QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) != 0 {
                    let path = String::from_utf16_lossy(&buf[..len as usize]);
                    path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string()
                } else {
                    String::new()
                };
            let integrity = process_integrity(process);
            CloseHandle(process);
            let title_len = GetWindowTextLengthW(hwnd).max(0) as usize;
            let mut title_buf = vec![0u16; title_len.min(512) + 1];
            let title_len = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32)
                .max(0) as usize;
            let title = String::from_utf16_lossy(&title_buf[..title_len]);
            Some(ForegroundInfo {
                window: hwnd as usize as u64,
                pid,
                exe_name,
                title,
                integrity,
            })
        }
    }

    unsafe fn process_integrity(process: HANDLE) -> Option<u32> {
        let mut token: HANDLE = std::ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let mut needed: u32 = 0;
        unsafe {
            GetTokenInformation(
                token,
                TokenIntegrityLevel,
                std::ptr::null_mut(),
                0,
                &mut needed,
            );
        }
        let mut buffer = vec![0u8; needed.max(64) as usize];
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenIntegrityLevel,
                buffer.as_mut_ptr() as *mut _,
                buffer.len() as u32,
                &mut needed,
            )
        };
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return None;
        }
        // SAFETY: GetTokenInformation succeeded and filled a TOKEN_MANDATORY_LABEL.
        let label = unsafe { &*(buffer.as_ptr() as *const TOKEN_MANDATORY_LABEL) };
        let sid = label.Label.Sid;
        if sid.is_null() {
            return None;
        }
        unsafe {
            let count = *GetSidSubAuthorityCount(sid);
            if count == 0 {
                return None;
            }
            let rid = *GetSidSubAuthority(sid, (count - 1) as u32);
            Some(rid)
        }
    }

    pub fn current_integrity() -> Option<u32> {
        // SAFETY: GetCurrentProcess returns a pseudo-handle; process_integrity only queries it.
        unsafe { process_integrity(GetCurrentProcess()) }
    }

    pub fn modifiers_down() -> bool {
        // VK_CONTROL, VK_MENU (Alt), VK_SHIFT, VK_LWIN, VK_RWIN
        const VKS: [i32; 5] = [0x11, 0x12, 0x10, 0x5B, 0x5C];
        // SAFETY: GetAsyncKeyState is safe to call with any virtual-key code.
        unsafe {
            VKS.iter()
                .any(|&vk| (GetAsyncKeyState(vk) as u16 & 0x8000) != 0)
        }
    }

    /// True while the given virtual key is physically held down.
    pub fn key_down(vk: u16) -> bool {
        // SAFETY: GetAsyncKeyState is safe to call with any virtual-key code.
        unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::ForegroundInfo;

    pub fn foreground_info() -> Option<ForegroundInfo> {
        None
    }

    pub fn current_integrity() -> Option<u32> {
        None
    }

    pub fn modifiers_down() -> bool {
        false
    }

    pub fn key_down(_vk: u16) -> bool {
        false
    }
}

pub use imp::{current_integrity, foreground_info, key_down, modifiers_down};
