//! The game's Landlock confinement, applied by the builder (Linux): the rules, made here (the game makes none), and
//! applied between the fork and the game's exec (docs/dev/reference/sandbox.md, "Who confines the game").
//!
//! - **The plan** ([`mode_of`], [`AbiPlan`], [`rules`]): `HOS_SANDBOX`'s words, what each Landlock ABI handles, and the
//!   rules for the folders and files the game uses (host/sandbox_plan.h keeps only what the game reads itself: the
//!   mode, the ABI plan, the gate and the held reason, the seccomp filter).
//! - **The input** ([`gather`]): the folders found as host/sandbox_linux.c finds them, from the game's environment and
//!   arguments, the folders and files it writes made first (a rule names what is there).
//! - **The confinement** ([`confine`]): from ABI 1. The ruleset is made and every rule added in the builder before
//!   the fork (adding rules restricts nobody); between the fork and the exec the child only sets `no_new_privs` and
//!   calls `landlock_restrict_self`, both async-signal-safe system calls. Below ABI 9 the private folders
//!   ([`crate::private_folders`]: a user and mount namespace, made before Landlock, which forbids a mount once in
//!   place) come first in the same child. The game no longer confines itself: when anything here fails, its files
//!   stay open and the game adds only its seccomp filter (a player's script then waits).
//! - **No broker process**: what the confined game cannot do itself (mods' network, links, downloads, summaries, the
//!   trust file) is the builder's, over the game's channel (build_driver::game_ops, build_driver::net).
//!   The session bus is not the game's at all: the builder holds the screen saver off and tells GameMode itself
//!   ([`crate::session_bus`]).
//!
//! The game is told the ABI in `hello`'s answer (crate::channel::Start's `landlock`, with the private folders' status);
//! it checks with the kernel that it is confined and only adds its seccomp filter (host/sandbox_linux.c
//! builder_confined).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::files_rules::Access;

/// Landlock's file rights (the kernel's `LANDLOCK_ACCESS_FS_*`).
pub const FS_EXECUTE: u64 = 1 << 0;
#[allow(missing_docs)]
pub const FS_WRITE_FILE: u64 = 1 << 1;
#[allow(missing_docs)]
pub const FS_READ_FILE: u64 = 1 << 2;
#[allow(missing_docs)]
pub const FS_READ_DIR: u64 = 1 << 3;
#[allow(missing_docs)]
pub const FS_REMOVE_DIR: u64 = 1 << 4;
#[allow(missing_docs)]
pub const FS_REMOVE_FILE: u64 = 1 << 5;
#[allow(missing_docs)]
pub const FS_MAKE_CHAR: u64 = 1 << 6;
#[allow(missing_docs)]
pub const FS_MAKE_DIR: u64 = 1 << 7;
#[allow(missing_docs)]
pub const FS_MAKE_REG: u64 = 1 << 8;
#[allow(missing_docs)]
pub const FS_MAKE_SOCK: u64 = 1 << 9;
#[allow(missing_docs)]
pub const FS_MAKE_FIFO: u64 = 1 << 10;
#[allow(missing_docs)]
pub const FS_MAKE_BLOCK: u64 = 1 << 11;
#[allow(missing_docs)]
pub const FS_MAKE_SYM: u64 = 1 << 12;
#[allow(missing_docs)]
pub const FS_REFER: u64 = 1 << 13;
#[allow(missing_docs)]
pub const FS_TRUNCATE: u64 = 1 << 14;
#[allow(missing_docs)]
pub const FS_IOCTL_DEV: u64 = 1 << 15;
#[allow(missing_docs)]
pub const FS_RESOLVE_UNIX: u64 = 1 << 16;
/// TCP bind and connect (ABI 4).
pub const NET_TCP: u64 = 0b11;
/// Abstract UNIX sockets kept inside the domain (scoped).
pub const SCOPE_ABSTRACT_UNIX: u64 = 1 << 0;
/// Signals kept inside the domain (scoped).
pub const SCOPE_SIGNAL: u64 = 1 << 1;
/// `landlock_restrict_self`'s TSYNC flag (ABI 8).
pub const RESTRICT_TSYNC: u32 = 1 << 3;
/// The newest ABI known: a newer kernel is asked for no more.
pub const ABI_KNOWN: i32 = 9;
/// The ABI from which no private folders are needed (RESOLVE_UNIX).
pub const ABI_BUILDER: i32 = 9;

/// The rights a rule on a file (not a folder) may carry.
pub const FILE_RIGHTS: u64 = FS_EXECUTE | FS_WRITE_FILE | FS_READ_FILE | FS_TRUNCATE | FS_IOCTL_DEV | FS_RESOLVE_UNIX;
const RO: u64 = FS_READ_FILE | FS_READ_DIR;
const RX: u64 = RO | FS_EXECUTE;
const RW: u64 =
    RO | FS_WRITE_FILE | FS_TRUNCATE | FS_MAKE_REG | FS_MAKE_DIR | FS_REMOVE_FILE | FS_REMOVE_DIR | FS_REFER;
const DEV: u64 = RO | FS_WRITE_FILE | FS_IOCTL_DEV;
const PROC: u64 = RO | FS_WRITE_FILE;
const RESOLVE: u64 = FS_RESOLVE_UNIX;
const PATH_MAX: usize = 4096;

/// The game's end of its pads connection (game/crates/longshot-game/src/builder_connection/pads.rs): the builder reads the pads
/// ([`crate::pads`], SDL3 in the builder), so the game opens no input device, confined or not ([`pads_slot`]).
pub const PADS_VAR: &str = "CLAYSONG_PADS_FD";
/// The game's end of its files connection (game/crates/longshot-game/src/builder_connection/files.rs): the player's
/// folders the builder serves ([`crate::files_linux`], [`served_roots`]).
pub const FILES_VAR: &str = "CLAYSONG_FILES_FD";
/// How many times a run's game may have one of its connections made again.
const RECONNECTS_MAX: u32 = 64;

/// What a pads connection made again needs: the game's program folder (SDL3's fallback) and its `SDL_*` switches.
struct PadsRun {
    /// Its start's own number: a slot dropped ends its own run alone, never a later start's.
    id: u64,
    program_dir: Option<PathBuf>,
    switches: Vec<(String, String)>,
    made: u32,
    began: std::time::Instant,
}
static PADS_RUN: std::sync::Mutex<Option<PadsRun>> = std::sync::Mutex::new(None);
static PADS_RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// (tests' starts: no SDL started in the builder for them, [`serve_no_pads`])
static NO_PADS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// For tests that start a game through the builder: its pads are not served (the builder's end closed at once), so
/// no test run loads SDL3. The game end is still given.
#[doc(hidden)]
pub fn serve_no_pads() {
    NO_PADS.store(true, std::sync::atomic::Ordering::Relaxed);
}
/// What a files connection made again needs: the run's service and how many were made.
static FILES_RUN: std::sync::Mutex<Option<(std::sync::Arc<crate::files_linux::Service>, u32)>> =
    std::sync::Mutex::new(None);

/// A `SOCK_SEQPACKET` pair, both ends close-on-exec: the builder's, the game's.
#[allow(unsafe_code)]
fn seqpacket_pair() -> std::io::Result<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let mut sv = [-1i32; 2];
    // SAFETY: socketpair writes two new descriptors, owned below.
    if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, sv.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both new and owned by nothing else.
    Ok(unsafe { (OwnedFd::from_raw_fd(sv[0]), OwnedFd::from_raw_fd(sv[1])) })
}

/// The builder's end of a pads connection served on a thread of its own, until the game's end closes.
fn serve_pads(
    ours: std::os::fd::OwnedFd,
    program_dir: Option<PathBuf>,
    switches: Vec<(String, String)>,
    began: std::time::Instant,
) {
    if cfg!(test) || NO_PADS.load(std::sync::atomic::Ordering::Relaxed) {
        return; // (a test's run: no SDL, the builder's end closed)
    }
    let spawned = std::thread::Builder::new().name("game-pads".into()).spawn(move || {
        let sdl = crate::pads::shared(program_dir.as_deref(), move || switches);
        crate::pads::serve_connection(std::fs::File::from(ours), sdl, began);
    });
    if let Err(e) = spawned {
        tracing::warn!("sandbox: the game's pads could not be served ({e})");
    }
}

/// The builder's end of a files connection served on a thread of its own, until the game's end closes.
fn serve_files(ours: std::os::fd::OwnedFd, files: std::sync::Arc<crate::files_linux::Service>) {
    let spawned = std::thread::Builder::new()
        .name("game-files".into())
        .spawn(move || crate::files_linux::serve_connection(ours, &files));
    if let Err(e) = spawned {
        tracing::warn!("sandbox: the game's files could not be served ({e})");
    }
}

/// The pads' slot of one start of the game: its end held until the game has it, and the run's pads served until it
/// ends (a `reconnect` made for it meanwhile).
pub struct PadsSlot {
    game: Option<std::os::fd::OwnedFd>,
    id: u64,
}

impl PadsSlot {
    /// The game started: the builder's copy of its end closed (the game's closing is the connection's end).
    pub fn started(&mut self) {
        self.game = None;
    }
}

impl Drop for PadsSlot {
    fn drop(&mut self) {
        // (the run is over: no pads connection is made again for it; a later start's run, if one began meanwhile,
        // stays)
        let mut run = PADS_RUN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if run.as_ref().is_some_and(|r| r.id == self.id) {
            *run = None;
        }
    }
}

/// The pads served to the game `cmd` starts, every start but the shader preparation's, confined or not
/// (`HOS_SANDBOX=0`, no Landlock, a confinement that failed): the builder reads them ([`crate::pads`], the Steam Deck's
/// own sensors with them), the game is given its end of a `SOCK_SEQPACKET` pair in [`PADS_VAR`], kept across the exec.
/// `None` (said in the log): none could be made, and the game sees no controllers.
#[must_use]
#[allow(unsafe_code)]
pub fn pads_slot(cmd: &mut std::process::Command) -> Option<PadsSlot> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let args: Vec<OsString> = cmd.get_args().map(OsStr::to_owned).collect();
    if prepare_run(&args) {
        return None; // (the preparation runs no game)
    }
    let began = std::time::Instant::now();
    let switches = crate::control::pad_switches(cmd);
    let program_dir = Path::new(cmd.get_program()).parent().map(Path::to_path_buf);
    let (ours, theirs) = match seqpacket_pair() {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("pads: the game's pads' connection could not be made ({e}): it sees no controllers");
            return None;
        }
    };
    serve_pads(ours, program_dir.clone(), switches.clone(), began);
    let id = PADS_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    *PADS_RUN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some(PadsRun { id, program_dir, switches, made: 0, began });
    let fd = theirs.as_raw_fd();
    cmd.env(PADS_VAR, fd.to_string());
    // SAFETY: the closure runs in the child between fork and exec and makes one async-signal-safe call (fcntl) on a
    // copied integer.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Some(PadsSlot { game: Some(theirs), id })
}

/// The game's `reconnect` of its pads or files connection (`slot`, the channel's op, build_driver::channel): a new
/// pair, the builder's end served, the game's returned (sent beside the reply). `Err` why not.
pub fn reconnect(slot: &str) -> Result<std::os::fd::OwnedFd, String> {
    let too_many = || "the game's connection was made again too many times".to_string();
    match slot {
        "pads" => {
            let mut run = PADS_RUN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let r = run.as_mut().ok_or("no game's pads are served")?;
            if r.made >= RECONNECTS_MAX {
                return Err(too_many());
            }
            r.made += 1;
            let (ours, theirs) = seqpacket_pair().map_err(|e| e.to_string())?;
            serve_pads(ours, r.program_dir.clone(), r.switches.clone(), r.began);
            Ok(theirs)
        }
        "files" => {
            let mut run = FILES_RUN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let (files, made) = run.as_mut().ok_or("the game's files are not served")?;
            if *made >= RECONNECTS_MAX {
                return Err(too_many());
            }
            *made += 1;
            let (ours, theirs) = seqpacket_pair().map_err(|e| e.to_string())?;
            serve_files(ours, files.clone());
            Ok(theirs)
        }
        _ => Err("reconnect takes pads or files".into()),
    }
}

/// `HOS_SANDBOX`'s value, as host/sandbox_plan.h sbx_mode_of reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// 0, off, false, no (any case): not confined.
    Off,
    /// 1, on, true, yes.
    On,
    /// strict: the game does not start unconfined.
    Strict,
    /// Unset, empty or any other word: the default, confined.
    Auto,
}

/// Whether `args` are the builder's shader preparation (`--prepare-shaders` as the first argument, as
/// build_driver::shaders starts it, and as host/hos_main.c takes it): the one start that runs no game and is not
/// confined. Anywhere else in the arguments it is no such start.
#[must_use]
pub fn prepare_run<S: AsRef<OsStr>>(args: &[S]) -> bool {
    args.first().is_some_and(|a| a.as_ref() == "--prepare-shaders")
}

/// Whether a start that `cmd` makes may go on unconfined when its confinement could not be made or its confined
/// spawn failed: never under `HOS_SANDBOX=strict` (the real environment's, the command's first), but for the
/// shader preparation, which runs no game.
#[must_use]
pub fn may_start_unconfined(cmd: &std::process::Command) -> bool {
    let args: Vec<&OsStr> = cmd.get_args().collect();
    mode_of(var(&env_of(cmd), "HOS_SANDBOX")) != Mode::Strict || prepare_run(&args)
}

/// `HOS_SANDBOX`'s mode: a word of at most 15 characters, any case; anything else the default.
#[must_use]
pub fn mode_of(v: Option<&OsStr>) -> Mode {
    let Some(v) = v.filter(|v| !v.is_empty()) else { return Mode::Auto };
    let v = v.as_bytes();
    if v.len() > 15 {
        return Mode::Auto;
    }
    match v.to_ascii_lowercase().as_slice() {
        b"0" | b"off" | b"false" | b"no" => Mode::Off,
        b"1" | b"on" | b"true" | b"yes" => Mode::On,
        b"strict" => Mode::Strict,
        _ => Mode::Auto,
    }
}

/// What a Landlock ABI lets the game be restricted in (host/sandbox_plan.h SbxAbiPlan).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct AbiPlan {
    /// As the kernel said, capped at [`ABI_KNOWN`]; 0: no Landlock.
    pub abi: i32,
    /// The file rights handled.
    pub fs: u64,
    /// TCP, handled with no rule.
    pub net: u64,
    /// Scoped: signals (ABI 6), abstract sockets (ABI 9, or 6 with the private folders).
    pub scoped: u64,
    /// TSYNC from ABI 8.
    pub restrict_flags: u32,
    /// The private folders in place (below ABI 9 only).
    pub private_folders: bool,
}

