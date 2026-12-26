//! The confined game's files through the builder (docs/dev/reference/sandbox.md, "The files slot"): a file of the
//! sandbox's roots that the system refused the game (Windows' AppContainer, Linux's Landlock) is opened, listed, made,
//! removed or renamed by the builder as the player (build_core::files_windows, build_core::files_linux; their rules
//! build_core::files_rules). Windows: a handle duplicated into this process, host/hos_file_windows.c asking
//! ([`game_builder_file`]); Linux: a descriptor beside the reply, host/hos_file_linux.c asking
//! (`game_builder_file_fd`). Reads and writes on it are the game's own.
//!
//! A request ([`super::slots::FILE`]'s payload, little-endian), exactly [`HEAD`] bytes then the paths: `u8 op`, `u8 0`,
//! `u16 0`, four `u32` the system's own (Windows CreateFileW's access (RENAME: 1 to replace), share, disposition
//! (1..5) and flags; Linux `open`'s flags and mode (MKDIR: 0 and the mode; RENAME: `renameat2`'s flags), then 0, 0),
//! `u16` the path's bytes, `u16` path2's (RENAME's target; 0 otherwise), then the paths (absolute, no NUL; Windows'
//! UTF-8, Linux's bytes). Its reply's data after the result: `u32` the error the game's call sets (Win32's, errno),
//! then on Windows OPEN and LIST a `u64` handle's value, STAT the attributes, three FILETIMEs and the size; on Linux
//! nothing more, an OK OPEN's or LIST's descriptor beside it.
//!
//! One connection for the whole game ([`super::slots::GAME_BUILDER_FILES_SLOT`]), each request and its reply one exchange under its
//! lock (Windows one `TransactNamedPipe`; no allocation: the buffers are the connection's). One that dropped, or that
//! sent a request the builder refused as malformed (it drops that connection), is made again at most once a second.
//! What the builder served and refused is counted ([`counts`]; logged at the start's stages, runtime.rs).

/// The request's head.
pub const HEAD: usize = 24;
/// The most bytes of one path (`HOS_PATH_CAP`).
pub const PATH_BYTES: usize = 4096;
/// The file service's ops (build_core::files_rules::Op): open, a handle (Windows) or a descriptor (Linux).
pub const GAME_FILE_OPEN: u8 = 1;
/// What it is.
pub const GAME_FILE_STAT: u8 = 2;
/// A folder made.
pub const GAME_FILE_MKDIR: u8 = 3;
/// A file deleted, never a folder.
pub const GAME_FILE_DELETE: u8 = 4;
/// An empty folder removed.
pub const GAME_FILE_RMDIR: u8 = 5;
/// A move within the roots (Windows access 1: MOVEFILE_REPLACE_EXISTING; Linux renameat2's flags).
pub const GAME_FILE_RENAME: u8 = 6;
/// A folder opened to list it only.
pub const GAME_FILE_LIST: u8 = 7;
/// The first op.
pub const OP_FIRST: u8 = GAME_FILE_OPEN;
/// The last op (LIST).
pub const OP_LAST: u8 = GAME_FILE_LIST;
/// RENAME, the one op with a second path.
pub const OP_RENAME: u8 = GAME_FILE_RENAME;

/// One request put into `out` (`args` the system's own four): its bytes, `None` when an op is unknown, a path is empty
/// or too long, RENAME has no target (or another op has one), or it does not fit.
#[must_use]
pub fn put_request(out: &mut [u8], op: u8, args: [u32; 4], path: &[u8], path2: &[u8]) -> Option<usize> {
    let (a, b) = (path.len(), path2.len());
    let n = HEAD + a + b;
    if !(OP_FIRST..=OP_LAST).contains(&op) || a == 0 || a > PATH_BYTES || b > PATH_BYTES || n > out.len() {
        return None;
    }
    if (op == OP_RENAME) != (b != 0) || path.contains(&0) || path2.contains(&0) {
        return None;
    }
    out[..HEAD].fill(0);
    out[0] = op;
    for (i, v) in args.iter().enumerate() {
        out[4 + 4 * i..8 + 4 * i].copy_from_slice(&v.to_le_bytes());
    }
    out[20..22].copy_from_slice(&(a as u16).to_le_bytes());
    out[22..24].copy_from_slice(&(b as u16).to_le_bytes());
    out[HEAD..HEAD + a].copy_from_slice(path);
    out[HEAD + a..n].copy_from_slice(path2);
    Some(n)
}

