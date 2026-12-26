//! A site's chain: everything that runs at a site, published whole, and how a hook runs it.
//!
//! A chain has two parts:
//!
//! - **handlers** ([`add`]), outermost, lowest priority first, the earlier added first among equals. Each runs the
//!   rest with [`SiteCx::next`] and answers what it wants, as MixinExtras' wrap handlers do;
//! - **the core**, innermost: the site's owner (the engine's callback, or the one [`set_owner`] gives) and its
//!   subscribers ([`subscribe`]), called in order (the owner first, then by order number, then by when they came),
//!   with one answerer: the first in that order that asks to answer. The core's answer is the answerer's, and only
//!   it may write the site's arguments. In the core, `next` answers 0: it is the chain's end.
//!
//! What a hook calls is worked out again whenever any part changes ([`publish`]):
//!
//! - nothing: the flag off and the slot `hos_site_none`;
//! - no handler and the owner alone: the owner in the slot itself (a C owner directly; a Rust function through the
//!   site's plain trampoline), as cheap as the C was; the same for one Rust function's handler around an empty core;
//! - otherwise: the site's dispatcher, which counts itself in, loads the chain and runs it.
//!
//! A chain is never written once published. The one it replaces is retired with the site's readers and dropped once
//! every hook that could have loaded it has left ([`SiteReaders`]), so a handler that was removed is let go only after
//! no hook can still run it, and a site that is never idle still lets go.

use core::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use guest::GuestCtx;
use host_sys::Ctx;

use crate::retire::{self, Gone, SiteReaders};
use crate::table::{CSiteFn, SITE_COUNT, SITES};
use crate::{SiteError, SiteId};

/// A Rust callback at a site.
pub type SiteFn = fn(&mut SiteCx<'_, '_>) -> i32;

/// A Rust callback with state of its own (a mod's handler).
pub type SharedSiteFn = Arc<dyn Fn(&mut SiteCx<'_, '_>) -> i32 + Send + Sync>;

/// What runs at a site.
#[derive(Clone)]
pub enum Handler {
    /// A Rust function.
    Fn(SiteFn),
    /// A Rust closure with its state; let go once no hook can run it any more.
    Shared(SharedSiteFn),
    /// A C function of the host's (a host feature on a site: the zstd decodes, the mouse look).
    C(CSiteFn),
}

impl Handler {
    /// Run a callback against a stand-in guest register file.
    #[cfg(feature = "fake")]
    pub fn run_for_test(&self, site: SiteId, raw: &mut Ctx) -> i32 {
        let guest = GuestCtx::new(raw);
        self.call(&mut SiteCx { guest, site: site.0, chain: &EMPTY_CHAIN, at: 0, answers: true, callee: Some(0) })
    }

    fn call(&self, cx: &mut SiteCx<'_, '_>) -> i32 {
        match self {
            Handler::Fn(f) => f(cx),
            Handler::Shared(f) => f(cx),
            Handler::C(f) => cx.call_c(*f),
        }
    }
}

impl core::fmt::Debug for Handler {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Handler::Fn(_) => f.write_str("Handler::Fn"),
            Handler::Shared(_) => f.write_str("Handler::Shared"),
            Handler::C(_) => f.write_str("Handler::C"),
        }
    }
}

/// How a subscriber takes part in a site's core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SubFlags {
    /// It asks to be the site's one answerer (its answer the site's, its writes allowed).
    pub answer: bool,
    /// With `answer`: while another answers, it is called anyway, told it does not answer, to read.
    pub read_if_outranked: bool,
}

/// The order numbers of a site's core: the engine's own callback first, the game services next, the mods after them
/// by their load order.
pub mod order {
    /// The engine's own callback.
    pub const ENGINE: u32 = 0;
    /// The game services (one number each).
    pub const SERVICE: u32 = 0x1000;
    /// The mods, plus their load order.
    pub const MOD: u32 = 0x1_0000;
}

/// Handlers one site takes at most.
pub const HANDLERS: usize = 8;
/// Subscribers one site takes at most, its owner among them.
pub const SUBSCRIBERS: usize = 12;

/// The running site's context: the guest thread's registers and the chain's place.
pub struct SiteCx<'g, 'c> {
    guest: GuestCtx<'g>,
    /// The site that runs (its index): the plain trampoline's has no chain to name it.
    site: usize,
    chain: &'c Chain,
    at: usize,
    answers: bool,
    /// The replace site's callee, taken as the chain starts; `None` at a site of any other form, where no hook stores
    /// one: nothing is read at its hit, and nothing put back between its handlers.
    callee: Option<u64>,
}

/// The callee a hit of site `i` keeps: a replace site's (its hook stored it just before), else none. A site the
/// tables do not describe is taken as a replace site.
#[inline]
fn hit_callee(i: usize) -> Option<u64> {
    let replace = SITES[i].form.is_none_or(|f| f.form == crate::table::Form::Replace);
    replace.then(host_sys::call::site_callee)
}

