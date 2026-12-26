//! The layout of rays: the ray query object, as the game's own ground check (f_80e865e0) builds it on its stack.
//!
//! Offsets read from f_80e865e0 and the query's executor; nothing run yet (docs/dev/reference/world.md). The object is
//! [`QUERY_SIZE`] bytes: its vtable, the ray's start and end, a collision filter set from a preset of the game's table
//! and a layer, and outputs for the hit, its position, normal, fraction and distance. All offsets are from the
//! object's start.

/// The query object's size.
pub const QUERY_SIZE: u64 = 0x180;
/// Bytes left free between the caller's stack pointer and the object (the calls run below it).
pub const STACK_GAP: u64 = 0x40;
/// A class's vtable pointer is the vtable's address plus this (its first two words are the offset and the type info).
pub const VTABLE_PLUS: u64 = 0x10;

/// The query's vtable (`Location::rays_queryVtable` + [`VTABLE_PLUS`]).
pub const Q_VTABLE: u64 = 0x00;
/// The ray's start: three floats.
pub const Q_FROM: u64 = 0x08;
/// The ray's end: three floats.
pub const Q_TO: u64 = 0x14;
/// A byte, bit 0: it hit.
pub const Q_HIT: u64 = 0x20;
/// Where it hit: three floats.
pub const Q_POSITION: u64 = 0x24;
/// The surface's normal there: three floats.
pub const Q_NORMAL: u64 = 0x30;
/// The hit's fraction of the ray: a float, -1 before the cast.
pub const Q_FRACTION: u64 = 0x3c;
/// The distance to the hit: a float.
pub const Q_DISTANCE: u64 = 0x40;
/// The filter's address (it lies in the object, at [`Q_FILTER`]).
pub const Q_FILTER_PTR: u64 = 0x60;
/// A u32 1 (the ground check's).
pub const Q_ONE_90: u64 = 0x90;
/// A u32 1.
pub const Q_ONE_114: u64 = 0x114;
/// A byte: bit 2 set before the cast ([`Q_FLAGS_CAST`]); bit 3 set means "done", and the executor does nothing.
pub const Q_FLAGS: u64 = 0x118;
/// The collision filter: its vtable (`[Location::rays_filterVtableSlot]` + [`VTABLE_PLUS`]).
pub const Q_FILTER: u64 = 0x128;
/// The filter's u32 whose low 6 bits are the ray's layer.
pub const Q_FILTER_LAYER: u64 = 0x130;
/// The filter's u64 pair of the layers hit (from the preset), bits 14 and 15 cleared after it.
pub const Q_FILTER_MASK: u64 = 0x138;
/// The same pair again, before the preset fills them.
pub const Q_FILTER_MASK2: u64 = 0x148;
/// A u64 1.
pub const Q_ONE_158: u64 = 0x158;

/// The filter masks' two words before the preset fills them.
pub const MASK_INIT: [u64; 2] = [0x3f_ffff, 0x07ff_ffff_eeff_ffff];
/// The bits of the first mask word cleared after the preset (bits 14 and 15).
pub const MASK_CLEARED: u64 = 0xc000;
/// The layer's bits in [`Q_FILTER_LAYER`].
pub const LAYER_BITS: u32 = 0x3f;
/// The flags' bit set before the cast.
pub const Q_FLAGS_CAST: u8 = 4;

/// The game's preset for the scenery (`QueryPhysicsRayCastDistanceToGround`'s): this file's best guess from the
/// read, which a run has to confirm.
pub const PRESET_SCENERY: u32 = 48;
/// The ray's own layer, as the ground check sets it.
pub const RAY_LAYER: u32 = 3;

// ---- what a ray hits, and what it hit (read and run on the build: docs/dev/reference/world.md, "Kinds")

/// The collision group the ray passes through (an actor's, `ignore`): a u32 in the query (f_80e86ac0's field).
pub const Q_GROUP: u64 = 0x94;
/// A byte: the group's flag (the actor's bodies' `+9 & 0xf0`, set).
pub const Q_GROUP_FLAG: u64 = 0x98;
/// The hit body's handle: a u64, all ones before a hit.
pub const Q_BODY: u64 = 0x120;
/// The filter's u32 of the group passed through.
pub const Q_FILTER_GROUP: u64 = 0x134;
/// The filter's layer word's bit set with a flagged group.
pub const LAYER_GROUP_FLAG: u32 = 0x1000;
/// The sub-layers the game's own rays hit: the filter's second mask word.
pub const SUBLAYERS: u64 = 0x07ff_ffff_eeff_ffff;
/// The preset the filter is set from before its entity layers are set by kind: 48, every layer.
pub const PRESET_ALL: u32 = 48;

