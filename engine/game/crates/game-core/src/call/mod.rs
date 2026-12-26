//! Calls into the game's own functions: the one way the game side runs the game's code.
//!
//! A call runs on a guest thread, with that thread's context: either the context a hook site was handed (a
//! [`GuestCtx`], inside a site's callback), or the calling thread's own (the main thread at a frame phase:
//! [`OwnThread`]). Both are a [`Caller`], so a typed binding is written once and called from either. What the host
//! does around a call (`game.h`'s `game_call`): every register of the context is put back afterwards, LR is 0 during
//! the call unless given, and a guest thread that gave its virtual core up takes one back for the call and gives it
//! up again after, as Horizon would run it.
//!
//! Taking a core back can wait for one: a thread that gave its core up must not call while holding a lock that a
//! thread holding a core may wait on, or the two wait for each other.
//!
//! The typed bindings are the submodules, one an area of the game; each takes the function from a named location
//! ([`crate::locations`]) or the fixed address the C had (in [`crate::layout`]), and fails with
//! [`GameCallError::NotInBuild`] where this build has none.

use guest::{CallOpts, GameFn, GuestCtx};
use host_sys::call::CallResult;

use crate::locations::Location;

pub use guest::CallError;

pub mod actors;
pub mod attach;
pub mod bridge;
pub mod camera;
pub mod debug;
pub mod fixes;
pub mod items;
pub mod menus;
pub mod nav;
pub mod pad;
pub mod pause;
pub mod player;
pub mod queries;
pub mod rays;
pub mod rewards;
pub mod rules;
pub mod session;
pub mod skips;
pub mod songs;
pub mod spawn;
pub mod state;
pub mod state_tap;
pub mod texts;
pub mod title;
pub mod travel;
pub mod video;
pub mod watch;

/// Why a call into the game was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GameCallError {
    /// This game build names no such function (another build's, or a location with no entry for this build).
    #[error("this game build has no {0}")]
    NotInBuild(&'static str),
    /// The host refused the call, or it had too many arguments.
    #[error(transparent)]
    Call(#[from] CallError),
}

impl GameCallError {
    /// A stable number for the error: 1 not in this build, 10 and up the host's refusals (10 + [`CallError::code`]).
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            GameCallError::NotInBuild(_) => 1,
            GameCallError::Call(e) => 10 + e.code(),
        }
    }
}

/// A guest thread's context that may call the game: a hook's [`GuestCtx`], or the calling thread's own
/// ([`OwnThread`]).
pub trait Caller {
    /// Calls `f` with up to 8 integer arguments and what `opts` adds (a stack pointer, x8, LR): its x0, s0 and s1.
    fn call_with(&mut self, f: GameFn, opts: CallOpts, args: &[u64]) -> Result<CallResult, CallError>;

    /// The thread's stack pointer now, `None` on a thread that is no guest thread: what a binding builds a frame
    /// below (the game reads a call's records through pointers into it).
    fn stack_pointer(&self) -> Option<u64>;

    /// Calls `f` with up to 8 integer arguments: its x0.
    fn call(&mut self, f: GameFn, args: &[u64]) -> Result<u64, CallError> {
        self.call_with(f, CallOpts::default(), args).map(|r| r.x0)
    }

    /// Calls `f` running on the stack at `sp` (aligned down to 16), so that what the function reads through a
    /// pointer can be put in guest memory just below the caller's stack first: its x0.
    fn call_at(&mut self, f: GameFn, sp: u64, args: &[u64]) -> Result<u64, CallError> {
        self.call_with(f, CallOpts { sp, ..CallOpts::default() }, args).map(|r| r.x0)
    }
}

impl Caller for GuestCtx<'_> {
    fn call_with(&mut self, f: GameFn, opts: CallOpts, args: &[u64]) -> Result<CallResult, CallError> {
        GuestCtx::call_with(self, f, opts, args)
    }

    fn stack_pointer(&self) -> Option<u64> {
        Some(self.sp())
    }
}

/// The calling guest thread's own context (`hos_ctx`): for code that runs on a guest thread outside a hook, such as a
/// frame phase's callback on the main thread. On a thread that is no guest thread every call is refused.
#[derive(Debug, Clone, Copy, Default)]
pub struct OwnThread;

impl Caller for OwnThread {
    fn call_with(&mut self, f: GameFn, opts: CallOpts, args: &[u64]) -> Result<CallResult, CallError> {
        guest::call_own_thread_with(f, opts, args)
    }

    fn stack_pointer(&self) -> Option<u64> {
        guest::own_thread_sp()
    }
}

/// The function at a named location, or [`GameCallError::NotInBuild`].
pub fn func(at: Location) -> Result<GameFn, GameCallError> {
    at.func().ok_or(GameCallError::NotInBuild(at.name()))
}

/// A function at a fixed address the C had: [`GameCallError::NotInBuild`] when this build has no function there.
pub fn fixed(f: GameFn, what: &'static str) -> Result<GameFn, GameCallError> {
    if f.exists() { Ok(f) } else { Err(GameCallError::NotInBuild(what)) }
}

/// Calls the function at a named location with up to 8 integer arguments: its x0.
pub fn at(caller: &mut impl Caller, location: Location, args: &[u64]) -> Result<u64, GameCallError> {
    let f = func(location)?;
    Ok(caller.call(f, args)?)
}

/// Calls the function at a named location running on the stack at `sp`: its x0.
pub fn at_sp(caller: &mut impl Caller, location: Location, sp: u64, args: &[u64]) -> Result<u64, GameCallError> {
    let f = func(location)?;
    Ok(caller.call_at(f, sp, args)?)
}

/// A replace site's own function (`callee`, the `hos_site_callee` its hook stored) called with the site's arguments
/// and its hero register as the game's caller had it: its x0.
pub fn callee(caller: &mut impl Caller, callee: u64, args: &[u64], lr: u64) -> Result<u64, GameCallError> {
    let f = fixed(GameFn(callee), "the site's own function")?;
    Ok(caller.call_with(f, CallOpts { lr: Some(lr), ..CallOpts::default() }, args)?.x0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::fake as locations;
    use host_sys::fake;

    #[test]
    fn a_location_this_build_lacks_is_not_called() {
        fake::reset();
        locations::reset();
        let mut own = OwnThread;
        assert_eq!(at(&mut own, Location::pause_request, &[1]), Err(GameCallError::NotInBuild("pause.request")));
        assert_eq!(GameCallError::NotInBuild("x").code(), 1);
    }

    #[test]
    fn a_hook_calls_through_its_context() {
        fake::reset();
        locations::reset();
        fake::add_function(0x8100_0000, |a| CallResult { x0: a[0] * 2, ..CallResult::default() });
        locations::set(Location::pause_request, 0x8100_0000);
        let mut raw = guest::Ctx::zeroed();
        let mut g = GuestCtx::new(&mut raw);
        assert_eq!(at(&mut g, Location::pause_request, &[21]), Ok(42));
    }
}
