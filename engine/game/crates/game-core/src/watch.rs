//! The game's moments the mods are told of: a map's load and its end, the game's save requests, and the flags some
//! mod named. What each comes from in the game, and how sure it is: docs/dev/reference/game-events.md. In short:
//!
//! - a map load is the game's own flag `Sequence_IsLoadingBanc` going on and off again, and the map its
//!   `Sequence_CurrentBanc` (both read by [`crate::state`]); the map left is the last one read while nothing loaded
//!   and the game was not on the title screen. Polled at the acquire phase (the main thread): a load that starts and
//!   ends between two polls, or a map changed with no load seen, is told as both;
//! - a save request is the save manager's, at the site `save.request` (past the Transition autosave's suppression):
//!   counted here from the game's thread ([`note_save`]), taken at the next poll;
//! - a watched flag is read by its hash through [`crate::flags`] once a poll and compared with the last read: the
//!   game's flags have many writers on many threads (its setters, its save load, its events), so no writer is hooked;
//!   a change and its change back between two polls are not seen.
//!
//! Nothing here runs with nothing watching: no flag or state is read, and the save count is one load at the request,
//! until [`maps`], [`saves`] or a non-empty [`flags_set`]. Every read is bounded, never a fault.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use game_sites::{MainCell, MainThread};

use crate::flags::{FlagKind, GameData};

/// A map's name's bytes at most (a String64: 63 and its NUL).
pub const MAP_MAX: usize = 63;
/// Flags watched at once.
pub const FLAGS_MAX: usize = 256;

// ---- map loads ----

/// What a poll of the map loads saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapEvent {
    /// A load began.
    Loading {
        /// The map left ("" none: the title screen).
        from: String,
    },
    /// A load ended.
    Loaded {
        /// The map now.
        map: String,
        /// The map left, as its load's [`MapEvent::Loading`] said.
        from: String,
    },
}

/// The map loads' watch: the last poll's load flag, and the map while nothing loaded ("" before any).
#[derive(Debug, Default)]
struct MapWatch {
    on: bool,
    /// A baseline was read since watching began.
    seen: bool,
    was_loading: bool,
    last_map: String,
    load_from: String,
}

/// A map's name as kept: at most [`MAP_MAX`] bytes, cut on a character's boundary.
fn cut(map: &str) -> String {
    let mut n = map.len().min(MAP_MAX);
    while !map.is_char_boundary(n) {
        n -= 1;
    }
    map[..n].to_owned()
}

impl MapWatch {
    const fn new() -> Self {
        Self { on: false, seen: false, was_loading: false, last_map: String::new(), load_from: String::new() }
    }

    fn set(&mut self, on: bool) {
        self.on = on;
        // (on again: a baseline first, so nothing that happened while off is told)
        self.seen = false;
    }

    /// One poll: the load flag and the map now (`""` none), and whether the game is on the title (asked only when a
    /// load begins). A load starting tells the map left (none on the title); its end tells the map read then
    /// (`Sequence_CurrentBanc` as the load left it, whatever the mode reads: Hero may not have updated yet). A map
    /// that changed while nothing loaded is a load the polls did not see: both, in one poll.
    fn step(&mut self, loading: bool, map: &str, title: impl FnOnce() -> bool) -> Vec<MapEvent> {
        let map = cut(map);
        if !self.seen {
            // (the baseline: a load under way is told at its end, from "")
            self.seen = true;
            self.was_loading = loading;
            self.last_map = if loading { String::new() } else { map };
            self.load_from.clear();
            return Vec::new();
        }
        if loading && !self.was_loading {
            self.load_from = if title() { String::new() } else { self.last_map.clone() };
            self.was_loading = true;
            return vec![MapEvent::Loading { from: self.load_from.clone() }];
        }
        if !loading && self.was_loading {
            self.was_loading = false;
            if map.is_empty() {
                // (no map after the load: the title screen's; nothing to tell, nothing to leave next time)
                self.last_map.clear();
                return Vec::new();
            }
            self.last_map.clone_from(&map);
            return vec![MapEvent::Loaded { map, from: self.load_from.clone() }];
        }
        if !loading && !map.is_empty() && map != self.last_map {
            // (a change no poll saw loading)
            self.load_from = core::mem::replace(&mut self.last_map, map.clone());
            let from = self.load_from.clone();
            return vec![MapEvent::Loading { from: from.clone() }, MapEvent::Loaded { map, from }];
        }
        Vec::new()
    }
}

static MAPS: MainCell<MapWatch> = MainCell::new(MapWatch::new());

/// Watches the map loads (`true`) or not (`game_watch_maps`). On: the next poll reads the state as it is, telling
/// nothing (a load under way then is told at its end, from ""). Off: nothing is read.
pub fn maps(main: &MainThread, on: bool) {
    MAPS.borrow(main).set(on);
}

