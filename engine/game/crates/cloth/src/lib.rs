//! `HOS_NATIVE_CLOTH`: thirteen pieces of the game's Havok cloth on host code, bit for bit. On by default;
//! `HOS_NATIVE_CLOTH=0` runs all of it lifted.
//!
//! The pieces (the kernels are `kernels/cloth_*.cpp`, each written from a behavioural spec:
//! docs/dev/reference/native-cloth/). Three whole functions, hooked at their entry ([`whole`]):
//!
//! | piece | routine | what |
//! |---|---|---|
//! | bend | `f_81c7f880` | the bending pass (four particles a record) |
//! | anchor | `f_81c7bd00` | the skinned-anchor distance pass (a particle back towards a skinned vertex) |
//! | pm | `f_81cdff40` | "Prepare Matrices" of the object-space skinning: three 4x4 products an entry |
//!
//! Ten loops inside larger routines, each hooked where its loop is entered, the rest of the routine lifted:
//!
//! | piece | routine | what |
//! |---|---|---|
//! | connection | `f_81c86720` | the standard connection constraints' loop (two particles a connection; [`links`]) |
//! | bend connection | `f_81c7d2e0` | the bend connection constraints' loop (a min / max distance a connection; [`links`]) |
//! | tether | `f_81c88940` | the tethers' loop (one particle pulled towards another; [`links`]) |
//! | aabb | `f_81b38800` | hclSimClothInstance::updateAabbs: the instance's three boxes over its particles ([`loops`]) |
//! | cull | `f_81b5a3c0` | the capsule collidable's cull: the list of the particles inside its box ([`loops`]) |
//! | verlet | `f_81c66a60` | _integrateTask's Verlet loop: the particles' new positions ([`loops`]) |
//! | capsule, capsule tail | `f_81b8c000` | the capsule collidable's batch kernel, mode 0: its batches of 16 particles, every one of a call, and the up to 15 particles left over, one at a time (two hooks; [`collide`]) |
//! | sphere | `f_81c1a240` | the sphere collidable's batch kernel, mode 0: its batches of 16 particles (its particles left over run lifted; [`collide`]) |
//! | skin | `f_81db9a40` | hclObjectSpaceSkinPOperator's Object Space Deform: its block loop, 16 vertices a block by 4, 3, 2 or 1 bones (a hook at the block's head: blocks of the other kinds run lifted; [`skin`]) |
//! | bones | `f_81ce6500` | Mesh Bone Deform: its bone loop, a bone's frame from a triangle of particles ([`loops`]) |
//!
//! connection, bend connection and tether are Havok timer scopes around their loop: their hook sits at the end of the loop's
//! set-up, so the scope (its calls, its thread-local stream) stays lifted.
//!
//! What a hook hands back: what the code after it reads, and nothing else. A whole function: the memory it writes (pm
//! also seven vector values some of its callers read). A loop done whole: the few registers the rest of its routine
//! reads (the boxes' six corners, the cull's count, a collision's list position; most hand back none), and the site
//! jumps to the loop's way out. A loop a kernel stops part way (connection, bend connection, tether, the collisions, skin): the
//! loop's own state for the first record not done, and the lifted loop goes on from there.
//!
//! Each hook is a hook site (docs/dev/reference/hooks.md): the `cloth.*` rows of `game/sites/sites.toml` (what each
//! is, and where it is in the supported build). The callbacks are engine callbacks ([`callbacks`], installed at start by
//! `game_core::engine`); the sites at the loops' ways out (`cloth.*End`) get theirs only in check mode.
//!
//! - `HOS_NATIVE_CLOTH=0`: no callback is installed: every call runs lifted, as without this.
//! - unset or `1`: a call, or its records up to the first one a kernel cannot give the game's bits for, on the host;
//!   the rest runs lifted.
//! - `check`: the kernel into copies of the memory it writes, then the lifted code for real, then both compared at the
//!   loop's way out (a whole function: at its return): every byte the call could write, what the hook hands back, and
//!   FPSR; for the whole functions and the connection, bend connection and tether loops also the callee-saved registers. The lifted
//!   result is the one kept. A call the kernel did only in part, or whose copy would not see what the game sees (its
//!   records or particle data among the particles written), is not compared (counted). Slow: for a look in the game.
//!
//! What a kernel takes: the float-mode gate ([`gate_open`]: FPCR at its default but FZ), and records whose every float
//! operation provably gives the same bits on IEEE as on Arm (operands zero or within a range where nothing can be tiny,
//! infinite or NaN); what IEEE cannot be shown to give, a kernel does lane by lane with the Arm's own operations or
//! leaves to the lifted code. FPSR is left as it is: the lifted code raises none of its cumulative flags, so the hooks
//! put none in. Every page a kernel wrote is marked for the renderer's write watch, as the lifted stores mark theirs.
//! Memory: the u16 particle indices reach 1 MB from each base, so that whole reach must be guest memory.
//!
//! The log: an `cloth` line at most every 10 s while calls come ([`stats`]), and the first mismatch's detail.
//! `HOS_CLOTH_DECLINES=1` and `HOS_CLOTH_CAPTURE=<folder>` say why records run lifted ([`declines`]).
#![allow(unsafe_code)]

