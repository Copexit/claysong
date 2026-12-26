//! The game's state as a whole: what the game is doing, the map, Hero's age, the time of day, whether a map loads or
//! an event plays. The control bridge's samples and the mods' `game.state()` read here.
//!
//! Made for the acquire phase (the main thread, between its frames) and cheap enough for every frame there: a few
//! bounded guest reads (the flags', [`crate::flags`], and EventMgr's) and no lock, no allocation but the map's name,
//! no call into the game. Every read is bounded, never a fault, so any thread may call it.
//!
//! What may be mid-update: the game's background threads (actor create and delete, loading, placement) run through
//! the acquire phase, and that the job workers have joined there is not proven. A map change writes
//! `Sequence_CurrentBanc`, `Sequence_IsLoadingBanc` and EventMgr from those threads, so one read can hold the old
//! map's name with the new load's flag, or the reverse, for a frame: each field is as the game left it at its read,
//! never torn within a field (a String64's text is copied whole and ended; a Bool is one byte; EventMgr's pointer is 8
//! bytes). A field that cannot be read (outside the guest window, a flag the build does not have, a table being
//! resized) is `None`, never a guess.

use crate::flags::GameData;
use crate::layout::state as layout;
use crate::locations::Location;
use crate::mem;

/// Hero updated within this long (ns of the host's clock): he is in play.
pub const PLAYER_PRESENT_NS: i64 = 250_000_000;
/// Within this long of Hero's last update, a map is still loaded (a built-in mod's status keeps the place this long).
pub const IN_MAP_NS: i64 = 90_000_000_000;

/// What the game is doing, as the host can tell it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Mode {
    /// The title screen: no map, or Hero never updated or not for [`IN_MAP_NS`].
    #[default]
    Title,
    /// A map loads.
    Loading,
    /// Hero plays.
    Play,
    /// Hero's update stopped, within [`IN_MAP_NS`], nothing loading or playing: inferred (the pause menu stops Hero's
    /// update; any other stop of it reads paused too, and back at the title it reads paused until [`IN_MAP_NS`] has
    /// passed).
    Paused,
    /// An event plays (a cutscene, a map change's), or a movie while Hero is not updated.
    Movie,
}

/// The fields this service reads, as bits of [`features`].
pub mod field {
    /// The mode.
    pub const MODE: u32 = 1 << 0;
    /// The map.
    pub const MAP: u32 = 1 << 1;
    /// Hero's age.
    pub const AGE: u32 = 1 << 2;
    /// The time of day: the world's clock, as `QueryWorldGetCurrentTime` reads it.
    pub const TIME_OF_DAY: u32 = 1 << 3;
    /// Whether a map loads.
    pub const LOADING: u32 = 1 << 4;
    /// Whether the game is paused.
    pub const PAUSED: u32 = 1 << 5;
    /// Whether an event plays.
    pub const EVENT: u32 = 1 << 6;
    /// Whether a movie plays.
    pub const MOVIE: u32 = 1 << 7;
    /// All of them.
    pub const ALL: u32 = (1 << 8) - 1;
}

/// The fields this build can provide, as [`field`] bits (`game_state_features`): every one, on this game.
#[must_use]
pub fn features() -> u32 {
    field::ALL
}

/// The game's state now, as [`read`] reads it. A field that was not read is `None`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct State {
    /// What the game is doing.
    pub mode: Mode,
    /// The game's own name of the map (`Sequence_CurrentBanc`), `None` when there is none (and on the title).
    pub map: Option<String>,
    /// Hero's age: `true` the child, `false` the adult (not on the title).
    pub child: Option<bool>,
    /// The time of day, 0 up to 24 (the world's clock, whole seconds; not on the title).
    pub hours: Option<f64>,
    /// Whether a map loads.
    pub loading: Option<bool>,
    /// Whether the mode is [`Mode::Paused`].
    pub paused: bool,
    /// Whether an event (a cutscene, a map change's) plays.
    pub event: Option<bool>,
    /// Whether a movie player updated in the last quarter second.
    pub movie: bool,
}

