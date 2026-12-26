//! The mods' skipped events: the records the opening sites read (docs/dev/reference/hooks.md's opening sites).

use crate::mem::Field;

/// opening.request: the event's name pointer, at the request's argument (x1) + 6800.
pub const REQUEST_NAME: Field<u64> = Field::new(6800);
/// opening.timeline: bit 0 of the player's +0xf25, the hold the event's timelines would have let go; cleared for a
/// skipped timeline.
pub const PLAYER_HOLD: Field<u8> = Field::new(0xf25);
/// The hold's bit.
pub const PLAYER_HOLD_BIT: u8 = 1;
/// An event's name, its NUL included.
pub const NAME_CAP: usize = 80;
/// Names in one table.
pub const SKIPS_MAX: usize = 256;