impl<'g> SiteCx<'g, '_> {
    /// The guest thread's registers at the site.
    pub fn guest(&mut self) -> &mut GuestCtx<'g> {
        &mut self.guest
    }

    /// The site that runs.
    #[must_use]
    pub fn site(&self) -> SiteId {
        SiteId(self.site)
    }

    /// Whether this callback is the site's answerer: its answer is the site's, and it may write the site's
    /// arguments. A handler (outside the core) always is, for what it returns.
    #[must_use]
    pub fn answers(&self) -> bool {
        self.answers
    }

    /// The function a replace site's hook stored before the chain ran (`hos_site_callee`): what its callback calls.
    /// At a site of another form, the thread's value now (no hook of it stored one).
    #[must_use]
    pub fn callee(&self) -> u64 {
        self.callee.unwrap_or_else(host_sys::call::site_callee)
    }

    /// The replace site's callee put back for the next callback (another's call into the game may have changed it).
    fn restore_callee(&self) {
        if let Some(c) = self.callee {
            host_sys::call::set_site_callee(c);
        }
    }

    /// In a handler: the rest of the chain (the next handlers, then the core), and its answer. In the core: 0.
    #[allow(clippy::should_implement_trait, reason = "a hook chain's next(), as every mod calls it; not an iterator")]
    pub fn next(&mut self) -> i32 {
        if self.at >= self.chain.wraps.len() {
            return 0;
        }
        let here = self.at;
        self.at += 1;
        let r = self.run_connection();
        self.at = here;
        r
    }

    /// The connection at the cursor: a handler, or the whole core.
    fn run_connection(&mut self) -> i32 {
        let chain = self.chain;
        if let Some(h) = chain.wraps.get(self.at) {
            self.restore_callee();
            let saved = self.answers;
            self.answers = true;
            let r = h.call(self);
            self.answers = saved;
            return r;
        }
        let mut answer = 0;
        for e in &chain.core {
            // (each in the core sees the site's own callee: another's call into the game may have changed it)
            self.restore_callee();
            let saved = self.answers;
            self.answers = e.answers;
            let r = e.handler.call(self);
            self.answers = saved;
            if e.answers {
                answer = r;
            }
        }
        answer
    }

    /// Calls a C callback with the raw context, its place in the chain kept for its `hos_site_next`.
    fn call_c(&mut self, f: CSiteFn) -> i32 {
        let raw = self.guest.as_raw();
        let me = core::ptr::from_mut(self).cast::<c_void>();
        let place = places::claim(raw);
        let saved = place.map(|p| p.swap(me, Ordering::AcqRel));
        // SAFETY: raw is this hook's own context, which the guest borrow above came from; nothing touches self
        // through its reference while the C runs (a hos_site_next it makes reaches self through `me`, below).
        let r = unsafe { f(raw) };
        if let (Some(p), Some(s)) = (place, saved) {
            p.store(s, Ordering::Release);
        }
        r
    }
}

pub(crate) struct CoreEntry {
    handler: Handler,
    answers: bool,
}

/// A site's chain as published.
pub(crate) struct Chain {
    wraps: Vec<Handler>,
    core: Vec<CoreEntry>,
}

static EMPTY_CHAIN: Chain = Chain { wraps: Vec::new(), core: Vec::new() };

/// Each site's published chain (null when nothing runs there).
static CHAINS: [AtomicPtr<Chain>; SITE_COUNT] = [const { AtomicPtr::new(core::ptr::null_mut()) }; SITE_COUNT];
/// Each site's readers: the hooks in its dispatcher now, in two counts each on a cache line of its own, so that the hot
/// path of one site does not fight over a line with others', and a busy site still lets its retired chains go
/// ([`SiteReaders`] has the argument).
static READERS: [SiteReaders; SITE_COUNT] = [const { SiteReaders::new() }; SITE_COUNT];
/// Each site's Rust owner for the plain trampoline (a `SiteFn` as a pointer; null when the slot is not plain).
static PLAIN: [AtomicPtr<()>; SITE_COUNT] = [const { AtomicPtr::new(core::ptr::null_mut()) }; SITE_COUNT];

/// The site's dispatcher: what the slot holds while the site has more than a plain owner.
pub(crate) fn dispatch(i: usize, c: *mut Ctx) -> c_int {
    let timed = crate::stats::begin(crate::stats::Counted::Site(i));
    // (in, then the chain: seq_cst both, as the publisher's swap and the reclaim's looks at the counts are)
    let e = READERS[i].enter();
    let p = CHAINS[i].load(Ordering::SeqCst);
    let mut r = 0;
    // SAFETY: a chain published in CHAINS is freed only once no reader counted in before it was replaced is left
    // (retire::SiteReaders), and this hook is counted in from before its load until after its last use. c is the context the
    // lifted code handed this hook.
    if let (Some(chain), Some(guest)) = (unsafe { p.as_ref() }, unsafe { GuestCtx::from_raw(c) }) {
        let mut cx = SiteCx { guest, site: i, chain, at: 0, answers: true, callee: hit_callee(i) };
        r = cx.run_connection();
    }
    READERS[i].leave(e);
    crate::stats::end(crate::stats::Counted::Site(i), timed);
    r
}

