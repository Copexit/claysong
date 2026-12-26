//! The game's job barriers: a wait that ends when the work it waits for is done, in place of the game's 20 us sleep
//! (`HOS_GAME_BARRIER_WAIT`).
//!
//! Three of the game's parallel-for jobs (f_800998a0, f_800738e0, f_8007e200) run on several threads at once over one
//! job block P: each pass over the job's items takes an item and marks its progress with an atomic OR into a bitmask
//! in P, and a thread with nothing left to take sleeps 20 us (nn::os::SleepThread) and looks again, until the masks it
//! polls are full. On Windows with few logical processors a sleep under a millisecond waits on the timer and wakes
//! ~0.5 ms late, so each look came late: on 4 logical processors, standing in Castle Town's market, the main thread
//! was asleep at those sleeps in 11.4 % of its samples (~2 ms a frame). Making the short sleeps yield instead raised
//! the CPU and did not shorten the frame: what is wanted is a wake at the moment the work is done, with no CPU spent
//! until then.
//!
//! Here a thread with nothing left waits on a word of ours, a slot of a small table keyed by P, until a mask word it
//! polls differs from what its pass saw, or every one is full, or a timeout; a thread that ORs into a polled word wakes
//! the slot's waiters right after the OR. The game's own loop is kept: after the wait it looks at the masks again and
//! takes what there is, as after its sleep, so a wait that ends early (a wake for another job in the same slot, a
//! timeout) costs a look and nothing else.
//!
//! **No lost wake-up** (every load and read-modify-write here sequentially consistent, and the waker fenced after its
//! OR):
//!
//! ```text
//! waiter: waiters += 1 (armed); then, in a loop: g = gen; look at the words (they moved: done); wait while gen == g
//! waker:  OR into the word (the lifted code); fence; if waiters: gen += 1, wake every waiter on gen
//! ```
//!
//! If the waker reads `waiters == 0`, its OR comes before the arming in the one order of these operations, so the
//! waiter's first look after arming sees it. Otherwise it moves gen and wakes: a waiter whose g was read after the
//! move sees the OR in the look that follows it; one whose g was read before finds `gen != g` when the wait compares
//! (and returns at once) or is asleep on gen and is woken. A wake on gen with no move of a polled word (another job of
//! the slot, a spurious wake of the OS) is looked at and waited again inside the wait, without going back to the game.
//!
//! The protocol is [`Barrier::wait`] and [`Barrier::wake`] over a [`Platform`] (the wait and wake on a word, the
//! clock; a test's pauses in each window) and the polled [`Words`]; [`wait`] and [`wake`] are the game's, on the
//! host's `WaitOnAddress`.
//!
//! On by default (18 Nov): in-run A/Bs standing in Castle Town's market, 4 cores: frame time -3.2 % in both runs (frames
//! of 16.7 ms or more 30 -> 19 % and 26 -> 16 %); 16 cores: no difference either way. `HOS_GAME_BARRIER_WAIT=0`: the
//! game's sleeps, as before. Read once, then through the A/B (`HOS_AB` may flip it): a flip to off leaves a waiter to
//! its timeout (no wake comes while off), at most 1 ms.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU32, Ordering, fence};

use game_sites::{SiteCx, SiteFn};
use guest::{GameFn, GuestCtx, GuestPtr};

use crate::layout::fixes::barrier::{self as layout, Full, Seen, Sleep};

/// How many slots the waits are spread over.
pub const SLOTS: usize = 64;
/// The most mask words one wait polls.
pub const WORDS: usize = 2;
/// A wait's longest: the safety net, as the game's loop looks again after it. A wait ends at the OR that moves a word
/// it polls; only a word moved by code without the wake waits this long. The game asked for 20 us, which Windows'
/// timer gave as ~0.5 ms; `WaitOnAddress` counts milliseconds.
pub const TIMEOUT_NS: i64 = 1_000_000;

/// How a wait ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitEnd {
    /// The words had moved before it began (no wait).
    AtOnce = 0,
    /// They moved while it waited.
    Moved = 1,
    /// Its time ran out.
    TimedOut = 2,
}

