//! The Cheats system mod's actions that come from outside the menu: the live input file's `!cheat <n>` (test runs)
//! through `game_live_cheat`, and an input movie's replay of the old option 34 ([`run_action`]), each through the
//! mod's command so it is refused unless the mod runs with Enable cheats on. The Debug tab's own buttons are the
//! mod's rows (`game/mods/cheats`), drawn as any mod's.

use core::ffi::c_int;
use std::sync::atomic::{AtomicI32, Ordering};

use sysmod_cheats::command::{self, Origin};

/// An input movie's cheat action (the old option 34), taken at Hero's next update: 1 taken, 0 refused or nothing.
pub fn run_action(code: c_int) -> c_int {
    run(code, Origin::Menu)
}

/// The live input file's `"!cheat <action>"` waiting ([`game_live_cheat`]), 0 none.
static LIVE_ACTION: AtomicI32 = AtomicI32::new(0);

/// The live input file's `"!cheat <action>"` (test runs, `host/nn_hid.c`): kept, and taken at the next acquire phase
/// ([`take_live`]); a later one before then takes its place. Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_live_cheat(action: c_int) {
    LIVE_ACTION.store(action, Ordering::Relaxed);
}

/// The live action stored since the last call, run as `!cheat <n>`'s (the live slot, taken at Hero's next update).
/// The acquire phase's.
pub fn take_live() {
    let a = LIVE_ACTION.swap(0, Ordering::Relaxed);
    if a != 0 {
        run(a, Origin::Live);
    }
}

fn run(code: c_int, from: Origin) -> c_int {
    match command::run(i64::from(code), from) {
        Ok(Some(_)) => 1,
        Ok(None) => 0,
        Err(e) => {
            host_sys::log::warn(&format!("cheats: the action {code} is refused: {e}"));
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_live_action_runs_nothing() {
        game_live_cheat(0);
        take_live();
        assert_eq!(LIVE_ACTION.load(Ordering::Relaxed), 0);
    }
}
