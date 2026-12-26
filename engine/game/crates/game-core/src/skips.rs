//! The mods' skipped events (rules.skips of `claysong/rules`), applied where Skip opening is (the opening sites'
//! engine callbacks, writer F1's), by the same means, for any one-shot event a mod names.
//!
//! What the game does (docs/dev/reference/hooks.md's opening sites): a sequence asks for a one-shot event by name
//! (opening.request: its name at the request's argument + 6800); the event's timelines then start (opening.timeline: a
//! non-zero answer leaves one unstarted; x1 points at the timeline's name, x0 the player); and the event's script asks
//! whether the latest event was skipped (opening.skipQuery: a non-zero answer has set x0, the answer, itself). Skip
//! opening answers that the opening's events were skipped and leaves their timelines unstarted, clearing bit 0 of the
//! player's +0xf25 (the hold its timelines would have let go). A skip here is that, for every timeline started while an
//! event a mod named is the latest one asked for: armed by its request, off at the next request of another name and
//! once no event plays (Hero's update out of an event). The event's script then takes its own branch for a skipped
//! event: what it sets when the player skips it (the game's own skip, where it has one).
//!
//! With nothing published (no mod skips anything) each site costs one load and goes on as before.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use game_sites::rules::{self as tables, TableId};
use guest::GuestCtx;

use crate::layout::skips as layout;
use crate::rewards::{FixedName, guest_text};

/// An event's name ("Demo_Opening"), as the table keeps it.
pub type EventName = FixedName<{ layout::NAME_CAP }>;

/// The skips' table ("events.skips"), in the C's layout: its header, then the names. Published for the host's
/// table of tables (the lifted C reads no rule of it); the sites read their own copy of the names.
#[repr(C)]
#[derive(Debug, Clone)]
pub struct SkipTable {
    /// The C's header (count, padding), kept for its layout: the slice has its own count.
    _n: u32,
    _pad: u32,
    names: Arc<[EventName]>,
}

const _: () = assert!(core::mem::offset_of!(SkipTable, names) == 8);

/// Which of the opening sites asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SiteMode {
    /// opening.request: a sequence asks for an event (x1 its argument). The request always goes on.
    Request,
    /// opening.timeline: a timeline starts (x0 the player, x1 a pointer to its name). `Some(true)`: leave it
    /// unstarted.
    Timeline,
    /// opening.skipQuery: the event's script asks whether the latest event was skipped. `Some(true)`: answered, x0
    /// set.
    SkipQuery,
    /// No event plays any more (Hero's update out of an event, once the opening let him go): the arm is dropped.
    Released,
}

/// Why the skips were not published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SkipsError {
    /// The host has no table "events.skips".
    #[error("the host has no rule table events.skips")]
    NoTable,
}

impl SkipsError {
    /// A stable number for the error: 1 no table.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            SkipsError::NoTable => 1,
        }
    }
}

/// The names skipped now, `None` while no mod skips anything: what the sites read (an `Arc` swapped in whole).
static NAMES: RwLock<Option<Arc<[EventName]>>> = RwLock::new(None);
/// Some name is skipped: the one load [`SiteMode::Released`] costs while none is.
static ANY: AtomicBool = AtomicBool::new(false);
/// The latest event asked for is one a mod skips.
static ARMED: AtomicBool = AtomicBool::new(false);
static DONE: AtomicU32 = AtomicU32::new(0);

/// Events skipped since the start (`game_skips_done`: the tests', and the log's).
#[must_use]
pub fn done() -> u32 {
    DONE.load(Ordering::Relaxed)
}

/// The names skipped from now on (none: no skip) (`game_skips_set`). Copied, at most [`layout::SKIPS_MAX`], each cut
/// to [`layout::NAME_CAP`] - 1 bytes. Any thread.
pub fn set<S: AsRef<str>>(names: &[S]) -> Result<(), SkipsError> {
    let id = TableId::by_name("events.skips").ok_or(SkipsError::NoTable)?;
    let names: Arc<[EventName]> = names.iter().take(layout::SKIPS_MAX).map(|n| EventName::new(n.as_ref())).collect();
    let table = (!names.is_empty()).then(|| SkipTable { _n: names.len() as u32, _pad: 0, names: names.clone() });
    if table.is_none() {
        ARMED.store(false, Ordering::Relaxed);
    }
    ANY.store(table.is_some(), Ordering::Relaxed);
    *NAMES.write().unwrap_or_else(PoisonError::into_inner) = table.as_ref().map(|_| names);
    tables::publish(id, table.map(Box::new));
    Ok(())
}

