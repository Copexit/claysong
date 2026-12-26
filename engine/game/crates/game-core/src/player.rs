//! Hero, read-only: whether he is in play, where he stands and moves, which way he faces, his life, rupees, tokens and
//! pieces of heart. The control bridge's samples and the mods' `player.state()` read here.
//!
//! Made for the acquire phase as [`crate::state`] is: bounded guest reads, no lock, no allocation, no call into the
//! game, any thread. Hero's actor is the one his last update handed over ([`seen`], from his update's site, on
//! whichever job worker updates him); it is used only when that update was within [`crate::state::PLAYER_PRESENT_NS`]
//! and the actor still is Hero (his vtable, and his components' movement pointing back at him), so an actor a
//! background thread deleted since reads as Hero absent, not as another object's floats.
//!
//! What may be mid-update: the job worker that updates Hero is not proven joined at the phase, and the background
//! threads run through it. Each field is read whole and checked: the position's three floats are copied at once and
//! must be finite and within 1e6 m (a torn or freed actor's floats are not), the flags are read as [`crate::flags`]
//! reads them. A position can still be one frame's x with the next frame's z if Hero's update overlaps the read;
//! nothing here tells that apart. A field that cannot be read is `None`, never a guess.

use core::sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering};

use crate::flags::{FlagKind, GameData};
use crate::layout::player as layout;
use crate::locations::Location;
use crate::mem;
use crate::state::PLAYER_PRESENT_NS;

/// The fields this service reads, as bits of [`features`].
pub mod field {
    /// Whether Hero is in play.
    pub const PRESENT: u32 = 1 << 0;
    /// His position.
    pub const POS: u32 = 1 << 1;
    /// His character controller's body's linear velocity.
    pub const VEL: u32 = 1 << 2;
    /// His life.
    pub const LIFE: u32 = 1 << 3;
    /// His most life.
    pub const MAX_LIFE: u32 = 1 << 4;
    /// His rupees.
    pub const RUPEES: u32 = 1 << 5;
    /// The wallet's size.
    pub const WALLET: u32 = 1 << 6;
    /// His facing.
    pub const FACING: u32 = 1 << 7;
    /// His Gold Spider tokens.
    pub const TOKENS: u32 = 1 << 8;
    /// The pieces of heart he found in all.
    pub const PIECES: u32 = 1 << 9;
    /// All of them.
    pub const ALL: u32 = (1 << 10) - 1;
}

/// The fields this build can provide, as [`field`] bits (`game_player_features`): every one, on this game.
#[must_use]
pub fn features() -> u32 {
    field::ALL
}

/// Hero now, as [`read`] reads him. A field that was not read is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Player {
    /// Hero is in play: updated within [`PLAYER_PRESENT_NS`], and his actor still his.
    pub present: bool,
    /// His position: metres, the game's axes (only while present).
    pub pos: Option<[f32; 3]>,
    /// His character controller's body's velocity, metres a second (only while present).
    pub vel: Option<[f32; 3]>,
    /// His life, quarter hearts.
    pub life: Option<i64>,
    /// His most life, quarter hearts.
    pub max_life: Option<i64>,
    /// His rupees.
    pub rupees: Option<i64>,
    /// How many rupees his wallet holds (`None` while the game has not set it: 0).
    pub wallet: Option<i64>,
    /// His facing, degrees in [-180, 180): 0 toward +z, 90 toward +x.
    pub facing: Option<f64>,
    /// His Gold Spider tokens (the pouch's count, every 2 s: [`progress`]).
    pub tokens: Option<i64>,
    /// The pieces of heart he found in all (likewise).
    pub pieces: Option<i64>,
}

/// The last update's actor and when it was (both written by it, read by anyone: each whole).
static ACTOR: AtomicU64 = AtomicU64::new(0);
static SEEN_NS: AtomicI64 = AtomicI64::new(0);
/// [`progress`]'s counts, -1 until counted.
static TOKENS: AtomicI32 = AtomicI32::new(-1);
static PIECES: AtomicI32 = AtomicI32::new(-1);

/// His Gold Spider tokens and the pieces of heart he found, `None` each not known (`game_player_progress`):
/// counted on the game's thread every 2 s (a call into the game, the pouch's count, which no acquire-phase read may
/// make), kept here for [`read`] (any thread).
pub fn progress(tokens: Option<u32>, pieces: Option<u32>) {
    let v = |n: Option<u32>| n.map_or(-1, |n| i32::try_from(n).unwrap_or(i32::MAX));
    TOKENS.store(v(tokens), Ordering::Relaxed);
    PIECES.store(v(pieces), Ordering::Relaxed);
}

/// Hero's update, after its checks (`game_player_seen`): his actor, and now.
pub fn seen(actor: u64) {
    ACTOR.store(actor, Ordering::Relaxed);
    SEEN_NS.store(host_sys::time::now_ns(), Ordering::Release);
}

