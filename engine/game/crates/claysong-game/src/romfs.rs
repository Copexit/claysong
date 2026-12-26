//! The RomFS as the game is served it: the host's file system asks the mods' layers (`content::layers`) before its
//! own index, through `game.h`'s `hos_mods_romfs`, `hos_mods_file` and `hos_mods_dir_extras` (#2411's names, which
//! were `game/mods.c`'s: `host/nn_fs.c` and `host/prompts.c` call them). Also the damaged files' stand-ins
//! (`hos_stand_in_damaged`, `nn_fs.c`'s OpenFile).

use core::ffi::{CStr, c_char, c_int, c_void};
use std::path::Path;

use content::layers::{DirExtra, LAYERS};

/// A path the C handed over, `None` for null or text that is not UTF-8 (no RomFS path is).
///
/// # Safety
///
/// `p` must be null or a NUL-terminated string valid for the call.
unsafe fn arg<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

/// `path` into the caller's buffer, NUL-ended: `false` when it does not fit (or holds a NUL, or on Windows is not
/// Unicode).
///
/// # Safety
///
/// `out` must be writable for `cap` bytes.
unsafe fn put(path: &Path, out: *mut c_char, cap: usize) -> bool {
    // (its own bytes on Unix; on Windows the C reads UTF-8, so a path that is not Unicode is the game's own file, said
    // in the log, never a lossy other path)
    #[cfg(unix)]
    let b = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str());
    #[cfg(not(unix))]
    let Some(b) = path.to_str().map(str::as_bytes) else {
        host_sys::log::info(&format!("mods: {} is not Unicode: the game's own file is served", path.display()));
        return false;
    };
    if out.is_null() || b.len() + 1 > cap || b.contains(&0) {
        return false;
    }
    // SAFETY: the caller's contract: cap bytes, and b.len() + 1 <= cap.
    unsafe {
        core::ptr::copy_nonoverlapping(b.as_ptr(), out.cast::<u8>(), b.len());
        *out.add(b.len()) = 0;
    }
    true
}

/// The host file the mods serve for the RomFS path `rel` (`"UI/x.zs"`: no mount, no leading slash; what the game
/// opens): 1 with it in `out`, 0 the game's own. The top layer's copy, the size table with the button prompts' entries
/// merged in, or for a path no mod has the prompts' and the PC texts' own files; while a title skip waits for it, the
/// title graph changed (`api::title_skip`). Any thread; never blocks on a rebuild. Notes the open, for the reload of
/// the map.
///
/// # Safety
///
/// `rel` must be null or NUL-terminated; `out` writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_mods_romfs(rel: *const c_char, out: *mut c_char, cap: usize) -> c_int {
    // SAFETY: the caller's contract.
    let Some(rel) = (unsafe { arg(rel) }) else { return 0 };
    let served = api::title_skip::served(rel, || LAYERS.resolve(rel)).or_else(|| LAYERS.resolve(rel));
    match served {
        // SAFETY: the caller's contract.
        Some(p) => c_int::from(unsafe { put(&p, out, cap) }),
        None => 0,
    }
}

/// A mod's own file for this exact RomFS path, before the button prompts' replacements (what `host/prompts.c` builds
/// on), without noting an open: 1, or 0.
///
/// # Safety
///
/// As `hos_mods_romfs`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_mods_file(rel: *const c_char, out: *mut c_char, cap: usize) -> c_int {
    // SAFETY: the caller's contract.
    let Some(rel) = (unsafe { arg(rel) }) else { return 0 };
    match LAYERS.file(rel) {
        // SAFETY: the caller's contract.
        Some(p) => c_int::from(unsafe { put(&p, out, cap) }),
        None => 0,
    }
}

/// What the host's folder listing calls for each entry the mods add: `fn(arg, name, is_dir, size)`.
pub type GameDirVisit = Option<unsafe extern "C" fn(arg: *mut c_void, name: *const c_char, is_dir: c_int, size: u64)>;

/// The entries of `extras` that the game's own folder does not list (`game`: its entries' names; a name is the same
/// in any case, as the host's `hos_romfs_case` finds it).
#[must_use]
pub fn not_in_game(extras: Vec<DirExtra>, game: &[String]) -> Vec<DirExtra> {
    extras.into_iter().filter(|e| !game.iter().any(|g| g.eq_ignore_ascii_case(&e.name))).collect()
}

/// Each entry the mods' layers have directly in the RomFS folder `rel`, given to `visit` by the name its mod spells it:
/// every one (`all` 1, a folder only mods have), or only those the game's own folder does not list (`all` 0). How
/// many.
///
/// # Safety
///
/// `rel` null or NUL-terminated; `visit` callable with `arg_ptr` for the call's length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_mods_dir_extras(
    rel: *const c_char,
    all: c_int,
    visit: GameDirVisit,
    arg_ptr: *mut c_void,
) -> c_int {
    // SAFETY: the caller's contract.
    let (Some(rel), Some(visit)) = ((unsafe { arg(rel) }), visit) else { return 0 };
    let mut extras = LAYERS.dir_extras(rel, None);
    if all == 0 && !extras.is_empty() {
        let game: Vec<String> = host_sys::romfs::list(rel).unwrap_or_default().into_iter().map(|e| e.name).collect();
        extras = not_in_game(extras, &game);
    }
    for e in &extras {
        let Ok(name) = std::ffi::CString::new(e.name.as_str()) else { continue };
        // SAFETY: the caller's contract; name lives for the call.
        unsafe { visit(arg_ptr, name.as_ptr(), c_int::from(e.is_dir), e.size) };
    }
    c_int::try_from(extras.len()).unwrap_or(c_int::MAX)
}

// ---- the damaged files (host/nn_fs.c) ----

/// OpenFile's host path for a game file: one of the damaged textures of an incomplete dump becomes its whole stand-in
/// (`game_core::fixes::damaged_files`): 1 with `path` rewritten, 0 left as it is. The calling thread's.
///
/// # Safety
///
/// `guest` null or NUL-terminated; `path` NUL-terminated and writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_stand_in_damaged(guest: *const c_char, path: *mut c_char, cap: usize) -> c_int {
    // SAFETY: the caller's contract.
    let (Some(guest), Some(host)) = (unsafe { arg(guest) }, unsafe { arg(path) }) else { return 0 };
    if cap == 0 {
        return 0;
    }
    match game_core::fixes::damaged_files::stand_in(guest, host, cap - 1) {
        Some(p) if p.len() < cap => {
            // SAFETY: the caller's contract; p fits with its NUL.
            unsafe { crate::options::put_text(&p, path, cap) };
            1
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extra(name: &str) -> DirExtra {
        DirExtra { name: name.into(), is_dir: false, size: 1 }
    }

    #[test]
    fn an_entry_the_games_folder_lists_in_any_case_is_not_added() {
        let got = not_in_game(vec![extra("Model.bfres"), extra("new.zs")], &["model.BFRES".to_owned()]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "new.zs");
    }
}