/// Whether `name` matches a FindFirstFileExW `pattern`: `*` any run, `?` one character, by NTFS's ASCII case folding
/// (what the game's own patterns use: `*`, `*.json`).
#[must_use]
pub fn matches(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', _)) => {
            let rest = pattern.iter().position(|&c| c != b'*').map_or(&[][..], |i| &pattern[i..]);
            rest.is_empty() || (0..name.len()).any(|i| matches(rest, &name[i..]))
        }
        Some((&p, rest)) => match name.split_first() {
            Some((&c, more)) if p == b'?' || p.eq_ignore_ascii_case(&c) => matches(rest, more),
            _ => false,
        },
    }
}

/// game/game.h `game_builder_file_match`: [`matches`] of two NUL-terminated strings, 1 or 0. Any thread.
///
/// # Safety
///
/// `pattern` and `name` are each null or a NUL-terminated string.
#[unsafe(no_mangle)]
#[allow(unsafe_code)]
pub unsafe extern "C" fn game_builder_file_match(
    pattern: *const core::ffi::c_char,
    name: *const core::ffi::c_char,
) -> core::ffi::c_int {
    if pattern.is_null() || name.is_null() {
        return 0;
    }
    // SAFETY: the caller's contract.
    let (p, n) = unsafe { (core::ffi::CStr::from_ptr(pattern), core::ffi::CStr::from_ptr(name)) };
    core::ffi::c_int::from(matches(p.to_bytes(), n.to_bytes()))
}

/// What the builder answered OK, and what it refused (not under a root, or not what the root allows).
static SERVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static REFUSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many requests the builder served, and how many it refused, this run.
#[must_use]
pub fn counts() -> (u64, u64) {
    use std::sync::atomic::Ordering;
    (SERVED.load(Ordering::Relaxed), REFUSED.load(Ordering::Relaxed))
}

mod client {
    #[cfg(unix)]
    use super::super::slots::GAME_BUILDER_E_FAILED;
    use super::super::slots::{
        self, Conn, FILE, GAME_BUILDER_E_FRAME, GAME_BUILDER_E_POLICY, GAME_BUILDER_FILES_SLOT, GAME_BUILDER_OK,
    };
    use std::sync::{Mutex, PoisonError};
    use std::time::{Duration, Instant};

    struct Files {
        conn: Conn,
        /// No new connection before this (one dropped a moment ago).
        retry: Option<Instant>,
    }
    static FILES: Mutex<Files> = Mutex::new(Files { conn: Conn::new(), retry: None });

    /// (Re-entrancy: nothing here opens a file, so no call of the file layer comes back in while [`FILES`] is held: the
    /// lock, the clock, the environment (`has_files`), the connection's send, poll and recvmsg, and a `reconnect` over
    /// the channel's socket; a log line is a write to the log already open, never an open.)
    ///
    /// One request, its payload put by `fill` (its bytes, `None` for none sent), and the reply's data after the
    /// result copied into `out`: the result, the data's bytes and (Linux) the descriptor beside it, [`slots::NONE`]
    /// none; -1 no builder or no answer (or data past `out`). Any thread; requests take turns.
    pub fn ask(fill: impl FnOnce(&mut [u8]) -> Option<usize>, out: &mut [u8]) -> (i32, usize, slots::Raw) {
        use std::sync::atomic::Ordering;
        if !slots::has_files() {
            return (-1, 0, slots::NONE);
        }
        let mut f = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let f = &mut *f;
        if !f.conn.is_open() && f.retry.is_none_or(|t| Instant::now() >= t) {
            let made = slots::slot_end(GAME_BUILDER_FILES_SLOT).is_some_and(|raw| {
                f.conn.adopt(raw);
                f.conn.hello(false, 3000).is_some()
            });
            if !made {
                f.conn.close();
                f.retry = Some(Instant::now() + Duration::from_secs(1));
            }
        }
        let Some(n) = fill(f.conn.payload_mut()) else { return (-1, 0, slots::NONE) };
        let (mut r, mut got, mut fd) = (-1, 0, slots::NONE);
        #[cfg(windows)]
        let answer = f.conn.transact(FILE, n).map(|(res, data)| (res, data, slots::NONE));
        #[cfg(unix)]
        let answer = f.conn.ask_fd(FILE, n);
        if let Some((res, data, beside)) = answer {
            if let Some(to) = out.get_mut(..data.len()) {
                to.copy_from_slice(data);
                (r, got, fd) = (res, data.len(), beside);
            } else if beside != slots::NONE {
                close(beside);
            }
        }
        // (no answer, or one that broke the form: the builder drops a connection that sent one, so this one is done)
        if (r < 0 || r == GAME_BUILDER_E_FRAME) && f.conn.is_open() {
            f.conn.close();
            f.retry = Some(Instant::now() + Duration::from_secs(1));
        }
        match r {
            GAME_BUILDER_OK => super::SERVED.fetch_add(1, Ordering::Relaxed),
            GAME_BUILDER_E_POLICY => super::REFUSED.fetch_add(1, Ordering::Relaxed),
            _ => 0,
        };
        (r, got, fd)
    }

