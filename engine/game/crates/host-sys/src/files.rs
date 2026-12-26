use std::path::Path;

/// A host file read and decoded whole (a `.zs` file of a mod's layer, with the game's dictionaries), at most
/// `limit` bytes decoded; `None` when it is missing, larger, or not zstd.
#[must_use]
pub fn zs_read(path: &Path, limit: usize) -> Option<Vec<u8>> {
    #[cfg(not(feature = "fake"))]
    {
        let p = crate::c_string(&path.to_string_lossy());
        let mut n = 0usize;
        // SAFETY: a NUL-terminated path and a local; the host returns null or a malloc'd buffer of n bytes.
        let data = unsafe { crate::ffi::hos_zs_read(p.as_ptr(), &raw mut n, limit) };
        if data.is_null() {
            return None;
        }
        // SAFETY: data holds n bytes the host allocated; copied, then freed with the host's free.
        let out = unsafe { core::slice::from_raw_parts(data, n) }.to_vec();
        // SAFETY: data came from the host's allocator and is not used again.
        unsafe { crate::mem::free_host(data.cast()) };
        Some(out)
    }
    #[cfg(feature = "fake")]
    {
        let _ = limit;
        std::fs::read(path).ok()
    }
}

/// The size a host `.zs` file decodes to, as its frame says (4 times its bytes when the frame does not say, its
/// bytes when it is no frame); 0 when there is no such file.
#[must_use]
pub fn zs_content_size(path: &Path) -> u64 {
    #[cfg(not(feature = "fake"))]
    {
        let p = crate::c_string(&path.to_string_lossy());
        // SAFETY: a NUL-terminated path; the host reads the file's head.
        unsafe { crate::ffi::hos_zs_content_size(p.as_ptr()) }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::written(path)
            .map(|b| b.len() as u64)
            .or_else(|| std::fs::metadata(path).ok().map(|m| m.len()))
            .unwrap_or(0)
    }
}

/// `data` written as a zstd frame (raw blocks, which the game's decoder reads without its dictionaries) whole or
/// not at all: `true` when written.
#[must_use]
pub fn zs_write(path: &Path, data: &[u8]) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // (a path that is not Unicode is not written: a lossy one would be another file)
        let Some(text) = path.to_str() else { return false };
        let p = crate::c_string(text);
        // SAFETY: a NUL-terminated path and a slice that outlives the call.
        unsafe { crate::ffi::hos_zs_write(p.as_ptr(), data.as_ptr(), data.len()) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::write_file(path, data);
        true
    }
}

/// The save folder's host path (`/` separators), `None` before the game mounted it.
#[must_use]
pub fn save_root() -> Option<String> {
    #[cfg(not(feature = "fake"))]
    {
        let mut buf = vec![0 as core::ffi::c_char; 4096];
        // SAFETY: buf is writable for its length; the host holds the save folder until hos_fs_save_end.
        if unsafe { crate::ffi::hos_fs_save_root(buf.as_mut_ptr(), buf.len()) } == 0 {
            return None;
        }
        // SAFETY: the host wrote a NUL-terminated path into buf.
        let root = unsafe { core::ffi::CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().replace('\\', "/");
        // SAFETY: pairs the hos_fs_save_root above.
        unsafe { crate::ffi::hos_fs_save_end() };
        Some(root)
    }
    #[cfg(feature = "fake")]
    {
        None
    }
}

/// The part of a host path under the RomFS folder the game is served from (to read with [`crate::romfs`]),
/// `None` when it is not in it.
#[must_use]
pub fn romfs_rel(path: &str) -> Option<String> {
    #[cfg(not(feature = "fake"))]
    {
        let p = crate::c_string(path);
        // SAFETY: a NUL-terminated path; the host returns null or a pointer into it, copied before p is dropped.
        crate::host_str(unsafe { crate::ffi::hos_fs_romfs_rel(p.as_ptr()) })
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_rel(path)
    }
}

/// The host path the game's path (`content:/Tex/...`) is read from, with the mods', the overlay's and the mounted
/// game files' precedence; `None` for a mount the host does not know.
#[must_use]
pub fn resolve_read(guest: &str) -> Option<String> {
    #[cfg(not(feature = "fake"))]
    {
        let g = crate::c_string(guest);
        // (nn_fs.c's HOS_FS_PATH)
        let mut out = [0 as core::ffi::c_char; 1024];
        // SAFETY: a NUL-terminated path and a buffer of out.len() bytes.
        if unsafe { crate::ffi::hos_fs_resolve_read(g.as_ptr(), out.as_mut_ptr(), out.len()) } == 0 {
            return None;
        }
        // SAFETY: the host wrote a NUL-terminated path into out (zeroed, so it ends anyway).
        Some(unsafe { core::ffi::CStr::from_ptr(out.as_ptr()) }.to_string_lossy().into_owned())
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::resolve_read(guest)
    }
}

/// The file written whole and moved over the old one, so a crash never leaves half of it: `true` when written.
#[must_use]
pub fn atomic_write(path: &Path, data: &[u8]) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        let p = crate::c_string(&path.to_string_lossy());
        // SAFETY: a NUL-terminated path and a slice that outlives the call.
        unsafe { crate::ffi::hos_write_whole(p.as_ptr(), data.as_ptr().cast(), data.len()) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::write_file(path, data);
        true
    }
}

/// A change of the trust file (`trust.json`) asked of the builder, for a confined game that
/// cannot write it: `Some(true)` kept, `Some(false)` refused or failed (the builder keeps only a narrowing, a grant
/// taken back), `None` no builder (the game writes the file itself). Waits for the answer, at most 5 s.
#[must_use]
pub fn trust_set(id: &str, key: &str, value: &str) -> Option<bool> {
    #[cfg(not(feature = "fake"))]
    {
        let (i, k, v) = (crate::c_string(id), crate::c_string(key), crate::c_string(value));
        // SAFETY: three NUL-terminated strings that outlive the call.
        match unsafe { crate::ffi::hos_trust_set(i.as_ptr(), k.as_ptr(), v.as_ptr()) } {
            r if r < 0 => None,
            r => Some(r == 1),
        }
    }
    #[cfg(feature = "fake")]
    {
        let _ = (id, key, value);
        None
    }
}
