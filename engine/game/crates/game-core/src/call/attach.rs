//! Calls into the game for attaching (crate::attach): the engine's connection setter and the model bind's set and clear,
//! each made at the child's own update (the site `actors.bind`), on the stack at `sp`.

use super::{Caller, GameCallError, func};
use crate::locations::Location;

/// The engine's connection setter (f_802dc440: connection, actor, 0): an empty actor connection pointed at an actor. Its x0: bit 0 set
/// when it was set.
pub fn connection_set(caller: &mut impl Caller, sp: u64, connection: u64, actor: u64) -> Result<u64, GameCallError> {
    let f = func(Location::attach_connectionSet)?;
    Ok(caller.call_at(f, sp, &[connection, actor, 0])?)
}

/// The model bind's set (f_808b01e0: component, request), which clears any old bind first.
pub fn model_bind_set(caller: &mut impl Caller, sp: u64, component: u64, request: u64) -> Result<(), GameCallError> {
    let f = func(Location::attach_modelBindSet)?;
    caller.call_at(f, sp, &[component, request])?;
    Ok(())
}

/// The model bind's clear (f_80980340: component), the action OneShotModelBindClearModelBind's.
pub fn model_bind_clear(caller: &mut impl Caller, sp: u64, component: u64) -> Result<(), GameCallError> {
    let f = func(Location::attach_modelBindClear)?;
    caller.call_at(f, sp, &[component])?;
    Ok(())
}
