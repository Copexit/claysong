//! Frame phases: points of the game's frame where the game side runs, on one known thread, and the token that
//! proves code is on the main thread.
//!
//! There is one phase today, [`Phase::Acquire`]: on the game's main thread (`sead::MainThread`), at the window's
//! texture acquire, once per game frame in every state (play, menus, pause, loading, movies). The game's background
//! threads (actor creation and deletion, loading, placement) keep running through it.
//!
//! Callbacks of one phase run in their `order` (lower first; ties by when they were added). Orders 0 to 99 are the
//! engine's (the retired tables' reclaim is 20). With nothing added, a run costs one atomic load.
//!
//! The token has one other maker, [`in_place`]: a mod's own serial hook site reached on the acquire phase's thread
//! between two runs (the game's own code, on the game's main thread) is lent one for the length of its visit, so its
//! listeners run there and then (game/DESIGN.md, "Serial in-place listeners and engine rows").

use std::cell::Cell;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// A point of the game's frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// The main thread's window acquire, once per game frame.
    Acquire = 0,
}

const PHASES: usize = 1;

/// Proof that the code holding it runs on the game's main thread, inside the acquire phase.
///
/// It is neither `Send` nor `Sync`, and only the phase's run makes one, and [`in_place`] on that same thread (tests
/// make one with [`MainThread::for_tests`]), so a function that takes `&MainThread` cannot be called from a hook on a
/// worker thread or from a host thread: it does not compile.
pub struct MainThread {
    _not_send: PhantomData<*const ()>,
}

impl MainThread {
    /// The token for the phase's run. Only this module makes one.
    fn new() -> Self {
        Self { _not_send: PhantomData }
    }

    /// A token for a test, which stands in for the main thread.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn for_tests() -> Self {
        Self::new()
    }
}

/// State the main thread owns: shared by reference with every thread (it is `Sync`), lent only to a holder of the
/// [`MainThread`] token.
///
/// Its lock is never contended (only the main thread can take it), so it costs an uncontended lock and unlock.
pub struct MainCell<T> {
    inner: Mutex<T>,
}

impl<T> MainCell<T> {
    /// A cell holding `value`.
    pub const fn new(value: T) -> Self {
        Self { inner: Mutex::new(value) }
    }

