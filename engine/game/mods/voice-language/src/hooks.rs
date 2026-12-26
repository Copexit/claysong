//! Voice language: the game's Voice Language option kept after a restart.
//!
//! The game's voice resource (its update, f_80a9ca30) picks the voice files' language in two places only:
//!
//! - at its first update, the default of the text language (f_809d48c0): applied at once, and written to the option
//!   `OptionData.VoiceLanguage` through GameDataMgr's queue of writes;
//! - after that, whenever GameDataMgr lists the option among the flags written since its last pass (f_80a9d1c0(mgr,
//!   hash), the list at mgr+0x288): the option's value is read and applied (f_80a9d330).
//!
//! `option.sav` is read about half a second later, and its values replace the options' without being listed. So a
//! Voice Language saved in an earlier session stands in the option (the game's Options screen shows it) while the
//! voices stay the text language's default: English under English text with Japanese chosen.
//!
//! The hook site `options.voiceWritten` (this mod's `sites.toml`) is a replace site on the update's one call of
//! f_80a9d1c0. It is an outcome site, so no handler may be set there at run time: its engine callback
//! ([`on_options_voice_written`], in [`ENGINE_CALLBACKS`]) is installed by `longshot-game` at start, beside the core's,
//! and reads [`FOLLOW`], which the mod turns on while it runs. The game's answer always stands; with [`FOLLOW`] on it
//! is also yes when the option's value is not the one it had at the update before: then the game's own branch reads
//! the option and applies it, as for a write. The first update only notes the value (the default was applied just
//! before).
//!
//! The option is an Enum flag of GameDataMgr, read as the update's own branch reads it (0x80a9cd30): an entry index
//! past the container's count reads as entry 0, as the game's getter does: refusing it lost the option after a restart
//! (#2272).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::layout;
use game_core::call;
use game_core::flags::{FlagKind, GameData};
use game_sites::{SiteCx, SiteFn};
use guest::GuestCtx;

/// Whether the saved option is followed: on while the mod runs, off (the game's own answer, as shipped) otherwise.
/// Set on any thread; the site reads it with one relaxed load at each hit, so a change shows at the next.
pub static FOLLOW: AtomicBool = AtomicBool::new(false);

/// The mod's engine callbacks, by site: installed by `longshot-game` at start (an outcome site takes no handler at
/// run time), whether the mod runs or not; [`FOLLOW`] says whether it does anything.
pub const ENGINE_CALLBACKS: &[(&str, SiteFn)] = &[("options.voiceWritten", on_options_voice_written)];

/// What the callback keeps between the voice resource's updates (they run one at a time, on the game's module
/// workers): the option's value at the update before.
#[derive(Debug, Default)]
pub struct OptionWatch {
    seen: AtomicU32,
    known: AtomicBool,
    logged: AtomicU32,
}

impl OptionWatch {
    /// A watch that has seen no update yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { seen: AtomicU32::new(0), known: AtomicBool::new(false), logged: AtomicU32::new(0) }
    }

    /// The option's value at this update, and whether the game answered yes: `Some(was)` when the answer must become
    /// yes (the value changed without a write: `option.sav` was read), `None` when the game's answer stands. The value
    /// is noted either way.
    pub fn note(&self, value: u32, answered_yes: bool) -> Option<u32> {
        let was = self.seen.swap(value, Ordering::Relaxed);
        let known = self.known.swap(true, Ordering::Relaxed);
        (known && value != was && !answered_yes).then_some(was)
    }

    /// Whether one more "applied" line may be logged (at most 8 a run).
    fn may_log(&self) -> bool {
        self.logged.fetch_add(1, Ordering::Relaxed) < 8
    }
}

/// The site's state for the run.
static WATCH: OptionWatch = OptionWatch::new();

/// Whether a failed call of the game's function was logged.
static CALL_LOGGED: AtomicBool = AtomicBool::new(false);

/// `options.voiceWritten`'s logic (`hos_game_voice_option`): the game's own function (`callee`) answers the voice
/// resource's question (x0 GameDataMgr, x1 the flag's hash; the answer in x0 bit 0); with `follow` on and the question
/// the Voice Language option's, a change of its value since the update before also answers yes.
pub fn voice_written(g: &mut GuestCtx<'_>, callee: u64, follow: bool, watch: &OptionWatch) {
    let mgr = g.x(layout::MGR_REG);
    let hash = g.x(layout::HASH_REG);
    let ours = g.w(layout::HASH_REG) == layout::VOICE_OPTION;
    let lr = g.lr();
    match call::callee(g, callee, &[mgr, hash], lr) {
        Ok(answer) => g.set_x(layout::ANSWER_REG, answer),
        Err(e) => {
            // (the game's function is the site's own: it cannot be missing; were it, "not written" is the game's
            // answer at every update but the first's write)
            g.set_x(layout::ANSWER_REG, 0);
            if !CALL_LOGGED.swap(true, Ordering::Relaxed) {
                host_sys::log::warn(&format!("voice: the game's question at options.voiceWritten was not asked: {e}"));
            }
            return;
        }
    }
    if !ours || !follow {
        return;
    }
    // (past the count: entry 0, as the game's getter reads it)
    let Some(option) = GameData::at(mgr).number_as_game(FlagKind::Enum, layout::VOICE_OPTION) else { return };
    // (an Enum flag's value is its u32, read as a number)
    let Ok(value) = u32::try_from(option) else { return };
    let answer = g.x(layout::ANSWER_REG);
    if let Some(was) = watch.note(value, answer & 1 != 0) {
        if watch.may_log() {
            host_sys::log::info(&format!(
                "voice: the Voice Language option changed without a write ({value:#x}, was {was:#x}: option.sav was \
                 read): applied"
            ));
        }
        g.set_x(layout::ANSWER_REG, answer | 1);
    }
}

/// `options.voiceWritten`'s engine callback, installed at start (an outcome site): the game's function is the site's
/// callee; [`FOLLOW`] says whether the saved option is followed.
pub fn on_options_voice_written(cx: &mut SiteCx<'_, '_>) -> i32 {
    let callee = cx.callee();
    voice_written(cx.guest(), callee, FOLLOW.load(Ordering::Relaxed), &WATCH);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_update_only_notes_the_value() {
        let w = OptionWatch::new();
        assert_eq!(w.note(2, false), None, "the default was applied just before");
        assert_eq!(w.note(2, false), None, "unchanged");
        assert_eq!(w.note(1, false), Some(2), "option.sav read: applied");
        assert_eq!(w.note(3, true), None, "the game's own write: its answer stands");
        assert_eq!(w.note(3, false), None);
    }

    #[test]
    fn its_engine_site_is_an_outcome_site() {
        for (site, _) in ENGINE_CALLBACKS {
            let id = game_sites::SiteId::by_name(site).expect("in the site tables");
            assert!(id.is_outcome(), "{site}: an engine callback alone answers there");
        }
    }

    #[test]
    fn at_most_eight_lines_are_logged() {
        let w = OptionWatch::new();
        assert_eq!((0..20).filter(|_| w.may_log()).count(), 8);
    }
}