/// A fake game's hit of the site (the feature `fake`: `Longshot.exe mod test`), as the lifted code's hook there would
/// run it: its chain, or its plain owner. `c` is a context the fake game made, with the site's registers set.
#[cfg(feature = "fake")]
pub fn fake_hit(site: SiteId, c: &mut Ctx) -> c_int {
    let c = core::ptr::from_mut(c);
    if CHAINS[site.0].load(Ordering::SeqCst).is_null() { plain(site.0, c) } else { dispatch(site.0, c) }
}

/// The plain trampoline: a site whose only callback is a Rust function (its owner, or one handler around an empty
/// core), called with no chain to walk. An owner is called uncounted, as cheap as the C was; a handler (its pointer
/// tagged in PLAIN) is counted in the site's readers as the dispatcher is, so that its removal's grace still holds.
pub(crate) fn plain(i: usize, c: *mut Ctx) -> c_int {
    let p = PLAIN[i].load(Ordering::SeqCst);
    if p.is_null() {
        // (the slot was read before a publish took the site off plain: the dispatcher has what runs now)
        return dispatch(i, c);
    }
    if p as usize & COUNTED == 0 {
        return plain_call(i, p, c);
    }
    // (in, then the function again, as the dispatcher loads its chain: the one loaded before may be removed by now)
    let e = READERS[i].enter();
    let p = PLAIN[i].load(Ordering::SeqCst);
    let r = if p.is_null() { 0 } else { plain_call(i, (p as usize & !COUNTED) as *mut (), c) };
    READERS[i].leave(e);
    r
}

/// PLAIN's tag on a handler's function: called counted in the site's readers.
const COUNTED: usize = 1;

fn plain_call(i: usize, p: *mut (), c: *mut Ctx) -> c_int {
    // SAFETY: PLAIN holds only SiteFn pointers (publish stores them, a handler's tagged), which live for the whole run.
    let f: SiteFn = unsafe { core::mem::transmute::<*mut (), SiteFn>(p) };
    // SAFETY: c is the context the lifted code handed this hook.
    let Some(guest) = (unsafe { GuestCtx::from_raw(c) }) else { return 0 };
    let mut cx = SiteCx { guest, site: i, chain: &EMPTY_CHAIN, at: 0, answers: true, callee: hit_callee(i) };
    // (counted only for a measurement, HOS_FRAME_COST: a plain site is meant to be as cheap as the C was)
    if crate::cost::on() {
        let timed = crate::stats::begin(crate::stats::Counted::Site(i));
        let r = f(&mut cx);
        crate::stats::end(crate::stats::Counted::Site(i), timed);
        return r;
    }
    f(&mut cx)
}

/// The places of the guest contexts that run a C handler now, so that its `hos_site_next(c)` finds its chain. The
/// context's, not the OS thread's: a guest fiber can resume on another OS thread in the middle of a handler, and its
/// chain goes on there. A context claims a place at its first C handler and keeps it (contexts live as long as their
/// guest threads, and an address used again is the same key). Past `PLACES` contexts, a C handler still runs, but its
/// `hos_site_next` answers 0.
mod places {
    use super::{AtomicPtr, Ctx, Ordering, c_void};

    const PLACES: usize = 1024;

    struct Place {
        ctx: AtomicPtr<Ctx>,
        at: AtomicPtr<c_void>,
    }

    static TABLE: [Place; PLACES] =
        [const { Place { ctx: AtomicPtr::new(core::ptr::null_mut()), at: AtomicPtr::new(core::ptr::null_mut()) } };
            PLACES];

    fn start(c: *mut Ctx) -> usize {
        // (Fibonacci hashing of the address, 10 bits: PLACES)
        ((c as usize as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 54) as usize % PLACES
    }

    /// The context's place, claimed when it has none.
    pub(super) fn claim(c: *mut Ctx) -> Option<&'static AtomicPtr<c_void>> {
        find(c, true)
    }

    /// The context's place, `None` when it has none.
    pub(super) fn find(c: *mut Ctx, claim: bool) -> Option<&'static AtomicPtr<c_void>> {
        let mut i = start(c);
        for _ in 0..PLACES {
            let p = &TABLE[i];
            let at = p.ctx.load(Ordering::Acquire);
            if at == c {
                return Some(&p.at);
            }
            if at.is_null() {
                if !claim {
                    return None; // (an empty place ends the probe: places are never given back)
                }
                match p.ctx.compare_exchange(core::ptr::null_mut(), c, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => return Some(&p.at),
                    Err(now) if now == c => return Some(&p.at),
                    Err(_) => {}
                }
            }
            i = (i + 1) % PLACES;
        }
        None
    }
}

/// `hos_site_next` for a C handler: the rest of its chain.
pub(crate) fn next_for_c(c: *mut Ctx) -> c_int {
    let Some(place) = places::find(c, false) else { return 0 };
    let p = place.load(Ordering::Acquire).cast::<SiteCx<'static, 'static>>();
    // SAFETY: a non-null place holds the SiteCx of the chain that called this context's C handler, which is on that
    // chain's stack and alive until the handler returns; nothing else uses it meanwhile (its owner waits in call_c).
    match unsafe { p.as_mut() } {
        Some(cx) => cx.next(),
        None => 0,
    }
}

