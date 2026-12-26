//! The watchdog: one thread for every runtime (a mod's, a worker's, a content module's), started with the first.
//!
//! QuickJS-ng polls its interrupt every 10,000 steps, and a step is a call or a jump back however long a builtin it
//! calls runs; so this thread has the interpreter of a runtime whose `watch_at` (the wall clock's time from which its
//! running call may be past its CPU budget) has come poll at its next step (`claysong_qjs_poll_soon`). The interrupt
//! handler decides, by the call's own deadline: an ask too many costs one look at the clock.
//!
//! **When it wakes.** Not on a tick: it sleeps until the earliest `watch_at` of the calls running, and a call that
//! starts with an earlier one than the thread sleeps to wakes it ([`Registry::wake_at`]). With no call running it
//! sleeps a callback's budget ([`CALLBACK_NS`]), so the calls of the next frames, whose deadlines are later, never wake
//! it; and with no call at all for a second, until one starts. A call past its deadline is asked again each
//! [`WATCH_TICK_MS`](crate::limits::WATCH_TICK_MS) until it ends. A cancelled runtime is poked by the canceller, and at
//! each later call's start.
//!
//! **The one shared structure.** The registry ([`Registry`]) is the crate's only state shared by every runtime: a list
//! of [`Watch`]es under a read-write lock, taken shared by the thread and exclusively to add or remove one, so a
//! runtime is off it before its context is freed. A [`Watch`] also guards its target with its own lock, so a stop from
//! another thread ([`InterruptHandle::interrupt`]) never pokes a freed context.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, RwLock};
use std::time::Duration;

use crate::limits::{CALLBACK_NS, WATCH_TICK_MS};
use crate::qjs::PollTarget;

/// Scans of no call started before the thread sleeps until one starts.
const IDLE_SCANS: u32 = (1_000_000_000 / CALLBACK_NS) as u32;

/// One runtime as the watchdog sees it.
#[derive(Debug)]
pub struct Watch {
    /// The wall clock's time from which the running call may be past its budget; 0 when nothing runs.
    watch_at: AtomicI64,
    /// Set from another thread: the running code is interrupted (a worker being stopped).
    cancel: AtomicBool,
    target: Mutex<Option<PollTarget>>,
}

impl Watch {
    /// The time the running call is looked at from (0: none runs).
    pub(crate) fn set_watch_at(&self, at: i64) {
        // (SeqCst, with the thread's wake_at: either it sees this time in its scan, or this sees its new wake_at)
        self.watch_at.store(at, Ordering::SeqCst);
        if at != 0 {
            let r = registry();
            r.calls.fetch_add(1, Ordering::Relaxed);
            if self.cancelled() {
                self.poke();
            }
            // (i64::MIN: the thread scans now and may have read this watch before the store above: woken, it scans
            // again once it waits)
            if wakes(at, r.wake_at.load(Ordering::SeqCst)) {
                let _g = r.started.lock().unwrap_or_else(PoisonError::into_inner);
                r.some.notify_all();
            }
        }
    }

    /// `ns` added to the time it is looked at from (a compile that no budget counts): later, so the thread needs no
    /// wake.
    pub(crate) fn add_watch_at(&self, ns: i64) {
        self.watch_at.fetch_add(ns, Ordering::Relaxed);
    }

    /// Whether its code was cancelled.
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn poke(&self) {
        if let Some(t) = *self.target.lock().unwrap_or_else(PoisonError::into_inner) {
            t.poll_soon();
        }
    }
}

/// Whether a call due at `at` wakes the thread whose `wake_at` is `wake_at`: one sleeping past it, and one scanning
/// (`i64::MIN`), which may have read the call's watch before it was set.
fn wakes(at: i64, wake_at: i64) -> bool {
    wake_at == i64::MIN || at < wake_at
}

/// What the watchdog and other threads hold of a runtime: `Send`, so a worker's mod can stop it from the main thread.
#[derive(Debug, Clone)]
pub struct InterruptHandle {
    watch: Arc<Watch>,
}

impl InterruptHandle {
    /// The running code stopped at its next poll, and any code it runs later: an uncatchable interrupt.
    pub fn interrupt(&self) {
        self.watch.cancel.store(true, Ordering::Relaxed);
        self.watch.poke();
    }

    /// Whether it was interrupted.
    #[must_use]
    pub fn interrupted(&self) -> bool {
        self.watch.cancelled()
    }
}