/// What a wait runs on: the clock, and a wait and a wake on a word (`WaitOnAddress`, `WakeByAddressAll`). `arming` runs
/// just before the arming and `looked` between a look and the wait after it: nothing in the game, a test pauses there
/// to put a wake in each window.
pub trait Platform {
    /// A clock that does not go back, in ns.
    fn now_ns(&self) -> i64;
    /// Waits at most `ms` while `word` holds `expected` (returns at once when it differs).
    fn wait_on(&self, word: &AtomicU32, expected: u32, ms: u32);
    /// Wakes every waiter on `word`.
    fn wake_all(&self, word: &AtomicU32);
    /// Just before the arming.
    fn arming(&self) {}
    /// Between a look and the wait after it.
    fn looked(&self) {}
}

/// The mask words a wait polls.
pub trait Words {
    /// How many (1 or 2).
    fn count(&self) -> usize;
    /// Word `i` now.
    fn load(&self, i: usize) -> u32;
}

/// One slot's generation, on a cache line of its own (the jobs' threads move it at their ORs).
#[repr(align(64))]
struct Slot(AtomicU32);

/// The threads armed in a wait, every slot: the wakers' one load when none waits; on its own cache line.
#[repr(align(64))]
struct Waiters(AtomicI32);

/// The barriers' table: a generation per slot, and the count of armed waiters.
pub struct Barrier {
    slots: [Slot; SLOTS],
    waiters: Waiters,
}

impl Default for Barrier {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a polled word differs from what the pass saw (`w[i]` against `seen[i]`), or every one is full: the game's
/// loop then has something to look at (`game_barrier_moved`).
pub fn moved(words: &impl Words, seen: &[u32; WORDS], full: u32) -> bool {
    // (the look's loads ordered after the arming and the generation's load, as the C's sequentially consistent loads)
    fence(Ordering::SeqCst);
    let mut all_full = true;
    for (i, &s) in seen.iter().enumerate().take(words.count()) {
        let v = words.load(i);
        if v != s {
            return true;
        }
        all_full &= v == full;
    }
    all_full
}

impl Barrier {
    /// Every slot at generation 0, no waiter.
    #[must_use]
    pub const fn new() -> Self {
        Self { slots: [const { Slot(AtomicU32::new(0)) }; SLOTS], waiters: Waiters(AtomicI32::new(0)) }
    }

    /// The slot of a job block (`key`, P's guest address: blocks are at least 64 bytes apart).
    fn slot(&self, key: u64) -> &AtomicU32 {
        let h = (key >> 6 ^ key >> 12 ^ key >> 18) as u32;
        &self.slots[h as usize % SLOTS].0
    }

    /// Waits until a polled word moves ([`moved`]) or `timeout_ns` passes (`game_barrier_wait`); the caller has looked at
    /// the words already and given its virtual core up. [`WaitEnd::Moved`] or [`WaitEnd::TimedOut`].
    pub fn wait(
        &self,
        p: &impl Platform,
        key: u64,
        words: &impl Words,
        seen: &[u32; WORDS],
        full: u32,
        timeout_ns: i64,
    ) -> WaitEnd {
        let s = self.slot(key);
        let end = p.now_ns() + timeout_ns;
        let mut how = WaitEnd::TimedOut;
        p.arming();
        self.waiters.0.fetch_add(1, Ordering::SeqCst);
        loop {
            let g = s.load(Ordering::SeqCst);
            // (the look after arming: a change before it is never missed)
            if moved(words, seen, full) {
                how = WaitEnd::Moved;
                break;
            }
            let left = end - p.now_ns();
            if left <= 0 {
                break;
            }
            p.looked();
            // (whole milliseconds, rounded up)
            let ms = u32::try_from((left + 999_999) / 1_000_000).unwrap_or(u32::MAX);
            p.wait_on(s, g, ms);
        }
        self.waiters.0.fetch_sub(1, Ordering::SeqCst);
        how
    }

