//! The mods' navmesh queries: the point on the navmesh closest to a position, asked on the main thread at the acquire
//! phase and made on the navmesh manager's update job's thread, after its update. The mods' `nav.closest` uses it.
//! docs/dev/reference/nav.md has what was read of the game, and what a run showed.
//!
//! Why not on the main thread: the game's query (`nav.closest`, f_80542dc0) takes the navmesh manager's reader/writer
//! lock shared, and the manager's update (f_80781b00, run as a job) holds it exclusively while it steps the navmesh
//! world, which may wait on job batches the main thread runs. A query from the main thread could wait on an update that
//! waits on the main thread. So the query is made by the update's own thread, at its return (`nav.updated`), with every
//! lock it took released and the navmesh as that update left it; the game's own readers (the AI's query nodes, the
//! movement code) take the same lock shared at the same time, as they always do.
//!
//! The hand-over is the rays' ([`crate::rays`]): a fixed array of slots, no lock: the main thread writes a slot's ask and
//! makes it asked (a release store); the update takes asked slots (a compare-and-swap to querying), queries, writes
//! the answer and makes it done; the main thread reads a done slot's answer (an acquire load) and frees it. An asker
//! that gives up ([`cancel`]) frees an asked slot at once, or marks a querying one dropped for the update to free. With
//! nothing asked the site is off; while it is on, an update with nothing asked reads one word.
//!
//! The request is built as the game's own callers build it on their stack ([`crate::layout::nav`]): a character type,
//! the position, how far to look, the game's default face filter, no navmesh object of the asker's, no flags. A mod has
//! no actor asking, so its character type is the map's first (0), and no cut of its own is passed over.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use game_sites::chain::{self, Handler};
use game_sites::{MainThread, SiteCx, SiteId};
use guest::GuestCtx;

use crate::call;
use crate::layout::nav as layout;
use crate::locations::Location;
use crate::mem;

/// Queries waiting or being made at once, every asker's together.
pub const QUERIES: usize = 128;

/// Most queries made by one update; the remainder wait for a later update.
const QUERIES_PER_UPDATE: usize = 32;

/// The site the queries are made at.
const SITE: &str = "nav.updated";

/// One query: the point on the navmesh closest to `position`, looked for within `radius` metres.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ask {
    /// Where to look from, in metres.
    pub position: [f32; 3],
    /// How far to look, in metres, along the ground and up and down alike.
    pub radius: f32,
}

/// A query's answer.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Answer {
    /// The game has no navmesh manager now (the title screen, a load), or the call was refused.
    #[default]
    NoNavMesh,
    /// No navmesh within the radius.
    Nothing,
    /// The closest point on the navmesh.
    Point([f32; 3]),
}

/// This build has the closest-point query, the manager's variable and the update's site (the bit of [`features`]).
pub const CLOSEST: u32 = 1 << 0;

/// What this build provides (`game_nav_features`): [`CLOSEST`], or nothing.
#[must_use]
pub fn features() -> u32 {
    let has =
        Location::nav_closest.func().is_some() && Location::nav_manager.addr() != 0 && SiteId::by_name(SITE).is_some();
    if has { CLOSEST } else { 0 }
}

fn put<T: mem::Scalar>(at: u64, off: u64, v: T) -> Option<()> {
    mem::write(at, off, v).then_some(())
}