// ---- the writers' side: what each site has, under one lock (a hook never takes it) ----

struct HandlerEntry {
    handle: u64,
    priority: i32,
    handler: Handler,
}

struct SubEntry {
    handle: u64,
    order: u32,
    seq: u64,
    flags: SubFlags,
    handler: Handler,
    who: String,
}

#[derive(Default)]
struct SiteState {
    owner: Option<Handler>,
    /// Whether the owner is the engine's, installed at start (an outcome site's may only be that one).
    engine_owner: bool,
    handlers: Vec<HandlerEntry>,
    subs: Vec<SubEntry>,
    answerer: Option<String>,
}

/// A clash: at the site, `refused` (which asked to answer) is outranked by `holder`, who answers.
pub type ClashFn = fn(SiteId, &str, &str);

struct Registry {
    sites: Vec<SiteState>,
    next: u64,
    clashes: Vec<(usize, String, String)>,
    clash_fn: Option<ClashFn>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn registry() -> MutexGuard<'static, Option<Registry>> {
    let mut g = REGISTRY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if g.is_none() {
        *g = Some(Registry {
            sites: (0..SITE_COUNT).map(|_| SiteState::default()).collect(),
            next: 0,
            clashes: Vec::new(),
            clash_fn: None,
        });
    }
    g
}

fn site_state(reg: &mut Registry, site: SiteId) -> &mut SiteState {
    &mut reg.sites[site.0]
}

fn clash(reg: &mut Registry, i: usize, holder: &str, refused: &str) {
    if reg.clashes.iter().any(|(s, h, r)| *s == i && h == holder && r == refused) {
        return;
    }
    reg.clashes.push((i, holder.to_owned(), refused.to_owned()));
    if let Some(f) = reg.clash_fn {
        f(SiteId(i), holder, refused);
    }
}

/// Works out site `i`'s chain, slot and flag again from its owner, handlers and subscribers (under the lock).
fn publish(reg: &mut Registry, i: usize) {
    let mut wraps: Vec<&HandlerEntry> = reg.sites[i].handlers.iter().collect();
    // (stable: the earlier added first among equal priorities)
    wraps.sort_by_key(|h| h.priority);
    let wraps: Vec<Handler> = wraps.into_iter().map(|h| h.handler.clone()).collect();

    struct Candidate<'a> {
        order: u32,
        seq: u64,
        flags: SubFlags,
        handler: &'a Handler,
        who: &'a str,
    }
    let st = &reg.sites[i];
    let mut all: Vec<Candidate<'_>> = Vec::new();
    if let Some(owner) = &st.owner {
        all.push(Candidate {
            order: order::ENGINE,
            seq: 0,
            flags: SubFlags { answer: true, read_if_outranked: false },
            handler: owner,
            who: "engine",
        });
    }
    let mut subs: Vec<&SubEntry> = st.subs.iter().collect();
    subs.sort_by_key(|s| (s.order, s.seq));
    all.extend(subs.into_iter().map(|s| Candidate {
        order: s.order,
        seq: s.seq,
        flags: s.flags,
        handler: &s.handler,
        who: &s.who,
    }));
    // (the owner first at order 0, then by order, then by when they came)
    all.sort_by_key(|c| (c.order, c.seq));

    let mut core = Vec::new();
    let mut holder: Option<String> = None;
    let mut clashes = Vec::new();
    for c in &all {
        let mut answers = false;
        if c.flags.answer {
            match &holder {
                None => {
                    holder = Some(c.who.to_owned());
                    answers = true;
                }
                Some(h) => {
                    clashes.push((h.clone(), c.who.to_owned()));
                    if !c.flags.read_if_outranked {
                        continue;
                    }
                }
            }
        }
        core.push(CoreEntry { handler: c.handler.clone(), answers });
    }
    reg.sites[i].answerer.clone_from(&holder);
    for (h, r) in clashes {
        clash(reg, i, &h, &r);
    }

    let def = &SITES[i];
    let live = !wraps.is_empty() || !core.is_empty();
    // (plain: the owner alone, or one Rust function's handler around an empty core (a system mod's on a site of its
    // own: widescreen's, sprint-walk's), whose `next` answers 0 either way. Only what lives for the run: a C function,
    // a `SiteFn`, never a closure. The handler's pointer is tagged, so plain counts it in the readers; one that cannot
    // take the tag goes through the dispatcher)
    let plain_owner = match (wraps.as_slice(), core.as_slice()) {
        ([], [only]) if only.answers => Some((only.handler.clone(), 0)),
        ([h @ Handler::Fn(f)], []) if *f as usize & COUNTED == 0 => Some((h.clone(), COUNTED)),
        _ => None,
    };
    let chain = live.then(|| Box::new(Chain { wraps, core }));
    let new_ptr = chain.map_or(core::ptr::null_mut(), Box::into_raw);
    // (the chain first, then the slot, then the flag: a hook that sees the flag calls a callback that has what it
    // needs. Off: the flag first)
    let old = CHAINS[i].swap(new_ptr, Ordering::SeqCst);
    if live {
        let slot: *mut () = match plain_owner {
            Some((Handler::C(f), _)) => f as *mut (),
            Some((Handler::Fn(f), tag)) => {
                PLAIN[i].store((f as usize | tag) as *mut (), Ordering::SeqCst);
                def.plain as *mut ()
            }
            _ => def.dispatch as *mut (),
        };
        if !matches!(plain_owner, Some((Handler::Fn(_), _))) {
            // (a hook that read the plain slot before this finds no function: it goes to the dispatcher, counted)
            PLAIN[i].store(core::ptr::null_mut(), Ordering::SeqCst);
        }
        def.slot.store(slot, Ordering::Release);
        def.on.store(1, Ordering::Release);
    } else {
        def.on.store(0, Ordering::Release);
        def.slot.store(crate::slot::NONE, Ordering::Release);
        PLAIN[i].store(core::ptr::null_mut(), Ordering::SeqCst);
    }
    if !old.is_null() {
        // SAFETY: old came from Box::into_raw in an earlier publish and was just taken out of CHAINS; this is its
        // only owner. Hooks that loaded it before the swap still read it: it is kept until they have left.
        let old = unsafe { Box::from_raw(old) };
        retire::retire_site(Gone::Owned(old), &READERS[i], None);
    }
}

