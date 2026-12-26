//! The game's texts with the console's wording made the PC's. Ported from the base's `host/texts.c`.
//!
//! One text of the game names the console (the hint for playing the clayflute by microphone says to use its built-in
//! one). The builder (`builder/crates/build-assets/src/texts.rs`) rewords it in the player's own text archives at build
//! time, into the game folder's `texts/`, and this serves those in place of the game's
//! `romfs/Mals/<language>.Product.<n>.sarc.zs`. A language the build made no file for keeps the game's own, and so does
//! a path a mod has its own file for (as for the button prompts). The switch `HOS_TEXTS=0` serves the game's own texts.
//!
//! The RomFS layers ask [`Texts::file`] for every path no mod serves (`crate::layers`); the merged-file step asks it for
//! the file a texts patch builds on, so a patch keeps the PC's wording.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Lines logged for texts served, at most (the first few opens; the game opens each archive once).
const LOG_LINES: u32 = 4;

/// Whether a switch's value turns it off, by the switches' one rule (`env_value_off` of `gpu/vk/compat/claysong_env.h`):
/// after trimming spaces and tabs (and line ends at its end), empty, or `0`, `false`, `off` or `no` in any case.
#[must_use]
pub fn switch_value_off(v: &str) -> bool {
    let v = v.trim_start_matches([' ', '\t']).trim_end_matches([' ', '\t', '\r', '\n']);
    v.is_empty() || ["0", "false", "off", "no"].iter().any(|w| v.eq_ignore_ascii_case(w))
}

/// Where the reworded texts are, and whether they are served.
#[derive(Debug)]
pub struct Texts {
    off: bool,
    game_dir: Option<PathBuf>,
    logged: AtomicU32,
}

impl Texts {
    /// The texts as this run has them: `HOS_TEXTS` read once (a line in the log when it turns them off), the game
    /// folder from the host.
    #[must_use]
    pub fn from_host() -> Texts {
        let off = host_sys::paths::switch("HOS_TEXTS").is_some_and(|v| switch_value_off(&v));
        if off {
            host_sys::log::info("texts: HOS_TEXTS=0, the game's own texts");
        }
        Texts::new(off, host_sys::paths::dir(host_sys::paths::Dir::Game))
    }

    /// The texts of a game folder (`None`: none known), served unless `off`.
    #[must_use]
    pub fn new(off: bool, game_dir: Option<PathBuf>) -> Texts {
        Texts { off, game_dir, logged: AtomicU32::new(0) }
    }

    /// The file served for a RomFS path the texts replace, by its key (lower case, '/' between parts: a text archive
    /// is `mals/<file>`), when the build made one. `mod_file`: a mod's file for the path, which wins (then `None`).
    /// The first few files served are logged.
    #[must_use]
    pub fn file(&self, key: &str, mod_file: Option<&Path>) -> Option<PathBuf> {
        let name = key.strip_prefix("mals/").filter(|n| !n.is_empty() && !n.contains('/'))?;
        if mod_file.is_some() || self.off {
            return None;
        }
        // (the builder names its files in lower case, as the key; an organized build's are in data/, #2708)
        let game = self.game_dir.as_ref()?;
        let data = if game.join("data").join("image.bin").is_file() { game.join("data") } else { game.clone() };
        let out = data.join("texts").join(name);
        if !out.exists() {
            return None;
        }
        if self.logged.fetch_add(1, Ordering::Relaxed) < LOG_LINES {
            host_sys::log::info(&format!("texts: {key} <- {} (the console's wording made the PC's)", out.display()));
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_rule() {
        for off in ["0", " false\n", "OFF", "No", "", "\t "] {
            assert!(switch_value_off(off), "{off:?}");
        }
        for on in ["1", "yes", "nope", "0x"] {
            assert!(!switch_value_off(on), "{on:?}");
        }
    }

    #[test]
    fn serves_the_reworded_archive() {
        host_sys::fake::reset();
        let dir = std::env::temp_dir().join(format!("claysong-texts-test-{}", std::process::id()));
        let texts_dir = dir.join("texts");
        std::fs::create_dir_all(&texts_dir).unwrap();
        std::fs::write(texts_dir.join("usen.product.1.sarc.zs"), b"x").unwrap();
        let t = Texts::new(false, Some(dir.clone()));
        assert_eq!(t.file("mals/usen.product.1.sarc.zs", None), Some(texts_dir.join("usen.product.1.sarc.zs")));
        assert_eq!(t.file("mals/eufr.product.1.sarc.zs", None), None, "a language the build made nothing for");
        assert_eq!(t.file("mals/usen.product.1.sarc.zs", Some(Path::new("m"))), None, "a mod's own file wins");
        assert_eq!(t.file("mals/a/b", None), None);
        assert_eq!(t.file("mals/", None), None);
        assert_eq!(t.file("ui/usen.product.1.sarc.zs", None), None);
        // (an organized build, #2708: its image and texts in data/)
        std::fs::create_dir_all(dir.join("data/texts")).unwrap();
        std::fs::write(dir.join("data/image.bin"), b"").unwrap();
        std::fs::write(dir.join("data/texts/usen.product.1.sarc.zs"), b"y").unwrap();
        assert_eq!(
            t.file("mals/usen.product.1.sarc.zs", None),
            Some(dir.join("data/texts/usen.product.1.sarc.zs")),
            "an organized build's texts are in data/"
        );
        let off = Texts::new(true, Some(dir.clone()));
        assert_eq!(off.file("mals/usen.product.1.sarc.zs", None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_the_switch() {
        host_sys::fake::reset();
        host_sys::fake::set_switch("HOS_TEXTS", "0");
        assert!(Texts::from_host().off);
        host_sys::fake::reset();
        assert!(!Texts::from_host().off);
    }
}
