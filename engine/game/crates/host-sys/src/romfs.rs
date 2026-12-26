/// One entry of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its name in the folder.
    pub name: String,
    /// Whether it is a folder.
    pub is_dir: bool,
    /// A file's size in bytes.
    pub size: u64,
}

/// Whether the host's index is read.
#[must_use]
pub fn ready() -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads a flag.
        unsafe { crate::ffi::hos_romfs_ready() != 0 }
    }
    #[cfg(feature = "fake")]
    {
        true
    }
}

/// A file's size, `None` when there is none.
#[must_use]
pub fn stat(rel: &str) -> Option<u64> {
    #[cfg(not(feature = "fake"))]
    {
        let r = crate::c_string(rel);
        let mut size = 0u64;
        // SAFETY: a NUL-terminated path and a local.
        // (1 a file; 2 a folder, which has no size)
        (unsafe { crate::ffi::hos_romfs_stat(r.as_ptr(), &raw mut size) } == 1).then_some(size)
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_get(rel).map(|b| b.len() as u64)
    }
}

/// A file read whole, `None` when there is none or it is larger than `limit`.
#[must_use]
pub fn read(rel: &str, limit: usize) -> Option<Vec<u8>> {
    #[cfg(not(feature = "fake"))]
    {
        let r = crate::c_string(rel);
        let mut n = 0usize;
        // SAFETY: a NUL-terminated path and a local; the host returns null or a malloc'd buffer of n bytes.
        let p = unsafe { crate::ffi::hos_romfs_read(r.as_ptr(), &raw mut n, limit) };
        if p.is_null() {
            return None;
        }
        // SAFETY: p holds n bytes the host allocated for us; copied, then freed with the host's free.
        let out = unsafe { core::slice::from_raw_parts(p, n) }.to_vec();
        // SAFETY: p came from the host's allocator and is not used again.
        unsafe { crate::ffi::hos_free(p.cast()) };
        Some(out)
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_get(rel).filter(|b| b.len() <= limit)
    }
}

