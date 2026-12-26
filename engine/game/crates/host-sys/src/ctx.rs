//! A guest thread's registers as the lifted code keeps them: `GuestContext` of `builder/rt/a64.h`, field for field.

use core::ffi::c_void;
use core::mem::{offset_of, size_of};
use core::sync::atomic::AtomicU32;

/// A guest thread's context, `GuestContext` (`Ctx`) of `builder/rt/a64.h`.
///
/// The lifted code passes a `*mut Ctx` to every hook and host function. Its layout is the IR's (the builder's
/// `llvm` crate names the offsets), so it is checked below at compile time; a change there must change this too.
#[repr(C)]
#[derive(Debug)]
pub struct Ctx {
    /// X0 to X30; `x[31]` is SP.
    pub x: [u64; 32],
    /// Written only where a thread stops (a trap, a call to no function).
    pub pc: u64,
    /// The N flag, a byte.
    pub n: u8,
    /// The Z flag, a byte.
    pub z: u8,
    /// The C flag, a byte.
    pub c: u8,
    /// The V flag, a byte.
    pub v: u8,
    /// Whether the thread has stopped.
    pub halted: i32,
    /// Q0 to Q31, two 64-bit halves each (the low half first).
    pub vreg: [[u64; 2]; 32],
    /// The guest's own thread pointer (C++ thread-local storage).
    pub tpidr_el0: u64,
    /// Horizon's thread-local region, set by the OS layer.
    pub tpidrro_el0: u64,
    /// The floating-point control register.
    pub fpcr: u64,
    /// The floating-point status register.
    pub fpsr: u64,
    /// The exclusive monitor's address (LDXR/STXR).
    pub excl_addr: u64,
    /// The exclusive monitor's low value.
    pub excl_lo: u64,
    /// The exclusive monitor's high value.
    pub excl_hi: u64,
    /// The exclusive monitor's access size.
    pub excl_size: u32,
    /// Whether the exclusive monitor holds an address.
    pub excl_valid: i32,
    /// The OS layer's thread object.
    pub thread: *mut c_void,
    /// An interrupt request: a back edge clears it and calls the poll when it is set. Another thread sets it
    /// (host/hos_thread.c, atomically) while this one runs, so it is an atomic here: a `&mut Ctx` held across a hook
    /// would claim it alone (guest's `GuestCtx` holds a pointer instead).
    pub poll: AtomicU32,
    /// Which entry block the next piece of a split function starts at.
    pub piece: u32,
}

// The lifted code's context layout (builder/rt/a64.h's _Static_assert, and builder/crates/llvm's offsets).
const _: () = {
    assert!(offset_of!(Ctx, vreg) == 272);
    assert!(offset_of!(Ctx, fpcr) == 800);
    assert!(offset_of!(Ctx, poll) == 856);
    assert!(offset_of!(Ctx, piece) == 860);
    assert!(size_of::<Ctx>() == 864);
};

impl Ctx {
    /// A context of zeros, for tests and for the stand-in host.
    #[must_use]
    pub fn zeroed() -> Self {
        Self {
            x: [0; 32],
            pc: 0,
            n: 0,
            z: 0,
            c: 0,
            v: 0,
            halted: 0,
            vreg: [[0; 2]; 32],
            tpidr_el0: 0,
            tpidrro_el0: 0,
            fpcr: 0,
            fpsr: 0,
            excl_addr: 0,
            excl_lo: 0,
            excl_hi: 0,
            excl_size: 0,
            excl_valid: 0,
            thread: core::ptr::null_mut(),
            poll: AtomicU32::new(0),
            piece: 0,
        }
    }
}
