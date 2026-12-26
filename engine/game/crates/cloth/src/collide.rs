//! The capsule and the sphere collidables' batch kernels, mode 0 (`f_81b8c000`, `f_81c1a240`).
//!
//! `kernels/cloth_capsule.h` has what the capsule's routine computes: the call's particles in batches of 16, then the
//! count & 15 left over, one at a time. Four sites in the routine:
//!
//! - `cloth.capsule` (a jump to the batch loop's way out), at the branch that enters the batch loop, once a call: every
//!   batch natively, the last one included. Of everything the batches leave behind, the rest of the routine reads one
//!   value: the list position, which is the list's start plus 32 bytes a batch done. Every batch done: that position is
//!   set and the answer is non-zero (the jump). The kernel stopped at a batch: the loop's position and offset at that
//!   batch, and 0 (the lifted loop goes on there). Declined: nothing written, 0.
//! - `cloth.capsuleRecordsEnd` (check mode only), the batch loop's way out: check mode's compare of the batches.
//! - `cloth.capsuleTail` (a jump to the routine's way out), at the branch into the loop of the particles left over,
//!   which only a call with count & 15 not 0 reaches (w9 = count & 15 and the loop's constants set by then; x8 the list
//!   position, x15 the cloth instance): those particles natively. Every one done: non-zero, and nothing handed back,
//!   because the routine's way out reads none of the values that loop leaves. Stopped at a particle: the list position
//!   and the count left for that particle, and 0 (the lifted loop goes on there; the constants it reads are the
//!   set-up's, still in place). Declined: nothing written, 0.
//! - `cloth.capsuleEnd` (check mode only), the routine's way out: check mode's compare of the particles left over.
//!
//! Both decline whole calls for the gate, memory, and slots that would reach what the routine reads (the batches'
//! indices, radii and frictions, the frame's capsule and pointers, the collidable, the instance's pointers and particle
//! data, the jump tables and the mask constant in the image). Check mode compares what is handed back (the list
//! position after the batches), FPSR and the slots written.
//!
//! The sphere's routine is the capsule's for a sphere (its centre and radius put into the frame at the routine's
//! start): the same loop of batches of 16 particles, then the count & 15 left over one at a time
//! (`kernels/cloth_sphere.h` has what the batches compute). Two sites: `cloth.sphere` at the branch into the batch loop,
//! as the capsule's, and `cloth.sphereRecordsEnd` (check mode only) at its way out. The 1 to 15 particles left over run
//! lifted: there is no kernel for them. The kernel takes its inputs from the routine's frame (the sphere, the small
//! constant by place, dt, the radii's and frictions' cells) and from the collidable (the point its spin turns about, its
//! velocity and its spin). Its float-mode gate is inside it: it is given FPCR and FPSR and does nothing unless FPCR is
//! the game's (its default but for FZ) and every cumulative flag is set. The hook asks [`gate_open`] first, as every
//! piece does, and gives it [`FPSR_IN`], so when the hook's gate is open the kernel's is too: it never stops for the
//! float mode here.

use game_sites::SiteCx;

use crate::check::{self, Copies, PENDING, Pending, SPAN};
use crate::declines;
use crate::ffi;
use crate::layout::{CAP_MASK_CONST, CAP_TABLES, SPH_TABLES};
use crate::loops::exit_kept;
use crate::mem::{self, BATCH_AT, host, mark, overlaps, top_u16};
use crate::regs::Regs;
use crate::stats::{self, Pass, S};
use crate::{Answer, FPSR_IN, Mode, decline, gate_open};

/// The one register a collision piece hands back (check mode): the list position after its batches.
const COLL_KEPT_X: u32 = 1 << 8;
/// The frame the capsule's routine reads: sp .. sp+0x310.
const CAP_FRAME: u64 = 0x310;
/// The frame the sphere's batches read: sp .. sp+0x1e0.
const SPH_FRAME: u64 = 0x1e0;

type CollAnswer = fn(&mut Regs, Option<&mut Copies>, &mut u64, &mut u64) -> Answer;