/// Whether the map loads are watched (`game_watch_maps_on`).
#[must_use]
pub fn maps_on(main: &MainThread) -> bool {
    MAPS.borrow(main).on
}

/// What the map loads did since the last poll (`game_watch_maps_poll`): a load began, ended, or both (a load first).
/// Nothing while not watched, or before the game's flags exist.
#[must_use]
pub fn maps_poll(main: &MainThread) -> Vec<MapEvent> {
    let mut w = MAPS.borrow(main);
    if !w.on {
        return Vec::new();
    }
    // (the game's flags not made: nothing known yet)
    let Some(mgr) = GameData::current() else { return Vec::new() };
    let Some(loading) = crate::state::loading(mgr) else { return Vec::new() };
    let map = crate::state::map(mgr).unwrap_or_default();
    w.step(loading, &map, || crate::state::read().is_some_and(|s| s.mode == crate::state::Mode::Title))
}

// ---- save requests ----

static SAVES_ON: AtomicBool = AtomicBool::new(false);
static SAVES: AtomicU32 = AtomicU32::new(0);

/// Counts the game's save requests (`true`) or not (`game_watch_saves`; off drops the count).
pub fn saves(on: bool) {
    SAVES_ON.store(on, Ordering::Relaxed);
    if !on {
        SAVES.store(0, Ordering::Relaxed);
    }
}

/// Whether the save requests are counted (`game_watch_saves_on`).
#[must_use]
pub fn saves_on() -> bool {
    SAVES_ON.load(Ordering::Relaxed)
}

/// The game asked for a save (`game_watch_note_save`): any thread (the site's), one load while not counted.
pub fn note_save() {
    if SAVES_ON.load(Ordering::Relaxed) {
        SAVES.fetch_add(1, Ordering::Relaxed);
    }
}

/// The save requests counted since the last take (`game_watch_saves_take`).
#[must_use]
pub fn saves_take() -> u32 {
    SAVES.swap(0, Ordering::Relaxed)
}

// ---- flags ----

/// A watched flag that changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagChange {
    /// The flag's hash.
    pub hash: u32,
    /// Its value now.
    pub value: i64,
    /// Its value at the last read.
    pub previous: i64,
}

/// The game's flags are not made yet: nothing is known of any flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the game's flags are not made yet")]
pub struct FlagsNotMade;

impl FlagsNotMade {
    /// A stable number for the error.
    #[must_use]
    pub fn code(&self) -> u32 {
        1
    }
}

/// A number flag of that hash (a Bool 0 or 1, an Int, an Enum or a UInt: what the mods' `game.flags` reads, in its
/// order), `Ok(None)` when there is none (`game_watch_flag_value`).
pub fn flag_value(hash: u32) -> Result<Option<i64>, FlagsNotMade> {
    let mgr = GameData::current().ok_or(FlagsNotMade)?;
    Ok(number_of(mgr, hash))
}

fn number_of(mgr: GameData, hash: u32) -> Option<i64> {
    mgr.bool(hash)
        .map(i64::from)
        .or_else(|| [FlagKind::Int, FlagKind::Enum, FlagKind::UInt].into_iter().find_map(|k| mgr.number(k, hash)))
}

/// The watched flags, in the order set: each hash and its last read (`None` before the first).
#[derive(Debug, Default)]
struct FlagWatch {
    flags: Vec<(u32, Option<i64>)>,
}

impl FlagWatch {
    const fn new() -> Self {
        Self { flags: Vec::new() }
    }

    fn set(&mut self, hashes: &[u32]) {
        let hashes = &hashes[..hashes.len().min(FLAGS_MAX)];
        // (one kept from before keeps its last read)
        let flags =
            hashes.iter().map(|&h| (h, self.flags.iter().find(|(k, _)| *k == h).and_then(|&(_, last)| last))).collect();
        self.flags = flags;
    }

    fn poll(&mut self, value: impl Fn(u32) -> Option<i64>) -> Vec<FlagChange> {
        let mut out = Vec::new();
        for (hash, last) in &mut self.flags {
            // (unreadable now: kept as it was)
            let Some(v) = value(*hash) else { continue };
            if let Some(previous) = *last
                && previous != v
            {
                out.push(FlagChange { hash: *hash, value: v, previous });
            }
            *last = Some(v);
        }
        out
    }
}

static FLAGS: MainCell<FlagWatch> = MainCell::new(FlagWatch::new());

/// The flags watched from now on, by hash (`game_watch_flags_set`): at most [`FLAGS_MAX`] (more: the first that
/// many). A hash watched before keeps its last value; a new one is read first at the next poll, which tells nothing of
/// it. None: nothing read.
pub fn flags_set(main: &MainThread, hashes: &[u32]) {
    FLAGS.borrow(main).set(hashes);
}

