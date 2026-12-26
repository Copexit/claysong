//! The registers a hook reads and hands back, copied out of the guest thread's context and back into it.
//!
//! A hook works on a copy: in check mode the kernel's answer goes into a copy the lifted code's is compared with, and on
//! the plain path the copy is put back whole (the registers the answer did not write are put back as they were).

use host_sys::ctx::Ctx;

/// A guest thread's registers as a hook sees them.
#[derive(Clone)]
pub(crate) struct Regs {
    /// X0 to X30, then SP.
    pub x: [u64; 32],
    /// Q0 to Q31, the low half first.
    pub v: [[u64; 2]; 32],
    pub fpcr: u64,
    pub fpsr: u64,
    /// N << 3 | Z << 2 | C << 1 | V.
    pub nzcv: u32,
}

impl Regs {
    /// The registers of `c`.
    ///
    /// # Safety
    ///
    /// `c` is the context the lifted code handed the running hook (its registers are this thread's for the call).
    pub unsafe fn load(c: *const Ctx) -> Self {
        // SAFETY: the caller's; each field is read alone (another thread may set the context's `poll`, never these).
        unsafe {
            Self {
                x: (*c).x,
                v: (*c).vreg,
                fpcr: (*c).fpcr,
                fpsr: (*c).fpsr,
                nzcv: u32::from((*c).n) << 3 | u32::from((*c).z) << 2 | u32::from((*c).c) << 1 | u32::from((*c).v),
            }
        }
    }

    /// The X and V registers put back into `c` (the flags and the float registers are never written by a hook).
    ///
    /// # Safety
    ///
    /// As [`Regs::load`].
    pub unsafe fn store(&self, c: *mut Ctx) {
        // SAFETY: the caller's.
        unsafe {
            (*c).x = self.x;
            (*c).vreg = self.v;
        }
    }

    /// The low 32 bits of X register `n`.
    pub fn w(&self, n: usize) -> u32 {
        self.x[n] as u32
    }

    /// Whether the call runs with flush to zero (FPCR.FZ).
    pub fn fz(&self) -> i32 {
        ((self.fpcr >> 24) & 1) as i32
    }

    /// Q register `r` from four 32-bit lanes.
    pub fn set_q(&mut self, r: usize, l: [u32; 4]) {
        self.v[r] = [lo64(l[0], l[1]), lo64(l[2], l[3])];
    }
}

/// Two 32-bit lanes as the 64 bits of a register half, the first the low one.
pub(crate) fn lo64(a: u32, b: u32) -> u64 {
    u64::from(a) | u64::from(b) << 32
}