/// The capsule call's constants (the frame from sp+0x70 to sp+0x310 and the collidable's 0x50..0x90).
fn cap_consts(r: &Regs) -> Option<ffi::Capsule> {
    let f = mem::span(r.x[31].wrapping_add(0x70), 0x2a0)?;
    let col = mem::span(r.x[20].wrapping_add(0x50), 0x40)?;
    Some(ffi::Capsule {
        eps: f.ld128(0),
        one: f.ld128(0x10),
        a: f.ld128(0x260),
        b: f.ld128(0x270),
        dt: f.ld32(0x230),
        radius: f.ld32(0x290),
        inv_len2: f.ld32(0x294),
        centre: col.ld128(0),
        lin_vel: col.ld128(0x20),
        ang_vel: col.ld128(0x30),
        fz: r.fz(),
    })
}

/// Check mode: copies of both bases' slots (`span` bytes each) for the kernel to write: its two pointers, or `None`.
fn copy_both(cp: &mut Copies, pos: u64, hp: *mut u8, prev: u64, hq: *mut u8, span: u64) -> Option<(*mut u8, *mut u8)> {
    if 2 * span > SPAN
        || !cp.whole(false, pos, hp, span, 0, "the positions")
        || !cp.whole(true, prev, hq, span, span, "the previous positions")
    {
        return None;
    }
    let b = check::scratch();
    // SAFETY: inside the scratch (2 span <= SPAN).
    Some((b, unsafe { b.add(span as usize) }))
}

/// The ranges the batches read that the slots written (`pos`, `prev`, `span` each) and the frame (`sp`, `frame`) must
/// not meet: whether any meets.
fn batches_meet(
    r: &Regs,
    (pos, prev, span): (u64, u64, u64),
    (sp, frame): (u64, u64),
    n: u64,
    (rad, fric): (u64, u64),
    (fcell, rcell): (u64, u64),
    tables: u64,
) -> bool {
    let x8 = r.x[8];
    let col = r.x[20].wrapping_add(0x50);
    let slot_reads = [
        (x8, 32 * n),
        (rad, 64 * n),
        (fric, 64 * n),
        (sp, frame),
        (col, 0x40),
        (fcell, 8),
        (rcell, 8),
        (CAP_MASK_CONST, 16),
        (tables, 0x78),
    ];
    let frame_reads = [(x8, 32 * n), (rad, 64 * n), (fric, 64 * n), (col, 0x40), (fcell, 8), (rcell, 8)];
    overlaps(pos, span, prev, span)
        || slot_reads.iter().any(|&(a, an)| overlaps(pos, span, a, an) || overlaps(prev, span, a, an))
        || frame_reads.iter().any(|&(a, an)| overlaps(sp, frame, a, an))
}

