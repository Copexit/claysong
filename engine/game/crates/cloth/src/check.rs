//! `HOS_NATIVE_CLOTH=check`: the kernel into copies of the memory it writes, then the lifted code for real, then both
//! compared: every byte the call could write, what the hook hands back, and FPSR (for the whole functions and the connection,
//! bend connection and tether loops also the callee-saved registers). The lifted result is the one kept.
//!
//! The copies are in the thread's scratch, 1 MB (any u16 slot of a particle base). A whole function's compare is made at
//! its return, in its hook; a loop's at the loop's way out (its `cloth.*End` site), where the hook's answer waits
//! ([`PENDING`]).

use core::cell::RefCell;

use crate::mem;
use crate::regs::Regs;
use crate::stats::{self, Pass, S};

/// The bytes of the scratch: any u16 slot of a particle base.
pub(crate) const SPAN: u64 = 0x10000 * 16;

thread_local! {
    static SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// A loop pass's answer, waiting at the loop's way out for the lifted loop.
    pub(crate) static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

/// The thread's scratch (made at its first use, [`SPAN`] bytes, never moved until the thread ends).
pub(crate) fn scratch() -> *mut u8 {
    SCRATCH.with_borrow_mut(|s| {
        if s.is_empty() {
            s.resize(SPAN as usize, 0);
        }
        s.as_mut_ptr()
    })
}

/// A region the call writes and its copy.
#[derive(Clone, Copy)]
pub(crate) struct Part {
    /// The guest's bytes (host pointer).
    pub real: *mut u8,
    /// The copy, in the scratch.
    pub buf: *mut u8,
    pub n: usize,
    /// What the bytes are, for a mismatch's words; `None`: particle slots.
    pub what: Option<&'static str>,
}

/// What a kernel wrote into copies, to compare with the guest's after the lifted code.
#[derive(Default)]
pub(crate) struct Copies {
    pub first: Option<Part>,
    pub second: Option<Part>,
    /// The particle slots copied, when only the slots the records name were (a bit a slot).
    pub slots: Option<Box<[u8; 0x10000 / 8]>>,
}

impl Copies {
    /// Copies `n` bytes of guest memory at `real` (`a` its guest address) into the scratch at `at`, as the copy's first
    /// or second region: `false` (not compared) when they cannot be read (a page with no memory behind it now).
    pub fn whole(&mut self, second: bool, a: u64, real: *mut u8, n: u64, at: u64, what: &'static str) -> bool {
        let buf = scratch();
        if at + n > SPAN {
            return false;
        }
        // SAFETY: the scratch is SPAN bytes and [at, at + n) is inside it.
        let dst = unsafe { core::slice::from_raw_parts_mut(buf.add(at as usize), n as usize) };
        if !host_sys::mem::copy_out(a, dst) {
            return false;
        }
        // SAFETY: as above.
        let part = Part { real, buf: unsafe { buf.add(at as usize) }, n: n as usize, what: Some(what) };
        if second {
            self.second = Some(part);
        } else {
            self.first = Some(part);
        }
        true
    }

    /// The particle slots the records name copied from `real` (slot 0's host pointer) through the highest: `false` (not compared) when a region the call reads again every record lies
    /// among them (there the kernel would read what the game had, not what the call wrote). `reads`: (host pointer,
    /// bytes) of those regions.
    ///
    /// # Safety
    ///
    /// `real` is valid for [`SPAN`] bytes.
    pub unsafe fn slots(&mut self, real: *mut u8, reads: &[(*const u8, u64)], recs: &mem::Records<'_>) -> bool {
        let n = 16 * (u64::from(recs.top()) + 1);
        let lo = real as usize;
        if reads.iter().any(|&(p, pn)| mem::overlaps(p as u64, pn, lo as u64, n)) {
            return false;
        }
        let buf = scratch();
        // SAFETY: the scratch is SPAN bytes, n at most SPAN. (Unnamed slots may appear in a diagnostic capture: zeros.)
        unsafe { core::ptr::write_bytes(buf, 0, n as usize) };
        let mut named = Box::new([0u8; 0x10000 / 8]);
        for s in recs.slots() {
            let s = s as usize;
            if named[s / 8] & (1 << (s % 8)) == 0 {
                named[s / 8] |= 1 << (s % 8);
                // SAFETY: slot s is below 0x10000: inside both.
                unsafe { core::ptr::copy_nonoverlapping(real.add(16 * s), buf.add(16 * s), 16) };
            }
        }
        self.first = Some(Part { real, buf, n: n as usize, what: None });
        self.slots = Some(named);
        true
    }

    /// The first difference between the copies and the guest's bytes, in words.
    fn diff(&self) -> Option<String> {
        if let (Some(p), Some(named)) = (&self.first, &self.slots) {
            for slot in 0..p.n / 16 {
                if named[slot / 8] & (1 << (slot % 8)) == 0 {
                    continue;
                }
                // SAFETY: both hold the slot (n bytes each).
                let (a, b) = unsafe { (bytes(p.buf, 16 * slot, 16), bytes(p.real, 16 * slot, 16)) };
                if let Some(i) = (0..16).find(|&i| a[i] != b[i]) {
                    return Some(format!("particle {slot} byte {i}: host {:02x} lifted {:02x}", a[i], b[i]));
                }
            }
            return None;
        }
        for p in [&self.first, &self.second].into_iter().flatten() {
            // SAFETY: both are n bytes.
            let (a, b) = unsafe { (bytes(p.buf, 0, p.n), bytes(p.real, 0, p.n)) };
            if let Some(i) = (0..p.n).find(|&i| a[i] != b[i]) {
                return Some(match p.what {
                    Some(w) => format!("{w} byte {i}: host {:02x} lifted {:02x}", a[i], b[i]),
                    None => format!("particle {} byte {}: host {:02x} lifted {:02x}", i / 16, i % 16, a[i], b[i]),
                });
            }
        }
        None
    }
}

/// `n` bytes at `p + at`.
///
/// # Safety
///
/// `p` is readable for `at + n` bytes, and nothing writes them while the slice lives.
unsafe fn bytes<'a>(p: *const u8, at: usize, n: usize) -> &'a [u8] {
    // SAFETY: the caller's.
    unsafe { core::slice::from_raw_parts(p.add(at), n) }
}

/// A loop pass's answer waiting at the loop's way out.
pub(crate) struct Pending {
    pub k: Pass,
    pub records: u64,
    pub cp: Copies,
    /// The registers as the hook's answer left them.
    pub want: Regs,
}

fn vdiff(r: usize, want: &Regs, got: &Regs) -> String {
    format!("v{r} host {:016x}{:016x} lifted {:016x}{:016x}", want.v[r][1], want.v[r][0], got.v[r][1], got.v[r][0])
}

/// The whole-function pieces: what a caller can see of the registers against the lifted code's: x19-x29, the stack
/// pointer, the low halves of v8-v15 (the callee-saved registers), every bit of the v registers in `keep` (a mask:
/// the values a piece hands back), FPSR. The scratch registers and the flags are dead at the routine's return.
pub(crate) fn seen_diff(want: &Regs, got: &Regs, keep: u32) -> Option<String> {
    for r in (19..32).filter(|&r| r != 30) {
        if want.x[r] != got.x[r] {
            return Some(format!("x{r} host {:#x} lifted {:#x}", want.x[r], got.x[r]));
        }
    }
    for r in 0..32 {
        let all = keep >> r & 1 != 0;
        let callee = (8..16).contains(&r);
        if (all || callee) && (want.v[r][0] != got.v[r][0] || (all && want.v[r][1] != got.v[r][1])) {
            return Some(vdiff(r, want, got));
        }
    }
    fpsr_diff(want, got)
}

/// The loop pieces: what the hook hands back (the x registers in `xs`, every bit of the v registers in `vs`) against
/// the lifted loop's, and FPSR. The rest of the registers and the flags a loop leaves are not read after it.
pub(crate) fn kept_diff(want: &Regs, got: &Regs, xs: u32, vs: u32) -> Option<String> {
    for r in (0..32).filter(|&r| xs >> r & 1 != 0) {
        if want.x[r] != got.x[r] {
            return Some(format!("x{r} host {:#x} lifted {:#x}", want.x[r], got.x[r]));
        }
    }
    for r in (0..32).filter(|&r| vs >> r & 1 != 0) {
        if want.v[r] != got.v[r] {
            return Some(vdiff(r, want, got));
        }
    }
    fpsr_diff(want, got)
}

fn fpsr_diff(want: &Regs, got: &Regs) -> Option<String> {
    (want.fpsr != got.fpsr).then(|| format!("FPSR host {:#x} lifted {:#x}", want.fpsr, got.fpsr))
}

/// A compare: the registers' answer (`d`), then the copies when the registers were equal; counted.
pub(crate) fn compare(k: Pass, d: Option<String>, cp: &Copies, records: u64) {
    let d = d.or_else(|| cp.diff());
    stats::count(k, S::Checked, 1);
    if let Some(what) = d {
        stats::mismatch(k, records, &what);
    }
}

/// How a call the host did not do whole is counted: declined (the lifted code alone is the game's), done in part, or
/// one whose copy could not see what the game sees (those two are not compared).
pub(crate) fn other(k: Pass, a: crate::Answer) {
    match a {
        crate::Answer::Declined => stats::count(k, S::Declined, 1),
        crate::Answer::Part(_) => {
            stats::count(k, S::Part, 1);
            stats::count(k, S::Unchecked, 1);
        }
        _ => stats::count(k, S::Unchecked, 1),
    }
}

/// A loop's way out: the pending answer of pass `k`, what it hands back (`xs`, `vs`) and the memory it wrote, against
/// the lifted loop's (`got`).
pub(crate) fn exit(k: Pass, got: &Regs, xs: u32, vs: u32) {
    let Some(p) = PENDING.with_borrow_mut(|p| if p.as_ref().is_some_and(|p| p.k == k) { p.take() } else { None })
    else {
        return;
    };
    compare(k, kept_diff(&p.want, got, xs, vs), &p.cp, p.records);
    stats::call_done();
}
