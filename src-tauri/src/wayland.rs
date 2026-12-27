//! Linux Wayland support.
//!
//! Wayland does not let regular clients poll global key state or grab arbitrary global keys.
//! Instead Kaho uses:
//! - the desktop's GlobalShortcuts portal (`org.freedesktop.portal.GlobalShortcuts`) for a
//!   single non-modifier push-to-talk key (F8/F9/F10/End/Pause) or a combo, with the user's
//!   approval; where the portal is unavailable (Sway, GNOME 46 and older, Hyprland without a
//!   config bind) the `hinglish-voice-agent dictation start|stop|toggle` CLI commands can be
//!   bound in the desktop's own keyboard settings;
//! - clipboard (`wl-copy`) plus Ctrl+V sent through `wtype` (wlroots compositors, niri) or the
//!   RemoteDesktop portal (`org.freedesktop.portal.RemoteDesktop`, KDE Plasma / GNOME).
//!
//! X11 keeps the existing polling + XTEST path; this module is only used when `WAYLAND_DISPLAY`
//! is set.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Manager};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::hotkey::{PttKey, VK_END, VK_F7, VK_F8, VK_F9, VK_F10, VK_PAUSE};
use crate::injector::InjectError;
use crate::state::AppState;

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUT_ID: &str = "dictation";

/// True when the current Linux session is Wayland (XWayland-only sessions leave
/// `WAYLAND_DISPLAY` unset).
pub fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

/// On Wayland a modifier-only single key (Right Ctrl, Right Alt, ...) cannot be registered as a
/// shortcut; fall back to F9 (a single non-modifier key) instead.
pub fn effective_hotkey(hotkey: &str) -> String {
    match crate::hotkey::parse_hotkey(hotkey) {
        Ok(PttKey::Single(vk)) if crate::hotkey::is_modifier_only(vk) => "F9".to_string(),
        Ok(_) => hotkey.trim().to_string(),
        Err(_) => "F9".to_string(),
    }
}

/// Convert a Kaho hotkey string into an XDG shortcuts-spec trigger (`F9`, `CTRL+ALT+space`, ...).
/// Returns `None` for modifier-only keys, which the spec cannot express.
pub fn portal_trigger(hotkey: &str) -> Option<String> {
    let trimmed = hotkey.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(PttKey::Single(vk)) = crate::hotkey::parse_hotkey(trimmed) {
        return single_key_trigger(vk).map(str::to_string);
    }
    let mut modifiers: Vec<&'static str> = Vec::new();
    let mut key: Option<String> = None;
    for part in trimmed.split('+') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        match part.to_lowercase().as_str() {
            "ctrl" | "control" => push_modifier(&mut modifiers, "CTRL"),
            "alt" | "option" => push_modifier(&mut modifiers, "ALT"),
            "shift" => push_modifier(&mut modifiers, "SHIFT"),
            "super" | "meta" | "win" | "cmd" | "command" | "logo" => {
                push_modifier(&mut modifiers, "LOGO")
            }
            _ => {
                if key.is_some() {
                    return None;
                }
                key = keysym_name(part);
            }
        }
    }
    let key = key?;
    if modifiers.is_empty() {
        Some(key)
    } else {
        Some(format!("{}+{key}", modifiers.join("+")))
    }
}

fn push_modifier(list: &mut Vec<&'static str>, modifier: &'static str) {
    if !list.contains(&modifier) {
        list.push(modifier);
    }
}

fn single_key_trigger(vk: u16) -> Option<&'static str> {
    match vk {
        VK_F7 => Some("F7"),
        VK_F8 => Some("F8"),
        VK_F9 => Some("F9"),
        VK_F10 => Some("F10"),
        VK_PAUSE => Some("Pause"),
        VK_END => Some("End"),
        _ => None,
    }
}