/// The capsule's batches natively (check mode: into copies): done (x8 the list position after them), part (x8 / x9 at
/// the first batch not done), declined (no register written), empty (nothing to do), refused (check mode: the copy).
/// `count`: the batches; `native`: those done natively.
fn caprec_answer(r: &mut Regs, cp: Option<&mut Copies>, count: &mut u64, native: &mut u64) -> Answer {
    let (n, x8, sp) = (r.x[12] >> 6, r.x[8], r.x[31]);
    (*count, *native) = (n, 0);
    if n == 0 {
        return Answer::Empty;
    }
    if r.x[12] & 63 != 0 {
        return decline("the batch loop's bound is not a whole batch");
    }
    if !gate_open(r) {
        stats::count(Pass::CapRec, S::Gate, 1);
        return decline("gate: FPCR");
    }
    // (sp+0x228 (x3), sp+0x288 (x2))
    let pp = mem::span(sp.wrapping_add(0x228), 0x68);
    let fh = host(sp, CAP_FRAME);
    let (Some(k), Some(pp), Some(_)) = (cap_consts(r), pp, fh) else {
        return decline("memory: the frame or the collidable");
    };
    let (fcell, rcell) = (pp.ld64(0), pp.ld64(0x60));
    let (Some(fc), Some(rc)) = (mem::span(fcell, 8), mem::span(rcell, 8)) else {
        return decline("memory: the radii's or frictions' pointer");
    };
    let (fric, rad) = (fc.ld64(0), rc.ld64(0));
    let (pos, prev) = (r.x[11], r.x[10]);
    let (recs, hr, hf) = (mem::span(x8, 32 * n), host(rad, 64 * n), host(fric, 64 * n));
    let (Some(recs), Some(hr), Some(hf)) = (recs, hr, hf) else {
        return decline(if recs.is_none() { "memory: the batches' indices" } else { "memory: the radii or frictions" });
    };
    let span = 16 * (u64::from(top_u16(recs, n, 32, &BATCH_AT)) + 1);
    let (Some(mut hp), Some(mut hq)) = (host(pos, span), host(prev, span)) else {
        return decline("memory: the particles' slots");
    };
    // (the slots written meet nothing read: the kernel reads each batch's inputs before its stores, and the routine
    // reads the frame's inputs, the pointers, the collidable and the image's tables and mask every batch)
    if batches_meet(r, (pos, prev, span), (sp, CAP_FRAME), n, (rad, fric), (fcell, rcell), CAP_TABLES) {
        return decline("overlap: the slots or the frame reach what the routine reads");
    }
    let checking = cp.is_some();
    if let Some(cp) = cp {
        let Some((a, b)) = copy_both(cp, pos, hp, prev, hq, span) else { return Answer::Refused };
        (hp, hq) = (a, b);
    }
    let mut b = ffi::CapBatches {
        k: &k,
        indices: recs.ptr(),
        radii: hr,
        frictions: hf,
        pos: hp,
        prev: hq,
        n: n as u32,
        done: 0,
        why: 0,
        contacts: core::ptr::null_mut(),
    };
    // SAFETY: every range resolved above.
    unsafe { ffi::cloth_capsule_batches(&mut b) };
    let done = u64::from(b.done);
    *native = done;
    if done != 0 && !checking {
        mark(pos, span);
        mark(prev, span);
    }
    if done == n {
        // the list position after the batches: the one value the rest of the routine reads
        r.x[8] = x8.wrapping_add(32 * n);
        return Answer::Done;
    }
    // (the lifted loop at batch `done`)
    r.x[8] = x8.wrapping_add(32 * done);
    r.x[9] = 64 * done;
    decline(if b.why == ffi::CAP_INDEX { "a batch's indices repeat" } else { "values: a batch outside the class" });
    if done != 0 { Answer::Part(done) } else { Answer::Declined }
}

