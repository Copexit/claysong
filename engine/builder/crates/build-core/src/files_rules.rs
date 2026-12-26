//! The file service's rules (the game's file requests, type 13 on the files' connection; the game's client is
//! game/crates/longshot-game/src/builder_connection/files.rs), plain and tested on every system: a request's framing, the roots
//! the confined game may reach and what each op may do in each, the rate and the results (docs/dev/reference/sandbox.md,
//! "Windows"). The rules decide on an [`Ask`] that names no system: an op, what an open wants (read, write, create,
//! new, truncate, delete) and the paths in a front's form. Two fronts make one from a request:
//! - [`windows`]: a drive's or a share's path, CreateFileW's access, share, disposition and flags;
//! - [`posix`]: an absolute path as bytes, `open`'s flags and mode.
//!
//! The opening itself, as the player and never through a symlink, is the system's (`crate::files_windows`,
//! `crate::files_linux`).
//!
//! A request (a `FILE` frame's payload, little-endian), exactly [`HEAD`] bytes then the paths: `u8 op`, `u8 0`,
//! `u16 0`, four `u32` the system's own ([`Req::args`]: Windows CreateFileW's access (RENAME: 1 to replace), share,
//! disposition (1..5) and flags; POSIX `open`'s flags and mode (RENAME: `renameat2`'s flags), then 0, 0), `u16` the
//! path's bytes, `u16` path2's (RENAME's target; 0 otherwise), then the paths (absolute, no NUL; Windows' UTF-8).

pub mod posix;
pub mod windows;

/// The replies' results (game/game.h `GAME_BUILDER_OK`, `GAME_BUILDER_E_*`; builder_connection's slots.rs `result`).
pub mod result {
    /// Done.
    pub const OK: i32 = 0;
    /// The request broke the form: the connection is dropped.
    pub const FRAME: i32 = 1;
    /// Not allowed.
    pub const POLICY: i32 = 2;
    /// Nothing there.
    pub const NONE: i32 = 3;
    /// A limit reached.
    pub const BUSY: i32 = 4;
    /// Tried, and it failed.
    pub const FAILED: i32 = 5;
}

/// The ops (game/game.h `GAME_FILE_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Op {
    /// A file or a folder opened: a handle (Windows CreateFileW, POSIX `open`).
    Open = 1,
    /// What a path is (GetFileAttributesExW).
    Stat = 2,
    /// A folder made.
    Mkdir = 3,
    /// A file removed, never a folder.
    Delete = 4,
    /// An empty folder removed.
    Rmdir = 5,
    /// A rename within the roots.
    Rename = 6,
    /// A folder's handle, to list it only.
    List = 7,
}

impl Op {
    /// The op numbered `n`.
    #[must_use]
    pub fn of(n: u8) -> Option<Self> {
        [Self::Open, Self::Stat, Self::Mkdir, Self::Delete, Self::Rmdir, Self::Rename, Self::List]
            .into_iter()
            .find(|&o| o as u8 == n)
    }
}

/// A request's head.
pub const HEAD: usize = 24;
/// A path's bytes at most.
pub const PATH_BYTES: usize = 4096;

/// A request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Req {
    /// Its op.
    pub op: Op,
    /// The system's own: Windows `[access, share, disp, flags]` ([`windows::decide`]), POSIX `[flags, mode, 0, 0]`
    /// ([`posix::decide`]).
    pub args: [u32; 4],
    /// The path.
    pub path: Vec<u8>,
    /// RENAME's target, empty for any other op.
    pub path2: Vec<u8>,
}

fn le16(p: &[u8]) -> usize {
    usize::from(u16::from_le_bytes([p[0], p[1]]))
}
fn le32(p: &[u8]) -> u32 {
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}

