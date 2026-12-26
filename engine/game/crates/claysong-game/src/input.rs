//! The game side's hooks of the host's input and frame that are not the control bridge's: the flight shortcut, the
//! frame's numbers and the input movie's game hooks. (The input channel's `!cheat <n>` is `game_live_cheat`,
//! [`crate::cheats`].)

use core::ffi::c_int;
use game_core::debug::{self, movie, movie::Knob};
use std::collections::BTreeMap;
use std::sync::OnceLock;

// ---- input (host/nn_hid.c) ----

/// Whether the Debug tab's flight shortcut may act now (Hero in play).
#[unsafe(no_mangle)]
pub extern "C" fn game_flight_shortcut_ready() -> c_int {
    c_int::from(game_core::debug::flight_shortcut_ready())
}

/// The clayflute's note wait as the game's sites left it, for the note controls (`host/nn_hid.c`): 0 none, 1 for the
/// note buttons, 2 another way (the game's own). Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_note_wait() -> c_int {
    c_int::from(game_core::video::note_wait() as u8)
}

/// As [`game_note_wait`], read once a controller read (`oc_notes`): a wait for the buttons that nobody ticked for half
/// a second is over, and a change of the wait is logged. The input thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_note_wait_poll() -> c_int {
    c_int::from(game_core::video::note_wait_poll() as u8)
}

/// The input kind of the last note wait that began (2: the song lesson, whose own note buttons the note controls add
/// to, never replace). Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_note_kind() -> c_int {
    game_core::video::note_kind()
}

/// One controller read for the clayflute's songs (`host/nn_hid.c` `oc_track`): the five note buttons held in the word the
/// game reads, and whether the game listens on the microphone now ([`game_core::clayflute::notes`]). The input thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_clayflute_notes(held: u64, mic: c_int) {
    game_core::clayflute::notes(held, mic != 0);
}

/// The buttons the game reads, each controller read (`host/nn_hid.c` `npad_states`): the presses that close the panel of
/// Key Items, Threads of Time and the Map drop a page turn the mouse's wheel has waiting
/// ([`game_core::menus::buttons`]). The input thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_menu_input(buttons: u64) {
    game_core::menus::buttons(buttons);
}

// ---- the frame (host/nn_vi.c, host/hos_thread.c) ----

/// The host's `GetSystemTick` was called (`host/hos_thread.c`), returning to `lr` with `x19` as the caller left it:
/// the game side finds its graphics module at that module's frame-end clock read, for the real-time step. Any game
/// thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_clock_read(lr: u64, x19: u64) {
    game_core::video::clock_read(lr, x19);
}

/// The one return address [`game_clock_read`] looks for: the host compares it inline (once read), and calls only there.
#[unsafe(no_mangle)]
pub extern "C" fn game_clock_read_lr() -> u64 {
    game_core::video::CLOCK_READ_LR
}

/// When a movie player last updated, on the host's clock in nanoseconds (0: none yet): the host's movie pacing
/// (`host/nn_vi.c`'s `fps_refresh`) counts a movie as playing for a quarter second after it. Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_movie_seen_ns() -> i64 {
    game_core::video::movie_seen_ns().unwrap_or(0)
}

/// The game presented a frame, at `now_ns` on the host's clock, the host pacing at `cap` frames a second (after its
/// own `fps_refresh`): the real-time step's game part (`realtime_step`: the Camera and Game speed rows read, the
/// limiter, the engine's rate and the frame's seconds). The present's thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_presented(now_ns: i64, cap: u32) {
    game_core::video::presented(now_ns, cap);
    game_core::fixes::heap_release::presented(now_ns);
}

// ---- the input movie (host/input_movie.c) ----

/// The settings an input movie may name by their old `HOS_OPT_*` number: the number to the setting's key, from the
/// native system mods' declarations.
fn legacy_keys() -> &'static BTreeMap<u16, String> {
    static KEYS: OnceLock<BTreeMap<u16, String>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let mut m = BTreeMap::new();
        for man in crate::registry::NATIVE_MODS.iter().map(api::mods::NativeMod::manifest) {
            for d in man.settings.iter() {
                if let Some(n) = d.legacy_id {
                    m.insert(n, d.key.to_string());
                }
            }
        }
        m
    })
}

/// The Debug knob an input movie names by its old number (host/input_movie.c's `MOVIE_OPTION_IDS`), `None` for
/// another.
fn movie_knob(legacy_id: c_int) -> Option<Knob> {
    use sysmod_cheats::settings::legacy;
    match u16::try_from(legacy_id).ok()? {
        legacy::HEARTS => Some(Knob::Hearts),
        legacy::FLIGHT => Some(Knob::Flight),
        legacy::CAMERA => Some(Knob::Camera),
        legacy::SPEED => Some(Knob::Speed),
        _ => None,
    }
}

