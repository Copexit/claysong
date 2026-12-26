//! Calls into the game for the mods' navmesh queries: the closest point on the navmesh to a position.
//!
//! They run on the navmesh manager's update job's thread, after its update (the `nav.updated` site), on the stack below
//! the request, which lies below the thread's own stack.

use crate::call::{self, Caller, GameCallError};
use crate::locations::Location;

/// The point on the navmesh closest to the request's (x0 the manager, x1 the request, x2 the point out, x3 0), running
/// on the stack at `sp`: w0 says whether one was found within its radius.
pub fn closest(caller: &mut impl Caller, sp: u64, manager: u64, request: u64, out: u64) -> Result<u64, GameCallError> {
    call::at_sp(caller, Location::nav_closest, sp, &[manager, request, out, 0])
}