/// Map a key name from a Kaho combo string to an xkbcommon keysym name (without `XKB_KEY_`).
fn keysym_name(token: &str) -> Option<String> {
    let lower = token.to_lowercase();
    let name = match lower.as_str() {
        "space" | "spacebar" => "space",
        "esc" | "escape" => "Escape",
        "tab" => "Tab",
        "enter" | "return" => "Return",
        "backspace" => "BackSpace",
        "delete" | "del" => "Delete",
        "insert" | "ins" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" | "pgup" => "Prior",
        "pagedown" | "pgdn" => "Next",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "pause" | "break" => "Pause",
        "printscreen" | "prtsc" => "Print",
        "menu" | "apps" => "Menu",
        _ => {
            if let Some(rest) = lower.strip_prefix('f')
                && let Ok(n) = rest.parse::<u8>()
                && (1..=24).contains(&n)
            {
                return Some(format!("F{n}"));
            }
            if token.chars().count() == 1 {
                let c = token.chars().next()?;
                if c.is_ascii_alphanumeric() {
                    return Some(c.to_ascii_lowercase().to_string());
                }
            }
            return None;
        }
    };
    Some(name.to_string())
}

/// True when an executable named `name` exists in `PATH`.
pub fn command_in_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| dir.join(name).is_file())
}

fn sender_token(conn: &Connection) -> String {
    conn.unique_name()
        .map(|n| n.as_str().trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default()
}

fn request_path(conn: &Connection, token: &str) -> String {
    format!(
        "/org/freedesktop/portal/desktop/request/{}/{}",
        sender_token(conn),
        token
    )
}

fn portal_proxy(
    conn: &Connection,
    path: String,
    interface: &str,
) -> Result<Proxy<'static>, String> {
    Proxy::new_owned(conn.clone(), PORTAL_DEST, path, interface.to_string())
        .map_err(|e| e.to_string())
}

fn str_value(s: &str) -> OwnedValue {
    OwnedValue::try_from(zbus::zvariant::Value::from(s)).expect("string OwnedValue")
}

/// Call a portal method that returns a Request handle and wait for its `Response` signal.
fn portal_request<B>(
    conn: &Connection,
    interface: &str,
    method: &str,
    body: &B,
    handle_token: &str,
) -> Result<HashMap<String, OwnedValue>, String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let req_path = request_path(conn, handle_token);
    let req_proxy = portal_proxy(conn, req_path, "org.freedesktop.portal.Request")?;
    let mut signals = req_proxy
        .receive_signal("Response")
        .map_err(|e| e.to_string())?;
    let proxy = portal_proxy(conn, PORTAL_PATH.to_string(), interface)?;
    proxy
        .call_method(method, body)
        .map_err(|e| format!("{method}: {e}"))?;
    let msg = signals
        .next()
        .ok_or_else(|| format!("{method}: portal closed without a response"))?;
    let (code, results): (u32, HashMap<String, OwnedValue>) =
        msg.body().deserialize().map_err(|e| e.to_string())?;
    if code != 0 {
        return Err(format!("{method}: request failed (response {code})"));
    }
    Ok(results)
}