impl Req {
    /// The request's bytes: `None` when a path is too long.
    #[must_use]
    pub fn put(&self) -> Option<Vec<u8>> {
        let (a, b) = (self.path.len(), self.path2.len());
        if a > PATH_BYTES || b > PATH_BYTES || HEAD + a + b > crate::frame::PAYLOAD_MAX {
            return None;
        }
        let mut out = vec![0u8; HEAD];
        out[0] = self.op as u8;
        for (i, v) in self.args.iter().enumerate() {
            out[4 + 4 * i..8 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        out[20..22].copy_from_slice(&(a as u16).to_le_bytes());
        out[22..24].copy_from_slice(&(b as u16).to_le_bytes());
        out.extend_from_slice(&self.path);
        out.extend_from_slice(&self.path2);
        Some(out)
    }

    /// A payload as a request: `None` when it breaks the form (an unknown op, a reserved byte set, lengths that are not
    /// what came, an empty path, a NUL, a second path where the op takes none or none where RENAME needs one). The
    /// paths' own form is the front's.
    #[must_use]
    pub fn parse(p: &[u8]) -> Option<Req> {
        if p.len() < HEAD || p[1] != 0 || p[2] != 0 || p[3] != 0 {
            return None;
        }
        let op = Op::of(p[0])?;
        let (a, b) = (le16(&p[20..]), le16(&p[22..]));
        if a == 0 || a > PATH_BYTES || b > PATH_BYTES || HEAD + a + b != p.len() {
            return None;
        }
        if (op == Op::Rename) != (b != 0) || p[HEAD..].contains(&0) {
            return None;
        }
        Some(Req {
            op,
            args: [le32(&p[4..]), le32(&p[8..]), le32(&p[12..]), le32(&p[16..])],
            path: p[HEAD..HEAD + a].to_vec(),
            path2: p[HEAD + a..].to_vec(),
        })
    }
}

/// What a root allows (on Windows a grant's too, [`crate::sandbox_windows`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// A folder: read and listed, and what is in it.
    Read,
    /// A folder: what is in it made, written, removed and renamed; the folder itself kept.
    Write,
    /// One file: read and written in place, never removed.
    FileWrite,
    /// One file: read.
    FileRead,
}

impl Access {
    /// Its name in the record and the plan.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::FileWrite => "file-write",
            Self::FileRead => "file-read",
        }
    }
    /// The one `name` names.
    #[must_use]
    pub fn of(name: &str) -> Option<Self> {
        [Self::Read, Self::Write, Self::FileWrite, Self::FileRead].into_iter().find(|a| a.name() == name)
    }
    /// Whether it is a file's.
    #[must_use]
    pub fn is_file(self) -> bool {
        matches!(self, Self::FileWrite | Self::FileRead)
    }
}

/// What an open wants, a bit each: its front's reading of the system's request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wants(pub u8);

impl Wants {
    /// The file's bytes or a folder's names read.
    pub const READ: Self = Self(1);
    /// The file's bytes or its attributes written.
    pub const WRITE: Self = Self(2);
    /// Made when it is not there.
    pub const CREATE: Self = Self(4);
    /// Made, and refused when it is there.
    pub const NEW: Self = Self(8);
    /// Its bytes cut to none.
    pub const TRUNCATE: Self = Self(16);
    /// Removed (Windows' `DELETE` access or delete-on-close).
    pub const DELETE: Self = Self(32);
    /// Anything but reading.
    pub const CHANGES: Self = Self(2 | 4 | 8 | 16 | 32);

    /// Whether any of `w` is wanted.
    #[must_use]
    pub fn any(self, w: Self) -> bool {
        self.0 & w.0 != 0
    }
}

impl core::ops::BitOr for Wants {
    type Output = Self;
    fn bitor(self, w: Self) -> Self {
        Self(self.0 | w.0)
    }
}
impl core::ops::BitOrAssign for Wants {
    fn bitor_assign(&mut self, w: Self) {
        self.0 |= w.0;
    }
}

