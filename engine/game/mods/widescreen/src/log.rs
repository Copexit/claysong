//! The mod's log lines, kept from any thread until they are written.
//!
//! A site handler (and the host's reads and present) runs on a thread with no API to log through: the lines wait here,
//! at most [`LOG_KEPT`] (the oldest dropped first, counted), until the mod's frame takes them ([`take`]) and writes
//! them through its API's log (`ModApi::log`, under the mod's id).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// The most lines kept.
pub const LOG_KEPT: usize = 64;

struct Lines {
    lines: VecDeque<String>,
    dropped: usize,
}

static LINES: Mutex<Lines> = Mutex::new(Lines { lines: VecDeque::new(), dropped: 0 });
/// Whether a line waits: the frame's [`take`] with none takes no lock and makes nothing.
static WAITING: AtomicBool = AtomicBool::new(false);

fn lines() -> std::sync::MutexGuard<'static, Lines> {
    LINES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A line for the log.
pub fn say(line: String) {
    let mut l = lines();
    if l.lines.len() == LOG_KEPT {
        l.lines.pop_front();
        l.dropped += 1;
    }
    l.lines.push_back(line);
    WAITING.store(true, Ordering::Release);
}

/// The lines kept, oldest first (a line saying how many were dropped before them, when some were), and none kept
/// after.
pub fn take() -> Vec<String> {
    if !WAITING.swap(false, Ordering::Acquire) {
        return Vec::new();
    }
    let mut l = lines();
    let mut out = Vec::with_capacity(l.lines.len() + 1);
    if l.dropped > 0 {
        out.push(format!("wide ui: {} log lines dropped", l.dropped));
        l.dropped = 0;
    }
    out.extend(l.lines.drain(..));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_lines_go_first_and_are_counted() {
        drop(take());
        for i in 0..LOG_KEPT + 2 {
            say(format!("{i}"));
        }
        let got = take();
        assert_eq!(got[0], "wide ui: 2 log lines dropped");
        assert_eq!(got[1], "2");
        assert_eq!(got.len(), LOG_KEPT + 1);
        assert!(take().is_empty());
        assert_eq!(take().capacity(), 0, "a frame with no line makes nothing");
    }
}