    /// After an OR into a polled word of job block `key` (`game_barrier_wake`): wakes the slot's waiters (`true`), or
    /// nothing when no thread waits (`false`).
    pub fn wake(&self, p: &impl Platform, key: u64) -> bool {
        // (the OR before it, whatever order the lift gave it)
        fence(Ordering::SeqCst);
        if self.waiters.0.load(Ordering::SeqCst) == 0 {
            return false;
        }
        let s = self.slot(key);
        s.fetch_add(1, Ordering::SeqCst);
        p.wake_all(s);
        true
    }
}

// ---- the game's barriers, on the host ----

/// The host's wait and wake (host/posix's futex, Windows' `WaitOnAddress` from kernelbase.dll) and its clock.
struct Host;

impl Platform for Host {
    fn now_ns(&self) -> i64 {
        host_sys::time::now_ns()
    }
    fn wait_on(&self, word: &AtomicU32, expected: u32, ms: u32) {
        host_sys::sync::wait_on(word, expected, ms);
    }
    fn wake_all(&self, word: &AtomicU32) {
        host_sys::sync::wake_all(word);
    }
}

/// The polled words in the job block: P plus each offset, read whole (each a 4-byte aligned word).
struct GuestWords {
    at: [u64; WORDS],
    n: usize,
}

impl Words for GuestWords {
    fn count(&self) -> usize {
        self.n
    }
    fn load(&self, i: usize) -> u32 {
        // (a word that cannot be read was refused before the wait: see wait())
        GuestPtr::<u32>::new(self.at[i]).read().unwrap_or(0)
    }
}

static BARRIER: Barrier = Barrier::new();

/// `-1` not read yet, `0` off, `1` on.
static MODE: AtomicI32 = AtomicI32::new(-1);
/// The looks by how they ended, the time waited, the wakes.
static HOW: [AtomicI64; 3] = [const { AtomicI64::new(0) }; 3];
static WAITED_NS: AtomicI64 = AtomicI64::new(0);
static WAKES: AtomicI64 = AtomicI64::new(0);

/// Whether the host has the wait (looked up whatever the switch says, so an A/B flip to on mid-run has it).
fn bound() -> bool {
    static BOUND: OnceLock<bool> = OnceLock::new();
    *BOUND.get_or_init(host_sys::sync::available)
}

/// Whether the barriers wait (`true`) or the game sleeps as before (`hos_game_barrier_on`): `HOS_GAME_BARRIER_WAIT`, read
/// once, and the A/B may flip it. The one place the sites ask.
#[must_use]
pub fn on() -> bool {
    let mut m = MODE.load(Ordering::Acquire);
    if m < 0 {
        let off =
            host_sys::paths::switch("HOS_GAME_BARRIER_WAIT").is_some_and(|v| crate::fixes::high_fps::value_off(&v));
        let mut want = i32::from(!off);
        if want == 1 && !bound() {
            host_sys::log::info("barrier: no WaitOnAddress on this system: the game's job barriers sleep as before");
            want = 0;
        }
        if MODE.compare_exchange(-1, want, Ordering::Release, Ordering::Acquire).is_ok() && want == 1 {
            host_sys::log::info(
                "barrier: the game's job barriers (f_800998a0, f_800738e0, f_8007e200) wait until their masks move \
                 instead of sleeping 20 us (HOS_GAME_BARRIER_WAIT)",
            );
        }
        m = MODE.load(Ordering::Acquire);
    }
    bound() && host_sys::paths::ab_value(c"HOS_GAME_BARRIER_WAIT", m) != 0
}

#[allow(clippy::cast_precision_loss, reason = "counts and nanoseconds, for a log line")]
fn count(how: WaitEnd, waited: i64) {
    HOW[how as usize].fetch_add(1, Ordering::Relaxed);
    if waited != 0 {
        WAITED_NS.fetch_add(waited, Ordering::Relaxed);
    }
    let [n0, n1, n2] = [0, 1, 2].map(|i| HOW[i].load(Ordering::Relaxed));
    // (every 16,384 waits that waited: the barrier sleeps came ~1,400 times a second standing in the market on 4
    // logical processors, so about every 12 s)
    if how != WaitEnd::AtOnce && (n1 + n2) & 16383 == 0 {
        let avg = WAITED_NS.load(Ordering::Relaxed) as f64 / 1e3 / (n1 + n2) as f64;
        host_sys::log::info(&format!(
            "barrier: {} looks: {n0} found the masks moved already, {n1} waited until they moved, {n2} for the whole \
             {} ms (a wait {avg:.0} us on average); {} wakes",
            n0 + n1 + n2,
            TIMEOUT_NS / 1_000_000,
            WAKES.load(Ordering::Relaxed)
        ));
    }
}

/// In place of a barrier loop's SleepThread (`hos_game_barrier_wait`): `p` the job block; `words` the offsets in it of
/// the mask words the loop polls and their values when the loop's pass looked (the same twice for one word); `full`
/// the value at which the loop leaves. `true`: the wait was done here (the loop then looks again, without the sleep);
/// `false`: the switch is off, or a word cannot be read (the sleep runs).
pub fn wait(p: u64, words: [(u32, u32); 2], full: u32) -> bool {
    if !on() {
        return false;
    }
    let n = if words[0].0 == words[1].0 { 1 } else { 2 };
    let at = words.map(|(off, _)| p.wrapping_add(u64::from(off)));
    // (a block whose words cannot be read is left to the game's sleep: the C read them unchecked)
    if at[..n].iter().any(|&a| GuestPtr::<u32>::new(a).read().is_err()) {
        return false;
    }
    let w = GuestWords { at, n };
    let seen = words.map(|(_, s)| s);
    if moved(&w, &seen, full) {
        // (moved since the pass looked: back to the loop, the core kept)
        count(WaitEnd::AtOnce, 0);
        return true;
    }
    let t0 = host_sys::time::now_ns();
    host_sys::sched::chain(host_sys::sched::Chain::Wait, p);
    // (the core given up, as a sleep does)
    let away = host_sys::sched::vcore_away();
    let timeout_ns = i64::from(host_sys::sync::barrier_timeout_ms()) * 1_000_000;
    let how = BARRIER.wait(&Host, p, &w, &seen, full, timeout_ns);
    if away {
        host_sys::sched::vcore_back();
    }
    host_sys::sched::chain(host_sys::sched::Chain::Woke, p);
    let waited = host_sys::time::now_ns() - t0;
    // (the FPS counter's Breakdown counts the guest's sleeps)
    host_sys::sched::note_slept(waited);
    count(how, waited.max(1));
    true
}

/// Right after an atomic OR into a polled mask word of job block `p` (`hos_game_barrier_wake`).
pub fn wake(p: u64) {
    if !on() {
        return;
    }
    if BARRIER.wake(&Host, p) {
        host_sys::sched::chain(host_sys::sched::Chain::Signal, p);
        WAKES.fetch_add(1, Ordering::Relaxed);
    }
}

/// The words, their seen values and the full value of a barrier loop's sleep, from the site's registers.
fn sleep_args(g: &GuestCtx<'_>, s: Sleep) -> (u64, [(u32, u32); 2], u32) {
    let p = g.x(s.block);
    let seen = |(off, from): (u32, Seen)| {
        let v = match from {
            Seen::Word => GuestPtr::<u32>::new(p.wrapping_add(u64::from(off))).read().unwrap_or(0),
            Seen::Reg(r) => g.w(r),
        };
        (off, v)
    };
    let full = match s.full {
        Full::Reg(r) => g.w(r),
        Full::NotReg(r) => !g.w(r),
        Full::At(r, off) => GuestPtr::<u32>::new(g.x(r).wrapping_add_signed(off)).read().unwrap_or(0),
    };
    (p, s.words.map(seen), full)
}

/// barrier.sleep* (replace `bl` SleepThread's stub, x30 set): the wait, its words read only when the switch is on; the
/// game's sleep (the site's callee, SleepThread as the lift calls it from the jobs' sleeps) when it is off or the wait
/// answers no.
fn sleep_site(g: &mut GuestCtx<'_>, sleep: u64, s: Sleep) {
    if on() {
        let (p, words, full) = sleep_args(g, s);
        if wait(p, words, full) {
            return;
        }
    }
    if g.run(GameFn(sleep)).is_err() {
        // (no SleepThread to call: the job's loop would spin at once; the game's own sleep's length instead)
        std::thread::sleep(std::time::Duration::from_micros(layout::GAME_SLEEP_US));
    }
}

/// barrier.sleepClaim.
pub(crate) fn on_barrier_sleep_claim(cx: &mut SiteCx<'_, '_>) -> i32 {
    let sleep = cx.callee();
    sleep_site(cx.guest(), sleep, layout::SLEEP_CLAIM);
    0
}

/// barrier.sleepGather.
pub(crate) fn on_barrier_sleep_gather(cx: &mut SiteCx<'_, '_>) -> i32 {
    let sleep = cx.callee();
    sleep_site(cx.guest(), sleep, layout::SLEEP_GATHER);
    0
}

/// barrier.sleepDone.
pub(crate) fn on_barrier_sleep_done(cx: &mut SiteCx<'_, '_>) -> i32 {
    let sleep = cx.callee();
    sleep_site(cx.guest(), sleep, layout::SLEEP_DONE);
    0
}

/// barrier.sleepOther.
pub(crate) fn on_barrier_sleep_other(cx: &mut SiteCx<'_, '_>) -> i32 {
    let sleep = cx.callee();
    sleep_site(cx.guest(), sleep, layout::SLEEP_OTHER);
    0
}

/// barrier.sleepThird.
pub(crate) fn on_barrier_sleep_third(cx: &mut SiteCx<'_, '_>) -> i32 {
    let sleep = cx.callee();
    sleep_site(cx.guest(), sleep, layout::SLEEP_THIRD);
    0
}

/// barrier.orClaim, orClaimOther, orGather and orDone (after the `ldset` into a polled word): the waiters on the job
/// block woken, P in x24.
pub(crate) fn on_barrier_wake_x24(cx: &mut SiteCx<'_, '_>) -> i32 {
    wake(cx.guest().x(layout::WAKE_X24));
    0
}

/// barrier.orOther and orOtherSecond: P in x19.
pub(crate) fn on_barrier_wake_x19(cx: &mut SiteCx<'_, '_>) -> i32 {
    wake(cx.guest().x(layout::WAKE_X19));
    0
}

/// barrier.orThird: P in x26.
pub(crate) fn on_barrier_wake_x26(cx: &mut SiteCx<'_, '_>) -> i32 {
    wake(cx.guest().x(layout::WAKE_X26));
    0
}

/// This module's engine callbacks, by site (for `engine::install`).
pub(crate) const ENGINE_CALLBACKS: &[(&str, SiteFn)] = &[
    ("barrier.sleepClaim", on_barrier_sleep_claim),
    ("barrier.sleepGather", on_barrier_sleep_gather),
    ("barrier.sleepDone", on_barrier_sleep_done),
    ("barrier.sleepOther", on_barrier_sleep_other),
    ("barrier.sleepThird", on_barrier_sleep_third),
    ("barrier.orClaim", on_barrier_wake_x24),
    ("barrier.orClaimOther", on_barrier_wake_x24),
    ("barrier.orGather", on_barrier_wake_x24),
    ("barrier.orDone", on_barrier_wake_x24),
    ("barrier.orOther", on_barrier_wake_x19),
    ("barrier.orOtherSecond", on_barrier_wake_x19),
    ("barrier.orThird", on_barrier_wake_x26),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    /// The test's words: atomics of its own.
    struct TestWords([AtomicU32; 2], usize);

    impl Words for TestWords {
        fn count(&self) -> usize {
            self.1
        }
        fn load(&self, i: usize) -> u32 {
            self.0[i].load(Ordering::SeqCst)
        }
    }

    /// A wait and wake of the test's: a condition variable under one lock, the word compared under it, so a wake after
    /// the word moved is never lost. `at_arming` and `at_looked` run once in their windows.
    struct TestPlatform {
        start: Instant,
        lock: Mutex<()>,
        cv: Condvar,
        waits: AtomicU32,
        at_arming: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        at_looked: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl TestPlatform {
        fn new() -> Self {
            Self {
                start: Instant::now(),
                lock: Mutex::new(()),
                cv: Condvar::new(),
                waits: AtomicU32::new(0),
                at_arming: Mutex::new(None),
                at_looked: Mutex::new(None),
            }
        }
    }

    impl Platform for TestPlatform {
        fn now_ns(&self) -> i64 {
            i64::try_from(self.start.elapsed().as_nanos()).unwrap_or(i64::MAX)
        }
        fn wait_on(&self, word: &AtomicU32, expected: u32, ms: u32) {
            self.waits.fetch_add(1, Ordering::SeqCst);
            let g = self.lock.lock().unwrap();
            if word.load(Ordering::SeqCst) != expected {
                return;
            }
            let _ = self.cv.wait_timeout(g, Duration::from_millis(u64::from(ms))).unwrap();
        }
        fn wake_all(&self, _word: &AtomicU32) {
            let _g = self.lock.lock().unwrap();
            self.cv.notify_all();
        }
        fn arming(&self) {
            let f = self.at_arming.lock().unwrap().take();
            if let Some(f) = f {
                f();
            }
        }
        fn looked(&self) {
            let f = self.at_looked.lock().unwrap().take();
            if let Some(f) = f {
                f();
            }
        }
    }

    fn words(a: u32, b: u32, n: usize) -> TestWords {
        TestWords([AtomicU32::new(a), AtomicU32::new(b)], n)
    }

    #[test]
    fn a_word_moved_or_every_word_full_is_something_to_look_at() {
        assert!(!moved(&words(1, 2, 2), &[1, 2], 7));
        assert!(moved(&words(1, 3, 2), &[1, 2], 7), "the second word moved");
        assert!(moved(&words(7, 7, 2), &[7, 7], 7), "both full");
        assert!(!moved(&words(7, 1, 2), &[7, 1], 7), "one full is not enough");
        assert!(moved(&words(7, 1, 1), &[7, 0], 7), "one word polled: its own");
    }

    #[test]
    fn a_wait_ends_at_once_when_the_words_already_moved() {
        let (b, p) = (Barrier::new(), TestPlatform::new());
        let w = words(5, 5, 1);
        assert_eq!(b.wait(&p, 0x8000_0000, &w, &[4, 4], u32::MAX, TIMEOUT_NS), WaitEnd::Moved);
        assert_eq!(p.waits.load(Ordering::SeqCst), 0, "no wait made");
        assert_eq!(b.waiters.0.load(Ordering::SeqCst), 0, "disarmed");
    }

    #[test]
    fn a_wait_with_nothing_moving_times_out() {
        let (b, p) = (Barrier::new(), TestPlatform::new());
        let w = words(1, 1, 1);
        let t0 = Instant::now();
        assert_eq!(b.wait(&p, 0x8000_0000, &w, &[1, 1], u32::MAX, 2_000_000), WaitEnd::TimedOut);
        assert!(t0.elapsed() >= Duration::from_millis(2));
        assert!(!b.wake(&p, 0x8000_0000), "no one waits any more: no wake");
    }

    #[test]
    fn an_or_and_its_wake_end_a_wait_on_another_thread() {
        let b = Arc::new(Barrier::new());
        let p = Arc::new(TestPlatform::new());
        let w = Arc::new(words(0, 0, 1));
        let waiter = {
            let (b, p, w) = (b.clone(), p.clone(), w.clone());
            std::thread::spawn(move || b.wait(&*p, 0x8000_1000, &*w, &[0, 0], 0xff, 5_000_000_000))
        };
        while b.waiters.0.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }
        w.0[0].fetch_or(1, Ordering::SeqCst);
        assert!(b.wake(&*p, 0x8000_1000));
        assert_eq!(waiter.join().unwrap(), WaitEnd::Moved);
    }

    #[test]
    fn a_wake_before_the_arming_is_seen_by_the_look_after_it() {
        // (the waker reads no waiter, so moves no generation: the OR must be seen by the first look)
        let b = Arc::new(Barrier::new());
        let p = Arc::new(TestPlatform::new());
        let w = Arc::new(words(0, 0, 1));
        let woke = Arc::new(AtomicBool::new(true));
        {
            let (b2, p2, w2, woke2) = (b.clone(), p.clone(), w.clone(), woke.clone());
            *p.at_arming.lock().unwrap() = Some(Box::new(move || {
                w2.0[0].fetch_or(1, Ordering::SeqCst);
                woke2.store(b2.wake(&*p2, 0x8000_2000), Ordering::SeqCst);
            }));
        }
        assert_eq!(b.wait(&*p, 0x8000_2000, &*w, &[0, 0], 0xff, 5_000_000_000), WaitEnd::Moved);
        assert!(!woke.load(Ordering::SeqCst), "nobody was armed yet");
        assert_eq!(p.waits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_wake_between_the_look_and_the_wait_is_not_lost() {
        // (the generation moves after the waiter read it: its wait returns at once, and the next look sees the OR)
        let b = Arc::new(Barrier::new());
        let p = Arc::new(TestPlatform::new());
        let w = Arc::new(words(0, 0, 1));
        {
            let (b2, p2, w2) = (b.clone(), p.clone(), w.clone());
            *p.at_looked.lock().unwrap() = Some(Box::new(move || {
                w2.0[0].fetch_or(1, Ordering::SeqCst);
                assert!(b2.wake(&*p2, 0x8000_3000), "the waiter is armed");
            }));
        }
        let t0 = Instant::now();
        assert_eq!(b.wait(&*p, 0x8000_3000, &*w, &[0, 0], 0xff, 5_000_000_000), WaitEnd::Moved);
        assert!(t0.elapsed() < Duration::from_secs(4), "not left to its timeout");
    }

    #[test]
    fn a_wake_for_another_job_of_the_slot_is_waited_again_inside() {
        // (the generation moves but no word does: the wait goes on to its timeout without going back to the game)
        let b = Arc::new(Barrier::new());
        let p = Arc::new(TestPlatform::new());
        let w = Arc::new(words(0, 0, 1));
        {
            let (b2, p2) = (b.clone(), p.clone());
            *p.at_looked.lock().unwrap() = Some(Box::new(move || {
                let _ = b2.wake(&*p2, 0x8000_4000);
            }));
        }
        assert_eq!(b.wait(&*p, 0x8000_4000, &*w, &[0, 0], 0xff, 3_000_000), WaitEnd::TimedOut);
        assert!(p.waits.load(Ordering::SeqCst) >= 2, "waited again after the stray wake");
    }

    #[test]
    fn blocks_64_bytes_apart_take_different_slots() {
        let b = Barrier::new();
        let s0: *const AtomicU32 = b.slot(0x8000_0000);
        let s1: *const AtomicU32 = b.slot(0x8000_0040);
        assert_ne!(s0, s1);
    }

    #[test]
    fn a_sleeps_words_come_from_its_registers() {
        host_sys::fake::reset();
        host_sys::fake::map(0x8000_0000, 0x1000);
        let mut raw = guest::Ctx::zeroed();
        raw.x[24] = 0x8000_0000;
        host_sys::fake::write_u32(0x8000_0000 + 500, 3);
        host_sys::fake::write_u32(0x8000_0000 + 508, 4);
        raw.x[22] = 0xff;
        raw.x[29] = 0x8000_0800;
        host_sys::fake::write_u32(0x8000_0800 - 100, 0x1f);
        raw.x[19] = 9;
        raw.x[28] = 0xffff_fff0;
        let g = GuestCtx::new(&mut raw);
        assert_eq!(sleep_args(&g, layout::SLEEP_CLAIM), (0x8000_0000, [(500, 3), (508, 4)], 0xff));
        assert_eq!(sleep_args(&g, layout::SLEEP_DONE), (0x8000_0000, [(520, 9), (520, 9)], 0x1f));
        let g = {
            raw.x[26] = 0x8000_0000;
            raw.x[21] = 2;
            GuestCtx::new(&mut raw)
        };
        assert_eq!(sleep_args(&g, layout::SLEEP_THIRD), (0x8000_0000, [(544, 2), (544, 2)], 0xf));
    }

    #[test]
    fn every_callback_names_a_site_of_the_def() {
        for (site, _) in ENGINE_CALLBACKS {
            assert!(game_sites::SiteId::by_name(site).is_some(), "{site}");
        }
    }
}