impl AbiPlan {
    /// The plan for `abi` (as the kernel answered; 0 or less: none), with or without the private folders.
    #[must_use]
    pub fn new(abi: i32, private_folders: bool) -> Self {
        let mut p = Self::default();
        if abi < 1 {
            return p;
        }
        let abi = abi.min(ABI_KNOWN);
        p.abi = abi;
        p.private_folders = private_folders && abi < 9;
        p.fs = (1 << 13) - 1;
        if abi >= 2 {
            p.fs |= FS_REFER;
        }
        if abi >= 3 {
            p.fs |= FS_TRUNCATE;
        }
        if abi >= 4 {
            p.net = NET_TCP;
        }
        if abi >= 5 {
            p.fs |= FS_IOCTL_DEV;
        }
        if abi >= 6 {
            p.scoped |= SCOPE_SIGNAL;
        }
        if abi >= 8 {
            p.restrict_flags |= RESTRICT_TSYNC;
        }
        if abi >= 9 {
            p.fs |= FS_RESOLVE_UNIX;
            p.scoped |= SCOPE_ABSTRACT_UNIX;
        }
        if abi >= 6 && p.private_folders {
            p.scoped |= SCOPE_ABSTRACT_UNIX;
        }
        p
    }
}

// (what the game writes in a user folder and in its own: one list for both systems, the builder's roots)
pub use crate::files_rules::{GAME_SUBDIRS, USER_SUBDIRS};
const DEV_FILES: [&str; 5] = ["/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom"];
/// (no `/dev/input` or `/dev/bus/usb`: the builder reads the pads, crate::pads, and the game has no USB driver of its own
/// on Linux)
const DEV_DIRS: [&str; 4] = ["/dev/dri", "/dev/snd", "/dev/dma_heap", "/dev/nvidia-caps"];

/// Where one of [`GAME_SUBDIRS`] is: an organized folder's (#2708) diagnostics in `diagnostics/`.
#[must_use]
pub fn game_subdir(leaf: &str, organized: bool) -> String {
    if organized && crate::files_rules::DIAGNOSTICS.contains(&leaf) {
        format!("diagnostics/{leaf}")
    } else {
        leaf.to_string()
    }
}

/// The socket an OpenXR runtime's library reaches its service through .
#[must_use]
pub fn openxr_socket(library: &[u8]) -> Option<&'static str> {
    let name = library.rsplit(|&c| c == b'/').next().unwrap_or(library);
    [("libopenxr_monado.so", "monado_comp_ipc"), ("libopenxr_wivrn.so", "wivrn/comp_ipc")]
        .into_iter()
        .find(|(lib, _)| name.starts_with(lib.as_bytes()))
        .map(|(_, s)| s)
}

/// Whether a folder may be given whole to a switch's value: never the root, the home, a folder above it, nor a
/// system folder.
#[must_use]
pub fn folder_narrow(dir: &[u8], home: Option<&[u8]>) -> bool {
    let has = |needle: &[u8]| dir.windows(needle.len()).any(|w| w == needle);
    if dir.first() != Some(&b'/') || has(b"/../") || has(b"/./") {
        return false;
    }
    let dir = trim(dir);
    if dir.len() <= 1 {
        return false;
    }
    if let Some(home) = home.filter(|h| !h.is_empty()) {
        let home = trim(home);
        if dir.len() <= home.len() && home.starts_with(dir) && (dir.len() == home.len() || home[dir.len()] == b'/') {
            return false;
        }
    }
    const SYSTEM: [&str; 19] = [
        "/usr", "/etc", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/dev", "/proc", "/sys", "/run", "/var", "/opt",
        "/home", "/root", "/tmp", "/media", "/mnt", "/srv",
    ];
    !SYSTEM.iter().any(|s| s.as_bytes() == dir)
}

fn trim(p: &[u8]) -> &[u8] {
    let mut n = p.len();
    while n > 1 && p[n - 1] == b'/' {
        n -= 1;
    }
    &p[..n]
}

/// The folders and files the game uses. `None` or empty: not there.
#[derive(Clone, Debug, Default)]
#[allow(missing_docs)]
pub struct Input {
    pub home: Option<PathBuf>,
    pub xdg_cache_home: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub xdg_runtime_dir: Option<PathBuf>,
    pub game_dir: Option<PathBuf>,
    pub organized: bool,
    /// The program's own files: the executable and the shared objects beside it (`longshot_vk.so`, `game.so`, a
    /// renderer's upscaler), mapped by ld.so and `dlopen`; not the folder they are in, which holds the game's logs,
    /// caches and saves too.
    pub program_files: Vec<PathBuf>,
    pub user_dirs: Vec<PathBuf>,
    pub save_dir: Option<PathBuf>,
    pub writable_files: Vec<PathBuf>,
    pub read_only: Vec<PathBuf>,
    pub nup: Option<PathBuf>,
    pub writable: Vec<PathBuf>,
    pub mesa_cache_dir: Option<PathBuf>,
    pub nv_cache_dir: Option<PathBuf>,
    pub shader_store: Option<PathBuf>,
    pub nvidia: bool,
    pub dev_nodes: Vec<PathBuf>,
    pub vk_paths: Option<OsString>,
    pub ld_library_path: Option<OsString>,
    pub ld_preload: Option<OsString>,
    pub lib_dirs: Vec<PathBuf>,
    pub xauthority: Option<PathBuf>,
    pub wayland_display: Option<OsString>,
    pub pipewire_remote: Option<OsString>,
    pub pulse_server: Option<OsString>,
    pub runtime_entries: Vec<OsString>,
    pub steam: bool,
    pub openxr_manifests: Vec<PathBuf>,
    pub openxr_lib_dirs: Vec<PathBuf>,
    pub openxr_sockets: Vec<PathBuf>,
    /// The private temporary folder (TMPDIR): written by the libraries the game loads as by the game.
    pub tmp: Option<PathBuf>,
    /// Files and folders a library the game loads reads itself (DLSS's runtime, a Vulkan driver's or layer's file the
    /// environment names, Steam's runtime): rules, never served.
    pub lib_read: Vec<PathBuf>,
    /// Folders a library the game loads writes itself (Steam's Fossilize dumps): rules, never served.
    pub lib_write: Vec<PathBuf>,
}

/// A rule: a whole path and the rights given beneath it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// The path (no trailing `/` but the root's).
    pub path: PathBuf,
    /// The rights.
    pub access: u64,
    /// Why, for the log.
    pub why: &'static str,
}

struct Rules {
    list: Vec<Rule>,
    handled: u64,
    dropped: usize,
}

impl Rules {
    fn add(&mut self, path: Option<&[u8]>, access: u64, why: &'static str) {
        let access = access & self.handled;
        let Some(path) = path.filter(|p| !p.is_empty()) else { return };
        if access == 0 || path[0] != b'/' {
            return;
        }
        let path = trim(path);
        if path.len() >= PATH_MAX {
            self.dropped += 1;
            return;
        }
        if let Some(r) = self.list.iter_mut().find(|r| r.path.as_os_str().as_bytes() == path) {
            r.access |= access;
            return;
        }
        self.list.push(Rule { path: PathBuf::from(OsStr::from_bytes(path)), access, why });
    }
    fn add_p(&mut self, path: Option<&Path>, access: u64, why: &'static str) {
        self.add(path.map(|p| p.as_os_str().as_bytes()), access, why);
    }
    fn add_in(&mut self, dir: Option<&Path>, leaf: &[u8], access: u64, why: &'static str) {
        let Some(dir) = dir.map(|d| d.as_os_str().as_bytes()).filter(|d| !d.is_empty()) else { return };
        let mut p = dir.to_vec();
        if p.last() != Some(&b'/') {
            p.push(b'/');
        }
        p.extend_from_slice(leaf);
        if p.len() >= PATH_MAX {
            self.dropped += 1;
            return;
        }
        self.add(Some(&p), access, why);
    }
    fn add_list(&mut self, list: Option<&OsStr>, seps: &[u8], access: u64, why: &'static str) {
        for one in list.map(OsStr::as_bytes).unwrap_or_default().split(|c| seps.contains(c)) {
            if !one.is_empty() && one.len() < PATH_MAX {
                self.add(Some(one), access, why);
            }
        }
    }
}

/// The rules for `input`, masked to `handled` (an ABI's file rights), and how many were dropped (a path too long:
/// the applier refuses the whole set then).
#[must_use]
pub fn rules(input: &Input, handled: u64) -> (Vec<Rule>, usize) {
    let i = input;
    let mut r = Rules { list: Vec::new(), handled, dropped: 0 };

    for p in [
        "/usr",
        "/bin",
        "/sbin",
        "/lib",
        "/lib32",
        "/lib64",
        "/libx32",
        "/opt",
        "/nix/store",
        "/gnu/store",
        "/run/current-system",
        "/run/opengl-driver",
        "/run/opengl-driver-32",
        "/run/host",
        "/run/pressure-vessel",
        "/app",
        "/snap",
        "/var/lib/flatpak",
    ] {
        r.add(Some(p.as_bytes()), RX, "the system's programs and libraries");
    }
    r.add(Some(b"/etc"), RO, "the system's settings (the Vulkan loader's /etc/vulkan, fonts, ld.so.cache)");
    r.add(Some(b"/var/cache/fontconfig"), RO, "the system's font cache");
    r.add(Some(b"/sys"), RO, "the devices' descriptions (the GPUs' and the sound cards', which the drivers read)");
    r.add(Some(b"/run/udev"), RO, "udev's database of devices");
    r.add(Some(b"/proc"), PROC, "/proc: read; written where the kernel lets the user (its threads' names)");
    r.add(Some(b"/dev"), FS_READ_DIR, "/dev listed (no device opened by this rule)");
    for f in DEV_FILES {
        r.add(Some(f.as_bytes()), FS_READ_FILE | FS_WRITE_FILE, "a device file of no ioctl");
    }
    for d in DEV_DIRS {
        r.add(Some(d.as_bytes()), DEV, "devices of a class the game uses, with their ioctls");
    }
    for n in &i.dev_nodes {
        let b = n.as_os_str().as_bytes();
        let has = |s: &[u8]| b.windows(s.len()).any(|w| w == s);
        if b.starts_with(b"/dev/") && !has(b"uinput") && !has(b"tty") && !has(b"hidraw") {
            r.add(Some(b), DEV & FILE_RIGHTS, "a device the game uses (NVIDIA's, udmabuf)");
        }
    }
    if i.steam {
        r.add(Some(b"/dev/shm"), RW, "shared memory (the Steam overlay, Steam started the game)");
    }
    for f in &i.program_files {
        r.add_p(
            Some(f),
            RX & FILE_RIGHTS,
            "the program's own file (the executable, a shared object beside it: ld.so maps it)",
        );
    }
    for f in &i.lib_read {
        r.add_p(
            Some(f),
            RX,
            "read by a library the game loads (DLSS's runtime, a Vulkan driver's file, Steam's runtime)",
        );
    }
    for f in &i.lib_write {
        r.add_p(Some(f), RW, "written by a library the game loads (Steam's Fossilize dumps)");
    }
    r.add_p(i.tmp.as_deref(), RW, "the private temporary folder (TMPDIR)");
    r.add_in(i.xdg_data_home.as_deref(), b"claysong/ngx", RX, "DLSS's runtime");
    let base = i
        .xdg_cache_home
        .clone()
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| i.home.as_ref().filter(|h| !h.as_os_str().is_empty()).map(|h| h.join(".cache")));
    let base = base.as_deref();
    if i.mesa_cache_dir.is_some() {
        r.add_p(i.mesa_cache_dir.as_deref(), RW, "Mesa's shader cache (MESA_SHADER_CACHE_DIR)");
    } else {
        for m in ["mesa_shader_cache", "mesa_shader_cache_sf", "mesa_shader_cache_db"] {
            r.add_in(base, m.as_bytes(), RW, "Mesa's shader cache");
        }
    }
    r.add_in(base, b"AMD/VkCache", RW, "AMDVLK's shader cache");
    if i.nv_cache_dir.is_some() {
        r.add_p(i.nv_cache_dir.as_deref(), RW, "NVIDIA's shader cache (__GL_SHADER_DISK_CACHE_PATH)");
    } else if i.nvidia {
        r.add_in(base, b"nvidia", RW, "NVIDIA's shader cache");
        r.add_in(i.home.as_deref(), b".nv", RW, "NVIDIA's older shader cache");
    }
    r.add_in(i.xdg_data_home.as_deref(), b"vulkan", RO, "the user's Vulkan layers and drivers");
    r.add_in(i.xdg_config_home.as_deref(), b"vulkan", RO, "the user's Vulkan layers and drivers");
    r.add_in(i.xdg_config_home.as_deref(), b"MangoHud", RO, "MangoHud's settings");
    r.add_in(i.xdg_config_home.as_deref(), b"vkBasalt", RO, "vkBasalt's settings");
    r.add_list(i.vk_paths.as_deref(), b":", RX, "a Vulkan driver or layer the environment names");
    for d in &i.lib_dirs {
        r.add_p(Some(d), RX, "a Vulkan driver's or layer's library (Steam's overlay, MangoHud)");
    }
    r.add_list(i.ld_library_path.as_deref(), b":", RX, "LD_LIBRARY_PATH");
    r.add_list(i.ld_preload.as_deref(), b": ", RX, "LD_PRELOAD");
    r.add_p(i.xauthority.as_deref(), RO, "X11's cookie (XAUTHORITY)");
    r.add_in(i.home.as_deref(), b".Xauthority", RO, "X11's cookie");
    r.add_in(i.xdg_config_home.as_deref(), b"pulse", RO, "PulseAudio's cookie");
    r.add_in(i.xdg_config_home.as_deref(), b"pipewire", RO, "PipeWire's client settings");
    r.add_in(i.home.as_deref(), b".asoundrc", RO, "ALSA's settings");
    r.add_in(i.home.as_deref(), b".drirc", RO, "Mesa's settings");
    r.add(Some(b"/tmp/.X11-unix"), RESOLVE, "X11's socket");
    r.add(Some(b"/dev/log"), RESOLVE, "the system log");
    r.add(Some(b"/run/nvidia-persistenced/socket"), RESOLVE, "nvidia-persistenced");
    let wayland = i.wayland_display.as_deref().map(OsStr::as_bytes).unwrap_or_default();
    let pipewire = i.pipewire_remote.as_deref().map(OsStr::as_bytes).unwrap_or_default();
    if wayland.first() == Some(&b'/') {
        r.add(Some(wayland), RESOLVE, "the Wayland socket");
    }
    if pipewire.first() == Some(&b'/') {
        r.add(Some(pipewire), RESOLVE, "PipeWire's socket");
    }
    if let Some(rest) = i.pulse_server.as_deref().map(OsStr::as_bytes).and_then(|p| p.strip_prefix(b"unix:"))
        && rest.first() == Some(&b'/')
    {
        let end = rest.iter().position(|&c| c == b' ').unwrap_or(rest.len());
        r.add(Some(&rest[..end]), RESOLVE, "PulseAudio's socket (PULSE_SERVER)");
    }
    if let Some(rt) = i.xdg_runtime_dir.as_deref().filter(|p| !p.as_os_str().is_empty()) {
        if !wayland.is_empty() && !wayland.contains(&b'/') {
            r.add_in(Some(rt), wayland, RESOLVE, "the Wayland socket");
        }
        let pw: &[u8] = if !pipewire.is_empty() && !pipewire.contains(&b'/') { pipewire } else { b"pipewire-0" };
        let lock = |e: &[u8]| e.windows(5).any(|w| w == b".lock");
        for e in i.runtime_entries.iter().take(64).map(|e| e.as_bytes()) {
            if (e.starts_with(b"wayland-") || e.starts_with(b"gamescope-")) && !lock(e) {
                r.add_in(Some(rt), e, RESOLVE, "a Wayland socket");
            } else if e == pw {
                r.add_in(Some(rt), e, RESOLVE, "PipeWire's socket");
            } else if e == b"pulse" {
                r.add_in(Some(rt), e, RO | RESOLVE, "PulseAudio's socket");
            }
        }
    }
    for k in 0..2 {
        r.add_p(
            i.openxr_manifests.get(k).map(PathBuf::as_path),
            FS_READ_FILE,
            "the active OpenXR runtime's manifest (Headset)",
        );
        r.add_p(i.openxr_lib_dirs.get(k).map(PathBuf::as_path), RX, "the OpenXR runtime's library (Headset)");
        r.add_p(i.openxr_sockets.get(k).map(PathBuf::as_path), RESOLVE, "the OpenXR runtime's socket (Headset)");
    }
    (r.list, r.dropped)
}

