//! The C functions of the site runtime, for the host's own C that sits on sites (the zstd decodes, the mouse look,
//! the scene format) and for the host's frame (`game_phase_run`). Their names and meanings
//! are the C runtime's (`host/game/sites.h`, `phases.h`), so that C keeps working unchanged.

use core::ffi::{CStr, c_char, c_int, c_void};
use std::sync::Arc;

use host_sys::Ctx;

use crate::SiteId;
use crate::chain::{self, Handler, HandlerHandle};
use crate::phase::{self, Phase, PhaseHandle};
use crate::rules::{self, TableId, ValueId};
use crate::table::{CSiteFn, SITE_COUNT, SITES};

/// A name the C handed over, `None` for null or text that is not UTF-8.
///
/// # Safety
///
/// `p` must be null or a NUL-terminated string valid for the call.
unsafe fn name<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

/// `hos_site_set`: the site named `name` is owned by `f` from now on (null: none). 0 when there is no such site or it
/// is an outcome site.
///
/// # Safety
///
/// `name` must be null or a NUL-terminated string; `f`, when not null, a callback valid for the rest of the run.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_site_set(name: *const c_char, f: Option<CSiteFn>) -> c_int {
    // SAFETY: the caller's contract.
    let Some(site) = (unsafe { self::name(name) }).and_then(SiteId::by_name) else { return 0 };
    c_int::from(chain::set_owner(site, f.map(Handler::C)).is_ok())
}

/// `hos_site_add`: a handler (> 0), or 0 when there is no such site, `f` is null, the site is an outcome site or full.
///
/// # Safety
///
/// As `hos_site_set`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_site_add(name: *const c_char, f: Option<CSiteFn>, priority: c_int) -> c_int {
    // SAFETY: the caller's contract.
    let (Some(site), Some(f)) = ((unsafe { self::name(name) }).and_then(SiteId::by_name), f) else { return 0 };
    chain::add(site, priority, Handler::C(f)).map_or(0, |h| h.0 as c_int)
}

/// `hos_site_remove`: 1 when it removed one.
#[unsafe(no_mangle)]
pub extern "C" fn hos_site_remove(handle: c_int) -> c_int {
    c_int::from(handle > 0 && chain::remove(HandlerHandle(handle as u64)))
}

/// What `hos_site_remove_then` calls once no hook can be in the site's chain.
struct Done {
    f: unsafe extern "C" fn(*mut c_void),
    user: *mut c_void,
}
// SAFETY: the C caller hands `user` over to be passed back once, from whichever thread reclaims (sites.h's contract).
unsafe impl Send for Done {}

/// `hos_site_remove_then`: as `hos_site_remove`, then `done(user)` once no hook is in the site's chain.
///
/// # Safety
///
/// `done`, when not null, must be callable with `user` from any thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_site_remove_then(
    handle: c_int,
    done: Option<unsafe extern "C" fn(*mut c_void)>,
    user: *mut c_void,
) -> c_int {
    if handle <= 0 {
        return 0;
    }
    let h = HandlerHandle(handle as u64);
    let removed = match done {
        Some(f) => {
            let d = Done { f, user };
            chain::remove_then(
                h,
                Box::new(move || {
                    let d = d;
                    // SAFETY: the caller's contract.
                    unsafe { (d.f)(d.user) };
                }),
            )
        }
        None => chain::remove(h),
    };
    c_int::from(removed)
}

/// `hos_site_next`: in a C handler, the rest of the site's chain; 0 elsewhere.
#[unsafe(no_mangle)]
pub extern "C" fn hos_site_next(c: *mut Ctx) -> c_int {
    chain::next_for_c(c)
}

/// `hos_site_index`: the site's index, -1 for none.
///
/// # Safety
///
/// `name` must be null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_site_index(name: *const c_char) -> c_int {
    // SAFETY: the caller's contract.
    (unsafe { self::name(name) }).and_then(SiteId::by_name).map_or(-1, |s| s.0 as c_int)
}

