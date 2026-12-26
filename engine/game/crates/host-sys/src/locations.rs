/// Every name the build's table has, with its guest address; empty for a build without the table.
#[must_use]
pub fn resolved() -> Vec<(String, u64)> {
    #[cfg(not(feature = "fake"))]
    {
        let mut at: *const u64 = core::ptr::null();
        // SAFETY: the host returns null or a null-terminated array of NUL-terminated names, and sets at to an
        // array of as many addresses; both live for the whole run.
        let names = unsafe { crate::ffi::hos_locations_resolved(&raw mut at) };
        let mut out = Vec::new();
        if names.is_null() || at.is_null() {
            return out;
        }
        for k in 0.. {
            // SAFETY: every index up to the null terminator is in the array; k stops at it.
            let name = unsafe { *names.add(k) };
            if name.is_null() {
                break;
            }
            // SAFETY: a name of the host's (NUL-terminated), and its address at the same index of at.
            let addr = unsafe { *at.add(k) };
            out.push((crate::host_str(name).unwrap_or_default(), addr));
        }
        out
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::locations()
    }
}
