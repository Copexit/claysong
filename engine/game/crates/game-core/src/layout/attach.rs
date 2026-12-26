//! The layout of the game's model bind (an actor fixed to a bone of another) and of the request attach builds for it.
//!
//! Read from the lifted code of build e0f3ccfa, not run (docs/dev/reference/actors.md#attaching):
//!
//! - an actor's ModelBind component is its components' +0x18 (its class: the named location
//!   `attach.modelBindVtable`, the vtable its constructor f_83b3d8a0 stores; a subclass, with its own set-up and calc,
//!   is not taken). It keeps the bound parent as an actor connection at +0x70 (+0x78 the parent's handle object, +0x80 the
//!   parent's id, -1 while nothing is bound), the bone's name in a buffer at +0x88 (its capacity at +0x90), the bind
//!   type at +0x1a0 and flags at +0x1a4, and the offset from the bone as a 3x4 matrix by rows at +0x40..+0x6f. Its
//!   per-frame calc (vtable +0xf8, f_83b3dea0) resolves the bone by name once (into +0x38; 0xffff: not yet) and gives
//!   the child's transform as the bone's world matrix times the offset;
//! - the action OneShotModelBindSetModelBind (f_829108c0) builds a request on its stack and hands it to the bind's set
//!   (component, request), which clears any old bind first and then reads the request's fields below;
//! - an actor connection is the engine's stale-handle test: its handle object's +0x48 must still be the id and its +0x40 the
//!   actor, whose state (+0x2c) is not 7 to 11 (being torn down).

use crate::mem::Field;

/// The one game build whose model bind this is.
pub const BUILD: &str = "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348";

/// Of the components: the ModelBind component. (also layout::actors)
pub const MODELBIND: Field<u64> = Field::new(0x18);
/// Of the ModelBind: its class's vtable (the word at +0; the named location `attach.modelBindVtable`).
pub const MODELBIND_VTABLE: Field<u64> = Field::new(0);
/// Of the ModelBind: its connection to the parent ...
pub const MODELBIND_CONNECTION: u64 = 0x70;
/// ... the parent's handle object ...
pub const MODELBIND_HANDLE: Field<u64> = Field::new(0x78);
/// ... the parent's id; `u32::MAX` while nothing is bound.
pub const MODELBIND_ID: Field<u32> = Field::new(0x80);
/// Of the ModelBind: the bone's index once the calc resolved its name (u16); [`BONE_UNRESOLVED`] not yet.
pub const MODELBIND_BONE: Field<u16> = Field::new(0x38);
/// The bone index while the calc has not found a bone of that name (or not run yet).
pub const BONE_UNRESOLVED: u16 = 0xffff;

/// An actor's id (u32), as its links keep it. (also layout::actors)
pub const ACTOR_ID: Field<u32> = Field::new(0x18);
/// An actor's state (u32): 7 to 11 while it is torn down. (also layout::actors)
pub const ACTOR_STATE: Field<u32> = Field::new(0x2c);
/// An actor's handle object: +0x40 the actor, +0x48 its id. (also layout::actors)
pub const ACTOR_HANDLE: Field<u64> = Field::new(0x1b0);
/// A handle object's actor. (also layout::actors)
pub const HANDLE_ACTOR: Field<u64> = Field::new(0x40);
/// A handle object's id. (also layout::actors)
pub const HANDLE_ID: Field<u32> = Field::new(0x48);

/// The named location `attach.connectionClass` holds a pointer; that plus this is an actor connection's class, as the action
/// makes its empty one.
pub const CONNECTION_CLASS_OFFSET: u64 = 0x10;

// ---- a slot's cells in guest memory: the request the game reads, the parent's connection, the bone's name ----

/// The request, at the start of the slot's cells.
pub const BLOCK_REQUEST: u64 = 0x00;
/// The parent's actor connection.
pub const BLOCK_CONNECTION: u64 = 0xa0;
/// The bone's name.
pub const BLOCK_BONE: u64 = 0xc0;
/// One slot's cells.
pub const BLOCK_SIZE: u64 = 0x100;

// ---- the request's fields (the bind's set reads these) ----

/// A holder, 0.
pub const REQ_HOLDER: usize = 0x00;
/// A pointer to the actor connection to the parent.
pub const REQ_CONNECTION: usize = 0x08;
/// A second, empty connection: its class ...
pub const REQ_EMPTY: usize = 0x10;
/// ... its actor (0) ...
pub const REQ_EMPTY_ACTOR: usize = 0x18;
/// ... its id (`u32::MAX`) ...
pub const REQ_EMPTY_ID: usize = 0x20;
/// ... and its byte (1).
pub const REQ_EMPTY_FLAG: usize = 0x24;
/// A pointer to the bone's name ...
pub const REQ_BONE: usize = 0x28;
/// ... and 1 to set it.
pub const REQ_SET_BONE: usize = 0x30;
/// The bind type (u32; 7 leaves it unchanged).
pub const REQ_TYPE: usize = 0x38;
/// A flag (bit 0 of the component's +0x1a4) ...
pub const REQ_FLAG: usize = 0x3c;
/// ... and 1 to set it.
pub const REQ_SET_FLAG: usize = 0x3d;
/// The offset from the bone: a 3x4 by rows, twelve floats (NaN at its first: unchanged, the action's choice).
pub const REQ_OFFSET: usize = 0x40;
/// A rotation the set reads: NaN.
pub const REQ_ROT: usize = 0x70;
/// A translation the set reads: NaN.
pub const REQ_TRANS: usize = 0x7c;
/// A check byte: 1.
pub const REQ_CHECK: usize = 0x88;
/// A scale the set reads: NaN.
pub const REQ_SCALE: usize = 0x8c;
/// The request's bytes.
pub const REQ_SIZE: usize = 0x90;

// ---- an actor connection's fields, as the slot's parent connection is made ----

/// Its class.
pub const CONNECTION_CLASS: usize = 0x00;
/// Its handle object.
pub const CONNECTION_HANDLE: usize = 0x08;
/// Its id (u32; `u32::MAX` while empty).
pub const CONNECTION_ID: Field<u32> = Field::new(0x10);
/// Its bytes.
pub const CONNECTION_SIZE: usize = 0x18;

/// How far below the site's stack pointer the calls of a child's update run (aligned down to 16): below what the
/// site's function holds there.
pub const CALL_BELOW_STACK: u64 = 0x100;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cells_do_not_overlap() {
        assert!(BLOCK_REQUEST + REQ_SIZE as u64 <= BLOCK_CONNECTION);
        assert!(BLOCK_CONNECTION + CONNECTION_SIZE as u64 <= BLOCK_BONE);
        const { assert!(BLOCK_BONE + 64 <= BLOCK_SIZE, "a bone's name, its NUL included") }
        const { assert!(REQ_OFFSET + 48 <= REQ_ROT) }
        const { assert!(REQ_SCALE + 4 <= REQ_SIZE) }
    }
}
