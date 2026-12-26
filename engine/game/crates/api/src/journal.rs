//! The undo journal: every change a mod made outside itself, so turning it off undoes what it did (game/DESIGN.md,
//! "The undo journal"; docs/modding/scripting.md, "Undoing a mod's changes").
//!
//! Two kinds of entry, for every mod, system mods included:
//!
//! - **Writes to the game's saved state** ([`Write`]): a flag with its value before and after, an item given or
//!   taken, the game's memory (up to [`WRITE_BYTES`] a write) with its bytes before and after, and a placement's flag
//!   that a despawn's respawn asked. They follow the game's saves: a save asked marks what was made so far, that save
//!   written makes it saved, and a save loaded drops what was not saved (the state it describes is gone). A saved
//!   entry stays, to be counted: the Mods tab says how many of a mod's changes are in a save and are not undone.
//!   Undoing puts back a mod's unsaved writes, newest first, each only where the game still holds what the mod wrote
//!   (a value the game or another mod changed since is left, and counted), at the next frame's writes. Items need
//!   play (the pouch): out of play, their undo waits for it.
//! - **Live effects** ([`Live`]): what a call set up and what its undo takes down entirely (a site handler, a rule, a
//!   setting row, a post-process pass, a claim, a camera override, a pause, a timer, a spawned actor). Turning the mod
//!   off undoes them all at once, newest first. A mod that takes one down itself (`rule.remove()`) ends its entry.
//!
//! Writes are bounded, [`WRITES_MAX`] every mod's together: past it the oldest are forgotten, and the mods whose
//! writes went are marked, so their count says "at least". Everything runs on the main thread; the counts the Mods
//! tab's thread reads are published under a lock ([`Journal::counts`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

use game_sites::MainThread;

use crate::call::ModId;

/// Writes kept, every mod's together.
pub const WRITES_MAX: usize = 4096;
/// A memory write's bytes kept for its undo; a larger one is counted, not undone.
pub const WRITE_BYTES: usize = 4096;

/// A flag's kind, as the journal writes it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagKind {
    /// A Bool flag (0 or 1).
    Bool,
    /// An Int flag.
    Int,
}

/// One write to the game's saved state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    /// A flag, by its hash.
    Flag {
        /// The flag's hash (`game_flag_hash` of its name).
        hash: u32,
        /// Its kind.
        kind: FlagKind,
        /// Its name, for the log.
        name: String,
        /// Its value before the mod's write.
        before: i64,
        /// The value the mod wrote.
        after: i64,
    },
    /// Items given to Hero.
    ItemGiven {
        /// The item's name.
        item: String,
        /// How many.
        count: u32,
    },
    /// Items taken from Hero.
    ItemTaken {
        /// The item's name.
        item: String,
        /// How many.
        count: u32,
    },
    /// The game's memory.
    Memory {
        /// The guest address.
        addr: u64,
        /// The bytes before.
        was: Vec<u8>,
        /// The bytes the mod wrote.
        now: Vec<u8>,
    },
    /// A placement's Bool64bitKey flag (a despawn's respawn), by the placement's 64-bit id.
    Placement {
        /// The placement's id.
        id: u64,
        /// Its flag before.
        before: bool,
        /// The value asked.
        after: bool,
    },
}

/// What the journal needs of the game to undo a write: the game's half, the services' over `game-core` (the tests' a
/// scripted game).
pub trait UndoGame {
    /// A flag's value now, `None` when the game has none.
    fn flag_value(&mut self, hash: u32, kind: FlagKind) -> Option<i64>;
    /// Writes a flag: `true` when the game took it.
    fn flag_write(&mut self, hash: u32, kind: FlagKind, value: i64) -> bool;
    /// Whether the pouch can be read and changed now (in play).
    fn items_ready(&mut self) -> bool;
    /// How many of an item Hero holds.
    fn items_held(&mut self, item: &str) -> u32;
    /// Takes items: `true` when taken.
    fn items_take(&mut self, item: &str, count: u32) -> bool;
    /// Gives items: `true` when given.
    fn items_give(&mut self, item: &str, count: u32) -> bool;
    /// A placement's flag now, `None` when the game has none.
    fn placement_value(&mut self, id: u64) -> Option<bool>;
    /// Writes a placement's flag through the game's own setter: `true` when asked.
    fn placement_write(&mut self, id: u64, value: bool) -> bool;
    /// The game's bytes now, `None` when the range is not readable.
    fn memory_read(&mut self, addr: u64, len: usize) -> Option<Vec<u8>>;
    /// Writes the game's bytes: `true` when written.
    fn memory_write(&mut self, addr: u64, bytes: &[u8]) -> bool;
}