/// The closest point to `ask`'s position, made on this thread (the update's): the request and the point out built
/// below the thread's own stack, as an event's parameters are put.
fn closest(g: &mut GuestCtx<'_>, ask: &Ask) -> Option<Answer> {
    // (the variable read as it is: 0 while the game has no manager)
    let manager = mem::read::<u64>(Location::nav_manager.addr(), 0)?;
    if manager == 0 {
        return Some(Answer::NoNavMesh);
    }
    if !ask.position.iter().all(|v| v.is_finite()) || !(ask.radius.is_finite() && ask.radius > 0.0) {
        return Some(Answer::Nothing);
    }
    let req = g.sp().checked_sub(layout::REQ_SIZE + layout::OUT_SIZE + layout::STACK_GAP)? & !0xf;
    let out = req + layout::REQ_SIZE;
    mem::at(req, 0, layout::REQ_SIZE + layout::OUT_SIZE)?;
    mem::write_bytes(req, 0, &[0u8; (layout::REQ_SIZE + layout::OUT_SIZE) as usize]).then_some(())?;
    put(req, layout::REQ_TYPE, 0i32)?;
    for (k, v) in ask.position.iter().enumerate() {
        put(req, layout::REQ_POS + 4 * k as u64, *v)?;
    }
    put(req, layout::REQ_RADIUS, ask.radius)?;
    // (the filter, the object and the flags stay 0: the game's default filter, no cut passed over, no flags)
    let found = call::nav::closest(g, req, manager, req, out).ok()?;
    if found & 1 == 0 {
        return Some(Answer::Nothing);
    }
    let point: [f32; 3] = core::array::from_fn(|k| mem::read::<f32>(out, 4 * k as u64).unwrap_or(f32::NAN));
    Some(if point.iter().all(|v| v.is_finite()) { Answer::Point(point) } else { Answer::Nothing })
}

// ---- the slots ----

/// A slot's state.
const FREE: u32 = 0;
const ASKED: u32 = 1;
const QUERYING: u32 = 2;
const DONE: u32 = 3;
const DROPPED: u32 = 4;

/// One slot: its state, the ask (the main thread's, before it is asked) and the answer (the update's, before it is
/// done). Which side may touch the ask and the answer is the state's: their locks are never contended.
struct Slot {
    state: AtomicU32,
    ask: Mutex<Ask>,
    answer: Mutex<Answer>,
}

impl Slot {
    const fn new() -> Self {
        Self {
            state: AtomicU32::new(FREE),
            ask: Mutex::new(Ask { position: [0.0; 3], radius: 0.0 }),
            answer: Mutex::new(Answer::NoNavMesh),
        }
    }

    fn put_ask(&self, a: &Ask) {
        *self.ask.lock().unwrap_or_else(PoisonError::into_inner) = *a;
    }

    fn get_ask(&self) -> Ask {
        *self.ask.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put_answer(&self, a: Answer) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = a;
    }

    fn get_answer(&self) -> Answer {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Every slot, and how many are asked and not yet taken by an update.
struct Queries {
    slots: [Slot; QUERIES],
    waiting: AtomicU32,
    next: AtomicUsize,
    /// (the main thread's: whether the site is on)
    site_on: AtomicBool,
}

static QUERIES_NOW: Queries = Queries::new();

impl Queries {
    const fn new() -> Self {
        Self {
            slots: [const { Slot::new() }; QUERIES],
            waiting: AtomicU32::new(0),
            next: AtomicUsize::new(0),
            site_on: AtomicBool::new(false),
        }
    }

    /// The main thread: a free slot asked, its number; `None` when every slot is taken.
    fn ask(&self, a: &Ask) -> Option<usize> {
        let (i, slot) = self.slots.iter().enumerate().find(|(_, s)| s.state.load(Ordering::Acquire) == FREE)?;
        slot.put_ask(a);
        self.waiting.fetch_add(1, Ordering::AcqRel);
        slot.state.store(ASKED, Ordering::Release);
        Some(i)
    }

    /// The update's thread: a bounded batch, starting at a rotating slot so waiting slots get a turn.
    fn update(&self, g: &mut GuestCtx<'_>, mut query: impl FnMut(&mut GuestCtx<'_>, &Ask) -> Option<Answer>) {
        if self.waiting.load(Ordering::Acquire) == 0 {
            return;
        }
        let start = self.next.fetch_add(QUERIES_PER_UPDATE, Ordering::Relaxed) % QUERIES;
        let mut made = 0;
        for offset in 0..QUERIES {
            let slot = &self.slots[(start + offset) % QUERIES];
            if slot.state.compare_exchange(ASKED, QUERYING, Ordering::AcqRel, Ordering::Acquire).is_err() {
                continue;
            }
            self.waiting.fetch_sub(1, Ordering::AcqRel);
            slot.put_answer(query(g, &slot.get_ask()).unwrap_or_default());
            if slot.state.compare_exchange(QUERYING, DONE, Ordering::Release, Ordering::Acquire).is_err() {
                // (dropped: its asker gave up)
                slot.state.store(FREE, Ordering::Release);
            }
            made += 1;
            if made == QUERIES_PER_UPDATE {
                break;
            }
        }
    }

    /// The main thread: a done slot's answer, and the slot freed; `None` while it waits or is being made.
    fn take(&self, i: usize) -> Option<Answer> {
        let slot = self.slots.get(i)?;
        if slot.state.load(Ordering::Acquire) != DONE {
            return None;
        }
        let out = slot.get_answer();
        slot.state.store(FREE, Ordering::Release);
        Some(out)
    }

    /// The main thread: the slot given up, freed now or by the update that makes it.
    fn cancel(&self, i: usize) {
        let Some(slot) = self.slots.get(i) else { return };
        match slot.state.compare_exchange(ASKED, FREE, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                self.waiting.fetch_sub(1, Ordering::AcqRel);
            }
            Err(QUERYING) => {
                if let Err(DONE) = slot.state.compare_exchange(QUERYING, DROPPED, Ordering::AcqRel, Ordering::Acquire) {
                    slot.state.store(FREE, Ordering::Release);
                }
            }
            Err(DONE) => slot.state.store(FREE, Ordering::Release),
            Err(_) => {}
        }
    }

