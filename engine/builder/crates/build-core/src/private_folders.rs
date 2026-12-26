//! The private folders (Linux, below Landlock ABI 9), made by the builder between the fork and the game's exec
//! (docs/dev/reference/sandbox.md, "The private folders"; the old host/sandbox_private.h, ported).
//!
//! Landlock has no right for a pathname socket before ABI 9 (`RESOLVE_UNIX`), so on an older kernel the game would reach
//! every socket of its user's: the session bus, systemd --user, tmux, ssh-agent, a container engine. As Flatpak and
//! bubblewrap do, the game gets a user and mount namespace of its own, with a private tmpfs over `/run`, `/tmp` and
//! `$XDG_RUNTIME_DIR` (when under neither), and only the paths its rules name there bound back.
//!
//! - **The plan** ([`hidden_dirs`], [`binds`], [`bus_reach`], [`Plan::new`]): in the builder, before the fork. The
//!   walk of each bound path (the folders on the way with their modes, the links on the way made again) is done now,
//!   with allocation; the child only replays it.
//! - **The child** ([`Plan::enter`]): `unshare`, the id maps, `/` made private, every bind's source opened `O_PATH`
//!   (in the new namespace, before the tmpfs hides it: the kernel binds from no other namespace's mount), the tmpfs
//!   mounted, the folders, links and binds made. Only async-signal-safe system calls on memory made before the fork.
//!   The game's exec then drops every capability the namespace gave (its user is not 0 in it, and `no_new_privs`), and
//!   Landlock comes after, which forbids any mount from then on.
//! - **Whole or not at all** ([`Plan::probe`]): a failing step half way could not be undone in the game's own child,
//!   so the builder first replays the plan in a throwaway child that ends before its exec. Only when that one made
//!   the whole namespace is the game's child given the plan.

use std::ffi::{CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The tmpfs's source in `/proc/self/mountinfo`: how the game knows the private folders hold (host/sandbox_plan.h
/// `SBX_PRIVATE_SOURCE`, `sbx_mountinfo_private`).
pub const SOURCE: &str = "claysong-private";
const OPS_MAX: usize = 160;
const BINDS_MAX: usize = 192;

/// Whether `path` is `dir` or below it (whole paths).
#[must_use]
pub fn under(path: &[u8], dir: &[u8]) -> bool {
    let mut k = dir.len();
    while k > 1 && dir[k - 1] == b'/' {
        k -= 1;
    }
    if k == 0 {
        return false;
    }
    if k == 1 && dir[0] == b'/' {
        return path.first() == Some(&b'/');
    }
    path.starts_with(&dir[..k]) && (path.len() == k || path[k] == b'/')
}

fn strictly_under(path: &[u8], hidden: &[PathBuf]) -> bool {
    hidden.iter().any(|h| under(path, h.as_os_str().as_bytes()) && path != h.as_os_str().as_bytes())
}

fn has(p: &[u8], what: &[u8]) -> bool {
    p.windows(what.len()).any(|w| w == what)
}

/// The folders hidden: `/run` and `/tmp`, and `$XDG_RUNTIME_DIR` when it is whole and under neither.
#[must_use]
pub fn hidden_dirs(runtime_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut out = vec![PathBuf::from("/run"), PathBuf::from("/tmp")];
    if let Some(r) = runtime_dir {
        let b = r.as_os_str().as_bytes();
        if b.len() > 1 && b[0] == b'/' && !has(b, b"/../") && !under(b, b"/run") && !under(b, b"/tmp") {
            out.push(r.to_path_buf());
        }
    }
    out
}

/// The paths bound back (from the rules' paths and the working folder): each strictly under a hidden folder, sorted,
/// none under another kept, none twice. `None`: more than fit (the whole is refused: a socket left out could be the
/// window's).
#[must_use]
pub fn binds(paths: &[PathBuf], hidden: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let mut list: Vec<&[u8]> = paths
        .iter()
        .map(|p| p.as_os_str().as_bytes())
        .filter(|p| p.first() == Some(&b'/') && !has(p, b"/../") && !has(p, b"/./") && strictly_under(p, hidden))
        .collect();
    list.sort_unstable();
    list.dedup();
    if list.len() > BINDS_MAX {
        return None;
    }
    let mut kept: Vec<&[u8]> = Vec::new();
    for p in list {
        if !kept.iter().any(|k| under(p, k)) {
            kept.push(p);
        }
    }
    Some(kept.into_iter().map(|p| PathBuf::from(OsStr::from_bytes(p))).collect())
}

/// Where the session bus's address leaves the bus once the folders are hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bus {
    /// No address (its default is `$XDG_RUNTIME_DIR/bus`), a path in a hidden folder, or TCP (seccomp refuses it).
    Hidden,
    /// An abstract socket: closed only by Landlock's scope (ABI 6).
    Abstract,
    /// A path outside them, or a way not known: still reachable.
    Elsewhere,
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).and_then(|d| u8::try_from(d).ok())
}