fn next_handle(reg: &mut Registry) -> u64 {
    reg.next += 1;
    reg.next
}

/// Installs the engine's own callback at a site: the game side's core features, at start. The only way to set
/// anything on an outcome site.
pub fn install_engine(site: SiteId, handler: Handler) {
    let mut g = registry();
    let reg = g.as_mut().expect("made by registry()");
    let st = site_state(reg, site);
    st.owner = Some(handler);
    st.engine_owner = true;
    publish(reg, site.0);
}

/// Sets the site's owner (`None`: none), in place of the engine's or another's. Refused on an outcome site.
pub fn set_owner(site: SiteId, handler: Option<Handler>) -> Result<(), SiteError> {
    if SITES[site.0].outcome {
        return Err(SiteError::Outcome(site.name()));
    }
    let mut g = registry();
    let reg = g.as_mut().expect("made by registry()");
    let st = site_state(reg, site);
    st.owner = handler;
    st.engine_owner = false;
    publish(reg, site.0);
    Ok(())
}

/// A handler added to a site, by its handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HandlerHandle(pub(crate) u64);

/// A subscriber of a site, by its handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubHandle(pub(crate) u64);

/// Adds a handler around the site's core. Refused on an outcome site, and past [`HANDLERS`].
pub fn add(site: SiteId, priority: i32, handler: Handler) -> Result<HandlerHandle, SiteError> {
    if SITES[site.0].outcome {
        return Err(SiteError::Outcome(site.name()));
    }
    let mut g = registry();
    let reg = g.as_mut().expect("made by registry()");
    if reg.sites[site.0].handlers.len() >= HANDLERS {
        return Err(SiteError::Full(site.name()));
    }
    let handle = next_handle(reg);
    reg.sites[site.0].handlers.push(HandlerEntry { handle, priority, handler });
    publish(reg, site.0);
    Ok(HandlerHandle(handle))
}

/// Removes a handler: `true` when there was one. A hook already in the site's chain on another thread may still
/// run it after this returns; [`remove_then`] says when none can.
pub fn remove(handle: HandlerHandle) -> bool {
    remove_inner(handle, None)
}

/// [`remove`], and `then` once no hook can be in the site's chain any more (its readers seen at zero after the
/// removal, at the next reclaim): where what the handler uses may go.
pub fn remove_then(handle: HandlerHandle, then: Box<dyn FnOnce() + Send>) -> bool {
    remove_inner(handle, Some(then))
}

/// What a removed handler leaves behind until no hook can be in its site's chain any more: the readers seen at zero
/// after the removal, at the next reclaim (the acquire phase). What the handler used (a `Handler::Shared`'s state) goes
/// with the chain that held it then; the guard says when that has happened.
#[derive(Debug, Clone)]
pub struct Retired {
    passed: Arc<AtomicBool>,
}

impl Retired {
    /// Whether the grace period is over: no hook runs the handler now or later.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.passed.load(Ordering::Acquire)
    }
}

/// [`remove`], with the handler's [`Retired`] guard: `None` when there was no such handler.
pub fn remove_retired(handle: HandlerHandle) -> Option<Retired> {
    let passed = Arc::new(AtomicBool::new(false));
    let mark = Arc::clone(&passed);
    remove_inner(handle, Some(Box::new(move || mark.store(true, Ordering::Release)))).then_some(Retired { passed })
}

