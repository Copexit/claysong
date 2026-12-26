//! The sprint at its two hook sites (over
//! `crate::hooks`), and the sprint and the Walk key as the host's controller reads reach them.
//!
//! Two places load Hero's input flags: his movement update (`sprint.hero`, for the sprint's start and keep tests) and
//! his stance and camera update (`sprint.stance`). Right after each load the dash input is ORed in while the sprint
//! is on, so the game's own sprint runs: its speed, animation, camera and every rule that ends it. A is never touched.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use crate::hooks as game;
use game_sites::SiteCx;

use crate::log;
use crate::machine::{InputRead, Sprint};
use crate::settings::WALK_SPEED_DEFAULT;
use crate::walk::{WalkKey, move_keys_stick, walk_percent};

/// The sprint's state: one for the game, shared by the controllers' reads and Hero's update.
pub static SPRINT: Sprint = Sprint::new();
/// The Walk key's state.
pub static WALK: WalkKey = WalkKey::new();

/// The mod runs: its handlers are on the sites, and the reads below are its.
pub(crate) static RUNNING: AtomicBool = AtomicBool::new(false);
/// Walk mode: 1 Toggle, 0 Hold (published from the setting on the main thread).
pub(crate) static WALK_MODE: AtomicI64 = AtomicI64::new(0);
/// Walk speed, percent.
pub(crate) static WALK_SPEED: AtomicI64 = AtomicI64::new(WALK_SPEED_DEFAULT);

/// At `sprint.hero`, after Hero's movement update loaded his input flags: the sprint for this update.
pub(crate) fn on_hero(cx: &mut SiteCx<'_, '_>) -> i32 {
    if SPRINT.enabled() {
        let g = cx.guest();
        if let Some(hero) = game::hero_at_site(g) {
            let resumed = SPRINT.hero_updated();
            let (kind, id) = SPRINT.with_stillness(|still| game::state_kind(hero, resumed, still));
            SPRINT.set_state_id(id);
            let (on, said) = SPRINT.step(kind, resumed, game_core::menus::sprint_active(), game::frame_step_frames());
            if on {
                game::dash_hero(g);
            }
            if let Some(said) = said {
                log::say(said.line());
            }
        }
    }
    cx.next()
}

/// At `sprint.stance`, after the stance and camera update loaded the same flags' low byte.
pub(crate) fn on_stance(cx: &mut SiteCx<'_, '_>) -> i32 {
    let sprinting = SPRINT.enabled() && SPRINT.active();
    game::dash_stance(cx.guest(), sprinting);
    cx.next()
}

/// One read of the controllers for the game (`hos_sprint_input`, called by the host's input through `game.h`, on the
/// thread that reads them): the buttons the game gets. While the mod is off: the buttons as they are, and no sprint.
#[must_use]
pub fn input(read: InputRead) -> u64 {
    if !RUNNING.load(Ordering::Acquire) {
        return read.buttons;
    }
    let (buttons, said) = SPRINT.input(read, game_core::state::event_running);
    if let Some(said) = said {
        log::say(said.line());
    }
    buttons
}

/// One read of the Walk key (`walk_held`, called by the host's keyboard input): `down` the key now, `readable`
/// whether the keys are the game's. Whether Hero walks now. While the mod is off: never.
#[must_use]
pub fn walk_read(down: bool, readable: bool) -> bool {
    if !RUNNING.load(Ordering::Acquire) {
        return false;
    }
    let (walking, change) = WALK.read(down, readable, WALK_MODE.load(Ordering::Relaxed) == 1);
    if let Some(line) = change.line() {
        log::say(line.to_owned());
    }
    walking
}

/// The movement keys' left stick (`move_keys_stick`) for `x` and `y` (-1, 0 or 1), at the Walk speed row's share of
/// the way while Hero `walking`, else at its edge.
#[must_use]
pub fn walk_stick(x: i32, y: i32, walking: bool) -> [i32; 2] {
    let percent = if walking { walk_percent(WALK_SPEED.load(Ordering::Relaxed)) } else { 0 };
    move_keys_stick(x, y, percent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn while_the_mod_is_off_the_reads_change_nothing() {
        // (RUNNING is false in tests: no mod started it)
        let read = InputRead { buttons: 0x55, on: true, down: true, l3: true, ..InputRead::default() };
        assert_eq!(input(read), 0x55);
        assert!(!walk_read(true, true));
        assert_eq!(walk_stick(1, 0, false), [32767, 0]);
    }
}
