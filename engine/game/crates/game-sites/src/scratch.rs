//! Per-thread scratch: a few values a mod's handler keeps between hits on the same game thread, for state carried
//! from one site to the next in one chain of game work (shadows' fit keeps its last box there).
//!
//! Each thread has its own, so nothing is shared and nothing waits: a hit on another thread sees that thread's
//! scratch. A mod's place is its snapshot cell ([`SnapshotId`]); a cell claimed again (the mod reloaded) has a new
//! generation, and a thread's scratch of the old claim reads as zeros the first time the new one asks.

use std::cell::RefCell;

use crate::snapshot::{CELLS, SnapshotId};

/// Values one mod's scratch holds on one thread.
pub const SCRATCH: usize = 16;

#[derive(Clone, Copy)]
struct Place {
    generation: u32,
    values: [u64; SCRATCH],
}

thread_local! {
    static PLACES: RefCell<Vec<Place>> = const { RefCell::new(Vec::new()) };
}

/// This thread's scratch of the mod at `id`, lent to `f`. Zeros the first time this thread asks for this claim of
/// the cell. A nested call for the same thread (a handler's hit inside another's) gets `None`.
pub fn with<R>(id: SnapshotId, f: impl FnOnce(Option<&mut [u64; SCRATCH]>) -> R) -> R {
    let generation = id.generation();
    PLACES.with(|p| {
        let Ok(mut p) = p.try_borrow_mut() else { return f(None) };
        let i = id.index().min(CELLS - 1);
        if p.len() <= i {
            p.resize(i + 1, Place { generation: 0, values: [0; SCRATCH] });
        }
        let place = &mut p[i];
        if place.generation != generation {
            *place = Place { generation, values: [0; SCRATCH] };
        }
        f(Some(&mut place.values))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot;

    #[test]
    fn each_thread_keeps_its_own_and_a_new_claim_starts_at_zero() {
        let _turn = crate::turn();
        let id = snapshot::claim(1).expect("a free cell");
        with(id, |s| s.unwrap()[0] = 5);
        assert_eq!(with(id, |s| s.unwrap()[0]), 5);
        std::thread::spawn(move || assert_eq!(with(id, |s| s.unwrap()[0]), 0, "another thread's own")).join().unwrap();
        snapshot::release(id);
        let again = snapshot::claim(1).expect("a free cell");
        assert_eq!(with(again, |s| s.unwrap()[0]), 0, "a new claim: zeros");
        snapshot::release(again);
    }
}
