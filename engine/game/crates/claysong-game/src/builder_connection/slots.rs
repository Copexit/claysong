//! The builder's connections beside the game's channel (docs/dev/reference/sandbox.md, "What the builder does for the
//! game"): the slots the builder serves the confined game on, each its own connection made before the game started.
//!
//! - [`GAME_BUILDER_PADS_SLOT`] (both systems): the pads, a bounded snapshot each poll ([`super::pads`]);
//! - [`GAME_BUILDER_FILES_SLOT`] (both systems): a file of the sandbox's roots opened as the player ([`super::files`]).
//!
//! Windows: message-mode pipe pairs the builder made (build_core::sandbox_windows), their game ends in
//! [`PIPES_ENV`] (`"<pads>,<files>"`, each `0x<hex>`). Linux: SOCK_SEQPACKET sockets, the pads' in
//! [`PADS_FD_ENV`], the files' in [`FILES_FD_ENV`] (build_core::sandbox_linux; the files' only when the builder serves
//! the player's folders). A connection that dropped is made again by the builder's `reconnect` (at most 64 a slot a
//! run, the builder's limit; its callers ask at most once a second).
//!
//! A message is one frame of the channel's format ([`frame`]: an 8-byte header, at most [`frame::PAYLOAD_MAX`] bytes),
//! one datagram (Linux) or one pipe message (Windows). A reply's payload starts with an i32 result ([`result`]), then
//! what the request asked for. Nothing travels beside these messages but a file's descriptor beside the files' reply
//! that gives one (Linux, [`Conn::ask_fd`]): any other fd that came with one is closed and the reply refused.
//!
//! Plain std (and libc on Linux): the Wine test's client (build-core's example `files_client_wine`) builds this same
//! file. Its buffers are a [`Conn`]'s own, so a request allocates nothing.

use super::frame;

/// The connections' protocol version (the greeting's).
pub const VERSION: u32 = 1;
/// The greeting: `u32 version` (then, on the pads' connection, `u32` [`PADS`]) -> `u32 version`, `u32` what the
/// builder serves (`1 << type` for each).
pub const HELLO: u16 = 1;
/// The pads' snapshot and commands ([`super::pads`]).
pub const PADS: u16 = 12;
/// A file request ([`super::files`]).
pub const FILE: u16 = 13;
/// A Switch 2 Pro Controller NFC reader's command, on the pads' connection ([`super::pads`]
/// `game_builder_switch2`; build_core::switch2).
pub const SWITCH2: u16 = frame::SWITCH2;
/// A pad's output beyond the poll's motors, on the pads' connection ([`super::pads`]; build_core::pads `Out`).
pub const PAD_OUT: u16 = frame::PAD_OUT;

/// A reply's result (build_core::files_rules::result): done.
pub const GAME_BUILDER_OK: i32 = 0;
/// The request broke the form: the builder drops the connection.
pub const GAME_BUILDER_E_FRAME: i32 = 1;
/// Not allowed.
pub const GAME_BUILDER_E_POLICY: i32 = 2;
/// Nothing there.
pub const GAME_BUILDER_E_NONE: i32 = 3;
/// A limit reached (the files' rate): ask again a little later.
pub const GAME_BUILDER_E_BUSY: i32 = 4;
/// Tried, and it failed.
pub const GAME_BUILDER_E_FAILED: i32 = 5;

/// The slots, in [`PIPES_ENV`]'s order (build_core::sandbox_windows; the channel's `reconnect` names them `pads` and
/// `files`): the pads'.
pub const GAME_BUILDER_PADS_SLOT: usize = 0;
/// The files' slot.
pub const GAME_BUILDER_FILES_SLOT: usize = 1;
/// How many.
pub const SLOTS: usize = 2;
/// (Windows) The game ends of the builder's pipes.
pub const PIPES_ENV: &str = "CLAYSONG_BUILDER_PIPES";
/// (Linux) The game end of the pads' socket pair.
pub const PADS_FD_ENV: &str = "CLAYSONG_PADS_FD";
/// (Linux) The game end of the files' socket pair.
pub const FILES_FD_ENV: &str = "CLAYSONG_FILES_FD";
/// (Linux) How long a file request waits for the builder's answer.
pub const FILE_WAIT_MS: u32 = 10_000;