/// The bus `address` (`DBUS_SESSION_BUS_ADDRESS` as the session set it) once `hidden` are hidden.
#[must_use]
pub fn bus_reach(address: Option<&[u8]>, hidden: &[PathBuf]) -> Bus {
    let Some(address) = address.filter(|a| !a.is_empty()) else { return Bus::Hidden };
    let mut worst = Bus::Hidden;
    for one in address.split(|c| *c == b';').filter(|o| !o.is_empty()) {
        let mut got = Bus::Elsewhere;
        if one.starts_with(b"tcp:") || one.starts_with(b"nonce-tcp:") {
            got = Bus::Hidden;
        } else if let Some(kvs) = one.strip_prefix(b"unix:") {
            for kv in kvs.split(|c| *c == b',') {
                if kv.starts_with(b"abstract=") {
                    got = Bus::Abstract;
                } else if let Some(v) = kv.strip_prefix(b"path=") {
                    let mut path = Vec::new();
                    let mut i = 0;
                    while i < v.len() {
                        match (v[i], v.get(i + 1).copied().and_then(hex), v.get(i + 2).copied().and_then(hex)) {
                            (b'%', Some(h), Some(l)) => {
                                path.push(h * 16 + l);
                                i += 3;
                            }
                            (c, ..) => {
                                path.push(c);
                                i += 1;
                            }
                        }
                    }
                    got = if strictly_under(&path, hidden) && !has(&path, b"/../") {
                        Bus::Hidden
                    } else {
                        Bus::Elsewhere
                    };
                }
            }
        }
        worst = worst.max(got);
    }
    worst
}

/// Why the private folders could not be made in the trial child.
#[derive(Debug)]
pub enum Failed {
    /// `unshare(CLONE_NEWUSER | CLONE_NEWNS)` refused: the system's word ([`why_refused`]).
    Unshare(i32),
    /// A later step (the id maps, a mount, a folder): its errno.
    Step(i32),
    /// The trial child itself.
    Trial(String),
}

enum Op {
    Dir { path: CString, mode: u32 },
    Symlink { path: CString, target: CString },
    Bind { path: CString, dir: bool },
}

/// The namespace to make, walked in the builder; replayed by [`Plan::enter`] in a child.
pub struct Plan {
    hidden: Vec<(CString, Option<u32>)>,
    ops: Vec<Op>,
    uid_map: Vec<u8>,
    gid_map: Vec<u8>,
    /// The paths bound back, for the log.
    pub bound: Vec<PathBuf>,
}

fn c(p: &[u8]) -> Option<CString> {
    CString::new(p).ok()
}

impl Plan {
    /// The plan for `binds` under `hidden`. `Err`: why not (a hidden folder that is not a folder, too many ops).
    pub fn new(hidden: &[PathBuf], binds: &[PathBuf]) -> Result<Self, String> {
        use std::os::unix::fs::MetadataExt;
        let mut h = Vec::new();
        for d in hidden {
            let mode = match std::fs::symlink_metadata(d) {
                Ok(m) if m.is_dir() => Some(m.mode() & 0o7777),
                Ok(_) => return Err(format!("{} is not a folder", d.display())),
                Err(_) => None,
            };
            h.push((c(d.as_os_str().as_bytes()).ok_or("a NUL in a path")?, mode));
        }
        let mut ops = Vec::new();
        for b in binds {
            walk(&mut ops, b, hidden, 0)?;
        }
        // SAFETY: geteuid and getegid have no precondition and cannot fail.
        #[allow(unsafe_code)]
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        Ok(Plan {
            hidden: h,
            ops,
            uid_map: format!("{uid} {uid} 1").into_bytes(),
            gid_map: format!("{gid} {gid} 1").into_bytes(),
            bound: binds.to_vec(),
        })
    }