/// A system's path form: what a front's paths are and how one holds another.
pub trait Form {
    /// A path in this form, whole and normalised by the front.
    type Path: AsRef<[u8]> + Clone + core::fmt::Debug + PartialEq + Eq;
    /// The separator between two parts.
    const SEP: u8;
    /// Whether `a` is `b` or under it.
    fn under(a: &[u8], b: &[u8]) -> bool;
    /// Whether `p` is the top of a file system (a drive's root, `/`), never a root.
    fn top(p: &[u8]) -> bool;
}

/// One root: its path and what it allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root<P> {
    /// In the front's form.
    pub path: P,
    /// What it allows.
    pub access: Access,
}

/// The folders the game writes in its game folder, roots written on both systems (an organized folder's diagnostics,
/// `logs` and the performance summaries, in `diagnostics/`). Not `user`: a user folder that is the game folder's (or a
/// symlink there) is served as a user folder, written in [`USER_SUBDIRS`] alone, never whole (the launcher's `launcher/`
/// in it). Not
/// `bug-reports`: the crash records and the Bug report are the builder's (crate::crash_block, build_driver::bug_report);
/// `logs` for the diagnostic files a switch writes, the run's log itself being the builder's (crate::game_log).
pub const GAME_SUBDIRS: [&str; 5] = ["cache", "logs", "modcache", "perf_pending", "perf_sent"];
/// The folders the game writes in the user folder, roots written on both systems (the saves and their work copies, the
/// script mods' stores, the recordings, the mods' screenshots (`gfx.screenshot`), and the `logs` and `modcache` a
/// launcher's `--user` layout has).
pub const USER_SUBDIRS: [&str; 10] =
    ["save", "save-work", "temp", "cache", "nfc", "recordings", "logs", "modcache", "modstore", "screenshots"];
/// Of [`GAME_SUBDIRS`], those an organized game folder keeps in `diagnostics/`.
pub const DIAGNOSTICS: [&str; 3] = ["logs", "perf_pending", "perf_sent"];
/// The diagnostic switches that name a folder the game writes in (made first), roots written on both systems when the
/// folder is narrow (never the home, a drive's or the system's root, a system folder, nor at or above the game folder).
/// And the test mode's results' folder (`HOS_MOD_TESTS_OUT`, `dev.py game-tests`' run folder).
pub const SWITCH_DIRS: [&str; 6] =
    ["RX_VK_SHOTS", "HOS_PROFILE_DIR", "HOS_SHADER_DUMP", "RX_VK_DUMP", "RX_VK_HANG_DUMP", "HOS_MOD_TESTS_OUT"];
/// The diagnostic switches that name a file the game writes: its folder a root written on both systems, as
/// [`SWITCH_DIRS`]'.
pub const SWITCH_FILES: [&str; 7] = [
    "RX_VK_FRAME_LOG",
    "RX_VK_FRAMELOG",
    "HOS_SAMPLE_FILE",
    "HOS_SAMPLE_ALL",
    "HOS_AUDIO_DUMP",
    "HOS_CHAIN",
    "HOS_PRESENT_TRACE",
];
/// The builder's shader and pipeline caches' folder for the game it plays (build_driver::shaders::SHADER_CACHE_VAR:
/// `<the builder's cache>/shaders/<translator stamp>/<driver>`, gpu/vk/vk_paths.h shader_cache_dir), a root written on
/// both systems.
pub const SHADER_CACHE: &str = "LONGSHOT_SHADER_CACHE";
/// The single files the game writes whole in the user folder, roots on both systems (with their stand-ins,
/// [`STAND_IN`]): the mods' items journal and the mouse's sensitivity (host/nn_hid.c, with `HOS_MOUSE_SENS`). None in
/// the game folder: the game reads a `language.txt` a build from before left there and writes none (host/nn_applet.c).
pub const USER_FILES: [&str; 2] = ["claysong_mod_items.txt", "mouse_sens.txt"];

/// The roots, at most this many.
pub const ROOTS_MAX: usize = 48;

/// A file written in place's stand-in, its path and this: the file written whole beside it, then moved over it
/// (host/hos_atomic_file.h `HOS_AF_NEW`). A [`Access::FileWrite`] root holds its own stand-in too.
pub const STAND_IN: &[u8] = b".hosnew";

