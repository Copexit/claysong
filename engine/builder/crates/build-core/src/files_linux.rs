//! The builder's file service for the confined game on Linux (`FILE` on the files' connection, docs/dev/reference/
//! sandbox.md, "The files slot"): the game's open, list, make, remove or rename of a path under one of the sandbox's
//! roots, done here as the player and handed back as a descriptor beside the reply, when Landlock refused the game's
//! own call (host/hos_file_linux.c asks; its client game/crates/longshot-game/src/builder_connection/files.rs). Its rules are
//! [`crate::files_rules`]'s (its POSIX front [`posix`]); this is the opening.
//!
//! How a path is reached, so that nothing the confined game does between the check and the open can move it out of its
//! root:
//! - the path is checked as text first ([`posix::decide`]: its root, the op and what that root allows);
//! - each root's folder (a file root's own folder) is opened once, when it is added, by its path (links followed, as a
//!   Windows root may be a junction), and held;
//! - a request is `openat2` relative to its root's descriptor with `RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS`: the kernel
//!   walks the rest, and refuses a `..`, an absolute symlink or a symlink that leads out of the root, whenever it was made;
//!   no check after the open is needed;
//! - MKDIR, DELETE, RMDIR and RENAME open the parent folder that way, then act on its one name (`mkdirat`, `unlinkat`,
//!   `renameat2`): a symlink there is made, removed or renamed itself, never followed;
//! - LIST gives a folder's descriptor (the game lists it with `fdopendir`); STAT is not served: Landlock leaves `stat`
//!   and `access` alone (the game's own call never fails with `EACCES` for it; tests/test_builder_files_linux.py).
//!
//! A reply's data after the result: `u32` the errno the game's call sets (0 when done). An OK OPEN or LIST has the
//! descriptor beside it ([`crate::channel::send_with_fd`]); nothing else does.

use crate::files_rules::posix::{self, Posix};
use crate::files_rules::{Access, Op, Rate, Refused, Req, Roots, result};
use std::ffi::CString;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

/// A root's folder, held: the folder itself, or a file root's own folder and its name there.
#[derive(Debug)]
struct Held {
    dir: OwnedFd,
    /// A file root's name in `dir`.
    leaf: Option<CString>,
    /// A file root's stand-in's name there (its name and [`crate::files_rules::STAND_IN`]).
    stand_in: Vec<u8>,
}

/// The service: its roots, set before it serves and never changed while it does, and the whole game's rate.
#[derive(Debug)]
pub struct Service {
    roots: Roots<Posix>,
    held: Vec<Held>,
    rate: std::sync::Mutex<Rate>,
    began: std::time::Instant,
}

impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

fn errno() -> u32 {
    std::io::Error::last_os_error().raw_os_error().map_or(libc::EIO as u32, |e| e as u32)
}

/// `path` opened as a folder's descriptor to hold (links followed).
#[allow(unsafe_code)]
fn hold(path: &[u8]) -> Option<OwnedFd> {
    let c = CString::new(path).ok()?;
    // SAFETY: a NUL-ended path; a new descriptor is owned below.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    // SAFETY: a new descriptor, owned by nothing else.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `rel` opened relative to `dir` with `flags` (and `mode`), beneath it alone: the kernel's `openat2` (`no_links`: no
/// symlink followed at all, a file root's own name). `rel` empty: the folder itself. Err the errno (a way out of `dir`:
/// `EACCES`, as Landlock refuses; `EAGAIN`, a lease held on a non-blocking open, the game's to see).
#[allow(unsafe_code)]
fn open_beneath(dir: BorrowedFd<'_>, rel: &[u8], flags: u32, mode: u32, no_links: bool) -> Result<OwnedFd, u32> {
    let c = CString::new(if rel.is_empty() { &b"."[..] } else { rel }).map_err(|_| libc::EINVAL as u32)?;
    // SAFETY: a zeroed open_how is a valid one (no flags), set below.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = u64::from(flags) | libc::O_CLOEXEC as u64;
    how.mode = u64::from(mode);
    how.resolve =
        libc::RESOLVE_BENEATH | libc::RESOLVE_NO_MAGICLINKS | if no_links { libc::RESOLVE_NO_SYMLINKS } else { 0 };
    loop {
        // SAFETY: a NUL-ended path, the descriptor held, how of its own size; a new descriptor is owned below.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                dir.as_raw_fd(),
                c.as_ptr(),
                &raw const how,
                std::mem::size_of::<libc::open_how>(),
            )
        };
        if fd >= 0 {
            // SAFETY: a new descriptor, owned by nothing else.
            return Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) });
        }
        match errno() {
            e if e == libc::EINTR as u32 => {}
            // (a `..` or a symlink out of the root; a symlink where none is followed)
            e if e == libc::EXDEV as u32 || (no_links && e == libc::ELOOP as u32) => return Err(libc::EACCES as u32),
            e => return Err(e),
        }
    }
}

