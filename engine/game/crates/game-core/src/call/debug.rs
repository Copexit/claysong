//! Calls into the game for the Debug tab's tools: Hero's character controller moved, the world clock set.

use guest::CallOpts;

use crate::call::{self, Caller, GameCallError, fixed};
use crate::layout::debug as layout;
use crate::locations::Location;

/// Moves a character controller to the position at `arg` (three floats and a zero word, the call's stack there),
/// through the game's own move (`OneShotPhysicsCctChangePosition`'s), so his physics body moves with him. `lr` is the
/// update's LR, as the update had it.
pub fn cct_change_position(caller: &mut impl Caller, controller: u64, arg: u64, lr: u64) -> Result<(), GameCallError> {
    let f = call::func(Location::actors_cctChangePosition)?;
    caller.call_with(f, CallOpts { sp: arg, lr: Some(lr), ..CallOpts::default() }, &[controller, arg])?;
    Ok(())
}

/// Sets the world clock (`ExecuteWmSetTime`'s call): `seconds` since midnight.
pub fn set_world_time(caller: &mut impl Caller, world: u64, seconds: u64) -> Result<(), GameCallError> {
    let f = fixed(layout::SET_TIME, "the world clock's set")?;
    caller.call(f, &[world, seconds])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::call::CallResult;
    use host_sys::fake;

    #[test]
    fn the_clock_is_set_in_seconds() {
        fake::reset();
        let mut raw = guest::Ctx::zeroed();
        let mut g = guest::GuestCtx::new(&mut raw);
        assert!(matches!(set_world_time(&mut g, 0x9000, 3600), Err(GameCallError::NotInBuild(_))));
        fake::add_function(layout::SET_TIME.0, |a| {
            assert_eq!(a[..2], [0x9000, 7 * 3600]);
            CallResult::default()
        });
        assert_eq!(set_world_time(&mut g, 0x9000, 7 * 3600), Ok(()));
    }
}
