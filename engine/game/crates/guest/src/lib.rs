//! The game's memory and a guest thread's registers, from Rust.
//!
//! This is the one crate of the game side that touches guest memory, and the one place it is `unsafe`. Everything
//! else reads and writes the game through these types:
//!
//! - [`GuestPtr<T>`]: a guest address of a value of type `T`. Each read and write checks the address (not in the
//!   null page, aligned for `T`, inside the guest window) and fails with a [`GuestError`] rather than fault. A
//!   write marks the pages it touched, as the lifted code's own stores do, so the renderer's write watch and the
//!   control bridge's watches see it. A word other threads change at the same time (the game's atomics, the SDK's
//!   sync words) is worked on in place with `GuestPtr`'s atomics (`load_atomic`, `compare_exchange`, `fetch_add`
//!   ...), and a 32-bit one slept on until it changes (`wait`, `wake_one`, `wake_all`).
//! - [`Pod`]: the types a guest address may hold: plain numbers, arrays of them, guest pointers, and `#[repr(C)]`
//!   structs without padding made with [`pod!`].
//! - [`GuestCtx`]: the registers of the guest thread a hook site runs on, borrowed for the length of one call.
//! - [`GameFn`], [`GuestCtx::call`], [`GuestCtx::call_with`] and [`GuestCtx::run`]: calling the game's own functions.
//!
//! Guest memory is shared with the lifted code on every game thread, which does not follow Rust's memory model. So
//! every access is a volatile copy of the bytes, never a reference into the window: what is read is what the memory
//! held at that moment, as the C's `memcpy` read it.
#![allow(unsafe_code)]

mod ctx;
mod mem;
mod pod;
mod ptr;

pub use ctx::{CallError, CallOpts, GameFn, GuestCtx, call_own_thread, call_own_thread_with, own_thread_sp};
pub use host_sys::Ctx;
pub use mem::{read_bytes, read_cstr, write_bytes};
pub use pod::Pod;
pub use ptr::GuestPtr;

/// The guest addresses below this are the null page: never mapped, never read.
pub const NULL_PAGE_END: u64 = 0x10_0000;

/// Why an access to guest memory was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GuestError {
    /// The address is in the null page (below [`NULL_PAGE_END`]): a null pointer, or one a few fields past it.
    #[error("guest address {addr:#x} is in the null page")]
    Null {
        /// The address.
        addr: u64,
    },
    /// The address is not a multiple of the type's alignment.
    #[error("guest address {addr:#x} is not aligned to {align} bytes")]
    Misaligned {
        /// The address.
        addr: u64,
        /// The alignment the type needs.
        align: usize,
    },
    /// Some of the bytes are outside the guest window, or the range wraps.
    #[error("guest range {addr:#x}+{len:#x} is not mapped")]
    Unmapped {
        /// The first byte.
        addr: u64,
        /// How many bytes.
        len: u64,
    },
    /// A text ran past the most bytes the reader allows without its NUL.
    #[error("guest text at {addr:#x} has no end within {max} bytes")]
    Unterminated {
        /// The text's first byte.
        addr: u64,
        /// The most bytes read.
        max: usize,
    },
}

impl GuestError {
    /// A stable number for the error, for logs and the control bridge.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            GuestError::Null { .. } => 1,
            GuestError::Misaligned { .. } => 2,
            GuestError::Unmapped { .. } => 3,
            GuestError::Unterminated { .. } => 4,
        }
    }
}

/// The checks every access makes before it touches memory: the host pointer to `len` bytes at `addr`.
fn checked(addr: u64, len: u64, align: usize) -> Result<core::ptr::NonNull<u8>, GuestError> {
    if addr < NULL_PAGE_END {
        return Err(GuestError::Null { addr });
    }
    if align > 1 && !addr.is_multiple_of(align as u64) {
        return Err(GuestError::Misaligned { addr, align });
    }
    host_sys::mem::range(addr, len).ok_or(GuestError::Unmapped { addr, len })
}
