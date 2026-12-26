//! What was replaced while hooks may still read it: kept until its readers have been seen at zero, then let go.
//!
//! A rule's table and a site's chain are each published whole, by one atomic swap of a pointer. A hook that loaded
//! the old pointer just before the swap finishes with the old one, so the old one cannot be freed at once. Each is
//! counted by readers instead: a hook counts itself in (sequentially consistent) before it loads the pointer and out
//! after it is done. Once the count has been seen at zero after the swap, every reader that could have loaded the
//! old pointer has left, and every later one loads the new pointer: the old one can go
//! (docs/dev/reference/hooks.md#inline-data-rules has the argument).
//!
//! There is no point in the frame where no game thread can be in a hook, so this never waits: each
//! [`reclaim`] lets go of what is free and keeps the rest for the next one, which the acquire phase runs.
//!
//! A site's chain is read on the hot path of every dispatch, and a busy site may never be seen with no hook in it. Its
//! readers are therefore [`SiteReaders`]: two counts, each on a cache line of its own, and which of the two new readers
//! count into. What a chain's replacement retires waits for the count the new readers do not use to drain, flips them
//! over to it, then waits for the other: each count drains while new readers fill the other one, so a site that is
//! never idle still lets its retired chains go.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crate::phase::{self, Phase};

/// What is let go once its readers are seen at zero.
pub(crate) enum Gone {
    /// Something the game side owns (a chain, a Rust table): dropped.
    Owned(Box<dyn Send>),
    /// A table the host's C allocated (published through `hos_table_publish`): freed with the host's `free`.
    Host(*mut core::ffi::c_void),
}

// SAFETY: a host table's pointer is only ever passed to the host's free, once, from whichever thread reclaims.
unsafe impl Send for Gone {}

/// A count on a cache line of its own (128 bytes: two lines on x86, which the adjacent-line prefetcher pairs), so the
/// readers of one site do not share a line with another's.
#[repr(align(128))]
struct Line(AtomicU32);

/// A site's readers: two counts, and which one new readers count into (its `epoch`'s low bit).
///
/// The argument, with every access below sequentially consistent (one total order S):
/// - a reader does `e = epoch`, `counts[e] += 1`, then loads the chain, and `counts[e] -= 1` once done with it;
/// - the publisher swaps the chain, then retires the old one; [`reclaim`] then, at some later pass, sees the count new
///   readers do not use (`counts[1 - e]`) at zero, flips `epoch` to it, and at the same or a later pass sees the other
///   (`counts[e]`) at zero: then the old chain goes.
///
/// A reader that loaded the old chain loaded it before the swap in S, and its count-in came before that load, so before
/// every look of the reclaim's: each look sees it until it counts out. A reader whose count-in comes after a look, at a
/// count that look saw at zero, loads the chain after that look, so after the swap: the new chain. So when
/// `counts[1 - e]` is seen at zero, every old-chain reader still in is in `counts[e]`; after the flip, new readers count
/// into `counts[1 - e]` (a late one that read `epoch` before the flip and counts into `counts[e]` loads the chain after
/// the look, so the new one), and when `counts[e]` is seen at zero no reader of the old chain is left. Neither wait asks
/// the site to be idle, only each reader in it at that time to leave.
pub struct SiteReaders {
    epoch: Line,
    counts: [Line; 2],
}

impl SiteReaders {
    /// No reader.
    #[must_use]
    pub const fn new() -> Self {
        SiteReaders { epoch: Line(AtomicU32::new(0)), counts: [Line(AtomicU32::new(0)), Line(AtomicU32::new(0))] }
    }

    /// A reader counted in, before it loads what it reads: the count it is in, for [`SiteReaders::leave`].
    #[inline]
    pub fn enter(&self) -> usize {
        let e = (self.epoch.0.load(Ordering::SeqCst) & 1) as usize;
        self.counts[e].0.fetch_add(1, Ordering::SeqCst);
        e
    }

    /// A reader counted out of the count `enter` gave it, once done with what it read.
    #[inline]
    pub fn leave(&self, e: usize) {
        self.counts[e].0.fetch_sub(1, Ordering::Release);
    }

    fn current(&self) -> usize {
        (self.epoch.0.load(Ordering::SeqCst) & 1) as usize
    }

    fn idle(&self, e: usize) -> bool {
        self.counts[e].0.load(Ordering::SeqCst) == 0
    }
}

impl Default for SiteReaders {
    fn default() -> Self {
        Self::new()
    }
}