/// How many flags are watched (`game_watch_flags_count`).
#[must_use]
pub fn flags_count(main: &MainThread) -> usize {
    FLAGS.borrow(main).flags.len()
}

/// Each watched flag that changed since its last read, in the order set (`game_watch_flags_poll`). A flag that cannot
/// be read now (the game's flags not made yet, or not one this build has) keeps its last value and tells nothing.
#[must_use]
pub fn flags_poll(main: &MainThread) -> Vec<FlagChange> {
    let mut w = FLAGS.borrow(main);
    if w.flags.is_empty() {
        return Vec::new();
    }
    let mgr = GameData::current();
    w.poll(|h| mgr.and_then(|m| number_of(m, h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(w: &mut MapWatch, loading: bool, map: &str) -> Vec<MapEvent> {
        w.step(loading, map, || false)
    }

    fn loading(from: &str) -> MapEvent {
        MapEvent::Loading { from: from.into() }
    }

    fn loaded(map: &str, from: &str) -> MapEvent {
        MapEvent::Loaded { map: map.into(), from: from.into() }
    }

    #[test]
    fn a_load_is_told_as_it_begins_and_ends() {
        let mut w = MapWatch::new();
        w.set(true);
        assert!(step(&mut w, false, "Field").is_empty(), "the baseline tells nothing");
        assert!(step(&mut w, false, "Field").is_empty());
        assert_eq!(step(&mut w, true, "Field"), [loading("Field")]);
        assert!(step(&mut w, true, "Village").is_empty());
        assert_eq!(step(&mut w, false, "Village"), [loaded("Village", "Field")]);
    }

    #[test]
    fn a_load_under_way_at_the_baseline_is_told_at_its_end_from_none() {
        let mut w = MapWatch::new();
        w.set(true);
        assert!(step(&mut w, true, "Field").is_empty());
        assert_eq!(step(&mut w, false, "Village"), [loaded("Village", "")]);
    }

    #[test]
    fn a_change_no_poll_saw_loading_is_both() {
        let mut w = MapWatch::new();
        w.set(true);
        let _ = step(&mut w, false, "Field");
        assert_eq!(step(&mut w, false, "Village"), [loading("Field"), loaded("Village", "Field")]);
        assert!(step(&mut w, false, "Village").is_empty());
    }

    #[test]
    fn a_load_from_the_title_leaves_none_and_one_to_the_title_tells_nothing() {
        let mut w = MapWatch::new();
        w.set(true);
        let _ = step(&mut w, false, "Field");
        assert_eq!(w.step(true, "Field", || true), [loading("")], "the title's old map is no map left");
        assert!(step(&mut w, false, "").is_empty(), "no map after the load");
        assert_eq!(step(&mut w, true, ""), [loading("")]);
    }

    #[test]
    fn watching_again_takes_a_new_baseline() {
        let mut w = MapWatch::new();
        w.set(true);
        let _ = step(&mut w, false, "Field");
        w.set(false);
        w.set(true);
        assert!(step(&mut w, false, "Village").is_empty(), "what happened while off is not told");
    }

    #[test]
    fn names_are_cut_to_a_string64() {
        let long = "x".repeat(100);
        assert_eq!(cut(&long).len(), MAP_MAX);
        assert_eq!(cut(&"é".repeat(40)).len(), 62, "on a character's boundary");
    }

    #[test]
    fn flags_tell_their_changes_and_keep_what_they_read() {
        let mut w = FlagWatch::new();
        w.set(&[1, 2, 3]);
        let values = |v: [Option<i64>; 3]| move |h: u32| v[h as usize - 1];
        assert!(w.poll(values([Some(0), Some(5), None])).is_empty(), "the first read tells nothing");
        assert_eq!(
            w.poll(values([Some(1), Some(5), Some(9)])),
            [FlagChange { hash: 1, value: 1, previous: 0 }],
            "flag 3's first read tells nothing either"
        );
        assert_eq!(w.poll(values([None, Some(6), Some(9)])), [FlagChange { hash: 2, value: 6, previous: 5 }]);
        // (a flag kept keeps its last read; one dropped and added again starts over)
        w.set(&[2, 1]);
        assert_eq!(w.flags, [(2, Some(6)), (1, Some(1))]);
        w.set(&[]);
        w.set(&[2]);
        assert_eq!(w.flags, [(2, None)]);
        let many: Vec<u32> = (1..=300).collect();
        w.set(&many);
        assert_eq!(w.flags.len(), FLAGS_MAX);
    }

    #[test]
    fn saves_are_counted_only_while_watched() {
        saves(false);
        note_save();
        assert_eq!(saves_take(), 0);
        saves(true);
        assert!(saves_on());
        note_save();
        note_save();
        assert_eq!(saves_take(), 2);
        assert_eq!(saves_take(), 0);
        note_save();
        saves(false);
        assert_eq!(saves_take(), 0, "off drops the count");
    }
}