    fn waiting(&self) -> u32 {
        self.waiting.load(Ordering::Acquire)
    }
}

/// Turns the update's site on or off.
fn site(on: bool) {
    let Some(id) = SiteId::by_name(SITE) else { return };
    let handler = on.then_some(Handler::Fn(on_nav_updated));
    if let Err(e) = chain::set_owner(id, handler) {
        host_sys::log::warn(&format!("mods: nav: {e}"));
    }
}

/// A query asked, on the main thread (`game_nav_ask`): its slot, or `None` when every slot is taken or the build has
/// no navmesh queries. The first ask turns the update's site on.
pub fn ask(_main: &MainThread, ask: &Ask) -> Option<usize> {
    if features() & CLOSEST == 0 {
        return None;
    }
    let slot = QUERIES_NOW.ask(ask)?;
    if !QUERIES_NOW.site_on.swap(true, Ordering::Relaxed) {
        site(true);
    }
    Some(slot)
}

/// The slot's answer, on the main thread (`game_nav_take`): once made, the answer (the slot freed); `None` while it
/// waits or is being made.
#[must_use]
pub fn take(_main: &MainThread, slot: usize) -> Option<Answer> {
    QUERIES_NOW.take(slot)
}

/// The asker gives the slot up, on the main thread (`game_nav_cancel`): freed now, or by the update that makes it.
pub fn cancel(_main: &MainThread, slot: usize) {
    QUERIES_NOW.cancel(slot);
}

/// Queries asked and not yet taken by an update (`game_nav_waiting`): any thread, one load.
#[must_use]
pub fn waiting() -> u32 {
    QUERIES_NOW.waiting()
}

/// The update's site off, on the main thread, once nothing waits (`game_nav_idle`): the asker calls it when it has no
/// query left.
pub fn idle(_main: &MainThread) {
    if !QUERIES_NOW.site_on.load(Ordering::Relaxed) || QUERIES_NOW.waiting() != 0 {
        return;
    }
    QUERIES_NOW.site_on.store(false, Ordering::Relaxed);
    site(false);
}