/// Whether `path` is the stand-in of the file `file` ([`STAND_IN`]), as form `F` matches paths.
fn stand_in_of<F: Form>(path: &[u8], file: &[u8]) -> bool {
    path.len() == file.len() + STAND_IN.len()
        && path.ends_with(STAND_IN)
        && F::under(&path[..file.len()], file)
        && F::under(file, &path[..file.len()])
}

/// The roots the confined game may reach, in form `F`. A service keeps what it holds of each (Windows its real path,
/// Linux its folder's descriptor) beside them, by index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roots<F: Form>(pub Vec<Root<F::Path>>);

impl<F: Form> Default for Roots<F> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<F: Form> Roots<F> {
    /// A root added (a path in the front's form): never a file system's top; `false` when refused.
    pub fn add(&mut self, path: F::Path, access: Access) -> bool {
        if self.0.len() >= ROOTS_MAX || F::top(path.as_ref()) {
            return false;
        }
        self.0.push(Root { path, access });
        true
    }

    /// The root a normalised path is in: the longest that holds it (a file root holds itself alone, and a file written
    /// in place its [`STAND_IN`] too).
    #[must_use]
    pub fn of(&self, path: &[u8]) -> Option<usize> {
        let mut best: Option<(usize, usize)> = None;
        for (i, r) in self.0.iter().enumerate() {
            let rp = r.path.as_ref();
            let holds = if r.access.is_file() {
                (F::under(path, rp) && F::under(rp, path))
                    || (r.access == Access::FileWrite && stand_in_of::<F>(path, rp))
            } else {
                F::under(path, rp)
            };
            if holds && best.is_none_or(|(_, n)| rp.len() > n) {
                best = Some((i, rp.len()));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Whether `path` (in root `root`) is that file root's [`STAND_IN`], not the file itself.
    #[must_use]
    pub fn is_stand_in(&self, root: usize, path: &[u8]) -> bool {
        let r = &self.0[root];
        r.access == Access::FileWrite && stand_in_of::<F>(path, r.path.as_ref())
    }

    /// The part of `path` (in root `root`) below the root's own path, with no leading separator: empty for the root
    /// itself, a folder root's own folder or a file root (a service opens those from what it holds: the folder as
    /// `.`, a file root as its own folder's descriptor and its name). What a service opens relative to the root's folder.
    #[must_use]
    pub fn rest<'a>(&self, root: usize, path: &'a [u8]) -> &'a [u8] {
        let rest = path.get(self.0[root].path.as_ref().len()..).unwrap_or_default();
        rest.strip_prefix(&[F::SEP]).unwrap_or(rest)
    }
}

/// An OS-neutral request, as a front made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ask<'a> {
    /// Its op.
    pub op: Op,
    /// OPEN's wants (none for the other ops: theirs is the op's own).
    pub wants: Wants,
    /// The path, in the front's form.
    pub path: &'a [u8],
    /// RENAME's target, in the front's form.
    pub to: Option<&'a [u8]>,
}

/// Why a request is not done (`Policy`: the game's access denied; `Frame`: a request the system's own call never
/// makes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Outside what the roots allow.
    Policy,
    /// Not a request the system's call makes.
    Frame,
}

/// The rules' decision: the roots the paths are in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    /// The path's root.
    pub root: usize,
    /// RENAME's target's root.
    pub to: Option<usize>,
}