/// The builder's roots for `input`: the player's folders and files, which no Landlock rule names ([`rules`]): what
/// each allows, its path, why. One a path, the widest kept; none inside a written folder's root (it holds them
/// already: a root inside it, matched byte for byte, would on a case-folding file system be reached as the written one
/// by another spelling, so none is kept that narrows it).
#[must_use]
pub fn served_roots(input: &Input) -> Vec<(Access, PathBuf, &'static str)> {
    served_roots_noted(input, &mut Vec::new())
}

/// Whether a written root at `p` would let the game write the game folder itself or above it, or its own program: a
/// folder at or above the game folder or holding one of the program's files, or one of those files.
fn writes_the_program(input: &Input, p: &Path) -> bool {
    input.game_dir.iter().any(|g| g.starts_with(p)) || input.program_files.iter().any(|f| f.starts_with(p))
}

/// [`served_roots`], and in `notes` each written root dropped by the guard ([`writes_the_program`]): the game
/// folder is a written root nowhere, whatever named it.
pub fn served_roots_noted(input: &Input, notes: &mut Vec<String>) -> Vec<(Access, PathBuf, &'static str)> {
    let i = input;
    let mut all: Vec<(Access, PathBuf, &'static str)> = Vec::new();
    let mut root = |p: Option<&Path>, a: Access, why: &'static str| {
        if let Some(p) = p.filter(|p| p.is_absolute()) {
            all.push((a, p.to_path_buf(), why));
        }
    };
    root(i.game_dir.as_deref(), Access::Read, "the game folder, read only");
    root(i.nup.as_deref(), Access::FileRead, "the player's .nup, its files read in place");
    for sub in GAME_SUBDIRS {
        let p = i.game_dir.as_ref().map(|g| g.join(game_subdir(sub, i.organized)));
        root(p.as_deref(), Access::Write, "the game folder's caches, logs and summaries");
    }
    for u in i.user_dirs.iter().take(4) {
        root(Some(u), Access::FileRead, "the user folder, listed (the launcher's launcher/ in it is not read)");
        for sub in USER_SUBDIRS {
            root(Some(&u.join(sub)), Access::Write, "the saves and the game's data");
        }
    }
    if let Some(s) = i.save_dir.as_deref() {
        root(Some(s), Access::FileRead, "the save folder (the profile's saves/), listed");
        root(Some(&s.join("save")), Access::Write, "the saves (the profile's saves/)");
        root(Some(&s.join("save-work")), Access::Write, "the saves' work copies (the profile's saves/)");
        root(Some(&s.join("modstore")), Access::Write, "the mods' per-save data (the profile's saves/)");
    }
    for f in &i.writable_files {
        root(Some(f), Access::FileWrite, "a file of the game's, written whole");
    }
    for f in &i.read_only {
        root(Some(f), Access::Read, "a file or folder the game was pointed at");
    }
    for f in &i.writable {
        root(Some(f), Access::Write, "a folder the game keeps its own data in");
    }
    let nfc = i.xdg_data_home.as_ref().map(|d| d.join("claysong/nfc"));
    root(nfc.as_deref(), Access::Write, "NFC tags");
    root(
        i.shader_store.as_deref(),
        Access::Write,
        "the renderer's shader store (gpu/vk/spirv_pack.h, LONGSHOT_SHADER_STORE)",
    );
    let rank = |a: Access| match a {
        Access::Write => 3,
        Access::FileWrite => 2,
        Access::Read => 1,
        Access::FileRead => 0,
    };
    let mut out: Vec<(Access, PathBuf, &'static str)> = Vec::new();
    for (a, p, why) in all {
        if matches!(a, Access::Write | Access::FileWrite) && writes_the_program(i, &p) {
            notes.push(format!(
                "sandbox: not written: {} ({why}): at or above the game folder, or the program's own",
                p.display()
            ));
            continue;
        }
        // (a file read: read alone, as the service holds it)
        let a =
            if a == Access::Read && std::fs::metadata(&p).is_ok_and(|m| !m.is_dir()) { Access::FileRead } else { a };
        match out.iter_mut().find(|(_, q, _)| *q == p) {
            Some(had) if rank(a) > rank(had.0) => *had = (a, p, why),
            Some(_) => {}
            None => out.push((a, p, why)),
        }
    }
    let written: Vec<PathBuf> = out.iter().filter(|(a, _, _)| *a == Access::Write).map(|(_, p, _)| p.clone()).collect();
    out.retain(|(_, p, _)| !written.iter().any(|w| p != w && p.starts_with(w)));
    out
}

/// The entries of the user's runtime folder `dir` the game's sockets are among (Wayland's, gamescope's, PipeWire's and
/// PulseAudio's folder), at most 63: picked from every entry, not from the first ones the folder lists (one with
/// thousands, other programs' sockets and folders, would else leave PipeWire and PulseAudio out, and the game silent).
fn runtime_entries(dir: &Path) -> Vec<OsString> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .map(|e| e.file_name())
        .filter(|n| {
            let b = n.as_bytes();
            b.starts_with(b"wayland-") || b.starts_with(b"gamescope-") || b.starts_with(b"pipewire-") || b == b"pulse"
        })
        .take(63)
        .collect()
}

/// Whether `rules` let `path` be accessed with `access` (a rule covers its path and below; sbx_rules_allow).
#[must_use]
pub fn allows(rules: &[Rule], path: &str, access: u64) -> bool {
    let p = path.as_bytes();
    let have = rules
        .iter()
        .filter(|r| {
            let k = r.path.as_os_str().as_bytes();
            p.starts_with(k) && (p.len() == k.len() || p[k.len()] == b'/' || k == b"/")
        })
        .fold(0, |a, r| a | r.access);
    have & access == access
}

/// The game's environment: the builder's, with the command's own changes.
pub type Env = BTreeMap<OsString, OsString>;

/// X11's pathname socket for `display` (`:N`, `:N.0`, `unix:N`, `unix:N.0`), when the abstract sockets are scoped.
/// xcb tries X11's abstract address first and falls back to `/tmp/.X11-unix/XN` only on ENOENT or ECONNREFUSED: the
/// scope's EPERM ends the connection there, and NVIDIA's Vulkan driver, with no X server, runs its EGL core (about 1.8x
/// the recording thread's CPU). A path-form DISPLAY makes xcb connect to the socket the rules give. A screen other than 0
/// is left as it is (the path form names no screen).
#[must_use]
pub fn x11_path_display(display: &[u8]) -> Option<Vec<u8>> {
    let rest = display.strip_prefix(b"unix:").or_else(|| display.strip_prefix(b":"))?;
    let num = rest.strip_suffix(b".0").unwrap_or(rest);
    if num.is_empty() || num.len() > 6 || !num.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some([b"/tmp/.X11-unix/X".as_slice(), num].concat())
}

/// `cmd`'s environment as the child will have it (the builder's own, then the command's changes).
#[must_use]
pub fn env_of(cmd: &std::process::Command) -> Env {
    let mut env: Env = std::env::vars_os().collect();
    for (k, v) in cmd.get_envs() {
        match v {
            Some(v) => {
                env.insert(k.to_owned(), v.to_owned());
            }
            None => {
                env.remove(k);
            }
        }
    }
    env
}

fn var<'a>(env: &'a Env, name: &str) -> Option<&'a OsStr> {
    env.get(OsStr::new(name)).map(OsString::as_os_str).filter(|v| !v.is_empty())
}

/// `p` made whole against `base`.
fn whole(p: Option<&OsStr>, base: &Path) -> Option<PathBuf> {
    let p = Path::new(p.filter(|p| !p.is_empty())?);
    Some(if p.is_absolute() { p.to_path_buf() } else { base.join(p) })
}

fn is_dir(p: &Path) -> bool {
    p.is_dir()
}

fn narrow(p: &Path, home: Option<&Path>) -> bool {
    folder_narrow(p.as_os_str().as_bytes(), home.map(|h| h.as_os_str().as_bytes()))
}

/// `list`'s entries (split at `seps`) that pass [`narrow`], joined by the first separator.
fn narrow_list(list: &OsStr, seps: &[u8], home: Option<&Path>) -> OsString {
    let mut out = Vec::new();
    for one in list.as_bytes().split(|c| seps.contains(c)).filter(|o| !o.is_empty()) {
        if narrow(Path::new(OsStr::from_bytes(one)), home) {
            if !out.is_empty() {
                out.push(seps[0]);
            }
            out.extend_from_slice(one);
        }
    }
    OsString::from_vec(out)
}

/// A file the game writes in place made, with `text`, when it is not there (host/sandbox_linux.c prepare_file).
/// The program's own files in `game`, its folder: `exe` and the shared objects beside it (`*.so`, `*.so.<n>`), the
/// files ld.so and `dlopen` map.
fn program_files(exe: &Path, game: &Path) -> Vec<PathBuf> {
    let mut out = vec![exe.to_path_buf()];
    let Ok(rd) = std::fs::read_dir(game) else { return out };
    for e in rd.flatten() {
        let n = e.file_name();
        let b = n.as_bytes();
        let so = b.ends_with(b".so") || b.windows(4).any(|w| w == b".so.");
        if so && e.file_type().is_ok_and(|t| t.is_file()) {
            out.push(game.join(&n));
        }
    }
    out.sort();
    out.dedup();
    out
}

fn prepare_file(path: &Path, text: &str) {
    if !path.exists() {
        let _ = std::fs::write(path, text);
    }
}

/// A Vulkan JSON file's `library_path` (json_library).
fn json_library(json: &Path) -> Option<Vec<u8>> {
    let text = std::fs::read(json).ok().filter(|t| t.len() <= 64 << 10)?;
    let at = text.windows(14).position(|w| w == b"\"library_path\"")? + 14;
    let colon = at + text[at..].iter().position(|&c| c == b':')?;
    let q = colon + text[colon..].iter().position(|&c| c == b'"')? + 1;
    let end = text[q..].iter().position(|&c| c == b'"').map_or(text.len(), |e| q + e);
    Some(text[q..end].to_vec())
}

fn json_lib_dir(input: &mut Input, json: &Path) {
    let Some(lib) = json_library(json) else { return };
    let lib = PathBuf::from(OsString::from_vec(lib));
    let named = if lib.is_absolute() {
        Some(lib)
    } else if lib.as_os_str().as_bytes().contains(&b'/') {
        json.parent().map(|d| d.join(lib))
    } else {
        None
    };
    if let Some(dir) = named.as_deref().and_then(Path::parent).filter(|d| narrow(d, input.home.as_deref())) {
        input.lib_dirs.push(dir.to_path_buf());
    }
}

fn json_dir_libs(input: &mut Input, dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let n = name.as_bytes();
        if n.len() > 5 && n.ends_with(b".json") {
            json_lib_dir(input, &dir.join(&name));
        }
    }
}

const VK_VARS: [&str; 7] = [
    "VK_ICD_FILENAMES",
    "VK_DRIVER_FILES",
    "VK_ADD_DRIVER_FILES",
    "VK_LAYER_PATH",
    "VK_ADD_LAYER_PATH",
    "VK_IMPLICIT_LAYER_PATH",
    "VK_ADD_IMPLICIT_LAYER_PATH",
];

fn vulkan_libs(input: &mut Input, env: &Env, cwd: &Path) {
    for sub in ["implicit_layer.d", "explicit_layer.d", "icd.d"] {
        for base in [input.xdg_data_home.clone(), input.xdg_config_home.clone()].into_iter().flatten() {
            json_dir_libs(input, &base.join("vulkan").join(sub));
        }
    }
    for v in VK_VARS {
        for one in var(env, v).map(OsStr::as_bytes).unwrap_or_default().split(|&c| c == b':') {
            let Some(one) = whole(Some(OsStr::from_bytes(one)), cwd) else { continue };
            if is_dir(&one) {
                json_dir_libs(input, &one);
            } else if narrow(&one, input.home.as_deref()) {
                json_lib_dir(input, &one);
                input.lib_read.push(one);
            }
        }
    }
    let preload = input.ld_preload.clone().unwrap_or_default();
    for one in preload.as_bytes().split(|&c| c == b':' || c == b' ') {
        if let Some(dir) = Path::new(OsStr::from_bytes(one)).parent().filter(|d| narrow(d, input.home.as_deref())) {
            input.lib_dirs.push(dir.to_path_buf());
        }
    }
}

fn steam_dirs(input: &mut Input, env: &Env, notes: &mut Vec<String>) {
    if var(env, "SteamAppId").is_none()
        && var(env, "STEAM_COMPAT_CLIENT_INSTALL_PATH").is_none()
        && var(env, "SteamEnv").is_none()
    {
        return;
    }
    input.steam = true;
    notes.push("sandbox: started by Steam: /dev/shm written, for its overlay".into());
    let root = var(env, "STEAM_COMPAT_CLIENT_INSTALL_PATH")
        .map(PathBuf::from)
        .or_else(|| input.home.as_ref().and_then(|h| h.join(".steam/steam").canonicalize().ok()));
    if let Some(root) = root.filter(|r| narrow(r, input.home.as_deref())) {
        for sub in ["linux64", "linux32", "ubuntu12_64", "ubuntu12_32", "steamrt64", "ubuntu12_32/steam-runtime"] {
            input.lib_read.push(root.join(sub));
        }
    }
    if let Some(f) = var(env, "STEAM_FOSSILIZE_DUMP_PATH").map(Path::new).filter(|p| p.is_absolute()) {
        let dir = if is_dir(f) { Some(f) } else { f.parent() };
        if let Some(dir) = dir.filter(|d| narrow(d, input.home.as_deref())) {
            input.lib_write.push(dir.to_path_buf());
        }
    }
}

/// The Headset row of the settings file (`headset = true` or a number not 0; the renderer's reading, simplified).
fn headset_on(settings: Option<&Path>, env: &Env) -> bool {
    if var(env, "LONGSHOT_PREPARE_ONLY").is_some_and(|v| v != "0") {
        return false;
    }
    let Some(text) = settings.and_then(|s| std::fs::read_to_string(s).ok()) else { return false };
    text.lines().any(|line| {
        let Some((k, v)) = line.split_once('=') else { return false };
        let v = v.trim();
        k.trim() == "headset" && (v == "true" || v.parse::<i64>().is_ok_and(|n| n != 0))
    })
}