    /// The value, for the length of the borrow.
    pub fn borrow<'a>(&'a self, _main: &'a MainThread) -> MutexGuard<'a, T> {
        // (a panic aborts the game, so a poisoned lock is never seen by a later frame; a test's is taken as is)
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl<T: Default> Default for MainCell<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// A phase's callback: given the token and the game frame's number.
pub type PhaseFn = Arc<dyn Fn(&MainThread, u64) + Send + Sync>;

/// A callback added to a phase, by its handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PhaseHandle(u64);

impl PhaseHandle {
    /// The handle as the C functions give it (`game_phase_add`'s int): never 0.
    #[must_use]
    pub fn as_raw(self) -> u64 {
        self.0
    }

    /// A handle the C functions gave.
    #[must_use]
    pub fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
}

struct Added {
    handle: u64,
    order: i32,
    seq: u64,
    f: PhaseFn,
}

#[derive(Default)]
struct Table {
    added: Vec<Added>,
    /// The handle being called now, and the thread calling it.
    running: Option<(u64, usize)>,
    /// The list a run calls, made at the first run after an add or a remove: a run copies a count, not the list.
    /// Each with its order, for the check that it was not removed since.
    snap: Option<Arc<[(i32, u64, PhaseFn)]>>,
    /// Removals so far: a run whose callbacks removed none checks nothing more (O(1) a callback), and one after a
    /// removal finds each in `added` by its (order, seq) (a binary search: `added` is sorted by it, and seq is the handle).
    removed: u64,
}

struct Phases {
    tables: Mutex<([Table; PHASES], u64)>,
    done: Condvar,
    live: [AtomicUsize; PHASES],
    thread: [AtomicUsize; PHASES],
}

static PHASES_STATE: Phases = Phases {
    tables: Mutex::new(([const { Table { added: Vec::new(), running: None, snap: None, removed: 0 } }; PHASES], 0)),
    done: Condvar::new(),
    live: [const { AtomicUsize::new(0) }; PHASES],
    thread: [const { AtomicUsize::new(0) }; PHASES],
};

thread_local! {
    /// Whether this thread lends a token now: inside a phase's run, or inside an [`in_place`] visit.
    static LENDING: Cell<bool> = const { Cell::new(false) };
}

/// This thread's lending set for the guard's life, put back as it was when it goes.
struct Lending(bool);

impl Lending {
    fn enter() -> Self {
        Lending(LENDING.with(|l| l.replace(true)))
    }
}

impl Drop for Lending {
    fn drop(&mut self) {
        let was = self.0;
        LENDING.with(|l| l.set(was));
    }
}

/// The calling thread, as a number no other live thread has (the address of a thread-local).
fn me() -> usize {
    thread_local! {
        static ME: u8 = const { 0 };
    }
    ME.with(|m| core::ptr::from_ref(m) as usize)
}

fn lock() -> MutexGuard<'static, ([Table; PHASES], u64)> {
    PHASES_STATE.tables.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Adds a callback to a phase: it runs from the phase's next run on. Any thread.
pub fn add(phase: Phase, order: i32, f: PhaseFn) -> PhaseHandle {
    let p = phase as usize;
    let mut g = lock();
    g.1 += 1;
    let handle = g.1;
    let t = &mut g.0[p];
    t.added.push(Added { handle, order, seq: handle, f });
    // (stable by order, then by when added)
    t.added.sort_by_key(|a| (a.order, a.seq));
    t.snap = None;
    PHASES_STATE.live[p].store(t.added.len(), Ordering::Release);
    PhaseHandle(handle)
}

/// Removes a callback. After it returns, the callback is not running (on another thread) and will not run again.
///
/// It waits while the callback runs on another thread. The acquire phase's callbacks may take a virtual core back
/// (a game call): a guest thread holding a core must not remove a callback that may be running, or the two wait for
/// each other. Remove from a thread holding none, or from the callback itself.
pub fn remove(handle: PhaseHandle) {
    let mine = me();
    let mut g = lock();
    for (p, t) in g.0.iter_mut().enumerate() {
        if let Some(at) = t.added.iter().position(|a| a.handle == handle.0) {
            t.added.remove(at);
            t.snap = None;
            t.removed += 1;
            PHASES_STATE.live[p].store(t.added.len(), Ordering::Release);
        }
    }
    while g.0.iter().any(|t| t.running.is_some_and(|(h, on)| h == handle.0 && on != mine)) {
        g = PHASES_STATE.done.wait(g).unwrap_or_else(std::sync::PoisonError::into_inner);
    }
}

/// The phase's point: every callback called in order, on the phase's thread. The host calls this (through
/// `game.h`'s `game_phase_run`).
pub fn run(phase: Phase, frame: u64) {
    let p = phase as usize;
    if PHASES_STATE.live[p].load(Ordering::Relaxed) == 0 {
        return;
    }
    let mine = me();
    PHASES_STATE.thread[p].store(mine, Ordering::Relaxed);
    let _lending = Lending::enter();
    let token = MainThread::new();
    // (a copy of the list: a callback may add or remove others while it runs, from the next run on. Kept between runs
    // while nothing is added or removed: a run makes nothing, and takes the lock once a callback and once more)
    let mut g = lock();
    let list = {
        let t = &mut g.0[p];
        let added = &t.added;
        Arc::clone(t.snap.get_or_insert_with(|| added.iter().map(|a| (a.order, a.handle, Arc::clone(&a.f))).collect()))
    };
    let removed = g.0[p].removed;
    for (order, handle, f) in list.iter() {
        let t = &g.0[p];
        if t.removed != removed && t.added.binary_search_by_key(&(*order, *handle), |a| (a.order, a.seq)).is_err() {
            continue; // (removed since the copy)
        }
        g.0[p].running = Some((*handle, mine));
        drop(g);
        f(&token, frame);
        g = lock();
        g.0[p].running = None;
        PHASES_STATE.done.notify_all();
    }
}

/// Whether the caller is on the phase's thread: the thread that last ran it with something added (`false` on every
/// thread until then).
#[must_use]
pub fn on_thread(phase: Phase) -> bool {
    let t = PHASES_STATE.thread[phase as usize].load(Ordering::Relaxed);
    t != 0 && t == me()
}

/// The main thread's token lent to `f` for a mod's serial hook site reached on the acquire phase's thread outside the
/// phase (the game's own code between two runs): `f`'s answer, or `None` on any other thread (or before the phase first
/// ran with something added), inside the phase's run (a script's host call that reached the game's code), and inside
/// another `in_place` (a listener's call that reached a site again). The second and last maker of a [`MainThread`].
pub fn in_place<R>(f: impl FnOnce(&MainThread) -> R) -> Option<R> {
    if !on_thread(Phase::Acquire) || LENDING.with(Cell::get) {
        return None;
    }
    let _lending = Lending::enter();
    let token = MainThread::new();
    Some(f(&token))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    #[test]
    fn callbacks_run_by_order_then_by_when_added_and_stop_after_removal() {
        let _turn = crate::turn();
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let mk = |tag: &'static str| {
            let s = Arc::clone(&seen);
            Arc::new(move |_: &MainThread, frame: u64| s.lock().unwrap().push((tag, frame))) as PhaseFn
        };
        let b = add(Phase::Acquire, 50, mk("b"));
        let a = add(Phase::Acquire, 10, mk("a"));
        let c = add(Phase::Acquire, 50, mk("c"));
        run(Phase::Acquire, 7);
        assert!(on_thread(Phase::Acquire));
        remove(b);
        run(Phase::Acquire, 8);
        remove(a);
        remove(c);
        let got: Vec<_> = seen.lock().unwrap().iter().filter(|(_, f)| *f == 7 || *f == 8).copied().collect();
        assert_eq!(got, [("a", 7), ("b", 7), ("c", 7), ("a", 8), ("c", 8)]);
    }

    #[test]
    fn a_callback_removed_by_another_during_the_run_is_not_called() {
        let _turn = crate::turn();
        static LATER: std::sync::OnceLock<PhaseHandle> = std::sync::OnceLock::new();
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let s = Arc::clone(&seen);
        let first = add(
            Phase::Acquire,
            -900,
            Arc::new(move |_: &MainThread, frame: u64| {
                if frame == 31
                    && let Some(h) = LATER.get()
                {
                    remove(*h);
                }
                s.lock().unwrap().push(("first", frame));
            }),
        );
        let s = Arc::clone(&seen);
        let later = add(
            Phase::Acquire,
            -800,
            Arc::new(move |_: &MainThread, frame: u64| s.lock().unwrap().push(("later", frame))),
        );
        LATER.set(later).unwrap();
        run(Phase::Acquire, 30);
        run(Phase::Acquire, 31);
        remove(first);
        let got: Vec<_> = seen.lock().unwrap().iter().filter(|(_, f)| *f == 30 || *f == 31).copied().collect();
        assert_eq!(got, [("first", 30), ("later", 30), ("first", 31)]);
    }

    #[test]
    fn a_run_with_nothing_added_or_removed_makes_no_new_list() {
        let _turn = crate::turn();
        let h = add(Phase::Acquire, 95, Arc::new(|_: &MainThread, _| {}));
        let snap = || lock().0[Phase::Acquire as usize].snap.clone();
        // (another test may add or remove between the two runs: try again then)
        let same = (0..100).any(|_| {
            run(Phase::Acquire, 1);
            let a = snap();
            run(Phase::Acquire, 2);
            let b = snap();
            matches!((a, b), (Some(a), Some(b)) if Arc::ptr_eq(&a, &b))
        });
        remove(h);
        assert!(same, "the second run reuses the first's list");
    }

    #[test]
    fn in_place_lends_the_token_on_the_phases_thread_alone_and_never_twice() {
        let _turn = crate::turn();
        let inside = Arc::new(StdMutex::new(Vec::new()));
        let seen = Arc::clone(&inside);
        let h = add(
            Phase::Acquire,
            90,
            Arc::new(move |_: &MainThread, _| seen.lock().unwrap().push(in_place(|_| ()).is_some())),
        );
        run(Phase::Acquire, 1);
        // (asked once the phase has run here: a thread that ran it and ended may leave its number to a new one)
        let other = std::thread::spawn(|| in_place(|_| ()).is_none()).join().unwrap();
        assert!(other, "a thread that never ran the phase");
        let lent = in_place(|_| in_place(|_| ()).is_none()) == Some(true);
        remove(h);
        assert!(lent, "between two runs on the phase's thread, once and not nested");
        assert!(!inside.lock().unwrap().iter().any(|lent| *lent), "never inside the phase's run");
    }

    #[test]
    fn a_main_cell_lends_its_value_to_the_token() {
        let _turn = crate::turn();
        let cell = MainCell::new(5);
        let main = MainThread::for_tests();
        *cell.borrow(&main) += 1;
        assert_eq!(*cell.borrow(&main), 6);
    }
}