/// The parent folder of `rel` (relative to `dir`, at least one name) opened beneath `dir`, and its last name.
fn parent_beneath(dir: BorrowedFd<'_>, rel: &[u8]) -> Result<(Option<OwnedFd>, CString), u32> {
    let (up, name) = match rel.iter().rposition(|&c| c == b'/') {
        Some(k) => (&rel[..k], &rel[k + 1..]),
        None => (&b""[..], rel),
    };
    let name = CString::new(name).map_err(|_| libc::EINVAL as u32)?;
    if up.is_empty() {
        return Ok((None, name));
    }
    let p = open_beneath(dir, up, (libc::O_PATH | libc::O_DIRECTORY) as u32, 0, false)?;
    Ok((Some(p), name))
}

fn done(r: i64) -> Result<(), u32> {
    if r == 0 { Ok(()) } else { Err(errno()) }
}

impl Service {
    /// A service with no roots.
    #[must_use]
    pub fn new() -> Self {
        Self {
            roots: Roots::default(),
            held: Vec::new(),
            rate: std::sync::Mutex::new(Rate::default()),
            began: std::time::Instant::now(),
        }
    }

    /// A root added: `path` whole (a trailing `/` taken off), its folder (a file root's own folder: its parent's, links
    /// followed) opened and held. A [`Access::Read`] root that is a file is held as [`Access::FileRead`]. `false` when
    /// it could not be (not there, or not in the POSIX form).
    pub fn root(&mut self, path: &Path, access: Access) -> bool {
        let mut p = path.as_os_str().as_bytes();
        while p.len() > 1 && p.ends_with(b"/") {
            p = &p[..p.len() - 1];
        }
        let Some(p) = posix::norm(p) else { return false };
        let access = if access == Access::Read && std::fs::metadata(path).is_ok_and(|m| !m.is_dir()) {
            Access::FileRead
        } else {
            access
        };
        let held = if access.is_file() {
            // (a symlink in place of the file followed now: its real folder and name held)
            let real = std::fs::canonicalize(path).ok();
            let at = real.as_deref().map_or(p, |r| r.as_os_str().as_bytes());
            let k = posix::parent_len(at);
            let (Some(dir), Ok(leaf)) = (hold(&at[..k.max(1)]), CString::new(&at[k + 1..])) else { return false };
            let stand_in = [leaf.as_bytes(), crate::files_rules::STAND_IN].concat();
            Held { dir, leaf: Some(leaf), stand_in }
        } else {
            let Some(dir) = hold(p) else { return false };
            Held { dir, leaf: None, stand_in: Vec::new() }
        };
        // (its real spelling too, on the same folder: the game's layer resolves a `..`, a descriptor's folder and the
        // working folder to the system's spelling, /home a symlink to /var/home on Silverblue, a Games folder a symlink)
        let real = std::fs::canonicalize(path).ok().or_else(|| {
            let parent = std::fs::canonicalize(path.parent()?).ok()?;
            Some(parent.join(path.file_name()?))
        });
        let again =
            real.filter(|r| r.as_os_str().as_bytes() != p).and_then(|r| Some((r.clone(), held.dir.try_clone().ok()?)));
        if !self.roots.add(p.to_vec(), access) {
            return false;
        }
        let copy = again.map(|(r, dir)| (r, Held { dir, leaf: held.leaf.clone(), stand_in: held.stand_in.clone() }));
        self.held.push(held);
        if let Some((r, copy)) = copy
            && self.roots.add(r.into_os_string().into_vec(), access)
        {
            self.held.push(copy);
        }
        true
    }