#[cfg(target_arch = "x86_64")]
mod check;
#[cfg(target_arch = "x86_64")]
mod collide;
#[cfg(target_arch = "x86_64")]
mod declines;
#[cfg(target_arch = "x86_64")]
mod ffi;
#[cfg(target_arch = "x86_64")]
mod layout;
#[cfg(target_arch = "x86_64")]
mod links;
#[cfg(target_arch = "x86_64")]
mod loops;
#[cfg(target_arch = "x86_64")]
mod mem;
#[cfg(target_arch = "x86_64")]
mod regs;
#[cfg(target_arch = "x86_64")]
mod skin;
#[cfg(target_arch = "x86_64")]
mod stats;
#[cfg(target_arch = "x86_64")]
mod whole;

#[cfg(target_arch = "x86_64")]
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};
#[cfg(target_arch = "x86_64")]
use std::sync::Mutex;

#[cfg(target_arch = "x86_64")]
use game_sites::{SiteCx, SiteId};
use game_sites::SiteFn;
#[cfg(target_arch = "x86_64")]
use host_sys::ctx::Ctx;

#[cfg(target_arch = "x86_64")]
use crate::regs::Regs;

/// How the cloth runs (`HOS_NATIVE_CLOTH`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Everything lifted.
    Off,
    /// The kernels where they give the game's bits, the rest lifted (the default).
    On,
    /// Both, compared; the lifted result kept.
    Check,
}