/// The decision on an ask: its path's root (the longest that holds it), and what the op may do there.
/// - OPEN: a read root (a folder or a file) is read alone; a file written in place is never removed; a write root's
///   own folder is never removed nor made new; a file written in place's stand-in anything.
/// - STAT, LIST: any root.
/// - MKDIR, RMDIR: below a write root's folder alone; DELETE there, or a stand-in.
/// - RENAME: from below a write root's folder to below one's (the same or another), or a stand-in onto its own file.
pub fn decide<F: Form>(rs: &Roots<F>, a: &Ask<'_>) -> Result<Decision, Refused> {
    let root = rs.of(a.path).ok_or(Refused::Policy)?;
    let r = &rs.0[root];
    let below_write = |r: &Root<F::Path>, p: &[u8]| r.access == Access::Write && !F::under(r.path.as_ref(), p);
    let stand_in = rs.is_stand_in(root, a.path);
    let ok = Ok(Decision { root, to: None });
    match a.op {
        Op::Open => {
            let w = a.wants;
            let refused = match r.access {
                Access::Read | Access::FileRead => w.any(Wants::CHANGES),
                Access::FileWrite => !stand_in && w.any(Wants::DELETE),
                Access::Write => F::under(r.path.as_ref(), a.path) && w.any(Wants::DELETE | Wants::NEW),
            };
            if refused { Err(Refused::Policy) } else { ok }
        }
        Op::Stat | Op::List => ok,
        Op::Delete if stand_in => ok,
        Op::Mkdir | Op::Delete | Op::Rmdir => {
            if below_write(r, a.path) {
                ok
            } else {
                Err(Refused::Policy)
            }
        }
        Op::Rename => {
            let to = a.to.ok_or(Refused::Frame)?;
            if stand_in {
                // (onto its own file alone: the file written whole)
                let own = r.path.as_ref();
                return if F::under(to, own) && F::under(own, to) {
                    Ok(Decision { root, to: Some(root) })
                } else {
                    Err(Refused::Policy)
                };
            }
            if !below_write(r, a.path) {
                return Err(Refused::Policy);
            }
            let root2 = rs.of(to).ok_or(Refused::Policy)?;
            if !below_write(&rs.0[root2], to) {
                return Err(Refused::Policy);
            }
            Ok(Decision { root, to: Some(root2) })
        }
    }
}

/// A token bucket of requests: [`BURST`] at once, [`PER_S`] more a second.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rate {
    tokens: f64,
    at_ms: u64,
    started: bool,
}
/// Requests at once.
pub const BURST: f64 = 4096.0;
/// Requests a second.
pub const PER_S: f64 = 2000.0;

