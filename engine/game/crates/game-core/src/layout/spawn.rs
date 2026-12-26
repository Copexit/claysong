//! The layout of the actor spawner (pull request #68's, co-op): an actor's fields it checks and places, the cells a
//! create request is made in, the play gate's flags, and a despawn's respawn record.
//!
//! The functions are named locations (`spawn.create` ... `spawn.respawnSet`); the data they read are the named
//! locations `spawn.actorMgr` (holds the actor manager), `spawn.actorSys` (its +0x458 the queue of pending creates),
//! `spawn.matchVtable` and `spawn.emptyText`.

use crate::mem::Field;

/// The one game build whose spawner this is (#68's PLAYERS_BUILD).
pub const BUILD: &str = "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348";

// ---- an actor's fields (#68's A_*) ----

/// Its number (u32), noted at the take. (also layout::actors ID)
pub const ACTOR_ID: Field<u32> = Field::new(0x18);
/// Its state (u32): 3 made, 4 in the map. (also layout::actors)
pub const ACTOR_STATE: Field<u32> = Field::new(0x2c);
/// The state of an actor made.
pub const STATE_MADE: u32 = 3;
/// The state of an actor in the map.
pub const STATE_IN_MAP: u32 = 4;
/// Its actor file's name: a pointer to the text. (also layout::actors)
pub const ACTOR_FILE: Field<u64> = Field::new(0x260);
/// Its second copy of the position (three floats) ...
pub const ACTOR_POS2: u64 = 0x2ec;
/// ... and of the rotation (nine floats).
pub const ACTOR_ROT2: u64 = 0x2f8;
/// Its position (three floats). (also layout::actors)
pub const ACTOR_POS: u64 = 0x31c;
/// Its rotation (nine floats, by rows). (also layout::actors)
pub const ACTOR_ROT: u64 = 0x328;
/// The actor's bytes that must be mapped before it is touched.
pub const ACTOR_SIZE: u64 = 0x400;
/// The actor's serial (u32): the game's own number for it, never reused. (also layout::actors) Past [`ACTOR_SIZE`]:
/// read on its own, each read checked.
pub const ACTOR_SERIAL: Field<u32> = Field::new(0x458);

// ---- a slot's cells in guest memory (#68's B_*: the create's x1 points at the name's pointer, x3 at the request
// cell, x2 at the placement) ----

/// The pointer to the actor file's name.
pub const BLOCK_NAME: u64 = 0x00;
/// The cell the game puts its request into.
pub const BLOCK_REQUEST: u64 = 0x08;
/// The outcome word the create writes.
pub const BLOCK_OUTCOME: u64 = 0x10;
/// The placement.
pub const BLOCK_PLACE: u64 = 0x20;
/// The matcher a pending create is found by: its vtable, then the request cell's address.
pub const BLOCK_MATCHER: u64 = 0xc0;
/// The name's text.
pub const BLOCK_TEXT: u64 = 0xd0;
/// One slot's cells.
pub const BLOCK_SIZE: u64 = 0x120;
/// The placement's matrix cells, after every slot's.
pub const SCRATCH_SIZE: u64 = 0x40;

// ---- the placement's fields (from its start) ----

/// The position (three floats).
pub const PLACE_POS: u64 = 0x00;
/// The rotation (nine floats).
pub const PLACE_ROT: u64 = 0x0c;
/// The scale (three floats: 1).
pub const PLACE_SCALE: u64 = 0x30;
/// A text pointer: the game's empty text.
pub const PLACE_TEXT: u64 = 0x40;
/// A byte 1, as the game's own node that makes an actor in play sets it.
pub const PLACE_IN_PLAY: u64 = 0x98;

/// Of the actor system (the named location `spawn.actorSys` holds it): the queue of pending creates.
pub const ACTOR_SYS_QUEUE: Field<u64> = Field::new(0x458);
/// A request's bytes that must be mapped before it is read.
pub const REQUEST_SIZE: u64 = 0x30;
/// A request's first word: its state in the low 16 bits.
pub const REQUEST_STATE: Field<u32> = Field::new(0);
/// The request's state: made (then taken).
pub const REQUEST_MADE: u32 = 3;
/// ... given up (dropped).
pub const REQUEST_GIVEN_UP: u32 = 4;
/// ... failed (cancelled): 5 and 6.
pub const REQUEST_FAILED: [u32; 2] = [5, 6];

/// How far below the hook's stack pointer the calls run (aligned down to 16): below what the hook's function holds
/// under its stack pointer (#68).
pub const CALL_BELOW_STACK: u64 = 0x100;

// ---- the gate (#68's flags) ----

/// UInt: the save's total play time, in seconds.
pub const F_PLAY_CLOCK: u32 = 0xe573_f564;
/// Bool: a save is being loaded.
pub const F_LOADING: u32 = 0xf5de_ef0a;
/// Bools: a scene change is in progress (#68's transition flags, not saved).
pub const F_TRANSITIONS: [u32; 4] = [0x9a95_06e7, 0xf863_3c7f, 0xf969_89b6, 0xe19d_fdd6];

// ---- a despawn's respawn record ----

/// The actor's respawn record: its u32 +0x14's bit 3, its key at +0x88 (crate::flags::actor_placement_id reads
/// exactly these).
pub const ACTOR_RESPAWN: Field<u64> = Field::new(0x3d8);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cells_do_not_overlap() {
        const { assert!(BLOCK_PLACE + PLACE_IN_PLAY < BLOCK_MATCHER) }
        const { assert!(BLOCK_MATCHER + 16 <= BLOCK_TEXT) }
        const { assert!(BLOCK_TEXT + 64 <= BLOCK_SIZE, "an actor file's name, its NUL included") }
        // (the fields the spawner reads and writes once the actor's first bytes are mapped; the serial, past them, is
        // read on its own and checked, as the C's game_peek_at reads it)
        const { assert!(ACTOR_ROT + 36 <= ACTOR_SIZE && ACTOR_ROT2 + 36 <= ACTOR_POS) }
        assert!(ACTOR_RESPAWN.offset() + 8 <= ACTOR_SIZE);
    }
}
