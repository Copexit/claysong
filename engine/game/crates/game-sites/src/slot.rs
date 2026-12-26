//! The slot of a site nothing runs at.

use core::ffi::c_int;

use host_sys::Ctx;

/// A callback that does nothing and answers 0: an unsubscribed site's slot, so a hook that read the flag just before
/// it was cleared calls this, never a null pointer.
#[unsafe(no_mangle)]
pub extern "C" fn hos_site_none(_c: *mut Ctx) -> c_int {
    0
}

/// `hos_site_none` as a slot holds it.
pub(crate) const NONE: *mut () = hos_site_none as *mut ();