fn remove_inner(handle: HandlerHandle, then: Option<Box<dyn FnOnce() + Send>>) -> bool {
    let mut g = registry();
    let reg = g.as_mut().expect("made by registry()");
    let Some(i) = reg.sites.iter().position(|s| s.handlers.iter().any(|h| h.handle == handle.0)) else {
        return false;
    };
    reg.sites[i].handlers.retain(|h| h.handle != handle.0);
    publish(reg, i);
    drop(g);
    if let Some(then) = then {
        // (a marker with nothing to drop: retired with the site's readers, so `then` runs after the grace)
        retire::retire_site(Gone::Owned(Box::new(())), &READERS[i], Some(then));
    }
    true
}

/// Subscribes to the site's core, at `order` (see [`order`]), `who` naming it for the log and the Mods tab.
/// Refused on an outcome site, and past [`SUBSCRIBERS`].
pub fn subscribe(
    site: SiteId,
    order: u32,
    who: &str,
    flags: SubFlags,
    handler: Handler,
) -> Result<SubHandle, SiteError> {
    if SITES[site.0].outcome {
        return Err(SiteError::Outcome(site.name()));
    }
    let mut g = registry();
    let reg = g.as_mut().expect("made by registry()");
    if reg.sites[site.0].subs.len() >= SUBSCRIBERS - 1 {
        return Err(SiteError::Full(site.name()));
    }
    let handle = next_handle(reg);
    let who = if who.is_empty() { "?".to_owned() } else { who.chars().take(63).collect() };
    reg.sites[site.0].subs.push(SubEntry { handle, order, seq: handle, flags, handler, who });
    publish(reg, site.0);
    Ok(SubHandle(handle))
}

/// Ends a subscription: `true` when there was one.
pub fn unsubscribe(handle: SubHandle) -> bool {
    let mut g = registry();
    let reg = g.as_mut().expect("made by registry()");
    let Some(i) = reg.sites.iter().position(|s| s.subs.iter().any(|x| x.handle == handle.0)) else {
        return false;
    };
    reg.sites[i].subs.retain(|x| x.handle != handle.0);
    publish(reg, i);
    true
}

/// The site's answerer now (`"engine"` for the owner), `None` with none.
#[must_use]
pub fn answerer(site: SiteId) -> Option<String> {
    registry().as_ref().and_then(|r| r.sites[site.0].answerer.clone())
}

/// Whether the site's owner now is the engine's own.
#[must_use]
pub fn owner_is_engine(site: SiteId) -> bool {
    registry().as_ref().is_some_and(|r| r.sites[site.0].engine_owner && r.sites[site.0].owner.is_some())
}

/// A clash seen at run time (two mods' handlers answering in one chain, or a mod's answer over the game's own): told
/// once a pair, as the core's own clashes are. `holder` answers, `refused` is outranked.
pub fn report_clash(site: SiteId, holder: &str, refused: &str) {
    let mut g = registry();
    let reg = g.as_mut().expect("made by registry()");
    clash(reg, site.0, holder, refused);
}

