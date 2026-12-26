//! The cheat action, a command: one of the Debug tab's actions (mark, return, set the clock, a pouch change, an age
//! switch, a teleport, an inventory edit), by its action code (`game_core::debug::Action::code`), taken at Hero's next
//! update.
//!
//! It was the option `HOS_OPT_CHEAT_ACTION` (34), a number the game side took and set back to 0, which is no setting:
//! nothing keeps it, and setting it twice to one value must act twice. So it is a command, not a setting, and it
//! keeps its old number ([`CHEAT_ACTION`]'s `legacy_id`) so an input movie that recorded the option's changes by
//! number replays them: whoever replays the movie, the Debug tab's buttons and the control bridge's `!cheat <n>` call
//! [`run`].
//!
//! It works while the Cheats mod runs with Enable cheats on (a test run's `LONGSHOT_SET=system/cheats:debug_tools=1`), as the
//! menu's buttons did, which are shown only then; the mod says when ([`set_open`]).

use std::sync::atomic::{AtomicBool, Ordering};

use game_core::debug::Action;

use crate::error::CheatError;

/// A command a mod takes: its name, and the old option number it replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    /// Its name (`"cheat_action"`).
    pub key: &'static str,
    /// The old `HOS_OPT_*` number, for input movies recorded before.
    pub legacy_id: u16,
}

/// The cheat action.
pub const CHEAT_ACTION: Command = Command { key: "cheat_action", legacy_id: crate::settings::legacy::ACTION };

/// The mod's commands.
pub const COMMANDS: [Command; 1] = [CHEAT_ACTION];

/// The command an old input movie names by its option number.
#[must_use]
pub fn by_legacy_id(n: u16) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.legacy_id == n)
}

/// Who asked for an action: each has its own slot at Hero's update, the Debug tab's taken first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The Debug tab's buttons, and an input movie's replay of them.
    Menu,
    /// The control bridge's `!cheat <n>` and the live input file (test runs).
    Live,
}

/// The actions are taken: the mod runs with Enable cheats on.
static OPEN: AtomicBool = AtomicBool::new(false);

/// The mod says whether actions are taken (it runs with Enable cheats on); any thread reads it.
pub fn set_open(open: bool) {
    OPEN.store(open, Ordering::Release);
}

/// Whether actions are taken now.
#[must_use]
pub fn open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// The action of `code`, checked: 0 is none (`Ok(None)`), a code that names no action is refused.
pub fn decode(code: i64) -> Result<Option<Action>, CheatError> {
    if code == 0 {
        return Ok(None);
    }
    i32::try_from(code).ok().and_then(Action::from_code).map(Some).ok_or(CheatError::UnknownAction(code))
}

/// The cheat action `code` from `from`, taken at Hero's next update (one waiting in that slot is replaced): the action
/// it names, `None` for 0. Any thread.
pub fn run(code: i64, from: Origin) -> Result<Option<Action>, CheatError> {
    let action = decode(code)?;
    let Some(action) = action else { return Ok(None) };
    if !open() {
        return Err(CheatError::ActionsOff(code));
    }
    match from {
        Origin::Menu => game_core::debug::give_action(action.code()),
        Origin::Live => game_core::debug::give_live_action(action.code()),
    }
    Ok(Some(action))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_keeps_the_old_number() {
        assert_eq!(by_legacy_id(34), Some(&CHEAT_ACTION));
        assert_eq!(CHEAT_ACTION.key, "cheat_action");
        assert_eq!(by_legacy_id(32), None, "heart protection is a setting");
    }

    #[test]
    fn codes_are_checked() {
        assert_eq!(decode(0), Ok(None));
        assert_eq!(decode(i64::from(game_core::debug::AGE_ACTION)), Ok(Some(Action::AgeSwitch)));
        assert_eq!(decode(-5).map_err(|e| e.code()), Err("cheats.unknown_action"));
        assert_eq!(decode(i64::MAX).map_err(|e| e.code()), Err("cheats.unknown_action"));
    }

    #[test]
    fn nothing_is_taken_while_closed() {
        set_open(false);
        let refused = run(i64::from(game_core::debug::AGE_ACTION), Origin::Menu).map_err(|e| e.code());
        assert_eq!(refused, Err("cheats.actions_off"));
        assert_eq!(run(0, Origin::Menu), Ok(None), "no action is no refusal");
    }
}