    /// How many roots it has.
    #[must_use]
    pub fn roots(&self) -> usize {
        self.roots.0.len()
    }

    /// Where a decided path in root `root` is opened from: the held folder and the path relative to it (a file root's
    /// name; a folder root's rest, empty for the folder itself).
    /// And whether it is a file root's name, opened with no symlink followed.
    fn at<'a>(&'a self, root: usize, path: &'a [u8]) -> (BorrowedFd<'a>, &'a [u8], bool) {
        let h = &self.held[root];
        match &h.leaf {
            Some(_) if self.roots.is_stand_in(root, path) => (h.dir.as_fd(), h.stand_in.as_slice(), true),
            Some(leaf) => (h.dir.as_fd(), leaf.as_bytes(), true),
            None => (h.dir.as_fd(), self.roots.rest(root, path), false),
        }
    }

    fn take(&self) -> bool {
        let ms = self.began.elapsed().as_millis() as u64;
        self.rate.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take(ms)
    }

    /// One `FILE` request: its result ([`result`]: `FRAME` for a request that breaks the form, whose connection is
    /// then dropped), the reply's data (the errno first) and the descriptor to send beside it (an OK OPEN or LIST).
    #[must_use]
    pub fn serve(&self, payload: &[u8]) -> (i32, Vec<u8>, Option<OwnedFd>) {
        let (r, err, fd) = self.serve_inner(payload);
        (r, err.to_le_bytes().to_vec(), fd)
    }

    #[allow(unsafe_code)]
    fn serve_inner(&self, payload: &[u8]) -> (i32, u32, Option<OwnedFd>) {
        let Some(q) = Req::parse(payload) else { return (result::FRAME, libc::EINVAL as u32, None) };
        if !self.take() {
            return (result::BUSY, libc::EAGAIN as u32, None);
        }
        let d = match posix::decide(&self.roots, &q) {
            Ok(d) => d,
            // (args the layer never sends: refused, the connection kept, as Windows')
            Err(Refused::Frame) => return (result::POLICY, libc::EINVAL as u32, None),
            Err(Refused::Policy) => return (result::POLICY, libc::EACCES as u32, None),
        };
        let failed = |e: u32| (result::FAILED, e, None);
        let (dir, rel, leaf) = self.at(d.root, &q.path);
        match q.op {
            Op::Open => match open_beneath(dir, rel, d.flags, d.mode, leaf) {
                Ok(fd) => (result::OK, 0, Some(fd)),
                Err(e) => failed(e),
            },
            Op::List => match open_beneath(dir, rel, (libc::O_RDONLY | libc::O_DIRECTORY) as u32, 0, leaf) {
                Ok(fd) => (result::OK, 0, Some(fd)),
                Err(e) => failed(e),
            },
            // (Landlock refuses no stat: the layer never asks)
            Op::Stat => (result::POLICY, libc::EACCES as u32, None),
            Op::Mkdir | Op::Delete | Op::Rmdir => {
                let (p, name) = match parent_beneath(dir, rel) {
                    Ok(x) => x,
                    Err(e) => return failed(e),
                };
                let pfd = p.as_ref().map_or(dir.as_raw_fd(), AsRawFd::as_raw_fd);
                // SAFETY: a held or new descriptor and a NUL-ended name of one part.
                let r = unsafe {
                    match q.op {
                        Op::Mkdir => libc::mkdirat(pfd, name.as_ptr(), d.mode),
                        Op::Delete => libc::unlinkat(pfd, name.as_ptr(), 0),
                        _ => libc::unlinkat(pfd, name.as_ptr(), libc::AT_REMOVEDIR),
                    }
                };
                match done(i64::from(r)) {
                    Ok(()) => (result::OK, 0, None),
                    Err(e) => failed(e),
                }
            }
            Op::Rename => {
                let Some(r2) = d.to else { return (result::POLICY, libc::EACCES as u32, None) };
                let (dir2, rel2, _) = self.at(r2, &q.path2);
                let ((p1, n1), (p2, n2)) = match (parent_beneath(dir, rel), parent_beneath(dir2, rel2)) {
                    (Ok(a), Ok(b)) => (a, b),
                    (Err(e), _) | (_, Err(e)) => return failed(e),
                };
                let f1 = p1.as_ref().map_or(dir.as_raw_fd(), AsRawFd::as_raw_fd);
                let f2 = p2.as_ref().map_or(dir2.as_raw_fd(), AsRawFd::as_raw_fd);
                // SAFETY: held or new descriptors and NUL-ended names of one part; flags 0 or RENAME_NOREPLACE.
                let r = unsafe { libc::syscall(libc::SYS_renameat2, f1, n1.as_ptr(), f2, n2.as_ptr(), d.flags) };
                match done(r) {
                    Ok(()) => (result::OK, 0, None),
                    Err(e) => failed(e),
                }
            }
        }
    }
}