/// Who is told of each clash (once a pair).
pub fn set_clash_handler(f: Option<ClashFn>) {
    if let Some(reg) = registry().as_mut() {
        reg.clash_fn = f;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicI32;

    /// A site no other test uses (tests run at once, and the table is the process's).
    fn site(name: &str) -> SiteId {
        SiteId::by_name(name).unwrap_or_else(|| panic!("the site tables have {name}"))
    }

    fn run(site: SiteId) -> i32 {
        let mut raw = Ctx::zeroed();
        let def = &SITES[site.0];
        if def.on.load(Ordering::Acquire) == 0 {
            return -1;
        }
        let f = def.slot.load(Ordering::Acquire);
        // SAFETY: the slot holds a CSiteFn (publish stores only those, and NONE).
        let f: CSiteFn = unsafe { core::mem::transmute::<*mut (), CSiteFn>(f) };
        // SAFETY: a context of ours.
        unsafe { f(&raw mut raw) }
    }

    fn answer_one(_: &mut SiteCx<'_, '_>) -> i32 {
        1
    }

    /// 1 when the site the handler is told is camera.view.
    fn at_camera_view(cx: &mut SiteCx<'_, '_>) -> i32 {
        i32::from(cx.site() == site("camera.view"))
    }

    #[test]
    fn an_owner_alone_is_called_through_the_plain_trampoline() {
        let _turn = crate::turn();
        let s = site("camera.view");
        set_owner(s, Some(Handler::Fn(at_camera_view))).unwrap();
        assert_eq!(SITES[s.0].slot.load(Ordering::Acquire), SITES[s.0].plain as *mut ());
        assert_eq!(run(s), 1, "called, and told its site (no chain names it)");
        set_owner(s, None).unwrap();
        assert_eq!(run(s), -1, "off");
    }

    #[test]
    fn a_lone_function_handler_around_no_core_is_plain_too() {
        let _turn = crate::turn();
        fn wrap(cx: &mut SiteCx<'_, '_>) -> i32 {
            cx.next() + 7
        }
        let s = site("camera.yawSpeedLevel2");
        let h = add(s, 0, Handler::Fn(wrap)).unwrap();
        assert_eq!(SITES[s.0].slot.load(Ordering::Acquire), SITES[s.0].plain as *mut (), "no dispatcher");
        assert_eq!(run(s), 7, "its next is the chain's end, 0");
        let shared = add(s, 1, Handler::Fn(answer_one)).unwrap();
        assert_eq!(SITES[s.0].slot.load(Ordering::Acquire), SITES[s.0].dispatch as *mut (), "two: the dispatcher");
        assert!(remove(shared));
        let closure = add(s, 1, Handler::Shared(Arc::new(|_: &mut SiteCx<'_, '_>| 3))).unwrap();
        assert!(remove(h));
        assert_eq!(
            SITES[s.0].slot.load(Ordering::Acquire),
            SITES[s.0].dispatch as *mut (),
            "a closure: counted readers"
        );
        assert_eq!(run(s), 3);
        assert!(remove(closure));
        assert_eq!(run(s), -1, "off");
    }

    #[test]
    fn handlers_wrap_the_core_lowest_priority_first() {
        let _turn = crate::turn();
        static LOG: Mutex<Vec<&str>> = Mutex::new(Vec::new());
        fn outer(cx: &mut SiteCx<'_, '_>) -> i32 {
            LOG.lock().unwrap().push("outer in");
            let r = cx.next();
            LOG.lock().unwrap().push("outer out");
            r + 10
        }
        fn inner(cx: &mut SiteCx<'_, '_>) -> i32 {
            LOG.lock().unwrap().push("inner");
            cx.next()
        }
        fn core(_: &mut SiteCx<'_, '_>) -> i32 {
            LOG.lock().unwrap().push("core");
            5
        }
        let s = site("player.pose");
        set_owner(s, Some(Handler::Fn(core))).unwrap();
        let b = add(s, 5, Handler::Fn(inner)).unwrap();
        let a = add(s, 1, Handler::Fn(outer)).unwrap();
        assert_eq!(run(s), 15);
        assert_eq!(*LOG.lock().unwrap(), ["outer in", "inner", "core", "outer out"]);
        assert!(remove(a));
        assert!(remove(b));
        assert!(!remove(b), "once");
        set_owner(s, None).unwrap();
    }

    #[test]
    fn one_answerer_and_the_outranked_are_told_or_left_out() {
        let _turn = crate::turn();
        static READS: AtomicI32 = AtomicI32::new(0);
        fn reader(cx: &mut SiteCx<'_, '_>) -> i32 {
            assert!(!cx.answers());
            READS.fetch_add(1, Ordering::SeqCst);
            99
        }
        fn two(_: &mut SiteCx<'_, '_>) -> i32 {
            2
        }
        let s = site("player.update");
        let ans = SubFlags { answer: true, read_if_outranked: false };
        let first = subscribe(s, order::MOD + 1, "first/mod", ans, Handler::Fn(two)).unwrap();
        let second = subscribe(
            s,
            order::MOD + 2,
            "second/mod",
            SubFlags { answer: true, read_if_outranked: true },
            Handler::Fn(reader),
        )
        .unwrap();
        assert_eq!(run(s), 2, "the first in order answers");
        assert_eq!(READS.load(Ordering::SeqCst), 1, "the outranked one that reads was called");
        assert_eq!(answerer(s).as_deref(), Some("first/mod"));
        assert!(unsubscribe(first));
        assert!(unsubscribe(second));
        assert_eq!(answerer(s), None);
    }

    #[test]
    fn outcome_sites_take_nothing_at_run_time() {
        let _turn = crate::turn();
        let s = site("barrier.sleepClaim");
        assert_eq!(set_owner(s, Some(Handler::Fn(answer_one))), Err(SiteError::Outcome("barrier.sleepClaim")));
        assert!(matches!(add(s, 0, Handler::Fn(answer_one)), Err(SiteError::Outcome(_))));
        assert!(matches!(
            subscribe(s, 0, "x", SubFlags::default(), Handler::Fn(answer_one)),
            Err(SiteError::Outcome(_))
        ));
        install_engine(s, Handler::Fn(answer_one));
        assert!(owner_is_engine(s));
        assert_eq!(run(s), 1);
    }

    #[test]
    fn the_callee_is_put_back_before_each_handler() {
        let _turn = crate::turn();
        fn clobber(cx: &mut SiteCx<'_, '_>) -> i32 {
            host_sys::call::set_site_callee(0xbad);
            cx.next()
        }
        fn check(cx: &mut SiteCx<'_, '_>) -> i32 {
            i32::from(host_sys::call::site_callee() == cx.callee() && cx.callee() == 0x8000_1234)
        }
        // (every replace site of the tables is an outcome site, which takes no handler at run time: the chain is run
        // as the dispatcher runs it, with the callee a replace site's hit takes)
        let s = site("heap.gpuAlloc");
        assert_eq!(SITES[s.0].form.map(|f| f.form), Some(crate::table::Form::Replace));
        host_sys::fake::reset();
        host_sys::call::set_site_callee(0x8000_1234);
        let callee = hit_callee(s.0);
        assert_eq!(callee, Some(0x8000_1234), "a replace site's hit takes the callee");
        let chain = Chain {
            wraps: vec![Handler::Fn(clobber)],
            core: vec![CoreEntry { handler: Handler::Fn(check), answers: true }],
        };
        let mut raw = Ctx::zeroed();
        let mut cx = SiteCx { guest: GuestCtx::new(&mut raw), site: s.0, chain: &chain, at: 0, answers: true, callee };
        assert_eq!(cx.run_connection(), 1);
    }

    #[test]
    fn a_site_of_another_form_leaves_the_callee_alone() {
        let _turn = crate::turn();
        // (no hook of it stores one: its hit reads none and puts none back, so an outer replace site's survives)
        fn clobber(cx: &mut SiteCx<'_, '_>) -> i32 {
            host_sys::call::set_site_callee(0xbad);
            cx.next()
        }
        fn check(cx: &mut SiteCx<'_, '_>) -> i32 {
            i32::from(host_sys::call::site_callee() == 0xbad && cx.callee() == 0xbad)
        }
        let s = site("camera.update");
        assert_ne!(SITES[s.0].form.map(|f| f.form), Some(crate::table::Form::Replace));
        host_sys::fake::reset();
        host_sys::call::set_site_callee(0x8000_1234);
        set_owner(s, Some(Handler::Fn(check))).unwrap();
        let h = add(s, 0, Handler::Fn(clobber)).unwrap();
        assert_eq!(run(s), 1);
        remove(h);
        set_owner(s, None).unwrap();
    }

    #[test]
    fn a_removed_handlers_guard_passes_after_the_grace() {
        let _turn = crate::turn();
        let s = site("menu.update");
        let h = add(s, 0, Handler::Fn(answer_one)).unwrap();
        // (a hook counted in before the removal, as one that loaded the old chain: counted in after it, another test's
        // reclaim on its own thread could let the removal go in between, and the guard would pass too early)
        let e = READERS[s.0].enter();
        let g = remove_retired(h).expect("there was one");
        assert!(remove_retired(h).is_none(), "once");
        retire::reclaim();
        assert!(!g.passed(), "a hook is still in the chain");
        READERS[s.0].leave(e);
        retire::reclaim();
        retire::reclaim();
        assert!(g.passed());
    }

    #[test]
    fn a_lone_function_handler_removed_while_running_waits_for_it() {
        let _turn = crate::turn();
        static GUARD: Mutex<Option<Retired>> = Mutex::new(None);
        static HANDLE: Mutex<Option<HandlerHandle>> = Mutex::new(None);
        fn removes_itself(_: &mut SiteCx<'_, '_>) -> i32 {
            let h = HANDLE.lock().unwrap().take().expect("added");
            let g = remove_retired(h).expect("there was one");
            retire::reclaim();
            retire::reclaim();
            assert!(!g.passed(), "this hook is still in the handler");
            *GUARD.lock().unwrap() = Some(g);
            5
        }
        let s = site("camera.pitchSpeedLevel2");
        let h = add(s, 0, Handler::Fn(removes_itself)).unwrap();
        assert_eq!(SITES[s.0].slot.load(Ordering::Acquire), SITES[s.0].plain as *mut (), "plain");
        *HANDLE.lock().unwrap() = Some(h);
        assert_eq!(run(s), 5);
        retire::reclaim();
        retire::reclaim();
        assert!(GUARD.lock().unwrap().take().expect("set").passed(), "out of the handler: the grace is over");
        assert_eq!(run(s), -1, "off");
    }

    #[test]
    fn a_clash_reported_at_run_time_is_told_once() {
        let _turn = crate::turn();
        static TOLD: AtomicI32 = AtomicI32::new(0);
        fn told(site: SiteId, holder: &str, refused: &str) {
            if site.name() == "text.boxLayout" && holder == "b/mod" && refused == "a/mod" {
                TOLD.fetch_add(1, Ordering::SeqCst);
            }
        }
        set_clash_handler(Some(told));
        let s = site("text.boxLayout");
        report_clash(s, "b/mod", "a/mod");
        report_clash(s, "b/mod", "a/mod");
        assert_eq!(TOLD.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_removed_handler_is_let_go_after_the_grace() {
        let _turn = crate::turn();
        static GONE: AtomicI32 = AtomicI32::new(0);
        let s = site("menu.focus");
        let h = add(s, 0, Handler::Fn(answer_one)).unwrap();
        // (a hook counted in before the removal, as one that loaded the old chain: a later one holds nothing back)
        let e = READERS[s.0].enter();
        assert!(remove_then(
            h,
            Box::new(|| {
                GONE.fetch_add(1, Ordering::SeqCst);
            })
        ));
        retire::reclaim();
        assert_eq!(GONE.load(Ordering::SeqCst), 0, "a hook is still in the chain");
        READERS[s.0].leave(e);
        retire::reclaim();
        retire::reclaim();
        assert_eq!(GONE.load(Ordering::SeqCst), 1);
    }
}
