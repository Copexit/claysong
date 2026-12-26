//! The layout the answered behaviour-tree queries read (build e0f3ccfa; each function read, its sites' entries for the
//! build in `game/sites/sites.toml`).
//!
//! A query node's main function (its vtable +0xa0) reads its actor at node +8 -> +8 -> +0x1f0 and stores its answer
//! through the pointer at node +0x20 (masked with ~3), after a compare with the answer before it (a change calls a
//! notifier with the game's own value). The functions are the named locations `queries.dead`, `queries.thrown` and
//! `queries.put`:
//!
//! - DEAD, QueryDeathIsDead (f_808541b0): the death component's (components +0x1c0) flags +0x20, dead when
//!   `flags & 0xe` and `flags & 0x6000 != 0x2000`; a byte stored at +0x74. An actor without a death component never
//!   reaches the store: not answered.
//! - THROWN, QueryLiftableIsThrownState (f_82a6b220): the liftable component active and its state 6; a byte stored at
//!   +0x8c. Without a liftable component the output stays the false it stored first: not answered.
//! - PUT, QueryLiftableIsPutState (f_82a6aeb0): active and state 8 or 9 (putting away, put away); the answer in w1 at
//!   +0x40, on the way to the shared setter (every path, an actor without a liftable component too: 0).

use crate::mem::Field;

/// The one game build whose queries these are.
pub const BUILD: &str = "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348";

/// A node's +8 -> +8 -> +0x1f0 is its actor: the first two steps ... (also layout::actors)
pub const NODE_OWNER: Field<u64> = Field::new(0x08);
/// ... and the last. (also layout::actors)
pub const OWNER_ACTOR: Field<u64> = Field::new(0x1f0);
/// An actor's components. (also layout::actors)
pub const ACTOR_COMPONENTS: Field<u64> = Field::new(0x270);