/// The capsule's particles left over natively (check mode: into copies): done (nothing handed back), part (x8 / w9 for
/// the next), declined (no register written), refused (check mode: the copy). The count is never 0: the site is
/// reached only when count & 15 is not 0.
fn captail_answer(r: &mut Regs, cp: Option<&mut Copies>, count: &mut u64, native: &mut u64) -> Answer {
    let cnt = u64::from(r.w(9) & 15);
    let (x8, x15, sp) = (r.x[8], r.x[15], r.x[31]);
    (*count, *native) = (cnt, 0);
    if !gate_open(r) {
        stats::count(Pass::CapTail, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let inst = mem::span(x15.wrapping_add(0x18), 0x20);
    let (Some(k), Some(inst)) = (cap_consts(r), inst) else {
        return decline("memory: the frame, the collidable or the instance");
    };
    let (pdc, pos, prev) = (inst.ld64(0).wrapping_add(0x40), inst.ld64(8), inst.ld64(0x18));
    let (Some(pdp), Some(ix)) = (mem::span(pdc, 8), mem::span(x8, 2 * cnt)) else {
        return decline("memory: the particle data's pointer or the indices");
    };
    let (pd, span) = (pdp.ld64(0), 16 * (u64::from(top_u16(ix, cnt, 2, &[0])) + 1));
    let (hp, hq, hd) = (host(pos, span), host(prev, span), host(pd, span));
    let (Some(mut hp), Some(mut hq), Some(hd)) = (hp, hq, hd) else {
        return decline("memory: the particles' slots or data");
    };
    // (the routine reads the instance's pointers, the data's pointer, the indices, the data, the frame and the collidable
    // again for every particle: the slots written must meet none of them)
    let reads = [
        (x15.wrapping_add(0x18), 0x20),
        (pdc, 8),
        (x8, 2 * cnt),
        (pd, span),
        (sp.wrapping_add(0x70), 0x2a0),
        (r.x[20].wrapping_add(0x50), 0x40),
    ];
    if overlaps(pos, span, prev, span)
        || reads.iter().any(|&(a, an)| overlaps(pos, span, a, an) || overlaps(prev, span, a, an))
    {
        return decline("overlap: the slots reach what the routine reads");
    }
    let checking = cp.is_some();
    if let Some(cp) = cp {
        let Some((a, b)) = copy_both(cp, pos, hp, prev, hq, span) else { return Answer::Refused };
        (hp, hq) = (a, b);
    }
    let mut s = ffi::CapSingles {
        k: &k,
        indices: ix.ptr(),
        pos: hp,
        prev: hq,
        data: hd,
        n: cnt as u32,
        done: 0,
        why: 0,
        contacts: 0,
    };
    // SAFETY: every range resolved above.
    unsafe { ffi::cloth_capsule_singles(&mut s) };
    let done = u64::from(s.done);
    *native = done;
    if done == 0 {
        return decline("values: the first particle left over outside the class");
    }
    if s.contacts != 0 && !checking {
        mark(pos, span);
        mark(prev, span);
    }
    if done == cnt {
        return Answer::Done;
    }
    // (the lifted loop at particle `done`: the particles left)
    r.x[8] = x8.wrapping_add(2 * done);
    r.x[9] = cnt - done;
    decline("values: a particle left over outside the class");
    Answer::Part(done)
}

/// The sphere's batches natively (check mode: into copies): as the capsule's.
fn sphrec_answer(r: &mut Regs, cp: Option<&mut Copies>, count: &mut u64, native: &mut u64) -> Answer {
    let (n, x8, sp) = (r.x[12] >> 6, r.x[8], r.x[31]);
    (*count, *native) = (n, 0);
    if n == 0 {
        return Answer::Empty;
    }
    if r.x[12] & 63 != 0 {
        return decline("the batch loop's bound is not a whole batch");
    }
    if !gate_open(r) {
        stats::count(Pass::SphRec, S::Gate, 1);
        return decline("gate: FPCR");
    }
    let (Some(fh), Some(col)) = (mem::span(sp, SPH_FRAME), mem::span(r.x[20].wrapping_add(0x50), 0x40)) else {
        return decline("memory: the frame or the collidable");
    };
    let (fcell, rcell) = (fh.ld64(0x148), fh.ld64(0x178));
    let (Some(fc), Some(rc)) = (mem::span(fcell, 8), mem::span(rcell, 8)) else {
        return decline("memory: the radii's or frictions' pointer");
    };
    let (fric, rad) = (fc.ld64(0), rc.ld64(0));
    let (pos, prev) = (r.x[11], r.x[10]);
    let (recs, hr, hf) = (mem::span(x8, 32 * n), host(rad, 64 * n), host(fric, 64 * n));
    let (Some(recs), Some(hr), Some(hf)) = (recs, hr, hf) else {
        return decline(if recs.is_none() { "memory: the batches' indices" } else { "memory: the radii or frictions" });
    };
    let span = 16 * (u64::from(top_u16(recs, n, 32, &BATCH_AT)) + 1);
    let (Some(mut hp), Some(mut hq)) = (host(pos, span), host(prev, span)) else {
        return decline("memory: the particles' slots");
    };
    if batches_meet(r, (pos, prev, span), (sp, SPH_FRAME), n, (rad, fric), (fcell, rcell), SPH_TABLES) {
        return decline("overlap: the slots or the frame reach what the routine reads");
    }
    let checking = cp.is_some();
    if let Some(cp) = cp {
        let Some((a, b)) = copy_both(cp, pos, hp, prev, hq, span) else { return Answer::Refused };
        (hp, hq) = (a, b);
    }
    let a = ffi::SphereArgs {
        indices: recs.ptr(),
        radii: hr,
        frictions: hf,
        positions: hp,
        previous: hq,
        records: n as u32,
        fpcr: r.fpcr as u32,
        fpsr: FPSR_IN,
        sphere: fh.ld128(0x1c0),
        eps: fh.ld128(0x90),
        dt: fh.ld32(0x190),
        body: [col.ld32(0), col.ld32(4), col.ld32(8)],
        velocity: col.ld128(0x20),
        spin: [col.ld32(0x30), col.ld32(0x34), col.ld32(0x38)],
    };
    let mut res = ffi::SphereResult::default();
    // SAFETY: every range resolved above.
    unsafe { ffi::cloth_sphere_records(&a, &mut res) };
    let done = u64::from(res.done);
    *native = done;
    if done != 0 && !checking {
        mark(pos, span);
        mark(prev, span);
    }
    if done == n {
        // the list position after the batches: the one value the rest of the routine reads
        r.x[8] = x8.wrapping_add(32 * n);
        return Answer::Done;
    }
    // (the lifted loop at batch `done`)
    r.x[8] = x8.wrapping_add(32 * done);
    r.x[9] = 64 * done;
    decline(match res.why {
        ffi::SPHERE_REPEATED => "a batch's indices repeat",
        ffi::SPHERE_FLOAT_MODE => "gate: the kernel's float mode",
        _ => "values: a batch outside the class",
    });
    if done != 0 { Answer::Part(done) } else { Answer::Declined }
}

/// A collision hook: non-zero, every batch (particle) done (the jump to the way out); 0, the lifted loop runs, from
/// the first not done or from the first. Check mode: the kernel into copies, the lifted loop for real, compared at the
/// way out.
fn coll_hook(cx: &mut SiteCx<'_, '_>, k: Pass, answer: CollAnswer) -> i32 {
    let mode = crate::mode_at_call();
    if mode == Mode::Off {
        return 0;
    }
    let c = crate::ctx(cx);
    let mut r = crate::regs(c);
    let dx = declines::on();
    stats::count(k, S::Calls, 1);
    let (mut n, mut native) = (0, 0);
    if mode == Mode::Check {
        PENDING.set(None);
        let mut want = r;
        let mut cp = Copies::default();
        let h = answer(&mut want, Some(&mut cp), &mut n, &mut native);
        if dx && h != Answer::Refused && h != Answer::Empty {
            declines::call(k, n, native, h != Answer::Done);
        }
        if h == Answer::Done {
            // (compared at the loop's way out, after the lifted loop)
            stats::count(k, S::All, 1);
            stats::count(k, S::RecNative, n);
            PENDING.set(Some(Pending { k, records: n, cp, want }));
            return 0;
        }
        if h == Answer::Declined {
            stats::count(k, S::RecLifted, n);
        }
        if h != Answer::Empty {
            check::other(k, h);
        }
        stats::call_done();
        return 0;
    }
    let h = answer(&mut r, None, &mut n, &mut native);
    if h == Answer::Empty {
        stats::call_done();
        return 0;
    }
    if dx {
        declines::call(k, n, native, h != Answer::Done);
    }
    let s = match h {
        Answer::Done => S::All,
        Answer::Part(_) => S::Part,
        _ => S::Declined,
    };
    if matches!(h, Answer::Done | Answer::Part(_)) {
        crate::put(c, &r);
    }
    stats::count(k, s, 1);
    stats::count(k, S::RecNative, native);
    stats::count(k, S::RecLifted, n - native);
    stats::call_done();
    i32::from(h == Answer::Done)
}

/// `cloth.capsule`: x9, the batch offset, is 0 entering the loop.
pub(crate) fn on_capsule(cx: &mut SiteCx<'_, '_>) -> i32 {
    if cx.guest().x(9) != 0 {
        return 0;
    }
    coll_hook(cx, Pass::CapRec, caprec_answer)
}

/// `cloth.capsuleRecordsEnd` (check mode only), the batch loop's way out: the list position, FPSR and the slots.
pub(crate) fn on_capsule_records_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    exit_kept(cx, Pass::CapRec, COLL_KEPT_X, 0)
}

/// `cloth.capsuleTail`. A call with none left over does not reach this site, so it is not counted as a capsule tail
/// call (the pass's calls are the calls with particles left over).
pub(crate) fn on_capsule_tail(cx: &mut SiteCx<'_, '_>) -> i32 {
    coll_hook(cx, Pass::CapTail, captail_answer)
}

/// `cloth.capsuleEnd` (check mode only), the routine's way out: FPSR and the slots (nothing is handed back).
pub(crate) fn on_capsule_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    exit_kept(cx, Pass::CapTail, 0, 0)
}

/// `cloth.sphere`.
pub(crate) fn on_sphere(cx: &mut SiteCx<'_, '_>) -> i32 {
    coll_hook(cx, Pass::SphRec, sphrec_answer)
}

/// `cloth.sphereRecordsEnd` (check mode only), the batch loop's way out: the list position, FPSR and the slots.
pub(crate) fn on_sphere_records_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    exit_kept(cx, Pass::SphRec, COLL_KEPT_X, 0)
}
