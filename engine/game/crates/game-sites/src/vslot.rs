//! `vslot` sites at run time (docs/dev/reference/hooks.md#vslot-sites): a virtual method's slot in a vtable, hooked by
//! a host thunk put in the slot.
//!
//! The build checks each vslot site of the game build's table and names its slot's guest address as the location
//! `vslot.<site>` (the builder's `sites::vslot`). [`install`], once before the guest's first instruction, puts in each
//! such slot whose site the tables have the address of a host call (`hos_hostcall`), whose thunk runs the
//! site as the lifted code runs a code site (`if (on) slot(c)`: its owner, handlers and subscribers, `chain`) and then
//! calls the method the slot held, with the registers as the caller left them. So a virtual call through that slot
//! is the site's, on the caller's thread; a direct call of the method is not (the site is the slot, not the
//! function). The forms that answer are not a vslot site's: it is an event or a data rule's (the table's check).
//!
//! A slot hooked costs each virtual call through it a host call's dispatch and one more indirect call, whether the
//! site is on or not: a vslot site is for what is not reached often (an actor's update is, so measure it first).

use core::ffi::{c_char, c_void};
use std::sync::atomic::Ordering;

use host_sys::Ctx;

use crate::SiteId;
use crate::table::{CSiteFn, SITES};

/// The prefix of a vslot site's location (`sites::vslot::PREFIX` in the builder).
pub const PREFIX: &str = "vslot.";

/// One hooked slot: its site, and the method the slot held.
struct Hooked {
    site: usize,
    target: u64,
}

/// The thunk of every hooked slot (a host call's function): the site's chain when its flag is on, then the method.
unsafe extern "C" fn thunk(c: *mut Ctx, user: *mut c_void) {
    // SAFETY: `user` is the `Hooked` install leaked for this host call, never freed.
    let h = unsafe { &*user.cast::<Hooked>() };
    let def = &SITES[h.site];
    if def.on.load(Ordering::Acquire) != 0 {
        let f = def.slot.load(Ordering::Acquire);
        // SAFETY: a site's slot always holds a CSiteFn (its owner, its dispatcher, or the none callback).
        let f = unsafe { std::mem::transmute::<*mut (), CSiteFn>(f) };
        // SAFETY: the lifted caller's context, handed on.
        unsafe { f(c) };
    }
    // SAFETY: the context as the caller left it, the method the slot held.
    unsafe { host::icall(c, h.target) };
}

/// Each vslot site's thunk put in its slot, from the build's locations (`(name, address)`, the lift's
/// `hos_locations_resolved`): those named `vslot.<site>` whose site the tables have. Once, before the guest's
/// first instruction (`game_init`). The sites hooked, by name.
pub fn install(locations: &[(String, u64)]) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (name, at) in locations {
        let Some(site) = name.strip_prefix(PREFIX).and_then(SiteId::by_name) else { continue };
        let Some(p) = host_sys::mem::range(*at, 8) else { continue };
        // SAFETY: 8 bytes of the guest window, mapped for the whole run; no guest code runs yet.
        let slot = unsafe { p.as_ptr().cast::<[u8; 8]>().read() };
        let target = u64::from_le_bytes(slot);
        if target == 0 {
            continue;
        }
        let hooked = Box::into_raw(Box::new(Hooked { site: site.index(), target }));
        let cname = format!("vslot {}\0", site.name());
        // SAFETY: a NUL-terminated name, the thunk of a host call's type, its record leaked for the run.
        let call = unsafe { host::hostcall(cname.as_ptr().cast(), thunk, hooked.cast()) };
        // SAFETY: as above; the slot now holds the host call's address.
        unsafe { p.as_ptr().cast::<[u8; 8]>().write(call.to_le_bytes()) };
        out.push(site.name());
    }
    out
}

#[cfg(not(any(test, feature = "fake")))]
mod host {
    use super::{Ctx, c_char, c_void};

    unsafe extern "C" {
        /// `host/hos_hostcall.c`: the guest address of a host call (made on first request).
        #[link_name = "hos_hostcall"]
        pub(super) fn hostcall(
            name: *const c_char,
            f: unsafe extern "C" fn(*mut Ctx, *mut c_void),
            user: *mut c_void,
        ) -> u64;
        /// The game module's indirect call (`rt/a64_rt.c`'s, through the module's table: `host/game_module.c`).
        #[link_name = "hos_game_icall"]
        pub(super) fn icall(c: *mut Ctx, target: u64);
    }
}

#[cfg(any(test, feature = "fake"))]
mod host {
    //! Game-free stand-ins: a host call is an index into a list of (thunk, user); an indirect call is recorded.
    use super::{Ctx, c_char, c_void};
    use std::sync::Mutex;

    pub(super) type Thunk = unsafe extern "C" fn(*mut Ctx, *mut c_void);

    /// The host calls made, as (thunk, user).
    pub(super) static CALLS: Mutex<Vec<(Thunk, usize)>> = Mutex::new(Vec::new());
    /// The indirect calls made, by target.
    pub(super) static ICALLS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    /// The stand-in host calls' first address.
    pub(super) const BASE: u64 = 0x0600_0000;

    pub(super) unsafe fn hostcall(_name: *const c_char, f: Thunk, user: *mut c_void) -> u64 {
        let mut c = CALLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        c.push((f, user as usize));
        BASE + 16 * (c.len() as u64 - 1)
    }

    pub(super) unsafe fn icall(_c: *mut Ctx, target: u64) {
        ICALLS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_holds_the_thunk_which_runs_the_site_then_the_method() {
        // (no vslot site in this checkout's table: a location naming none, or no site, is passed over)
        assert!(install(&[("vslot.no.suchSite".into(), 0x1000), ("other".into(), 0x1000)]).is_empty());
        // (the thunk itself, as a host call runs it: the method the slot held is called after the site)
        let h = Box::into_raw(Box::new(Hooked { site: 0, target: 0x8000_1234 }));
        let mut raw = Ctx::zeroed();
        // SAFETY: a record of ours, a context of ours.
        unsafe { thunk(&raw mut raw, h.cast()) };
        assert_eq!(host::ICALLS.lock().unwrap().last(), Some(&0x8000_1234));
        // SAFETY: made above, used no more.
        drop(unsafe { Box::from_raw(h) });
    }
}
