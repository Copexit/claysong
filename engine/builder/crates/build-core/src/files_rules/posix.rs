//! The rules' POSIX front (Linux's files, docs/dev/reference/sandbox.md, "The files slot"): a request's paths are absolute paths
//! as bytes (a home folder need not be UTF-8), matched byte for byte; `open`'s flags are checked and read as [`Wants`].
//! A service opens a decided path relative to its root's held folder ([`super::Roots::rest`]), so a path's text is all
//! that is checked here.
//!
//! A request's args: OPEN `[open's flags, mode, 0, 0]`, MKDIR `[0, mode, 0, 0]`, RENAME `[renameat2's flags, 0, 0, 0]`,
//! any other op all 0.

use super::{Ask, Form, Op, Refused, Req, Roots, Wants};

/// The POSIX form: [`norm`]'s paths, [`under`]'s match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Posix;

impl Form for Posix {
    type Path = Vec<u8>;
    const SEP: u8 = b'/';
    fn under(a: &[u8], b: &[u8]) -> bool {
        under(a, b)
    }
    fn top(p: &[u8]) -> bool {
        p == b"/"
    }
}

/// `open`'s flags, Linux's values (asm-generic, x86-64's: arm's differ in `O_DIRECTORY`, `O_NOFOLLOW`, `O_DIRECT` and
/// `O_LARGEFILE`, and a test holds them to the libc of the system built for).
pub mod o {
    /// The access mode's bits.
    pub const ACCMODE: u32 = 0o3;
    /// Read and write.
    pub const RDWR: u32 = 0o2;
    /// Write alone.
    pub const WRONLY: u32 = 0o1;
    /// Made when not there.
    pub const CREAT: u32 = 0o100;
    /// With `CREAT`: refused when there.
    pub const EXCL: u32 = 0o200;
    /// Never the controlling terminal.
    pub const NOCTTY: u32 = 0o400;
    /// Cut to nothing.
    pub const TRUNC: u32 = 0o1000;
    /// Writes at the end.
    pub const APPEND: u32 = 0o2000;
    /// No waiting.
    pub const NONBLOCK: u32 = 0o4000;
    /// Data written through.
    pub const DSYNC: u32 = 0o10000;
    /// Signal-driven I/O.
    pub const ASYNC: u32 = 0o20000;
    /// No page cache.
    pub const DIRECT: u32 = 0o40000;
    /// Large offsets (always, on 64 bits).
    pub const LARGEFILE: u32 = 0o100000;
    /// A folder alone.
    pub const DIRECTORY: u32 = 0o200000;
    /// The last part never a symlink followed.
    pub const NOFOLLOW: u32 = 0o400000;
    /// No access time written.
    pub const NOATIME: u32 = 0o1000000;
    /// Closed at an exec.
    pub const CLOEXEC: u32 = 0o2000000;
    /// `O_SYNC`'s own bit (with `DSYNC`).
    pub const SYNC: u32 = 0o4000000;
    /// A path's handle, no file opened.
    pub const PATH: u32 = 0o10000000;
    /// `O_TMPFILE`'s own bit (with `DIRECTORY`).
    pub const TMPFILE: u32 = 0o20000000;

    // (built for Linux: the table is its libc's, or the build stops; the_flags_are_this_system_s checks the rest)
    #[cfg(target_os = "linux")]
    const _: () = assert!(
        ACCMODE == libc::O_ACCMODE as u32
            && RDWR == libc::O_RDWR as u32
            && WRONLY == libc::O_WRONLY as u32
            && CREAT == libc::O_CREAT as u32
            && EXCL == libc::O_EXCL as u32
            && NOCTTY == libc::O_NOCTTY as u32
            && TRUNC == libc::O_TRUNC as u32
            && APPEND == libc::O_APPEND as u32
            && NONBLOCK == libc::O_NONBLOCK as u32
            && DSYNC == libc::O_DSYNC as u32
            && ASYNC == libc::O_ASYNC as u32
            && DIRECT == libc::O_DIRECT as u32
            && DIRECTORY == libc::O_DIRECTORY as u32
            && NOFOLLOW == libc::O_NOFOLLOW as u32
            && NOATIME == libc::O_NOATIME as u32
            && CLOEXEC == libc::O_CLOEXEC as u32
            && SYNC | DSYNC == libc::O_SYNC as u32
            && PATH == libc::O_PATH as u32
            && TMPFILE | DIRECTORY == libc::O_TMPFILE as u32,
        "files_rules::posix::o is not this system's open flags"
    );
}

