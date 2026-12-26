//! Optional file logging for tests/debugging. Disabled unless `HINGLISH_DEBUG_LOG` is set to a
//! file path. Lifecycle events never include transcript text; text is only logged when
//! `HINGLISH_DEBUG_TEXT=1` is also set (for diagnosing conversion/typing issues).

use std::io::Write;

pub fn log(msg: &str) {
    let Ok(path) = std::env::var("HINGLISH_DEBUG_LOG") else {
        return;
    };
    if path.trim().is_empty() {
        return;
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{msg}");
    }
}

/// Log transcript text only when `HINGLISH_DEBUG_TEXT=1` is explicitly set.
pub fn log_text(msg: &str) {
    if std::env::var("HINGLISH_DEBUG_TEXT").ok().as_deref() == Some("1") {
        log(msg);
    }
}
