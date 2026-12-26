//! `f_81db9a40`'s block loop: Object Space Deform.
//!
//! At `cloth.skin`, the loop's head, reached at each block (x1 the block's format byte, w10 the block, w9 the blocks,
//! x27 its 16 positions, x11..x14 the record streams of the 1-, 2-, 3- and 4-influence formats, x20 + 0x18 the output's
//! base and stride, x21 + 0x100 the first output number, x25 the bones, v0..v2 the call's parameters;
//! `kernels/cloth_skin.h`). The walk takes the blocks in order while each is one the host does. A format byte above 7
//! is an empty block, skipped; 0..3 are blocks of 4, 3, 2 or 1 bone influences with 8-bit weights, done by the kernel
//! (its 16 slots stored); 4..7, the 16-bit weights, stop the walk, and so do memory and a block whose stores meet
//! anything it reads.
//!
//! What is handed back. Every block done (non-zero answer: the site jumps to the loop's way out): nothing. The rest of
//! the routine reads none of the loop's registers, and the values the last vertex leaves are read neither there nor by
//! its callers (docs/dev/reference/native-cloth/README.md). A stop after some blocks (answer 0: the lifted loop goes on
//! at the first block not done, and the site is asked again at its next block): what the loop carries from one block
//! to the next, and nothing else: the format byte's address and the block number one past the blocks done, the
//! positions past theirs, and the four 8-bit formats' record streams past their records.
//!
//! Declined whole: the gate. In check mode a call is compared only when every block of it is the host's, into a copy
//! of its stores (the lifted loop runs and is kept; the copy and FPSR are compared at the way out).

use core::cell::Cell;

use game_sites::SiteCx;

use crate::check::{self, Copies, PENDING, Pending, SPAN};
use crate::ffi;
use crate::mem::{host, mark, overlaps, span};
use crate::regs::Regs;
use crate::stats::{self, Pass, S};
use crate::{FPSR_IN, Mode, gate_open};

thread_local! {
    /// Check mode: a call not compared: the lifted loop's next blocks are not asked.
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// How a walk runs the blocks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// On: the kernel, its stores marked.
    Native,
    /// Check's first walk: no kernel, what the call would do (its bounds).
    Bounds,
    /// Check's second walk: the kernel into the copy at `buf`, which stands for the guest's `base`.
    Copy { buf: *mut u8, base: u64 },
}

/// The walk's state.
struct Run {
    /// The format byte of the next block.
    at: u64,
    /// Its number.
    block: u32,
    /// Its positions.
    pos: u64,
    /// The record stream of the n-influence format, n = 1..4.
    stream: [u64; 5],
    /// Blocks walked (done), of them the kernel's.
    blocks: u64,
    native: u64,
    p: ffi::SkinParams,
    /// Check mode: the stores, `[olo, ohi)`.
    olo: u64,
    ohi: u64,
    /// Check mode: the reads: 0..3 the streams of 1..4 influences, 4 positions, 5 bones, 6 format bytes, 7 fields.
    rlo: [u64; 8],
    rhi: [u64; 8],
}

impl Run {
    fn start(r: &Regs) -> Self {
        let v0 = r.v[0][0];
        Self {
            at: r.x[1],
            block: r.w(10),
            pos: r.x[27],
            stream: [0, r.x[11], r.x[12], r.x[13], r.x[14]],
            blocks: 0,
            native: 0,
            p: ffi::SkinParams {
                pos_low: core::array::from_fn(|q| (v0 >> (16 * q)) as u16),
                weight_scale: [r.v[1][0] as u32, (r.v[1][0] >> 32) as u32, r.v[1][1] as u32, (r.v[1][1] >> 32) as u32],
                fourth_weight: (r.v[2][1] >> 32) as u32,
                fz: r.fz(),
                fpsr_in: FPSR_IN,
            },
            olo: u64::MAX,
            ohi: 0,
            rlo: [u64::MAX; 8],
            rhi: [0; 8],
        }
    }

    fn read(&mut self, i: usize, a: u64, n: u64) {
        self.rlo[i] = self.rlo[i].min(a);
        self.rhi[i] = self.rhi[i].max(a.wrapping_add(n));
    }