fn openxr_runtime(input: &mut Input, env: &Env, cwd: &Path, notes: &mut Vec<String>) {
    let arch = if cfg!(target_arch = "x86_64") {
        Some("active_runtime.x86_64.json")
    } else if cfg!(target_arch = "aarch64") {
        Some("active_runtime.aarch64.json")
    } else {
        None
    };
    let mut found: Vec<PathBuf> = Vec::new();
    if let Some(x) = var(env, "XR_RUNTIME_JSON") {
        found.extend(whole(Some(x), cwd).filter(|x| narrow(x, input.home.as_deref())));
    } else {
        let mut dirs: Vec<PathBuf> = input.xdg_config_home.iter().cloned().collect();
        let list = var(env, "XDG_CONFIG_DIRS").map_or_else(|| OsString::from("/etc/xdg"), OsStr::to_owned);
        dirs.extend(
            list.as_bytes()
                .split(|&c| c == b':')
                .filter(|d| d.first() == Some(&b'/'))
                .take(14)
                .map(|d| PathBuf::from(OsStr::from_bytes(d))),
        );
        dirs.push("/etc".into());
        for d in dirs {
            let a = arch.map(|a| d.join("openxr/1").join(a)).filter(|a| a.exists());
            let p = Some(d.join("openxr/1/active_runtime.json")).filter(|p| p.exists());
            if a.is_some() || p.is_some() {
                found.extend(a);
                found.extend(p);
                break;
            }
        }
    }
    if found.is_empty() {
        notes.push("sandbox: Headset: no active OpenXR runtime found: nothing given".into());
    }
    for f in found {
        let Ok(real) = f.canonicalize() else { continue };
        let lib = real.is_file().then(|| json_library(&real)).flatten().filter(|l| !l.is_empty());
        let Some(lib) = lib else {
            notes.push(format!(
                "sandbox: Headset: {} is not an OpenXR runtime's manifest: nothing given",
                real.display()
            ));
            continue;
        };
        input.openxr_manifests.push(real.clone());
        if let (Some(sock), Some(rt)) = (openxr_socket(&lib), input.xdg_runtime_dir.as_ref()) {
            let at = rt.join(sock);
            if at.exists() {
                input.openxr_sockets.push(at);
            }
        }
        if !lib.contains(&b'/') {
            continue;
        }
        let lib = PathBuf::from(OsString::from_vec(lib));
        let named = if lib.is_absolute() { lib } else { real.parent().unwrap_or(Path::new("/")).join(lib) };
        if let Some(dir) = named.canonicalize().ok().and_then(|l| l.parent().map(Path::to_path_buf))
            && narrow(&dir, input.home.as_deref())
        {
            input.openxr_lib_dirs.push(dir);
        }
    }
}

/// Whether a written folder a switch names is at or above the game folder or the program's (Linux: the game folder is
/// the program's, so a folder below it is the game's own, as its cache/): such a root would let the game write its
/// own program, or the whole of its folder, through the builder. Dropped, said in `notes`.
fn over_program(input: &Input, what: &str, p: &Path, notes: &mut Vec<String>) -> bool {
    let over = writes_the_program(input, p);
    if over {
        notes.push(format!(
            "sandbox: {what}={} is not written: at or above the game folder or the program's",
            p.display()
        ));
    }
    over
}

fn diagnostic_dirs(input: &mut Input, env: &Env, cwd: &Path, notes: &mut Vec<String>) {
    for d in crate::files_rules::SWITCH_DIRS {
        let Some(v) = whole(var(env, d), cwd) else { continue };
        if over_program(input, d, &v, notes) {
            continue;
        }
        let _ = std::fs::create_dir_all(&v);
        if narrow(&v, input.home.as_deref()) {
            input.writable.push(v);
        } else {
            notes.push(format!("sandbox: {d}={} is not given: the home, the root or a system folder", v.display()));
        }
    }
    for f in crate::files_rules::SWITCH_FILES {
        let Some(v) = whole(var(env, f), cwd) else { continue };
        match v.parent().filter(|d| narrow(d, input.home.as_deref())) {
            Some(dir) if over_program(input, f, dir, notes) => {}
            Some(dir) => input.writable.push(dir.to_path_buf()),
            None => notes.push(format!("sandbox: {f}={} is not written: its folder is too wide", v.display())),
        }
    }
}

/// The game's arguments as host/sandbox_linux.c user_folders reads them: --user, --romfs, the image.
#[derive(Default)]
struct Args {
    user: Option<OsString>,
    image: Option<OsString>,
    romfs: Option<OsString>,
    /// `--mod-tests <folder>`: the test mode's folder.
    mod_tests: Option<OsString>,
}

fn args_of(args: &[OsString]) -> Args {
    let mut a = Args::default();
    let mut it = args.iter();
    while let Some(x) = it.next() {
        match x.as_bytes() {
            b"--romfs" => a.romfs = it.next().cloned().or(a.romfs),
            b"--compile-shaders" => {
                it.next();
            }
            b"--mod-tests" => a.mod_tests = it.next().cloned().or(a.mod_tests),
            b"--user" => a.user = it.next().cloned().or(a.user),
            b"--trace" | b"--prepare-shaders" | b"--mod-dev" => {}
            _ if a.image.is_none() => a.image = Some(x.clone()),
            _ => {}
        }
    }
    a
}

/// The player's .nup the RomFS index names (host/romfs_index.c hos_romfs_index_nup_of: "LSRI", version 1, the path's
/// length at 0x38, the path after the 64-byte header).
fn nup_named(index: &Path) -> Option<PathBuf> {
    use std::io::Read;
    let mut f = std::fs::File::open(index).ok()?;
    let mut head = [0u8; 0x40];
    f.read_exact(&mut head).ok()?;
    let le = |o: usize| u32::from_le_bytes([head[o], head[o + 1], head[o + 2], head[o + 3]]);
    if &head[..4] != b"LSRI" || le(4) != 1 {
        return None;
    }
    let n = le(0x38) as usize;
    if n == 0 || n >= PATH_MAX {
        return None;
    }
    let mut path = vec![0u8; n];
    f.read_exact(&mut path).ok()?;
    (!path.contains(&0)).then(|| PathBuf::from(OsString::from_vec(path)))
}

/// The input for a game started as `program` with `args` in `cwd` with `env`, its settings file `settings` (the
/// builder's choice, crate::channel::Start's, made ready by crate::settings_folder; `None` none), the folders and files
/// the game writes made first (host/sandbox_linux.c hos_sandbox_start and what host/hos_main.c makes before it). Notes for the log
/// beside.
#[must_use]
pub fn gather(
    env: &Env,
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    settings: Option<&Path>,
) -> (Input, Vec<String>) {
    let mut notes = Vec::new();
    let mut i = Input::default();
    let exe = program.canonicalize().unwrap_or_else(|_| program.to_path_buf());
    let game = exe.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    i.organized = game.join("data/image.bin").exists();
    for sub in GAME_SUBDIRS {
        let _ = std::fs::create_dir_all(game.join(game_subdir(sub, i.organized)));
    }
    i.home = var(env, "HOME").map(PathBuf::from);
    let home = i.home.clone();
    let under_home = |leaf: &str| home.as_ref().map(|h| h.join(leaf));
    i.xdg_cache_home = var(env, "XDG_CACHE_HOME").map(PathBuf::from).or_else(|| under_home(".cache"));
    i.xdg_data_home = var(env, "XDG_DATA_HOME").map(PathBuf::from).or_else(|| under_home(".local/share"));
    i.xdg_config_home = var(env, "XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| under_home(".config"));
    i.xdg_runtime_dir = var(env, "XDG_RUNTIME_DIR").map(PathBuf::from);
    i.game_dir = Some(game.clone());
    i.program_files = program_files(&exe, &game);
    let profile = var(env, "LONGSHOT_PROFILE").map(|p| PathBuf::from(OsStr::from_bytes(trim(p.as_bytes()))));
    let part = |name: &str| profile.as_ref().map(|p| whole(Some(p.join(name).as_os_str()), cwd).unwrap_or_default());

    // (the user folder: the builder's choice, crate::user_folder, an older build's user/ moved in already by the
    // channel's start (crate::channel::Start::of); a game folder's user/ that is a symlink served by its real folder and
    // by the symlink's spelling, which the game names it by: each listed and written in USER_SUBDIRS alone, never the
    // symlink itself written)
    let a = args_of(args);
    let beside = a.image.is_none() && (game.join("image.bin").exists() || game.join("data/image.bin").exists());
    let get = |k: &str| var(env, k).map(OsStr::to_owned);
    if let Some(u) = crate::user_folder::user_of(program, args, cwd, &get, false, &mut notes) {
        if u.is_symlink()
            && let Ok(real) = u.canonicalize()
        {
            i.user_dirs.push(real);
        }
        i.user_dirs.push(u);
    }
    for u in &i.user_dirs {
        for sub in USER_SUBDIRS {
            let _ = std::fs::create_dir_all(u.join(sub));
        }
    }
    if let Some(saves) = part("saves") {
        for sub in ["save", "save-work", "modstore"] {
            let _ = std::fs::create_dir_all(saves.join(sub));
        }
        i.save_dir = Some(saves);
    }
    i.read_only
        .extend(whole(a.romfs.as_deref().or(beside.then_some(OsStr::new("romfs"))), if beside { &game } else { cwd }));
    i.read_only.extend(whole(a.image.as_deref(), cwd));
    let index_dir = a.image.as_deref().and_then(|im| whole(Some(im), cwd)?.parent().map(Path::to_path_buf));
    let index = match &index_dir {
        Some(d) => d.join("longshot_romfs.idx"),
        None if game.join("longshot_romfs.idx").exists() => game.join("longshot_romfs.idx"),
        None => game.join("data/longshot_romfs.idx"),
    };
    i.nup = nup_named(&index).map(|n| if n.is_absolute() { n } else { index_dir.as_ref().unwrap_or(&game).join(n) });

    if let Some(data) = i.xdg_data_home.as_ref().filter(|d| d.join("claysong").is_dir()) {
        let _ = std::fs::create_dir_all(data.join("claysong/nfc"));
    }
    // (the settings' own folder, made ready by the builder before (crate::settings_folder, once a start), read alone:
    // its file is the builder's to write (the channel's settings_write), and nothing else of the game's goes there.
    // Every confined start has a profile (play's and `game`'s); one without would have its settings read, not written)
    let settings_dir = settings.and_then(Path::parent).map(Path::to_path_buf);
    if let Some(dir) = settings_dir.filter(|d| is_dir(d)) {
        i.read_only.push(dir);
    }
    let settings = settings.filter(|_| profile.is_some()).map(Path::to_path_buf);
    // (the profile's list, read alone: its switches, order and grants are the builder's to write (the channel's
    // set_mods), so a game taken over cannot switch a mod on for the next start behind the player)
    if let Some(list) = part("profile.json") {
        prepare_file(&list, "{\n  \"mods\": []\n}\n");
        if list.exists() {
            i.read_only.push(list);
        }
    }
    // (the trust file, read alone: made first, so a restart can tell from it whether Landlock holds)
    if let Some(trust) = part("trust.json") {
        prepare_file(&trust, "{\n  \"mods\": []\n}\n");
        if trust.exists() {
            i.read_only.push(trust);
        }
    }
    // (no language.txt: the game's language is the settings' game_language= (#2794), and the game writes no language.txt;
    // a leftover one from before is read with the game folder)
    // (the user folder's single files, files_rules::USER_FILES: the items journal made first; mouse_sens.txt a root
    // whether or not it is there: the game writes it (host/nn_hid.c, with HOS_MOUSE_SENS) only when it was asked to,
    // and an empty one made here would read as a sensitivity of 0 (its folder held, its name made by the stand-in's
    // move))
    for u in &i.user_dirs {
        for name in crate::files_rules::USER_FILES {
            let f = u.join(name);
            if name == "claysong_mod_items.txt" {
                prepare_file(&f, "");
            }
            i.writable_files.push(f);
        }
    }
    // (every folder or file the environment names passes narrow(): never the root, the home or a system folder)
    let narrowed = |p: Option<PathBuf>| p.filter(|p| narrow(p, home.as_deref()));
    i.read_only.extend(part("mods"));
    if let Some(nfc) = narrowed(whole(var(env, "CLAYSONG_NFC_DIR"), cwd))
        && !over_program(&i, "CLAYSONG_NFC_DIR", &nfc, &mut notes)
    {
        i.writable.push(nfc);
    }
    // (no rule for HOS_CONTROL: the builder listens on the control bridge and hands the game its clients, so the game
    // needs no right at the socket's folder; a rule there once made the game folder writable from a player's file)
    // (RX_VK_DLSS_DIR from the real environment or HOS_ENV_FILE alone: a player's file gives no path)
    if let Some(dlss) = whole(var(env, "RX_VK_DLSS_DIR"), cwd) {
        let found = narrow(&dlss, i.home.as_deref())
            && std::fs::read_dir(&dlss)
                .is_ok_and(|rd| rd.flatten().any(|e| e.file_name().as_bytes().starts_with(b"libnvidia-ngx-dlss")));
        if found {
            i.lib_read.push(dlss);
        } else {
            notes.push(format!("sandbox: RX_VK_DLSS_DIR={} is not read", dlss.display()));
        }
    }
    // (the game folder's ngx/, where a build places DLSS's runtime: NGX opens it itself, not through the file service,
    // so it needs a rule of its own. Not a symlink, and no root the game writes is in it)
    let ngx = game.join("ngx");
    if std::fs::symlink_metadata(&ngx).is_ok_and(|m| m.is_dir()) {
        i.lib_read.push(ngx);
    }
    if let Some(store) = whole(var(env, "CLAYSONG_MOD_STORE"), cwd) {
        for sub in ["blobs", "versions"] {
            let d = store.join(sub);
            if is_dir(&d) && narrow(&d, i.home.as_deref()) {
                i.read_only.push(d);
            }
        }
    }
    // (the test mode's folder, `--mod-tests` else HOS_MOD_TESTS, as the game reads it (mod_tests.rs start): the game
    // names its mods in CLAYSONG_DEV_MODS only once started, past this plan, so the folder that holds them is read)
    let tests = a.mod_tests.as_deref().filter(|t| !t.is_empty()).or_else(|| var(env, "HOS_MOD_TESTS"));
    let tests = tests.filter(|t| t.as_bytes() != b"0");
    let dev = var(env, "CLAYSONG_DEV_MODS").map(OsStr::as_bytes).unwrap_or_default().split(|&c| c == b':');
    for (name, part) in dev.map(|p| ("CLAYSONG_DEV_MODS", p)).chain(tests.map(|t| ("HOS_MOD_TESTS", t.as_bytes()))) {
        let Some(d) = whole(Some(OsStr::from_bytes(part)), cwd) else { continue };
        if is_dir(&d) && narrow(&d, i.home.as_deref()) {
            i.read_only.push(d);
        } else {
            notes.push(format!("sandbox: {name}: {} is not read", d.display()));
        }
    }
    if let Some(sys) = whole(var(env, "HOS_SYSTEM_MODS_DIR"), cwd)
        && is_dir(&sys)
        && narrow(&sys, i.home.as_deref())
    {
        i.read_only.push(sys);
    }
    diagnostic_dirs(&mut i, env, cwd, &mut notes);
    i.mesa_cache_dir =
        narrowed(var(env, "MESA_SHADER_CACHE_DIR").or_else(|| var(env, "MESA_GLSL_CACHE_DIR")).map(PathBuf::from));
    i.nv_cache_dir = narrowed(var(env, "__GL_SHADER_DISK_CACHE_PATH").map(PathBuf::from));
    i.nvidia = Path::new("/dev/nvidiactl").exists();
    let store = match var(env, "LONGSHOT_SHADER_STORE") {
        Some(s) if s == "0" => None,
        Some(s) => whole(Some(s), cwd),
        None => var(env, "XDG_CACHE_HOME")
            .map(Path::new)
            .filter(|p| p.is_absolute())
            .map(|c| c.join("claysong/shaders"))
            .or_else(|| under_home(".cache/claysong/shaders")),
    };
    if let Some(store) = store
        && narrow(&store, i.home.as_deref())
        && !over_program(&i, "LONGSHOT_SHADER_STORE", &store, &mut notes)
    {
        let _ = std::fs::create_dir_all(&store);
        i.shader_store = Some(store);
    }
    // (the builder's shader caches for the game it plays: written, as the store; a builder-owned variable, crate::env_own)
    if let Some(cache) = whole(var(env, crate::files_rules::SHADER_CACHE), cwd) {
        if !narrow(&cache, i.home.as_deref()) {
            notes.push(format!("sandbox: LONGSHOT_SHADER_CACHE={} is not written: too wide", cache.display()));
        } else if !over_program(&i, crate::files_rules::SHADER_CACHE, &cache, &mut notes) {
            let _ = std::fs::create_dir_all(&cache);
            i.writable.push(cache);
        }
    }
    let mut vk = OsString::new();
    for v in VK_VARS {
        if let Some(x) = var(env, v) {
            if !vk.is_empty() {
                vk.push(":");
            }
            vk.push(x);
        }
    }
    i.vk_paths = Some(narrow_list(&vk, b":", home.as_deref()));
    i.ld_library_path = var(env, "LD_LIBRARY_PATH").map(|l| narrow_list(l, b":", home.as_deref()));
    i.ld_preload = var(env, "LD_PRELOAD").map(|l| narrow_list(l, b": ", home.as_deref()));
    i.xauthority = var(env, "XAUTHORITY").map(PathBuf::from);
    i.wayland_display = var(env, "WAYLAND_DISPLAY").map(OsStr::to_owned);
    i.pipewire_remote = var(env, "PIPEWIRE_REMOTE").map(OsStr::to_owned);
    i.pulse_server = var(env, "PULSE_SERVER").map(OsStr::to_owned);
    vulkan_libs(&mut i, env, cwd);
    if headset_on(settings.as_deref(), env) {
        openxr_runtime(&mut i, env, cwd, &mut notes);
    }
    steam_dirs(&mut i, env, &mut notes);
    if let Some(r) = i.xdg_runtime_dir.clone() {
        i.runtime_entries = runtime_entries(&r);
    }
    if let Ok(rd) = std::fs::read_dir("/dev") {
        for e in rd.flatten() {
            let n = e.file_name();
            let b = n.as_bytes();
            // (no hidraw: every pad is the builder's, crate::pads, and the Steam Deck's motion sensors too,
            // crate::deck_imu)
            if (b.starts_with(b"nvidia") && b != b"nvidia-caps") || b == b"udmabuf" {
                i.dev_nodes.push(Path::new("/dev").join(n));
            }
        }
    }
    (i, notes)
}

/// The game's private temporary folder, `/tmp/claysong-<uid>` (its TMPDIR), made 0700 and checked to be the user's own.
fn private_tmp() -> Option<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    // SAFETY: getuid has no precondition and cannot fail.
    #[allow(unsafe_code)]
    let uid = unsafe { libc::getuid() };
    let dir = PathBuf::from(format!("/tmp/claysong-{uid}"));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
    let m = std::fs::symlink_metadata(&dir).ok()?;
    (m.is_dir() && m.uid() == uid).then_some(dir)
}