/// A connection's end: Linux an fd, Windows a handle's value; [`NONE`] none.
#[cfg(unix)]
pub type Raw = i32;
/// A connection's end: Linux an fd, Windows a handle's value; [`NONE`] none.
#[cfg(not(unix))]
pub type Raw = isize;
/// No end.
pub const NONE: Raw = -1;

/// One connection and its two buffers (a frame out, a reply in).
pub struct Conn {
    raw: Raw,
    out: [u8; frame::HEADER + frame::PAYLOAD_MAX],
    back: [u8; frame::RECV_CAP],
}

impl Default for Conn {
    fn default() -> Self {
        Self::new()
    }
}

impl Conn {
    /// No connection yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { raw: NONE, out: [0; frame::HEADER + frame::PAYLOAD_MAX], back: [0; frame::RECV_CAP] }
    }

    /// Whether it holds an end.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.raw != NONE
    }

    /// `raw` held from now on (the one before closed).
    pub fn adopt(&mut self, raw: Raw) {
        self.close();
        self.raw = raw;
    }

    /// The end closed (the builder sees the connection drop).
    pub fn close(&mut self) {
        let raw = std::mem::replace(&mut self.raw, NONE);
        if raw != NONE {
            os::close(raw);
        }
    }

    /// Where a request's payload goes before [`Conn::ask`] or [`Conn::transact`] sends it.
    pub fn payload_mut(&mut self) -> &mut [u8] {
        &mut self.out[frame::HEADER..]
    }

    /// The frame of type `ty` whose `n` payload bytes are in place: its length, `None` over the limit.
    fn seal(&mut self, ty: u16, n: usize) -> Option<usize> {
        let h = frame::put_header(ty, 0, n)?;
        self.out[..frame::HEADER].copy_from_slice(&h);
        Some(frame::HEADER + n)
    }

    /// The reply of `got` bytes in `back` to a request of type `ty`: its result and data.
    fn reply(&self, ty: u16, got: usize, truncated: bool) -> Option<(i32, &[u8])> {
        let f = frame::parse(&self.back[..got], truncated, true).ok()?;
        if f.ty != ty | frame::REPLY || f.payload.len() < 4 {
            return None;
        }
        let r = i32::from_le_bytes([f.payload[0], f.payload[1], f.payload[2], f.payload[3]]);
        Some((r, &f.payload[4..]))
    }

    /// The request of type `ty` whose `n` payload bytes are in place sent, and its reply within `timeout_ms`: its
    /// result and data. `None`: no connection, no answer or one that broke the form (the caller closes it: a reply
    /// that did not come in time leaves it out of step).
    pub fn ask(&mut self, ty: u16, n: usize, timeout_ms: u32) -> Option<(i32, &[u8])> {
        if !self.is_open() {
            return None;
        }
        let len = self.seal(ty, n)?;
        let (got, truncated) = os::exchange(self.raw, &self.out[..len], &mut self.back, timeout_ms, None)?;
        self.reply(ty, got, truncated)
    }

    /// (Linux) [`Conn::ask`] whose reply may carry one descriptor beside it (the files': an OK OPEN's or LIST's),
    /// waiting at most [`FILE_WAIT_MS`] (the builder answers a file request at once, a slow disk's open taking a
    /// moment; one past it leaves the connection out of step, and the caller drops it): the result, the data and the
    /// descriptor (close-on-exec), [`NONE`] when none came. More than one closes them all and refuses the reply.
    #[cfg(unix)]
    pub fn ask_fd(&mut self, ty: u16, n: usize) -> Option<(i32, &[u8], Raw)> {
        if !self.is_open() {
            return None;
        }
        let len = self.seal(ty, n)?;
        let mut fd = NONE;
        let got = os::exchange(self.raw, &self.out[..len], &mut self.back, FILE_WAIT_MS, Some(&mut fd));
        let reply = got.and_then(|(got, truncated)| self.reply(ty, got, truncated));
        match reply {
            Some((r, d)) => Some((r, d, fd)),
            None => {
                if fd != NONE {
                    os::close(fd);
                }
                None
            }
        }
    }

    /// [`Conn::ask`] with `payload` copied in place first.
    pub fn ask_with(&mut self, ty: u16, payload: &[u8], timeout_ms: u32) -> Option<(i32, &[u8])> {
        self.payload_mut().get_mut(..payload.len())?.copy_from_slice(payload);
        self.ask(ty, payload.len(), timeout_ms)
    }

    /// (Windows) [`Conn::ask`] as one `TransactNamedPipe`, which waits for the answer with no polling and no timeout:
    /// the builder answers a file request at once, and a game's start makes many; the pads' poll, once per input tick,
    /// uses it too (pads.rs). [`Conn::ask`]'s timed wait is for the greeting alone there.
    #[cfg(windows)]
    pub fn transact(&mut self, ty: u16, n: usize) -> Option<(i32, &[u8])> {
        if !self.is_open() {
            return None;
        }
        let len = self.seal(ty, n)?;
        let got = os::transact(self.raw, &self.out[..len], &mut self.back)?;
        self.reply(ty, got, false)
    }

    /// The greeting said (`pads`: on the pads' connection, which names [`PADS`]): what the builder serves, `None`
    /// when it did not answer with this version.
    pub fn hello(&mut self, pads: bool, timeout_ms: u32) -> Option<u32> {
        let mut v = [0u8; 8];
        v[..4].copy_from_slice(&VERSION.to_le_bytes());
        v[4..].copy_from_slice(&u32::from(PADS).to_le_bytes());
        let (r, d) = self.ask_with(HELLO, &v[..if pads { 8 } else { 4 }], timeout_ms)?;
        if r != GAME_BUILDER_OK || d.len() < 4 || d[..4] != VERSION.to_le_bytes() {
            return None;
        }
        Some(if d.len() >= 8 { u32::from_le_bytes([d[4], d[5], d[6], d[7]]) } else { 0 })
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.close();
    }
}

