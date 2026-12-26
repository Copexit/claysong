//! Calls into the game for the items: the event action that adds or removes a pouch content, and the pouch
//! manager's count.

use super::{Caller, GameCallError, func};
use crate::locations::Location;

/// Runs the event action OneShotAddOrRemovePouchContent over the event built at `event` (below the caller's stack:
/// the call runs on the stack there, so the event's parameters stay put while it reads them through pointers).
pub fn add_or_remove(caller: &mut impl Caller, event: u64) -> Result<(), GameCallError> {
    let f = func(Location::items_addOrRemove)?;
    caller.call_at(f, event, &[event])?;
    Ok(())
}

/// The pouch manager's count of the content the name record at `frame` names (the manager, the record, 0, 0), run on
/// the stack at `frame`.
pub fn pouch_count(caller: &mut impl Caller, frame: u64, manager: u64) -> Result<i32, GameCallError> {
    let f = func(Location::items_pouchCount)?;
    // (the count is the function's int)
    Ok(caller.call_at(f, frame, &[manager, frame, 0, 0])? as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::fake as locations;
    use host_sys::call::CallResult;
    use host_sys::fake;

    #[test]
    fn the_count_is_the_functions_int() {
        fake::reset();
        locations::reset();
        fake::add_function(0x8120_0000, |a| CallResult { x0: u64::from(u32::MAX) - a[2], ..CallResult::default() });
        locations::set(Location::items_pouchCount, 0x8120_0000);
        let mut raw = guest::Ctx::zeroed();
        let mut g = guest::GuestCtx::new(&mut raw);
        assert_eq!(pouch_count(&mut g, 0x9000_0000, 0x9100_0000), Ok(-1));
        locations::reset();
        assert_eq!(pouch_count(&mut g, 0x9000_0000, 0x9100_0000), Err(GameCallError::NotInBuild("items.pouchCount")));
    }
}