/// What a retired thing waits for.
enum Wait {
    /// One count seen at zero (a table's).
    Count(&'static AtomicU32),
    /// A site's: the count new readers do not use, then (`Some`, after the flip) the count named.
    Site(&'static SiteReaders, Option<usize>),
}

struct Retired {
    gone: Gone,
    wait: Wait,
    then: Option<Box<dyn FnOnce() + Send>>,
}

static RETIRED: Mutex<Vec<Retired>> = Mutex::new(Vec::new());
static PHASE_ADDED: AtomicBool = AtomicBool::new(false);
/// Retired things waiting, past which the log says a reader has not left (once a run).
const RETIRED_SAY: usize = 1024;

/// Keeps `gone` until `readers` has been seen at zero, then lets it go and calls `then`.
pub(crate) fn retire(gone: Gone, readers: &'static AtomicU32, then: Option<Box<dyn FnOnce() + Send>>) {
    push(Retired { gone, wait: Wait::Count(readers), then });
}

/// Keeps `gone` until no reader of `readers` that could have loaded it is left (see [`SiteReaders`]), then lets it go
/// and calls `then`.
pub(crate) fn retire_site(gone: Gone, readers: &'static SiteReaders, then: Option<Box<dyn FnOnce() + Send>>) {
    push(Retired { gone, wait: Wait::Site(readers, None), then });
}

fn push(r: Retired) {
    let waiting = {
        let mut list = RETIRED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        list.push(r);
        list.len()
    };
    // (nothing retired can be let go while a reader stays in, so a reader that never leaves keeps every table published
    // after it: said once, as that is a bug of the reader's, never freed under it)
    static SAID: AtomicBool = AtomicBool::new(false);
    if waiting >= RETIRED_SAY && !SAID.swap(true, Ordering::Relaxed) {
        host_sys::log::info(&format!(
            "sites: {waiting} retired tables wait for their readers: a reader has not left its table (they are kept)"
        ));
    }
    // (the first retirement adds the reclaim to the acquire phase, at order 20 of the engine's 0..99; with nothing
    // ever retired, nothing is added and the phase costs what it did)
    if !PHASE_ADDED.swap(true, Ordering::AcqRel) {
        phase::add(Phase::Acquire, 20, Arc::new(|_, _| reclaim()));
    }
}

/// Lets go of what was retired and whose readers are seen at zero now; keeps the rest. Any thread, any time.
pub fn reclaim() {
    let free: Vec<Retired> = {
        let mut list = RETIRED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if list.is_empty() {
            return;
        }
        // (seq_cst, as the readers' count-in and the publisher's swap, which the lock orders before this. A site is
        // flipped at most once a pass: what waits for the count it flips away from is checked first, so a second
        // retirement's flip never sends new readers back into a count another still waits on)
        let mut go = Vec::new();
        let mut keep = Vec::new();
        let mut flipped: Vec<*const SiteReaders> = Vec::new();
        // (sites with a wait after a flip still kept: not flipped back onto the count it waits for)
        let mut blocked: Vec<*const SiteReaders> = Vec::new();
        let mut list_now: Vec<Retired> = list.drain(..).collect();
        // (the waits after a flip first)
        list_now.sort_by_key(|r| !matches!(r.wait, Wait::Site(_, Some(_))));
        for mut r in list_now {
            let free = match &mut r.wait {
                Wait::Count(c) => c.load(Ordering::SeqCst) == 0,
                Wait::Site(s, Some(e)) => {
                    let idle = s.idle(*e);
                    if !idle {
                        blocked.push(core::ptr::from_ref::<SiteReaders>(s));
                    }
                    idle
                }
                Wait::Site(s, then) => {
                    let e = s.current();
                    let me = core::ptr::from_ref::<SiteReaders>(s);
                    if flipped.contains(&me) {
                        // (flipped by another this pass: new readers are in e now, the old ones in 1 - e. Retired
                        // before the flip, as all of this pass's are, its readers are the old ones: free with them, as
                        // the one that flipped is, not a pass later)
                        *then = Some(1 - e);
                        s.idle(1 - e)
                    } else if !blocked.contains(&me) && s.idle(1 - e) {
                        s.epoch.0.fetch_add(1, Ordering::SeqCst);
                        flipped.push(me);
                        *then = Some(e);
                        s.idle(e)
                    } else {
                        false
                    }
                }
            };
            if free { go.push(r) } else { keep.push(r) }
        }
        *list = keep;
        go
    };
    // (outside the lock: a `then` may remove or publish again, which retires more)
    for r in free {
        match r.gone {
            Gone::Owned(b) => drop(b),
            Gone::Host(p) => {
                // SAFETY: a table the host allocated and handed over with hos_table_publish, freed once, here.
                unsafe { host_sys::mem::free_host(p) };
            }
        }
        if let Some(then) = r.then {
            then();
        }
    }
}

/// How many retired things wait for their readers (tests and the inspector).
#[must_use]
pub fn waiting() -> usize {
    RETIRED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn kept_while_read_then_let_go() {
        let _turn = crate::turn();
        static READERS: AtomicU32 = AtomicU32::new(1);
        static DONE: AtomicUsize = AtomicUsize::new(0);
        retire(
            Gone::Owned(Box::new(7u32)),
            &READERS,
            Some(Box::new(|| {
                DONE.fetch_add(1, Ordering::SeqCst);
            })),
        );
        reclaim();
        assert_eq!(DONE.load(Ordering::SeqCst), 0, "a reader is still in");
        READERS.store(0, Ordering::SeqCst);
        reclaim();
        assert_eq!(DONE.load(Ordering::SeqCst), 1);
        reclaim();
        assert_eq!(DONE.load(Ordering::SeqCst), 1, "let go once");
    }

    #[test]
    fn a_site_that_is_never_idle_still_lets_its_retired_chains_go() {
        let _turn = crate::turn();
        static SITE: SiteReaders = SiteReaders::new();
        static DONE: AtomicUsize = AtomicUsize::new(0);
        // (a reader in from before the retirement, then readers that overlap so that one is always in)
        let mut held = SITE.enter();
        retire_site(
            Gone::Owned(Box::new(7u32)),
            &SITE,
            Some(Box::new(|| {
                DONE.fetch_add(1, Ordering::SeqCst);
            })),
        );
        for _ in 0..4 {
            let next = SITE.enter();
            SITE.leave(held);
            held = next;
            reclaim();
            if DONE.load(Ordering::SeqCst) == 1 {
                break;
            }
        }
        assert_eq!(DONE.load(Ordering::SeqCst), 1, "let go while a reader was always in");
        SITE.leave(held);
    }

    #[test]
    fn a_site_reader_of_the_old_chain_holds_it() {
        let _turn = crate::turn();
        static SITE: SiteReaders = SiteReaders::new();
        static DONE: AtomicUsize = AtomicUsize::new(0);
        let old = SITE.enter();
        retire_site(
            Gone::Owned(Box::new(1u8)),
            &SITE,
            Some(Box::new(|| {
                DONE.fetch_add(1, Ordering::SeqCst);
            })),
        );
        for _ in 0..4 {
            let other = SITE.enter();
            reclaim();
            SITE.leave(other);
            reclaim();
        }
        assert_eq!(DONE.load(Ordering::SeqCst), 0, "its reader is still in");
        SITE.leave(old);
        reclaim();
        reclaim();
        assert_eq!(DONE.load(Ordering::SeqCst), 1);
    }

    /// A value set to 0 when let go, and never freed: a reader still on it sees 0, with no use after free.
    struct Poison(*mut u64);
    // SAFETY: the pointer is written once, when dropped; the test's readers only read it.
    unsafe impl Send for Poison {}
    impl Drop for Poison {
        fn drop(&mut self) {
            // SAFETY: a leaked box's value, alive for the whole run.
            unsafe { core::ptr::write_volatile(self.0, 0) };
        }
    }

    #[test]
    fn many_site_readers_and_retirements_at_once_free_nothing_in_use() {
        let _turn = crate::turn();
        use std::sync::atomic::AtomicPtr;
        static SITE: SiteReaders = SiteReaders::new();
        static CUR: AtomicPtr<u64> = AtomicPtr::new(core::ptr::null_mut());
        static STOP: AtomicBool = AtomicBool::new(false);
        static STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        CUR.store(Box::into_raw(Box::new(42u64)), Ordering::SeqCst);
        let readers: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    let mut n = 0u64;
                    while !STOP.load(Ordering::Relaxed) {
                        let e = SITE.enter();
                        let p = CUR.load(Ordering::SeqCst);
                        // SAFETY: what the test asks: p is not freed while this reader is in.
                        let v = unsafe { core::ptr::read_volatile(p) };
                        assert_eq!(v, 42, "read after it was freed");
                        n += 1;
                        SITE.leave(e);
                        if n == 1 {
                            STARTED.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    n
                })
            })
            .collect();
        // (every reader in its loop before the retirements: else one the system starts late reads nothing)
        while STARTED.load(Ordering::SeqCst) < 4 {
            std::thread::yield_now();
        }
        for _ in 0..2000 {
            let old = CUR.swap(Box::into_raw(Box::new(42u64)), Ordering::SeqCst);
            // SAFETY: old came from Box::into_raw and was just taken out; retired, never used here again.
            let b = unsafe { Box::from_raw(old) };
            retire_site(Gone::Owned(Box::new(Poison(Box::into_raw(b)))), &SITE, None);
            reclaim();
        }
        STOP.store(true, Ordering::Relaxed);
        for r in readers {
            assert!(r.join().unwrap() > 0);
        }
        reclaim();
    }
}
