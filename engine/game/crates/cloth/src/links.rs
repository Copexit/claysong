//! The three loop passes at the end of their loop's set-up: the links, the bend links, the tethers.
//!
//! Each loop sits in a Havok timer scope (`f_81c86720`, `f_81c7d2e0`, `f_81c88940`). Its site is the last instruction
//! of the loop's set-up, a jump to the loop's way out. At the site: x9 = the count (>= 1), x20 the constraint set
//! (+0x28: its records), x23 the particle slots, v0 lane 0 the pass's scale (and for the links and bend links x24 the
//! particle data). The answer runs the kernel, which does the records from the first while it can give the game's bits:
//!
//! - done: every record. Nothing is handed back: after the loop the routine loads the count's register afresh, closes
//!   the timer scope and returns, and reads none of what the loop leaves in registers or flags; so the site's jump to
//!   the loop's way out is all it needs.
//! - part: the first records done: the count left, the record pointer and the constants the loop's set-up put in
//!   registers are set for the first record not done, and the lifted loop does the rest (nothing but memory is carried
//!   from one record to the next).
//! - declined: no register written, the lifted loop does every record.

use game_sites::SiteCx;

use crate::check::{self, Copies, PENDING, Pending, SPAN};
use crate::declines::{self, Region};
use crate::ffi;
use crate::layout::TABLE_PTR;
use crate::mem::{Records, Span, host, mark, span, u16_span};
use crate::regs::{Regs, lo64};
use crate::stats::{self, Pass, S};
use crate::{Answer, FPSR_IN, Mode, decline, gate_open};

/// The record fields that name particle slots.
const AT: [u64; 2] = [0, 2];

/// Why the connection and bend connection kernels stopped (`CLOTH_CONNECTION_*`, `CLOTH_BEND_CONNECTION_*`: the same numbers), as the log
/// names it.
fn label_why(why: i32) -> Option<&'static str> {
    const NAMES: [&str; 5] = [
        "every connection (no stop)",
        "an entry value outside what it takes",
        "a connection value outside the exactness class",
        "a reciprocal square root step outside its proven range",
        "another reason",
    ];
    (1..5).contains(&why).then(|| NAMES[why as usize])
}

/// What a declined loop call is captured with.
struct Declined<'a> {
    k: Pass,
    why: Option<&'static str>,
    n: u64,
    done: u64,
    recs: u64,
    size: u64,
    rec: Span,
    pos: *const u8,
    pd: Option<*const u8>,
    op: *const u8,
    /// The constants' pointer, its value and the bytes at +0x50 (the bend links').
    consts: Option<(*const u8, u64, *const u8)>,
    r: &'a Regs,
}

/// `HOS_CLOTH_DECLINES`: the kernel stopped at record `done` of `n`: counted, and the call captured from there (x9 =
/// the records left).
fn label_declined(d: &Declined<'_>) {
    let Some(key) = declines::record(d.k, d.why, d.n, d.done) else { return };
    let r = d.r;
    let (lo, hi) = u16_span(d.rec, d.done, d.n, d.size, &AT);
    let span = 16 * u64::from(hi - lo + 1);
    let lo16 = 16 * lo as usize;
    let mut regions = Vec::with_capacity(7);
    // SAFETY: the slots and the data were resolved for SPAN bytes, the records for n.
    unsafe {
        regions.push(Region { a: r.x[23].wrapping_add(16 * u64::from(lo)), p: d.pos.add(lo16), n: span, role: 1 });
        if let Some(pd) = d.pd {
            regions.push(Region { a: r.x[24].wrapping_add(16 * u64::from(lo)), p: pd.add(lo16), n: span, role: 2 });
        }
        regions.push(Region {
            a: d.recs.wrapping_add(d.size * d.done),
            p: d.rec.ptr().add((d.size * d.done) as usize),
            n: d.size * (d.n - d.done),
            role: 3,
        });
    }
    regions.push(Region { a: r.x[20].wrapping_add(0x28), p: d.op, n: 8, role: 4 });
    if let Some((tp, p, t)) = d.consts {
        regions.push(Region { a: TABLE_PTR, p: tp, n: 8, role: 7 });
        regions.push(Region { a: p.wrapping_add(0x50), p: t, n: 8, role: 8 });
    }
    let mut s = r.clone();
    s.x[9] = d.n - d.done;
    let first = d.recs.wrapping_add(d.size * d.done);
    declines::capture(d.k, key, &s, d.n, d.done, [first, d.n - d.done, 0, 0], &regions);
}