/// The opening sites' part (`game_skips_site`, called by their engine callbacks before Skip opening's): `None` when
/// no mod skips anything (the caller goes on to Skip opening), else whether this site was answered (see
/// [`SiteMode`]).
pub fn site(g: &mut GuestCtx<'_>, mode: SiteMode) -> Option<bool> {
    if mode == SiteMode::Released {
        // (each of Hero's updates out of an event: one load while no mod skips)
        if !ANY.load(Ordering::Relaxed) {
            return None;
        }
        ARMED.store(false, Ordering::Relaxed);
        return Some(false);
    }
    let names = NAMES.read().unwrap_or_else(PoisonError::into_inner).clone()?;
    match mode {
        SiteMode::Request => {
            let arg = g.x(1);
            let p = if arg == 0 { 0 } else { layout::REQUEST_NAME.read(arg).unwrap_or(0) };
            let name = if p == 0 { Vec::new() } else { guest_text(p, layout::NAME_CAP - 1) };
            if !name.is_empty() {
                let hit = names.iter().any(|n| n.bytes() == name.as_slice());
                if hit && !ARMED.load(Ordering::Relaxed) {
                    let name = String::from_utf8_lossy(&name);
                    host_sys::log::info(&format!("skips: {name} asked for: a mod skips it"));
                }
                ARMED.store(hit, Ordering::Relaxed);
            }
            Some(false)
        }
        _ if !ARMED.load(Ordering::Relaxed) => Some(false),
        SiteMode::SkipQuery => {
            // (the latest event: skipped)
            g.set_x(0, 1);
            Some(true)
        }
        SiteMode::Timeline => {
            let player = g.x(0);
            if player != 0
                && let Some(hold) = layout::PLAYER_HOLD.read(player)
            {
                // (an unreadable hold is left: the timeline stays unstarted all the same)
                let _ = layout::PLAYER_HOLD.write(player, hold & !layout::PLAYER_HOLD_BIT);
            }
            DONE.fetch_add(1, Ordering::Relaxed);
            Some(true)
        }
        SiteMode::Released => Some(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    const BASE: u64 = 0x8a00_0000;

    // (the one test that sets the skips: they are shared by every test thread)
    #[test]
    fn a_named_event_is_armed_by_its_request_and_skips_its_timelines() {
        fake::reset();
        // (the player's hold is at +0xf25: past 0x4000 for this player, so the map reaches 0x5000)
        fake::map(BASE, 0x5000);
        let (arg, name, player) = (BASE, BASE + 0x3000, BASE + 0x3100);
        fake::write_u64(arg + layout::REQUEST_NAME.offset(), name);
        fake::write(name, b"Demo_Test\0");
        fake::write(player + layout::PLAYER_HOLD.offset(), &[0x3]);
        let mut raw = guest::Ctx::zeroed();
        let mut g = GuestCtx::new(&mut raw);

        set::<&str>(&[]).expect("the host has events.skips");
        assert_eq!(site(&mut g, SiteMode::Released), None, "no mod skips anything");
        assert_eq!(site(&mut g, SiteMode::SkipQuery), None);

        set(&["Demo_Test"]).expect("the host has events.skips");
        g.set_x(1, arg);
        assert_eq!(site(&mut g, SiteMode::Request), Some(false), "a request always goes on");
        g.set_x(0, player);
        assert_eq!(site(&mut g, SiteMode::Timeline), Some(true));
        assert_eq!(fake::read(player + layout::PLAYER_HOLD.offset(), 1), [0x2], "the hold let go");
        g.set_x(0, 0);
        assert_eq!(site(&mut g, SiteMode::SkipQuery), Some(true));
        assert_eq!(g.x(0), 1, "answered: skipped");

        assert_eq!(site(&mut g, SiteMode::Released), Some(false));
        assert_eq!(site(&mut g, SiteMode::Timeline), Some(false), "the arm dropped once no event plays");

        fake::write(name, b"Demo_Other\0");
        assert_eq!(site(&mut g, SiteMode::Request), Some(false));
        assert_eq!(site(&mut g, SiteMode::SkipQuery), Some(false), "another event asked for");
        set::<&str>(&[]).expect("the host has events.skips");
    }
}