/// The flags an open passes on: what the game's `open`, `fopen` and Rust's `std::fs` set. Not `O_PATH`, `O_TMPFILE`
/// (a file with no name, its folder's symlink made by `linkat` later), `O_ASYNC`, `O_NOATIME` nor a bit unknown.
pub const FLAGS_OK: u32 = o::ACCMODE
    | o::CREAT
    | o::EXCL
    | o::NOCTTY
    | o::TRUNC
    | o::APPEND
    | o::NONBLOCK
    | o::DSYNC
    | o::DIRECT
    | o::LARGEFILE
    | o::DIRECTORY
    | o::NOFOLLOW
    | o::CLOEXEC
    | o::SYNC;
/// A mode's bits a file or a folder is made with at most (no set-id, no sticky bit).
pub const MODE_OK: u32 = 0o777;
/// `renameat2`'s: refused when the target is there.
pub const RENAME_NOREPLACE: u32 = 1;

/// `p` in the POSIX form: absolute, with no empty, `.` or `..` part (so no doubled or trailing `/`), no NUL, at most
/// [`super::PATH_BYTES`]; bytes, UTF-8 or not. `/` alone is one too (no root is it).
#[must_use]
pub fn norm(p: &[u8]) -> Option<&[u8]> {
    if p.len() > super::PATH_BYTES || p.first() != Some(&b'/') || p.contains(&0) {
        return None;
    }
    if p == b"/" {
        return Some(p);
    }
    if p[1..].split(|&c| c == b'/').any(|s| s.is_empty() || s == b"." || s == b"..") {
        return None;
    }
    Some(p)
}

/// Whether `a` is `b` or under it, byte for byte (in [`norm`]'s form).
#[must_use]
pub fn under(a: &[u8], b: &[u8]) -> bool {
    a.starts_with(b) && (a.len() == b.len() || a[b.len()] == b'/' || b == b"/")
}

/// A path's parent's length (`/` itself: 0); its leaf is what follows past the `/`.
#[must_use]
pub fn parent_len(p: &[u8]) -> usize {
    match p.iter().rposition(|&c| c == b'/') {
        None => 0,
        Some(0) if p.len() > 1 => 1,
        Some(0) => 0,
        Some(k) => k,
    }
}

/// `open`'s flags read as wants: `None` for flags never passed on ([`FLAGS_OK`]; `O_TMPFILE` and `O_PATH` among
/// them), an access mode of 3, or `O_EXCL` without `O_CREAT`.
#[must_use]
pub fn wants(flags: u32) -> Option<Wants> {
    if flags & !FLAGS_OK != 0 || flags & o::EXCL != 0 && flags & o::CREAT == 0 {
        return None;
    }
    let mut w = match flags & o::ACCMODE {
        0 => Wants::READ,
        o::WRONLY => Wants::WRITE,
        o::RDWR => Wants::READ | Wants::WRITE,
        _ => return None,
    };
    for (bit, want) in [(o::CREAT, Wants::CREATE), (o::EXCL, Wants::NEW), (o::TRUNC, Wants::TRUNCATE)] {
        if flags & bit != 0 {
            w |= want;
        }
    }
    Some(w)
}

/// The decision on a POSIX request: its paths are the request's own (checked), the roots' and the args to pass on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    /// The path's root.
    pub root: usize,
    /// RENAME's target's root.
    pub to: Option<usize>,
    /// OPEN's flags ([`FLAGS_OK`]'s), RENAME's (0 or [`RENAME_NOREPLACE`]); 0 otherwise.
    pub flags: u32,
    /// The mode OPEN with `O_CREAT` or MKDIR makes with ([`MODE_OK`]'s); 0 otherwise.
    pub mode: u32,
}

