//! Button prompts, a system mod (`system/prompts`, #2434): the prompts' textures and layouts changed where the game
//! keeps them while it runs, and what the builder keeps of their game files (README.md).
//!
//! The host's prompts (`host/prompts.c`) build the files served at the start and choose the runs of a change; the
//! host's memory-pool HLE (`host/nvn_native.c`) tells this mod of each pool the game makes and finalizes. The entries
//! the host calls are `longshot-game`'s (`sysmods.rs`, `game.h`), over the functions here. Each takes the lock of its
//! file: a finalize waits for a change being written, as the game frees the memory once it returns.

pub mod base;
pub mod live;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use api::mods::{Mod, ModCx, ModError};

use base::{Base, Patch, Run};
use live::{Pool, Put, Range, Region, Textures};

/// The mod's id.
pub const ID: &str = "system/prompts";

/// Button prompts: its work is the host's events'; nothing to start.
#[derive(Debug, Default)]
pub struct Prompts;

impl Mod for Prompts {
    fn start(&mut self, _cx: &mut ModCx<'_>) -> Result<(), ModError> {
        Ok(())
    }
}

api::native_mod!(Prompts);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

static TEXTURES: Mutex<Option<Textures>> = Mutex::new(None);
static LAYOUTS: Mutex<Option<Region>> = Mutex::new(None);
/// The textures' pool's storage once found (0 none): a finalize of another pool is told apart without the lock.
static POOL_LO: AtomicU64 = AtomicU64::new(0);
/// How many times the textures' pool was found: the host's part of the textures follows the file as served again.
static POOL_FOUND: AtomicU32 = AtomicU32::new(0);
/// Where the layouts are (0 not found, or gone).
static LAYOUTS_AT: AtomicU64 = AtomicU64::new(0);

/// The game's file (`rel` in the RomFS) as it streams, checked against `base`, with `runs` written over it, written to
/// `out` as a zstd frame of raw blocks: `true` when the whole file came as the base says it, and was written.
#[must_use]
pub fn patch_file(rel: &str, base: &Base, runs: Vec<Run<'_>>, out: &std::path::Path) -> bool {
    let Ok(f) = std::fs::File::create(out) else { return false };
    let Some(mut patch) = Patch::begin(std::io::BufWriter::new(f), base, runs) else { return false };
    let streamed = host_sys::romfs::zs_stream(rel, |piece| patch.feed(piece));
    streamed && patch.end()
}

/// The textures as served (`Common.bntx`'s base and the runs written over it): the pool is looked for from now on.
/// `false` when they are not a texture file known (they change at the next start then).
pub fn textures_served(base: Arc<Base>, runs: &[Run<'_>]) -> bool {
    let mut t = Textures::default();
    let ok = t.start(base, runs);
    if !ok {
        host_sys::log::info("prompts: the textures are not a texture file known: they change at the next start");
    }
    *lock(&TEXTURES) = ok.then_some(t);
    ok
}

/// The host's event: the game made a memory pool (its storage `mem`, `size` bytes).
pub fn pool(mem: u64, size: u64) {
    let mut g = lock(&TEXTURES);
    let Some(t) = g.as_mut() else { return };
    if t.pool(mem, size) == Pool::Found {
        POOL_LO.store(mem, Ordering::Release);
        POOL_FOUND.fetch_add(1, Ordering::AcqRel);
        drop(g);
        host_sys::log::info(&format!(
            "prompts: the textures' pool at {mem:#x} (+{size:#x}): a new face or new controls show at once"
        ));
    }
}

/// The host's event: the game finalized a memory pool (its storage `mem`). The textures' one is not written again
/// until the game makes it again; a change being written ends first.
pub fn pool_gone(mem: u64) {
    if POOL_LO.load(Ordering::Acquire) != mem || mem == 0 {
        return;
    }
    let ours = lock(&TEXTURES).as_mut().is_some_and(|t| t.pool_gone(mem));
    if ours {
        POOL_LO.store(0, Ordering::Release);
        host_sys::log::info(&format!(
            "prompts: the textures' pool at {mem:#x} was finalized: not written until the game makes it again"
        ));
    }
}

/// The textures' pool: (found now, how many times it was found).
#[must_use]
pub fn textures_found() -> (bool, u32) {
    (POOL_LO.load(Ordering::Acquire) != 0, POOL_FOUND.load(Ordering::Acquire))
}

/// A change's runs written over the textures' pool; `None` when the pool is not there (finalized since).
pub fn textures_write(runs: &[Run<'_>]) -> Option<Put> {
    let mut g = lock(&TEXTURES);
    let t = g.as_mut().filter(|t| t.region.base != 0)?;
    Some(t.region.put_runs(runs))
}

/// Where the host found the layouts (`base`, `n` bytes of `src`'s file), and the ranges of the runs served still as
/// served there: written guarded from now on.
pub fn layouts_found(src: Arc<Base>, base: u64, n: u64, kept: Vec<Range>) {
    *lock(&LAYOUTS) =
        Some(Region { src: Some(src), base, lo: base, hi: base.wrapping_add(n), ranges: kept, guarded: true });
    LAYOUTS_AT.store(base, Ordering::Release);
}

/// Where the layouts are, 0 not found (or gone).
#[must_use]
pub fn layouts_at() -> u64 {
    LAYOUTS_AT.load(Ordering::Acquire)
}

/// The layouts are no longer where they were found: nothing is written there again.
pub fn layouts_gone() {
    if let Some(r) = lock(&LAYOUTS).as_mut() {
        r.base = 0;
    }
    LAYOUTS_AT.store(0, Ordering::Release);
}

/// A change's runs written over the layouts, guarded; `None` when they are not found.
pub fn layouts_write(runs: &[Run<'_>]) -> Option<Put> {
    let mut g = lock(&LAYOUTS);
    let r = g.as_mut().filter(|r| r.base != 0)?;
    Some(r.put_runs(runs))
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_manifest_is_a_required_system_mod_without_settings() {
        let m = super::manifest();
        assert_eq!(m.id, super::ID);
        assert!(m.settings.is_empty());
    }
}