/// How an undo of one write went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Undone {
    /// Put back.
    Yes,
    /// Left: the game no longer holds what the mod wrote.
    Left,
    /// Not now (items out of play): tried again at the next frame.
    Later,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveState {
    Made,
    Asked,
    Saved,
}

#[derive(Debug, Clone)]
struct WriteEntry {
    id: ModId,
    write: Write,
    state: SaveState,
    frame: u64,
    /// Its undo was asked (its mod stopped): the next frames put it back, and a write made since (the mod started
    /// again) is never merged into it.
    undoing: bool,
    /// The save slot it was written to, once saved.
    slot: Option<i32>,
}

/// A live effect's undo: given the services (to take its part down) on the main thread.
pub type LiveUndo = Box<dyn FnOnce(&crate::services::Services, &MainThread) + Send>;

/// A live effect, by its key: a service ends it with [`Journal::live_done`] when the mod takes it down itself. The
/// default key is no effect's (the journal's keys start at 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct LiveKey(u64);

/// A live effect.
pub struct Live {
    /// What it is, for the log and the inspector (`"rule rules.damageTaken"`).
    pub what: String,
    /// Its undo.
    pub undo: LiveUndo,
}

/// What the Mods tab shows of a mod's writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    /// Writes not saved yet: what turning it off undoes.
    pub unsaved: usize,
    /// Writes in a save: not undone.
    pub saved: usize,
    /// Some were forgotten (a full journal, or a write too large to keep): the counts are "at least".
    pub partial: bool,
    /// Its last stop's undo: writes put back so far.
    pub undone: usize,
    /// Its last stop's undo: writes left as the game has them now (changed since by the game or another mod).
    pub left: usize,
}

/// The journal: every mod's writes and live effects.
#[derive(Default)]
pub struct Journal {
    writes: VecDeque<WriteEntry>,
    /// Each mod's counts, kept as the writes change (what [`Journal::counts`] publishes).
    counts: BTreeMap<ModId, Counts>,
    live: BTreeMap<LiveKey, (ModId, Live)>,
    next_live: u64,
    lost: BTreeSet<ModId>,
    undo_asked: Vec<ModId>,
    /// Each mod's last stop's undo, as far as it went: (undone, left), for the Mods tab's page.
    stops: BTreeMap<ModId, (usize, usize)>,
    frame: u64,
    told_full: bool,
    published: Arc<Mutex<BTreeMap<ModId, Counts>>>,
}

/// What [`Journal::frame`] did for one mod, for the caller's log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoReport {
    /// The mod.
    pub id: ModId,
    /// Writes put back.
    pub undone: usize,
    /// Writes left as the game has them now.
    pub left: usize,
    /// Writes that wait for play.
    pub waiting: usize,
}

impl Journal {
    /// An empty journal.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The counts the Mods tab reads, from any thread.
    #[must_use]
    pub fn counts(&self) -> Arc<Mutex<BTreeMap<ModId, Counts>>> {
        Arc::clone(&self.published)
    }