#[cfg(not(target_arch = "x86_64"))]
#[must_use]
pub fn mode() -> Mode { Mode::Off }
#[cfg(not(target_arch = "x86_64"))]
#[must_use]
pub fn callbacks() -> Vec<(&'static str, SiteFn)> { Vec::new() }
#[cfg(not(target_arch = "x86_64"))]
pub fn end() {}

#[cfg(target_arch = "x86_64")]
/// `HOS_NATIVE_CLOTH` as read (bit 7: its start line not yet logged; 0xff: not read).
static MODE: AtomicU8 = AtomicU8::new(0xff);
const UNLOGGED: u8 = 0x80;

/// Check mode's ways out the host has no site for: (the first, how many), said in the start line.
#[cfg(target_arch = "x86_64")]
static ENDS_MISSING: Mutex<(Option<&'static str>, usize)> = Mutex::new((None, 0));

/// A switch by the switches' one rule (`env_on`): unset, "", "0", "false", "off" or "no" (any case) is off.
pub(crate) fn switch_on(name: &str) -> bool {
    host_sys::paths::switch(name).is_some_and(|v| value_on(&v))
}

fn value_on(v: &str) -> bool {
    let t = v.trim_matches([' ', '\t']);
    !(t.is_empty() || ["0", "false", "off", "no"].iter().any(|w| t.eq_ignore_ascii_case(w)))
}

fn read_mode() -> Mode {
    match host_sys::paths::switch("HOS_NATIVE_CLOTH") {
        None => Mode::On,
        Some(v) if !value_on(&v) => Mode::Off,
        Some(v) if v.trim_start().starts_with(['c', 'C']) => Mode::Check,
        Some(_) => Mode::On,
    }
}

#[cfg(target_arch = "x86_64")]
fn mode_bits() -> u8 {
    let m = MODE.load(Relaxed);
    if m != 0xff {
        return m;
    }
    let read = read_mode() as u8 | UNLOGGED;
    match MODE.compare_exchange(0xff, read, Relaxed, Relaxed) {
        Ok(_) => read,
        Err(now) => now,
    }
}

#[cfg(target_arch = "x86_64")]
fn mode_of(bits: u8) -> Mode {
    match bits & !UNLOGGED {
        0 => Mode::Off,
        1 => Mode::On,
        _ => Mode::Check,
    }
}

/// `HOS_NATIVE_CLOTH`, read once.
#[must_use]
#[cfg(target_arch = "x86_64")]
pub fn mode() -> Mode {
    mode_of(mode_bits())
}

/// The mode at a hook's call: the first call says it in the log (the start line; the callbacks are installed before
/// the log is open).
#[cfg(target_arch = "x86_64")]
fn mode_at_call() -> Mode {
    let m = mode_bits();
    if m & UNLOGGED != 0 && MODE.compare_exchange(m, m & !UNLOGGED, Relaxed, Relaxed).is_ok() {
        let mode = mode_of(m);
        if mode != Mode::Off {
            host_sys::log::info(&format!(
                "cloth: thirteen pieces of the cloth on the host (HOS_NATIVE_CLOTH{})",
                if mode == Mode::Check {
                    "=check: each call compared with the lifted code, which is kept"
                } else {
                    ", on by default; =0 runs them lifted"
                }
            ));
            let missing = *ENDS_MISSING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let (Mode::Check, (Some(first), n)) = (mode, missing) {
                host_sys::log::info(&format!(
                    "cloth: the host has no site for {n} of check mode's compares (the first: {first}): those \
                     passes are not compared"
                ));
            }
        }
    }
    mode_of(m)
}

/// The cloth's engine callbacks, by site: none with `HOS_NATIVE_CLOTH=0`; the ways out's (check mode's compares) only
/// in check mode. Called once at start (`game_core::engine::install`).
#[must_use]
#[cfg(target_arch = "x86_64")]
pub fn callbacks() -> Vec<(&'static str, SiteFn)> {
    let m = mode();
    let mut v = Vec::new();
    if m == Mode::Off {
        return v;
    }
    v.extend_from_slice(ENGINE);
    if m == Mode::Check {
        let mut missing = ENDS_MISSING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *missing = (None, 0);
        for &(site, f) in ENDS {
            if SiteId::by_name(site).is_none() {
                missing.0.get_or_insert(site);
                missing.1 += 1;
            }
            v.push((site, f));
        }
    }
    v
}

/// The hooks, on from the start.
#[cfg(target_arch = "x86_64")]
const ENGINE: &[(&str, SiteFn)] = &[
    ("cloth.bend", whole::on_bend),
    ("cloth.anchor", whole::on_anchor),
    ("cloth.matrices", whole::on_matrices),
    ("cloth.links", links::on_links),
    ("cloth.bendLinks", links::on_bend_links),
    ("cloth.tethers", links::on_tethers),
    ("cloth.boxes", loops::on_boxes),
    ("cloth.cull", loops::on_cull),
    ("cloth.verlet", loops::on_verlet),
    ("cloth.bones", loops::on_bones),
    ("cloth.capsule", collide::on_capsule),
    ("cloth.capsuleTail", collide::on_capsule_tail),
    ("cloth.sphere", collide::on_sphere),
    ("cloth.skin", skin::on_skin),
];

/// Check mode's compares, at the loops' ways out.
#[cfg(target_arch = "x86_64")]
const ENDS: &[(&str, SiteFn)] = &[
    ("cloth.linksEnd", links::on_links_end),
    ("cloth.bendLinksEnd", links::on_bend_links_end),
    ("cloth.tethersEnd", links::on_tethers_end),
    ("cloth.boxesEnd", loops::on_boxes_end),
    ("cloth.cullEnd", loops::on_cull_end),
    ("cloth.verletEnd", loops::on_verlet_end),
    ("cloth.bonesEnd", loops::on_bones_end),
    ("cloth.capsuleRecordsEnd", collide::on_capsule_records_end),
    ("cloth.capsuleEnd", collide::on_capsule_end),
    ("cloth.sphereRecordsEnd", collide::on_sphere_records_end),
    ("cloth.skinEnd", skin::on_skin_end),
];

/// At the close (the game's shutdown): the run's last counts and declines, when `HOS_CLOTH_DECLINES` or a capture is
/// on.
#[cfg(target_arch = "x86_64")]
pub fn end() {
    if mode() != Mode::Off {
        declines::end();
    }
}

/// The kernels' float-mode gate. The lift computes the game's floats by the host's model
/// (builder/crates/sem/src/fp.rs): FPCR.FZ and DN are read, NaNs are the Arm's, and none of FPSR's cumulative flags
/// (IOC, DZC, OFC, UFC, IXC, IDC) is raised. A kernel is written for FPCR at its default but FZ (round to nearest, no
/// DN, AHP, FZ16, trap enables or FEAT_AFP bits): that is the gate, whatever FPSR holds. The lifted code raises no
/// cumulative flag, so the host raises none either: each kernel is told that every one of them is set already
/// ([`FPSR_IN`], so it has none to follow), and what it reports is not put into FPSR.
#[cfg(target_arch = "x86_64")]
pub(crate) fn gate_open(r: &Regs) -> bool {
    r.fpcr & FPCR_MASK == 0
}

const FPCR_MASK: u64 = 0x06C8_FF07 | 1 << 32;

/// The float status a kernel is told is set already: IOC, DZC, OFC, UFC, IXC, IDC.
pub(crate) const FPSR_IN: u32 = 0x9f;

/// What a hook's answer was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    /// Check mode: the call cannot be compared (its copy refused).
    Refused,
    /// Declined: nothing written; the lifted code does every record.
    Declined,
    /// Every record done.
    Done,
    /// The first `n` records done; the lifted code does the rest.
    Part(u64),
    /// Nothing to do (no record).
    Empty,
}

/// A whole call declined, `what` why (noted for `HOS_CLOTH_DECLINES`).
#[cfg(target_arch = "x86_64")]
pub(crate) fn decline(what: &'static str) -> Answer {
    declines::decline(what);
    Answer::Declined
}

/// The context of the running hook.
#[cfg(target_arch = "x86_64")]
fn ctx(cx: &mut SiteCx<'_, '_>) -> *mut Ctx {
    cx.guest().as_raw()
}

/// The registers of the running hook's context.
#[cfg(target_arch = "x86_64")]
fn regs(c: *mut Ctx) -> Regs {
    // SAFETY: `c` is the context the lifted code handed the running hook.
    unsafe { Regs::load(c) }
}

/// The registers put back into the running hook's context.
#[cfg(target_arch = "x86_64")]
fn put(c: *mut Ctx, r: &Regs) {
    // SAFETY: as in regs.
    unsafe { r.store(c) }
}

/// Serialises the tests that use the crate's shared state (the mode, the totals, the declines' tables).
#[cfg(test)]
static TEST_LOCK: Mutex<()> = Mutex::new(());

/// A test's start: the stand-in host empty, the mode `m`, the totals and the declines at zero (the declines counted:
/// what runs natively is the same with them as without). Hold the guard for the test.
#[cfg(test)]
pub(crate) fn test_start(m: Mode) -> std::sync::MutexGuard<'static, ()> {
    let g = TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    host_sys::fake::reset();
    host_sys::fake::set_switch("HOS_CLOTH_DECLINES", "1");
    MODE.store(m as u8, Relaxed);
    stats::reset();
    declines::reset();
    check::PENDING.set(None);
    g
}

#[cfg(test)]
mod tests;