    /// The plan replayed in a throwaway child that ends before its exec: `Ok` when it made the whole namespace, else
    /// which step failed and its errno ([`Failed`]). The builder's own process is untouched.
    pub fn probe(self: &std::sync::Arc<Self>, program: &Path) -> Result<(), Failed> {
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let me = self.clone();
        let mut cmd = std::process::Command::new(program);
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        // SAFETY: `make` makes only async-signal-safe system calls on memory made before the fork; `_exit` ends the
        // child before its exec, its code the step (64: unshare, 128: a later one) and the errno (below 64).
        #[allow(unsafe_code)]
        unsafe {
            cmd.pre_exec(move || {
                let code = match me.make() {
                    Ok(()) => 0,
                    Err(Failed::Unshare(e)) => 64 + e.clamp(0, 63),
                    Err(Failed::Step(e)) => 128 + e.clamp(0, 63),
                    Err(Failed::Trial(_)) => 255,
                };
                libc::_exit(code)
            });
        }
        let status = cmd.spawn().and_then(|mut c| c.wait()).map_err(|e| Failed::Trial(e.to_string()))?;
        match status.code() {
            Some(0) => Ok(()),
            Some(c) if (64..128).contains(&c) => Err(Failed::Unshare(c - 64)),
            Some(c) if (128..192).contains(&c) => Err(Failed::Step(c - 128)),
            _ => Err(Failed::Trial(format!("the trial child ended {status} ({:?})", status.signal()))),
        }
    }

    /// (the child, between fork and exec) the namespace made whole, or the error of the step that failed.
    ///
    /// # Safety
    /// Call only in a child of a fork with one thread: it makes only async-signal-safe system calls, allocating
    /// nothing, and changes the calling process's namespaces and mounts.
    #[allow(unsafe_code)]
    pub unsafe fn enter(&self) -> std::io::Result<()> {
        // SAFETY: as this function's own contract.
        unsafe { self.make() }.map_err(|f| match f {
            Failed::Unshare(e) | Failed::Step(e) => std::io::Error::from_raw_os_error(e),
            Failed::Trial(t) => std::io::Error::other(t),
        })
    }