/// The registry of watched runtimes, and the thread that looks at them.
struct Registry {
    list: RwLock<Vec<Arc<Watch>>>,
    started: Mutex<bool>,
    some: Condvar,
    /// The wall clock's time the thread sleeps until (`i64::MAX`: until woken; `i64::MIN` while it scans, so every
    /// call that starts then wakes it): a call due before it wakes the thread.
    wake_at: AtomicI64,
    /// Calls started so far (a count the thread compares between scans).
    calls: std::sync::atomic::AtomicU64,
}

fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| Registry {
        list: RwLock::new(Vec::new()),
        started: Mutex::new(false),
        some: Condvar::new(),
        wake_at: AtomicI64::new(i64::MAX),
        calls: std::sync::atomic::AtomicU64::new(0),
    })
}

fn run() {
    let r = registry();
    let tick = i64::try_from(WATCH_TICK_MS).unwrap_or(2) * 1_000_000;
    let mut calls_seen = r.calls.load(Ordering::Relaxed);
    let mut idle = 0u32;
    let mut guard = r.started.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        // (scanning: a call that starts now wakes the thread, its notify waiting for the lock until the thread sleeps)
        r.wake_at.store(i64::MIN, Ordering::SeqCst);
        let now = host_sys::time::now_ns();
        let (any, running) = {
            let list = r.list.read().unwrap_or_else(PoisonError::into_inner);
            let mut next = i64::MAX;
            for w in list.iter() {
                let at = w.watch_at.load(Ordering::SeqCst);
                if (at != 0 && now >= at) || w.cancelled() {
                    w.poke();
                }
                if at != 0 {
                    // (one past its deadline: asked again each tick until it ends)
                    next = next.min(if now >= at { now + tick } else { at });
                }
            }
            (!list.is_empty(), next)
        };
        let calls = r.calls.load(Ordering::Relaxed);
        idle = if calls == calls_seen { idle.saturating_add(1) } else { 0 };
        calls_seen = calls;
        let until = if running != i64::MAX {
            running
        } else if any && idle < IDLE_SCANS {
            now + CALLBACK_NS
        } else {
            i64::MAX
        };
        r.wake_at.store(until, Ordering::SeqCst);
        guard = if until == i64::MAX {
            r.some.wait(guard).unwrap_or_else(PoisonError::into_inner)
        } else {
            let ns = u64::try_from(until - now).unwrap_or(0).max(1);
            r.some.wait_timeout(guard, Duration::from_nanos(ns)).unwrap_or_else(PoisonError::into_inner).0
        };
    }
}

/// A runtime watched from now: its target poked when its call is due. The thread starts with the first. `None` when
/// the thread could not start (the runtime's budgets still hold at each poll; only a long builtin goes unseen).
pub(crate) fn register(target: PollTarget) -> Arc<Watch> {
    let w = Arc::new(Watch {
        watch_at: AtomicI64::new(0),
        cancel: AtomicBool::new(false),
        target: Mutex::new(Some(target)),
    });
    let r = registry();
    r.list.write().unwrap_or_else(PoisonError::into_inner).push(Arc::clone(&w));
    let mut started = r.started.lock().unwrap_or_else(PoisonError::into_inner);
    if !*started {
        // (it must run while the main thread is busy; a small stack: it only reads atomics)
        *started = std::thread::Builder::new().name("script watchdog".into()).stack_size(64 << 10).spawn(run).is_ok();
    }
    r.some.notify_all();
    w
}

/// A runtime no longer watched, before its context is freed: after this, neither the thread nor a handle pokes it.
pub(crate) fn unregister(w: &Arc<Watch>) {
    registry().list.write().unwrap_or_else(PoisonError::into_inner).retain(|x| !Arc::ptr_eq(x, w));
    *w.target.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// The handle of a watched runtime.
pub(crate) fn handle(w: &Arc<Watch>) -> InterruptHandle {
    InterruptHandle { watch: Arc::clone(w) }
}

#[cfg(test)]
mod tests {
    use super::wakes;

    #[test]
    fn a_call_that_starts_during_a_scan_wakes_the_thread() {
        // (the scan may have read the call's watch_at before it was set: only the wake makes it look again)
        assert!(wakes(5_000_000, i64::MIN), "the thread scans");
        assert!(wakes(i64::MAX - 1, i64::MIN), "however late the call is due");
    }

    #[test]
    fn a_call_due_before_the_thread_wakes_it_and_one_due_after_does_not() {
        assert!(wakes(10, 20));
        assert!(!wakes(30, 20));
        assert!(!wakes(30, 30));
        assert!(wakes(1, i64::MAX), "the thread sleeps until woken");
    }
}
