//! Push-to-talk binding parsing: either a global-shortcut combo (e.g. `Ctrl+Alt+Space`) or a
//! single key held down (e.g. `RightCtrl`, `RightAlt`, `F8`).
//!
//! Windows' `RegisterHotKey` (used by `tauri-plugin-global-shortcut`) cannot register a
//! modifier key on its own, so single-key bindings are watched by a small polling thread
//! (`GetAsyncKeyState` on Windows, X11 `QueryKeymap` on Linux) instead.

use tauri_plugin_global_shortcut::Shortcut;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PttKey {
    /// A key combination registered with `tauri-plugin-global-shortcut`.
    Combo(Shortcut),
    /// A single virtual-key code watched by the polling thread (hold to talk).
    Single(u16),
}

// Virtual-key codes for single-key bindings (Win32 `VK_*` values).
pub const VK_RCONTROL: u16 = 0xA3;
pub const VK_RMENU: u16 = 0xA5;
pub const VK_LCONTROL: u16 = 0xA2;
pub const VK_LMENU: u16 = 0xA4;
pub const VK_F7: u16 = 0x76;
pub const VK_F8: u16 = 0x77;
pub const VK_F9: u16 = 0x78;
pub const VK_F10: u16 = 0x79;
pub const VK_PAUSE: u16 = 0x13;
pub const VK_END: u16 = 0x23;

/// True for keys that only act as modifiers (Ctrl/Alt/Shift/Win). Wayland shortcut portals and
/// compositor keybindings cannot register a modifier on its own.
pub fn is_modifier_only(vk: u16) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// Parse a hotkey string into a combo or a single held key.
///
/// Single-key names are case-insensitive and accept a few spellings (`RightCtrl`, `right ctrl`,
/// `rctrl`, …). Anything else is parsed as a `Ctrl+Alt+Space`-style shortcut combo.
pub fn parse_hotkey(input: &str) -> Result<PttKey, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("hotkey is empty".to_string());
    }
    let lower = trimmed.to_lowercase();
    let single = match lower.as_str() {
        "rightctrl" | "right ctrl" | "right-ctrl" | "rctrl" | "rcontrol" | "rightcontrol" => {
            Some(VK_RCONTROL)
        }
        "rightalt" | "right alt" | "right-alt" | "ralt" | "rmenu" | "rightmenu" => Some(VK_RMENU),
        "leftctrl" | "left ctrl" | "left-ctrl" | "lctrl" | "lcontrol" | "leftcontrol" => {
            Some(VK_LCONTROL)
        }
        "leftalt" | "left alt" | "left-alt" | "lalt" | "lmenu" | "leftmenu" => Some(VK_LMENU),
        "f7" => Some(VK_F7),
        "f8" => Some(VK_F8),
        "f9" => Some(VK_F9),
        "f10" => Some(VK_F10),
        "pause" | "break" => Some(VK_PAUSE),
        "end" => Some(VK_END),
        _ => None,
    };
    if let Some(vk) = single {
        return Ok(PttKey::Single(vk));
    }
    trimmed
        .parse::<Shortcut>()
        .map(PttKey::Combo)
        .map_err(|e| format!("invalid hotkey `{trimmed}`: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_keys() {
        assert_eq!(
            parse_hotkey("RightCtrl").unwrap(),
            PttKey::Single(VK_RCONTROL)
        );
        assert_eq!(
            parse_hotkey("right ctrl").unwrap(),
            PttKey::Single(VK_RCONTROL)
        );
        assert_eq!(parse_hotkey("F8").unwrap(), PttKey::Single(VK_F8));
        assert_eq!(parse_hotkey("RightAlt").unwrap(), PttKey::Single(VK_RMENU));
        assert_eq!(parse_hotkey("End").unwrap(), PttKey::Single(VK_END));
        assert!(is_modifier_only(VK_RCONTROL));
        assert!(is_modifier_only(VK_RMENU));
        assert!(!is_modifier_only(VK_F9));
        assert!(!is_modifier_only(VK_END));
    }

    #[test]
    fn parses_combos() {
        assert!(matches!(
            parse_hotkey("Ctrl+Alt+Space").unwrap(),
            PttKey::Combo(_)
        ));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_hotkey("not a hotkey").is_err());
        assert!(parse_hotkey("").is_err());
    }
}
