//! The game's side of the builder's file service, alone, for tests/test_builder_files_wine.py: the game's own client
//! (game/crates/longshot-game/src/builder_connection/slots.rs and files.rs, the same files the game builds) as a static
//! library that exports `game_builder_file` and `game_builder_file_match`, linked into a test program with
//! host/hos_file_windows.c. There is no channel to a builder here, so a connection that dropped is not made again.
#![allow(missing_docs)]

#[cfg(windows)]
pub use build_core::frame;

/// (no channel: no `reconnect`)
#[cfg(windows)]
pub extern "C" fn game_builder_reconnect(_slot: core::ffi::c_int) -> core::ffi::c_longlong {
    -1
}

#[cfg(windows)]
#[allow(dead_code, unreachable_pub)]
#[path = "../../../../game/crates/longshot-game/src/builder_connection/files.rs"]
pub mod files;
#[cfg(windows)]
#[allow(dead_code, unreachable_pub)]
#[path = "../../../../game/crates/longshot-game/src/builder_connection/slots.rs"]
pub mod slots;

/// The test's own request: `n` bytes at `payload` sent as they are (a malformed one, which the game's client never
/// puts), the reply's data in `out`: the result, -1 none.
///
/// # Safety
///
/// `payload` points at `n` readable bytes; `out` at `cap` writable ones; `out_n` at a writable size_t.
#[cfg(windows)]
#[unsafe(no_mangle)]
#[allow(unsafe_code)]
pub unsafe extern "C" fn files_test_raw(
    payload: *const u8,
    n: usize,
    out: *mut u8,
    cap: usize,
    out_n: *mut usize,
) -> i32 {
    // SAFETY: the caller's contract.
    let (p, o) = unsafe { (core::slice::from_raw_parts(payload, n), core::slice::from_raw_parts_mut(out, cap)) };
    let (r, got, _) = files::ask(|b| b.get_mut(..n).map(|to| to.copy_from_slice(p)).map(|()| n), o);
    // SAFETY: the caller's contract.
    unsafe { *out_n = got };
    r
}
