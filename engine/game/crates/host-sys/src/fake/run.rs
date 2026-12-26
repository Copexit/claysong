//! The stand-in host's run: switches set at the start, and the quit asked (kept, not made).

use std::cell::Cell;

thread_local! {
    static QUIT: Cell<Option<i32>> = const { Cell::new(None) };
}

pub(crate) fn switch_set(name: &str, value: &str) -> bool {
    if name.is_empty() || name.contains('=') {
        return false;
    }
    super::set_switch(name, value);
    true
}

pub(crate) fn set_quit(code: i32) {
    // (once, as the host's: a later call does nothing)
    QUIT.with(|q| {
        if q.get().is_none() {
            q.set(Some(code));
        }
    });
}

/// The exit code the game side asked to quit with (`host_sys::run::quit`), `None` when it did not.
#[must_use]
pub fn quit_code() -> Option<i32> {
    QUIT.with(Cell::get)
}

pub(crate) fn reset() {
    QUIT.with(|q| q.set(None));
}