/// Up to `n` bytes of a file from `offset` (fewer at its end, none past it), `None` when there is none or it
/// could not be read. A file the .nup keeps as a zstd frame gives its decoded bytes.
#[must_use]
pub fn read_at(rel: &str, offset: u64, n: usize) -> Option<Vec<u8>> {
    #[cfg(not(feature = "fake"))]
    {
        let r = crate::c_string(rel);
        // SAFETY: a NUL-terminated path; the host returns null or a file it owns until it is closed.
        let f = unsafe { crate::ffi::hos_romfs_open(r.as_ptr()) };
        if f.is_null() {
            return None;
        }
        let mut out = vec![0u8; n];
        let mut got = 0usize;
        let mut ok = true;
        while got < n {
            // SAFETY: f is open; the buffer has n - got bytes from got.
            let k = unsafe {
                crate::ffi::hos_romfs_file_read(
                    f,
                    offset.saturating_add(got as u64),
                    out[got..].as_mut_ptr().cast(),
                    (n - got) as u64,
                )
            };
            match usize::try_from(k) {
                Ok(0) => break,
                Ok(k) => got += k.min(n - got),
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        // SAFETY: f was opened above and is not used again.
        unsafe { crate::ffi::hos_romfs_file_close(f) };
        out.truncate(got);
        ok.then_some(out)
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_get(rel).map(|b| {
            let from = usize::try_from(offset).unwrap_or(usize::MAX).min(b.len());
            b[from..from + (b.len() - from).min(n)].to_vec()
        })
    }
}

/// The first `n` bytes of a file (fewer when it is shorter), `None` when there is none. A file the .nup keeps as a
/// zstd frame gives its decoded bytes from the frame's first blocks.
#[must_use]
pub fn head(rel: &str, n: usize) -> Option<Vec<u8>> {
    #[cfg(not(feature = "fake"))]
    {
        let r = crate::c_string(rel);
        let mut out = vec![0u8; n];
        // SAFETY: a NUL-terminated path and a buffer of n bytes; size may be null.
        let got = unsafe { crate::ffi::hos_romfs_head(r.as_ptr(), out.as_mut_ptr().cast(), n, core::ptr::null_mut()) };
        let got = usize::try_from(got).ok()?;
        out.truncate(got.min(n));
        Some(out)
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_get(rel).map(|b| b[..b.len().min(n)].to_vec())
    }
}

/// A `.zs` file read and decoded whole (with the game's zstd dictionaries), `None` when there is none, it is not
/// zstd, or it decodes to more than `limit` bytes. The stand-in host's RomFS files are taken as decoded already.
#[must_use]
pub fn read_zs(rel: &str, limit: usize) -> Option<Vec<u8>> {
    read_zs_named(rel, limit, None)
}

/// [`read_zs`], a frame that names no dictionary (its id left out, as some of the game's files are) decoded with
/// the game's dictionary `named` (`bcett.byml.zsdic` for a map file); `None`: such a frame is not read.
#[must_use]
pub fn read_zs_named(rel: &str, limit: usize, named: Option<&str>) -> Option<Vec<u8>> {
    #[cfg(not(feature = "fake"))]
    {
        let r = crate::c_string(rel);
        let dict = named.map(crate::c_string);
        let mut n = 0usize;
        // SAFETY: NUL-terminated strings (or null) and a local; the host returns null or a malloc'd buffer of n
        // bytes.
        let p = unsafe {
            crate::ffi::hos_zs_read_romfs_named(
                r.as_ptr(),
                &raw mut n,
                limit,
                dict.as_ref().map_or(core::ptr::null(), |d| d.as_ptr()),
            )
        };
        if p.is_null() {
            return None;
        }
        // SAFETY: p holds n bytes the host allocated for us; copied, then freed with the host's free.
        let out = unsafe { core::slice::from_raw_parts(p, n) }.to_vec();
        // SAFETY: p came from the host's allocator and is not used again.
        unsafe { crate::ffi::hos_free(p.cast()) };
        Some(out)
    }
    #[cfg(feature = "fake")]
    {
        let _ = named;
        crate::fake::romfs_get(rel).filter(|b| b.len() <= limit)
    }
}

/// The first `want` bytes of a `.zs` file decoded (fewer when it decodes to fewer), as it streams: the rest of the
/// file is never read nor decoded (the texture index reads each texture file's header so). `None` when there is no
/// such file or it is not a frame this reads. The stand-in host's RomFS files are taken as decoded already.
#[must_use]
pub fn zs_head(rel: &str, want: usize) -> Option<Vec<u8>> {
    #[cfg(not(feature = "fake"))]
    {
        struct Take {
            out: Vec<u8>,
            want: usize,
        }
        extern "C" fn piece(arg: *mut core::ffi::c_void, p: *const u8, n: usize) -> core::ffi::c_int {
            // SAFETY: arg is the Take below, alive for the call and not otherwise borrowed while the host runs;
            // p holds n bytes the host decoded.
            let (t, s) = unsafe { (&mut *arg.cast::<Take>(), core::slice::from_raw_parts(p, n)) };
            let k = n.min(t.want - t.out.len());
            t.out.extend_from_slice(&s[..k]);
            core::ffi::c_int::from(t.out.len() < t.want)
        }
        let r = crate::c_string(rel);
        let mut t = Take { out: Vec::with_capacity(want), want };
        if want == 0 {
            return Some(Vec::new());
        }
        // SAFETY: a NUL-terminated path, a callback of the host's type and its argument, alive for the call. The
        // stream returns 0 when the callback stopped it, as it does once `want` bytes came: what came is the head.
        unsafe { crate::ffi::hos_zs_romfs_stream(r.as_ptr(), piece, (&raw mut t).cast()) };
        (!t.out.is_empty()).then_some(t.out)
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_get(rel).map(|b| b[..b.len().min(want)].to_vec())
    }
}

/// A `.zs` file of the RomFS decoded as it streams, each piece handed to `piece` in order (`false` from it stops
/// the stream): `true` when the whole file came and `piece` took every part. The stand-in host's RomFS files are
/// taken as decoded already, in one piece.
pub fn zs_stream(rel: &str, mut piece: impl FnMut(&[u8]) -> bool) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        type Piece<'a> = &'a mut dyn FnMut(&[u8]) -> bool;
        extern "C" fn each(arg: *mut core::ffi::c_void, p: *const u8, n: usize) -> core::ffi::c_int {
            // SAFETY: arg is the Piece below, alive for the call; p holds n bytes the host decoded.
            let (f, s) = unsafe { (&mut *arg.cast::<Piece<'_>>(), core::slice::from_raw_parts(p, n)) };
            core::ffi::c_int::from(f(s))
        }
        let r = crate::c_string(rel);
        let mut f: Piece<'_> = &mut piece;
        // SAFETY: a NUL-terminated path, a callback of the host's type and its argument, alive for the call.
        unsafe { crate::ffi::hos_zs_romfs_stream(r.as_ptr(), each, (&raw mut f).cast()) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_get(rel).is_some_and(|b| piece(&b))
    }
}

/// The size a `.zs` file decodes to, as its frame says; 0 when there is none. The stand-in host's RomFS files are
/// taken as decoded already.
#[must_use]
pub fn zs_content_size(rel: &str) -> u64 {
    #[cfg(not(feature = "fake"))]
    {
        let r = crate::c_string(rel);
        // SAFETY: a NUL-terminated path; the host reads the frame's head.
        unsafe { crate::ffi::hos_zs_romfs_content_size(r.as_ptr()) }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_get(rel).map_or(0, |b| b.len() as u64)
    }
}

/// zstd bytes (a `.zs` file's, read elsewhere: a mod's layer) decoded with the game's dictionaries, a frame that
/// names none with the dictionary `named` (`bcett.byml.zsdic`); `None` when they are not a frame this decodes, its
/// dictionary is not the game's, or they decode to more than `limit` bytes. The stand-in host takes them as
/// decoded already.
#[must_use]
pub fn zs_decode_named(z: &[u8], limit: usize, named: Option<&str>) -> Option<Vec<u8>> {
    #[cfg(not(feature = "fake"))]
    {
        let dict = named.map(crate::c_string);
        let mut n = 0usize;
        // SAFETY: z.len() bytes at z, a NUL-terminated name (or null) and a local; the host returns null or a
        // malloc'd buffer of n bytes.
        let p = unsafe {
            crate::ffi::hos_zs_decode_named(
                z.as_ptr(),
                z.len(),
                &raw mut n,
                limit,
                dict.as_ref().map_or(core::ptr::null(), |d| d.as_ptr()),
            )
        };
        if p.is_null() {
            return None;
        }
        // SAFETY: p holds n bytes the host allocated for us; copied, then freed with the host's free.
        let out = unsafe { core::slice::from_raw_parts(p, n) }.to_vec();
        // SAFETY: p came from the host's allocator and is not used again.
        unsafe { crate::ffi::hos_free(p.cast()) };
        Some(out)
    }
    #[cfg(feature = "fake")]
    {
        let _ = named;
        (z.len() <= limit).then(|| z.to_vec())
    }
}

/// A read of a RomFS file made later, on another thread (a mod's `romfs.load`, off the game's main thread). The
/// host's index serves any thread; the stand-in host keeps its RomFS on the test's own thread, so a fake read
/// takes the file's bytes when it is made, and reads those.
#[derive(Debug)]
pub struct Later {
    #[cfg(not(feature = "fake"))]
    rel: String,
    #[cfg(feature = "fake")]
    bytes: Option<Vec<u8>>,
}

impl Later {
    /// The read of `rel`, to be made later (the thread that makes it calls [`Later::read`] or
    /// [`Later::read_zs`]).
    #[must_use]
    pub fn new(rel: &str) -> Self {
        Self {
            #[cfg(not(feature = "fake"))]
            rel: rel.to_owned(),
            #[cfg(feature = "fake")]
            bytes: crate::fake::romfs_get(rel),
        }
    }

    /// The file whole ([`read`]), on the thread that calls it.
    #[must_use]
    pub fn read(self, limit: usize) -> Option<Vec<u8>> {
        #[cfg(not(feature = "fake"))]
        {
            read(&self.rel, limit)
        }
        #[cfg(feature = "fake")]
        {
            self.bytes.filter(|b| b.len() <= limit)
        }
    }

    /// The `.zs` file decoded whole ([`read_zs_named`]), on the thread that calls it.
    #[must_use]
    pub fn read_zs(self, limit: usize, named: Option<&str>) -> Option<Vec<u8>> {
        #[cfg(not(feature = "fake"))]
        {
            read_zs_named(&self.rel, limit, named)
        }
        #[cfg(feature = "fake")]
        {
            let _ = named;
            self.bytes.filter(|b| b.len() <= limit)
        }
    }
}

/// A path's spelling in the RomFS (a file or a folder), its letters in any case (a mod's path in another case
/// than the game's), `None` when there is none.
#[must_use]
pub fn case(rel: &str) -> Option<String> {
    #[cfg(not(feature = "fake"))]
    {
        let r = crate::c_string(rel);
        let mut out = vec![0 as core::ffi::c_char; 4096];
        // SAFETY: a NUL-terminated path and a buffer of out.len() bytes.
        if unsafe { crate::ffi::hos_romfs_case(r.as_ptr(), out.as_mut_ptr(), out.len()) } == 0 {
            return None;
        }
        // SAFETY: the host wrote a NUL-terminated path into out (zeroed, so it ends anyway).
        Some(unsafe { core::ffi::CStr::from_ptr(out.as_ptr()) }.to_string_lossy().into_owned())
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_get(rel).map(|_| rel.to_owned())
    }
}

/// The entries of a folder, `None` when there is no such folder.
#[must_use]
pub fn list(rel: &str) -> Option<Vec<Entry>> {
    #[cfg(not(feature = "fake"))]
    {
        unsafe extern "C" fn visit(
            arg: *mut core::ffi::c_void,
            name: *const core::ffi::c_char,
            is_dir: i32,
            size: u64,
        ) {
            // SAFETY: arg is the Vec list() passed, alive for the call; name is the host's NUL-terminated
            // string for this call.
            let (out, name) = unsafe { (&mut *arg.cast::<Vec<Entry>>(), core::ffi::CStr::from_ptr(name)) };
            out.push(Entry { name: name.to_string_lossy().into_owned(), is_dir: is_dir != 0, size });
        }
        let r = crate::c_string(rel);
        let mut out: Vec<Entry> = Vec::new();
        // SAFETY: visit only runs during the call, with our Vec.
        // (the count of entries, -1 for no folder: an empty folder is one)
        let found = unsafe { crate::ffi::hos_romfs_list(r.as_ptr(), visit, (&raw mut out).cast()) };
        (found >= 0).then_some(out)
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::romfs_list(rel)
    }
}