impl Rate {
    /// One request taken at `now_ms`: `false` past the rate.
    pub fn take(&mut self, now_ms: u64) -> bool {
        if !self.started {
            *self = Rate { tokens: BURST, at_ms: now_ms, started: true };
        }
        if now_ms > self.at_ms {
            self.tokens = (self.tokens + (now_ms - self.at_ms) as f64 * (PER_S / 1000.0)).min(BURST);
            self.at_ms = now_ms;
        }
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_parses_back_and_a_broken_one_does_not() {
        let q = Req {
            op: Op::Rename,
            args: [1, 0, 0, 0],
            path: br"C:\G\cache\a.tmp".to_vec(),
            path2: br"C:\G\cache\a".to_vec(),
        };
        let b = q.put().unwrap();
        assert_eq!(&b[..8], &[6, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(Req::parse(&b), Some(q.clone()));
        assert!(Req::parse(&b[..HEAD - 1]).is_none() && Req::parse(&b[..b.len() - 1]).is_none());
        let mut bad = b.clone();
        bad[1] = 1;
        assert!(Req::parse(&bad).is_none(), "a reserved byte");
        let mut bad = b.clone();
        bad[0] = 8;
        assert!(Req::parse(&bad).is_none(), "an op past the last");
        bad[0] = 0;
        assert!(Req::parse(&bad).is_none(), "op 0");
        let open = Req { op: Op::Open, path2: br"C:\x".to_vec(), ..q.clone() };
        assert!(Req::parse(&open.put().unwrap()).is_none(), "a second path on an open");
        let lone = Req { path2: Vec::new(), ..q.clone() };
        assert!(Req::parse(&lone.put().unwrap()).is_none(), "a rename with no target");
        let mut nul = Req { op: Op::Open, path2: Vec::new(), ..q.clone() }.put().unwrap();
        nul[HEAD + 2] = 0;
        assert!(Req::parse(&nul).is_none(), "a NUL in the path");
        let bytes = Req { op: Op::Open, args: [0; 4], path: b"/home/p\xff/x".to_vec(), path2: Vec::new() };
        assert_eq!(Req::parse(&bytes.put().unwrap()), Some(bytes), "a path's bytes, UTF-8 or not");
        let long = Req { op: Op::Open, args: [0; 4], path: vec![b'a'; PATH_BYTES + 1], path2: Vec::new() };
        assert!(long.put().is_none());
    }

    #[test]
    fn the_rate_lets_a_burst_through_then_refills() {
        let mut r = Rate::default();
        assert!((0..4096).all(|_| r.take(1000)));
        assert!(!r.take(1000));
        assert!(r.take(1001) && r.take(1001) && !r.take(1001));
        assert!(!r.take(10), "time going back refills nothing");
        assert_eq!((0..10000).filter(|_| r.take(1_000_000)).count(), 4096, "never past the burst");
    }

    /// Each rule once, against both fronts: the same roots (a game folder read, its cache written, a list file read, a
    /// settings file written in place) in each front's form, the same asks.
    fn each_rule<F: Form>(rs: &Roots<F>, at: impl Fn(&str) -> Vec<u8>) {
        let d = |op, wants, p: &str, to: Option<&str>| {
            let (p, to) = (at(p), to.map(&at));
            decide(rs, &Ask { op, wants, path: &p, to: to.as_deref() })
        };
        let none = Wants::default();
        let (r, w, c, n, t, x) = (Wants::READ, Wants::WRITE, Wants::CREATE, Wants::NEW, Wants::TRUNCATE, Wants::DELETE);
        assert_eq!(d(Op::Open, r, "G/image.bin", None).map(|d| d.root), Ok(0), "a read root is read");
        assert_eq!(d(Op::Open, r, "G/cache/a", None).map(|d| d.root), Ok(1), "the longest root");
        for change in [w, c, c | n, t, x] {
            assert_eq!(d(Op::Open, r | change, "G/image.bin", None), Err(Refused::Policy), "{change:?}, a read root");
            assert_eq!(d(Op::Open, change, "U/list", None), Err(Refused::Policy), "{change:?}, a read file");
        }
        assert!(d(Op::Open, r | w | c | t, "G/cache/a", None).is_ok() && d(Op::Open, w | x, "G/cache/a", None).is_ok());
        assert!(d(Op::Open, c | n | w, "G/cache/a", None).is_ok(), "a new file below the written root");
        assert_eq!(d(Op::Open, x, "G/cache", None), Err(Refused::Policy), "the written root itself removed");
        assert_eq!(d(Op::Open, c | n, "G/cache", None), Err(Refused::Policy), "the written root itself made new");
        assert!(d(Op::Open, r | c, "G/cache", None).is_ok(), "the written root opened");
        assert!(d(Op::Open, r | w | c | n | t, "U/settings", None).is_ok(), "a file written in place");
        assert_eq!(d(Op::Open, w | x, "U/settings", None), Err(Refused::Policy), "and never removed");
        assert_eq!(d(Op::Open, r, "U/list/x", None), Err(Refused::Policy), "a file root holds itself alone");
        assert_eq!(d(Op::Open, r, "Gx/a", None), Err(Refused::Policy), "a sibling with a root's prefix");
        assert_eq!(d(Op::Open, r, "elsewhere", None), Err(Refused::Policy), "outside every root");
        for op in [Op::Stat, Op::List] {
            assert!(d(op, none, "G", None).is_ok() && d(op, none, "U/list", None).is_ok(), "{op:?}");
        }
        for op in [Op::Mkdir, Op::Delete, Op::Rmdir] {
            assert!(d(op, none, "G/cache/sub", None).is_ok(), "{op:?} below the written root");
            for p in ["G/cache", "G/sub", "U/settings", "elsewhere"] {
                assert_eq!(d(op, none, p, None), Err(Refused::Policy), "{op:?} {p}");
            }
        }
        let ren = |a: &str, b: &str| d(Op::Rename, none, a, Some(b));
        assert_eq!(ren("G/cache/a.tmp", "G/cache/a"), Ok(Decision { root: 1, to: Some(1) }));
        for (a, b) in [
            ("G/cache/a", "G/a"),
            ("G/cache/a", "elsewhere"),
            ("G/cache/a", "U/settings"),
            ("G/cache/a", "G/cache"),
            ("G/a", "G/cache/a"),
            ("G/cache", "G/cache/x"),
        ] {
            assert_eq!(ren(a, b), Err(Refused::Policy), "rename {a} onto {b}");
        }
        assert_eq!(d(Op::Rename, none, "G/cache/a", None), Err(Refused::Frame), "a rename with no target");
        // (a file written in place's stand-in: made, written, removed, and moved over its own file alone)
        let si = "U/settings.hosnew";
        assert_eq!(d(Op::Open, w | c | t, si, None).map(|d| d.root), Ok(3), "the stand-in made");
        assert!(d(Op::Open, w | c | n, si, None).is_ok() && d(Op::Delete, none, si, None).is_ok());
        assert_eq!(ren(si, "U/settings"), Ok(Decision { root: 3, to: Some(3) }), "moved over its file");
        for to in ["U/list", "G/cache/x", "U/settings.other", "elsewhere"] {
            assert_eq!(ren(si, to), Err(Refused::Policy), "the stand-in onto {to}");
        }
        assert_eq!(ren("G/cache/a", "U/settings"), Err(Refused::Policy), "another file over the file in place");
        for other in ["U/list.hosnew", "U/settings.hosnew2", "U/settings.new", "U/settingshosnew"] {
            assert_eq!(d(Op::Open, w | c, other, None), Err(Refused::Policy), "{other}");
        }
        assert_eq!(d(Op::Mkdir, none, si, None), Err(Refused::Policy), "no folder at a stand-in");
        assert_eq!(d(Op::Delete, none, "U/settings", None), Err(Refused::Policy), "the file itself never removed");
        let deep = at("G/cache/x/y");
        let i = rs.of(&deep).unwrap();
        assert_eq!(rs.rest(i, &deep), [b'x', F::SEP, b'y'], "what is opened from the root's folder");
        assert!(rs.rest(i, &at("G/cache")).is_empty(), "the root itself");
    }

    const ROOTS: [(&str, Access); 4] = [
        ("G", Access::Read),
        ("G/cache", Access::Write),
        ("U/list", Access::FileRead),
        ("U/settings", Access::FileWrite),
    ];

    #[test]
    fn each_rule_holds_in_the_windows_form() {
        let at = |p: &str| format!(r"D:\{}", p.replace('/', r"\")).as_bytes().to_vec();
        let mut rs = Roots::<windows::Windows>::default();
        assert!(!rs.add(r"C:\".into(), Access::Read), "a drive's root never a root");
        for (p, a) in ROOTS {
            assert!(rs.add(String::from_utf8(at(p)).unwrap(), a));
        }
        each_rule(&rs, at);
    }

    #[test]
    fn each_rule_holds_in_the_posix_form() {
        let at = |p: &str| format!("/h/{p}").into_bytes();
        let mut rs = Roots::<posix::Posix>::default();
        assert!(!rs.add(b"/".to_vec(), Access::Read), "/ never a root");
        for (p, a) in ROOTS {
            assert!(rs.add(at(p), a));
        }
        each_rule(&rs, at);
    }

    #[test]
    fn roots_are_at_most_their_max() {
        let mut rs = Roots::<posix::Posix>::default();
        assert!((0..ROOTS_MAX).all(|i| rs.add(format!("/r{i}").into_bytes(), Access::Read)));
        assert!(!rs.add(b"/one-more".to_vec(), Access::Read));
    }
}