/// The entity layers of each kind of thing (the filter's first mask word, a bit a layer, in the binary's order: Object,
/// SmallObject, GroundObject, Player, Character, Water, GroundHighRes (+Smooth, +Rough), GroundStaticTree, ...), each
/// checked in a run against things of that kind.
pub const LAYERS_GROUND: u64 = 0x2803c0;
/// Object, SmallObject, GroundObject: doors, chests, pots, rocks.
pub const LAYERS_OBJECT: u64 = 0x7;
/// Character: enemies and people.
pub const LAYERS_CHARACTER: u64 = 1 << 4;
/// Player: Hero.
pub const LAYERS_PLAYER: u64 = 1 << 3;
/// Water: its surface.
pub const LAYERS_WATER: u64 = 1 << 5;

/// A rigid body's `+0x78 -> +8`: its handle, as a hit reports it (f_8121dd00).
pub const BODY_HANDLE: u64 = 0x78;
/// A rigid body's `+0x150`: its collision info, whose `+0xc` is its group and `+9 & 0xf0` its flag (f_803f2dd0).
pub const BODY_GROUP_INFO: u64 = 0x150;
/// The group's u32 in the collision info.
pub const INFO_GROUP: u64 = 0xc;
/// The flag's byte in the collision info.
pub const INFO_FLAG: u64 = 9;
/// A character controller's own body (`+0x20`), and its driver (`+0x10`) whose `+0x108` is the body it drives.
pub const CONTROLLER_BODY: u64 = 0x20;
/// See [`CONTROLLER_BODY`].
pub const CONTROLLER_DRIVER: u64 = 0x10;
/// See [`CONTROLLER_BODY`].
pub const DRIVER_BODY: u64 = 0x108;

// ---- every hit along a ray: the game's own every-hit ray query (f_83010ac0 makes one; f_83010540, which finds the
// water's surface and the ground under it, builds it on its stack, casts it with the executor and reads its hits)

/// The every-hit ray query's size: the ray query's fields as above, then its hit list built in its own buffer.
pub const ALL_SIZE: u64 = 0xed0;
/// The query's hit list (a pointer): set by its constructor, which makes the list in the query's own buffer.
pub const Q_HITS: u64 = 0x68;
/// The query's mode (a u32): 0 its nearest hit (Havok's closest-hit collector), 1 every hit (Havok's all-hits
/// collector, each hit made a record and added to [`Q_HITS`]). Its constructor sets 1 once it has a list.
pub const Q_MODE: u64 = 0x8c;
/// The mode of every hit.
pub const Q_MODE_ALL: u32 = 1;
/// The hit list's mode (a u32 at its +0xa0): 1 as the constructor makes it, its hits a count at [`HITS_COUNT`] and
/// 16-byte entries (a record, a flag byte) at [`HITS_ENTRIES`]. The game's reader reads them so for any mode but 2.
pub const HITS_MODE: u64 = 0xa0;
/// See [`HITS_MODE`].
pub const HITS_COUNT: u64 = 8;
/// See [`HITS_MODE`].
pub const HITS_ENTRIES: u64 = 0x28;
/// The hit list's capacity (a u32): the constructor's list holds 128.
pub const HITS_CAPACITY: u64 = 0x20;
/// A hit list's own vtable +0x10, its clear (the game's reader calls it as it lets the query go): records let go.
pub const HITS_CLEAR: u64 = 0x10;
/// A hit's record (f_804e9830 writes it: the shape query's collector holds the same): its point (on what was hit with
/// the entry's flag bit 0), normal, the cast's fraction, the distance (along the ray, or the distance a shape went;
/// an overlap's: 0, its depth), the game reader's skip bits, and its rigid body (+0x68 with the flag's bit 0, else
/// +0x60).
pub const CT_POINT: u64 = 0x00;
/// See [`CT_POINT`].
pub const CT_NORMAL: u64 = 0x18;
/// See [`CT_POINT`].
pub const CT_FRACTION: u64 = 0x50;
/// See [`CT_POINT`].
pub const CT_DEPTH: u64 = 0x54;
/// See [`CT_POINT`]: a u16, bit 2 skipped, bit 11 no body.
pub const CT_FLAGS: u64 = 0x5c;
/// See [`CT_POINT`].
pub const CT_BODY: u64 = 0x60;
/// See [`CT_POINT`].
pub const CT_BODY_SIDE: u64 = 0x68;
/// A hit list's entries read, at most.
pub const HITS_READ_MAX: u32 = 1024;
/// A rigid body's collision info's own layer word (bits 0 to 5 its layer; as f_83234700 reads the sub-layer, and the
/// game's every-hit reader the water's layer, 5).
pub const INFO_LAYER: u64 = 8;