    /// The blocks from the walk's state on, to the first block not done (`Err`: its reason) or to the loop's end
    /// (`Ok`).
    fn walk(&mut self, r: &Regs, how: Walk) -> Result<(), &'static str> {
        let blocks = r.w(9);
        let desc = r.x[20].wrapping_add(0x18);
        let fields = r.x[21].wrapping_add(0x100);
        let bone0 = r.x[25];
        loop {
            let f = span(self.at, 1).ok_or("memory: the block's format byte")?.ld8(0);
            if how == Walk::Bounds {
                // (every block's format byte: an empty block's too)
                self.read(6, self.at, 1);
            }
            if (4..=7).contains(&f) {
                return Err("a block of 16-bit weights");
            }
            if f < 4 {
                // (the bone influences of a vertex)
                let n = 4 - f;
                let sg = self.stream[n as usize];
                let readable = ffi::skin_readable(n);
                let (rec, pos, dp, fl) = (span(sg, readable), host(self.pos, 0x80), span(desc, 0x10), span(fields, 4));
                let (Some(rec), Some(pos), Some(dp), Some(fl)) = (rec, pos, dp, fl) else {
                    return Err(if rec.is_none() {
                        "memory: the block's record"
                    } else if pos.is_none() {
                        "memory: the positions"
                    } else {
                        "memory: the operator's fields"
                    });
                };
                let (first, stride, obase) = (fl.ld32(0), dp.ld8(0xc), dp.ld64(0));
                let (mut blo, mut bhi, mut olo, mut ohi) = (0xffff, 0, u32::MAX, 0);
                // (the record resolved for its readable bytes: its output numbers (16 u16) and bone indices (16 n u16
                // from +0x20))
                for k in rec.u16s(0x20, 16 * n as usize, 2) {
                    (blo, bhi) = (blo.min(k), bhi.max(k));
                }
                for v in rec.u16s(0, 16, 2) {
                    let o = first.wrapping_add(v).wrapping_mul(stride);
                    (olo, ohi) = (olo.min(o), ohi.max(o));
                }
                let (bg, bn) = (bone0.wrapping_add(64 * u64::from(blo)), 64 * u64::from(bhi - blo + 1));
                let (og, on) = (obase.wrapping_add(u64::from(olo)), u64::from(ohi - olo) + 16);
                let (bones, out) = (host(bg, bn), host(og, on));
                let (Some(bones), Some(out)) = (bones, out) else {
                    return Err(if bones.is_none() { "memory: the bones" } else { "memory: the output" });
                };
                // (what the block reads, and what the hook reads for every block: no store of the block may reach it)
                let reads = [(sg, readable), (self.pos, 0x80), (bg, bn), (desc, 0x10), (fields, 4), (self.at, 1)];
                if reads.iter().any(|&(a, an)| overlaps(og, on, a, an)) {
                    return Err("overlap: the block's stores reach what it reads");
                }
                if how == Walk::Bounds {
                    self.olo = self.olo.min(og);
                    self.ohi = self.ohi.max(og.wrapping_add(on));
                    self.read(n as usize - 1, sg, readable);
                    self.read(4, self.pos, 0x80);
                    self.read(5, bg, bn);
                    self.read(7, desc, 0x10);
                    self.read(7, fields, 4);
                } else {
                    let dst = match how {
                        // SAFETY: the copy holds every store of the call, from its lowest (base).
                        Walk::Copy { buf, base } => unsafe { buf.add((og - base) as usize) },
                        _ => out,
                    };
                    let b = ffi::SkinBlock {
                        influences: n as i32,
                        positions: pos,
                        record: rec.ptr(),
                        bones,
                        bone_base: blo,
                        out: dst,
                        out_base: olo,
                        first,
                        stride,
                    };
                    let mut last: ffi::SkinLast = [0; 100];
                    // SAFETY: every range resolved above. (Its flags: none are put into FPSR.)
                    let _ = unsafe { ffi::cloth_skin_81db9a40(&self.p, &b, &mut last) };
                    if how == Walk::Native {
                        mark(og, on);
                    }
                }
                self.stream[n as usize] = sg.wrapping_add(ffi::skin_record(n));
                self.pos = self.pos.wrapping_add(0x80);
                self.native += 1;
            }
            self.at = self.at.wrapping_add(1);
            self.block = self.block.wrapping_add(1);
            self.blocks += 1;
            if self.block == blocks {
                return Ok(());
            }
        }
    }
}

