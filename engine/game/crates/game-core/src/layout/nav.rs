//! The layout of the navmesh's closest-point request, as the game's own callers build it on their stack (the AI node
//! QueryGetClosestNavMeshPoint's f_80545ca0, the movement code's f_80855f80, f_8041dc20) for the call
//! `Location::nav_closest` (f_80542dc0: x0 the navmesh manager, x1 the request, x2 the point out, x3 0).
//!
//! Offsets read from those callers and from f_80542dc0, which copies them into the query it hands the manager's query
//! object (docs/dev/reference/nav.md). The request is [`REQ_SIZE`] bytes; the point out, three floats.

/// The request's size (its last field is a 16-bit word at [`REQ_FLAGS`]).
pub const REQ_SIZE: u64 = 0x30;
/// Bytes left free between the caller's stack pointer and the request and the point (the call runs below them).
pub const STACK_GAP: u64 = 0x40;

/// The asker's character type, a signed 32-bit index into the map's character types (an actor's path-finding
/// component's `+0xc0`): its radius and the materials it may stand on.
pub const REQ_TYPE: u64 = 0x00;
/// The position: three floats.
pub const REQ_POS: u64 = 0x04;
/// How far to look, in metres, along the ground and up and down alike: a float.
pub const REQ_RADIUS: u64 = 0x10;
/// A face filter: 0 for the game's default (the call puts its own, `0x84eaeea0`, in its place).
pub const REQ_FILTER: u64 = 0x18;
/// The asker's own navmesh object, whose cuts the query passes over: 0 for none.
pub const REQ_OBJECT: u64 = 0x20;
/// 16 bits of flags, 0 as the AI node gives them.
pub const REQ_FLAGS: u64 = 0x28;

/// The point out's size: three floats (the call writes 12 bytes).
pub const OUT_SIZE: u64 = 0x10;

const _: () = assert!(REQ_FLAGS + 2 <= REQ_SIZE && REQ_POS + 12 == REQ_RADIUS);
