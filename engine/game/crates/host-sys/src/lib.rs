//! The host's side of the game boundary, as Rust: what `host/game_host.h` gives the game (game/DESIGN.md).
//!
//! The game side calls the host only through this crate. [`ffi`] has the C declarations; the modules below wrap
//! each in a function that is safe to call, so the rest of the game side holds no `extern` block and no `unsafe` for
//! the host. Guest memory itself is the `guest` crate's: this one hands it only addresses and host pointers.
//!
//! With the feature `fake`, the same functions talk to [`fake`], an in-process stand-in host (guest memory in
//! buffers, a log kept in memory, a clock the test sets), for game-free tests. The game never builds with it.
//!
//! [`ffi`] binds `host/game_host.h` by its own names, generated from the header (game/tools/ffi-gen), with the records
//! it takes in [`ffi_types`]: every declaration is a function or global the host defines. Every wrapper below is over
//! a function the header declares.
#![allow(unsafe_code)]

/// Whether this build has the stand-in host (the feature `fake`): every call answered in memory, no host's C reached.
/// Cargo turns a feature on for every crate of one invocation, so a check of the whole workspace (`cargo clippy
/// --workspace`, `cargo test --workspace`) builds the game's crates with it, through `modtool`. A binary that links the
/// game must never have it on: `longshot-game`'s `game_init` refuses to start with it. Build the game (`cargo build -p
/// longshot-rs`) and the builder in separate cargo invocations, never together.
pub const FAKE: bool = cfg!(feature = "fake");

pub mod bindings;
pub mod ctx;
#[cfg(feature = "fake")]
pub mod fake;
// (generated from host/game_host.h by game/tools/ffi-gen, left as it writes it)
#[rustfmt::skip]
pub mod ffi;
pub mod ffi_types;
pub mod movies;
pub mod output_preview;
pub mod settings_abi;
pub mod settings_connection;

pub use ctx::Ctx;

use std::ffi::{CStr, CString, c_char};

/// A Rust string as a C string, its interior NULs dropped (a log line, a path, a name never holds one on purpose).
#[cfg_attr(feature = "fake", allow(dead_code))]
fn c_string(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

/// A C string the host owns as a Rust string (lossy for bytes that are not UTF-8), `None` for null.
#[cfg(not(feature = "fake"))]
fn host_str(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the host returns null or a NUL-terminated string that lives at least until the next call of the same
    // function; it is copied out at once.
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

/// Guest memory: the host's window over the guest's address space.
pub mod mem;

/// Calling the game's own functions.
pub mod call;

/// Single-precision arithmetic exactly as the lifted code does it (the runtime's helpers the lift falls back to), for a
/// hook that stands in for a guest float instruction: the value and its NaNs are Arm's, under the thread's FPCR.
pub mod fpe;

pub mod start {
    //! The start-up timeline's marks (`host/start_timeline.h`, docs/dev/reference/profiling.md).

    /// The stage `key` (`[a-z0-9_]`) of the start reached now; a key marked again keeps its first time.
    pub fn mark(key: &'static core::ffi::CStr) {
        #[cfg(not(feature = "fake"))]
        // SAFETY: a static NUL-terminated string, kept by the host as it is.
        unsafe {
            crate::ffi::hos_start_mark(key.as_ptr());
        }
        #[cfg(feature = "fake")]
        let _ = key;
    }
}

/// The game's log (`claysong_log.txt`).
pub mod log;

mod os_clock;

/// Clocks and counters.
pub mod time;

/// What this build is.
pub mod info;

/// The named locations of this game build (the lift's table of them).
pub mod locations;

/// The host's own features that sit on the game's sites: the game side's callbacks read the site's registers and hand
/// them over.
pub mod features;

/// The host's C callbacks for the game's sites (the zstd decodes'), as function pointers for
/// a site's `Handler::C`. Under the stand-in host each is a callback that does nothing (0), so tests linking without the
/// host.
pub mod sites;

/// The renderer's state on the rendering sites (`host/nn_vi.c` sets it from the Insert menu's rows at each present): what
/// the core's callbacks there read (`game_core::render`), and what they hand back to the host.
pub mod render;

/// The game's folders and switches.
pub mod paths;

/// The control bridge (host/control.c): the developer's and the tests' commands and watches.
pub mod control;

/// The game's channel to the builder that started it (host/builder_channel.h, `CLAYSONG_BUILDER_CHANNEL`).
pub mod builder;

/// Waits on a word another thread changes (WaitOnAddress, a futex).
pub mod sync;

/// The guest threads' virtual cores and the scheduling trace.
pub mod sched;

/// The renderer's and the host's own options, still numbered (the game's settings are the game side's, by key).
pub mod options;

/// The controller, the keyboard and the mouse, as the game sees them.
///
/// The mods' controller (the pad as the game read it, a mod's replacement and presses, its rumble and its pointer
/// capture) is `host/game_host.h`'s `hos_pad_*`, `hos_pointer_*` and `hos_rumble_mod` (host/pad_mods.c,
/// host/pad_sdl.c). The host has buttons by the HID's bits and sticks of -32767 to 32767; [`Pad`] is the API's: its
/// buttons in the API's order ([`HID_BITS`] maps them) and its sticks -1 to 1.
pub mod input;

/// Input recordings (host/input_movie.c, issue 1113): what the game side records and a replay gives back.
pub mod movie;

/// The free mouse in the game's own menus (host/display.c). Windows only, as the game's menus' mouse is: elsewhere the
/// host has none of it, no pointer is had and nothing is held.
pub mod mouse;

/// The game's own files as the host indexes them (the dump's RomFS, before any mod's layer).
pub mod romfs;

/// The renderer's CPU texture decoder, for an upscale recipe's job (the game's own pictures of its textures).
pub mod textures;

/// The game folder's own files.
pub mod files;

/// The mods' network engine (`host/net_connection.c` over `host/net_engine.c`): WebSockets, HTTPS and the system mods' local
/// IPC. The game side calls it at the acquire phase, one call at a time; nothing here waits on the network. With the
/// feature `fake`, an in-memory engine a test scripts ([`crate::fake::net`]).
pub mod net;

/// The run: switches set at the start, the game's quit, background threads (`host/game_host.h`).
pub mod run;

/// The walks hot reload makes of the mods' folders (`host/mod_watch.c`, re-exported by `game_host.h`), for the game
/// side's watch thread (`api::watch`) where no notice comes, and the notices' type (the builder's).
///
/// The stand-in host (feature `fake`): the walks' numbers are 0.
pub mod watch;

// (kept for the stand-in host's own messages; the real host's strings are read with host_str)
#[cfg(feature = "fake")]
#[allow(dead_code)]
fn host_str(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: as the real one's.
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

/// The button prompts' files, which the host builds.
pub mod prompts;
