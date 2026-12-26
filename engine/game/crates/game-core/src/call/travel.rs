//! Calls into the game for travel: the event request the teleport builds, as `SeqOneShotRequestEvent` makes it.
//!
//! Each runs on the stack at the arg (the C's `game_call(c, f, arg, ...)`): the arg lies below the caller's stack, and
//! these functions keep their own frames below it.

use crate::call::{Caller, GameCallError, fixed};
use crate::layout::travel as layout;

/// Whether this build has every function the teleport calls.
#[must_use]
pub fn has_event_request() -> bool {
    [layout::MAKE_ARG, layout::REQUEST, layout::SET_CONNECTION, layout::RELEASE_CONNECTION].iter().all(|f| f.exists())
}

/// Makes the request's arg at `arg` empty (`EventRequestArg`'s constructor).
pub fn make_arg(caller: &mut impl Caller, arg: u64) -> Result<(), GameCallError> {
    let f = fixed(layout::MAKE_ARG, "the event request's arg")?;
    caller.call_at(f, arg, &[arg])?;
    Ok(())
}

/// Links the actor into the arg's hero at `hero` (`(hero, actor, 0)`).
pub fn set_connection(caller: &mut impl Caller, arg: u64, hero: u64, actor: u64) -> Result<(), GameCallError> {
    let f = fixed(layout::SET_CONNECTION, "the actor hero's set")?;
    caller.call_at(f, arg, &[hero, actor, 0])?;
    Ok(())
}

/// Sends the request in `arg` to the event manager: its answer (0 when it did not take it, which may yet be slow).
pub fn request(caller: &mut impl Caller, events: u64, arg: u64) -> Result<u64, GameCallError> {
    let f = fixed(layout::REQUEST, "the event request")?;
    Ok(caller.call_at(f, arg, &[events, arg])?)
}

/// Releases the arg's actor hero at `hero`.
pub fn release_connection(caller: &mut impl Caller, arg: u64, hero: u64) -> Result<(), GameCallError> {
    let f = fixed(layout::RELEASE_CONNECTION, "the actor hero's release")?;
    caller.call_at(f, arg, &[hero])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::call::CallResult;
    use host_sys::fake;

    #[test]
    fn the_request_is_called_with_the_manager_and_the_arg() {
        fake::reset();
        assert!(!has_event_request());
        fake::add_function(layout::REQUEST.0, |a| CallResult { x0: a[0] ^ a[1], ..CallResult::default() });
        let mut raw = guest::Ctx::zeroed();
        let mut g = guest::GuestCtx::new(&mut raw);
        assert_eq!(request(&mut g, 0x10, 0x01), Ok(0x11));
        assert!(matches!(make_arg(&mut g, 0x8000), Err(GameCallError::NotInBuild(_))));
    }
}