/// The time of day by the world's clock, 0 up to 24 (`game_state_hours`): `None` when not read.
#[must_use]
pub fn hours() -> Option<f64> {
    let aligned = |p: u64| (p != 0 && p & 7 == 0).then_some(p);
    let holder = mem::read::<u64>(Location::state_world.addr(), 0)?;
    let world = aligned(mem::read::<u64>(holder, 0)?)?;
    let clock = aligned(layout::WORLD_CLOCK.read(world)?)?;
    let vtable = layout::CLOCK_VTABLE.read(clock)?;
    let method = layout::CLOCK_TIME_METHOD.read(vtable)?;
    let expected = Location::state_worldClockTime.addr();
    if expected == 0 || method != expected {
        return None;
    }
    let record = aligned(layout::CLOCK_RECORD.read(clock)?)?;
    let flags = layout::RECORD_FLAGS.read(record)?;
    let seconds =
        if flags & layout::RECORD_LATE_BIT != 0 { layout::RECORD_SECONDS_LATE } else { layout::RECORD_SECONDS };
    Some(hours_of(seconds.read(record)?))
}

/// Seconds since midnight as hours: the query takes them modulo a day, as here.
fn hours_of(seconds: i32) -> f64 {
    const DAY: i64 = 86_400;
    i64::from(seconds).rem_euclid(DAY) as f64 / 3600.0
}

/// The map (`game_state_map`): the game's own name, `Some("")` when the flag holds none, `None` when not read.
#[must_use]
pub fn map(mgr: GameData) -> Option<String> {
    mgr.text(layout::FLAG_CURRENT_BANC)
}

/// The map a map change was asked for (`game_state_reserved_map`): GameSystemActor's ReserveBancChange, which every
/// change's event calls (an entrance, a warp, the host's own teleport and the mods' travel). `Some("")` when none is
/// reserved, `None` when not read.
#[must_use]
pub fn reserved_map(mgr: GameData) -> Option<String> {
    mgr.text(layout::FLAG_RESERVED_BANC)
}

/// Whether a map loads (`game_state_loading`), `None` when not read.
#[must_use]
pub fn loading(mgr: GameData) -> Option<bool> {
    mgr.bool(layout::FLAG_LOADING_BANC)
}

/// Whether Hero is the child (`game_state_child`), `None` when not read.
#[must_use]
pub fn child(mgr: GameData) -> Option<bool> {
    mgr.bool(layout::FLAG_CHILDHOOD)
}

/// Whether an event plays (`game_state_event`): EventMgr's event, `None` when not read.
#[must_use]
pub fn event() -> Option<bool> {
    let holder = mem::read::<u64>(Location::state_eventMgr.addr(), 0)?;
    let events = mem::read::<u64>(holder, 0)?;
    layout::EVENTMGR_EVENT.read(events).map(|e| e != 0)
}

/// Whether an event (a conversation, a cutscene) is running: the event manager has an active event, the field the
/// game's `SeqQueryIsEventRunning` reads. No event manager reads as none (Sprint and walk's walk holds still then).
#[must_use]
pub fn event_running() -> bool {
    event() == Some(true)
}

/// The mode by the host's rules, in this order: the title (no map, Hero never updated or not for [`IN_MAP_NS`]), a
/// load, an event, play (Hero updated within [`PLAYER_PRESENT_NS`]), a movie, else paused.
fn mode_of(has_map: bool, since_seen: Option<i64>, loading: bool, event: bool, movie: bool) -> Mode {
    match since_seen {
        Some(since) if has_map && since < IN_MAP_NS => {
            if loading {
                Mode::Loading
            } else if event {
                Mode::Movie
            } else if since < PLAYER_PRESENT_NS {
                Mode::Play
            } else if movie {
                Mode::Movie
            } else {
                Mode::Paused
            }
        }
        _ => Mode::Title,
    }
}

