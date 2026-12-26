//! Calls into the game for the rewards: the pouch's name lookup a bottle's content is numbered by.

use super::{Caller, GameCallError, func};
use crate::locations::Location;

/// The pouch's name lookup `(pouch, &name)` over the name record at `frame`, run on the stack at `frame`: the
/// content's number, negative for a name the pouch has not.
pub fn bottle_content(caller: &mut impl Caller, frame: u64, pouch: u64) -> Result<i32, GameCallError> {
    let f = func(Location::rules_bottleContent)?;
    // (the number is the function's int: the entry's +0x40, -1 for none)
    Ok(caller.call_at(f, frame, &[pouch, frame])? as i32)
}