/// When Hero's update last ran, the host's clock in ns (`game_player_seen_ns`): `None` never.
#[must_use]
pub fn seen_ns() -> Option<i64> {
    Some(SEEN_NS.load(Ordering::Acquire)).filter(|&t| t != 0)
}

/// A pointer field to follow: read whole, 8-aligned, not 0 (a torn record's is anything).
fn ptr_at(base: u64, f: mem::Field<u64>) -> Option<u64> {
    f.read_ptr(base).filter(|p| p & 7 == 0)
}

/// Three floats at `base + off`, when each is finite and within `limit`.
fn floats_at(base: u64, off: u64, limit: f32) -> Option<[f32; 3]> {
    let mut b = [0u8; 12];
    if !mem::read_bytes(base, off, &mut b) {
        return None;
    }
    let v: [f32; 3] =
        core::array::from_fn(|i| f32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]));
    v.iter().all(|x| x.is_finite() && x.abs() <= limit).then_some(v)
}

/// His controller's body's linear velocity, for host code that has Hero's actor in hand (`game_player_vel`): finite,
/// within 1e4 m/s, `None` when not read.
#[must_use]
pub fn vel(actor: u64) -> Option<[f32; 3]> {
    let mut p = ptr_at(actor, layout::COMPONENTS)?;
    for f in layout::CCT_CHAIN {
        p = ptr_at(p, f)?;
    }
    // (a character controller: its class's ChangePosition is the game's)
    let vtable = ptr_at(p, layout::CCT_VTABLE)?;
    let method = layout::CCT_METHOD.read(vtable)?;
    let expected = Location::actors_cctChangePosition.addr();
    if expected == 0 || method != expected {
        return None;
    }
    let body = ptr_at(p, layout::CCT_BODY)?;
    floats_at(body, layout::BODY_VELOCITY_AT, 1e4)
}

/// His position, for host code that has Hero's actor in hand (`game_player_pos`): finite, within 1e6 m, `None` when
/// not read.
#[must_use]
pub fn pos(actor: u64) -> Option<[f32; 3]> {
    if actor == 0 {
        return None;
    }
    floats_at(actor, layout::POS_AT, 1e6)
}

/// His facing from the map's flag, degrees in [-180, 180): 0 toward +z, 90 toward +x (`game_player_facing`).
#[must_use]
pub fn facing(mgr: GameData) -> Option<f64> {
    mgr.float(layout::FLAG_PLAYER_ROT).map(facing_of)
}

/// The map's rotation as Hero's facing: the map's points the other way, so + 180, in [-180, 180).
fn facing_of(rot: f32) -> f64 {
    let d = (f64::from(rot) + 360.0) % 360.0;
    (if d < 0.0 { d + 360.0 } else { d }) - 180.0
}

/// An Int flag of his (`layout::player::FLAG_LIFE`, `FLAG_MAX_LIFE`, `FLAG_RUPEES`, `FLAG_MAX_RUPEES`), `None` when
/// not read (`game_player_number`).
#[must_use]
pub fn number(mgr: GameData, flag: u32) -> Option<i64> {
    mgr.number(FlagKind::Int, flag)
}

/// Whether `actor` is Hero's actor: his vtable, and his movement pointing back at him.
fn is_hero(actor: u64) -> bool {
    let vtable = Location::actors_vtable.addr();
    if vtable == 0 || layout::ACTOR_VTABLE.read(actor) != Some(vtable) {
        return false;
    }
    let Some(components) = layout::COMPONENTS.read(actor) else { return false };
    let Some(movement) = layout::COMPONENTS_MOVEMENT.read(components) else { return false };
    layout::MOVEMENT_ACTOR.read(movement) == Some(actor)
}

/// The last updated actor while it still is Hero and was updated within [`PLAYER_PRESENT_NS`].
fn now_actor() -> Option<u64> {
    let seen = seen_ns()?;
    let actor = ACTOR.load(Ordering::Relaxed);
    (host_sys::time::now_ns() - seen < PLAYER_PRESENT_NS && is_hero(actor)).then_some(actor)
}

/// Hero's actor while he is present, as [`read`] tells it (`game_player_actor`), `None` when he is not: for code that
/// queues a write to him. Bounded reads, any thread.
#[must_use]
pub fn actor() -> Option<u64> {
    now_actor()
}