    /// A write a mod's call made, as it was made. A write that changed nothing is not kept; a memory write past
    /// [`WRITE_BYTES`] is counted as forgotten.
    pub fn write(&mut self, _main: &MainThread, id: &ModId, mut write: Write) {
        // (the mod started again, a hot reload, before its old instance's undo was made: what the new instance writes
        // stands. The old entries of the place it writes are no undo any more; the new entry keeps their first
        // "before", so stopping the new instance puts back what the game had before either)
        self.supersede(id, &mut write);
        let nothing = match &write {
            Write::Flag { before, after, .. } => before == after,
            Write::ItemGiven { count, .. } | Write::ItemTaken { count, .. } => *count == 0,
            Write::Memory { was, now, .. } => was.is_empty() || was == now,
            Write::Placement { id, before, after } => *id == 0 || before == after,
        };
        if nothing {
            return;
        }
        if let Write::Memory { was, .. } = &write
            && was.len() > WRITE_BYTES
        {
            self.lost.insert(id.clone());
            self.publish();
            return;
        }
        // (the same mod writing the same place again before a save took it: one entry, its first "before" kept, so
        // a flag or a cheat's bytes written every frame do not fill the journal; back to where it started, nothing to
        // undo. Only while no other mod wrote that place since: merged past another mod's entry, the first "before"
        // would undo that mod's live change, so a new entry is pushed instead)
        if let Some(at) = self
            .writes
            .iter()
            .rposition(|e| e.id == *id && e.state == SaveState::Made && !e.undoing && same_kind(&e.write, &write))
            && !self.writes.iter().skip(at + 1).any(|e| e.id != *id && overlaps(&e.write, &write))
        {
            let e = &mut self.writes[at];
            e.frame = self.frame;
            let back = match (&mut e.write, &write) {
                (Write::Flag { before, after: kept, .. }, Write::Flag { after, .. }) => {
                    *kept = *after;
                    *before == *after
                }
                (Write::Memory { was, now: kept, .. }, Write::Memory { now, .. }) => {
                    kept.clone_from(now);
                    was == kept
                }
                _ => false,
            };
            if back {
                self.writes.remove(at);
                self.change(id, -1, 0);
                self.publish();
            }
            return;
        }
        if self.writes.len() == WRITES_MAX
            && let Some(old) = self.writes.pop_front()
        {
            if old.state == SaveState::Saved {
                self.change(&old.id, 0, -1);
            } else {
                self.change(&old.id, -1, 0);
            }
            if !self.told_full {
                self.told_full = true;
                host_sys::log::info(&format!(
                    "mods: the undo journal is full ({WRITES_MAX} changes): the oldest are forgotten"
                ));
            }
            self.lost.insert(old.id);
        }
        self.writes.push_back(WriteEntry {
            id: id.clone(),
            write,
            state: SaveState::Made,
            frame: self.frame,
            undoing: false,
            slot: None,
        });
        self.change(id, 1, 0);
        self.publish();
    }

    /// The mod's entries waiting for their undo (its old instance's) of the place `write` writes, taken out: `write`'s
    /// "before" becomes the oldest of theirs for the same flag or bytes.
    fn supersede(&mut self, id: &ModId, write: &mut Write) {
        let mut i = 0;
        let mut gone = false;
        while i < self.writes.len() {
            let e = &self.writes[i];
            if e.id != *id || !e.undoing || e.state == SaveState::Saved || !overlaps(&e.write, write) {
                i += 1;
                continue;
            }
            let Some(old) = self.writes.remove(i) else { break };
            match (old.write, &mut *write) {
                (Write::Flag { hash: a, before: first, .. }, Write::Flag { hash: b, before, .. }) if a == *b => {
                    *before = first;
                }
                (Write::Memory { addr: a, was: first, .. }, Write::Memory { addr: b, was, .. })
                    if a == *b && first.len() == was.len() =>
                {
                    *was = first;
                }
                _ => {}
            }
            gone = true;
        }
        if gone {
            self.recount();
        }
    }

    /// A live effect a mod's call set up: its key, for [`Journal::live_done`].
    pub fn live(&mut self, _main: &MainThread, id: &ModId, live: Live) -> LiveKey {
        self.next_live += 1;
        let key = LiveKey(self.next_live);
        self.live.insert(key, (id.clone(), live));
        key
    }

    /// The mod took a live effect down itself: its entry ends, and its undo is handed back (the caller runs it if it
    /// has not taken the effect down already).
    pub fn live_done(&mut self, key: LiveKey) -> Option<Live> {
        self.live.remove(&key).map(|(_, l)| l)
    }

    /// The live effects of a mod, newest first, taken out of the journal: what turning it off runs.
    pub fn take_live(&mut self, id: &ModId) -> Vec<Live> {
        let keys: Vec<LiveKey> = self.live.iter().rev().filter(|(_, (m, _))| m == id).map(|(k, _)| *k).collect();
        keys.into_iter().filter_map(|k| self.live.remove(&k).map(|(_, l)| l)).collect()
    }

    /// A save was asked: what was made so far is marked. Not a memory write: the game's memory is not its save, so a
    /// save does not make a mod's raw bytes lasting; they stay undoable until the mod stops (or a load or a new
    /// playthrough drops them, when their addresses can no longer be trusted).
    pub fn save_asked(&mut self) {
        for e in &mut self.writes {
            if e.state == SaveState::Made && !matches!(e.write, Write::Memory { .. }) {
                e.state = SaveState::Asked;
            }
        }
    }