/// The decision on a request: its paths in the POSIX form (`Policy` when not), its args checked (`Frame`: args no
/// call of the game's makes) and OPEN's read as its wants, then the rules' ([`super::decide`]).
pub fn decide(rs: &Roots<Posix>, q: &Req) -> Result<Decision, Refused> {
    let path = norm(&q.path).ok_or(Refused::Policy)?;
    let [flags, mode, a2, a3] = q.args;
    if a2 != 0 || a3 != 0 || mode & !MODE_OK != 0 {
        return Err(Refused::Frame);
    }
    let want = match q.op {
        Op::Open => {
            let w = wants(flags).ok_or(Refused::Frame)?;
            if mode != 0 && flags & o::CREAT == 0 {
                return Err(Refused::Frame);
            }
            w
        }
        Op::Mkdir if flags == 0 => Wants::default(),
        Op::Rename if mode == 0 && flags & !RENAME_NOREPLACE == 0 => Wants::default(),
        Op::Stat | Op::Delete | Op::Rmdir | Op::List if flags == 0 && mode == 0 => Wants::default(),
        _ => return Err(Refused::Frame),
    };
    let to = if q.op == Op::Rename { Some(norm(&q.path2).ok_or(Refused::Policy)?) } else { None };
    let d = super::decide(rs, &Ask { op: q.op, wants: want, path, to })?;
    Ok(Decision { root: d.root, to: d.to, flags, mode })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_rules::Access;

    fn q(op: Op, flags: u32, mode: u32, a: &[u8], b: &[u8]) -> Req {
        Req { op, args: [flags, mode, 0, 0], path: a.to_vec(), path2: b.to_vec() }
    }

    #[test]
    fn paths_take_the_posix_form() {
        for good in [&b"/"[..], b"/home/p/.local/share/Claysong", b"/home/p\xe9/x", b"/a/.hidden/..x/x.."] {
            assert_eq!(norm(good), Some(good), "{good:?}");
        }
        for bad in
            [&b""[..], b"home/p", b"./x", b"//x", b"/a//b", b"/a/", b"/a/./b", b"/a/../b", b"/a/..", b"/a/.", b"/a\0b"]
        {
            assert_eq!(norm(bad), None, "{bad:?}");
        }
        let long = |n: usize| std::iter::once(b'/').chain(std::iter::repeat_n(b'a', n)).collect::<Vec<u8>>();
        assert!(norm(&long(4095)).is_some() && norm(&long(4096)).is_none(), "4096 bytes at most");
        assert!(under(b"/h/G/a", b"/h/G") && under(b"/h/G", b"/h/G") && under(b"/x", b"/"));
        assert!(!under(b"/h/Gx", b"/h/G") && !under(b"/h/g/a", b"/h/G"), "no case folded");
        assert_eq!((parent_len(b"/a/b"), parent_len(b"/a"), parent_len(b"/")), (2, 1, 0));
    }

    #[test]
    fn open_s_flags_are_read_as_wants() {
        use o::*;
        assert_eq!(wants(0), Some(Wants::READ));
        assert_eq!(wants(CLOEXEC | NOFOLLOW | DIRECTORY | NONBLOCK | LARGEFILE | NOCTTY), Some(Wants::READ));
        assert_eq!(wants(WRONLY | APPEND), Some(Wants::WRITE), "fopen \"a\"");
        assert_eq!(wants(WRONLY | CREAT | TRUNC), Some(Wants::WRITE | Wants::CREATE | Wants::TRUNCATE), "fopen \"w\"");
        assert_eq!(wants(RDWR | CREAT | EXCL), Some(Wants::READ | Wants::WRITE | Wants::CREATE | Wants::NEW));
        assert_eq!(wants(TRUNC), Some(Wants::READ | Wants::TRUNCATE), "O_RDONLY | O_TRUNC still cuts");
        assert_eq!(wants(RDWR | DSYNC | SYNC | DIRECT), Some(Wants::READ | Wants::WRITE));
        for bad in [3, PATH, TMPFILE | DIRECTORY | RDWR, ASYNC, NOATIME, EXCL, 0o40000000, 0x8000_0000] {
            assert_eq!(wants(bad), None, "{bad:#o}");
        }
    }

    /// The table above is the libc's of the system built for (Linux on another architecture: these fail first).
    #[cfg(target_os = "linux")]
    #[test]
    fn the_flags_are_this_system_s() {
        let pairs = [
            (o::ACCMODE, libc::O_ACCMODE),
            (o::RDWR, libc::O_RDWR),
            (o::WRONLY, libc::O_WRONLY),
            (o::CREAT, libc::O_CREAT),
            (o::EXCL, libc::O_EXCL),
            (o::NOCTTY, libc::O_NOCTTY),
            (o::TRUNC, libc::O_TRUNC),
            (o::APPEND, libc::O_APPEND),
            (o::NONBLOCK, libc::O_NONBLOCK),
            (o::DSYNC, libc::O_DSYNC),
            (o::ASYNC, libc::O_ASYNC),
            (o::DIRECT, libc::O_DIRECT),
            (o::DIRECTORY, libc::O_DIRECTORY),
            (o::NOFOLLOW, libc::O_NOFOLLOW),
            (o::NOATIME, libc::O_NOATIME),
            (o::CLOEXEC, libc::O_CLOEXEC),
            (o::SYNC | o::DSYNC, libc::O_SYNC),
            (o::PATH, libc::O_PATH),
            (o::TMPFILE | o::DIRECTORY, libc::O_TMPFILE),
        ];
        for (ours, theirs) in pairs {
            assert_eq!(ours, theirs as u32, "{ours:#o}");
        }
        assert_eq!(RENAME_NOREPLACE, libc::RENAME_NOREPLACE);
        // (O_LARGEFILE: the kernel's 0o100000; 64-bit libcs call it 0, the kernel sets it on every open itself)
        const { assert!(libc::O_LARGEFILE == 0 || libc::O_LARGEFILE as u32 == o::LARGEFILE) };
    }

    #[test]
    fn posix_requests_decided() {
        let mut rs = Roots::<Posix>::default();
        for (p, a) in [
            (&b"/h/G"[..], Access::Read),
            (b"/h/G/cache", Access::Write),
            (b"/h/p\xe9/save", Access::Write),
            (b"/h/G/language.txt", Access::FileWrite),
        ] {
            assert!(rs.add(p.to_vec(), a));
        }
        let d = |op, flags, mode, a: &[u8], b: &[u8]| decide(&rs, &q(op, flags, mode, a, b));
        let open = |flags, mode, p: &[u8]| d(Op::Open, flags, mode, p, b"");
        let made = o::WRONLY | o::CREAT | o::TRUNC | o::CLOEXEC;
        assert_eq!(
            open(o::CLOEXEC, 0, b"/h/G/image.bin"),
            Ok(Decision { root: 0, to: None, flags: o::CLOEXEC, mode: 0 })
        );
        assert_eq!(open(o::RDWR, 0, b"/h/G/image.bin"), Err(Refused::Policy), "the game folder written");
        assert_eq!(open(made, 0o644, b"/h/G/cache/a").map(|d| (d.root, d.mode)), Ok((1, 0o644)));
        assert_eq!(open(made, 0o644, b"/h/p\xe9/save/s.sav").map(|d| d.root), Ok(2), "a folder's name not UTF-8");
        assert_eq!(open(o::RDWR, 0, b"/h/G/language.txt").map(|d| d.root), Ok(3), "written in place");
        assert_eq!(open(0, 0, b"/h/G/cache/../../../etc/passwd"), Err(Refused::Policy), "a .. part");
        assert_eq!(open(0, 0, b"/h/G//image.bin"), Err(Refused::Policy), "an empty part");
        assert_eq!(open(0, 0, b"/etc/passwd"), Err(Refused::Policy), "outside every root");
        assert_eq!(open(o::PATH, 0, b"/h/G/image.bin"), Err(Refused::Frame), "O_PATH");
        assert_eq!(open(o::TMPFILE | o::DIRECTORY | o::RDWR, 0o600, b"/h/G/cache"), Err(Refused::Frame), "O_TMPFILE");
        assert_eq!(open(0, 0o644, b"/h/G/image.bin"), Err(Refused::Frame), "a mode without O_CREAT");
        assert_eq!(open(made, 0o4755, b"/h/G/cache/a"), Err(Refused::Frame), "a set-id mode");
        assert!(d(Op::Mkdir, 0, 0o755, b"/h/G/cache/sub", b"").is_ok_and(|d| d.mode == 0o755));
        assert_eq!(d(Op::Mkdir, 1, 0o755, b"/h/G/cache/sub", b""), Err(Refused::Frame));
        for op in [Op::Stat, Op::Delete, Op::Rmdir, Op::List] {
            assert_eq!(d(op, 1, 0, b"/h/G/cache/a", b""), Err(Refused::Frame), "{op:?} with flags");
            assert_eq!(d(op, 0, 0o644, b"/h/G/cache/a", b""), Err(Refused::Frame), "{op:?} with a mode");
        }
        let mut extra = q(Op::Stat, 0, 0, b"/h/G", b"");
        extra.args[3] = 1;
        assert_eq!(decide(&rs, &extra), Err(Refused::Frame), "the last args set");
        let ren = d(Op::Rename, RENAME_NOREPLACE, 0, b"/h/G/cache/a.tmp", b"/h/p\xe9/save/a").unwrap();
        assert_eq!((ren.root, ren.to, ren.flags), (1, Some(2), RENAME_NOREPLACE));
        assert_eq!(d(Op::Rename, 2, 0, b"/h/G/cache/a", b"/h/G/cache/b"), Err(Refused::Frame), "RENAME_EXCHANGE");
        assert_eq!(d(Op::Rename, 0, 0, b"/h/G/cache/a", b"/h/G/cache/b/"), Err(Refused::Policy), "a target not whole");
        let deep = b"/h/G/cache/x/y";
        assert_eq!(rs.rest(1, deep), b"x/y");
    }
}
