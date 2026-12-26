//! The game's side of the builder's file service on Linux, alone, for tests/test_builder_files_linux.py: the game's
//! own client (game/crates/longshot-game/src/builder_connection/slots.rs and files.rs, the same files the game builds) as a
//! static library that exports `game_builder_file_fd`, linked into a test program with host/hos_file_linux.c and the
//! game's `--wrap` flags; and two calls of Rust's std::fs, to see the symlink's wraps reach the standard library's calls.
//! There is no channel to a builder here, so a connection that dropped is not made again.
#![allow(missing_docs)]

#[cfg(target_os = "linux")]
pub use build_core::frame;

/// (no channel: no `reconnect`)
#[cfg(target_os = "linux")]
pub extern "C" fn game_builder_reconnect(_slot: core::ffi::c_int) -> core::ffi::c_longlong {
    -1
}

#[cfg(target_os = "linux")]
#[allow(dead_code, unreachable_pub)]
#[path = "../../../../game/crates/longshot-game/src/builder_connection/files.rs"]
pub mod files;
#[cfg(target_os = "linux")]
#[allow(dead_code, unreachable_pub)]
#[path = "../../../../game/crates/longshot-game/src/builder_connection/slots.rs"]
pub mod slots;

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn path_of(p: *const core::ffi::c_char) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: the caller's NUL-terminated string.
    std::ffi::OsStr::from_bytes(unsafe { core::ffi::CStr::from_ptr(p) }.to_bytes()).into()
}

/// std::fs::read of `path`: its length, or -errno.
///
/// # Safety
///
/// `path` is a NUL-terminated string.
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
#[allow(unsafe_code)]
pub unsafe extern "C" fn files_test_rust_read(path: *const core::ffi::c_char) -> i64 {
    match std::fs::read(path_of(path)) {
        Ok(v) => v.len() as i64,
        Err(e) => -i64::from(e.raw_os_error().unwrap_or(1)),
    }
}

/// In folder `dir` with std::fs: a folder made, a file written in it, renamed out of it, the folder listed (one
/// entry), the file and the folder removed. 0, or the step that failed.
///
/// # Safety
///
/// `dir` is a NUL-terminated string.
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
#[allow(unsafe_code)]
pub unsafe extern "C" fn files_test_rust_ops(dir: *const core::ffi::c_char) -> i32 {
    let d = path_of(dir);
    let sub = d.join("rs");
    let steps: [&dyn Fn() -> std::io::Result<bool>; 6] = [
        &|| std::fs::create_dir(&sub).map(|()| true),
        &|| std::fs::write(sub.join("f"), b"rust").map(|()| true),
        &|| std::fs::rename(sub.join("f"), d.join("rs.bin")).map(|()| true),
        &|| Ok(std::fs::read_dir(&d)?.flatten().any(|e| e.file_name() == "rs.bin")),
        &|| std::fs::remove_file(d.join("rs.bin")).map(|()| true),
        &|| std::fs::remove_dir(&sub).map(|()| true),
    ];
    for (i, s) in steps.iter().enumerate() {
        if !matches!(s(), Ok(true)) {
            return i as i32 + 1;
        }
    }
    0
}
