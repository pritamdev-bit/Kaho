//! Foreground window identity, process integrity level and modifier state.
//!
//! Used before injection to:
//! - apply the per-app blocklist (process executable name),
//! - refuse injection into a higher-integrity (elevated) window (UIPI fails silently),
//! - wait until Ctrl/Alt/Shift/Win are physically released.
//!
//! On Linux (X11 sessions) the key-state helpers poll the X11 keyboard map, so single-key
//! push-to-talk and the modifier wait work like they do on Windows. Foreground-window identity
//! (blocklist, UIPI, per-app overrides) is still Windows-only.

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

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, Keysym};

    use super::ForegroundInfo;

    // X11 keysyms (X11/keysymdef.h).
    const XK_SHIFT_L: Keysym = 0xffe1;
    const XK_SHIFT_R: Keysym = 0xffe2;
    const XK_CONTROL_L: Keysym = 0xffe3;
    const XK_CONTROL_R: Keysym = 0xffe4;
    const XK_META_L: Keysym = 0xffe7;
    const XK_META_R: Keysym = 0xffe8;
    const XK_ALT_L: Keysym = 0xffe9;
    const XK_ALT_R: Keysym = 0xffea;
    const XK_SUPER_L: Keysym = 0xffeb;
    const XK_SUPER_R: Keysym = 0xffec;
    const XK_ISO_LEVEL3_SHIFT: Keysym = 0xfe03;
    const XK_PAUSE: Keysym = 0xff13;
    const XK_END: Keysym = 0xff57;
    const XK_F7: Keysym = 0xffc4;
    const XK_F8: Keysym = 0xffc5;
    const XK_F9: Keysym = 0xffc6;
    const XK_F10: Keysym = 0xffc7;

    const MODIFIER_KEYSYMS: &[Keysym] = &[
        XK_CONTROL_L,
        XK_CONTROL_R,
        XK_ALT_L,
        XK_ALT_R,
        XK_ISO_LEVEL3_SHIFT,
        XK_SHIFT_L,
        XK_SHIFT_R,
        XK_SUPER_L,
        XK_SUPER_R,
        XK_META_L,
        XK_META_R,
    ];

    /// Map a Win32 virtual-key code (the app's single-key PTT bindings) to the X11 keysyms
    /// that can represent that key on Linux layouts.
    fn keysyms_for_vk(vk: u16) -> &'static [Keysym] {
        match vk {
            0x10 => &[XK_SHIFT_L, XK_SHIFT_R],     // VK_SHIFT
            0x11 => &[XK_CONTROL_L, XK_CONTROL_R], // VK_CONTROL
            0x12 => &[
                XK_ALT_L,
                XK_ALT_R,
                XK_ISO_LEVEL3_SHIFT,
                XK_META_L,
                XK_META_R,
            ], // VK_MENU
            0x13 => &[XK_PAUSE],                   // VK_PAUSE
            0x23 => &[XK_END],                     // VK_END
            0x5B => &[XK_SUPER_L],                 // VK_LWIN
            0x5C => &[XK_SUPER_R],                 // VK_RWIN
            0x76 => &[XK_F7],                      // VK_F7
            0x77 => &[XK_F8],                      // VK_F8
            0x78 => &[XK_F9],                      // VK_F9
            0x79 => &[XK_F10],                     // VK_F10
            0xA0 => &[XK_SHIFT_L],                 // VK_LSHIFT
            0xA1 => &[XK_SHIFT_R],                 // VK_RSHIFT
            0xA2 => &[XK_CONTROL_L],               // VK_LCONTROL
            0xA3 => &[XK_CONTROL_R],               // VK_RCONTROL
            0xA4 => &[XK_ALT_L],                   // VK_LMENU
            // VK_RMENU: Right Alt is Alt_R on most layouts, but AltGr (ISO_Level3_Shift) on
            // many European layouts.
            0xA5 => &[XK_ALT_R, XK_ISO_LEVEL3_SHIFT, XK_META_R],
            _ => &[],
        }
    }

    struct KeyState {
        conn: x11rb::rust_connection::RustConnection,
        min_keycode: u8,
        max_keycode: u8,
        keysyms_per_keycode: u8,
        keymap: Vec<Keysym>,
        cache: HashMap<Keysym, Vec<u8>>,
    }

    impl KeyState {
        fn connect() -> Option<Self> {
            let (conn, _screen) = x11rb::connect(None).ok()?;
            let setup = conn.setup();
            let min_keycode = setup.min_keycode;
            let max_keycode = setup.max_keycode;
            let count = max_keycode.checked_sub(min_keycode)?.checked_add(1)?;
            let reply = conn
                .get_keyboard_mapping(min_keycode, count)
                .ok()?
                .reply()
                .ok()?;
            Some(Self {
                conn,
                min_keycode,
                max_keycode,
                keysyms_per_keycode: reply.keysyms_per_keycode,
                keymap: reply.keysyms,
                cache: HashMap::new(),
            })
        }

        fn keycodes_for(&mut self, keysym: Keysym) -> &[u8] {
            if !self.cache.contains_key(&keysym) {
                let mut codes = Vec::new();
                let per = self.keysyms_per_keycode as usize;
                if per > 0 {
                    for keycode in self.min_keycode..=self.max_keycode {
                        let start = (keycode - self.min_keycode) as usize * per;
                        let end = (start + per).min(self.keymap.len());
                        if self
                            .keymap
                            .get(start..end)
                            .is_some_and(|syms| syms.contains(&keysym))
                        {
                            codes.push(keycode);
                        }
                    }
                }
                self.cache.insert(keysym, codes);
            }
            self.cache.get(&keysym).map(Vec::as_slice).unwrap_or(&[])
        }

        fn any_pressed(&mut self, keysyms: &[Keysym]) -> bool {
            let mut keycodes = Vec::new();
            for &keysym in keysyms {
                keycodes.extend_from_slice(self.keycodes_for(keysym));
            }
            if keycodes.is_empty() {
                return false;
            }
            let Ok(cookie) = self.conn.query_keymap() else {
                return false;
            };
            let Ok(reply) = cookie.reply() else {
                return false;
            };
            keycodes
                .iter()
                .any(|&keycode| keymap_has_key(&reply.keys, keycode))
        }
    }

    fn keymap_has_key(keys: &[u8; 32], keycode: u8) -> bool {
        let byte = keycode as usize / 8;
        byte < keys.len() && (keys[byte] & (1 << (keycode % 8))) != 0
    }

    struct Shared {
        state: Option<KeyState>,
        last_attempt: Option<Instant>,
        logged_failure: bool,
    }

    fn shared() -> &'static Mutex<Shared> {
        static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
        SHARED.get_or_init(|| {
            Mutex::new(Shared {
                state: None,
                last_attempt: None,
                logged_failure: false,
            })
        })
    }

    fn with_state(f: impl FnOnce(&mut KeyState) -> bool) -> bool {
        let Ok(mut guard) = shared().lock() else {
            return false;
        };
        if guard.state.is_none() {
            let now = Instant::now();
            if guard
                .last_attempt
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(5))
            {
                return false;
            }
            guard.last_attempt = Some(now);
            guard.state = KeyState::connect();
            if guard.state.is_none() && !guard.logged_failure {
                guard.logged_failure = true;
                crate::debug::log(
                    "x11 key state unavailable (no X11 display?); single-key PTT polling disabled",
                );
            }
        }
        guard.state.as_mut().is_some_and(f)
    }

    pub fn foreground_info() -> Option<ForegroundInfo> {
        None
    }

    pub fn current_integrity() -> Option<u32> {
        None
    }

    pub fn modifiers_down() -> bool {
        with_state(|state| state.any_pressed(MODIFIER_KEYSYMS))
    }

    pub fn key_down(vk: u16) -> bool {
        let keysyms = keysyms_for_vk(vk);
        if keysyms.is_empty() {
            return false;
        }
        with_state(|state| state.any_pressed(keysyms))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn maps_single_key_bindings_to_x11_keysyms() {
            assert_eq!(keysyms_for_vk(0xA3), &[XK_CONTROL_R][..]);
            assert_eq!(keysyms_for_vk(0x77), &[XK_F8][..]);
            assert_eq!(keysyms_for_vk(0x78), &[XK_F9][..]);
            assert_eq!(keysyms_for_vk(0x23), &[XK_END][..]);
            assert!(keysyms_for_vk(0xA5).contains(&XK_ALT_R));
            assert!(keysyms_for_vk(0xA5).contains(&XK_ISO_LEVEL3_SHIFT));
            assert!(keysyms_for_vk(0xFFFF).is_empty());
        }

        #[test]
        fn keymap_bits_match_x11_layout() {
            let mut keys = [0u8; 32];
            keys[37 / 8] |= 1 << (37 % 8);
            assert!(keymap_has_key(&keys, 37));
            assert!(!keymap_has_key(&keys, 38));
            assert!(!keymap_has_key(&keys, 255));
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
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