/// A handle's value as [`PIPES_ENV`] writes it (`0x<hex>`, at most 8 digits: Windows' handles fit in 32 bits; never
/// 0, its two low bits 0: host/sandbox_win_plan.h `sbxw_handle_parse`).
#[must_use]
pub fn handle_parse(s: &str) -> Option<u64> {
    let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    if hex.is_empty() || hex.len() > 8 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u64::from_str_radix(hex, 16).ok()?;
    (v != 0 && v & 3 == 0).then_some(v)
}

/// Slot `slot`'s handle in [`PIPES_ENV`]'s text.
#[must_use]
pub fn pipes_slot(list: &str, slot: usize) -> Option<u64> {
    handle_parse(list.split(',').nth(slot)?)
}

/// Whether the builder listed its pipes for this run (Windows; Linux: never). Read once.
#[must_use]
pub fn has_pipes() -> bool {
    pipes().is_some()
}

/// Whether the builder serves this run's files ([`GAME_BUILDER_FILES_SLOT`]): Windows the files' pipe listed (an unconfined game
/// is given the pads' alone), Linux [`FILES_FD_ENV`] set. Read once (any thread).
#[must_use]
pub fn has_files() -> bool {
    static F: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *F.get_or_init(|| {
        if cfg!(windows) {
            pipes().is_some_and(|l| pipes_slot(l, GAME_BUILDER_FILES_SLOT).is_some())
        } else {
            std::env::var_os(FILES_FD_ENV).is_some()
        }
    })
}