    #[allow(unsafe_code)]
    unsafe fn make(&self) -> Result<(), Failed> {
        // SAFETY: __errno_location is always valid for the calling thread.
        let errno = || unsafe { *libc::__errno_location() };
        let err = || Err(Failed::Step(errno()));
        // SAFETY (the whole block): system calls on NUL-terminated strings and buffers that live as long as `self`.
        unsafe {
            if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0 {
                return Err(Failed::Unshare(errno()));
            }
            write_file(c"/proc/self/setgroups", b"deny").map_err(|e| Failed::Step(e.raw_os_error().unwrap_or(0)))?;
            write_file(c"/proc/self/uid_map", &self.uid_map)
                .map_err(|e| Failed::Step(e.raw_os_error().unwrap_or(0)))?;
            write_file(c"/proc/self/gid_map", &self.gid_map)
                .map_err(|e| Failed::Step(e.raw_os_error().unwrap_or(0)))?;
            if libc::mount(
                std::ptr::null(),
                c"/".as_ptr(),
                std::ptr::null(),
                libc::MS_REC | libc::MS_PRIVATE,
                std::ptr::null(),
            ) != 0
            {
                return err();
            }
            // (each bind's source opened in this namespace before a tmpfs hides it; one not there is skipped)
            let mut fds = [-1i32; OPS_MAX];
            for (i, op) in self.ops.iter().enumerate() {
                if let Op::Bind { path, .. } = op {
                    fds[i] = libc::open(path.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC);
                }
            }
            for (dir, mode) in &self.hidden {
                let Some(mode) = mode else { continue };
                let mut opts = *b"mode=0000\0";
                for (k, shift) in [(5, 9), (6, 6), (7, 3), (8, 0)] {
                    opts[k] = b'0' + u8::try_from((mode >> shift) & 7).unwrap_or(0);
                }
                let source = c"claysong-private";
                if libc::mount(
                    source.as_ptr(),
                    dir.as_ptr(),
                    c"tmpfs".as_ptr(),
                    libc::MS_NOSUID | libc::MS_NODEV,
                    opts.as_ptr().cast(),
                ) != 0
                {
                    return err();
                }
            }
            for (i, op) in self.ops.iter().enumerate() {
                match op {
                    Op::Dir { path, mode } => {
                        if libc::mkdir(path.as_ptr(), *mode) != 0 && *libc::__errno_location() != libc::EEXIST {
                            return err();
                        }
                        let _ = libc::chmod(path.as_ptr(), *mode); // (the umask kept out)
                    }
                    Op::Symlink { path, target } => {
                        if libc::symlink(target.as_ptr(), path.as_ptr()) != 0
                            && *libc::__errno_location() != libc::EEXIST
                        {
                            return err();
                        }
                    }
                    Op::Bind { path, dir } => {
                        if fds[i] < 0 {
                            continue;
                        }
                        if *dir {
                            if libc::mkdir(path.as_ptr(), 0o700) != 0 && *libc::__errno_location() != libc::EEXIST {
                                return err();
                            }
                        } else {
                            let fd = libc::open(
                                path.as_ptr(),
                                libc::O_WRONLY | libc::O_CREAT | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                                0o600,
                            );
                            if fd < 0 && *libc::__errno_location() != libc::EEXIST {
                                return err();
                            }
                            if fd >= 0 {
                                libc::close(fd);
                            }
                        }
                        let mut from = *b"/proc/self/fd/\0\0\0\0\0\0\0\0\0\0\0";
                        let mut digits = [0u8; 10];
                        let (mut n, mut k) = (fds[i].unsigned_abs(), 0);
                        loop {
                            digits[k] = b'0' + u8::try_from(n % 10).unwrap_or(0);
                            k += 1;
                            n /= 10;
                            if n == 0 {
                                break;
                            }
                        }
                        for j in 0..k {
                            from[14 + j] = digits[k - 1 - j];
                        }
                        let r = libc::mount(
                            from.as_ptr().cast(),
                            path.as_ptr(),
                            std::ptr::null(),
                            libc::MS_BIND | libc::MS_REC,
                            std::ptr::null(),
                        );
                        libc::close(fds[i]);
                        if r != 0 {
                            return err();
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[allow(unsafe_code)]
fn write_file(path: &std::ffi::CStr, text: &[u8]) -> std::io::Result<()> {
    // SAFETY: open, write and close on a NUL-terminated path and a live buffer; async-signal-safe.
    unsafe {
        let fd = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let n = libc::write(fd, text.as_ptr().cast(), text.len());
        let e = std::io::Error::last_os_error();
        libc::close(fd);
        if usize::try_from(n).ok() == Some(text.len()) { Ok(()) } else { Err(e) }
    }
}

fn bound(ops: &[Op], path: &[u8]) -> bool {
    ops.iter().any(|o| matches!(o, Op::Bind { path: p, .. } if under(path, p.as_bytes())))
}

fn has_op(ops: &[Op], path: &[u8]) -> bool {
    ops.iter().any(|o| match o {
        Op::Dir { path: p, .. } | Op::Symlink { path: p, .. } | Op::Bind { path: p, .. } => p.as_bytes() == path,
    })
}

/// The ops that bring `path` back into its hidden folder, walked as the game's lookups will walk it: a folder on the
/// way made (its mode kept), a symlink on the way made again and its target walked in turn, the last part bound. A path
/// not there is skipped (as Landlock skips its rule).
fn walk(ops: &mut Vec<Op>, path: &Path, hidden: &[PathBuf], depth: u32) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let p = path.as_os_str().as_bytes();
    let Some(h) = hidden.iter().rev().find(|h| under(p, h.as_os_str().as_bytes()) && p != h.as_os_str().as_bytes())
    else {
        return Ok(()); // (outside them: the game sees it as it is)
    };
    if depth > 8 {
        return Ok(()); // (a loop of links: not there)
    }
    let full = |ops: &Vec<Op>| if ops.len() >= OPS_MAX { Err("the paths to bind back".to_string()) } else { Ok(()) };
    let mut cur = h.clone();
    let rest = path.strip_prefix(h).map_err(|_| "a path outside its folder".to_string())?;
    let parts: Vec<_> = rest.components().collect();
    for (i, part) in parts.iter().enumerate() {
        cur.push(part);
        let cb = cur.as_os_str().as_bytes();
        let Ok(m) = std::fs::symlink_metadata(&cur) else { return Ok(()) };
        if bound(ops, cb) {
            return Ok(());
        }
        let last = i + 1 == parts.len();
        if m.file_type().is_symlink() {
            let Ok(text) = std::fs::read_link(&cur) else { return Ok(()) };
            if !has_op(ops, cb) {
                full(ops)?;
                ops.push(Op::Symlink {
                    path: c(cb).ok_or("a NUL in a path")?,
                    target: c(text.as_os_str().as_bytes()).ok_or("a NUL in a path")?,
                });
            }
            let Ok(real) = std::fs::canonicalize(&cur) else { return Ok(()) };
            let mut next = real;
            for p in &parts[i + 1..] {
                next.push(p);
            }
            return walk(ops, &next, hidden, depth + 1);
        }
        if last {
            full(ops)?;
            ops.push(Op::Bind { path: c(cb).ok_or("a NUL in a path")?, dir: m.is_dir() });
            return Ok(());
        }
        if !m.is_dir() {
            return Ok(());
        }
        if !has_op(ops, cb) {
            full(ops)?;
            ops.push(Op::Dir { path: c(cb).ok_or("a NUL in a path")?, mode: m.mode() & 0o7777 });
        }
    }
    Ok(())
}

/// The system's word on user namespaces, for the log when they are refused (as host/sandbox_plan.h
/// `sbx_private_why` names them).
#[must_use]
pub fn why_refused() -> String {
    let read = |n: &str| std::fs::read_to_string(format!("/proc/sys/{n}")).ok().map(|s| s.trim().to_owned());
    let mut why = Vec::new();
    if read("kernel/apparmor_restrict_unprivileged_userns").as_deref() == Some("1") {
        why.push("AppArmor restricts unprivileged user namespaces (kernel.apparmor_restrict_unprivileged_userns=1)");
    }
    if read("kernel/unprivileged_userns_clone").as_deref() == Some("0") {
        why.push("kernel.unprivileged_userns_clone=0");
    }
    if read("user/max_user_namespaces").as_deref() == Some("0") {
        why.push("user.max_user_namespaces=0");
    }
    if Path::new("/.flatpak-info").exists() {
        why.push("a Flatpak, which makes no user namespace inside its own");
    }
    if why.is_empty() { "the system refused the namespace".into() } else { why.join("; ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn the_hidden_folders() {
        assert_eq!(hidden_dirs(None), [p("/run"), p("/tmp")]);
        assert_eq!(hidden_dirs(Some(Path::new("/run/user/1000"))), [p("/run"), p("/tmp")]);
        assert_eq!(hidden_dirs(Some(Path::new("/xdg"))), [p("/run"), p("/tmp"), p("/xdg")]);
        assert_eq!(hidden_dirs(Some(Path::new("/a/../b"))), [p("/run"), p("/tmp")]);
    }

    #[test]
    fn the_binds() {
        let hidden = hidden_dirs(None);
        let got = binds(
            &[
                p("/run/user/1/wayland-0"),
                p("/tmp/.X11-unix"),
                p("/tmp/.X11-unix/X0"),
                p("/usr/lib"),
                p("/run"),
                p("/tmp/.X11-unix"),
            ],
            &hidden,
        );
        assert_eq!(got, Some(vec![p("/run/user/1/wayland-0"), p("/tmp/.X11-unix")]));
        let many: Vec<_> = (0..=BINDS_MAX).map(|i| p(&format!("/tmp/{i}"))).collect();
        assert_eq!(binds(&many, &hidden), None);
    }

    #[test]
    fn the_bus() {
        let hidden = hidden_dirs(Some(Path::new("/run/user/1")));
        assert_eq!(bus_reach(None, &hidden), Bus::Hidden);
        assert_eq!(bus_reach(Some(b"unix:path=/run/user/1/bus"), &hidden), Bus::Hidden);
        assert_eq!(bus_reach(Some(b"unix:path=%2Frun/user/1/bus"), &hidden), Bus::Hidden);
        assert_eq!(bus_reach(Some(b"unix:abstract=/tmp/dbus-x,guid=1"), &hidden), Bus::Abstract);
        assert_eq!(bus_reach(Some(b"unix:path=/home/u/bus;tcp:host=x"), &hidden), Bus::Elsewhere);
        assert_eq!(bus_reach(Some(b"tcp:host=x"), &hidden), Bus::Hidden);
        assert_eq!(bus_reach(Some(b"launchd:env=X"), &hidden), Bus::Elsewhere);
    }

    #[test]
    fn the_walk_makes_folders_links_and_binds() {
        let t = std::env::temp_dir().join(format!("lsp-walk-{}", std::process::id()));
        let h = t.join("h");
        std::fs::create_dir_all(h.join("a/b")).unwrap();
        std::fs::create_dir_all(t.join("out")).unwrap();
        std::os::unix::fs::symlink(t.join("out"), h.join("l")).unwrap();
        let plan = Plan::new(std::slice::from_ref(&h), &[h.join("a/b"), h.join("l/x"), h.join("gone/y")]).unwrap();
        let kinds: Vec<_> = plan
            .ops
            .iter()
            .map(|o| match o {
                Op::Dir { path, .. } => format!("dir {}", path.to_string_lossy()),
                Op::Symlink { path, .. } => format!("symlink {}", path.to_string_lossy()),
                Op::Bind { path, .. } => format!("bind {}", path.to_string_lossy()),
            })
            .collect();
        let hs = h.display();
        assert_eq!(kinds, [format!("dir {hs}/a"), format!("bind {hs}/a/b"), format!("symlink {hs}/l")]);
        let _ = std::fs::remove_dir_all(&t);
    }
}