/// `cloth.skin` (a jump to the loop's way out, at the loop's head, reached at each block): non-zero, every block done;
/// 0, the lifted loop goes on from the first block not done.
pub(crate) fn on_skin(cx: &mut SiteCx<'_, '_>) -> i32 {
    let mode = crate::mode_at_call();
    if mode == Mode::Off {
        return 0;
    }
    let c = crate::ctx(cx);
    let mut r = crate::regs(c);
    if mode == Mode::Check {
        // (the lifted loop's next blocks of a call being compared, or of one not compared)
        if QUIET.get() || PENDING.with_borrow(|p| p.as_ref().is_some_and(|p| p.k == Pass::Skin)) {
            return 0;
        }
        stats::count(Pass::Skin, S::Calls, 1);
        if !gate_open(&r) {
            stats::count(Pass::Skin, S::Gate, 1);
            stats::count(Pass::Skin, S::Declined, 1);
            stats::call_done();
            return 0;
        }
        let mut run = Run::start(&r);
        let whole = run.walk(&r, Walk::Bounds).is_ok();
        if !whole {
            stats::count(Pass::Skin, if run.blocks != 0 { S::Part } else { S::Declined }, 1);
        }
        let mut ok = whole;
        let mut cp = Copies::default();
        if ok && run.native != 0 {
            // (the copy of what the call stores: none of it read by the call)
            let (lo, n) = (run.olo, run.ohi - run.olo);
            ok = !(0..8).any(|i| run.rlo[i] < run.rhi[i] && overlaps(lo, n, run.rlo[i], run.rhi[i] - run.rlo[i]))
                && n <= SPAN
                && host(lo, n).is_some_and(|real| cp.whole(false, lo, real, n, 0, "the vertices"));
        }
        if !ok {
            // (declined at its first block: the lifted code alone; else a call not compared)
            if run.blocks != 0 {
                stats::count(Pass::Skin, S::Unchecked, 1);
            }
            QUIET.set(true);
            stats::call_done();
            return 0;
        }
        let base = run.olo;
        let mut run = Run::start(&r);
        let _ = run.walk(&r, Walk::Copy { buf: check::scratch(), base });
        stats::count(Pass::Skin, S::All, 1);
        stats::count(Pass::Skin, S::RecNative, run.native);
        // (nothing handed back: the copy and FPSR are compared)
        PENDING.set(Some(Pending { k: Pass::Skin, records: run.blocks, cp, want: r }));
        return 0;
    }
    stats::count(Pass::Skin, S::Calls, 1);
    if !gate_open(&r) {
        stats::count(Pass::Skin, S::Gate, 1);
        stats::count(Pass::Skin, S::Declined, 1);
        stats::call_done();
        return 0;
    }
    let mut run = Run::start(&r);
    let whole = run.walk(&r, Walk::Native).is_ok();
    if !whole && run.blocks != 0 {
        // (the loop's state at the first block not done)
        r.x[1] = run.at;
        r.x[10] = u64::from(run.block);
        r.x[27] = run.pos;
        r.x[11..15].copy_from_slice(&run.stream[1..]);
        crate::put(c, &r);
    }
    stats::count(
        Pass::Skin,
        if whole {
            S::All
        } else if run.blocks != 0 {
            S::Part
        } else {
            S::Declined
        },
        1,
    );
    stats::count(Pass::Skin, S::RecNative, run.native);
    if !whole {
        stats::count(Pass::Skin, S::RecLifted, 1);
    }
    // (HOS_CLOTH_DECLINES does not take this pass)
    crate::declines::forget();
    stats::call_done();
    i32::from(whole)
}

/// `cloth.skinEnd` (check mode only), the loop's way out: the compare, and the next call asked again.
pub(crate) fn on_skin_end(cx: &mut SiteCx<'_, '_>) -> i32 {
    QUIET.set(false);
    crate::loops::exit_kept(cx, Pass::Skin, 0, 0)
}
