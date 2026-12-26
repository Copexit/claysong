//! Calls into the game for the actors' writes and the verbs' names (crate::actors).
//!
//! Each runs the function on the stack at `sp`, below which the caller has put what the function reads through a
//! pointer (a vector, a matrix, a hit record, a query node). They are made from the actor's own update (the site
//! `actors.write`), except [`verb_name`], made from the main thread at the acquire phase.

use super::{Caller, GameCallError, func};
use crate::locations::Location;

/// The character controller moved by its own method (OneShotPhysicsCctChangePosition's, f_806d2530): `arg` holds the
/// position, four floats (metres, the fourth 0).
pub fn cct_change_position(caller: &mut impl Caller, controller: u64, arg: u64) -> Result<(), GameCallError> {
    let f = func(Location::actors_cctChangePosition)?;
    caller.call_at(f, arg, &[controller, arg])?;
    Ok(())
}

/// The character controller turned by its own method (OneShotCctChangeRotation's): `arg` holds a 3x3 by rows.
pub fn cct_change_rotation(caller: &mut impl Caller, controller: u64, arg: u64) -> Result<(), GameCallError> {
    let f = func(Location::actors_cctChangeRotation)?;
    caller.call_at(f, arg, &[controller, arg])?;
    Ok(())
}

/// The character controller's velocity set (ExecutePhysicsCctSetLinearVelocityMps's): `arg` holds four floats,
/// metres a second, the fourth 0.
pub fn cct_set_velocity(caller: &mut impl Caller, controller: u64, arg: u64) -> Result<(), GameCallError> {
    let f = func(Location::actors_cctSetVelocity)?;
    caller.call_at(f, arg, &[controller, arg])?;
    Ok(())
}

/// A rigid body's linear velocity set (body, vector, 0: OneShotPhysicsRigidBodySetVelocityMps's).
pub fn body_set_velocity(caller: &mut impl Caller, body: u64, arg: u64) -> Result<(), GameCallError> {
    let f = func(Location::actors_bodySetVelocity)?;
    caller.call_at(f, arg, &[body, arg, 0])?;
    Ok(())
}

/// A rigid body's transform set whole (body, a 3x4 by rows: OneShotPhysicsRigidBodyChangePositionAndRotation's). It
/// takes the body's lock.
pub fn body_set_transform(caller: &mut impl Caller, body: u64, arg: u64) -> Result<(), GameCallError> {
    let f = func(Location::actors_bodySetTransform)?;
    caller.call_at(f, arg, &[body, arg])?;
    Ok(())
}

/// An internal hit registered with the life component's internal damage calculator (`calculator`, 0, `record`): the
/// life apply later in the actor's update makes the subtraction and the game's death processing.
pub fn register_damage(caller: &mut impl Caller, calculator: u64, record: u64) -> Result<(), GameCallError> {
    let f = func(Location::actors_registerDamage)?;
    caller.call_at(f, record, &[calculator, 0, record])?;
    Ok(())
}

/// The game's query that names a BSA verb (QueryBSAActionVerbToString's execute), on the query node at `node`.
pub fn verb_name(caller: &mut impl Caller, node: u64) -> Result<(), GameCallError> {
    let f = func(Location::actors_bsaVerbName)?;
    caller.call_at(f, node, &[node])?;
    Ok(())
}
