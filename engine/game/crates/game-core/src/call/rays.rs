//! Calls into the game for rays and shapes: the ray query's filter set from a preset, its executor, the every-hit
//! query made and its hit list let go; the shape query made, given its shape, run and let go.
//!
//! They run on the physics step's own thread (the `physics.stepped` sites), on the stack below the query object, which
//! lies below the thread's own stack.

use crate::call::{self, Caller, GameCallError};
use crate::locations::Location;

/// A collision filter at `filter` set from the game's preset `preset` (x0 the filter, w1 the preset), running on the
/// stack at `sp`.
pub fn filter_init(caller: &mut impl Caller, sp: u64, filter: u64, preset: u32) -> Result<u64, GameCallError> {
    call::at_sp(caller, Location::rays_filterInit, sp, &[filter, u64::from(preset)])
}

/// The query at `query` cast (x0 the query), running on the stack at `sp`: w0 says whether it hit.
pub fn execute(caller: &mut impl Caller, sp: u64, query: u64) -> Result<u64, GameCallError> {
    call::at_sp(caller, Location::rays_execute, sp, &[query])
}

/// The game's every-hit ray query made at `query` (x0 the query, w1 its own layer, w2 its sub-layer, w3 0), its hit
/// list in its own buffer, running on the stack at `sp`.
pub fn all_init(caller: &mut impl Caller, sp: u64, query: u64, layer: u32) -> Result<u64, GameCallError> {
    call::at_sp(caller, Location::rays_allInit, sp, &[query, u64::from(layer), 0, 0])
}

/// A hit list's records let go (x0 the list: its vtable's +0x10), running on the stack at `sp`.
pub fn hits_clear(caller: &mut impl Caller, sp: u64, list: u64) -> Result<u64, GameCallError> {
    call::at_sp(caller, Location::rays_hitsClear, sp, &[list])
}

/// A shape query at `query` made by the game's constructor (x0 the query, then 0, the mode, its own layer, its
/// sub-layer, 1, 0), running on the stack at `sp`.
pub fn shape_init(caller: &mut impl Caller, sp: u64, query: u64, mode: u64, layer: u64) -> Result<u64, GameCallError> {
    call::at_sp(caller, Location::shapes_queryInit, sp, &[query, 0, mode, layer, 0, 1, 0])
}

/// A shape built by `build` (one of the shapes' builders) into the holder, with up to two vectors' addresses; a
/// sphere's or a capsule's radius goes in s0, which the caller sets.
pub fn shape_build(caller: &mut impl Caller, build: Location, sp: u64, args: &[u64]) -> Result<u64, GameCallError> {
    call::at_sp(caller, build, sp, args)
}

/// The shape query at `query` run (x0 the query): its hits in its collector.
pub fn shape_execute(caller: &mut impl Caller, sp: u64, query: u64) -> Result<u64, GameCallError> {
    call::at_sp(caller, Location::shapes_execute, sp, &[query])
}

/// The shape query at `query` let go by its class's destructor `free` (the shape's too).
pub fn shape_free(caller: &mut impl Caller, free: Location, sp: u64, query: u64) -> Result<u64, GameCallError> {
    call::at_sp(caller, free, sp, &[query])
}
