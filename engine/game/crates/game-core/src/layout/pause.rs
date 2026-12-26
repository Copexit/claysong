//! The layout of pause: the game's pause manager and its render layers, as the pause service reads them.
//!
//! How each was found: docs/dev/reference/camera.md, "Pause and the HUD".
//!
//! **The pause manager** (`[Location::pause_manager]`), as its request, its release and its readers (f_80428cc0) use it:
//! its count of pause types at +0x00, their entries at +0x08 (0x20 bytes each, sorted by the type's hash at +0x08),
//! each with the rows it stops as a 128-bit mask at +0x0c and its count of requests at +0x1c (the low 31 bits); the
//! rows' hashes at +0x10 (u32, open addressing from `hash % capacity`, 0 empty), each row's bit at +0x18 (a byte),
//! and the capacity at +0x24. A reader ORs the masks of the entries whose count is not 0 and tests a row's bit.
//!
//! **The layers** (the event action `OneShotSetLayerVisible`, f_82959180): the names at
//! `[Location::pause_layerNames]` + 0x38, 32 lists (+0x08 + 8 * i, live where bit i of +0x108 is set), each with its
//! capacity at +0x00, its hashes (u32, sorted) at +0x08, its count at +0x10 and the layer's index at +0x38; the layer
//! is that index in `[Location::pause_layerList]`'s array (+0x28, the count at +0x20), and is shown while bit 0 of
//! its u16 at +0x88 is set. The action takes the layer's lock and sets that bit.

use crate::mem::Field;

/// The pause type `DebugPause` (MurmurHash3 of its name, as the game names it): the developers' own, which stops the
/// actors and the game's timers and keeps the 3D drawn.
pub const DEBUG_PAUSE: u32 = 0x2d67_e2da;
/// The row `Camera` of the pause table.
pub const ROW_CAMERA: u32 = 0x06c4_2abf;
/// The layer `Layer2D` (`OneShotSetLayerVisible`'s Layer parameter): the game's 2D UI.
pub const LAYER_2D: u32 = 0x450f_9d67;

/// A pause table or a row table larger than this is not one.
pub const PAUSE_TYPES_MAX: u32 = 4096;
/// A layer names' list larger than this is not one.
pub const LAYER_NAMES_MAX: u32 = 4096;

/// In the pause manager: its count of pause types.
pub const MGR_COUNT: Field<u32> = Field::new(0x00);
/// ... their entries.
pub const MGR_ENTRIES: Field<u64> = Field::new(0x08);
/// ... the rows' hashes (u32 each).
pub const MGR_ROW_KEYS: Field<u64> = Field::new(0x10);
/// ... each row's bit (a byte each, by the hash's slot).
pub const MGR_ROW_BITS: Field<u64> = Field::new(0x18);
/// ... the rows' table's capacity.
pub const MGR_ROW_CAP: Field<u32> = Field::new(0x24);

/// A pause type's entry's size.
pub const ENTRY_SIZE: u64 = 0x20;
/// In an entry: the type's hash.
pub const ENTRY_HASH: Field<u32> = Field::new(0x08);
/// In an entry: the rows it stops, a 128-bit mask (four u32 words from here).
pub const ENTRY_MASK_AT: u64 = 0x0c;
/// In an entry: its count of requests (the low 31 bits, as the release's compare-and-swap loop keeps them).
pub const ENTRY_COUNT: Field<u32> = Field::new(0x1c);
/// The count's bits.
pub const ENTRY_COUNT_MASK: u32 = 0x7fff_ffff;

/// In `[Location::pause_layerNames]`: the layers' names (a pointer).
pub const NAMES: Field<u64> = Field::new(0x38);
/// In the names: the first of the 32 lists (a pointer each, 8 bytes apart).
pub const NAMES_LISTS_AT: u64 = 0x08;
/// How many lists the names have.
pub const NAMES_LISTS: u32 = 32;
/// In the names: which lists are live (bit i: list i).
pub const NAMES_LIVE: Field<u32> = Field::new(0x108);
/// In a list: its capacity.
pub const LIST_CAP: Field<u32> = Field::new(0x00);
/// In a list: its hashes (u32 each, sorted).
pub const LIST_HASHES: Field<u64> = Field::new(0x08);
/// In a list: its count.
pub const LIST_COUNT: Field<u32> = Field::new(0x10);
/// In a list: the layer's index (s32).
pub const LIST_INDEX: Field<i32> = Field::new(0x38);
/// In `[Location::pause_layerList]`: the render layers' count.
pub const LAYERS_COUNT: Field<u32> = Field::new(0x20);
/// ... their array (a pointer to pointers).
pub const LAYERS_ARRAY: Field<u64> = Field::new(0x28);
/// In a render layer: its flags, bit 0 shown.
pub const LAYER_FLAGS: Field<u16> = Field::new(0x88);

/// `OneShotSetLayerVisible`'s parameters, laid out below the caller's stack as an event would hand them: their size.
pub const EVENT_SIZE: u64 = 0x80;
/// ... a pointer to the layer's name hash.
pub const EVENT_LAYER_PTR: Field<u64> = Field::new(0x20);
/// ... a pointer to the visibility's byte.
pub const EVENT_VISIBLE_PTR: Field<u64> = Field::new(0x28);
/// ... the layer's name hash itself (where [`EVENT_LAYER_PTR`] points).
pub const EVENT_LAYER: Field<u32> = Field::new(0x40);
/// ... the visibility itself, 1 shown (where [`EVENT_VISIBLE_PTR`] points).
pub const EVENT_VISIBLE: Field<u32> = Field::new(0x48);

// (an entry holds its fields: the mask's four words, then the count; the event's parameters fit their space)
const _: () = assert!(ENTRY_MASK_AT + 16 == ENTRY_COUNT.offset() && ENTRY_COUNT.offset() + 4 <= ENTRY_SIZE);
const _: () = assert!(EVENT_VISIBLE.offset() + 4 <= EVENT_SIZE);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_hash_as_the_game_names_them() {
        assert_eq!(crate::flags::hash(b"DebugPause"), DEBUG_PAUSE);
        assert_eq!(crate::flags::hash(b"Camera"), ROW_CAMERA);
        assert_eq!(crate::flags::hash(b"Layer2D"), LAYER_2D);
    }
}