    /// That save was written, to a slot: what was marked is saved there. An entry saved while its undo was asked is
    /// no longer undone, so it no longer counts as undoing.
    pub fn saved(&mut self, slot: i32) {
        for e in &mut self.writes {
            if e.state == SaveState::Asked {
                e.state = SaveState::Saved;
                e.slot = Some(slot);
                e.undoing = false;
            }
        }
        self.recount();
    }

    /// A save was loaded from a slot: every write not saved describes a state now gone, and is dropped, and so is
    /// every write saved to another slot (that slot's state is not the game's now).
    pub fn loaded(&mut self, slot: i32) {
        self.writes.retain(|e| e.state == SaveState::Saved && e.slot == Some(slot));
        self.undo_asked.clear();
        self.lost.clear();
        self.stops.clear();
        self.recount();
    }

    /// The game's playthrough is gone without a load (a new game made, or back to the title screen): no write
    /// describes the state now, saved or not, so all are dropped and none will be undone (an item's reversal would
    /// otherwise apply to the next game played).
    pub fn playthrough_gone(&mut self) {
        self.writes.clear();
        self.undo_asked.clear();
        self.lost.clear();
        self.stops.clear();
        self.recount();
    }

    /// Asks for the mod's unsaved writes to be put back at the next frame's writes: `true` when it has some. Only
    /// those made so far: the mod started again before items could be put back (out of play) keeps what it writes
    /// from then on.
    pub fn undo(&mut self, id: &ModId) -> bool {
        // (a new stop: its own summary from here)
        self.stops.remove(id);
        if self.count(id).unsaved == 0 {
            self.publish();
            return false;
        }
        for e in self.writes.iter_mut().filter(|e| &e.id == id && e.state != SaveState::Saved) {
            e.undoing = true;
        }
        if !self.undo_asked.contains(id) {
            self.undo_asked.push(id.clone());
        }
        true
    }

    /// The mod's counts now.
    #[must_use]
    pub fn count(&self, id: &ModId) -> Counts {
        let c = self.counts.get(id).copied().unwrap_or_default();
        let (undone, left) = self.stops.get(id).copied().unwrap_or_default();
        Counts { partial: self.lost.contains(id), undone, left, ..c }
    }

    /// At the frame's writes (after the mods' own): the undos asked made. Returns what each did, for the log.
    pub fn frame(&mut self, _main: &MainThread, frame: u64, game: &mut dyn UndoGame) -> Vec<UndoReport> {
        self.frame = frame;
        if self.undo_asked.is_empty() {
            return Vec::new();
        }
        let mut reports = Vec::new();
        let mut keep_asking = Vec::new();
        let mut gone = vec![false; self.writes.len()];
        for id in std::mem::take(&mut self.undo_asked) {
            let mut r = UndoReport { id: id.clone(), undone: 0, left: 0, waiting: 0 };
            // (newest first: a flag written twice goes back to its first value)
            for (i, e) in self.writes.iter().enumerate().rev() {
                if e.id != id || e.state == SaveState::Saved || !e.undoing {
                    continue;
                }
                match undo_one(&e.write, game) {
                    Undone::Later => r.waiting += 1,
                    Undone::Yes => {
                        r.undone += 1;
                        gone[i] = true;
                    }
                    Undone::Left => {
                        r.left += 1;
                        gone[i] = true;
                    }
                }
            }
            if r.waiting > 0 {
                keep_asking.push(id.clone());
            }
            let stop = self.stops.entry(id.clone()).or_default();
            *stop = (stop.0 + r.undone, stop.1 + r.left);
            if r.undone > 0 || r.left > 0 {
                host_sys::log::info(&format!(
                    "mods: {}'s changes undone: {}, left as the game has them now: {}{}",
                    r.id,
                    r.undone,
                    r.left,
                    if r.waiting > 0 { " (items wait for play)" } else { "" }
                ));
            }
            reports.push(r);
        }
        self.undo_asked = keep_asking;
        let mut i = 0;
        self.writes.retain(|_| {
            let keep = !gone[i];
            i += 1;
            keep
        });
        self.recount();
        reports
    }

    /// The counts made again from the writes (after a save, a load or an undo, which change many at once), and
    /// published.
    fn recount(&mut self) {
        let mut all: BTreeMap<ModId, Counts> = BTreeMap::new();
        for e in &self.writes {
            let c = all.entry(e.id.clone()).or_default();
            if e.state == SaveState::Saved {
                c.saved += 1;
            } else {
                c.unsaved += 1;
            }
        }
        self.counts = all;
        self.publish();
    }