/// [`PIPES_ENV`] as the start saw it, read once (any thread).
fn pipes() -> Option<&'static str> {
    static P: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    P.get_or_init(|| if cfg!(windows) { std::env::var(PIPES_ENV).ok() } else { None }).as_deref()
}

/// The game end of `slot`'s connection: the first time, the one the builder gave at the start (Windows its pipe in
/// [`PIPES_ENV`], Linux the pads' socket in [`PADS_FD_ENV`], the files' in [`FILES_FD_ENV`]); after, a new one from the builder's `reconnect` (the
/// connection dropped: the builder made a new pair and gave this process its end). Made private to this process
/// (close-on-exec, not inherited) and, on Windows, read a message at a time. `None` when there is none.
pub fn slot_end(slot: usize) -> Option<Raw> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static TAKEN: [AtomicBool; SLOTS] = [const { AtomicBool::new(false) }; SLOTS];
    let taken = TAKEN.get(slot)?.swap(true, Ordering::AcqRel);
    let raw = if taken {
        let h = super::game_builder_reconnect(core::ffi::c_int::try_from(slot).ok()?);
        os::from_reconnect(h)?
    } else {
        os::first_end(slot)?
    };
    os::private(raw).then_some(raw)
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod os {
    use super::{FILES_FD_ENV, GAME_BUILDER_FILES_SLOT, GAME_BUILDER_PADS_SLOT, NONE, PADS_FD_ENV, Raw};

    pub(super) fn close(raw: Raw) {
        // SAFETY: an fd this connection owned, closed once.
        unsafe { libc::close(raw) };
    }

    /// The pads' or the files' socket the builder passed . The pads' variable is taken out of
    /// the environment so nothing this game starts is told it; the files' is left (its first request may come from
    /// any thread, while another reads the environment: a removal then is not safe), its end private all the same.
    pub(super) fn first_end(slot: usize) -> Option<Raw> {
        let v = match slot {
            GAME_BUILDER_PADS_SLOT => {
                let v = std::env::var(PADS_FD_ENV).ok();
                // SAFETY: read and removed once, at the pads' first poll; nothing else reads or writes this variable.
                unsafe { std::env::remove_var(PADS_FD_ENV) };
                v
            }
            GAME_BUILDER_FILES_SLOT => std::env::var(FILES_FD_ENV).ok(),
            _ => return None,
        };
        let n: i64 = v?.parse().ok()?;
        (n > 2 && n < 1 << 20).then_some(n as Raw)
    }

    pub(super) fn from_reconnect(h: i64) -> Option<Raw> {
        (0..1 << 20).contains(&h).then_some(h as Raw)
    }

    /// Close-on-exec: 1.
    pub(super) fn private(raw: Raw) -> bool {
        // SAFETY: a plain fcntl on an fd this process holds.
        unsafe { libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC) == 0 }
    }

    /// `frame` sent as one datagram, then the reply (within `timeout_ms`; `u32::MAX` no limit) into `back`: its bytes
    /// and whether it was cut. `None`: the peer gone, no answer in time, or an fd beside the reply (closed) where
    /// `keep` takes none. With `keep`, one fd alone beside it is put there (the caller's to close; any more: all
    /// closed, `None`).
    pub(super) fn exchange(
        raw: Raw,
        frame: &[u8],
        back: &mut [u8],
        timeout_ms: u32,
        mut keep: Option<&mut Raw>,
    ) -> Option<(usize, bool)> {
        loop {
            // SAFETY: frame is readable for its length.
            let w = unsafe { libc::send(raw, frame.as_ptr().cast(), frame.len(), libc::MSG_NOSIGNAL) };
            if w < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            if usize::try_from(w).ok()? != frame.len() {
                return None;
            }
            break;
        }
        let mut p = libc::pollfd { fd: raw, events: libc::POLLIN, revents: 0 };
        let timeout = if timeout_ms == u32::MAX { -1 } else { i32::try_from(timeout_ms).unwrap_or(i32::MAX) };
        loop {
            // SAFETY: one pollfd.
            let r = unsafe { libc::poll(&raw mut p, 1, timeout) };
            if r < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            if r <= 0 {
                return None;
            }
            break;
        }
        let mut iov = libc::iovec { iov_base: back.as_mut_ptr().cast(), iov_len: back.len() };
        let mut ctl = [0u64; 8];
        // SAFETY: a zeroed msghdr is a valid empty one; its pointers outlive the call; the control messages are walked
        // with the kernel's macros inside what recvmsg wrote, and each fd in them is closed once.
        unsafe {
            let mut m: libc::msghdr = std::mem::zeroed();
            m.msg_iov = &raw mut iov;
            m.msg_iovlen = 1;
            m.msg_control = ctl.as_mut_ptr().cast();
            m.msg_controllen = std::mem::size_of_val(&ctl) as _;
            let n = libc::recvmsg(raw, &raw mut m, libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT);
            let mut fds = 0;
            let mut c = libc::CMSG_FIRSTHDR(&raw const m);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(c).cast::<libc::c_int>();
                    let k = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / std::mem::size_of::<libc::c_int>();
                    for i in 0..k {
                        let fd = std::ptr::read_unaligned(data.add(i));
                        match keep.as_deref_mut() {
                            Some(slot) if fds == 0 => *slot = fd,
                            _ => {
                                libc::close(fd);
                            }
                        }
                        fds += 1;
                    }
                }
                c = libc::CMSG_NXTHDR(&raw const m, c);
            }
            // (0 bytes: the end; an fd beside a reply: only the files' kept one, alone)
            let allowed = if keep.is_some() { 1 } else { 0 };
            if fds > allowed
                && let Some(slot) = keep
                && *slot != NONE
            {
                libc::close(std::mem::replace(slot, NONE));
            }
            let n = usize::try_from(n).ok().filter(|&n| n > 0 && fds <= allowed)?;
            let cut = m.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 || n >= back.len();
            Some((n, cut))
        }
    }
}

