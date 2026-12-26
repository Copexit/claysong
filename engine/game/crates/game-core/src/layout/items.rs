//! The items: the event parameters OneShotAddOrRemovePouchContent reads, the pouch count's frame and the
//! Bool64bitKey entries' reset kind (build e0f3ccfa; docs/dev/reference/items.md).

use crate::mem::Field;

/// An item's name, its NUL included (the game's own are ASCII, at most 0x5f).
pub const ITEM_CAP: usize = 64;
/// The pouch's add and count take a name shorter than this.
pub const POUCH_NAME_MAX: usize = 0x60;
/// Adds recorded between two polls; more are counted and said once.
pub const RECORDED_MAX: usize = 256;
/// Nested adds a thread keeps open (the add calls itself for a wallet's or a quiver's growth).
pub const ADD_DEPTH: usize = 8;

// ---- OneShotAddOrRemovePouchContent's event, built below the caller's stack (it reads its parameters through
// pointers) ----

/// The event's frame below the caller's stack, 16-aligned.
pub const EVENT_FRAME: u64 = 0xe0;
/// In the event: its status word; the status is its top two bits (2 done, 3 refused).
pub const EVENT_STATUS: Field<u32> = Field::new(0x18);
/// The status word's shift.
pub const EVENT_STATUS_SHIFT: u32 = 30;
/// The status of an action that finished.
pub const STATUS_DONE: i32 = 2;
/// In the event: the item's name.
pub const EVENT_NAME: u64 = 0x80;
/// In the event: the count (a u32 of the delta).
pub const EVENT_DELTA: Field<u32> = Field::new(0x70);
/// In the event: the reason's text pointer ("Script", the game's own text).
pub const EVENT_REASON: Field<u64> = Field::new(0x68);
/// The event's pointers: (where, what it points at), each an offset in the event.
pub const EVENT_POINTERS: [(u64, u64); 6] =
    [(0x20, 0x60), (0x30, 0x70), (0x38, 0x68), (0x48, 0x74), (0x50, 0x74), (0x60, EVENT_NAME)];

// ---- the pouch manager's count (QueryGetPouchContentNumByActorName's) ----

/// The count's frame below the caller's stack, 16-aligned: a pointer to the name at +0, the name at +0x10.
pub const COUNT_FRAME: u64 = 0x80;
/// In the count's frame: the name.
pub const COUNT_NAME: u64 = 0x10;

// ---- the checks: the Bool64bitKey container (layout::flags::BOOL64_*) ----

/// An entry's reset kind: the game's reset loop (f_811c4c70) clears only entries where it is not 0.
pub const BOOL64_RESETS: usize = 15;
/// More checks than this at once is a save loaded on top of one with fewer done.
pub const SCAN_MAX: u32 = 64;

/// The largest count a give or a take asks for.
pub const COUNT_MAX: i32 = 999;
/// A dungeon's small keys held are at most this.
pub const SMALL_KEYS_MAX: i64 = 99;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_event_fits_its_frame() {
        assert!(EVENT_NAME as usize + POUCH_NAME_MAX <= EVENT_FRAME as usize);
        assert!(COUNT_NAME as usize + POUCH_NAME_MAX <= COUNT_FRAME as usize);
        for (at, to) in EVENT_POINTERS {
            assert!(at + 8 <= EVENT_FRAME && to < EVENT_FRAME);
        }
        assert!(EVENT_DELTA.offset() + 4 <= EVENT_FRAME && EVENT_REASON.offset() + 8 <= EVENT_FRAME);
    }
}