/// The builder's types on the files' connection (builder_connection's slots.rs): the greeting, a file request.
const HELLO: u16 = 1;
const T_FILE: u16 = 13;
const VERSION: u32 = 1;

/// The builder's end of a files connection served until the game's end closes (or sends what breaks the form): the
/// greeting first (`u32` version 1; answered with the version and `1 << HELLO | 1 << FILE`), then `FILE` requests,
/// each answered at once, an OK OPEN's or LIST's descriptor beside its reply. A frame with a descriptor beside it, or
/// of any other type, ends the connection.
pub fn serve_connection(sock: OwnedFd, files: &Service) {
    use crate::frame;
    let mut buf = vec![0u8; frame::RECV_CAP];
    let mut greeted = false;
    loop {
        let Ok(got) = crate::channel::recv_with_fd(sock.as_fd(), &mut buf) else { break };
        if got.n == 0 {
            break;
        }
        let Ok(f) = frame::parse(&buf[..got.n], got.truncated || got.fd.is_some(), false) else { break };
        let (r, data, fd, last) = match (f.ty, greeted) {
            (HELLO, false) if f.payload.len() == 4 && f.payload == VERSION.to_le_bytes() => {
                greeted = true;
                let mut back = VERSION.to_le_bytes().to_vec();
                let what = 1u32 << HELLO | if files.roots() > 0 { 1 << T_FILE } else { 0 };
                back.extend_from_slice(&what.to_le_bytes());
                (result::OK, back, None, false)
            }
            (T_FILE, true) => {
                let (r, data, fd) = files.serve(f.payload);
                (r, data, fd, r == result::FRAME)
            }
            _ => (result::POLICY, Vec::new(), None, true),
        };
        let mut payload = r.to_le_bytes().to_vec();
        payload.extend_from_slice(&data);
        let Some(bytes) = frame::put(f.ty | frame::REPLY, 0, &payload) else { break };
        if crate::channel::send_with_fd(sock.as_fd(), &bytes, fd.as_ref().map(AsFd::as_fd)).is_err() || last {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_rules::posix::{RENAME_NOREPLACE, o};
    use std::os::unix::fs::symlink;

    /// A temporary tree: `<t>/game` read, `<t>/game/cache` written, `<t>/game/language.txt` written in place,
    /// `<t>/outside` outside every root.
    struct Tree {
        t: std::path::PathBuf,
        s: Service,
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.t);
        }
    }

    fn tree(name: &str) -> Tree {
        let t = std::env::temp_dir().join(format!("files-linux-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("game/cache")).unwrap();
        std::fs::create_dir_all(t.join("outside")).unwrap();
        std::fs::write(t.join("game/image.bin"), b"image").unwrap();
        std::fs::write(t.join("game/language.txt"), b"en").unwrap();
        std::fs::write(t.join("outside/secret"), b"secret").unwrap();
        let mut s = Service::new();
        assert!(s.root(&t.join("game"), Access::Read));
        assert!(s.root(&t.join("game/cache/"), Access::Write), "a trailing / taken off");
        assert!(s.root(&t.join("game/language.txt"), Access::FileWrite));
        assert!(!s.root(&t.join("none"), Access::Write), "a root not there");
        Tree { t, s }
    }

    impl Tree {
        fn p(&self, rel: &str) -> Vec<u8> {
            self.t.join(rel).into_os_string().into_vec()
        }
        fn ask(&self, op: Op, flags: u32, mode: u32, a: &str, b: Option<&str>) -> (i32, u32, Option<OwnedFd>) {
            let q =
                Req { op, args: [flags, mode, 0, 0], path: self.p(a), path2: b.map(|b| self.p(b)).unwrap_or_default() };
            let (r, data, fd) = self.s.serve(&q.put().unwrap());
            (r, u32::from_le_bytes(data[..4].try_into().unwrap()), fd)
        }
        fn read(&self, rel: &str) -> Result<Vec<u8>, (i32, u32)> {
            match self.ask(Op::Open, o::CLOEXEC, 0, rel, None) {
                (0, 0, Some(fd)) => {
                    use std::io::Read;
                    let mut v = Vec::new();
                    std::fs::File::from(fd).read_to_end(&mut v).unwrap();
                    Ok(v)
                }
                (r, e, _) => Err((r, e)),
            }
        }
    }

    use std::os::unix::ffi::OsStringExt;
    const EACCES: u32 = libc::EACCES as u32;

    #[test]
    fn opened_beneath_its_root_and_refused_out_of_it() {
        let t = tree("open");
        assert_eq!(t.read("game/image.bin").unwrap(), b"image");
        assert_eq!(t.read("game/language.txt").unwrap(), b"en", "a file root");
        let made = o::WRONLY | o::CREAT | o::TRUNC;
        let (r, _, fd) = t.ask(Op::Open, made, 0o644, "game/cache/a", None);
        assert!(r == result::OK && fd.is_some(), "a file made in the written root");
        assert!(t.t.join("game/cache/a").exists());
        assert_eq!(t.ask(Op::Open, made, 0o644, "game/new", None).0, result::POLICY, "the read root written");
        assert_eq!(t.read("outside/secret"), Err((result::POLICY, EACCES)), "outside every root");
        assert_eq!(t.read("game/none"), Err((result::FAILED, libc::ENOENT as u32)), "nothing there");
        // (links in a root: one that stays beneath it followed; one out, absolute or relative, refused)
        symlink("image.bin", t.t.join("game/cache/../in")).unwrap();
        assert_eq!(t.read("game/in").unwrap(), b"image", "a symlink beneath the root");
        symlink(t.t.join("outside/secret"), t.t.join("game/cache/abs")).unwrap();
        assert_eq!(t.read("game/cache/abs"), Err((result::FAILED, EACCES)), "an absolute symlink");
        symlink("../../outside/secret", t.t.join("game/cache/rel")).unwrap();
        assert_eq!(t.read("game/cache/rel"), Err((result::FAILED, EACCES)), "a symlink up and out");
        symlink("../image.bin", t.t.join("game/cache/up")).unwrap();
        assert_eq!(t.read("game/cache/up"), Err((result::FAILED, EACCES)), "a symlink out of the written root");
        let (r, _, fd) = t.ask(Op::Open, made, 0o644, "game/cache/abs", None);
        assert!(r == result::FAILED && fd.is_none(), "a file made through an absolute symlink");
        assert!(!t.t.join("outside/secret").metadata().is_ok_and(|m| m.len() == 0), "the target untouched");
        assert_eq!(t.read("game/cache/../../outside/secret"), Err((result::POLICY, EACCES)), "a .. part");
        let (r, _, fd) = t.ask(Op::List, 0, 0, "game", None);
        assert!(r == result::OK && fd.is_some(), "a folder's descriptor to list");
        let (r, e, fd) = t.ask(Op::Stat, 0, 0, "game/image.bin", None);
        assert!(r == result::POLICY && e == EACCES && fd.is_none(), "no stat served");
    }

    /// A root named through a symlink (Silverblue's /home, a Games folder moved): served under its real spelling too, the
    /// one the game's layer resolves a descriptor's folder or a `..` to; and a file root's name never followed.
    #[test]
    fn a_root_through_a_symlink_is_served_by_both_spellings_and_a_file_root_follows_no_symlink() {
        let t = tree("spell");
        symlink(t.t.join("game"), t.t.join("via")).unwrap();
        let mut s = Service::new();
        assert!(s.root(&t.t.join("via"), Access::Read) && s.roots() == 2, "the symlink's spelling and the real one");
        let ask = |p: Vec<u8>| s.serve(&Req { op: Op::Open, args: [0; 4], path: p, path2: Vec::new() }.put().unwrap());
        assert!(ask(t.p("via/image.bin")).2.is_some() && ask(t.p("game/image.bin")).2.is_some(), "both");
        assert!(ask(t.p("outside/secret")).2.is_none());
        // (the file root's name swapped for a symlink out after it was added: refused)
        std::fs::rename(t.t.join("game/language.txt"), t.t.join("game/language.was")).unwrap();
        symlink(t.t.join("outside/secret"), t.t.join("game/language.txt")).unwrap();
        assert_eq!(t.read("game/language.txt"), Err((result::FAILED, EACCES)), "a symlink at a file root's name");
    }

    #[test]
    fn a_swap_between_two_requests_does_not_lead_out() {
        let t = tree("swap");
        std::fs::create_dir(t.t.join("game/cache/sub")).unwrap();
        std::fs::write(t.t.join("game/cache/sub/secret"), b"mine").unwrap();
        assert_eq!(t.read("game/cache/sub/secret").unwrap(), b"mine");
        // (the folder swapped for a symlink out after the first request: the second's walk refuses it)
        std::fs::rename(t.t.join("game/cache/sub"), t.t.join("game/cache/old")).unwrap();
        symlink(t.t.join("outside"), t.t.join("game/cache/sub")).unwrap();
        assert_eq!(t.read("game/cache/sub/secret"), Err((result::FAILED, EACCES)));
        let made = o::WRONLY | o::CREAT | o::TRUNC;
        assert_eq!(t.ask(Op::Open, made, 0o644, "game/cache/sub/new", None).0, result::FAILED);
        assert!(!t.t.join("outside/new").exists());
        assert_eq!(t.ask(Op::Mkdir, 0, 0o755, "game/cache/sub/d", None).0, result::FAILED, "a folder made through it");
        assert_eq!(t.ask(Op::Delete, 0, 0, "game/cache/sub/secret", None).0, result::FAILED, "removed through it");
        assert!(t.t.join("outside/secret").exists() && !t.t.join("outside/d").exists());
        // (the root's own folder swapped: the held descriptor is the folder that was there)
        std::fs::rename(t.t.join("game/cache"), t.t.join("game/cache-was")).unwrap();
        symlink(t.t.join("outside"), t.t.join("game/cache")).unwrap();
        assert_eq!(t.read("game/cache/secret"), Err((result::FAILED, libc::ENOENT as u32)), "not the new symlink's");
        assert_eq!(t.read("game/cache/old/secret").unwrap(), b"mine", "the folder held");
    }

    #[test]
    fn made_removed_and_renamed_on_one_name() {
        let t = tree("ops");
        let ok = |x: (i32, u32, Option<OwnedFd>)| x.0 == result::OK && x.2.is_none();
        assert!(ok(t.ask(Op::Mkdir, 0, 0o755, "game/cache/d", None)));
        assert!(t.t.join("game/cache/d").is_dir());
        assert_eq!(t.ask(Op::Mkdir, 0, 0o755, "game/cache/d", None).1, libc::EEXIST as u32);
        std::fs::write(t.t.join("game/cache/d/f"), b"x").unwrap();
        assert!(ok(t.ask(Op::Rename, 0, 0, "game/cache/d/f", Some("game/cache/g"))));
        assert!(t.t.join("game/cache/g").exists() && !t.t.join("game/cache/d/f").exists());
        std::fs::write(t.t.join("game/cache/h"), b"y").unwrap();
        assert_eq!(
            t.ask(Op::Rename, RENAME_NOREPLACE, 0, "game/cache/g", Some("game/cache/h")).1,
            libc::EEXIST as u32,
            "RENAME_NOREPLACE"
        );
        assert!(ok(t.ask(Op::Rename, 0, 0, "game/cache/g", Some("game/cache/h"))), "renamed over another");
        assert_eq!(t.ask(Op::Rename, 0, 0, "game/cache/h", Some("game/h")).0, result::POLICY, "a rename out");
        assert_eq!(t.ask(Op::Rename, 0, 0, "game/cache/h", Some("outside/h")).0, result::POLICY, "a rename out");
        assert_eq!(t.ask(Op::Delete, 0, 0, "game/cache/d", None).1, libc::EISDIR as u32, "a folder is no file");
        assert!(ok(t.ask(Op::Rmdir, 0, 0, "game/cache/d", None)));
        assert!(ok(t.ask(Op::Delete, 0, 0, "game/cache/h", None)));
        assert!(std::fs::read_dir(t.t.join("game/cache")).unwrap().next().is_none());
        assert_eq!(t.ask(Op::Rmdir, 0, 0, "game/cache", None).0, result::POLICY, "the written root itself");
        assert_eq!(t.ask(Op::Delete, 0, 0, "game/language.txt", None).0, result::POLICY, "a file written in place");
        // (its stand-in made, written, moved over it: the file written whole)
        let made = o::WRONLY | o::CREAT | o::TRUNC;
        assert!(t.ask(Op::Open, made, 0o644, "game/language.txt.hosnew", None).2.is_some(), "the stand-in made");
        assert!(ok(t.ask(Op::Rename, 0, 0, "game/language.txt.hosnew", Some("game/language.txt"))));
        assert_eq!(std::fs::read(t.t.join("game/language.txt")).unwrap(), b"", "the stand-in moved over the file");
        assert_eq!(t.ask(Op::Rename, 0, 0, "game/cache/x", Some("game/language.txt")).0, result::POLICY);
        // (a symlink in the written root removed and renamed itself, its target untouched)
        symlink(t.t.join("outside/secret"), t.t.join("game/cache/l")).unwrap();
        assert!(ok(t.ask(Op::Rename, 0, 0, "game/cache/l", Some("game/cache/m"))));
        assert!(ok(t.ask(Op::Delete, 0, 0, "game/cache/m", None)));
        assert!(t.t.join("outside/secret").exists());
    }

    #[test]
    fn the_connection_greets_serves_and_ends() {
        use crate::frame;
        let t = tree("conn");
        let mut sv = [-1i32; 2];
        // SAFETY: two new descriptors owned below.
        #[allow(unsafe_code)]
        let (ours, theirs) = unsafe {
            assert_eq!(
                libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, sv.as_mut_ptr()),
                0
            );
            (OwnedFd::from_raw_fd(sv[0]), OwnedFd::from_raw_fd(sv[1]))
        };
        std::thread::scope(|s| {
            s.spawn(|| serve_connection(ours, &t.s));
            let mut buf = vec![0u8; frame::RECV_CAP];
            let mut send = |ty: u16, p: &[u8]| {
                crate::channel::send_with_fd(theirs.as_fd(), &frame::put(ty, 0, p).unwrap(), None).unwrap();
                let got = crate::channel::recv_with_fd(theirs.as_fd(), &mut buf).unwrap();
                let f = frame::parse(&buf[..got.n], got.truncated, true).ok().map(|f| (f.ty, f.payload.to_vec()));
                (f, got.fd)
            };
            let q = Req { op: Op::Open, args: [0; 4], path: t.p("game/image.bin"), path2: Vec::new() };
            let (f, fd) = send(T_FILE, &q.put().unwrap());
            assert!(f.is_some_and(|(_, p)| p[..4] == result::POLICY.to_le_bytes()) && fd.is_none(), "no greeting yet");
            let got = crate::channel::recv_with_fd(theirs.as_fd(), &mut buf).unwrap();
            assert_eq!(got.n, 0, "and the connection ended");
        });
        // (a second connection, greeted)
        let mut sv = [-1i32; 2];
        // SAFETY: as above.
        #[allow(unsafe_code)]
        let (ours, theirs) = unsafe {
            assert_eq!(
                libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, sv.as_mut_ptr()),
                0
            );
            (OwnedFd::from_raw_fd(sv[0]), OwnedFd::from_raw_fd(sv[1]))
        };
        std::thread::scope(|s| {
            s.spawn(|| serve_connection(ours, &t.s));
            let mut buf = vec![0u8; frame::RECV_CAP];
            let mut send = |ty: u16, p: &[u8]| {
                crate::channel::send_with_fd(theirs.as_fd(), &frame::put(ty, 0, p).unwrap(), None).unwrap();
                let got = crate::channel::recv_with_fd(theirs.as_fd(), &mut buf).unwrap();
                let f = frame::parse(&buf[..got.n], got.truncated, true).ok().map(|f| (f.ty, f.payload.to_vec()));
                (f, got.fd)
            };
            let (f, _) = send(HELLO, &VERSION.to_le_bytes());
            let (ty, p) = f.unwrap();
            assert_eq!(ty, HELLO | frame::REPLY);
            assert_eq!(p, [0, 0, 0, 0, 1, 0, 0, 0, 2, 0x20, 0, 0], "the version and what is served");
            let q = Req { op: Op::Open, args: [0; 4], path: t.p("game/image.bin"), path2: Vec::new() };
            let (f, fd) = send(T_FILE, &q.put().unwrap());
            assert!(f.is_some_and(|(_, p)| p == [0; 8]) && fd.is_some(), "the descriptor beside the reply");
            let q = Req { op: Op::Open, args: [0; 4], path: t.p("outside/secret"), path2: Vec::new() };
            let (f, fd) = send(T_FILE, &q.put().unwrap());
            assert!(f.is_some_and(|(_, p)| p[..4] == result::POLICY.to_le_bytes()) && fd.is_none());
            let (f, fd) = send(T_FILE, &[1, 1, 0, 0]);
            assert!(f.is_some_and(|(_, p)| p[..4] == result::FRAME.to_le_bytes()) && fd.is_none(), "a broken one");
            // (and the connection ended)
            crate::channel::send_with_fd(theirs.as_fd(), &frame::put(HELLO, 0, &[1, 0, 0, 0]).unwrap(), None).ok();
            // (the end: nothing more to read, or, when the send above came after the builder's end closed, a reset)
            match crate::channel::recv_with_fd(theirs.as_fd(), &mut buf) {
                Ok(got) => assert_eq!(got.n, 0, "the end"),
                Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "the end: {e}"),
            }
        });
    }
}
