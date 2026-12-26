//! The controller speaker's routes the host asks about (`game.h`'s `game_pad_route_*`), as the API's
//! `audio.routeToPad` publishes them.
//!
//! The host reads the player's sound archives (`host/audio_source.c`) and asks [`game_pad_route_of`] which route each
//! sound is; it knows no sound's name. A route's slot is its id there. [`game_pad_routes_generation`] changes when the
//! routes' patterns do (a route made or released), so the host reads its archives again; a mode or a rumble change
//! keeps the generation, and the host's poll reads it each second ([`game_pad_route_mode`], [`game_pad_route_rumble`]).

use core::ffi::{CStr, c_char, c_int};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock};

use api::services::host::PadRouteSink;
use api::services::pad_routes::{self, PadRoute, ROUTES};

/// The most routes standing at once: a route's id is 1 to this.
pub const GAME_PAD_ROUTES: usize = 64;
const _: () = assert!(GAME_PAD_ROUTES == ROUTES);

/// The routes in the order they were made.
static ROUTES_NOW: RwLock<Vec<PadRoute>> = RwLock::new(Vec::new());
/// Changes with the routes' patterns.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Each slot's mode (index the slot; 0 off) and rumble percent.
static MODES: [AtomicU8; ROUTES + 1] = [const { AtomicU8::new(0) }; ROUTES + 1];
static RUMBLE: [AtomicU8; ROUTES + 1] = [const { AtomicU8::new(100) }; ROUTES + 1];

/// The routes from now on: the generation moves when a route's slot or patterns differ from the last list's.
pub fn publish(routes: &[PadRoute]) {
    let mut now = ROUTES_NOW.write().unwrap_or_else(PoisonError::into_inner);
    let same = now.len() == routes.len()
        && now.iter().zip(routes).all(|(a, b)| a.slot == b.slot && a.archive == b.archive && a.asset == b.asset);
    for (slot, (m, r)) in MODES.iter().zip(&RUMBLE).enumerate() {
        let route = routes.iter().find(|x| usize::from(x.slot) == slot);
        m.store(route.map_or(0, |x| x.mode), Ordering::Relaxed);
        r.store(route.map_or(100, |x| x.rumble), Ordering::Relaxed);
    }
    *now = routes.to_vec();
    if !same {
        GENERATION.fetch_add(1, Ordering::Release);
    }
}

/// A C string as text, `None` for null or one that is not UTF-8.
///
/// # Safety
/// `s` is null or a NUL-terminated string that lives through the call.
unsafe fn text<'a>(s: *const c_char) -> Option<&'a str> {
    if s.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    unsafe { CStr::from_ptr(s) }.to_str().ok()
}

/// `game_pad_routes_generation`: changes when the routes' patterns do (0: none was ever made).
#[unsafe(no_mangle)]
pub extern "C" fn game_pad_routes_generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// `game_pad_route_wants(archive)`: 1 when a route may match a sound of the archive (its name, without `.bars.zs`).
///
/// # Safety
/// `archive` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_pad_route_wants(archive: *const c_char) -> c_int {
    // SAFETY: the caller's contract.
    let Some(archive) = (unsafe { text(archive) }) else { return 0 };
    c_int::from(pad_routes::wants(&ROUTES_NOW.read().unwrap_or_else(PoisonError::into_inner), archive))
}

/// `game_pad_route_of(archive, asset)`: the route of the sound `asset` of the archive `archive`, 1 to
/// `GAME_PAD_ROUTES`; 0 for none.
///
/// # Safety
/// Each is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_pad_route_of(archive: *const c_char, asset: *const c_char) -> c_int {
    // SAFETY: the caller's contract.
    let (Some(archive), Some(asset)) = (unsafe { text(archive) }, unsafe { text(asset) }) else { return 0 };
    c_int::from(pad_routes::route_of(&ROUTES_NOW.read().unwrap_or_else(PoisonError::into_inner), archive, asset))
}

/// `game_pad_route_mode(route)`: 0 with the rest of the game's sound, 1 the controller alone, 2 both; 0 for a route
/// that does not stand.
#[unsafe(no_mangle)]
pub extern "C" fn game_pad_route_mode(route: c_int) -> c_int {
    usize::try_from(route).ok().and_then(|r| MODES.get(r)).map_or(0, |m| c_int::from(m.load(Ordering::Relaxed)))
}

/// `game_pad_route_rumble(route)`: the pad's vibration while the route's sounds play there, in percent (100 for a
/// route that does not stand).
#[unsafe(no_mangle)]
pub extern "C" fn game_pad_route_rumble(route: c_int) -> c_int {
    usize::try_from(route).ok().and_then(|r| RUMBLE.get(r)).map_or(100, |m| c_int::from(m.load(Ordering::Relaxed)))
}

/// The API's sink: the routes published here.
#[derive(Debug, Default, Clone, Copy)]
pub struct Sink;

impl PadRouteSink for Sink {
    fn publish(&self, routes: &[PadRoute]) {
        publish(routes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::services::pad_routes::Pattern;

    fn route(slot: u8, archive: &str, mode: u8, rumble: u8) -> PadRoute {
        PadRoute {
            slot,
            owner: "m".into(),
            archive: Pattern::parse("archive", archive).unwrap(),
            asset: Pattern::parse("asset", "*").unwrap(),
            mode,
            rumble,
        }
    }

    #[test]
    fn the_host_reads_the_routes_and_the_generation_follows_the_patterns() {
        let g0 = game_pad_routes_generation();
        publish(&[route(2, "Npc_Fox", 1, 100), route(1, "Rock*", 2, 50)]);
        let g1 = game_pad_routes_generation();
        assert_ne!(g0, g1, "new patterns: the archives are read again");
        let (a, rock, fox, tree) = (c"Rock_Big", c"Rock_Big", c"Npc_Fox", c"Tree");
        // SAFETY: C string literals.
        unsafe {
            assert_eq!(game_pad_route_wants(a.as_ptr()), 1);
            assert_eq!(game_pad_route_wants(tree.as_ptr()), 0);
            assert_eq!(game_pad_route_of(rock.as_ptr(), c"x".as_ptr()), 1);
            assert_eq!(game_pad_route_of(fox.as_ptr(), c"x".as_ptr()), 2);
            assert_eq!(game_pad_route_of(tree.as_ptr(), c"x".as_ptr()), 0);
            assert_eq!(game_pad_route_of(core::ptr::null(), c"x".as_ptr()), 0);
        }
        assert_eq!((game_pad_route_mode(1), game_pad_route_rumble(1)), (2, 50));
        assert_eq!((game_pad_route_mode(2), game_pad_route_rumble(2)), (1, 100));
        assert_eq!((game_pad_route_mode(3), game_pad_route_mode(-1), game_pad_route_mode(999)), (0, 0, 0));
        assert_eq!(game_pad_route_rumble(999), 100);
        publish(&[route(2, "Npc_Fox", 0, 100), route(1, "Rock*", 2, 50)]);
        assert_eq!(game_pad_routes_generation(), g1, "a mode alone: the same sounds");
        assert_eq!(game_pad_route_mode(2), 0);
        publish(&[]);
        assert_ne!(game_pad_routes_generation(), g1);
        assert_eq!(game_pad_route_mode(1), 0);
    }
}
