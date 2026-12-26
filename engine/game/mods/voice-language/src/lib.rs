//! Voice language, a system mod: the game's Voice Language option, saved in an earlier session, applied to the voices
//! after a restart.
//!
//! The game reads `option.sav` after its voice resource has already picked the text language's voices, and that read
//! is not listed as a write of the option, so a saved Voice Language stood in the Options screen while the voices stayed
//! the text language's default. [`hooks`] explains the game's side.
//!
//! The site, `options.voiceWritten`, is the mod's own (its `sites.toml`, its row naming its engine callback) and an
//! outcome site (a replace site on a worker thread): nothing may set a handler on it at run time. Its engine callback is the mod's
//! ([`hooks::ENGINE_CALLBACKS`]), installed by `longshot-game` at start beside the core's, and reads [`FOLLOW`]. So
//! this mod has no handler and no setting: while it runs [`FOLLOW`] is on, and its stop sets it back off (the game as
//! shipped) through the undo journal. Turning the mod off keeps the game as shipped.

pub mod hooks;
pub mod layout;

use std::sync::atomic::Ordering;

use api::journal::Live;
use api::mods::{Mod, ModCx, ModError};
pub use hooks::FOLLOW;

/// The mod's id.
pub const ID: &str = "system/voice-language";

/// Voice language: the knob on while it runs.
#[derive(Debug)]
pub struct VoiceLanguage;

impl Mod for VoiceLanguage {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        FOLLOW.store(true, Ordering::Relaxed);
        cx.journal().live(Live {
            what: "the saved Voice Language followed (at options.voiceWritten)".into(),
            undo: Box::new(|_, _| FOLLOW.store(false, Ordering::Relaxed)),
        });
        Ok(())
    }
}

api::native_mod!(VoiceLanguage);

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use api::ModId;
    use api::disk::MemDisk;
    use api::perms::Grants;
    use api::services::Services;
    use game_sites::MainThread;

    use super::*;

    #[test]
    fn the_knob_is_on_while_it_runs_and_back_to_the_game_after() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let mut s = Services::for_tests(Arc::new(MemDisk::new()));
        let id = ModId::new(ID);
        assert!(!FOLLOW.load(Ordering::Relaxed), "the game as shipped before");
        let mut m = new();
        {
            let mut cx = s.cx(&main, &id, Grants::default());
            m.start(&mut cx).expect("it starts");
        }
        assert!(FOLLOW.load(Ordering::Relaxed), "on while it runs");
        {
            let mut cx = s.cx(&main, &id, Grants::default());
            m.stop(&mut cx);
        }
        s.mod_stopped(&main, &id);
        assert!(!FOLLOW.load(Ordering::Relaxed), "the journal set it back");
    }

    #[test]
    fn its_manifest_asks_for_nothing() {
        let m = manifest();
        assert_eq!(m.id, ID);
        assert!(m.permissions.is_empty() && m.sites.is_empty() && m.settings.is_empty());
        assert_eq!(m.enabled, api::mods::Enabled::Always);
        assert_eq!(hooks::ENGINE_CALLBACKS.iter().map(|(s, _)| *s).collect::<Vec<_>>(), ["options.voiceWritten"]);
    }
}
