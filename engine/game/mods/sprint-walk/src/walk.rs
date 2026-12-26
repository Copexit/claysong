//! Walking on the keyboard (`host/nn_hid.c`'s `walk_held`, `walk_percent` and `move_keys_stick`, #1633).
//!
//! The movement keys push the left stick to its edge, so on the keyboard Hero always ran. While the Walk control's
//! key is held (Caps Lock unless the Controls page changes it), or with Walk mode on Toggle from one press of it to
//! the next, they tilt it to the Walk speed row's share of the way instead, where the game walks him. Only the
//! movement keys: the camera keys, the mouse, the controllers and scripted input keep their tilt.
//!
//! The keyboard is the host's: it reads the keys and calls these with what it read, the rows' values from this mod's
//! settings.

use std::sync::Mutex;

use crate::settings::{WALK_SPEED_DEFAULT, WALK_SPEED_HI, WALK_SPEED_LO};

/// The Walk key's state across reads (`walk_held`'s statics).
#[derive(Debug)]
pub struct WalkKey {
    state: Mutex<KeyState>,
}

#[derive(Debug, Clone, Copy)]
struct KeyState {
    was_down: bool,
    on: bool,
}

/// What a read of the Walk key changed, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkChange {
    /// Nothing.
    None,
    /// Walk mode Toggle: a press started walking.
    On,
    /// ... the next press ended it.
    Off,
}

impl WalkChange {
    /// The log's line, if any.
    #[must_use]
    pub fn line(self) -> Option<&'static str> {
        match self {
            WalkChange::None => None,
            WalkChange::On => Some("hid: walking on (Walk mode Toggle)"),
            WalkChange::Off => Some("hid: walking off (Walk mode Toggle)"),
        }
    }
}

impl Default for WalkKey {
    fn default() -> Self {
        Self::new()
    }
}

impl WalkKey {
    /// No read yet: a key held at the first read counts only after its release.
    #[must_use]
    pub const fn new() -> Self {
        WalkKey { state: Mutex::new(KeyState { was_down: true, on: false }) }
    }

    /// One read (`walk_held`): `down` the Walk key now; `readable` whether the keys are the game's (not while the
    /// Insert menu is open or the window is behind another: a key held as they come back counts only after its
    /// release, so the press that closed the menu, or the one Alt+Tab ended with, does not switch walking); `toggle`
    /// Walk mode is Toggle. Whether Hero walks now, and what changed.
    pub fn read(&self, down: bool, readable: bool, toggle: bool) -> (bool, WalkChange) {
        let mut s = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !toggle {
            // (also Hold chosen in the Insert menu)
            s.on = false;
        }
        if !readable {
            s.was_down = true;
            return (toggle && s.on, WalkChange::None);
        }
        let mut change = WalkChange::None;
        if toggle && down && !s.was_down {
            s.on = !s.on;
            change = if s.on { WalkChange::On } else { WalkChange::Off };
        }
        s.was_down = down;
        (if toggle { s.on } else { down }, change)
    }
}

/// The Walk speed row's value as a share of the stick's way (`walk_percent`): 15 to 90 percent; anything else (no row
/// to ask) the row's default. Measured in Forest Village: Hero walks his slowest (1.03 m/s) at 15% and below, his
/// walk's top speed (1.47 m/s) from 45% to 50%; from 55% he speeds up into a jog, at full tilt he runs at 4.5 m/s.
#[must_use]
pub fn walk_percent(v: i64) -> i64 {
    if (WALK_SPEED_LO..=WALK_SPEED_HI).contains(&v) { v } else { WALK_SPEED_DEFAULT }
}

/// The movement keys' left stick (`move_keys_stick`): `x` and `y` -1, 0 or 1 (right, up), at its edge, or while Hero
/// walks (`percent`, 0: he does not) that share of the way, a diagonal by its length (1/sqrt(2) a side, 7071/10000),
/// so that he walks that way too.
#[must_use]
pub fn move_keys_stick(x: i32, y: i32, percent: i64) -> [i32; 2] {
    let tilt = if percent == 0 {
        32767
    } else {
        let side: i64 = if x != 0 && y != 0 { 7071 } else { 10000 };
        i32::try_from(32767 * percent * side / 1_000_000).unwrap_or(32767)
    };
    [x * tilt, y * tilt]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_walks_while_the_key_is_down() {
        let k = WalkKey::new();
        assert_eq!(k.read(true, true, false), (true, WalkChange::None), "held walks in Hold");
        assert!(!k.read(false, true, false).0);
    }

    #[test]
    fn toggle_switches_on_each_press() {
        let k = WalkKey::new();
        assert_eq!(k.read(true, true, true), (false, WalkChange::None), "held at the first read: not a press");
        assert!(!k.read(false, true, true).0);
        assert_eq!(k.read(true, true, true), (true, WalkChange::On));
        assert_eq!(k.read(true, true, true), (true, WalkChange::None), "still held");
        assert!(k.read(false, true, true).0, "let go: still walking");
        assert_eq!(k.read(true, true, true), (false, WalkChange::Off));
    }

    #[test]
    fn a_key_held_as_the_keys_come_back_counts_after_its_release() {
        let k = WalkKey::new();
        k.read(false, true, true);
        k.read(true, true, true);
        assert_eq!(k.read(true, false, true), (true, WalkChange::None), "behind: a toggled walk is kept");
        assert_eq!(k.read(true, true, true), (true, WalkChange::None), "the press that closed the menu");
        k.read(false, true, true);
        assert_eq!(k.read(true, true, true).1, WalkChange::Off);
        assert!(!k.read(false, true, false).0, "Hold chosen: the toggle's walk ends");
    }

    #[test]
    fn the_speed_row_and_the_stick() {
        assert_eq!(walk_percent(45), 45);
        assert_eq!(walk_percent(10), 45);
        assert_eq!(walk_percent(95), 45);
        assert_eq!(move_keys_stick(1, 0, 0), [32767, 0], "running: the edge");
        assert_eq!(move_keys_stick(-1, 0, 50), [-16383, 0]);
        assert_eq!(move_keys_stick(1, 1, 50), [11584, 11584], "a diagonal by its length");
    }
}
