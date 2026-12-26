//! Safe start, from the builder: `CLAYSONG_SAFE_START=1` (longshot-builder's `play --safe-start`, the launcher's Safe
//! start) makes this start load no player mods, system mods still start, and the Mods tab says so ("Started without
//! mods (safe start)"). The builder sets it for one start; the game only reads it, at its loader config ([`take`]).
//! (The game's user folder is not the profile, so no file there could ask for it.)

use std::sync::atomic::{AtomicBool, Ordering};

/// The variable the builder sets for a safe start.
pub const VAR: &str = "CLAYSONG_SAFE_START";

/// This start is the builder's safe start ([`take`]).
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Whether `get` (the environment) asks for a safe start: `CLAYSONG_SAFE_START=1`.
#[must_use]
pub fn asked(get: impl Fn(&str) -> Option<String>) -> bool {
    get(VAR).is_some_and(|v| v.trim() == "1")
}

/// Whether this start is the builder's safe start; `set`: no mods are set for the game anyway (`HOS_NO_MODS`), and then
/// the Mods tab says that instead. The loader config's, at `game_init`.
#[must_use]
pub fn take(set: bool) -> bool {
    let asked = asked(|k| std::env::var(k).ok());
    if asked {
        host_sys::log::info("mods: safe start (CLAYSONG_SAFE_START=1, from the builder): no player mods this start");
    }
    TAKEN.store(asked && !set, Ordering::Relaxed);
    asked
}

/// Whether this start is the builder's safe start. Any thread.
#[must_use]
pub fn taken() -> bool {
    TAKEN.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claysong_safe_start_1_asks_for_a_safe_start() {
        let with = |v: Option<&str>| asked(|k: &str| if k == VAR { v.map(str::to_owned) } else { None });
        assert!(with(Some("1")));
        assert!(with(Some(" 1\n")));
        assert!(!with(None), "a start without it loads the mods");
        assert!(!with(Some("0")));
        assert!(!with(Some("yes")));
        assert!(!asked(|k: &str| (k == "safe_start_once").then(|| "1".to_owned())), "no other name asks");
    }
}