const _: () = assert!(Q_FILTER_PTR + 8 <= Q_ONE_90 && Q_FILTER > Q_FLAGS, "the filter's pointer and the filter apart");
const _: () = assert!(
    Q_HITS == Q_FILTER_PTR + 8 && Q_MODE + 4 == Q_ONE_90,
    "the list after the filter's pointer, the mode before the 1"
);

// ---- the shape query (the game's AI's sphere query, f_82ac68d0, builds one on its stack as this does)

/// The shape query object's size.
pub const SQ_SIZE: u64 = 0x12d0;
/// Bytes below the query for the builders' vectors (a capsule's two caps' centres, a box's half extents).
pub const SQ_ARGS: u64 = 0x40;
/// The shape the query sweeps (the builder leaves it at [`SQ_HOLDER`] + 8).
pub const SQ_SHAPE: u64 = 0x08;
/// The sweep's start: three floats.
pub const SQ_FROM: u64 = 0x10;
/// The sweep's end: three floats (an overlap's: the start).
pub const SQ_TO: u64 = 0x1c;
/// The collector of the hits: a pointer to a hit list as the every-hit ray query's ([`HITS_COUNT`], [`HITS_ENTRIES`]),
/// each hit a record ([`CT_POINT`]) whose distance is the one the shape went (an overlap's: 0, its depth).
pub const SQ_COLLECTOR: u64 = 0x70;
/// The groups passed through: 8 bytes each (the group, its flag byte), their count at [`SQ_PASS_COUNT`].
pub const SQ_PASS: u64 = 0x8c;
/// See [`SQ_PASS`].
pub const SQ_PASS_COUNT: u64 = 0x10c;
/// The groups passed through, at most.
pub const SQ_PASS_MAX: u32 = 16;
/// The flags (a u16): the game's sphere query's ([`SQ_FLAGS_GAME`]), and [`SQ_FLAG_CLOSEST`] for an overlap.
pub const SQ_FLAGS: u64 = 0x110;
/// The game's own sphere query's flags.
pub const SQ_FLAGS_GAME: u16 = 0xc;
/// With no length: Havok's closest points (an overlap) in place of a sweep.
pub const SQ_FLAG_CLOSEST: u16 = 0x80;
/// The closest points' reach: a float.
pub const SQ_REACH: u64 = 0x11c;
/// The filter's own layer word, as the ray's ([`RAY_LAYER`], [`LAYER_GROUP_FLAG`]).
pub const SQ_OWN_LAYER: u64 = 0x128;
/// The filter's group passed through.
pub const SQ_GROUP: u64 = 0x12c;
/// The filter's entity layers (the ray's first mask word).
pub const SQ_LAYERS: u64 = 0x130;
/// The builder's holder: the shape at +8.
pub const SQ_HOLDER: u64 = 0xec0;
/// The query's mode: its nearest hit.
pub const SQ_MODE_NEAREST: u64 = 0;
/// The query's mode: every hit.
pub const SQ_MODE_ALL: u64 = 2;
/// A query class's destructor, at its vtable + this (checked against the build's before a query is made).
pub const SQ_CLASS_FREE: u64 = 0x58;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_is_inside_the_object() {
        for end in [Q_TO + 12, Q_NORMAL + 12, Q_DISTANCE + 4, Q_FILTER_MASK2 + 16, Q_ONE_158 + 8] {
            assert!(end <= QUERY_SIZE, "{end:#x}");
        }
    }
}
