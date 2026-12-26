//! Per-site hits and time, measured where the hits are: hot is measured, not declared.
//!
//! Every hit of a site's dispatcher (a site whose chain holds more than a plain owner: a mod's handler, rules, a
//! listener) and of a mod's own site's slot is counted, in the hitting thread's own lane ([`crate::lane`]): no lock,
//! no contention. One hit in [`SAMPLE`] a thread is timed and counts for the others, so the time costs a clock read a
//! sixteenth of the hits. The main thread reads the totals once a frame ([`Frames::step`]): each site's hits and time
//! in the last frame, and whether its time is over [`BUDGET_NS`] a frame, said once a site in the log while it stays
//! over. A site with no hook in a dispatcher (nothing on it, or its owner alone in its slot) counts nothing, except a
//! plain site's while [`crate::cost`] counts (`HOS_FRAME_COST=1`).

use std::sync::atomic::{AtomicU64, Ordering};

use crate::lane::{self, LANES};
use crate::modsite;
use crate::table::SITE_COUNT;

/// One hit in this many, a thread, is timed.
pub const SAMPLE: u64 = 16;
/// The mods' time at one site a frame past which it is over budget: 0.5 ms.
pub const BUDGET_NS: u64 = 500_000;
/// Frames in a row over budget before the log says so.
pub const OVER_FRAMES: u32 = 30;

/// Where a counter is: one of the game's sites, or one of the mods' slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Counted {
    /// A site of the site table (its index).
    Site(usize),
    /// A slot of the mods' own sites.
    Slot(usize),
}

pub(crate) const PLACES: usize = SITE_COUNT + modsite::SLOTS;

impl Counted {
    fn index(self) -> usize {
        match self {
            Counted::Site(i) => i.min(SITE_COUNT.saturating_sub(1)),
            Counted::Slot(s) => SITE_COUNT + s.min(modsite::SLOTS - 1),
        }
    }
}

struct Lane {
    hits: [AtomicU64; PLACES],
    ns: [AtomicU64; PLACES],
}

static COUNTERS: [Lane; LANES] =
    [const { Lane { hits: [const { AtomicU64::new(0) }; PLACES], ns: [const { AtomicU64::new(0) }; PLACES] } }; LANES];

/// A hit begun: counted, and `Some(start)` when this one is timed (hand it to [`end`]).
#[inline]
#[must_use]
pub fn begin(at: Counted) -> Option<(usize, i64)> {
    let l = lane::mine()?;
    let i = at.index();
    // (one writer a lane: a load and a store, no read-modify-write on a shared line)
    let c = &COUNTERS[l].hits[i];
    let n = c.load(Ordering::Relaxed).wrapping_add(1);
    c.store(n, Ordering::Relaxed);
    n.is_multiple_of(SAMPLE).then(|| (l, host_sys::time::now_ns()))
}

/// A timed hit's end: its time, times [`SAMPLE`], added to its place.
#[inline]
pub fn end(at: Counted, started: Option<(usize, i64)>) {
    let Some((l, t0)) = started else { return };
    let dt = u64::try_from(host_sys::time::now_ns().saturating_sub(t0)).unwrap_or(0);
    let c = &COUNTERS[l].ns[at.index()];
    c.store(c.load(Ordering::Relaxed).wrapping_add(dt.saturating_mul(SAMPLE)), Ordering::Relaxed);
}

/// A place's totals since the start: hits, and time in nanoseconds (estimated from the timed hits).
#[must_use]
pub fn totals(at: Counted) -> (u64, u64) {
    let i = at.index();
    COUNTERS.iter().fold((0u64, 0u64), |(h, t), l| {
        (h.wrapping_add(l.hits[i].load(Ordering::Relaxed)), t.wrapping_add(l.ns[i].load(Ordering::Relaxed)))
    })
}

/// A place's totals by its index (the sites', then the mods' slots'), the lane `mine` apart from the others: what
/// [`crate::cost`] reports.
pub(crate) fn split_totals(i: usize, mine: Option<usize>) -> crate::cost::SiteCost {
    let mut c = crate::cost::SiteCost::default();
    for (l, lane) in COUNTERS.iter().enumerate() {
        let (h, t) = (lane.hits[i].load(Ordering::Relaxed), lane.ns[i].load(Ordering::Relaxed));
        if Some(l) == mine {
            c.main_hits = c.main_hits.wrapping_add(h);
            c.main_ns = c.main_ns.wrapping_add(t);
        } else {
            c.other_hits = c.other_hits.wrapping_add(h);
            c.other_ns = c.other_ns.wrapping_add(t);
        }
    }
    c
}

/// A place's name by its index: the site's, or `slot <n>` for a mods' own site's slot.
pub(crate) fn place_name(i: usize) -> std::borrow::Cow<'static, str> {
    if i < SITE_COUNT { crate::table::SITES[i].name.into() } else { format!("slot {}", i - SITE_COUNT).into() }
}

/// One place's last frame, as [`Frames::step`] measured it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Frame {
    /// Hits in the last frame.
    pub hits: u64,
    /// Time in the last frame, nanoseconds.
    pub ns: u64,
    /// Frames in a row over [`BUDGET_NS`].
    pub over: u32,
}

impl Frame {
    /// Whether it has been over budget [`OVER_FRAMES`] frames in a row.
    #[must_use]
    pub fn over_budget(&self) -> bool {
        self.over >= OVER_FRAMES
    }
}

/// The main thread's view of the places it follows: each one's totals at the last step and its last frame.
#[derive(Debug, Default)]
pub struct Frames {
    places: Vec<(Counted, (u64, u64), Frame)>,
}

impl Frames {
    /// The places followed: those of `at` (new ones from now, the others let go).
    pub fn follow(&mut self, at: impl IntoIterator<Item = Counted>) {
        let want: Vec<Counted> = at.into_iter().collect();
        self.places.retain(|(c, _, _)| want.contains(c));
        for c in want {
            if !self.places.iter().any(|(x, _, _)| *x == c) {
                self.places.push((c, totals(c), Frame::default()));
            }
        }
    }

    /// One frame on: each place's hits and time since the last step. `say` is told a place's name, once, when it has
    /// just been over budget [`OVER_FRAMES`] frames in a row.
    pub fn step(&mut self, mut say: impl FnMut(Counted, &Frame)) {
        for (c, last, f) in &mut self.places {
            let now = totals(*c);
            f.hits = now.0.wrapping_sub(last.0);
            f.ns = now.1.wrapping_sub(last.1);
            *last = now;
            f.over = if f.ns > BUDGET_NS { f.over.saturating_add(1) } else { 0 };
            if f.over == OVER_FRAMES {
                say(*c, f);
            }
        }
    }

    /// A place's last frame (zeros for one not followed).
    #[must_use]
    pub fn frame(&self, at: Counted) -> Frame {
        self.places.iter().find(|(c, _, _)| *c == at).map(|(_, _, f)| *f).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_are_counted_and_a_frame_is_the_difference() {
        let at = Counted::Slot(200);
        let mut f = Frames::default();
        f.follow([at]);
        for _ in 0..(SAMPLE * 2) {
            let s = begin(at);
            end(at, s);
        }
        let mut said = 0;
        f.step(|_, _| said += 1);
        assert_eq!(f.frame(at).hits, SAMPLE * 2);
        f.step(|_, _| said += 1);
        assert_eq!(f.frame(at).hits, 0, "none since");
        assert_eq!(said, 0, "far under budget");
        assert_eq!(f.frame(Counted::Slot(201)), Frame::default(), "not followed");
    }
}