/// The confinement of one game start: the ruleset and the variables the game is given. Dropped once the game has
/// ended.
pub struct Confinement {
    /// (held open until the child has restricted itself to it: its number is in the child's pre_exec)
    _ruleset: std::os::fd::OwnedFd,
    on: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The ABI applied.
    pub abi: i32,
    /// What became of the private folders, `(status, errno)` (host/sandbox_plan.h `SBX_PRIVATE_*`): the game's held
    /// reason, said in `hello` with the ABI ([`Confinement::said`]). Its own check of the kernel
    /// (`/proc/self/mountinfo`) decides whether they hold.
    pub private: (i32, i32),
    /// What was done, for the builder's log.
    pub notes: Vec<String>,
    vars: Vec<&'static str>,
    /// (the game's variables changed, with their values before: put back by `withdraw`)
    changed: Vec<(&'static str, OsString)>,
    /// (the game's end of its files connection, closed here once the game has it)
    files_game: Option<std::os::fd::OwnedFd>,
}

impl Drop for Confinement {
    fn drop(&mut self) {
        // (the run is over: no files connection is made again for it)
        *FILES_RUN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}

/// The kernel's Landlock ABI (0: none, or turned off).
#[must_use]
#[allow(unsafe_code)]
pub fn landlock_abi() -> i32 {
    // SAFETY: landlock_create_ruleset with no attribute, size 0 and the VERSION flag only reads its arguments.
    let r = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, 1u32) };
    i32::try_from(r).unwrap_or(0).max(0)
}

/// The game started by `cmd` confined by the builder, when it should be: `HOS_SANDBOX` not off, the kernel's
/// Landlock ABI 1 or later, not the shader preparation. Its rules are made and added now; between the fork and the
/// exec `cmd`'s child makes the private folders (below ABI 9), sets no_new_privs and restricts itself. `None`: not
/// confined (off, no Landlock, or a failure), the reason in the log; the game then adds only its seccomp filter.
#[must_use]
pub fn confine(cmd: &mut std::process::Command, settings: Option<&Path>) -> Option<Confinement> {
    // (the environment as the game will have it, finished by crate::game_env: the file of switches' lines in it)
    let env = env_of(cmd);
    if mode_of(var(&env, "HOS_SANDBOX")) == Mode::Off {
        return None;
    }
    let args: Vec<OsString> = cmd.get_args().map(OsStr::to_owned).collect();
    if prepare_run(&args) {
        return None; // (the preparation runs no game: host/hos_main.c leaves it unconfined)
    }
    let abi = landlock_abi().min(ABI_KNOWN); // (a newer kernel is asked for no more than this file knows)
    if abi < 1 {
        tracing::warn!(
            "sandbox: no Landlock in this kernel: files and folders are not confined (the game adds seccomp)"
        );
        return None;
    }
    match prepare(cmd, &env, &args, abi, settings) {
        Ok(c) => Some(c),
        Err(e) => {
            tracing::warn!(
                "sandbox: the builder could not confine the game ({e}): its files stay open (the game adds seccomp)"
            );
            None
        }
    }
}

