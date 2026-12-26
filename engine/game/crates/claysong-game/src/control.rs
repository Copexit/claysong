//! The game's access the host's C calls: the control bridge's game commands (`host/control.c`'s `HosControlGame`), the
//! input movie's teleports and ages (`host/input_movie.c`), and the mod commands.
//!
//! Each export has `game/game.h`'s name and answer, so `control.c` and `input_movie.c` call it as they are. Everything here is any
//! thread: travel's asks are taken at Hero's next update, the state tap's samples are made there, and nothing here
//! reads guest memory.

use core::ffi::{c_char, c_int};
use std::ffi::CString;
use std::sync::OnceLock;

use game_core::bridge::{self, Slot, Watch};
use game_core::travel::{self, Outcome, Ticket, TicketState};

use crate::options::{c_str, put_text};

/// `HOS_CONTROL_GAME_FLAGS`: the flags one watch may name.
pub const WATCH_FLAGS: usize = 64;
/// A watch's flag name's bytes, with its NUL.
pub const WATCH_NAME: usize = 48;

/// `HosControlGameWatch` of `host/control.h`.
#[repr(C)]
#[derive(Debug)]
pub struct HosControlGameWatch {
    every: i64,
    nflags: c_int,
    changes: c_int,
    flags: [[c_char; WATCH_NAME]; WATCH_FLAGS],
}

/// The destinations' maps as C strings, made once.
fn destinations() -> &'static [(Option<CString>, Option<CString>)] {
    static TABLE: OnceLock<Vec<(Option<CString>, Option<CString>)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let c = |m: Option<&str>| m.and_then(|m| CString::new(m).ok());
        (0..).map_while(travel::destination_maps).map(|(child, adult)| (c(child), c(adult))).collect()
    })
}

/// A ticket's state as the C's answer: 1 sent, 2 Hero already that age, -1 refused (with its reason), 0 waiting, -2
/// replaced or cancelled; the map it went to and whether the game's event manager took the request.
#[must_use]
pub fn ticket_answer(t: i32) -> (i32, String, String, bool) {
    match travel::ticket_state(Ticket(t)) {
        TicketState::Waiting => (0, String::new(), String::new(), false),
        TicketState::Gone => (-2, "replaced by a later request, or cancelled".into(), String::new(), false),
        TicketState::Done(Outcome::Sent { map, accepted }) => (1, String::new(), map, accepted),
        TicketState::Done(Outcome::AlreadyThatAge) => (2, "Hero is that age already".into(), String::new(), false),
        TicketState::Done(Outcome::Refused(why)) => (-1, why.to_string(), String::new(), false),
    }
}

/// A ticket's result for the test runner's hooks: 1 done, 0 waiting, below 0 failed; why; the map.
#[must_use]
pub fn ticket_result(t: i32) -> (i32, String, String) {
    let (st, why, map, _) = ticket_answer(t);
    (if st == 2 { 1 } else { st }, why, map)
}

// ---- travel (game_core::travel) ----

/// The destination `index`'s maps for the child and the adult (NULL when it has none): 1, or 0 past the last.
///
/// # Safety
///
/// `child` and `adult` null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_destination(index: c_int, child: *mut *const c_char, adult: *mut *const c_char) -> c_int {
    let Some((c, a)) = usize::try_from(index).ok().and_then(|i| destinations().get(i)) else { return 0 };
    let ptr = |s: &Option<CString>| s.as_ref().map_or(core::ptr::null(), |s| s.as_ptr());
    // SAFETY: the caller's contract; the strings are static (made once, never freed).
    unsafe {
        if !child.is_null() {
            *child = ptr(c);
        }
        if !adult.is_null() {
            *adult = ptr(a);
        }
    }
    1
}

/// A teleport to destination `index` asked, taken at Hero's next update in play: its ticket, 0 for no such destination.
#[unsafe(no_mangle)]
pub extern "C" fn game_teleport_ask(index: c_int) -> c_int {
    usize::try_from(index).ok().and_then(travel::ask_teleport).map_or(0, |t| t.0)
}

/// The age switch to the adult (1) or the child (0) asked, as a teleport is: its ticket.
#[unsafe(no_mangle)]
pub extern "C" fn game_age_ask(adult: c_int) -> c_int {
    travel::ask_age(adult != 0).0
}

/// What came of a ticket: 1 sent (`map`, `*accepted`), 2 Hero already that age, -1 refused (`why`), 0 waiting, -2
/// replaced or cancelled.
///
/// # Safety
///
/// `why` writable for `why_cap` bytes, `map` for `map_cap`, `accepted` null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_teleport_result(
    ticket: c_int,
    why: *mut c_char,
    why_cap: usize,
    map: *mut c_char,
    map_cap: usize,
    accepted: *mut c_int,
) -> c_int {
    let (st, w, m, acc) = ticket_answer(ticket);
    // SAFETY: the caller's contract.
    unsafe {
        put_text(&w, why, why_cap);
        put_text(&m, map, map_cap);
        if !accepted.is_null() {
            *accepted = c_int::from(acc);
        }
    }
    st
}

/// An ask not taken yet dropped.
#[unsafe(no_mangle)]
pub extern "C" fn game_teleport_cancel(ticket: c_int) {
    travel::cancel(Ticket(ticket));
}