    #[cfg(unix)]
    #[allow(unsafe_code)]
    fn close(fd: slots::Raw) {
        // SAFETY: a descriptor that came beside a reply, this process's, closed once.
        unsafe { libc::close(fd) };
    }
    #[cfg(windows)]
    fn close(_: slots::Raw) {}

    /// A NUL-terminated string's bytes, none for null.
    ///
    /// # Safety
    ///
    /// `p` is null or a NUL-terminated string that outlives the result.
    #[allow(unsafe_code)]
    unsafe fn text<'a>(p: *const core::ffi::c_char) -> &'a [u8] {
        // SAFETY: the caller's contract.
        if p.is_null() { &[][..] } else { unsafe { core::ffi::CStr::from_ptr(p) }.to_bytes() }
    }

    /// game/game.h `game_builder_file`: one request ([`super::put_request`]'s), its reply's data after the result in
    /// `out` (`*out_n` bytes): the result, -1 no builder or no answer (or data past `cap`). Any thread.
    ///
    /// # Safety
    ///
    /// `path` is a NUL-terminated string, `path2` null or one; `out` points at `cap` writable bytes (or is null with
    /// `cap` 0); `out_n` points at a writable size_t.
    #[cfg(windows)]
    #[unsafe(no_mangle)]
    #[allow(unsafe_code, clippy::too_many_arguments)]
    pub unsafe extern "C" fn game_builder_file(
        op: core::ffi::c_int,
        access: u32,
        share: u32,
        disp: u32,
        flags: u32,
        path: *const core::ffi::c_char,
        path2: *const core::ffi::c_char,
        out: *mut u8,
        cap: usize,
        out_n: *mut usize,
    ) -> core::ffi::c_int {
        if out_n.is_null() || path.is_null() || (out.is_null() && cap > 0) {
            return -1;
        }
        // SAFETY: the caller's contract: NUL-terminated strings (path2 may be null).
        let (path, path2) = unsafe { (text(path), text(path2)) };
        let out: &mut [u8] = if cap == 0 {
            &mut []
        } else {
            // SAFETY: the caller's contract: cap writable bytes at out.
            unsafe { core::slice::from_raw_parts_mut(out, cap) }
        };
        let op = u8::try_from(op).unwrap_or(0);
        let (r, n, _) = ask(|b| super::put_request(b, op, [access, share, disp, flags], path, path2), out);
        // SAFETY: the caller's contract.
        unsafe { *out_n = n };
        r
    }