/// A Debug knob's value as the old renderer answered its number (`menu_heart_protection`, `menu_player_flight`,
/// `menu_free_camera`, `menu_hero_speed`): a replay's while it holds it, else the game's now. Damage taken's 55 is no
/// knob since its mod is TypeScript (no `legacyId` of a native mod either): the clean break's movies set it by key.
fn knob_value(knob: Knob) -> c_int {
    if let Some(v) = movie::get(knob) {
        return v;
    }
    let tools = debug::tools_on();
    match knob {
        Knob::Hearts => c_int::from(debug::hearts_protected()),
        Knob::Flight if tools => c_int::from(debug::flight()),
        Knob::Flight => -1,
        Knob::Camera => c_int::from(debug::free_camera()),
        Knob::Speed => debug::speed_percent(),
    }
}

/// A setting's value now by its old number (`HOS_OPT_*`), for an input movie's recording of it: 1 with `*value`, 0 no
/// such setting. The Debug rows a movie holds are answered as the old renderer answered them ([`knob_value`]), so an
/// old recording and a new one hold the same values; another as `game_setting_get` reads it.
///
/// # Safety
///
/// `value` null or writable for one `int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_movie_setting_value(legacy_id: c_int, value: *mut c_int) -> c_int {
    let v = if let Some(knob) = movie_knob(legacy_id) {
        knob_value(knob)
    } else {
        let Some(key) = u16::try_from(legacy_id).ok().and_then(|n| legacy_keys().get(&n)) else { return 0 };
        let Some(v) = crate::menu::get(key) else { return 0 };
        v
    };
    if !value.is_null() {
        // SAFETY: the caller's contract: one int.
        unsafe { *value = v };
    }
    1
}

/// A setting a movie recorded by its old number (`HOS_OPT_*`): 1 set, 0 no such setting. The Debug rows it holds
/// are given to the game as the knobs' values for the rest of the run (`game_core::debug::movie`), over the rows, without
/// touching the player's settings or asking for the replaying run's Debug tools, as the old replay answered them;
/// another is set by key as the menu sets it (at the next acquire phase).
#[unsafe(no_mangle)]
pub extern "C" fn game_movie_setting(legacy_id: c_int, value: c_int) -> c_int {
    // (the old option 34 is the Cheats mod's command, not a setting)
    if u16::try_from(legacy_id).ok().and_then(sysmod_cheats::command::by_legacy_id).is_some() {
        return crate::cheats::run_action(value);
    }
    if let Some(knob) = movie_knob(legacy_id) {
        movie::set(knob, Some(value));
        return 1;
    }
    let Some(key) = u16::try_from(legacy_id).ok().and_then(|n| legacy_keys().get(&n)) else { return 0 };
    c_int::from(crate::menu::set(key, value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use game_core::debug;

    fn value(legacy_id: c_int) -> Option<c_int> {
        let mut v = 0;
        // SAFETY: test: a local int.
        (unsafe { game_movie_setting_value(legacy_id, &raw mut v) } == 1).then_some(v)
    }

    /// An input movie names the Debug rows by their old numbers with the values the old renderer answered for them
    /// (host/input_movie.c's MOVIE_OPTION_IDS): 36 Hero's speed in percent, 32 and 33 -1 while untouched or the tools
    /// off. A replay holds them for the run, whatever the replaying run's rows and Debug tools; a recording takes
    /// them as the game has them. (One test: the knobs are the process's.)
    #[test]
    fn an_old_movies_debug_rows_are_its_values_for_the_run() {
        debug::set_tools_on(false);
        debug::set_heart_protection(false);
        debug::set_flight(false);
        debug::set_free_camera(false);
        debug::set_speed_percent(100);
        // (every recording's first frame has the five: 55, Damage taken's, is refused now)
        assert_eq!(game_movie_setting(36, 100), 1);
        assert_eq!(debug::speed_percent(), 100, "36 is a percent: 100 is Hero's own speed, not the 3x choice");
        assert_eq!(game_movie_setting(32, -1), 1);
        assert!(!debug::hearts_protected(), "-1: heart protection untouched, the run's own");
        assert_eq!(game_movie_setting(33, -1), 1);
        assert!(!debug::flight(), "-1: the tools were off, no flight");
        assert_eq!(game_movie_setting(35, 0), 1);
        assert_eq!(game_movie_setting(55, 1), 0, "Damage taken's old number: no setting since its mod is TypeScript");
        // (and later frames' changes, the replaying run's tools still off)
        assert_eq!(game_movie_setting(36, 200), 1);
        assert_eq!(debug::speed_percent(), 200);
        assert_eq!(game_movie_setting(33, 1), 1);
        assert!(debug::flight());
        assert_eq!(game_movie_setting(35, 1), 1);
        assert!(debug::free_camera());
        assert_eq!(game_movie_setting(32, 1), 1);
        assert!(debug::hearts_protected());
        // (what a recording of this run takes: the same values back, so the replay's own recording matches it)
        assert_eq!([32, 33, 35, 36, 55].map(value), [Some(1), Some(1), Some(1), Some(200), None]);
        assert_eq!(game_movie_setting(33, -1), 1);
        assert_eq!(value(33), Some(-1), "flight off as the old renderer answered it with the tools off");
        movie::clear();
        assert_eq!(value(36), Some(100), "the replay gone: the row's again");
    }
}