    /// A mod's counts moved by one write (a write each frame changes one count, not a recount of every write).
    fn change(&mut self, id: &ModId, unsaved: isize, saved: isize) {
        let c = self.counts.entry(id.clone()).or_default();
        c.unsaved = c.unsaved.saturating_add_signed(unsaved);
        c.saved = c.saved.saturating_add_signed(saved);
        if c.unsaved == 0 && c.saved == 0 {
            self.counts.remove(id);
        }
    }

    /// The counts, with the mods whose writes went marked, for the Mods tab's thread.
    fn publish(&self) {
        let mut all = self.counts.clone();
        for id in &self.lost {
            all.entry(id.clone()).or_default().partial = true;
        }
        for (id, &(undone, left)) in &self.stops {
            let c = all.entry(id.clone()).or_default();
            (c.undone, c.left) = (undone, left);
        }
        *self.published.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = all;
    }

    /// The frame a write was made in, newest first, for the inspector (`frame` of each of the mod's writes).
    #[must_use]
    pub fn frames(&self, id: &ModId) -> Vec<u64> {
        self.writes.iter().rev().filter(|e| &e.id == id).map(|e| e.frame).collect()
    }
}

/// Whether a new write merges into an entry: the same flag, or the same bytes (address and length).
fn same_kind(kept: &Write, new: &Write) -> bool {
    match (kept, new) {
        (Write::Flag { hash: a, .. }, Write::Flag { hash: b, .. }) => a == b,
        (Write::Memory { addr: a, was: w, .. }, Write::Memory { addr: b, was: v, .. }) => a == b && w.len() == v.len(),
        _ => false,
    }
}

/// Whether an entry wrote any of the place a new flag or memory write writes.
fn overlaps(other: &Write, new: &Write) -> bool {
    match (other, new) {
        (Write::Flag { hash: a, .. }, Write::Flag { hash: b, .. }) => a == b,
        (Write::Memory { addr: a, was: w, .. }, Write::Memory { addr: b, was: v, .. }) => {
            let (a_end, b_end) = (a.saturating_add(w.len() as u64), b.saturating_add(v.len() as u64));
            *a < b_end && *b < a_end
        }
        _ => false,
    }
}