    /// game/game.h `game_builder_file_fd` (Linux): one request with `open`'s flags and mode (MKDIR: 0 and the mode;
    /// RENAME: `renameat2`'s flags and 0) on `path` (`path2` RENAME's target, else null): the result, -1 no builder or
    /// no answer; `*err` the errno the game's call sets, `*fd` the descriptor an OK OPEN or LIST gives (close-on-exec;
    /// -1 none: one that came beside any other reply is closed). Any thread.
    ///
    /// # Safety
    ///
    /// `path` is a NUL-terminated string, `path2` null or one; `err` and `fd` point at writable ints.
    #[cfg(unix)]
    #[unsafe(no_mangle)]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn game_builder_file_fd(
        op: core::ffi::c_int,
        flags: u32,
        mode: u32,
        path: *const core::ffi::c_char,
        path2: *const core::ffi::c_char,
        err: *mut core::ffi::c_int,
        fd: *mut core::ffi::c_int,
    ) -> core::ffi::c_int {
        if path.is_null() || err.is_null() || fd.is_null() {
            return -1;
        }
        // SAFETY: the caller's contract: NUL-terminated strings (path2 may be null).
        let (path, path2) = unsafe { (text(path), text(path2)) };
        let op = u8::try_from(op).unwrap_or(0);
        let mut out = [0u8; 8];
        let (r, n, got) = ask(|b| super::put_request(b, op, [flags, mode, 0, 0], path, path2), &mut out);
        let gives = r == GAME_BUILDER_OK && matches!(op, 1 | 7);
        let got = if got != slots::NONE && !gives {
            close(got);
            slots::NONE
        } else {
            got
        };
        // (an OK OPEN or LIST with no descriptor beside it: failed)
        let r = if gives && got == slots::NONE { GAME_BUILDER_E_FAILED } else { r };
        let e = if n >= 4 { i32::from_le_bytes([out[0], out[1], out[2], out[3]]) } else { 0 };
        // SAFETY: the caller's contract.
        unsafe {
            *err = if r == GAME_BUILDER_E_FAILED && e == 0 { libc::EIO } else { e };
            *fd = got;
        }
        r
    }
}
pub use client::ask;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_put_in_the_services_form() {
        let mut b = [0u8; 256];
        let n = put_request(&mut b, OP_RENAME, [1, 0, 0, 0], br"C:\G\cache\a.tmp", br"C:\G\cache\a").unwrap();
        assert_eq!(n, HEAD + 16 + 12);
        assert_eq!(&b[..4], &[6, 0, 0, 0]);
        assert_eq!(&b[4..8], &1u32.to_le_bytes());
        assert_eq!((&b[20..22], &b[22..24]), (&16u16.to_le_bytes()[..], &12u16.to_le_bytes()[..]));
        assert_eq!(&b[HEAD..n], br"C:\G\cache\a.tmpC:\G\cache\a");
        let n = put_request(&mut b, 1, [0x8000_0000, 7, 3, 0x80], br"C:\G\x", b"").unwrap();
        assert_eq!(
            (n, &b[8..12], &b[12..16], &b[16..20]),
            (HEAD + 6, &7u32.to_le_bytes()[..], &3u32.to_le_bytes()[..], &0x80u32.to_le_bytes()[..])
        );
        // (the builder's parse takes what this puts: build_core::files_rules::Req::parse, its own tests)
    }

    #[test]
    fn a_request_no_windows_call_makes_is_not_put() {
        let mut b = vec![0u8; HEAD + 2 * PATH_BYTES + 8];
        assert!(put_request(&mut b, 0, [0, 0, 3, 0], b"C:\\x", b"").is_none(), "op 0");
        assert!(put_request(&mut b, OP_LAST + 1, [0, 0, 3, 0], b"C:\\x", b"").is_none(), "an op past the last");
        assert!(put_request(&mut b, 1, [0, 0, 3, 0], b"", b"").is_none(), "an empty path");
        assert!(put_request(&mut b, 1, [0, 0, 3, 0], b"C:\\x", b"C:\\y").is_none(), "a second path on an open");
        assert!(put_request(&mut b, OP_RENAME, [0, 0, 0, 0], b"C:\\x", b"").is_none(), "a rename with no target");
        assert!(put_request(&mut b, 1, [0, 0, 3, 0], b"C:\\a\0b", b"").is_none(), "a NUL in the path");
        let long = vec![b'a'; PATH_BYTES];
        assert_eq!(put_request(&mut b, 1, [0, 0, 3, 0], &long, b""), Some(HEAD + PATH_BYTES), "4096 bytes");
        let longer = vec![b'a'; PATH_BYTES + 1];
        assert!(put_request(&mut b, 1, [0, 0, 3, 0], &longer, b"").is_none(), "past 4096");
        assert!(put_request(&mut b[..30], 1, [0, 0, 3, 0], b"C:\\G\\xxxx", b"").is_none(), "does not fit");
    }

    #[test]
    fn patterns_match_as_windows_does() {
        assert!(matches(b"*", b"a.json") && matches(b"*.JSON", b"mod.json") && !matches(b"*.json", b"mod.jsonx"));
        assert!(
            matches(b"a?c", b"ABC") && !matches(b"a?c", b"ac") && matches(b"a*b*c", b"axxbyyc") && matches(b"x", b"X")
        );
        assert!(matches(b"**", b"") && !matches(b"", b"a") && matches(b"", b""));
    }
}