/// `hos_site_count`: how many sites the host knows.
#[unsafe(no_mangle)]
pub extern "C" fn hos_site_count() -> c_int {
    SITE_COUNT as c_int
}

/// The sites' names as C strings, made once.
fn c_names() -> &'static [std::ffi::CString] {
    static NAMES: std::sync::OnceLock<Vec<std::ffi::CString>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| SITES.iter().map(|s| std::ffi::CString::new(s.name).unwrap_or_default()).collect())
}

/// `hos_site_name`: the site's name, null past the end.
#[unsafe(no_mangle)]
pub extern "C" fn hos_site_name(i: c_int) -> *const c_char {
    usize::try_from(i).ok().and_then(|i| c_names().get(i)).map_or(core::ptr::null(), |n| n.as_ptr())
}

/// `hos_value_set`: 0 when there is no such value.
///
/// # Safety
///
/// `name` must be null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_value_set(name: *const c_char, v: u64) -> c_int {
    // SAFETY: the caller's contract.
    let Some(id) = (unsafe { self::name(name) }).and_then(ValueId::by_name) else { return 0 };
    rules::set_value(id, v);
    1
}

/// `hos_table_publish`: a table the C allocated with malloc, in place of the one before; null turns the rule off.
///
/// # Safety
///
/// `name` must be null or a NUL-terminated string; `table` null or from the host's malloc, never written again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_table_publish(name: *const c_char, table: *const c_void) -> c_int {
    // SAFETY: the caller's contract.
    let Some(id) = (unsafe { self::name(name) }).and_then(TableId::by_name) else { return 0 };
    rules::publish_host(id, table);
    1
}

/// `hos_tables_reclaim`: what was retired and is no longer read, let go.
#[unsafe(no_mangle)]
pub extern "C" fn hos_tables_reclaim() {
    crate::retire::reclaim();
}

// ---- the frame phases (game.h) ----

struct CPhase {
    f: unsafe extern "C" fn(*mut c_void, u64),
    user: *mut c_void,
}
// SAFETY: phases.h's contract: the callback is called on the phase's thread with its user pointer.
unsafe impl Send for CPhase {}
// SAFETY: as Send.
unsafe impl Sync for CPhase {}

impl CPhase {
    /// The callback called with its user pointer (taken whole, so a closure holds the `CPhase`, not its raw fields).
    fn call(&self, frame: u64) {
        // SAFETY: the caller of game_phase_add's contract.
        unsafe { (self.f)(self.user, frame) };
    }
}

/// `game_phase_add`: a handle > 0, or 0 when `f` is null or the phase is unknown.
///
/// # Safety
///
/// `f` must be callable on the phase's thread with `user`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_phase_add(
    phase: c_int,
    order: c_int,
    f: Option<unsafe extern "C" fn(*mut c_void, u64)>,
    user: *mut c_void,
) -> c_int {
    let (0, Some(f)) = (phase, f) else { return 0 };
    let c = CPhase { f, user };
    let h = phase::add(Phase::Acquire, order, Arc::new(move |_, frame| c.call(frame)));
    c_int::try_from(h.as_raw()).unwrap_or(0)
}

/// `game_phase_remove`: after it returns, the callback is not running and will not run again.
#[unsafe(no_mangle)]
pub extern "C" fn game_phase_remove(handle: c_int) {
    if handle > 0 {
        phase::remove(PhaseHandle::from_raw(handle as u64));
    }
}

/// `game_phase_run`: the host at the phase's point, on its thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_phase_run(phase: c_int, frame: u64) {
    if phase == 0 {
        phase::run(Phase::Acquire, frame);
    }
}

/// `game_phase_on_thread`: 1 when the caller is on the phase's thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_phase_on_thread(phase: c_int) -> c_int {
    c_int::from(phase == 0 && phase::on_thread(Phase::Acquire))
}