#[allow(unsafe_code)]
fn prepare(
    cmd: &mut std::process::Command,
    env: &Env,
    args: &[OsString],
    abi: i32,
    settings: Option<&Path>,
) -> Result<Confinement, String> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::process::CommandExt;
    let program = PathBuf::from(cmd.get_program());
    let cwd = cmd.get_current_dir().map_or_else(|| std::env::current_dir().unwrap_or_default(), Path::to_path_buf);
    let mut notes = Vec::new();
    let (mut input, more) = gather(env, &program, args, &cwd, settings);
    notes.extend(more);
    let tmp = private_tmp();
    input.tmp.clone_from(&tmp);
    let private_status =
        if abi < ABI_BUILDER { private_folders(&input, env, &cwd, &program, &mut notes) } else { Err((1, 0)) };
    let private = private_status.as_ref().ok().cloned();
    let plan = AbiPlan::new(abi, private.is_some());
    let (list, dropped) = rules(&input, plan.fs);
    if dropped > 0 {
        return Err(format!("{dropped} rules had too long a path"));
    }
    #[repr(C)]
    struct Attr {
        fs: u64,
        net: u64,
        scoped: u64,
    }
    #[repr(C, packed)]
    struct Beneath {
        access: u64,
        fd: i32,
    }
    let attr = Attr { fs: plan.fs, net: plan.net, scoped: plan.scoped };
    // SAFETY: the attribute is a live repr(C) value of the size passed; the kernel only reads it.
    let rs =
        unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &raw const attr, std::mem::size_of::<Attr>(), 0u32) };
    let rs = i32::try_from(rs).ok().filter(|r| *r >= 0).ok_or_else(|| std::io::Error::last_os_error().to_string())?;
    // SAFETY: a new file descriptor the kernel just returned, owned by nothing else.
    let ruleset = unsafe { OwnedFd::from_raw_fd(rs) };
    let (mut added, mut missing) = (0, 0);
    for r in &list {
        let Ok(f) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_CLOEXEC).open(&r.path)
        else {
            missing += 1;
            continue;
        };
        let mut access = r.access;
        if f.metadata().is_ok_and(|m| !m.is_dir()) {
            access &= FILE_RIGHTS;
        }
        if access == 0 {
            continue;
        }
        let add = |access: u64| {
            let b = Beneath { access, fd: f.as_raw_fd() };
            // SAFETY: the rule is a live packed value as the kernel's landlock_path_beneath_attr; read only.
            unsafe { libc::syscall(libc::SYS_landlock_add_rule, rs, 1i32, &raw const b, 0u32) }
        };
        let mut done = add(access);
        if done != 0 && access & FS_RESOLVE_UNIX != 0 {
            access &= !FS_RESOLVE_UNIX;
            notes.push(format!(
                "sandbox: the socket right for {} was refused: that socket is not reachable",
                r.path.display()
            ));
            done = if access == 0 { 0 } else { add(access) };
            if access == 0 {
                continue;
            }
        }
        if done != 0 {
            return Err(format!(
                "Landlock refused the rule for {} ({})",
                r.path.display(),
                std::io::Error::last_os_error()
            ));
        }
        added += 1;
    }
    notes.push(format!(
        "sandbox: the game confined by the builder: Landlock ABI {abi}, {added} rules ({missing} paths not there)"
    ));

    let mut vars = Vec::new();
    let mut changed = Vec::new();
    let private_said = private_status.as_ref().map_or_else(|e| *e, |_| (0, 0));
    if plan.scoped & SCOPE_ABSTRACT_UNIX != 0
        && let Some(d) = var(env, "DISPLAY").and_then(|d| x11_path_display(d.as_bytes()))
    {
        let d = OsString::from_vec(d);
        if Path::new(&d).exists() {
            notes.push(format!("sandbox: DISPLAY={} (X11's abstract socket is out of reach)", d.to_string_lossy()));
            cmd.env("DISPLAY", d);
            changed.push(("DISPLAY", var(env, "DISPLAY").unwrap_or_default().to_owned()));
        }
    }
    if let Some(t) = &tmp {
        cmd.env("TMPDIR", t);
        vars.push("TMPDIR");
    }
    // (the pads: every start's, confined or not, pads_slot)
    // the player's folders: the builder's roots, the game given its end of their connection
    let (files_game, files_fd) = serve_files_for(&input, cmd, &mut vars, &mut notes)?;
    let on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let child_on = on.clone();
    // SAFETY: the closure runs in the child between fork and exec and makes only async-signal-safe system calls
    // (fcntl, prctl, landlock_restrict_self) on copied integers and an atomic read; it allocates nothing.
    unsafe {
        cmd.pre_exec(move || {
            if !child_on.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(());
            }
            // (the files' end kept across the exec, the game's alone)
            if files_fd >= 0 && libc::fcntl(files_fd, libc::F_SETFD, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // (the private folders first: Landlock forbids a mount once in place)
            if let Some(p) = &private {
                p.enter()?;
            }
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // (no TSYNC: the child of a fork has one thread)
            if libc::syscall(libc::SYS_landlock_restrict_self, rs, 0u32) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(Confinement { _ruleset: ruleset, on, abi, private: private_said, notes, vars, changed, files_game })
}

/// The builder's roots for `input` opened ([`served_roots`], [`crate::files_linux::Service`]) and served on a
/// connection of their own, the game's end in [`FILES_VAR`] on `cmd`: that end (held until the game has it) and its
/// number. `Err` when no root could be opened or no connection made: the game is then not confined (its files stay
/// open), never confined without its folders.
fn serve_files_for(
    input: &Input,
    cmd: &mut std::process::Command,
    vars: &mut Vec<&'static str>,
    notes: &mut Vec<String>,
) -> Result<(Option<std::os::fd::OwnedFd>, i32), String> {
    use std::os::fd::AsRawFd;
    let mut files = crate::files_linux::Service::new();
    for (a, p, why) in served_roots_noted(input, notes) {
        if files.root(&p, a) {
            notes.push(format!("sandbox: allowed {} {} ({why}), served by the builder", a.name(), p.display()));
        } else {
            notes.push(format!("sandbox: not served: {} (it could not be opened here)", p.display()));
        }
    }
    if files.roots() == 0 {
        return Err("no folder of the player's could be opened to serve".into());
    }
    let files = std::sync::Arc::new(files);
    match seqpacket_pair() {
        Ok((ours, theirs)) => {
            serve_files(ours, files.clone());
            *FILES_RUN.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((files, 0));
            let fd = theirs.as_raw_fd();
            cmd.env(FILES_VAR, fd.to_string());
            vars.push(FILES_VAR);
            Ok((Some(theirs), fd))
        }
        Err(e) => Err(format!("the files' connection could not be made ({e})")),
    }
}

/// Below ABI 9, the private folders planned and tried in a throwaway child. `Err`: host/sandbox_plan.h's
/// `SBX_PRIVATE_*` status and errno (the reason in `notes`), said to the game for its held reason
/// ([`Confinement::private`]): a player's script then waits.
fn private_folders(
    input: &Input,
    env: &Env,
    cwd: &Path,
    program: &Path,
    notes: &mut Vec<String>,
) -> Result<std::sync::Arc<crate::private_folders::Plan>, (i32, i32)> {
    use crate::private_folders as pf;
    let hidden = pf::hidden_dirs(input.xdg_runtime_dir.as_deref());
    let mut not = |status: i32, err: i32, why: String| {
        notes.push(format!(
            "sandbox: no private folders ({why}): the session bus and the user's local services stay in reach"
        ));
        Err((status, err))
    };
    match pf::bus_reach(var(env, "DBUS_SESSION_BUS_ADDRESS").map(OsStr::as_bytes), &hidden) {
        pf::Bus::Elsewhere => return not(2, 0, "the session bus is outside the folders hidden".into()),
        pf::Bus::Abstract if landlock_abi() < 6 => {
            return not(3, 0, "the session bus is an abstract socket, which Landlock scopes from ABI 6".into());
        }
        _ => {}
    }
    // SAFETY: geteuid has no precondition and cannot fail.
    #[allow(unsafe_code)]
    let euid = unsafe { libc::geteuid() };
    if euid == 0 {
        return not(4, 0, "the game runs as root".into());
    }
    // (every path the rules name, with every right, where each leads when it is a symlink, and the working folder)
    let (all, dropped) = rules(input, !0);
    let mut paths: Vec<PathBuf> = Vec::new();
    for r in &all {
        paths.push(r.path.clone());
        if let Ok(real) = std::fs::canonicalize(&r.path)
            && real != r.path
        {
            paths.push(real);
        }
    }
    paths.push(cwd.to_path_buf());
    let Some(binds) = pf::binds(&paths, &hidden).filter(|_| dropped == 0) else {
        return not(9, 0, "too many paths to bind back".into());
    };
    let plan = match pf::Plan::new(&hidden, &binds) {
        Ok(p) => std::sync::Arc::new(p),
        Err(e) => return not(9, 0, e),
    };
    match plan.probe(program) {
        Ok(()) => {}
        Err(pf::Failed::Unshare(e)) => {
            return not(6, e, format!("{}; {}", std::io::Error::from_raw_os_error(e), pf::why_refused()));
        }
        Err(pf::Failed::Step(e)) => {
            return not(7, e, format!("a step failed: {}", std::io::Error::from_raw_os_error(e)));
        }
        Err(pf::Failed::Trial(t)) => return not(7, 0, t),
    }
    let list: Vec<String> = hidden.iter().map(|h| h.display().to_string()).collect();
    notes.push(format!(
        "sandbox: the private folders: {} hidden (a user and mount namespace of the game's own), {} paths bound back",
        list.join(", "),
        plan.bound.len()
    ));
    notes.extend(plan.bound.iter().map(|b| format!("sandbox: bound back {}", b.display())));
    Ok(plan)
}

impl Confinement {
    /// What `hello` says of this confinement ([`crate::channel::Start`]): its ABI and the private folders' status.
    /// Said before the game is started (it says `hello` at once), taken back by [`Confinement::withdraw`].
    pub fn said(&self, start: &mut crate::channel::Start) {
        start.landlock = self.abi;
        start.private = Some(self.private);
    }

    /// The game started: the builder's copy of the game's files end closed (the game's closing is the connection's
    /// end).
    pub fn started(&mut self) {
        self.files_game = None;
    }

    /// The confinement taken back before a start that failed with it: `cmd`'s child neither confined nor told so
    /// (`start`'s part of it cleared). The game's files then stay open (its seccomp alone).
    pub fn withdraw(self, cmd: &mut std::process::Command, start: &mut crate::channel::Start) {
        self.on.store(false, std::sync::atomic::Ordering::Relaxed);
        start.landlock = 0;
        start.private = None;
        for v in &self.vars {
            cmd.env_remove(v);
        }
        for (k, v) in &self.changed {
            cmd.env(k, v);
        }
    }
}

#[cfg(test)]
mod tests {
    /// [`super::gather`] with the settings file the builder would choose for it (crate::settings_folder), as a start's.
    fn gathered(
        env: &super::Env,
        program: &std::path::Path,
        args: &[std::ffi::OsString],
        cwd: &std::path::Path,
    ) -> (super::Input, Vec<String>) {
        let profile = super::var(env, "LONGSHOT_PROFILE").map(std::path::PathBuf::from);
        let game = crate::settings_folder::game_of(program, cwd).unwrap();
        let organized = crate::game_layout::organized(&game);
        let file = crate::settings_folder::choose(profile.as_deref(), &game, organized, cwd);
        crate::settings_folder::carry(&file, profile.is_some(), &game, organized);
        super::gather(env, program, args, cwd, Some(&file))
    }

    #[test]
    fn the_audio_sockets_are_found_in_a_runtime_folder_of_thousands() {
        let root = std::env::temp_dir().join(format!("l-sbx-rt-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        // (made before the others: a folder that lists its newest entries first lists them last)
        std::fs::create_dir(root.join("pulse")).unwrap();
        std::fs::write(root.join("pipewire-0"), b"").unwrap();
        for k in 0..2000 {
            std::fs::write(root.join(format!("hctl-{k:04}")), b"").unwrap();
        }
        let got = super::runtime_entries(&root);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(got.iter().any(|n| n == "pulse") && got.iter().any(|n| n == "pipewire-0"), "{got:?}");
        assert_eq!(got.len(), 2, "nothing else: {got:?}");
    }

    use super::*;

    #[test]
    fn hos_sandbox_s_words() {
        let m = |v: &str| mode_of(Some(OsStr::new(v)));
        assert_eq!(mode_of(None), Mode::Auto);
        assert_eq!(m(""), Mode::Auto);
        for off in ["0", "off", "OFF", "false", "no", "NO"] {
            assert_eq!(m(off), Mode::Off, "{off}");
        }
        for on in ["1", "on", "yes", "true"] {
            assert_eq!(m(on), Mode::On, "{on}");
        }
        assert_eq!(m("strict"), Mode::Strict);
        assert_eq!(m("STRICT"), Mode::Strict);
        assert_eq!(m("2"), Mode::Auto);
        assert_eq!(m("a-very-long-value-indeed"), Mode::Auto);
    }

    #[test]
    fn a_switch_s_folder_is_narrow() {
        for (d, ok) in [
            ("/", false),
            ("/home", false),
            ("/home/p", false),
            ("/home/p/", false),
            ("/home/p/shots", true),
            ("/usr", false),
            ("/tmp", false),
            ("/tmp/x", true),
            ("/home/p/../x", false),
            ("rel", false),
        ] {
            assert_eq!(folder_narrow(d.as_bytes(), Some(b"/home/p")), ok, "{d}");
        }
    }

    #[test]
    fn each_abi_s_plan() {
        assert_eq!(AbiPlan::new(-1, false), AbiPlan::default());
        assert_eq!(AbiPlan::new(0, false), AbiPlan::default());
        assert_eq!(AbiPlan::new(1, false).fs, (1 << 13) - 1);
        for abi in 1..12 {
            let p = AbiPlan::new(abi, false);
            assert_eq!(p.abi, abi.min(9));
            assert_eq!(p.fs & FS_REFER != 0, abi >= 2);
            assert_eq!(p.fs & FS_TRUNCATE != 0, abi >= 3);
            assert_eq!(p.net, if abi >= 4 { 3 } else { 0 });
            assert_eq!(p.fs & FS_IOCTL_DEV != 0, abi >= 5);
            assert_eq!(p.scoped & SCOPE_SIGNAL != 0, abi >= 6);
            assert_eq!(p.scoped & SCOPE_ABSTRACT_UNIX != 0, abi >= 9);
            assert_eq!(p.restrict_flags, if abi >= 8 { 8 } else { 0 });
            assert_eq!(p.fs & FS_RESOLVE_UNIX != 0, abi >= 9);
            let q = AbiPlan::new(abi, true);
            assert_eq!(q.fs, p.fs, "the private folders change no file right");
            assert_eq!(q.private_folders, abi < 9);
            assert_eq!(q.scoped & SCOPE_ABSTRACT_UNIX != 0, abi >= 6);
        }
    }

    #[test]
    fn the_openxr_runtimes_sockets() {
        assert_eq!(openxr_socket(b"libopenxr_wivrn.so"), Some("wivrn/comp_ipc"));
        assert_eq!(openxr_socket(b"/usr/lib/libopenxr_monado.so.25"), Some("monado_comp_ipc"));
        assert_eq!(openxr_socket(b"vrclient.so"), None);
        assert_eq!(openxr_socket(b"lib"), None);
    }

    #[test]
    fn x11_display_as_its_socket() {
        let x = |d: &str| x11_path_display(d.as_bytes()).map(|v| String::from_utf8(v).unwrap());
        assert_eq!(x(":0").as_deref(), Some("/tmp/.X11-unix/X0"));
        assert_eq!(x(":12.0").as_deref(), Some("/tmp/.X11-unix/X12"));
        assert_eq!(x("unix:1").as_deref(), Some("/tmp/.X11-unix/X1"));
        for d in [":0.1", "host:0", "localhost:10.0", "", ":", "/tmp/.X11-unix/X0", ":0x"] {
            assert_eq!(x(d), None, "{d}");
        }
    }

    fn input(nvidia: bool, steam: bool, headset: bool, organized: bool) -> Input {
        let p = PathBuf::from;
        let h = "/home/p";
        Input {
            home: Some(p(h)),
            xdg_cache_home: Some(p("/home/p/.cache")),
            xdg_data_home: Some(p("/home/p/.local/share")),
            xdg_config_home: Some(p("/home/p/.config")),
            xdg_runtime_dir: Some(p("/run/user/1000")),
            game_dir: Some(p("/home/p/Games/Claysong")),
            organized,
            program_files: vec![
                p("/home/p/Games/Claysong/longshot-game-process"),
                p("/home/p/Games/Claysong/longshot_vk.so"),
                p("/home/p/Games/Claysong/game.so"),
            ],
            user_dirs: vec![p("/home/p/.local/share/claysong")],
            writable_files: vec![
                p("/home/p/.local/share/claysong/claysong_mod_items.txt"),
                p("/home/p/.local/share/claysong/mouse_sens.txt"),
            ],
            read_only: vec![p("relative/ignored")],
            nup: Some(p("/home/p/Downloads/game.nup")),
            shader_store: Some(p("/home/p/.cache/claysong/shaders")),
            nvidia,
            dev_nodes: ["/dev/nvidia0", "/dev/hidraw3", "/dev/uinput", "/dev/tty1"].map(p).to_vec(),
            lib_dirs: vec![p("/home/p/.local/share/Steam/ubuntu12_64")],
            wayland_display: Some("wayland-0".into()),
            pulse_server: Some("unix:/run/pressure-vessel/pulse/native".into()),
            runtime_entries: [
                "wayland-0",
                "wayland-1",
                "wayland-0.lock",
                "pipewire-0",
                "pipewire-0-manager",
                "pulse",
                "gamescope-0",
                "bus",
            ]
            .map(OsString::from)
            .to_vec(),
            steam,
            openxr_manifests: if headset { vec![p("/home/p/.config/openxr/1/active_runtime.json")] } else { vec![] },
            openxr_lib_dirs: if headset { vec![p("/home/p/xr/lib/wivrn")] } else { vec![] },
            openxr_sockets: if headset { vec![p("/run/user/1000/wivrn/comp_ipc")] } else { vec![] },
            ..Input::default()
        }
    }

    const W: u64 = FS_WRITE_FILE;

    #[test]
    fn the_rules() {
        let (r9, dropped) = rules(&input(false, false, false, false), AbiPlan::new(9, false).fs);
        assert_eq!(dropped, 0);
        let paths: Vec<_> = r9.iter().map(|r| r.path.clone()).collect();
        let mut unique = paths.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), paths.len(), "one rule a path");
        assert!(paths.iter().all(|p| p.is_absolute()));
        let a = |p: &str, acc: u64| allows(&r9, p, acc);
        let game = "/home/p/Games/Claysong";
        for f in ["longshot-game-process", "longshot_vk.so", "game.so"] {
            assert!(a(&format!("{game}/{f}"), FS_EXECUTE | FS_READ_FILE), "{f}: the program's, which ld.so maps");
        }
        // (the program's files alone: not the game folder, its logs, caches, crash records or a user/ in it)
        for f in ["", "/logs/x.log", "/cache/f", "/bug-reports/r", "/user/save/s", "/image.bin"] {
            assert!(
                !a(&format!("{game}{f}"), FS_READ_FILE) && !a(&format!("{game}{f}"), FS_EXECUTE),
                "{game}{f} ruled"
            );
        }
        for f in ["image.bin", "claysong_env.txt", "bin/claysong", "mods/m/mod.json", "new", "cache/f", "language.txt"]
        {
            assert!(!a(&format!("{game}/{f}"), W) && !a(&format!("{game}/{f}"), FS_MAKE_REG), "{f} not written");
        }
        for secret in ["/home/p/.ssh/id_ed25519", "/home/p/.bashrc", "/home/p/Documents/a.txt"] {
            assert!(!a(secret, FS_READ_FILE) && !a(secret, W), "{secret}");
        }
        assert!(!a("/home/p/.cache/nvidia/x", W));
        assert!(allows(&rules(&input(true, false, false, false), u64::MAX).0, "/home/p/.cache/nvidia/x", W));
        assert!(a("/dev/dri/renderD128", FS_IOCTL_DEV) && a("/dev/nvidia0", FS_IOCTL_DEV));
        for dev in ["/dev/uinput", "/dev/tty1", "/dev/sda", "/dev/hidraw9", "/dev/hidraw3"] {
            assert!(!a(dev, FS_READ_FILE), "{dev}");
        }
        assert!(a("/dev/null", W) && !a("/dev/null", FS_IOCTL_DEV));
        assert!(!a("/dev/shm/x", FS_READ_FILE));
        assert!(allows(&rules(&input(false, true, false, false), u64::MAX).0, "/dev/shm/x", W | FS_MAKE_REG));
        let rt = "/run/user/1000/";
        for s in ["wayland-0", "wayland-1", "pipewire-0", "pulse/native", "gamescope-0"] {
            assert!(a(&format!("{rt}{s}"), FS_RESOLVE_UNIX), "{s}");
        }
        for s in ["bus", "pipewire-0-manager", "wayland-0.lock", "systemd/private"] {
            assert!(!a(&format!("{rt}{s}"), FS_RESOLVE_UNIX), "{s}");
        }
        for s in ["/tmp/.X11-unix/X0", "/run/pressure-vessel/pulse/native", "/dev/log"] {
            assert!(a(s, FS_RESOLVE_UNIX), "{s}");
        }
        assert!(!a("/tmp/x", FS_READ_FILE));
        let abi1 = AbiPlan::new(1, false).fs;
        assert!(rules(&input(false, false, false, false), abi1).0.iter().all(|r| r.access & !abi1 == 0));
        assert!(
            !rules(&input(false, false, false, false), AbiPlan::new(8, false).fs)
                .0
                .iter()
                .any(|r| r.access & FS_RESOLVE_UNIX != 0)
        );
        // (the Headset row: three rules more, the rest the same)
        let h9 = rules(&input(false, false, true, false), AbiPlan::new(9, false).fs).0;
        assert_eq!(h9.len(), r9.len() + 3);
        assert!(allows(&h9, "/run/user/1000/wivrn/comp_ipc", FS_RESOLVE_UNIX));
        assert!(!allows(&h9, "/home/p/.config/openxr/1/other.json", FS_READ_FILE));
    }

    /// No rule under the home but what the system's libraries open themselves (the program folder, the drivers' shader
    /// caches, the Vulkan, X11, PulseAudio, PipeWire, ALSA, Mesa, MangoHud and vkBasalt settings, DLSS's runtime,
    /// Steam's libraries and its Fossilize dumps, the Headset's runtime): the player's folders and files are the
    /// builder's roots.
    #[test]
    fn no_rule_under_the_home_but_the_libraries() {
        let mut i = input(true, true, true, false);
        i.save_dir = Some(PathBuf::from("/home/p/profile/saves"));
        i.lib_read.push(PathBuf::from("/home/p/dlss"));
        i.lib_write.push(PathBuf::from("/home/p/fossilize"));
        i.tmp = Some(PathBuf::from("/tmp/claysong-1000"));
        i.writable.push(PathBuf::from("/home/p/shots"));
        i.writable.push(PathBuf::from("/home/p/.cache/claysong/longshot-builder/shaders/s1/nv"));
        let (all, dropped) = rules(&i, u64::MAX);
        assert_eq!(dropped, 0);
        let named = [
            "/home/p/Games/Claysong/bin",
            "/home/p/.cache/mesa_shader_cache",
            "/home/p/.cache/mesa_shader_cache_sf",
            "/home/p/.cache/mesa_shader_cache_db",
            "/home/p/.cache/AMD/VkCache",
            "/home/p/.cache/nvidia",
            "/home/p/.nv",
            "/home/p/.local/share/vulkan",
            "/home/p/.config/vulkan",
            "/home/p/.config/MangoHud",
            "/home/p/.config/vkBasalt",
            "/home/p/.Xauthority",
            "/home/p/.config/pulse",
            "/home/p/.config/pipewire",
            "/home/p/.asoundrc",
            "/home/p/.drirc",
            "/home/p/.local/share/claysong/ngx",
            "/home/p/.local/share/Steam/ubuntu12_64",
            "/home/p/dlss",
            "/home/p/fossilize",
            "/home/p/.config/openxr/1/active_runtime.json",
            "/home/p/xr/lib/wivrn",
            "/home/p/Games/Claysong/longshot-game-process",
            "/home/p/Games/Claysong/longshot_vk.so",
            "/home/p/Games/Claysong/game.so",
        ];
        for r in all.iter().filter(|r| r.path.starts_with("/home/p")) {
            assert!(named.iter().any(|n| r.path == Path::new(n)), "a rule under the home: {}", r.path.display());
        }
        assert!(allows(&all, "/tmp/claysong-1000/x", W | FS_MAKE_REG) && allows(&all, "/home/p/fossilize/x", W));
        let roots = served_roots(&i);
        let root = |p: &str| roots.iter().find(|(_, q, _)| q == Path::new(p)).map(|(a, _, _)| *a);
        let game = "/home/p/Games/Claysong";
        assert_eq!(root(game), Some(Access::Read));
        for sub in GAME_SUBDIRS {
            assert_eq!(root(&format!("{game}/{sub}")), Some(Access::Write), "{sub}");
        }
        assert_eq!(
            root("/home/p/.local/share/claysong/mouse_sens.txt"),
            Some(Access::FileWrite),
            "written whole, its stand-in its own"
        );
        assert_eq!(root("/home/p/.cache/claysong/longshot-builder/shaders/s1/nv"), Some(Access::Write), "the caches");
        assert!(root(&format!("{game}/language.txt")).is_none(), "language.txt: the game writes none");
        assert!(root(&format!("{game}/bug-reports")).is_none(), "bug-reports/ the builder's");
        assert_eq!(root("/home/p/.local/share/claysong"), Some(Access::FileRead), "the user folder only listed");
        for sub in USER_SUBDIRS {
            assert_eq!(root(&format!("/home/p/.local/share/claysong/{sub}")), Some(Access::Write), "{sub}");
        }
        assert_eq!(root("/home/p/profile/saves"), Some(Access::FileRead));
        assert_eq!(root("/home/p/profile/saves/modstore"), Some(Access::Write));
        assert_eq!(root("/home/p/Downloads/game.nup"), Some(Access::FileRead));
        assert_eq!(root("/home/p/.cache/claysong/shaders"), Some(Access::Write));
        assert_eq!(root("/home/p/.local/share/claysong/nfc"), Some(Access::Write));
        assert_eq!(root("/home/p/shots"), Some(Access::Write), "a diagnostic switch's folder");
        for lib in ["relative/ignored", "/home/p/dlss", "/home/p/fossilize", "/tmp/claysong-1000", "/home/p/.drirc"] {
            assert!(root(lib).is_none(), "{lib}: no root");
        }
        let mut paths: Vec<_> = roots.iter().map(|(_, p, _)| p.clone()).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), roots.len(), "one root a path");
        // (organized: the diagnostics in diagnostics/)
        let ro = served_roots(&input(false, false, false, true));
        let has = |p: &str| ro.iter().any(|(_, q, _)| q == Path::new(p));
        assert!(has(&format!("{game}/diagnostics/logs")) && !has(&format!("{game}/logs")));
        // (the guard: no written root at or above the game folder, or holding the program's files, whatever named it)
        let mut w = input(false, false, false, false);
        w.writable.extend(["/home/p/Games/Claysong", "/home/p/Games", "/home/p"].map(PathBuf::from));
        w.writable_files.push(PathBuf::from("/home/p/Games/Claysong/longshot_vk.so"));
        let mut notes = Vec::new();
        let wr = served_roots_noted(&w, &mut notes);
        let root = |p: &str| wr.iter().find(|(_, q, _)| q == Path::new(p)).map(|(a, _, _)| *a);
        assert_eq!(root(game), Some(Access::Read), "the game folder read alone, never written");
        assert!(root("/home/p/Games").is_none() && root("/home/p").is_none());
        assert!(root("/home/p/Games/Claysong/longshot_vk.so").is_none(), "the program's file");
        assert!(
            wr.iter()
                .all(|(a, p, _)| !matches!(a, Access::Write | Access::FileWrite) || !Path::new(game).starts_with(p))
        );
        for inside in ["cache", "modcache", "logs"] {
            assert!(root(&format!("{game}/{inside}")).is_some(), "{inside}: kept");
        }
        assert_eq!(notes.len(), 4, "each dropped root said: {notes:?}");
    }

    #[test]
    fn a_path_too_long_drops_its_rule() {
        let mut i = input(false, false, false, false);
        i.lib_read.push(PathBuf::from(format!("/{}", "a".repeat(PATH_MAX))));
        assert_eq!(rules(&i, u64::MAX).1, 1);
    }

    #[test]
    fn the_input_for_a_played_game() {
        let root = std::env::temp_dir().join(format!("l-sbx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, game, profile) = (root.join("home"), root.join("game"), root.join("profile"));
        for d in [&home, &game, &profile] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(game.join("image.bin"), "x").unwrap();
        std::fs::write(game.join("longshot-game-process"), "x").unwrap();
        let mut env = Env::new();
        env.insert("HOME".into(), home.clone().into());
        env.insert("LONGSHOT_PROFILE".into(), profile.clone().into());
        let cache = home.join(".cache/claysong/longshot-builder/shaders/s1/nv");
        env.insert("LONGSHOT_SHADER_CACHE".into(), cache.clone().into());
        let (i, _) = gathered(&env, &game.join("longshot-game-process"), &[], &game);
        let game = game.canonicalize().unwrap();
        assert_eq!(i.game_dir.as_deref(), Some(game.as_path()));
        assert!(
            cache.is_dir() && served_roots(&i).iter().any(|(a, p, _)| *a == Access::Write && *p == cache),
            "the builder's shader caches (LONGSHOT_SHADER_CACHE) made and written"
        );
        assert_eq!(i.user_dirs, vec![home.join(".local/share/claysong")]);
        assert!(home.join(".local/share/claysong/save").is_dir() && game.join("logs").is_dir());
        assert_eq!(i.save_dir.as_deref(), Some(profile.join("saves").as_path()));
        assert!(profile.join("saves/save-work").is_dir() && profile.join("settings").is_dir());
        assert!(i.read_only.contains(&profile.join("settings")) && !i.writable.contains(&profile.join("settings")));
        assert!(
            i.read_only.contains(&profile.join("profile.json"))
                && !i.writable_files.contains(&profile.join("profile.json"))
        );
        assert!(i.read_only.contains(&profile.join("trust.json")) && i.read_only.contains(&game.join("romfs")));
        // (the profile: no rule of the fence, the builder's roots alone, as Windows' plan has them: its saves/ save tree
        // written (the folder itself listed), its settings/ read (the builder writes its file: settings_write), its
        // profile.json and trust.json read alone (set_mods, trust), its mods/ read; nothing else of it)
        let (r, _) = rules(&i, u64::MAX);
        assert!(!r.iter().any(|r| r.path.starts_with(&profile)), "a rule in the profile");
        let mut mine: Vec<(String, &str)> = served_roots(&i)
            .into_iter()
            .filter_map(|(a, p, _)| Some((p.strip_prefix(&profile).ok()?.display().to_string(), a.name())))
            .collect();
        mine.sort();
        let mut want = vec![
            ("saves".to_owned(), "file-read"),
            ("saves/save".into(), "write"),
            ("saves/save-work".into(), "write"),
            ("saves/modstore".into(), "write"),
            ("settings".into(), "read"),
            ("profile.json".into(), "file-read"),
            ("trust.json".into(), "file-read"),
            ("mods".into(), "read"),
        ];
        want.sort();
        assert_eq!(mine, want, "the profile's roots");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The test mode's folder (`--mod-tests`, else `HOS_MOD_TESTS`) is read: the game names its mods
    /// (`CLAYSONG_DEV_MODS`) only once started, past the plan, and `dev.py game-tests` found no mod.
    #[test]
    fn the_test_mode_s_folder_is_read() {
        let root = std::env::temp_dir().join(format!("l-sbx-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, game, mods, other) = (root.join("home"), root.join("game"), root.join("mods"), root.join("other"));
        for d in [&home, &game, &mods.join("hud"), &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(game.join("image.bin"), "x").unwrap();
        std::fs::write(game.join("longshot-game-process"), "x").unwrap();
        let exe = game.join("longshot-game-process");
        let mut env = Env::new();
        env.insert("HOME".into(), home.clone().into());
        let (i, _) = gathered(&env, &exe, &[], &game);
        assert!(!i.read_only.contains(&mods), "no test run: not read");
        env.insert("HOS_MOD_TESTS".into(), mods.clone().into());
        let (i, _) = gathered(&env, &exe, &[], &game);
        assert!(i.read_only.contains(&mods), "HOS_MOD_TESTS read: {:?}", i.read_only);
        let args = [OsString::from("--mod-tests"), other.clone().into()];
        let (i, _) = gathered(&env, &exe, &args, &game);
        assert!(i.read_only.contains(&other) && !i.read_only.contains(&mods), "--mod-tests wins, as the game's");
        env.insert("HOS_MOD_TESTS".into(), "0".into());
        let (i, _) = gathered(&env, &exe, &[], &game);
        assert!(!i.read_only.contains(&mods), "HOS_MOD_TESTS=0: off");
        // (its results' folder, HOS_MOD_TESTS_OUT, made and written: the game wrote no results.json without it)
        let out = root.join("run/mod-tests");
        env.insert("HOS_MOD_TESTS_OUT".into(), out.clone().into());
        let (i, _) = gathered(&env, &exe, &[], &game);
        assert!(out.is_dir() && i.writable.contains(&out), "HOS_MOD_TESTS_OUT written: {:?}", i.writable);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An older build's `user/` in the game folder: moved into the new place by the channel's start (crate::user_folder,
    /// every start), and the plan serves the place that start chose: the new one once moved, the old one while it holds
    /// what cannot go.
    #[test]
    fn the_plan_serves_the_user_folder_the_start_chose() {
        let root = std::env::temp_dir().join(format!("l-sbx-old-user-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, game) = (root.join("home"), root.join("game"));
        for d in [&home, &game.join("user/save")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(game.join("image.bin"), "x").unwrap();
        std::fs::write(game.join("longshot-game-process"), "x").unwrap();
        std::fs::write(game.join("user/save/slot0"), "old").unwrap();
        let game = game.canonicalize().unwrap();
        let new = home.join(".local/share/claysong");
        let mut env = Env::new();
        env.insert("HOME".into(), home.clone().into());
        let exe = game.join("longshot-game-process");
        let written = |i: &Input, p: &Path| served_roots(i).iter().any(|(a, q, _)| *a == Access::Write && q == p);
        // (a clash keeps the old place: the plan serves it)
        std::fs::create_dir_all(new.join("save")).unwrap();
        std::fs::write(new.join("save/launcher-slot"), "theirs").unwrap();
        let get = |k: &str| var(&env, k).map(OsStr::to_owned);
        let mut notes = Vec::new();
        assert_eq!(crate::user_folder::user_of(&exe, &[], &game, &get, true, &mut notes), Some(game.join("user")));
        let (i, _) = gathered(&env, &exe, &[], &game);
        assert_eq!(i.user_dirs, vec![game.join("user")]);
        assert!(written(&i, &game.join("user/save")) && !written(&i, &new.join("save")));
        // (moved: the plan serves the new place)
        std::fs::remove_dir_all(new.join("save")).unwrap();
        assert_eq!(crate::user_folder::user_of(&exe, &[], &game, &get, true, &mut notes), Some(new.clone()));
        let (i, _) = gathered(&env, &exe, &[], &game);
        assert_eq!(i.user_dirs, vec![new.clone()]);
        assert!(written(&i, &new.join("save")) && new.join("save/slot0").is_file() && !game.join("user").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// DLSS's runtime as a build places it, in the game folder's `ngx/`: NGX opens it itself, so the folder is read and
    /// mapped by a rule, and written by neither a rule nor the file service. A symlink there names nothing.
    #[test]
    fn the_game_folder_s_dlss_runtime_is_read() {
        let root = std::env::temp_dir().join(format!("l-sbx-ngx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, game) = (root.join("home"), root.join("game"));
        for d in [&home, &game.join("ngx")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(game.join("image.bin"), "x").unwrap();
        std::fs::write(game.join("longshot-game-process"), "x").unwrap();
        std::fs::write(game.join("ngx/libnvidia-ngx-dlss.so.1"), "x").unwrap();
        let mut env = Env::new();
        env.insert("HOME".into(), home.clone().into());
        let start = || gathered(&env, &game.join("longshot-game-process"), &[], &game).0;
        let i = start();
        let ngx = game.canonicalize().unwrap().join("ngx");
        assert!(i.lib_read.contains(&ngx), "{:?}", i.lib_read);
        let (all, dropped) = rules(&i, u64::MAX);
        assert_eq!(dropped, 0);
        let runtime = ngx.join("libnvidia-ngx-dlss.so.1");
        let runtime = runtime.to_str().unwrap();
        assert!(allows(&all, runtime, FS_READ_FILE) && !allows(&all, runtime, FS_WRITE_FILE));
        assert!(
            !served_roots(&i)
                .iter()
                .any(|(a, p, _)| *a == Access::Write && (p.starts_with(&ngx) || ngx.starts_with(p)))
        );
        std::fs::rename(&ngx, root.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), &ngx).unwrap();
        assert!(!start().lib_read.contains(&ngx), "a symlink is not followed");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The user folder as the game folder's `user/`, a symlink to the real one (host/hos_main.c saves_dir keeps it): the
    /// game writes its saves through either spelling, and neither the user folder nor `user/` itself (the launcher's
    /// `launcher/`: its settings, builds and toolchains, code the launcher runs) is written or read past a listing.
    #[test]
    fn a_user_folder_linked_from_the_game_folder_is_written_in_its_folders_alone() {
        use crate::files_rules::{Op, Req, posix::o};
        use std::os::unix::ffi::OsStringExt;
        let root = std::env::temp_dir().join(format!("l-sbx-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, game, real) = (root.join("home"), root.join("game"), root.join("elsewhere/claysong"));
        for d in [&home, &game, &real.join("launcher")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(game.join("image.bin"), "x").unwrap();
        std::fs::write(game.join("longshot-game-process"), "x").unwrap();
        std::fs::write(game.join("longshot_vk.so"), "x").unwrap();
        std::fs::write(real.join("launcher/settings.toml"), "x").unwrap();
        std::os::unix::fs::symlink(&real, game.join("user")).unwrap();
        let mut env = Env::new();
        env.insert("HOME".into(), home.clone().into());
        let (i, _) = gathered(&env, &game.join("longshot-game-process"), &[], &game);
        let (game, real) = (game.canonicalize().unwrap(), real.canonicalize().unwrap());
        let symlink = game.join("user");
        assert_eq!(i.user_dirs, vec![real.clone(), symlink.clone()], "the real folder and the symlink's spelling");
        assert!(
            i.program_files == vec![game.join("longshot-game-process"), game.join("longshot_vk.so")],
            "the program's files: {:?}",
            i.program_files
        );
        let roots = served_roots(&i);
        let at = |p: &Path| roots.iter().find(|(_, q, _)| q == p).map(|(a, _, _)| *a);
        for u in [&real, &symlink] {
            assert_eq!(at(u), Some(Access::FileRead), "{}: listed alone", u.display());
            for sub in USER_SUBDIRS {
                assert_eq!(at(&u.join(sub)), Some(Access::Write), "{}/{sub}", u.display());
            }
        }
        assert!(
            !roots.iter().any(|(a, p, _)| *a == Access::Write && (real.starts_with(p) || symlink.starts_with(p))),
            "no written root at or above the user folder"
        );
        // (served: the saves through both spellings; the launcher's folder through neither)
        let mut s = crate::files_linux::Service::new();
        for (a, p, _) in &roots {
            s.root(p, *a);
        }
        let open = |p: PathBuf, flags: u32| {
            let q = Req {
                op: Op::Open,
                args: [flags, 0o644, 0, 0],
                path: p.into_os_string().into_vec(),
                path2: Vec::new(),
            };
            s.serve(&q.put().unwrap()).2.is_some()
        };
        let new = o::WRONLY | o::CREAT | o::CLOEXEC;
        assert!(open(symlink.join("save/a"), new) && open(real.join("save/b"), new), "the saves through either spelling");
        assert!(real.join("save/a").is_file());
        for p in
            [symlink.join("launcher/settings.toml"), real.join("launcher/settings.toml"), symlink.join("x"), real.join("x")]
        {
            assert!(!open(p.clone(), o::WRONLY | o::CLOEXEC) && !open(p.clone(), new), "{} written", p.display());
            assert!(!open(p.clone(), o::CLOEXEC), "{} read", p.display());
        }
        assert!(!real.join("x").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A written folder a switch names (a diagnostic one, the NFC tags', the shader store) at or above the game folder or
    /// the program's is no root: the game would write its own program through the builder. One below it is.
    #[test]
    fn no_switch_writes_the_game_folder_or_above() {
        let root = std::env::temp_dir().join(format!("l-sbx-over-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, game) = (root.join("home"), root.join("games/claysong"));
        for d in [&home, &game] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(game.join("image.bin"), "x").unwrap();
        std::fs::write(game.join("longshot-game-process"), "x").unwrap();
        let game = game.canonicalize().unwrap();
        let above = game.parent().unwrap().to_path_buf();
        let mut env = Env::new();
        env.insert("HOME".into(), home.clone().into());
        // (a profile: its settings are its own, not the game folder's, step 11's to narrow)
        std::fs::create_dir_all(root.join("profile")).unwrap();
        env.insert("LONGSHOT_PROFILE".into(), root.join("profile").into());
        env.insert("RX_VK_SHOTS".into(), game.clone().into());
        env.insert("HOS_PROFILE_DIR".into(), above.clone().into());
        env.insert("HOS_SAMPLE_FILE".into(), game.join("samples.txt").into());
        env.insert("CLAYSONG_NFC_DIR".into(), above.clone().into());
        env.insert("LONGSHOT_SHADER_STORE".into(), game.clone().into());
        env.insert("RX_VK_DUMP".into(), game.join("dumps").into());
        env.insert("LONGSHOT_SHADER_CACHE".into(), above.clone().into());
        let (i, notes) = gathered(&env, &game.join("longshot-game-process"), &[], &game);
        assert!(i.shader_store.is_none(), "the store at the game folder");
        let roots = served_roots(&i);
        for (a, p, _) in &roots {
            assert!(
                !(*a == Access::Write && game.starts_with(p)),
                "a written root at or above the game folder: {}",
                p.display()
            );
        }
        assert!(roots.iter().any(|(a, p, _)| *a == Access::Write && *p == game.join("dumps")), "one below it kept");
        for what in [
            "RX_VK_SHOTS",
            "HOS_PROFILE_DIR",
            "HOS_SAMPLE_FILE",
            "CLAYSONG_NFC_DIR",
            "LONGSHOT_SHADER_STORE",
            "LONGSHOT_SHADER_CACHE",
        ] {
            assert!(notes.iter().any(|n| n.starts_with(&format!("sandbox: {what}="))), "{what} said");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Every folder the environment names passes `narrow()`: one that is the home, above it, the root or a system
    /// folder gives no rule.
    #[test]
    fn no_folder_from_the_environment_is_too_wide() {
        let root = std::env::temp_dir().join(format!("l-sbx-wide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, game) = (root.join("home"), root.join("game"));
        for d in [&home, &game, &home.join("lib")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(game.join("image.bin"), "x").unwrap();
        std::fs::write(game.join("longshot-game-process"), "x").unwrap();
        let h = home.display().to_string();
        let mut env = Env::new();
        env.insert("HOME".into(), home.clone().into());
        for (k, v) in [
            ("CLAYSONG_NFC_DIR", h.clone()),
            ("MESA_SHADER_CACHE_DIR", "/".into()),
            ("__GL_SHADER_DISK_CACHE_PATH", h.clone()),
            ("SDL_GAMECONTROLLERCONFIG_FILE", root.display().to_string()),
            ("LD_LIBRARY_PATH", format!("/:{h}:{h}/lib")),
            ("LD_PRELOAD", "/x.so".into()),
            ("VK_ADD_LAYER_PATH", format!("{h}:/home")),
            ("STEAM_COMPAT_CLIENT_INSTALL_PATH", "/".into()),
            ("XR_RUNTIME_JSON", "/".into()),
        ] {
            env.insert(k.into(), v.into());
        }
        let (i, _) = gathered(&env, &game.join("longshot-game-process"), &[], &game);
        let (r, _) = rules(&i, u64::MAX);
        for at in [format!("{h}/secret"), format!("{}/x", root.display()), "/x".into(), "/home/x".into()] {
            assert!(!allows(&r, &at, FS_READ_FILE) && !allows(&r, &at, W), "{at}");
        }
        for (_, p, _) in served_roots(&i) {
            assert!(p != home && !home.starts_with(&p), "a root at or above the home: {}", p.display());
        }
        assert!(allows(&r, &format!("{h}/lib/x.so"), FS_EXECUTE), "a narrow folder still given");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A player's claysong_env.txt with `HOS_CONTROL` (a bare name, made whole in the game folder), or the environment
    /// with one under `$XDG_RUNTIME_DIR`: the rules are the same as without it, no write or socket right anywhere new.
    #[test]
    fn hos_control_widens_no_rule() {
        let root = std::env::temp_dir().join(format!("l-sbx-ctl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, game, profile, run) = (root.join("home"), root.join("game"), root.join("profile"), root.join("run"));
        for d in [&home, &game, &profile, &run] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(game.join("image.bin"), "x").unwrap();
        std::fs::write(game.join("longshot-game-process"), "x").unwrap();
        let program = game.join("longshot-game-process");
        let mut base = Env::new();
        base.insert("HOME".into(), home.clone().into());
        base.insert("LONGSHOT_PROFILE".into(), profile.clone().into());
        base.insert("XDG_RUNTIME_DIR".into(), run.clone().into());
        let rules_for = |env: &Env| {
            // (the environment as crate::game_env finishes it: the profile's file of switches' lines in it)
            let mut env = env.clone();
            let real = |k: &str| var(&env, k).map(OsStr::to_os_string);
            let resolved = crate::game_env::resolve(&real, &game, Some(&game));
            for (k, v) in resolved.set {
                env.insert(k.into(), v.into());
            }
            let (i, _) = gathered(&env, &program, &[], &game);
            rules(&i, u64::MAX).0
        };
        std::fs::write(profile.join("claysong_env.txt"), "RX_VK_NOOPT=1\n").unwrap();
        let without = rules_for(&base);
        std::fs::write(profile.join("claysong_env.txt"), "HOS_CONTROL=ctl\n").unwrap();
        let from_file = rules_for(&base);
        let mut env = base.clone();
        env.insert("HOS_CONTROL".into(), run.join("control.sock").into());
        let from_env = rules_for(&env);
        let game = game.canonicalize().unwrap();
        for r in [&from_file, &from_env] {
            for at in [game.join("x"), game.join("ctl"), run.join("x"), run.join("bus")] {
                let at = at.display().to_string();
                assert!(!allows(r, &at, W) && !allows(r, &at, FS_MAKE_SOCK) && !allows(r, &at, FS_MAKE_REG), "{at}");
            }
            let paths = |r: &[Rule]| r.iter().map(|r| (r.path.clone(), r.access)).collect::<Vec<_>>();
            assert_eq!(paths(r), paths(&without), "HOS_CONTROL gives the game no rule");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_game_started_from_abi_9_is_confined_before_its_exec() {
        let _one = pads_runs();
        if landlock_abi() < ABI_BUILDER {
            return; // (an older kernel: the private folders too, which this test does not make)
        }
        let root = std::env::temp_dir().join(format!("l-sbx-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        // (the root folder listed by no rule; told so in hello's start, not its environment; no new privileges; the
        // home's other files neither read)
        let script = "ls / >/dev/null 2>&1 && exit 3; env | grep -q '^CLAYSONG_SANDBOX_' && exit 4; \
                      grep -q '^NoNewPrivs:.*1' /proc/self/status || exit 5; cat \"$HOME/secret\" 2>/dev/null && exit 6; exit 0";
        std::fs::write(root.join("home/secret"), "k").unwrap();
        let mut c = std::process::Command::new("/bin/sh");
        c.args(["-c", script]).current_dir(&root).env("HOME", root.join("home")).env_remove("LONGSHOT_PROFILE");
        let start = crate::channel::SharedStart::default();
        let status = crate::run_game_with(&mut c, &mut |_| {}, None, Some(&start)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(status.code(), Some(0), "the child was not confined as asked");
        let said = start.lock().unwrap().clone();
        assert!(
            said.landlock >= ABI_BUILDER && said.private == Some((1, 0)),
            "hello says the ABI, no folders needed: {said:?}"
        );
        // (unconfined, the pads the builder's all the same: the slot's end there in the game, across the exec)
        let mut off = std::process::Command::new("/bin/sh");
        off.args(["-c", "ls / >/dev/null && [ -n \"$CLAYSONG_PADS_FD\" ] && [ -e /proc/self/fd/$CLAYSONG_PADS_FD ]"])
            .env("HOS_SANDBOX", "0");
        let start = crate::channel::SharedStart::default();
        let status = crate::run_game_with(&mut off, &mut |_| {}, None, Some(&start)).unwrap();
        assert!(status.success(), "HOS_SANDBOX=0 leaves it unconfined, its pads slot given");
        assert_eq!(start.lock().unwrap().landlock, 0, "and hello says it is not confined");
    }

    #[test]
    fn the_pads_slot_is_every_start_s_but_the_preparation_s() {
        let mut prep = std::process::Command::new("/bin/true");
        prep.args(["--prepare-shaders", "--compile-shaders", "most"]);
        assert!(pads_slot(&mut prep).is_none(), "the preparation runs no game");
        assert!(!prep.get_envs().any(|(k, _)| k == PADS_VAR));
        let _one = pads_runs();
        let mut game = std::process::Command::new("/bin/true");
        game.env("HOS_SANDBOX", "0");
        let first = pads_slot(&mut game).expect("an unconfined start's slot");
        assert!(game.get_envs().any(|(k, v)| k == PADS_VAR && v.is_some()), "its end named for the game");
        assert!(reconnect("pads").is_ok(), "made again while the run lasts");
        // (a restart's slot made before the first is dropped: the first's end leaves the second's run)
        let second = pads_slot(&mut std::process::Command::new("/bin/true")).unwrap();
        drop(first);
        assert!(reconnect("pads").is_ok(), "the later start's run stays");
        drop(second);
        assert!(reconnect("pads").is_err(), "not after the run");
    }

    /// The tests that make pads slots (the run's global), one at a time.
    fn pads_runs() -> std::sync::MutexGuard<'static, ()> {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn strict_never_starts_unconfined_and_the_preparation_is_only_the_first_argument() {
        assert!(prepare_run(&["--prepare-shaders", "--compile-shaders", "most"]));
        assert!(!prepare_run(&["image.bin", "--prepare-shaders"]), "anywhere else it is no preparation");
        assert!(!prepare_run::<&str>(&[]));
        let mut c = std::process::Command::new("/bin/true");
        c.env("HOS_SANDBOX", "strict").args(["x", "--prepare-shaders"]);
        assert!(!may_start_unconfined(&c));
        let mut c = std::process::Command::new("/bin/true");
        c.env("HOS_SANDBOX", "STRICT").arg("--prepare-shaders");
        assert!(may_start_unconfined(&c), "the preparation runs no game");
        for v in ["1", "", "auto", "0"] {
            let mut c = std::process::Command::new("/bin/true");
            c.env("HOS_SANDBOX", v);
            assert!(may_start_unconfined(&c), "{v}");
        }
    }

    #[test]
    fn the_game_s_arguments() {
        let a =
            args_of(&["--romfs", "r", "--user", "u", "--compile-shaders", "most", "img.bin", "x"].map(OsString::from));
        assert_eq!(
            (a.romfs.as_deref(), a.user.as_deref(), a.image.as_deref()),
            (Some("r".as_ref()), Some("u".as_ref()), Some("img.bin".as_ref()))
        );
        let a = args_of(&["--mod-tests", "/m", "img.bin"].map(OsString::from));
        assert_eq!((a.mod_tests.as_deref(), a.image.as_deref()), (Some("/m".as_ref()), Some("img.bin".as_ref())));
    }
}