fn undo_one(w: &Write, game: &mut dyn UndoGame) -> Undone {
    let ok = |b: bool| if b { Undone::Yes } else { Undone::Left };
    match w {
        Write::Flag { hash, kind, before, after, .. } => {
            if game.flag_value(*hash, *kind) != Some(*after) {
                return Undone::Left;
            }
            ok(game.flag_write(*hash, *kind, *before))
        }
        Write::ItemGiven { item, count } => {
            if !game.items_ready() {
                return Undone::Later;
            }
            // (fewer than it gave: used or lost since; left as it is)
            if game.items_held(item) < *count {
                return Undone::Left;
            }
            ok(game.items_take(item, *count))
        }
        Write::ItemTaken { item, count } => {
            if !game.items_ready() {
                return Undone::Later;
            }
            ok(game.items_give(item, *count))
        }
        Write::Placement { id, before, after } => {
            if game.placement_value(*id) != Some(*after) {
                return Undone::Left;
            }
            ok(game.placement_write(*id, *before))
        }
        Write::Memory { addr, was, now } => {
            if game.memory_read(*addr, now.len()).as_deref() != Some(now.as_slice()) {
                return Undone::Left;
            }
            ok(game.memory_write(*addr, was))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Game {
        flags: HashMap<u32, i64>,
        pouch: HashMap<String, u32>,
        in_play: bool,
    }

    impl UndoGame for Game {
        fn flag_value(&mut self, hash: u32, _: FlagKind) -> Option<i64> {
            self.flags.get(&hash).copied()
        }
        fn flag_write(&mut self, hash: u32, _: FlagKind, value: i64) -> bool {
            self.flags.insert(hash, value);
            true
        }
        fn items_ready(&mut self) -> bool {
            self.in_play
        }
        fn items_held(&mut self, item: &str) -> u32 {
            self.pouch.get(item).copied().unwrap_or(0)
        }
        fn items_take(&mut self, item: &str, count: u32) -> bool {
            *self.pouch.entry(item.to_owned()).or_default() -= count;
            true
        }
        fn items_give(&mut self, item: &str, count: u32) -> bool {
            *self.pouch.entry(item.to_owned()).or_default() += count;
            true
        }
        fn placement_value(&mut self, _: u64) -> Option<bool> {
            None
        }
        fn placement_write(&mut self, _: u64, _: bool) -> bool {
            false
        }
        fn memory_read(&mut self, _: u64, _: usize) -> Option<Vec<u8>> {
            None
        }
        fn memory_write(&mut self, _: u64, _: &[u8]) -> bool {
            false
        }
    }

    fn flag(hash: u32, before: i64, after: i64) -> Write {
        Write::Flag { hash, kind: FlagKind::Int, name: "f".into(), before, after }
    }

    #[test]
    fn undo_puts_back_newest_first_where_the_game_still_holds_the_mods_value() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let (a, b) = (ModId::new("a/mod"), ModId::new("b/mod"));
        let mut j = Journal::new();
        let mut g = Game::default();
        j.write(&main, &a, flag(1, 0, 5));
        j.write(&main, &a, flag(1, 5, 7));
        j.write(&main, &a, flag(2, 0, 3));
        g.flags.insert(1, 7);
        g.flags.insert(2, 9); // (changed by the game since)
        j.write(&main, &b, flag(3, 0, 1));
        assert_eq!(j.count(&a).unsaved, 2, "flag 1's two writes are one entry");
        assert!(j.undo(&a));
        let r = j.frame(&main, 10, &mut g);
        assert_eq!(r[0].undone, 1);
        assert_eq!(r[0].left, 1);
        assert_eq!(g.flags[&1], 0, "back to its first value");
        assert_eq!(g.flags[&2], 9, "left as the game has it");
        assert_eq!(j.count(&a).unsaved, 0);
        assert_eq!(j.count(&b).unsaved, 1, "another mod's are kept");
    }

    #[test]
    fn a_write_made_again_to_the_same_bytes_is_one_entry() {
        let main = MainThread::for_tests();
        let a = ModId::new("system/cheats");
        let mut j = Journal::new();
        for v in 1..=200u8 {
            j.write(&main, &a, Write::Memory { addr: 0x1000, was: vec![v - 1], now: vec![v] });
        }
        assert_eq!(j.count(&a).unsaved, 1, "one entry for the 200 writes");
        j.write(&main, &a, Write::Memory { addr: 0x1001, was: vec![0], now: vec![1] });
        assert_eq!(j.count(&a).unsaved, 2, "another address is another entry");
    }

    #[test]
    fn a_flag_written_every_frame_is_one_entry_and_leaves_the_others() {
        let main = MainThread::for_tests();
        let (a, b) = (ModId::new("a/mod"), ModId::new("b/mod"));
        let mut j = Journal::new();
        j.write(&main, &b, flag(9, 0, 1));
        for v in 1..=2 * WRITES_MAX as i64 {
            j.write(&main, &a, flag(1, v - 1, v));
        }
        assert_eq!(j.count(&a).unsaved, 1, "one entry for every write of flag 1");
        assert_eq!(
            j.count(&b),
            Counts { unsaved: 1, saved: 0, partial: false, ..Counts::default() },
            "another mod's entry is kept"
        );
        j.write(&main, &a, flag(1, 2 * WRITES_MAX as i64, 0));
        assert_eq!(j.count(&a).unsaved, 0, "back to its first value: nothing to undo");
        // (a save between: a new entry from there)
        j.write(&main, &a, flag(1, 0, 1));
        j.save_asked();
        j.saved(0);
        j.write(&main, &a, flag(1, 1, 2));
        assert_eq!(j.count(&a), Counts { unsaved: 1, saved: 1, partial: false, ..Counts::default() });
        assert_eq!(j.counts().lock().unwrap()[&a].unsaved, 1, "published");
    }

    #[test]
    fn a_hot_reloads_new_write_stands_over_the_old_instances_waiting_undo() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        let mut g = Game::default();
        j.write(&main, &a, flag(1, 0, 4));
        g.flags.insert(1, 4);
        assert!(j.undo(&a), "the old instance stopped");
        // (the new instance writes the same value before the undo is made)
        j.write(&main, &a, flag(1, 4, 4));
        j.frame(&main, 1, &mut g);
        assert_eq!(g.flags[&1], 4, "the new write stands");
        assert_eq!(j.count(&a).unsaved, 1, "and is the new instance's to undo");
        assert!(j.undo(&a));
        j.frame(&main, 2, &mut g);
        assert_eq!(g.flags[&1], 0, "stopping it puts back what the game had before either");
    }

    #[test]
    fn memory_writes_are_not_made_lasting_by_a_save() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        j.write(&main, &a, Write::Memory { addr: 0x1000, was: vec![0], now: vec![1] });
        j.write(&main, &a, flag(1, 0, 1));
        j.save_asked();
        j.saved(0);
        assert_eq!(j.count(&a), Counts { unsaved: 1, saved: 1, ..Counts::default() }, "the bytes stay undoable");
        j.loaded(0);
        assert_eq!(j.count(&a), Counts { unsaved: 0, saved: 1, ..Counts::default() }, "a load drops them");
    }

    #[test]
    fn a_new_game_or_the_title_drops_every_write() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        j.write(&main, &a, Write::ItemGiven { item: "Bomb".into(), count: 2 });
        j.write(&main, &a, flag(1, 0, 1));
        j.playthrough_gone();
        assert_eq!(j.count(&a), Counts::default());
        assert!(!j.undo(&a), "nothing of the old playthrough is undone in the next");
    }

    #[test]
    fn an_undo_waiting_for_play_leaves_what_the_mod_writes_after_it_starts_again() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        let mut g = Game::default();
        g.pouch.insert("Bomb".into(), 5);
        j.write(&main, &a, Write::ItemGiven { item: "Bomb".into(), count: 2 });
        j.write(&main, &a, flag(1, 0, 4));
        g.flags.insert(1, 4);
        assert!(j.undo(&a));
        assert_eq!(j.frame(&main, 1, &mut g)[0].waiting, 1);
        assert_eq!(g.flags[&1], 0, "the flag put back at once");
        // (the mod started again, out of play: it writes the flag again, and another)
        j.write(&main, &a, flag(1, 0, 6));
        j.write(&main, &a, flag(2, 0, 1));
        g.flags.insert(1, 6);
        g.flags.insert(2, 1);
        g.in_play = true;
        let r = j.frame(&main, 2, &mut g);
        assert_eq!((r[0].undone, r[0].left, r[0].waiting), (1, 0, 0), "only the bombs");
        assert_eq!(g.pouch["Bomb"], 3);
        assert_eq!((g.flags[&1], g.flags[&2]), (6, 1), "the new run's writes are kept");
        assert_eq!(j.count(&a).unsaved, 2);
    }

    #[test]
    fn saves_keep_what_was_saved_and_a_load_drops_the_rest() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        j.write(&main, &a, flag(1, 0, 1));
        j.save_asked();
        j.write(&main, &a, flag(2, 0, 1));
        j.saved(0);
        assert_eq!(j.count(&a), Counts { unsaved: 1, saved: 1, partial: false, ..Counts::default() });
        j.loaded(0);
        assert_eq!(j.count(&a), Counts { unsaved: 0, saved: 1, partial: false, ..Counts::default() });
    }

    /// A stop after a save undoes only what came after it, the saved write left as the game has it; after a load, the
    /// writes the load dropped are never undone; the stop's summary counts what was put back and what was left.
    #[test]
    fn a_stop_undoes_only_the_writes_not_saved_and_none_a_load_dropped() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        let mut g = Game::default();
        j.write(&main, &a, flag(1, 0, 1));
        g.flags.insert(1, 1);
        j.save_asked();
        j.saved(0);
        j.write(&main, &a, flag(2, 0, 4));
        g.flags.insert(2, 4);
        j.write(&main, &a, flag(3, 0, 6));
        g.flags.insert(3, 8); // (changed by the game since)
        assert!(j.undo(&a));
        let r = j.frame(&main, 1, &mut g);
        assert_eq!((r[0].undone, r[0].left), (1, 1));
        assert_eq!((g.flags[&1], g.flags[&2], g.flags[&3]), (1, 0, 8), "the saved one and the changed one stay");
        let c = j.count(&a);
        assert_eq!((c.undone, c.left, c.saved, c.unsaved), (1, 1, 1, 0), "the page's summary");
        // (a load: what it dropped is not the game's any more, and a later stop puts nothing back)
        j.write(&main, &a, flag(4, 0, 2));
        g.flags.insert(4, 2);
        j.loaded(0);
        assert!(!j.undo(&a), "nothing left to undo");
        assert!(j.frame(&main, 2, &mut g).is_empty());
        assert_eq!(g.flags[&4], 2);
        assert_eq!(j.count(&a), Counts { saved: 1, ..Counts::default() }, "a new stop: its own summary");
    }

    #[test]
    fn items_wait_for_play() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        let mut g = Game::default();
        g.pouch.insert("Bomb".into(), 5);
        j.write(&main, &a, Write::ItemGiven { item: "Bomb".into(), count: 2 });
        j.undo(&a);
        assert_eq!(j.frame(&main, 1, &mut g)[0].waiting, 1);
        g.in_play = true;
        assert_eq!(j.frame(&main, 2, &mut g)[0].undone, 1);
        assert_eq!(g.pouch["Bomb"], 3);
    }

    #[test]
    fn a_full_journal_forgets_the_oldest_and_says_at_least() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        for i in 0..=WRITES_MAX as u32 {
            j.write(&main, &a, flag(i, 0, 1));
        }
        let c = j.count(&a);
        assert_eq!(c.unsaved, WRITES_MAX);
        assert!(c.partial);
    }

    #[test]
    fn live_effects_come_back_newest_first_and_done_ones_leave() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        let mk = |w: &str| Live { what: w.into(), undo: Box::new(|_, _| {}) };
        j.live(&main, &a, mk("one"));
        let two = j.live(&main, &a, mk("two"));
        j.live(&main, &a, mk("three"));
        assert!(j.live_done(two).is_some());
        let order: Vec<_> = j.take_live(&a).into_iter().map(|l| l.what).collect();
        assert_eq!(order, ["three", "one"]);
        assert!(j.take_live(&a).is_empty());
    }

    /// A writes X 0→1, B 1→2, A 2→3: A's second write is a new entry, so stopping A puts back only its own last
    /// write (3→2), and B's change stays B's to undo.
    #[test]
    fn a_write_is_not_merged_past_another_mods_write_of_the_same_place() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let (a, b) = (ModId::new("a/mod"), ModId::new("b/mod"));
        let mut j = Journal::new();
        let mut g = Game::default();
        j.write(&main, &a, flag(1, 0, 1));
        j.write(&main, &b, flag(1, 1, 2));
        j.write(&main, &a, flag(1, 2, 3));
        g.flags.insert(1, 3);
        assert_eq!(j.count(&a).unsaved, 2, "a new entry past B's");
        assert!(j.undo(&a));
        let r = j.frame(&main, 1, &mut g);
        assert_eq!((r[0].undone, r[0].left), (1, 1));
        assert_eq!(g.flags[&1], 2, "B's live change kept");
        assert!(j.undo(&b));
        let r = j.frame(&main, 2, &mut g);
        assert_eq!((r[0].undone, r[0].left), (1, 0), "B's change is B's to undo");
        assert_eq!(g.flags[&1], 1);
        // (memory: the same rule, over overlapping bytes)
        j.write(&main, &a, Write::Memory { addr: 0x10, was: vec![0, 0], now: vec![1, 1] });
        j.write(&main, &b, Write::Memory { addr: 0x11, was: vec![1], now: vec![2] });
        j.write(&main, &a, Write::Memory { addr: 0x10, was: vec![1, 2], now: vec![3, 3] });
        assert_eq!(j.count(&a).unsaved, 2);
    }

    #[test]
    fn a_memory_write_back_to_its_first_bytes_is_dropped() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        j.write(&main, &a, Write::Memory { addr: 0x10, was: vec![0], now: vec![1] });
        j.write(&main, &a, Write::Memory { addr: 0x10, was: vec![1], now: vec![0] });
        assert_eq!(j.count(&a), Counts::default());
    }

    #[test]
    fn a_load_keeps_only_the_loaded_slots_saved_writes() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        j.write(&main, &a, flag(1, 0, 1));
        j.save_asked();
        j.saved(0);
        j.write(&main, &a, flag(2, 0, 1));
        j.save_asked();
        j.saved(1);
        assert_eq!(j.count(&a).saved, 2);
        j.loaded(1);
        assert_eq!(j.count(&a), Counts { saved: 1, ..Counts::default() });
    }

    #[test]
    fn a_write_saved_while_undoing_is_not_undoing_any_more() {
        let main = MainThread::for_tests();
        let a = ModId::new("a/mod");
        let mut j = Journal::new();
        j.write(&main, &a, Write::ItemGiven { item: "Bomb".into(), count: 1 });
        j.save_asked();
        assert!(j.undo(&a));
        j.saved(0);
        assert!(j.writes.iter().all(|e| !e.undoing));
    }
}
