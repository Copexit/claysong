use std::path::Path;

/// One notice of what changed (the builder's `mods_changed` events, build_driver::mods_watch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// Something under the mods folder changed: its path under it, `/` between names (`""`: the folder itself).
    Root(String),
    /// The list file changed (made, written, moved over, deleted).
    List,
    /// Notices were lost: everything is to be looked at again, once.
    Overflow,
}

#[cfg(not(feature = "fake"))]
fn c_path(p: &Path) -> std::ffi::CString {
    crate::c_string(&p.to_string_lossy())
}

/// A folder's files as one number (each file's path under it, size and time of writing): not `.` names or
/// `node_modules`, and with `entry_top`, not `src` or `test` at the top unless it is `entry_top` (a script mod's:
/// the game loads what is built). At most `limit` files, 12 folders deep, never through a symlink. 0 in the stand-in.
#[must_use]
pub fn hash(dir: &Path, entry_top: Option<&str>, limit: usize) -> u64 {
    #[cfg(not(feature = "fake"))]
    {
        let dir = c_path(dir);
        let top = entry_top.map(crate::c_string);
        let limit = i32::try_from(limit).unwrap_or(i32::MAX);
        // SAFETY: NUL-terminated strings, read during the call only.
        unsafe {
            crate::ffi::mod_watch_hash(dir.as_ptr(), top.as_ref().map_or(core::ptr::null(), |t| t.as_ptr()), limit)
        }
    }
    #[cfg(feature = "fake")]
    {
        let _ = (dir, entry_top, limit);
        0
    }
}

/// A file's size and time of writing as one number, 0 when it is not there (and in the stand-in).
#[must_use]
pub fn file_sig(path: &Path) -> u64 {
    #[cfg(not(feature = "fake"))]
    {
        let path = c_path(path);
        // SAFETY: a NUL-terminated string, read during the call only.
        unsafe { crate::ffi::mod_watch_file_sig(path.as_ptr()) }
    }
    #[cfg(feature = "fake")]
    {
        let _ = path;
        0
    }
}
