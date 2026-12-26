//! Calls into the game for the spawner (crate::spawn), #68's routines, with the same arguments in the same order. All
//! but [`respawn_set_own`] are made from Hero's own update, on the stack at `sp`: what a routine reads from its stack
//! the caller puts at `sp` first.

use super::{Caller, GameCallError, func};
use crate::locations::Location;

/// The create request (f_80392a70): the actor manager, the address of the file name's pointer, a placement, the cell
/// the game puts its request into, 1, then 0, 0, 0; on the stack a byte 0, a pointer to an outcome word, 0. Its x0:
/// bit 0 set when the game took the request.
pub fn create(
    caller: &mut impl Caller,
    sp: u64,
    manager: u64,
    name: u64,
    place: u64,
    request: u64,
) -> Result<u64, GameCallError> {
    let f = func(Location::spawn_create)?;
    Ok(caller.call_at(f, sp, &[manager, name, place, request, 1, 0, 0, 0])?)
}

/// A made request's actor taken (f_8038fbd0: request, 1, 0): the actor.
pub fn take(caller: &mut impl Caller, sp: u64, request: u64) -> Result<u64, GameCallError> {
    let f = func(Location::spawn_take)?;
    Ok(caller.call_at(f, sp, &[request, 1, 0])?)
}

/// A request the game gave up dropped (f_8038fde0: request).
pub fn drop_request(caller: &mut impl Caller, sp: u64, request: u64) -> Result<(), GameCallError> {
    let f = func(Location::spawn_drop)?;
    caller.call_at(f, sp, &[request])?;
    Ok(())
}

/// The queue of pending creates searched (f_80b4e020: queue, matcher): bit 0 of x0 set when the request is pending.
pub fn queue_find(caller: &mut impl Caller, sp: u64, queue: u64, matcher: u64) -> Result<u64, GameCallError> {
    let f = func(Location::spawn_queueFind)?;
    Ok(caller.call_at(f, sp, &[queue, matcher])?)
}

/// A pending request freed (f_80b4e6e0: request, 1).
pub fn request_free(caller: &mut impl Caller, sp: u64, request: u64) -> Result<(), GameCallError> {
    let f = func(Location::spawn_requestFree)?;
    caller.call_at(f, sp, &[request, 1])?;
    Ok(())
}

/// A request's actor deleted (f_80b4e2e0: request, 1).
pub fn request_delete(caller: &mut impl Caller, sp: u64, request: u64) -> Result<(), GameCallError> {
    let f = func(Location::spawn_requestDelete)?;
    caller.call_at(f, sp, &[request, 1])?;
    Ok(())
}

/// The generic delete (f_800c6490: actor, 0).
pub fn actor_delete(caller: &mut impl Caller, sp: u64, actor: u64) -> Result<(), GameCallError> {
    let f = func(Location::spawn_actorDelete)?;
    caller.call_at(f, sp, &[actor, 0])?;
    Ok(())
}

/// The delete with a fade (f_80d0feb0: actor, 0): bit 0 of x0 set when it was taken.
pub fn fade_delete(caller: &mut impl Caller, sp: u64, actor: u64) -> Result<u64, GameCallError> {
    let f = func(Location::spawn_fadeDelete)?;
    Ok(caller.call_at(f, sp, &[actor, 0])?)
}

/// The engine's transform setter (f_80c8fd60: actor, a 3x4 by rows, 0).
pub fn set_matrix(caller: &mut impl Caller, sp: u64, actor: u64, matrix: u64) -> Result<(), GameCallError> {
    let f = func(Location::spawn_setMatrix)?;
    caller.call_at(f, sp, &[actor, matrix, 0])?;
    Ok(())
}

/// A placement's respawn flag asked (f_80f27130: the game data manager, `value` (1: not to come back), the
/// placement's key): it queues a write of that placement's Bool64bitKey flag, which the game applies later.
pub fn respawn_set(
    caller: &mut impl Caller,
    sp: u64,
    manager: u64,
    value: bool,
    key: u64,
) -> Result<(), GameCallError> {
    let f = func(Location::spawn_respawnSet)?;
    caller.call_at(f, sp, &[manager, u64::from(value), key])?;
    Ok(())
}

/// [`respawn_set`] on the caller's own stack (an undo's, from the main thread at the acquire phase).
pub fn respawn_set_own(caller: &mut impl Caller, manager: u64, value: bool, key: u64) -> Result<(), GameCallError> {
    let f = func(Location::spawn_respawnSet)?;
    caller.call(f, &[manager, u64::from(value), key])?;
    Ok(())
}