fn session_from_results(
    results: &HashMap<String, OwnedValue>,
    method: &str,
) -> Result<OwnedObjectPath, String> {
    let value = results
        .get("session_handle")
        .ok_or_else(|| format!("{method}: no session_handle in response"))?
        .try_clone()
        .map_err(|e| e.to_string())?;
    let session_str = String::try_from(value).map_err(|e| e.to_string())?;
    OwnedObjectPath::try_from(session_str).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------------
// GlobalShortcuts portal
// ---------------------------------------------------------------------------------------------

static PORTAL_GEN: AtomicU64 = AtomicU64::new(0);
static SHORTCUT_SESSION: Mutex<Option<(Connection, OwnedObjectPath)>> = Mutex::new(None);

fn set_portal_status(app: &AppHandle, status: String) {
    if let Ok(mut slot) = app.state::<AppState>().portal_status.lock() {
        *slot = status;
    }
}

/// Bind the push-to-talk shortcut through the desktop's GlobalShortcuts portal and listen for
/// press/release events. Runs on a background thread; failures are logged and reflected in
/// `portal_status` (the CLI commands remain available as a fallback).
pub fn start_shortcut_portal(app: AppHandle, trigger: String) {
    set_portal_status(&app, "starting…".to_string());
    let generation = PORTAL_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = std::thread::Builder::new()
        .name("wayland-shortcuts".into())
        .spawn(move || {
            if let Err(e) = run_shortcut_portal(&app, &trigger, generation) {
                crate::debug::log(&format!("wayland GlobalShortcuts portal: {e}"));
                if PORTAL_GEN.load(Ordering::SeqCst) == generation {
                    set_portal_status(&app, format!("unavailable: {e}"));
                }
            }
        });
}

/// Close the current portal session (if any) and bind a new trigger.
pub fn rebind_shortcut(app: &AppHandle, trigger: String) {
    close_shortcut_session();
    start_shortcut_portal(app.clone(), trigger);
}

fn close_shortcut_session() {
    let Ok(mut guard) = SHORTCUT_SESSION.lock() else {
        return;
    };
    if let Some((conn, session)) = guard.take()
        && let Ok(proxy) = portal_proxy(
            &conn,
            session.as_str().to_string(),
            "org.freedesktop.portal.Session",
        )
    {
        let _ = proxy.call_method("Close", &());
    }
}

fn run_shortcut_portal(app: &AppHandle, trigger: &str, generation: u64) -> Result<(), String> {
    let conn = Connection::session().map_err(|e| format!("session bus: {e}"))?;

    // Create a GlobalShortcuts session.
    let mut opts = HashMap::new();
    opts.insert("handle_token".to_string(), str_value("kaho_create"));
    opts.insert(
        "session_handle_token".to_string(),
        str_value("kaho_session"),
    );
    let results = portal_request(
        &conn,
        "org.freedesktop.portal.GlobalShortcuts",
        "CreateSession",
        &(opts,),
        "kaho_create",
    )?;
    let session = session_from_results(&results, "CreateSession")?;

    // Bind the dictation shortcut.
    let mut shortcut_opts = HashMap::new();
    shortcut_opts.insert("description".to_string(), str_value("Dictate with Kaho"));
    shortcut_opts.insert("preferred_trigger".to_string(), str_value(trigger));
    let shortcuts = vec![(SHORTCUT_ID.to_string(), shortcut_opts)];
    let mut bind_opts = HashMap::new();
    bind_opts.insert("handle_token".to_string(), str_value("kaho_bind"));
    let results = portal_request(
        &conn,
        "org.freedesktop.portal.GlobalShortcuts",
        "BindShortcuts",
        &(session.clone(), shortcuts, String::new(), bind_opts),
        "kaho_bind",
    )?;
    if let Some(bound) = results.get("shortcuts") {
        crate::debug::log(&format!("wayland GlobalShortcuts bound: {bound:?}"));
    }
    if PORTAL_GEN.load(Ordering::SeqCst) != generation {
        return Ok(());
    }
    if let Ok(mut guard) = SHORTCUT_SESSION.lock() {
        *guard = Some((conn.clone(), session));
    }
    set_portal_status(app, format!("bound ({trigger})"));
    crate::debug::log(&format!(
        "wayland GlobalShortcuts portal bound trigger={trigger}"
    ));

    // Listen for Activated/Deactivated signals on this dedicated connection.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.GlobalShortcuts")
        .map_err(|e| e.to_string())?
        .build();
    let iter = MessageIterator::for_match_rule(rule, &conn, None).map_err(|e| e.to_string())?;
    for msg in iter {
        if PORTAL_GEN.load(Ordering::SeqCst) != generation {
            break;
        }
        let Ok(msg) = msg else {
            continue;
        };
        let member = msg.header().member().map(|m| m.as_str().to_string());
        let Ok((_session, shortcut_id, _ts, _opts)) =
            msg.body()
                .deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>()
        else {
            continue;
        };
        if shortcut_id != SHORTCUT_ID {
            continue;
        }
        match member.as_deref() {
            Some("Activated") => crate::ptt_pressed(app),
            Some("Deactivated") => crate::ptt_released(app),
            _ => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Wayland paste: wl-copy + (wtype | RemoteDesktop portal)
// ---------------------------------------------------------------------------------------------

struct RemoteSession {
    conn: Connection,
    session: OwnedObjectPath,
}

static REMOTE_SESSION: Mutex<Option<RemoteSession>> = Mutex::new(None);

/// Paste `text` into the focused Wayland window: copy it with `wl-copy`, then send Ctrl+V via
/// `wtype` (wlroots compositors / niri) or the RemoteDesktop portal (KDE Plasma / GNOME).
pub fn paste_text(text: &str, _delay_ms: u64) -> Result<(), InjectError> {
    if text.is_empty() {
        return Err(InjectError::Empty);
    }
    copy_to_clipboard(text)?;
    std::thread::sleep(Duration::from_millis(80));

    if command_in_path("wtype") {
        match Command::new("wtype")
            .args(["-M", "ctrl", "-k", "v", "-m", "ctrl"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
        {
            Ok(status) if status.success() => {
                crate::debug::log("wayland paste: wtype ctrl+v ok");
                return Ok(());
            }
            Ok(status) => crate::debug::log(&format!(
                "wayland paste: wtype failed ({status}); trying RemoteDesktop portal"
            )),
            Err(e) => crate::debug::log(&format!(
                "wayland paste: wtype error: {e}; trying RemoteDesktop portal"
            )),
        }
    }

    match remote_desktop_paste() {
        Ok(()) => {
            crate::debug::log("wayland paste: RemoteDesktop portal ctrl+v ok");
            Ok(())
        }
        Err(e) => {
            crate::debug::log(&format!("wayland paste failed: {e}"));
            Err(InjectError::Wayland(format!(
                "Copied to clipboard — press Ctrl+V ({e})"
            )))
        }
    }
}

fn copy_to_clipboard(text: &str) -> Result<(), InjectError> {
    if !command_in_path("wl-copy") {
        return Err(InjectError::Clipboard(
            "wl-copy not found (install the wl-clipboard package)".to_string(),
        ));
    }
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| InjectError::Clipboard(format!("wl-copy: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| InjectError::Clipboard(format!("wl-copy stdin: {e}")))?;
    }
    let status = child
        .wait()
        .map_err(|e| InjectError::Clipboard(format!("wl-copy: {e}")))?;
    if !status.success() {
        return Err(InjectError::Clipboard(format!("wl-copy failed ({status})")));
    }
    Ok(())
}

fn remote_desktop_paste() -> Result<(), String> {
    let mut guard = REMOTE_SESSION
        .lock()
        .map_err(|_| "session lock poisoned".to_string())?;
    if guard.is_none() {
        *guard = Some(create_remote_session()?);
    }
    let session = guard.as_ref().expect("session was just created");
    let result = send_ctrl_v(&session.conn, &session.session);
    if result.is_err() {
        *guard = None;
    }
    result
}

fn create_remote_session() -> Result<RemoteSession, String> {
    let conn = Connection::session().map_err(|e| format!("session bus: {e}"))?;

    let mut opts = HashMap::new();
    opts.insert("handle_token".to_string(), str_value("kaho_rd_create"));
    opts.insert(
        "session_handle_token".to_string(),
        str_value("kaho_rd_session"),
    );
    let results = portal_request(
        &conn,
        "org.freedesktop.portal.RemoteDesktop",
        "CreateSession",
        &(opts,),
        "kaho_rd_create",
    )?;
    let session = session_from_results(&results, "CreateSession")?;

    // Request keyboard control only, with persistence so the user is asked at most once.
    let mut select_opts = HashMap::new();
    select_opts.insert("handle_token".to_string(), str_value("kaho_rd_select"));
    select_opts.insert("types".to_string(), OwnedValue::from(1u32)); // KEYBOARD
    select_opts.insert("persist_mode".to_string(), OwnedValue::from(2u32));
    if let Some(token) = load_restore_token() {
        select_opts.insert("restore_token".to_string(), str_value(&token));
    }
    portal_request(
        &conn,
        "org.freedesktop.portal.RemoteDesktop",
        "SelectDevices",
        &(session.clone(), select_opts),
        "kaho_rd_select",
    )?;

    let mut start_opts = HashMap::new();
    start_opts.insert("handle_token".to_string(), str_value("kaho_rd_start"));
    let results = portal_request(
        &conn,
        "org.freedesktop.portal.RemoteDesktop",
        "Start",
        &(session.clone(), String::new(), start_opts),
        "kaho_rd_start",
    )?;
    if let Some(token) = results.get("restore_token")
        && let Ok(token) = token.try_clone()
        && let Ok(token) = String::try_from(token)
    {
        save_restore_token(&token);
    }
    Ok(RemoteSession { conn, session })
}

fn send_ctrl_v(conn: &Connection, session: &OwnedObjectPath) -> Result<(), String> {
    let proxy = portal_proxy(
        conn,
        PORTAL_PATH.to_string(),
        "org.freedesktop.portal.RemoteDesktop",
    )?;
    let opts = HashMap::<String, OwnedValue>::new();
    // Linux evdev keycodes: KEY_LEFTCTRL = 29, KEY_V = 47.
    for (keycode, state) in [(29i32, 1u32), (47, 1), (47, 0), (29, 0)] {
        proxy
            .call_method(
                "NotifyKeyboardKeycode",
                &(session.clone(), opts.clone(), keycode, state),
            )
            .map_err(|e| format!("NotifyKeyboardKeycode: {e}"))?;
        std::thread::sleep(Duration::from_millis(12));
    }
    Ok(())
}

fn token_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local/share"))
        })?;
    Some(base.join("kaho").join("remote-desktop-token"))
}

fn load_restore_token() -> Option<String> {
    let path = token_path()?;
    let token = std::fs::read_to_string(path).ok()?;
    let token = token.trim().to_string();
    if token.is_empty() { None } else { Some(token) }
}

fn save_restore_token(token: &str) {
    use std::os::unix::fs::PermissionsExt;
    let Some(path) = token_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    if std::fs::write(&path, token).is_ok() {
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

/// Close portal sessions on quit.
pub fn shutdown() {
    close_shortcut_session();
    if let Ok(mut guard) = REMOTE_SESSION.lock()
        && let Some(session) = guard.take()
        && let Ok(proxy) = portal_proxy(
            &session.conn,
            session.session.as_str().to_string(),
            "org.freedesktop.portal.Session",
        )
    {
        let _ = proxy.call_method("Close", &());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_only_hotkeys_fall_back_to_f9() {
        assert_eq!(effective_hotkey("RightCtrl"), "F9");
        assert_eq!(effective_hotkey("RightAlt"), "F9");
        assert_eq!(effective_hotkey("F8"), "F8");
        assert_eq!(effective_hotkey("End"), "End");
        assert_eq!(effective_hotkey("Ctrl+Alt+Space"), "Ctrl+Alt+Space");
    }

    #[test]
    fn portal_triggers_follow_xdg_shortcuts_spec() {
        assert_eq!(portal_trigger("F9").as_deref(), Some("F9"));
        assert_eq!(portal_trigger("F8").as_deref(), Some("F8"));
        assert_eq!(portal_trigger("F10").as_deref(), Some("F10"));
        assert_eq!(portal_trigger("End").as_deref(), Some("End"));
        assert_eq!(portal_trigger("Pause").as_deref(), Some("Pause"));
        assert_eq!(
            portal_trigger("Ctrl+Alt+Space").as_deref(),
            Some("CTRL+ALT+space")
        );
        assert_eq!(
            portal_trigger("Ctrl+Shift+Z").as_deref(),
            Some("CTRL+SHIFT+z")
        );
        assert_eq!(portal_trigger("RightCtrl"), None);
        assert_eq!(portal_trigger("RightAlt"), None);
    }
}
