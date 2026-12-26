//! The counts and the log: per pass, the calls done all natively, partly, lifted (and of those for the float mode),
//! the records each way, and in check mode the calls compared, not compared and the mismatches.
//!
//! Each thread counts in its own table and adds it to the totals every 256 calls; the totals go to the log at most
//! every 10 s, as `cloth (HOS_NATIVE_CLOTH=...) <pass>: calls ...; ...` lines of whole passes.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};

/// A piece, as the counts and the log name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pass {
    Bend,
    Connection,
    BendConnection,
    Anchor,
    Tether,
    Aabb,
    Cull,
    Pm,
    Verlet,
    CapRec,
    CapTail,
    SphRec,
    Skin,
    Bones,
}

pub(crate) const PASSES: usize = 14;

impl Pass {
    pub const ALL: [Pass; PASSES] = [
        Pass::Bend,
        Pass::Connection,
        Pass::BendConnection,
        Pass::Anchor,
        Pass::Tether,
        Pass::Aabb,
        Pass::Cull,
        Pass::Pm,
        Pass::Verlet,
        Pass::CapRec,
        Pass::CapTail,
        Pass::SphRec,
        Pass::Skin,
        Pass::Bones,
    ];

    /// As the log names it: the piece and its game routine.
    pub fn name(self) -> &'static str {
        [
            "bend f_81c7f880",
            "connection f_81c86720",
            "bend connection f_81c7d2e0",
            "anchor f_81c7bd00",
            "tether f_81c88940",
            "aabb f_81b38800",
            "cull f_81b5a3c0",
            "pm f_81cdff40",
            "verlet f_81c66a60",
            "capsule f_81b8c000",
            "capsule tail f_81b8c000",
            "sphere f_81c1a240",
            "skin f_81db9a40",
            "bones f_81ce6500",
        ][self as usize]
    }

    /// As a capture file names it (`cloth_<addr>.bin`).
    pub fn addr(self) -> &'static str {
        [
            "81c7f880",
            "81c86720",
            "81c7d2e0",
            "81c7bd00",
            "81c88940",
            "81b38800",
            "81b5a3c0",
            "81cdff40",
            "81c66a60",
            "81b8c000",
            "81b8c000t",
            "81c1a240",
            "81db9a40",
            "81ce6500",
        ][self as usize]
    }
}

/// What is counted of a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum S {
    /// Calls.
    Calls,
    /// Calls done all natively.
    All,
    /// Calls done in part natively.
    Part,
    /// Calls declined (lifted).
    Declined,
    /// Calls declined for the float mode.
    Gate,
    /// Records done natively.
    RecNative,
    /// Records left to the lifted code.
    RecLifted,
    /// Check mode: calls compared.
    Checked,
    /// Check mode: calls not compared (done in part, or the copy could not see what the game sees).
    Unchecked,
    /// Check mode: calls whose results differed.
    Mismatch,
}

const STATS: usize = 10;

#[allow(clippy::declare_interior_mutable_const, reason = "the initial value of each total, copied into the array")]
const ZERO: AtomicI64 = AtomicI64::new(0);
#[allow(clippy::declare_interior_mutable_const, reason = "as ZERO")]
const ZEROS: [AtomicI64; STATS] = [ZERO; STATS];
static TOTAL: [[AtomicI64; STATS]; PASSES] = [ZEROS; PASSES];
static LAST_LOG: AtomicI64 = AtomicI64::new(0);
static REPORTED: AtomicBool = AtomicBool::new(false);

const LOG_NS: i64 = 10_000_000_000;
const FLUSH_CALLS: u32 = 256;

thread_local! {
    static LOCAL: RefCell<([[i64; STATS]; PASSES], u32)> = const { RefCell::new(([[0; STATS]; PASSES], 0)) };
}

/// `v` more of `s` for pass `k`, in this thread's table.
pub(crate) fn count(k: Pass, s: S, v: u64) {
    LOCAL.with_borrow_mut(|(t, _)| t[k as usize][s as usize] += v as i64);
}

