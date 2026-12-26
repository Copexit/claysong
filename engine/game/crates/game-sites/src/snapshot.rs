//! A mod's published snapshot: the values and small tables its `mod.toml` declares (`"snapshot"`), which the hits of
//! its rules and handlers read on any thread.
//!
//! The mod's script builds a whole new snapshot each frame it changes something and publishes it with one pointer
//! swap ([`publish`]); a hit counts itself in, reads the snapshot it loaded, and counts itself out ([`read`]), so it
//! never sees half an update. The one replaced is retired with the cell's reader count and dropped once that count is
//! seen at zero ([`crate::retire`]), as a rule's table is.
//!
//! A snapshot is a fixed array of 64-bit words, one an element, laid out by its [`Layout`]: a value of `f32` holds the
//! float's bits, `i32` the number sign-extended, `u32` the number, `bool` 0 or 1. The game's job threads may still be
//! running when the script publishes, so some hits of that frame see the old snapshot and some the new: fine for
//! settings and layout, and said for authors (docs/dev/reference/hooks.md#the-published-snapshot).

use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use crate::retire::{self, Gone};

/// Mods with a snapshot at once.
pub const CELLS: usize = 128;

pub use site_table::snapshot::{FIELDS, Field, Layout, NAME_MAX, SnapType, TABLE_LEN, WORDS, name_ok};

/// A mod's snapshot cell: which of the [`CELLS`] it holds. Its number is also the mod's place in each thread's
/// scratch ([`crate::scratch`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SnapshotId(pub(crate) usize);

impl SnapshotId {
    /// Its cell's number.
    #[must_use]
    pub fn index(self) -> usize {
        self.0
    }

    /// The cell's claim now: a cell claimed again (a mod reloaded) has a new one, so a thread's scratch of the old
    /// claim is not read as the new one's.
    #[must_use]
    pub fn generation(self) -> u32 {
        CELL[self.0].generation.load(Ordering::Acquire)
    }
}

struct Cell {
    at: AtomicPtr<Box<[u64]>>,
    readers: AtomicU32,
    generation: AtomicU32,
}

static CELL: [Cell; CELLS] = [const {
    Cell { at: AtomicPtr::new(core::ptr::null_mut()), readers: AtomicU32::new(0), generation: AtomicU32::new(0) }
}; CELLS];
static CLAIMED: Mutex<[bool; CELLS]> = Mutex::new([false; CELLS]);

/// A free cell claimed, its snapshot `words` zeros; `None` when all [`CELLS`] are held.
#[must_use]
pub fn claim(words: usize) -> Option<SnapshotId> {
    let i = {
        let mut c = CLAIMED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let i = c.iter().position(|held| !held)?;
        c[i] = true;
        i
    };
    CELL[i].generation.fetch_add(1, Ordering::AcqRel);
    let id = SnapshotId(i);
    publish(id, vec![0; words.min(WORDS)].into_boxed_slice());
    Some(id)
}

/// The cell let go (its mod stopped): its snapshot taken away, and retired until its readers have left. A hit that
/// reads it after reads none.
pub fn release(id: SnapshotId) {
    swap(id, core::ptr::null_mut());
    CLAIMED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[id.0] = false;
}

/// Publishes `words` as the cell's snapshot, in place of the one before (retired, dropped once no hit reads it). Any
/// thread; the mod's script's, once a frame it changed something.
pub fn publish(id: SnapshotId, words: Box<[u64]>) {
    swap(id, Box::into_raw(Box::new(words)));
}

fn swap(id: SnapshotId, new: *mut Box<[u64]>) {
    let c = &CELL[id.0];
    let old = c.at.swap(new, Ordering::SeqCst);
    if !old.is_null() {
        // SAFETY: every pointer in a cell came from Box::into_raw in publish, and is swapped out exactly once.
        let b = unsafe { Box::from_raw(old) };
        retire::retire(Gone::Owned(b), &c.readers, None);
        retire::reclaim();
    }
}

/// The cell's snapshot now, lent to `f` (`None`: none published, or the cell let go). A hit's read on any thread: it
/// counts itself in before it loads the snapshot and out after `f` returns.
pub fn read<R>(id: SnapshotId, f: impl FnOnce(Option<&[u64]>) -> R) -> R {
    let c = &CELL[id.0];
    c.readers.fetch_add(1, Ordering::SeqCst);
    let p = c.at.load(Ordering::SeqCst);
    // SAFETY: a snapshot in a cell is freed only once the cell's readers have been seen at zero after it was swapped
    // out, and this read is counted in from before its load until after f's last use of it.
    let r = f(unsafe { p.as_ref() }.map(|b| &b[..]));
    c.readers.fetch_sub(1, Ordering::Release);
    r
}

/// One word of the cell's snapshot now (0 when there is none, or it is past the snapshot's end).
#[must_use]
pub fn word(id: SnapshotId, at: usize) -> u64 {
    read(id, |s| s.and_then(|s| s.get(at).copied()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_is_published_whole_and_retired_after_its_readers() {
        let _turn = crate::turn();
        let id = claim(4).expect("a free cell");
        assert_eq!(read(id, |s| s.map(<[u64]>::len)), Some(4), "zeros at the claim");
        publish(id, vec![7, 8, 9, 10].into_boxed_slice());
        assert_eq!(word(id, 1), 8);
        assert_eq!(word(id, 99), 0, "past its end");
        // (a reader in while it is replaced keeps the old one alive)
        read(id, |old| {
            publish(id, vec![1, 2, 3, 4].into_boxed_slice());
            assert_eq!(old.map(|s| s[0]), Some(7), "the old one still readable");
        });
        assert_eq!(word(id, 0), 1);
        let g = id.generation();
        release(id);
        assert!(read(id, |s| s.is_none()), "let go");
        let again = claim(1).expect("a free cell");
        if again == id {
            assert_ne!(again.generation(), g, "a new claim");
        }
        release(again);
    }
}