/// The particle slots the records name copied (check mode), the kernel to write the copy: its slots' host pointer, or
/// `None` (refused).
///
/// # Safety
///
/// `pos` is valid for [`SPAN`] bytes.
unsafe fn copy_slots(
    cp: &mut Copies,
    pos: *mut u8,
    rec: Span,
    n: u64,
    size: u64,
    pd: Option<*const u8>,
) -> Option<*mut u8> {
    let recs = Records { p: rec, n, size, at: &AT };
    let top = recs.top();
    let mut reads = vec![(rec.ptr().cast_const(), size * n)];
    if let Some(pd) = pd {
        reads.push((pd, 16 * (u64::from(top) + 1)));
    }
    // SAFETY: the caller's.
    unsafe { cp.slots(pos, &reads, &recs) }.then(check::scratch)
}

/// `f_81c86720`'s loop, at `cloth.links`: the links are 12 bytes (u16 a, u16 b, rest length, stiffness) at
/// [x20 + 0x28]; the kernel (`kernels/cloth_connection.h`) writes the slots of the links it does. Part: x9-x11 for the connection
/// left.
fn connection_answer(r: &mut Regs, cp: Option<&mut Copies>) -> Answer {
    let n = r.x[9];
    if n.wrapping_sub(1) >= 0x7fff_ffff {
        // (not reachable at the site)
        return decline("count");
    }
    if !gate_open(r) {
        stats::count(Pass::Connection, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let Some(op) = span(r.x[20].wrapping_add(0x28), 8) else { return decline("memory: the object's +0x28") };
    let r0 = op.ld64(0);
    let (rec, pos, pd) = (span(r0, 12 * n), host(r.x[23], SPAN), host(r.x[24], SPAN));
    let (Some(rec), Some(mut pos), Some(pd)) = (rec, pos, pd) else {
        return decline(if rec.is_none() {
            "memory: records"
        } else if pos.is_none() {
            "memory: particle slots (1 MB)"
        } else {
            "memory: particle data (1 MB)"
        });
    };
    let checking = cp.is_some();
    if let Some(cp) = cp {
        // SAFETY: resolved above.
        let Some(buf) = (unsafe { copy_slots(cp, pos, rec, n, 12, Some(pd)) }) else { return Answer::Refused };
        pos = buf;
    }
    let mut b = ffi::ConnectionPass {
        slots: pos,
        particles: pd,
        links: rec.ptr(),
        n: n as u32,
        scale: r.v[0][0] as u32,
        fz: r.fz(),
        fpsr_in: FPSR_IN,
        done: 0,
        fpsr: 0,
        slot_lo: 0,
        slot_hi: 0,
        why: 0,
        end: [0; 18],
    };
    // SAFETY: every range the kernel reads or writes was resolved above.
    unsafe { ffi::cloth_connection_pass(&mut b) };
    let done = u64::from(b.done);
    if done < n && declines::on() {
        label_declined(&Declined {
            k: Pass::Connection,
            why: label_why(b.why),
            n,
            done,
            recs: r0,
            size: 12,
            rec,
            pos,
            pd: Some(pd),
            op: op.ptr(),
            consts: None,
            r,
        });
    }
    if done == 0 {
        return Answer::Declined;
    }
    if b.slot_lo <= b.slot_hi && !checking {
        mark(r.x[23].wrapping_add(16 * u64::from(b.slot_lo)), 16 * u64::from(b.slot_hi - b.slot_lo + 1));
    }
    if done == n {
        return Answer::Done;
    }
    r.x[9] = n - done;
    r.x[10] = r0.wrapping_add(4 + 12 * done);
    r.x[11] = 0x7f_ffff;
    Answer::Part(done)
}

/// `f_81c7d2e0`'s loop, at `cloth.bendLinks`: the links are 20 bytes (u16 p1, u16 p2, lo, hi, k_lo, k_hi) at
/// [x20 + 0x28]; the set-up reads the clamp pair at the constants' +0x50 into v16, which the answer reads again itself
/// (no store comes between); the kernel (`kernels/cloth_bend_connection.h`) writes the slots of the links it does. Part:
/// x9-x11 and v16 for the connection left.
fn bend_connection_answer(r: &mut Regs, cp: Option<&mut Copies>) -> Answer {
    let n = r.x[9];
    if !(1..0x8000_0000).contains(&n) {
        // (cannot happen at the site)
        return decline("count");
    }
    if !gate_open(r) {
        stats::count(Pass::BendConnection, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let (tp, op) = (span(TABLE_PTR, 8), span(r.x[20].wrapping_add(0x28), 8));
    let (Some(tp), Some(op)) = (tp, op) else {
        return decline(if tp.is_none() { "memory: the constants' pointer" } else { "memory: the object's +0x28" });
    };
    let (p, x10) = (tp.ld64(0), op.ld64(0));
    let t = span(p.wrapping_add(0x50), 8);
    let pos = host(r.x[23], SPAN);
    let pd = host(r.x[24], SPAN);
    let rec = span(x10, 20 * n);
    let (Some(t), Some(mut pos), Some(pd), Some(rec)) = (t, pos, pd, rec) else {
        return decline(if t.is_none() {
            "memory: the constants"
        } else if pos.is_none() {
            "memory: particle slots (1 MB)"
        } else if pd.is_none() {
            "memory: particle data (1 MB)"
        } else {
            "memory: records"
        });
    };
    let checking = cp.is_some();
    if let Some(cp) = cp {
        // SAFETY: resolved above.
        let Some(buf) = (unsafe { copy_slots(cp, pos, rec, n, 20, Some(pd)) }) else { return Answer::Refused };
        pos = buf;
    }
    // (as the set-up read it: a slot store may reach the constants)
    let clamp = [t.ld32(0), t.ld32(4)];
    let mut b = ffi::BendConnectionPass {
        slots: pos,
        particles: pd,
        links: rec.ptr(),
        n: n as u32,
        clamp,
        scale: r.v[0][0] as u32,
        fz: r.fz(),
        fpsr_in: FPSR_IN,
        done: 0,
        fpsr: 0,
        slot_lo: 0,
        slot_hi: 0,
        why: 0,
        end: [0; 16],
    };
    // SAFETY: every range the kernel reads or writes was resolved above.
    unsafe { ffi::cloth_bend_connection_pass(&mut b) };
    let done = u64::from(b.done);
    if done < n && declines::on() {
        label_declined(&Declined {
            k: Pass::BendConnection,
            why: label_why(b.why),
            n,
            done,
            recs: x10,
            size: 20,
            rec,
            pos,
            pd: Some(pd),
            op: op.ptr(),
            consts: Some((tp.ptr(), p, t.ptr())),
            r,
        });
    }
    if done == 0 {
        return Answer::Declined;
    }
    if b.slot_lo <= b.slot_hi && !checking {
        mark(r.x[23].wrapping_add(16 * u64::from(b.slot_lo)), 16 * u64::from(b.slot_hi - b.slot_lo + 1));
    }
    if done == n {
        return Answer::Done;
    }
    r.x[9] = n - done;
    r.x[10] = x10.wrapping_add(20 * done);
    r.x[11] = 0x7f_ffff;
    r.v[16] = [lo64(clamp[0], clamp[1]), 0];
    Answer::Part(done)
}

/// `f_81c88940`'s loop, at `cloth.tethers`: the records are 12 bytes (u16 i, u16 j, rest, stiffness) at [x20 + 0x28];
/// the kernel (`kernels/cloth_tether.h`) writes slot j of each record it does, the only memory written. Part: x9-x11
/// and the zero vector v7 for the record left.
fn tether_answer(r: &mut Regs, cp: Option<&mut Copies>) -> Answer {
    /// `CLOTH_TETHER_*`, as the log names them.
    const WHY: [&str; 3] = ["every record (no stop)", "a value it cannot give the game's bits for", "another reason"];
    if !gate_open(r) {
        stats::count(Pass::Tether, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let n = r.x[9];
    if n == 0 || n >= 0x8000_0000 {
        return decline("count");
    }
    let Some(o) = span(r.x[20].wrapping_add(0x28), 8) else { return decline("memory: the object's +0x28") };
    let recs = o.ld64(0);
    let (Some(mut pos), Some(rec)) = (host(r.x[23], SPAN), span(recs, 12 * n)) else {
        return decline(if host(r.x[23], SPAN).is_none() {
            "memory: particle slots (1 MB)"
        } else {
            "memory: records"
        });
    };
    let checking = cp.is_some();
    if let Some(cp) = cp {
        // SAFETY: resolved above.
        let Some(buf) = (unsafe { copy_slots(cp, pos, rec, n, 12, None) }) else { return Answer::Refused };
        pos = buf;
    }
    let k = ffi::TetherCall {
        slots: pos,
        records: rec.ptr(),
        count: n as u32,
        scale: r.v[0][0] as u32,
        fz: r.fz(),
        fpsr: FPSR_IN,
    };
    let mut res = ffi::TetherResult { done: 0, fpsr: 0, slot_lo: 0, slot_hi: 0, why: 0, last: [0; 14] };
    // SAFETY: every range the kernel reads or writes was resolved above.
    unsafe { ffi::cloth_tether_81c88940(&k, &mut res) };
    let done = u64::from(res.done);
    if done < n && declines::on() {
        label_declined(&Declined {
            k: Pass::Tether,
            why: (1..3).contains(&res.why).then(|| WHY[res.why as usize]),
            n,
            done,
            recs,
            size: 12,
            rec,
            pos,
            pd: None,
            op: o.ptr(),
            consts: None,
            r,
        });
    }
    if done == 0 {
        return Answer::Declined;
    }
    if res.slot_lo <= res.slot_hi && !checking {
        mark(r.x[23].wrapping_add(16 * u64::from(res.slot_lo)), 16 * u64::from(res.slot_hi - res.slot_lo + 1));
    }
    if done == n {
        return Answer::Done;
    }
    r.x[9] = n - done;
    r.x[10] = recs.wrapping_add(4 + 12 * done);
    r.x[11] = 0x7f_ffff;
    r.set_q(7, [0; 4]);
    Answer::Part(done)
}

/// The three loop hooks: the answer (on), or the answer into copies and the lifted loop for real, compared at the
/// loop's way out (check mode). 1: every record done, the site jumps to the way out; 0: the loop runs, from its first
/// record or, a call done in part, with the registers the answer set for the first record not done.
fn label_hook(cx: &mut SiteCx<'_, '_>, k: Pass, answer: fn(&mut Regs, Option<&mut Copies>) -> Answer) -> i32 {
    let mode = crate::mode_at_call();
    if mode == Mode::Off {
        return 0;
    }
    let c = crate::ctx(cx);
    let mut r = crate::regs(c);
    let n = r.x[9];
    let rn = if n < 0x8000_0000 { n } else { 0 };
    let dx = declines::on();
    stats::count(k, S::Calls, 1);
    let native = |h| match h {
        Answer::Done => rn,
        Answer::Part(d) => d,
        _ => 0,
    };
    if mode == Mode::Check {
        // (a pending answer left by a loop that did not reach its way out: dropped)
        PENDING.set(None);
        let mut want = r;
        let mut cp = Copies::default();
        let h = answer(&mut want, Some(&mut cp));
        if dx && h != Answer::Refused {
            declines::call(k, rn, native(h), h != Answer::Done);
        }
        if h == Answer::Done {
            stats::count(k, S::All, 1);
            stats::count(k, S::RecNative, n);
            // (the lifted loop runs; its way out compares)
            PENDING.set(Some(Pending { k, records: n, cp, want }));
            return 0;
        }
        check::other(k, h);
        stats::call_done();
        return 0;
    }
    let h = answer(&mut r, None);
    if dx {
        declines::call(k, rn, native(h), h != Answer::Done);
    }
    match h {
        Answer::Done => {
            stats::count(k, S::All, 1);
            stats::count(k, S::RecNative, n);
        }
        Answer::Part(done) => {
            crate::put(c, &r);
            stats::count(k, S::Part, 1);
            stats::count(k, S::RecNative, done);
            stats::count(k, S::RecLifted, n - done);
        }
        _ => {
            stats::count(k, S::Declined, 1);
            stats::count(k, S::RecLifted, n);
        }
    }
    stats::call_done();
    i32::from(h == Answer::Done)
}

/// Check mode, a loop's way out: the pending answer against the lifted loop on what the routine can see after the
/// loop: the memory written, FPSR and the callee-saved registers; the loop hands back nothing else.
fn label_exit(cx: &mut SiteCx<'_, '_>, k: Pass) -> i32 {
    let got = crate::regs(crate::ctx(cx));
    let Some(p) = PENDING.with_borrow_mut(|p| if p.as_ref().is_some_and(|p| p.k == k) { p.take() } else { None })
    else {
        return 0;
    };
    check::compare(k, check::seen_diff(&p.want, &got, 0), &p.cp, p.records);
    stats::call_done();
    0
}

/// `cloth.links` (a jump to the loop's way out).
pub(crate) fn on_links(cx: &mut SiteCx<'_, '_>) -> i32 {
    label_hook(cx, Pass::Connection, connection_answer)
}

/// `cloth.linksEnd` (the loop's way out; check mode only: the compare).
pub(crate) fn on_links_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    label_exit(cx, Pass::Connection)
}

/// `cloth.bendLinks`: as the links'.
pub(crate) fn on_bend_links(cx: &mut SiteCx<'_, '_>) -> i32 {
    label_hook(cx, Pass::BendConnection, bend_connection_answer)
}

/// `cloth.bendLinksEnd`.
pub(crate) fn on_bend_links_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    label_exit(cx, Pass::BendConnection)
}

/// `cloth.tethers`: as the links'.
pub(crate) fn on_tethers(cx: &mut SiteCx<'_, '_>) -> i32 {
    label_hook(cx, Pass::Tether, tether_answer)
}

/// `cloth.tethersEnd`.
pub(crate) fn on_tethers_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    label_exit(cx, Pass::Tether)
}