/// A call ended: the thread's table into the totals every 256 calls, and the log's line when 10 s have passed.
pub(crate) fn call_done() {
    let full = LOCAL.with_borrow_mut(|(_, calls)| {
        *calls += 1;
        *calls >= FLUSH_CALLS
    });
    if full {
        flush();
    }
}

fn flush() {
    LOCAL.with_borrow_mut(|(t, calls)| {
        for (k, row) in t.iter_mut().enumerate() {
            for (s, v) in row.iter_mut().enumerate() {
                if *v != 0 {
                    TOTAL[k][s].fetch_add(*v, Relaxed);
                    *v = 0;
                }
            }
        }
        *calls = 0;
    });
    let now = host_sys::time::now_ns();
    let last = LAST_LOG.load(Relaxed);
    if last == 0 {
        // (the first flush starts the clock)
        let _ = LAST_LOG.compare_exchange(0, now, Relaxed, Relaxed);
        return;
    }
    if now - last >= LOG_NS && LAST_LOG.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
        log_line();
        crate::declines::log_if_on();
    }
}

/// The totals of pass `k`.
pub(crate) fn total(k: Pass, s: S) -> i64 {
    TOTAL[k as usize][s as usize].load(Relaxed)
}

/// The log's line (or lines: each holds whole passes and stays under the logger's 1023 characters).
pub(crate) fn log_line() {
    let check = crate::mode() == crate::Mode::Check;
    let head = format!("cloth (HOS_NATIVE_CLOTH={})", if check { "check" } else { "1" });
    let mut line = head.clone();
    let mut mism = 0;
    for k in Pass::ALL {
        let s = |x| total(k, x);
        mism += s(S::Mismatch);
        let mut part = format!(
            " {}: calls {} (native {}, partly {}, lifted {} of which FPCR {}), records {} native {} lifted",
            k.name(),
            s(S::Calls),
            s(S::All),
            s(S::Part),
            s(S::Declined),
            s(S::Gate),
            s(S::RecNative),
            s(S::RecLifted)
        );
        if check {
            part += &format!(
                ", compared {}, not compared {}, MISMATCHES {}",
                s(S::Checked),
                s(S::Unchecked),
                s(S::Mismatch)
            );
        }
        if line.len() > head.len() && line.len() + part.len() > 990 {
            host_sys::log::info(&line);
            line.clone_from(&head);
        }
        if line.len() > head.len() {
            line.push(';');
        }
        line += &part;
    }
    if check {
        line += &format!("; MISMATCHES in all {mism}");
    }
    host_sys::log::info(&line);
}

/// Check mode: a call of pass `k` (`records` its records) whose results differed: counted, and the first of the run
/// said in the log (`what`: where).
pub(crate) fn mismatch(k: Pass, records: u64, what: &str) {
    TOTAL[k as usize][S::Mismatch as usize].fetch_add(1, Relaxed);
    if REPORTED.compare_exchange(false, true, Relaxed, Relaxed).is_ok() {
        host_sys::log::info(&format!(
            "cloth: MISMATCH (the first) in {}, a call of {records} records: {what}",
            k.name()
        ));
    }
}

/// Check mode: the anchor pass's own mismatch (its kernel writes guest memory itself): `what` the kernel did.
pub(crate) fn anchor_mismatch(what: &str) {
    TOTAL[Pass::Anchor as usize][S::Mismatch as usize].fetch_add(1, Relaxed);
    if REPORTED.compare_exchange(false, true, Relaxed, Relaxed).is_ok() {
        host_sys::log::info(&format!("cloth: MISMATCH (the first) in {}: the kernel {what}", Pass::Anchor.name()));
    }
}

/// This thread's counts into the totals now (a test's, before it reads them).
#[cfg(test)]
pub(crate) fn flush_now() {
    flush();
}

/// The totals and the first-mismatch report back at zero (a test's).
#[cfg(test)]
pub(crate) fn reset() {
    LOCAL.with_borrow_mut(|(t, calls)| {
        *t = [[0; STATS]; PASSES];
        *calls = 0;
    });
    for row in &TOTAL {
        for v in row {
            v.store(0, Relaxed);
        }
    }
    LAST_LOG.store(0, Relaxed);
    REPORTED.store(false, Relaxed);
}
