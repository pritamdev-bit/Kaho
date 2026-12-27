//! Last-dictation buffer for best-effort undo (plan.md §9.8).
//!
//! Memory only, zeroized on clear/drop. Stores the foreground window identity and timestamp
//! recorded at injection time so undo can refuse when focus moved.

use std::time::{Duration, Instant};

use zeroize::Zeroizing;

#[derive(Debug)]
pub struct HistoryEntry {
    text: Zeroizing<String>,
    char_count: usize,
    window: Option<u64>,
    recorded_at: Instant,
}

impl HistoryEntry {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn char_count(&self) -> usize {
        self.char_count
    }

    pub fn window(&self) -> Option<u64> {
        self.window
    }

    pub fn age(&self) -> Duration {
        self.recorded_at.elapsed()
    }
}

#[derive(Debug, Default)]
pub struct History {
    last: Option<HistoryEntry>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remember the last injected text and the foreground window it was injected into.
    pub fn record(&mut self, text: &str, window: Option<u64>) {
        self.last = Some(HistoryEntry {
            char_count: text.chars().count(),
            text: Zeroizing::new(text.to_string()),
            window,
            recorded_at: Instant::now(),
        });
    }

    pub fn last(&self) -> Option<&HistoryEntry> {
        self.last.as_ref()
    }

    /// Clear the buffer (drops and zeroizes the stored text).
    pub fn clear(&mut self) {
        self.last = None;
    }

    /// Return the number of Backspaces needed to undo the last dictation, but only if the
    /// same window is still foreground and the entry is not older than `max_age`. Clears the
    /// entry when it is consumed or stale.
    pub fn take_undo_count(
        &mut self,
        current_window: Option<u64>,
        max_age: Duration,
    ) -> Option<usize> {
        let entry = self.last.as_ref()?;
        let same_window = entry.window.is_some() && entry.window == current_window;
        let fresh = entry.age() <= max_age;
        if same_window && fresh {
            let count = entry.char_count;
            self.last = None;
            Some(count)
        } else {
            if !fresh {
                self.last = None;
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_and_clear() {
        let mut h = History::new();
        assert!(h.last().is_none());
        h.record("kal meeting hai", Some(42));
        let e = h.last().unwrap();
        assert_eq!(e.text(), "kal meeting hai");
        assert_eq!(e.char_count(), 15);
        assert_eq!(e.window(), Some(42));
        h.clear();
        assert!(h.last().is_none());
    }

    #[test]
    fn undo_requires_same_window() {
        let mut h = History::new();
        h.record("hello", Some(1));
        assert_eq!(h.take_undo_count(Some(2), Duration::from_secs(30)), None);
        assert!(
            h.last().is_some(),
            "wrong window must not consume the entry"
        );
        assert_eq!(h.take_undo_count(Some(1), Duration::from_secs(30)), Some(5));
        assert!(h.last().is_none(), "undo consumes the entry");
    }

    #[test]
    fn undo_requires_a_recorded_window() {
        let mut h = History::new();
        h.record("hello", None);
        assert_eq!(h.take_undo_count(None, Duration::from_secs(30)), None);
    }

    #[test]
    fn stale_entry_is_rejected_and_cleared() {
        let mut h = History::new();
        h.record("hello", Some(1));
        std::thread::sleep(Duration::from_millis(15));
        assert_eq!(h.take_undo_count(Some(1), Duration::from_millis(5)), None);
        assert!(h.last().is_none());
    }

    #[test]
    fn char_count_handles_multibyte() {
        let mut h = History::new();
        h.record("कल hai", Some(7));
        assert_eq!(h.last().unwrap().char_count(), 6);
    }
}