/// Whether an event plays, a map loads, Hero is the child: 1, or 0 before Hero's first update.
///
/// # Safety
///
/// Each pointer null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_state(event: *mut c_int, loading: *mut c_int, child: *mut c_int) -> c_int {
    let Some(s) = bridge::state() else { return 0 };
    // SAFETY: the caller's contract.
    unsafe {
        for (p, v) in [(event, s.event), (loading, s.loading), (child, s.child)] {
            if !p.is_null() {
                *p = c_int::from(v);
            }
        }
    }
    1
}

/// The map Hero was last seen in, into `out`: 1, or 0 before any.
///
/// # Safety
///
/// `out` writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_current_map(out: *mut c_char, cap: usize) -> c_int {
    let Some(m) = bridge::map() else { return 0 };
    // SAFETY: the caller's contract.
    unsafe { put_text(&m, out, cap) };
    1
}

// ---- the state tap (game_core::state_tap) ----

/// The next sample asked for: its ticket.
#[unsafe(no_mangle)]
pub extern "C" fn game_sample_ask() -> u64 {
    bridge::sample_ask()
}

/// An ask not answered dropped.
#[unsafe(no_mangle)]
pub extern "C" fn game_sample_cancel(ticket: u64) {
    bridge::sample_cancel(ticket);
}

/// The sample answering `ticket` into `out`: 1, 0 while it is not made, -1 when it does not fit.
///
/// # Safety
///
/// `out` writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_sample(ticket: u64, out: *mut c_char, cap: usize) -> c_int {
    let Some(s) = bridge::sample(ticket) else { return 0 };
    if s.len() >= cap {
        return -1;
    }
    // SAFETY: the caller's contract.
    unsafe { put_text(&s, out, cap) };
    1
}

/// The flags of a C watch, as their names.
fn watch_names(w: &HosControlGameWatch) -> Vec<String> {
    let n = usize::try_from(w.nflags).unwrap_or(0).min(WATCH_FLAGS);
    w.flags[..n]
        .iter()
        .map(|f| {
            let bytes: Vec<u8> = f.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
            String::from_utf8_lossy(&bytes).into_owned()
        })
        .collect()
}

/// A connection's watch put in place (NULL cancels it).
///
/// # Safety
///
/// `watch` null or a `HosControlGameWatch` valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_watch(slot: c_int, watch: *const HosControlGameWatch) {
    let Some(slot) = usize::try_from(slot).ok().and_then(Slot::new) else { return };
    // SAFETY: the caller's contract.
    let Some(w) = (unsafe { watch.as_ref() }) else {
        bridge::watch(slot, None);
        return;
    };
    match Watch::new(w.every, &watch_names(w), w.changes != 0) {
        Ok(w) => bridge::watch(slot, Some(&w)),
        // (control.c checked it before: one that fails here is dropped, not kept half)
        Err(e) => {
            host_sys::log::warn(&format!("control: a watch refused: {e}"));
            bridge::watch(slot, None);
        }
    }
}

/// A connection's latest sample, taken, into `out`: 1, 0 none, -1 when it does not fit.
///
/// # Safety
///
/// `out` writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_poll(slot: c_int, out: *mut c_char, cap: usize) -> c_int {
    let Some(slot) = usize::try_from(slot).ok().and_then(Slot::new) else { return 0 };
    let Some(s) = bridge::poll(slot) else { return 0 };
    if s.len() >= cap {
        return -1;
    }
    // SAFETY: the caller's contract.
    unsafe { put_text(&s, out, cap) };
    1
}

/// The bridge's mod commands: one JSON request in, one JSON answer out (freed with `game_free`), NULL for a command
/// the game side does not know ([`crate::control_mods`]). Any thread: the jobs are done at the acquire phase.
///
/// # Safety
///
/// `request_json` null or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_control_mods(request_json: *const c_char) -> *mut c_char {
    // SAFETY: the caller's contract.
    let Some(text) = (unsafe { c_str(request_json) }) else { return core::ptr::null_mut() };
    crate::control_mods::request(text)
        .and_then(|j| CString::new(j.to_string()).ok())
        .map_or(core::ptr::null_mut(), CString::into_raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_c_watch_gives_its_flags_by_name() {
        let mut w = HosControlGameWatch { every: 60, nflags: 2, changes: 1, flags: [[0; WATCH_NAME]; WATCH_FLAGS] };
        for (i, name) in ["PlayerStatus.Life", "0x31ab5580"].iter().enumerate() {
            for (k, b) in name.bytes().enumerate() {
                w.flags[i][k] = b as c_char;
            }
        }
        assert_eq!(watch_names(&w), ["PlayerStatus.Life", "0x31ab5580"]);
        w.nflags = 999;
        assert_eq!(watch_names(&w).len(), WATCH_FLAGS, "a count past the array is cut to it");
    }

    #[test]
    fn destinations_end_where_travels_do() {
        let mut child = core::ptr::null();
        let mut adult = core::ptr::null();
        // SAFETY: test: locals.
        assert_eq!(unsafe { game_destination(16, &raw mut child, &raw mut adult) }, 1);
        assert!(child.is_null(), "the fortress has no child map");
        // SAFETY: as above.
        assert_eq!(unsafe { core::ffi::CStr::from_ptr(adult) }.to_str().unwrap(), "DesertClanFortress_Adult");
        // SAFETY: as above.
        assert_eq!(unsafe { game_destination(31, &raw mut child, &raw mut adult) }, 0);
    }
}
