//! The few host facts the game side keeps beside `host-sys`'s: whether the sandbox confines it, the heap's base, and
//! thin forwards to `host-sys` that its modules name.

use core::ffi::{c_char, c_int};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// `hos_mem_region`'s classes.
pub use host_sys::mem::region;

/// Where the guest heap starts (`HOS_HEAP_BASE`, host/hos.h).
pub const HEAP_BASE: u64 = 0x10_0000_0000;

static CONFINED: AtomicBool = AtomicBool::new(false);

/// Whether the host's sandbox confines the game (the host says so through `game_set_confined`).
#[must_use]
pub fn confined() -> bool {
    CONFINED.load(Ordering::Relaxed)
}

/// The host's sandbox confines the game (1) or not (0): a player's script mod starts only in a confined game, or with
/// `HOS_SANDBOX=0`. Any thread, before or after `game_init`; not confined until it is called.
#[unsafe(no_mangle)]
pub extern "C" fn game_set_confined(on: c_int) {
    CONFINED.store(on != 0, Ordering::Relaxed);
}

static HELD_WHY: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Why a player's script mod is held, as the host's sandbox said it (`game_set_held_why`); empty when it said none.
#[must_use]
pub fn held_why() -> String {
    HELD_WHY.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// Why a player's script mod is held, from the host's sandbox (`hos_sandbox_held_why`): copied, at most 1 KB; NULL or
/// "" for none. Any thread.
///
/// # Safety
/// `why` is NULL or a NUL-terminated string readable for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_set_held_why(why: *const std::ffi::c_char) {
    let text = if why.is_null() {
        String::new()
    } else {
        // SAFETY: the caller's NUL-terminated string, read for the call.
        let s = unsafe { std::ffi::CStr::from_ptr(why) }.to_string_lossy();
        s.chars().take(1024).collect()
    };
    *HELD_WHY.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = text;
}

static SANDBOX_NOTE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The sandbox off or partial, in words, as the host's sandbox said it (`game_set_sandbox_note`); empty when it confined
/// the game whole.
#[must_use]
pub fn sandbox_note() -> String {
    SANDBOX_NOTE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// The sandbox off or partial, from the host's sandbox (`hos_sandbox_note`): copied, at most 1 KB; NULL or "" when it
/// confined the game whole. Any thread.
///
/// # Safety
/// `note` is NULL or a NUL-terminated string readable for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_set_sandbox_note(note: *const std::ffi::c_char) {
    let text = if note.is_null() {
        String::new()
    } else {
        // SAFETY: the caller's NUL-terminated string, read for the call.
        let s = unsafe { std::ffi::CStr::from_ptr(note) }.to_string_lossy();
        s.chars().take(1024).collect()
    };
    *SANDBOX_NOTE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = text;
}

/// A host file read and decoded whole (a `.zs` file of a mod's layer), at most `limit` bytes.
#[must_use]
pub fn zs_read_file(path: &Path, limit: usize) -> Option<Vec<u8>> {
    host_sys::files::zs_read(path, limit)
}

/// The save folder's last part (the user id), `None` before the game mounted its saves (storage's `save_user`).
#[must_use]
pub fn save_user() -> Option<String> {
    host_sys::files::save_root().and_then(|root| last_part(&root))
}

/// A path's last part, its trailing slashes dropped.
#[must_use]
pub fn last_part(path: &str) -> Option<String> {
    let t = path.trim_end_matches('/');
    let last = t.rsplit('/').next().unwrap_or(t);
    (!last.is_empty()).then(|| last.to_owned())
}

/// The class of guest memory `[addr, addr + size)` is wholly in ([`region`]), 0 when not wholly mapped.
#[must_use]
pub fn mem_region(addr: u64, size: u64) -> i32 {
    host_sys::mem::region(addr, size)
}

/// The game's language (`"en-US"` ...), `"en-US"` when the host says none.
#[must_use]
pub fn game_language() -> String {
    host_sys::info::game_language()
}

/// Every movie's totals this session, for the performance summary (`hos_movie_stats`); zeros in tests.
#[must_use]
pub fn movie_stats() -> [i64; 5] {
    host_sys::info::movie_stats()
}

/// `"<release> (source <fingerprint>)"`, the host's static text (`hos_version`), through host-sys: a static stand-in
/// in its fake host, as every host call is in this crate's tests, its integration tests' too.
#[must_use]
pub fn version_text() -> *const c_char {
    host_sys::info::version_c()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_save_folders_last_part_is_the_user() {
        assert_eq!(last_part("C:/game/user/save/0123abcd/").as_deref(), Some("0123abcd"));
        assert_eq!(last_part("abc").as_deref(), Some("abc"));
        assert_eq!(last_part("/"), None);
    }
}