/// The state now (`game_state_read`): `None` before the game's flags exist (the first frames: the title, nothing
/// read). On the title the map, the age and the time of day are left out (the flags keep the last save's, which are
/// not now's).
#[must_use]
pub fn read() -> Option<State> {
    let mgr = GameData::current()?;
    let mut s = State {
        map: map(mgr).filter(|m| !m.is_empty()),
        child: child(mgr),
        loading: loading(mgr),
        event: event(),
        hours: hours(),
        movie: crate::video::movie_playing(),
        ..State::default()
    };
    let since = crate::player::seen_ns().map(|seen| host_sys::time::now_ns() - seen);
    s.mode = mode_of(s.map.is_some(), since, s.loading == Some(true), s.event == Some(true), s.movie);
    s.paused = s.mode == Mode::Paused;
    if s.mode == Mode::Title {
        s.map = None;
        s.child = None;
        s.hours = None;
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::fake as locations;
    use host_sys::fake;

    #[test]
    fn the_mode_follows_the_hosts_rules_in_order() {
        const S: i64 = 1_000_000_000;
        assert_eq!(mode_of(false, Some(0), false, false, false), Mode::Title, "no map");
        assert_eq!(mode_of(true, None, false, false, false), Mode::Title, "Hero never updated");
        assert_eq!(mode_of(true, Some(IN_MAP_NS), true, true, true), Mode::Title, "not for 90 s");
        assert_eq!(mode_of(true, Some(0), true, true, false), Mode::Loading, "a load first");
        assert_eq!(mode_of(true, Some(0), false, true, false), Mode::Movie, "an event next");
        assert_eq!(mode_of(true, Some(0), false, false, true), Mode::Play, "Hero updated: play, a movie or not");
        assert_eq!(mode_of(true, Some(S), false, false, true), Mode::Movie, "not updated while a movie plays");
        assert_eq!(mode_of(true, Some(S), false, false, false), Mode::Paused);
        assert_eq!(mode_of(true, Some(PLAYER_PRESENT_NS - 1), false, false, false), Mode::Play);
    }

    #[test]
    fn hours_are_the_seconds_modulo_a_day() {
        assert_eq!(hours_of(0), 0.0);
        assert_eq!(hours_of(43_200), 12.0);
        assert_eq!(hours_of(86_400 + 3_600), 1.0);
        assert_eq!(hours_of(-3_600), 23.0);
    }

    #[test]
    fn the_clock_is_read_only_through_the_games_method() {
        const SLOT: u64 = 0x8000_0000;
        const WORLD: u64 = 0x8001_0000;
        const CLOCK: u64 = 0x8002_0000;
        const VTABLE: u64 = 0x8003_0000;
        const RECORD: u64 = 0x8004_0000;
        fake::reset();
        locations::reset();
        for a in [SLOT, WORLD, CLOCK, VTABLE, RECORD] {
            fake::map(a, 0x1000);
        }
        locations::set(Location::state_world, SLOT);
        fake::write_u64(SLOT, SLOT + 0x100);
        fake::write_u64(SLOT + 0x100, WORLD);
        fake::write_u64(WORLD + 0x578, CLOCK);
        fake::write_u64(CLOCK, VTABLE);
        fake::write_u64(VTABLE + 0x30, 0x8100_0000);
        fake::write_u64(CLOCK + 0xd48, RECORD);
        fake::write_u32(RECORD + 8 + 0x20, 6 * 3600);
        fake::write_u32(RECORD + 8 + 0x50, 18 * 3600);
        assert_eq!(hours(), None, "the build names no clock method");
        locations::set(Location::state_worldClockTime, 0x8100_0000);
        assert_eq!(hours(), Some(6.0));
        fake::write(RECORD + 9, &[2]);
        assert_eq!(hours(), Some(18.0), "the flags' bit 1: the later time");
        fake::write_u64(VTABLE + 0x30, 0x8100_0004);
        assert_eq!(hours(), None, "a clock of another class");
    }

    #[test]
    fn an_event_is_eventmgrs_pointer() {
        const SLOT: u64 = 0x8000_0000;
        fake::reset();
        locations::reset();
        assert_eq!(event(), None, "no EventMgr named");
        fake::map(SLOT, 0x1000);
        locations::set(Location::state_eventMgr, SLOT);
        fake::write_u64(SLOT, SLOT + 0x100);
        fake::write_u64(SLOT + 0x100, SLOT + 0x200);
        assert_eq!(event(), Some(false));
        fake::write_u64(SLOT + 0x200 + 104, 0x1234_5678);
        assert_eq!(event(), Some(true));
        assert!(event_running());
    }
}