/// Hero now (`game_player_read`). When he is not present, the position and velocity are not read; life, rupees and
/// facing are read from the game's flags whenever they exist (they hold the save's values in menus and loads too).
#[must_use]
pub fn read() -> Player {
    let actor = now_actor();
    let mut p = Player { present: actor.is_some(), ..Player::default() };
    if let Some(a) = actor {
        p.pos = pos(a);
        p.vel = vel(a);
    }
    if let Some(mgr) = GameData::current() {
        p.facing = facing(mgr);
        p.life = number(mgr, layout::FLAG_LIFE);
        p.max_life = number(mgr, layout::FLAG_MAX_LIFE);
        p.rupees = number(mgr, layout::FLAG_RUPEES);
        // (0 before the game sets it: not read)
        p.wallet = number(mgr, layout::FLAG_MAX_RUPEES).filter(|&w| w > 0);
    }
    let known = |n: i32| (n >= 0).then_some(i64::from(n));
    p.tokens = known(TOKENS.load(Ordering::Relaxed));
    p.pieces = known(PIECES.load(Ordering::Relaxed));
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::fake as locations;
    use host_sys::fake;

    const HERO: u64 = 0x8000_0000;
    const COMPONENTS: u64 = 0x8001_0000;
    const MOVEMENT: u64 = 0x8002_0000;
    const VTABLE: u64 = 0x8003_0000;

    fn hero() {
        fake::reset();
        locations::reset();
        for a in [HERO, COMPONENTS, MOVEMENT, VTABLE] {
            fake::map(a, 0x1000);
        }
        locations::set(Location::actors_vtable, VTABLE);
        fake::write_u64(HERO, VTABLE);
        fake::write_u64(HERO + 624, COMPONENTS);
        fake::write_u64(COMPONENTS + 800, MOVEMENT);
        fake::write_u64(MOVEMENT + 24, HERO);
    }

    fn put_floats(at: u64, v: [f32; 3]) {
        for (i, f) in v.iter().enumerate() {
            fake::write_u32(at + 4 * i as u64, f.to_bits());
        }
    }

    #[test]
    fn hero_is_his_vtable_and_his_movement_pointing_back() {
        hero();
        assert!(is_hero(HERO));
        fake::write_u64(MOVEMENT + 24, HERO + 8);
        assert!(!is_hero(HERO), "a movement that is another's");
        hero();
        fake::write_u64(HERO, VTABLE + 8);
        assert!(!is_hero(HERO), "another class");
        hero();
        locations::reset();
        assert!(!is_hero(HERO), "a build that names no vtable has no Hero to tell");
    }

    #[test]
    fn a_position_must_be_finite_and_near() {
        hero();
        put_floats(HERO + 0x31c, [1.0, 2.0, -3.0]);
        assert_eq!(pos(HERO), Some([1.0, 2.0, -3.0]));
        put_floats(HERO + 0x31c, [1.0, f32::NAN, 0.0]);
        assert_eq!(pos(HERO), None);
        put_floats(HERO + 0x31c, [2e6, 0.0, 0.0]);
        assert_eq!(pos(HERO), None);
        assert_eq!(pos(0), None);
    }

    #[test]
    fn the_velocity_is_the_controllers_bodys() {
        const CHAIN: u64 = 0x8010_0000;
        const CCT_VTABLE: u64 = 0x8011_0000;
        const BODY: u64 = 0x8012_0000;
        hero();
        fake::map(CHAIN, 0x1000);
        fake::map(CCT_VTABLE, 0x1000);
        fake::map(BODY, 0x1000);
        // (components +0x50 -> a +0x20 -> b +0x10 -> c +0x08 -> the controller, all in CHAIN)
        fake::write_u64(COMPONENTS + 0x50, CHAIN);
        fake::write_u64(CHAIN + 0x20, CHAIN + 0x100);
        fake::write_u64(CHAIN + 0x110, CHAIN + 0x200);
        fake::write_u64(CHAIN + 0x208, CHAIN + 0x300);
        let cct = CHAIN + 0x300;
        fake::write_u64(cct, CCT_VTABLE);
        fake::write_u64(CCT_VTABLE + 0xe8, 0x8100_0000);
        fake::write_u64(cct + 0x20, BODY);
        put_floats(BODY + 0xe0, [0.5, -1.0, 2.0]);
        assert_eq!(vel(HERO), None, "the build names no ChangePosition");
        locations::set(Location::actors_cctChangePosition, 0x8100_0000);
        assert_eq!(vel(HERO), Some([0.5, -1.0, 2.0]));
        put_floats(BODY + 0xe0, [2e4, 0.0, 0.0]);
        assert_eq!(vel(HERO), None, "faster than anything moves");
    }

    #[test]
    fn the_facing_turns_the_maps_rotation_round() {
        assert_eq!(facing_of(0.0), -180.0);
        assert_eq!(facing_of(180.0), 0.0);
        assert_eq!(facing_of(270.0), 90.0);
        assert_eq!(facing_of(-90.0), 90.0);
        assert_eq!(facing_of(90.0), -90.0);
        for r in [-720.5f32, -181.0, 359.9, 1000.0] {
            let f = facing_of(r);
            assert!((-180.0..180.0).contains(&f), "{r} -> {f}");
        }
    }
}