/// `nav.updated`, while queries are asked: a batch made on the update's thread (every register kept).
pub(crate) fn on_nav_updated(cx: &mut SiteCx<'_, '_>) -> i32 {
    QUERIES_NOW.update(cx.guest(), closest);
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::fake as locations;
    use host_sys::call::CallResult;
    use host_sys::fake;

    const ASK: Ask = Ask { position: [1.0, 120.0, -3.0], radius: 2.0 };

    fn ctx() -> guest::Ctx {
        guest::Ctx::zeroed()
    }

    #[test]
    fn a_query_is_asked_made_and_taken() {
        let q = Queries::new();
        let i = q.ask(&ASK).unwrap();
        assert_eq!(q.waiting(), 1);
        assert_eq!(q.take(i), None, "waits");
        let mut raw = ctx();
        let mut g = GuestCtx::new(&mut raw);
        q.update(&mut g, |_, a| {
            assert_eq!(*a, ASK);
            Some(Answer::Point([1.0, 118.5, -3.0]))
        });
        assert_eq!(q.waiting(), 0);
        assert_eq!(q.take(i), Some(Answer::Point([1.0, 118.5, -3.0])));
        assert_eq!(q.take(i), None, "the slot freed");
        // (a query the game refused reads as no navmesh)
        let i = q.ask(&ASK).unwrap();
        q.update(&mut g, |_, _| None);
        assert_eq!(q.take(i), Some(Answer::NoNavMesh));
    }

    #[test]
    fn a_cancelled_query_is_freed_or_dropped_for_the_update() {
        let q = Queries::new();
        let i = q.ask(&ASK).unwrap();
        q.cancel(i);
        assert_eq!(q.waiting(), 0, "freed at once");
        let mut raw = ctx();
        let mut g = GuestCtx::new(&mut raw);
        let mut made = 0;
        q.update(&mut g, |_, _| {
            made += 1;
            Some(Answer::Nothing)
        });
        assert_eq!(made, 0, "not made");
        // (given up while being made: dropped, then freed by the update)
        let i = q.ask(&ASK).unwrap();
        q.update(&mut g, |_, _| {
            q.cancel(i);
            Some(Answer::Nothing)
        });
        assert_eq!(q.slots[i].state.load(Ordering::Acquire), FREE);
        assert_eq!(q.take(i), None);
    }

    #[test]
    fn every_slot_taken_refuses_an_ask() {
        let q = Queries::new();
        for _ in 0..QUERIES {
            assert!(q.ask(&ASK).is_some());
        }
        assert_eq!(q.ask(&ASK), None);
    }

    #[test]
    fn updates_bound_batches_and_give_later_slots_a_turn() {
        let q = Queries::new();
        let slots: Vec<_> = (0..QUERIES).map(|_| q.ask(&ASK).unwrap()).collect();
        let mut raw = ctx();
        let mut g = GuestCtx::new(&mut raw);
        for batch in 0..QUERIES / QUERIES_PER_UPDATE {
            let mut made = 0;
            q.update(&mut g, |_, _| {
                made += 1;
                Some(Answer::Nothing)
            });
            assert_eq!(made, QUERIES_PER_UPDATE);
            for &i in &slots[batch * QUERIES_PER_UPDATE..(batch + 1) * QUERIES_PER_UPDATE] {
                assert_eq!(q.take(i), Some(Answer::Nothing));
                // Refill earlier slots; they must not starve the later ones.
                assert_eq!(q.ask(&ASK), Some(i));
            }
        }
    }

    /// A made-up navmesh manager whose query finds the floor 1.5 m below a position within 2 m, and records each
    /// request as the game's call would read it.
    fn game(stack: u64, manager: u64) -> std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>> {
        const VAR: u64 = 0x8100_0000;
        fake::reset();
        locations::reset();
        fake::map(stack, 0x2000);
        fake::map(VAR, 0x100);
        fake::write_u64(VAR, manager);
        locations::set(Location::nav_manager, VAR);
        locations::set(Location::nav_closest, 0x8400_0000);
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = std::rc::Rc::clone(&seen);
        fake::add_function(0x8400_0000, move |a| {
            assert_eq!(a[0], 0x8800_0000, "the manager");
            assert_eq!(a[3], 0, "no face info asked");
            let req = fake::read(a[1], layout::REQ_SIZE as usize);
            log.borrow_mut().push(req.clone());
            let f = |o: u64| f32::from_le_bytes(req[o as usize..o as usize + 4].try_into().unwrap());
            let (x, y, z, r) =
                (f(layout::REQ_POS), f(layout::REQ_POS + 4), f(layout::REQ_POS + 8), f(layout::REQ_RADIUS));
            if r < 1.5 {
                return CallResult::default();
            }
            for (k, v) in [x, y - 1.5, z].iter().enumerate() {
                fake::write_u32(a[2] + 4 * k as u64, v.to_bits());
            }
            CallResult { x0: 1, ..CallResult::default() }
        });
        seen
    }

    #[test]
    fn the_request_is_built_as_the_games_callers_build_it() {
        const STACK: u64 = 0x8000_0000;
        let seen = game(STACK, 0x8800_0000);
        let mut raw = ctx();
        raw.x[31] = STACK + 0x2000;
        let mut g = GuestCtx::new(&mut raw);
        assert_eq!(closest(&mut g, &ASK), Some(Answer::Point([1.0, 118.5, -3.0])));
        let req = seen.borrow()[0].clone();
        let i32_at = |o: u64| i32::from_le_bytes(req[o as usize..o as usize + 4].try_into().unwrap());
        let u64_at = |o: u64| u64::from_le_bytes(req[o as usize..o as usize + 8].try_into().unwrap());
        let f = |o: u64| f32::from_le_bytes(req[o as usize..o as usize + 4].try_into().unwrap());
        assert_eq!(i32_at(layout::REQ_TYPE), 0, "the map's first character type");
        assert_eq!([f(layout::REQ_POS), f(layout::REQ_POS + 4), f(layout::REQ_POS + 8)], ASK.position);
        assert_eq!(f(layout::REQ_RADIUS), 2.0);
        assert_eq!((u64_at(layout::REQ_FILTER), u64_at(layout::REQ_OBJECT)), (0, 0), "the default filter, no object");
        assert_eq!(&req[layout::REQ_FLAGS as usize..layout::REQ_FLAGS as usize + 2], &[0, 0], "no flags");
        // (below the stack, 16-byte aligned, clear of the caller's frame)
        let at = (STACK + 0x2000 - layout::REQ_SIZE - layout::OUT_SIZE - layout::STACK_GAP) & !0xf;
        assert_eq!(fake::read(at + layout::REQ_RADIUS, 4), 2.0f32.to_le_bytes());
    }

    #[test]
    fn nothing_near_no_manager_and_a_bad_ask_answer_without_a_point() {
        const STACK: u64 = 0x8000_0000;
        let seen = game(STACK, 0x8800_0000);
        let mut raw = ctx();
        raw.x[31] = STACK + 0x2000;
        let mut g = GuestCtx::new(&mut raw);
        // (too small a radius for the made-up floor: none found)
        assert_eq!(closest(&mut g, &Ask { radius: 1.0, ..ASK }), Some(Answer::Nothing));
        // (a position or radius that is no number: not asked of the game)
        let n = seen.borrow().len();
        assert_eq!(closest(&mut g, &Ask { position: [f32::NAN, 0.0, 0.0], ..ASK }), Some(Answer::Nothing));
        assert_eq!(closest(&mut g, &Ask { radius: 0.0, ..ASK }), Some(Answer::Nothing));
        assert_eq!(seen.borrow().len(), n, "not asked of the game");
        // (no manager now: the title screen, a load)
        fake::write_u64(0x8100_0000, 0);
        assert_eq!(closest(&mut g, &ASK), Some(Answer::NoNavMesh));
        assert_eq!(seen.borrow().len(), n, "not asked of the game");
    }

    #[test]
    fn the_feature_needs_the_call_the_manager_and_the_site() {
        fake::reset();
        locations::reset();
        assert_eq!(features(), 0);
        fake::add_function(0x8400_0000, |_| CallResult::default());
        locations::set(Location::nav_closest, 0x8400_0000);
        locations::set(Location::nav_manager, 0x8100_0000);
        assert_eq!(features() & CLOSEST != 0, SiteId::by_name(SITE).is_some());
    }
}