/// (Windows) A pipe read's outcome, `ok` the call's success and `got` bytes in a buffer of `cap`: the bytes and
/// whether the message was cut (as long as the buffer, one byte past any frame). `None`: the call failed
/// (ERROR_MORE_DATA, a message longer than the buffer; ERROR_BROKEN_PIPE or ERROR_NO_DATA, the peer gone) or the
/// message was empty, the end.
#[cfg_attr(not(windows), allow(dead_code))]
fn read_result(ok: bool, got: usize, cap: usize) -> Option<(usize, bool)> {
    (ok && got > 0).then_some((got, got >= cap))
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod os {
    use super::{Raw, pipes};
    use core::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn WriteFile(h: isize, buf: *const u8, n: u32, done: *mut u32, ov: *mut c_void) -> i32;
        fn ReadFile(h: isize, buf: *mut u8, n: u32, got: *mut u32, ov: *mut c_void) -> i32;
        fn PeekNamedPipe(h: isize, buf: *mut c_void, n: u32, read: *mut u32, avail: *mut u32, left: *mut u32) -> i32;
        fn TransactNamedPipe(
            h: isize,
            inb: *const c_void,
            inn: u32,
            outb: *mut c_void,
            outn: u32,
            got: *mut u32,
            ov: *mut c_void,
        ) -> i32;
        fn SetNamedPipeHandleState(h: isize, mode: *const u32, max: *const u32, timeout: *const u32) -> i32;
        fn SetHandleInformation(h: isize, mask: u32, flags: u32) -> i32;
        fn CloseHandle(h: isize) -> i32;
        fn Sleep(ms: u32);
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    const PIPE_READMODE_MESSAGE: u32 = 2;

    pub(super) fn close(raw: Raw) {
        // SAFETY: a handle this connection owned, closed once.
        unsafe { CloseHandle(raw) };
    }

    pub(super) fn first_end(slot: usize) -> Option<Raw> {
        let h = super::pipes_slot(pipes()?, slot)?;
        isize::try_from(h).ok()
    }

    pub(super) fn from_reconnect(h: i64) -> Option<Raw> {
        (h > 0 && h <= 0xffff_ffff).then_some(h as Raw)
    }

    /// Not inherited, and read a message at a time: 1 (else it is closed).
    pub(super) fn private(raw: Raw) -> bool {
        let mode = PIPE_READMODE_MESSAGE;
        // SAFETY: plain calls on a handle this process holds; mode lives across the call.
        unsafe {
            SetHandleInformation(raw, HANDLE_FLAG_INHERIT, 0);
            if SetNamedPipeHandleState(raw, &raw const mode, core::ptr::null(), core::ptr::null()) == 0 {
                CloseHandle(raw);
                return false;
            }
        }
        true
    }

    /// `frame` written as one message, then the reply (within `timeout_ms`, the pipe polled every 2 ms) read into
    /// `back`: its bytes and whether it was cut. `None`: the peer gone, no answer in time, or a message longer than
    /// `back` (ERROR_MORE_DATA). (Nothing travels beside a pipe's message: `_keep` is Linux's.)
    pub(super) fn exchange(
        raw: Raw,
        frame: &[u8],
        back: &mut [u8],
        timeout_ms: u32,
        _keep: Option<&mut Raw>,
    ) -> Option<(usize, bool)> {
        let mut done = 0u32;
        // SAFETY: frame is readable for its length; done is written.
        if unsafe { WriteFile(raw, frame.as_ptr(), frame.len() as u32, &raw mut done, core::ptr::null_mut()) } == 0
            || done as usize != frame.len()
        {
            return None;
        }
        let until = std::time::Instant::now() + std::time::Duration::from_millis(u64::from(timeout_ms));
        loop {
            let mut avail = 0u32;
            // SAFETY: only the count is asked for.
            let ok = unsafe {
                PeekNamedPipe(
                    raw,
                    core::ptr::null_mut(),
                    0,
                    core::ptr::null_mut(),
                    &raw mut avail,
                    core::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return None;
            }
            if avail > 0 {
                break;
            }
            if std::time::Instant::now() >= until {
                return None;
            }
            // SAFETY: a plain call.
            unsafe { Sleep(2) };
        }
        let mut got = 0u32;
        // SAFETY: back is writable for its length; got is written.
        let ok = unsafe { ReadFile(raw, back.as_mut_ptr(), back.len() as u32, &raw mut got, core::ptr::null_mut()) };
        super::read_result(ok != 0, got as usize, back.len())
    }

    /// `frame` and its reply as one `TransactNamedPipe`: the reply's bytes. `None`: the peer gone, or a reply longer
    /// than `back`.
    pub(super) fn transact(raw: Raw, frame: &[u8], back: &mut [u8]) -> Option<usize> {
        let mut got = 0u32;
        // SAFETY: frame readable and back writable for their lengths; got is written.
        let ok = unsafe {
            TransactNamedPipe(
                raw,
                frame.as_ptr().cast(),
                frame.len() as u32,
                back.as_mut_ptr().cast(),
                back.len() as u32,
                &raw mut got,
                core::ptr::null_mut(),
            )
        };
        super::read_result(ok != 0, got as usize, back.len()).map(|(n, _)| n)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_handle_takes_the_builders_form_alone() {
        assert_eq!(handle_parse("0x1a4"), Some(0x1a4));
        assert_eq!(handle_parse("0XFFFFFFFC"), Some(0xffff_fffc));
        for bad in ["", "0x", "1a4", "0x1a5", "0x0", "0x123456780", "0x1g", "0x-4", " 0x4"] {
            assert_eq!(handle_parse(bad), None, "{bad}");
        }
        assert_eq!(pipes_slot("0x20,0x30", GAME_BUILDER_FILES_SLOT), Some(0x30));
        assert_eq!(pipes_slot("0x20", GAME_BUILDER_FILES_SLOT), None);
        assert_eq!(pipes_slot(",0x30", GAME_BUILDER_PADS_SLOT), None);
        assert_eq!(pipes_slot(",0x30", GAME_BUILDER_FILES_SLOT), Some(0x30));
    }

    /// A socket pair: the game's end in a [`Conn`], the builder's to script.
    #[cfg(unix)]
    #[allow(unsafe_code)]
    pub(crate) fn pair() -> (Conn, std::os::unix::net::UnixDatagram) {
        use std::os::fd::FromRawFd as _;
        let mut sv = [-1; 2];
        // SAFETY: two new descriptors written into sv, each owned once below.
        unsafe {
            assert_eq!(
                libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, sv.as_mut_ptr()),
                0
            );
        }
        let mut c = Conn::new();
        c.adopt(sv[0]);
        // (a SOCK_SEQPACKET socket read and written a datagram at a time, as UnixDatagram does)
        // SAFETY: sv[1] is new and owned by nothing else.
        (c, unsafe { std::os::unix::net::UnixDatagram::from_raw_fd(sv[1]) })
    }

    /// The builder's reply of type `ty`: result `r`, then `data`.
    pub(crate) fn reply(ty: u16, r: i32, data: &[u8]) -> Vec<u8> {
        let mut p = r.to_le_bytes().to_vec();
        p.extend_from_slice(data);
        frame::put(ty | frame::REPLY, 0, &p).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_request_and_its_reply_and_the_replies_refused() {
        let (mut c, b) = pair();
        let server = std::thread::spawn(move || {
            let mut buf = vec![0u8; frame::RECV_CAP];
            let mut answer = |reply: &[u8]| {
                let n = b.recv(&mut buf).unwrap();
                let f = frame::parse(&buf[..n], false, false).unwrap();
                assert_eq!(f.ty, HELLO);
                b.send(reply).unwrap();
            };
            answer(&reply(HELLO, 0, &[1, 0, 0, 0, 0, 0x10, 0, 0]));
            answer(&reply(HELLO, 0, &[2, 0, 0, 0]));
            answer(&reply(PADS, 0, &[1, 0, 0, 0]));
            answer(&reply(HELLO, 0, &[]));
            answer(&[1, 0x80, 0, 0]);
            answer(&[]);
        });
        assert_eq!(c.hello(true, 3000), Some(1 << 12), "the greeting and what the builder serves");
        assert_eq!(c.hello(false, 3000), None, "another version");
        assert_eq!(c.hello(false, 3000), None, "a reply of another type");
        assert_eq!(c.hello(false, 3000), None, "no version in the reply");
        assert_eq!(c.hello(false, 3000), None, "a frame cut short");
        assert_eq!(c.hello(false, 3000), None, "the end");
        server.join().unwrap();
        assert!(c.ask_with(HELLO, &[1, 0, 0, 0], 50).is_none(), "the peer gone");
    }

    #[cfg(unix)]
    #[test]
    fn no_answer_in_time_is_none_and_an_fd_beside_a_reply_is_refused() {
        let (mut c, b) = pair();
        assert!(c.ask_with(HELLO, &[1, 0, 0, 0], 20).is_none(), "no answer");
        let mut buf = vec![0u8; frame::RECV_CAP];
        let _ = b.recv(&mut buf).unwrap();
        // (a reply with the builder's own fd beside it)
        let r = reply(HELLO, 0, &[1, 0, 0, 0]);
        send_with_fd(&b, &r, 0);
        assert!(c.ask_with(HELLO, &[1, 0, 0, 0], 3000).is_none());
    }

    /// `bytes` sent as one datagram with `fd` beside it.
    #[cfg(unix)]
    #[allow(unsafe_code)]
    fn send_with_fd(b: &std::os::unix::net::UnixDatagram, bytes: &[u8], fd: i32) {
        use std::os::fd::AsRawFd;
        let mut iov = libc::iovec { iov_base: bytes.as_ptr() as *mut libc::c_void, iov_len: bytes.len() };
        let mut ctl = [0u64; 4];
        // SAFETY: as builder_connection's send_beside: every pointer outlives the call, the control message inside ctl.
        unsafe {
            let mut m: libc::msghdr = std::mem::zeroed();
            m.msg_iov = &raw mut iov;
            m.msg_iovlen = 1;
            m.msg_control = ctl.as_mut_ptr().cast();
            m.msg_controllen = libc::CMSG_SPACE(core::mem::size_of::<libc::c_int>() as u32) as _;
            let c = libc::CMSG_FIRSTHDR(&raw const m);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(core::mem::size_of::<libc::c_int>() as u32) as _;
            std::ptr::write_unaligned(libc::CMSG_DATA(c).cast::<libc::c_int>(), fd);
            assert_eq!(libc::sendmsg(b.as_raw_fd(), &raw const m, 0), bytes.len() as isize);
        }
    }

    /// The types: the greeting, the pads and a file request, and the channel's own (14); 3, 5 and 6 were the old C
    /// service's (a relay of one program's socket, a crash report's send, a systemd scope) and are never reused.
    #[test]
    fn the_types_and_the_retired_ones() {
        assert_eq!((HELLO, PADS, FILE, frame::BUILDER_JSON), (1, 12, 13, 14));
        assert!(![HELLO, PADS, FILE].iter().any(|t| [3, 5, 6].contains(t)));
    }

    #[cfg(unix)]
    #[test]
    fn a_reply_longer_than_a_frame_is_cut_and_refused() {
        let (mut c, b) = pair();
        let server = std::thread::spawn(move || {
            let mut buf = vec![0u8; frame::RECV_CAP];
            let _ = b.recv(&mut buf).unwrap();
            let mut big = reply(HELLO, 0, &[1, 0, 0, 0]);
            big.resize(frame::RECV_CAP + 200, b'x');
            b.send(&big).unwrap();
        });
        assert!(c.ask_with(HELLO, &[1, 0, 0, 0], 3000).is_none());
        server.join().unwrap();
    }

    /// The Windows read's outcomes, each through [`Conn`]'s reply check (the C checks "win read: ..." before the
    /// pipes' framing came to Rust).
    #[test]
    fn a_windows_reads_outcomes() {
        let cap = frame::RECV_CAP;
        let mut c = Conn::new();
        fn put(c: &mut Conn, bytes: &[u8]) {
            c.back[..bytes.len()].copy_from_slice(bytes);
        }
        fn check(c: &Conn, ok: bool, got: usize) -> Option<(i32, &[u8])> {
            read_result(ok, got, frame::RECV_CAP).and_then(|(n, cut)| c.reply(HELLO, n, cut))
        }

        let r = reply(HELLO, 7, &[0x34, 0x12, 0, 0]);
        put(&mut c, &r);
        assert_eq!(check(&c, true, r.len()), Some((7, &[0x34, 0x12, 0, 0][..])), "a whole reply");
        assert_eq!(check(&c, true, 5), None, "short");
        assert_eq!(check(&c, false, 0), None, "the peer gone");
        assert_eq!(check(&c, true, 0), None, "a zero-length message is the end");
        assert_eq!(read_result(false, cap, cap), None, "longer than the buffer (ERROR_MORE_DATA)");
        assert_eq!(read_result(true, cap, cap), Some((cap, true)), "as long as the buffer: cut");
        assert_eq!(check(&c, true, cap), None, "a cut reply is refused");

        let req = frame::put(HELLO, 0, &[1, 0, 0, 0]).unwrap();
        put(&mut c, &req);
        assert_eq!(check(&c, true, req.len()), None, "a request where a reply is wanted");
    }

    #[test]
    fn a_payload_past_the_limit_is_not_sent() {
        let mut c = Conn::new();
        assert!(c.ask_with(HELLO, &vec![0u8; frame::PAYLOAD_MAX + 1], 10).is_none());
        assert!(c.ask(HELLO, 0, 10).is_none(), "no connection");
    }
}
