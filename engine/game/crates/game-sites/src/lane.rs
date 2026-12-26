//! Each game thread's lane: a small number a thread claims at its first use and gives back when it ends, so what one
//! thread writes alone (its capture rings, its counters) has a place of its own, with no lock and no contention.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Live threads with a lane, at most: a thread past them has none (what it would write is counted as dropped).
pub const LANES: usize = 32;

static NEXT: AtomicUsize = AtomicUsize::new(0);
/// Lanes whose threads have ended, to be claimed again (a lane has one writer: its thread, alive).
static FREE: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// A thread's lane, given back when the thread ends.
struct Claim(core::cell::Cell<usize>);

impl Drop for Claim {
    fn drop(&mut self) {
        let i = self.0.get();
        if i < LANES {
            FREE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(i);
        }
    }
}

thread_local! {
    /// This thread's lane, `usize::MAX` until it asks, past `LANES` when none was left.
    static LANE: Claim = const { Claim(core::cell::Cell::new(usize::MAX)) };
}

/// This thread's lane, claimed at its first ask; `None` past [`LANES`] live threads (or while the thread ends).
#[must_use]
pub fn mine() -> Option<usize> {
    LANE.try_with(|l| {
        if l.0.get() == usize::MAX {
            let free = FREE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pop();
            l.0.set(free.unwrap_or_else(|| NEXT.fetch_add(1, Ordering::Relaxed)));
        }
        Some(l.0.get()).filter(|&i| i < LANES)
    })
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_keeps_its_lane_and_gives_it_back() {
        let a = mine();
        assert_eq!(mine(), a, "the same lane each ask");
        let other = std::thread::spawn(mine).join().unwrap();
        assert!(other.is_some());
        assert_ne!(other, a);
    }
}
