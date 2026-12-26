//! The layout of an actor's animation controller: its slots (the layers its animations play in), the animation state
//! playing in each, each slot's speed and cross-fade, and the controller's named variables.
//!
//! Read from the lifted code and the running game, build e0f3ccfa (docs/dev/reference/actors.md#animations says how
//! sure each part is):
//!
//! - from an actor, its components (`actors::COMPONENTS`), their +0x40 an animation sequence component, its +0x18 an
//!   info object and that one's +0x18 the **controller**. The controller's methods are plain functions of it;
//! - a controller holds its slot count (i32) at +0x18 and its slots' records at +0x20, [`SLOT_STRIDE`] bytes each, a
//!   record's first word the pointer to the **slot object**;
//! - a slot object holds the playing animation state's name at +0x10 (a pointer to NUL-ended text, the game's
//!   resource memory or the engine's own interned names), its speed (f32, 1 normal) at +0xd4 and its cross-fade in
//!   game frames (f32, -1 none) at +0xe4;
//! - the controller's frame step in game frames (f32, 1 at full speed) is at +0x124;
//! - the info object is a **registry** of controllers (a count at +0x08, their array at +0x10): the game searches them
//!   last to first for a state's name. Each controller names its **state graph** (+0x48), a resource whose sorted state
//!   names (NUL-ended text in the resource's pool, not hashes) are what a play looks up. A graph is **simple** (its vtable is the named location `anim.graph`: a blob at +0x10, the resource header at
//!   the blob's +0x08, the states' records at its +0x10) or **composite** (`anim.graphParts`: its simple graphs in
//!   128-byte parts at +0x20, a count at +0x18). Any state of a slot's graph plays on that slot: no state names its layer;
//! - the controller's variables (the animation graph's blackboard, +0x40) are set by name through three setters of
//!   the game's own (integer, float, boolean), each answering 1 when the variable exists.

use crate::mem::Field;

/// The one game build whose animation controller this is.
pub const BUILD: &str = "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348";

// ---- from an actor to its controller ----

/// Of the components: the animation sequence component.
pub const COMPONENTS_ANIMATION: Field<u64> = Field::new(0x40);
/// Of the animation sequence component: its info object.
pub const COMPONENT_INFO: Field<u64> = Field::new(0x18);
/// Of the info object: the controller now current.
pub const INFO_CONTROLLER: Field<u64> = Field::new(0x18);
/// Of the info object: how many controllers it holds (i32).
pub const INFO_COUNT: Field<i32> = Field::new(0x08);
/// Of the info object: its controllers (pointers), searched last to first.
pub const INFO_CONTROLLERS: Field<u64> = Field::new(0x10);
/// The most controllers a registry is read with.
pub const REGISTRY_MAX: i32 = 16;

// ---- the controller ----

/// Of the controller: its slot count (i32).
pub const CONTROLLER_SLOT_COUNT: Field<i32> = Field::new(0x18);
/// Of the controller: its slots' records.
pub const CONTROLLER_SLOTS: Field<u64> = Field::new(0x20);
/// A slot record's bytes.
pub const SLOT_STRIDE: u64 = 72;
/// Of the controller: the frame's step in game frames (f32).
pub const CONTROLLER_STEP: Field<f32> = Field::new(0x124);
/// The most slots a controller is read with (more: not a controller).
pub const SLOTS_MAX: i32 = 32;
/// Of the controller: its variables.
pub const CONTROLLER_VARIABLES: Field<u64> = Field::new(0x40);
/// Of the controller: its state graph.
pub const CONTROLLER_GRAPH: Field<u64> = Field::new(0x48);

// ---- a state graph ----

/// Of a simple graph: its blob.
pub const GRAPH_BLOB: Field<u64> = Field::new(0x10);
/// Of the blob: the resource header.
pub const BLOB_HEADER: Field<u64> = Field::new(0x08);
/// Of the blob: the states' records, [`STATE_STRIDE`] bytes each, the name's offset in the pool first (i32).
pub const BLOB_STATES: Field<u64> = Field::new(0x10);
/// A state record's bytes.
pub const STATE_STRIDE: u64 = 192;
/// Of a state record: the offset of the name of the state it goes on to (i32, a pool offset as the first word is).
pub const STATE_NEXT: u64 = 48;
/// Of the header: the state count (i32), more than the states: the first words of the records past them are no names'.
pub const HEADER_COUNT: Field<i32> = Field::new(0x0c);
/// Of the header: the offset of the string pool (i32), from the header.
pub const HEADER_POOL: Field<i32> = Field::new(0x3c);
/// The most states a graph is read with.
pub const STATES_MAX: i32 = 8192;
/// Of a composite graph: its part count (i32).
pub const GRAPH_PART_COUNT: Field<i32> = Field::new(0x18);
/// Of a composite graph: its parts.
pub const GRAPH_PARTS: Field<u64> = Field::new(0x20);
/// A part's bytes: its graph (a pointer) first.
pub const PART_STRIDE: u64 = 128;
/// The most parts a composite graph is read with.
pub const PARTS_MAX: i32 = 64;

// ---- a slot object ----

/// Of a slot object: the playing animation state's name, a pointer to NUL-ended text.
pub const SLOT_NAME: Field<u64> = Field::new(0x10);
/// Of a slot object: its speed (f32, 1 normal).
pub const SLOT_RATE: Field<f32> = Field::new(0xd4);
/// Of a slot object: its cross-fade in game frames (f32, -1 none).
pub const SLOT_BLEND: Field<f32> = Field::new(0xe4);

/// A name's most bytes less one (printable ASCII, no space).
pub const NAME_MAX: usize = 64;
