//! Scene, a system mod (`system/scene`): whether the frame drew the game's 3D world. It watches the world's lighting
//! composite ([`WORLD`]) with `gfx.programs` and notes, each main-thread frame, whether it was seen in the last
//! [`GRACE`] presents; the present reads it ([`world_drawn`]) for the renderer's output effects (`worldDrawn`, `when`)
//! and the widescreen mod's menu sides. The renderer knows no program of the game's.

use std::sync::atomic::{AtomicBool, Ordering};

use api::{Mod, ModCx, ModError};

/// The mod's id.
pub const ID: &str = "system/scene";
/// The world's lighting composite: drawn in every frame of play, and in no menu, map, loading screen or movie.
pub const WORLD: &str = "1a7482c0ec9991ea";
/// Seen in the last 4 presents: 3 presents' grace for a frame the world skips.
pub const GRACE: i64 = 4;

static WATCHING: AtomicBool = AtomicBool::new(false);
static WORLD_SEEN: AtomicBool = AtomicBool::new(true);

/// Whether the frame drew the world, in the last [`GRACE`] presents; `None` while the mod watches nothing (it is
/// off, or no renderer takes program hooks).
#[must_use]
pub fn world_drawn() -> Option<bool> {
    WATCHING.load(Ordering::Relaxed).then(|| WORLD_SEEN.load(Ordering::Relaxed))
}

/// The watch's state: on with what it saw (`Some`), or gone (`None`). The mod's frame and stop; tests.
pub fn note(seen: Option<bool>) {
    if let Some(world) = seen {
        WORLD_SEEN.store(world, Ordering::Relaxed);
    }
    WATCHING.store(seen.is_some(), Ordering::Relaxed);
}

/// Scene, as a native system mod.
#[derive(Default)]
pub struct Scene {
    watching: bool,
}

impl Mod for Scene {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        match cx.api.gfx().watch(WORLD) {
            Ok(_) => {
                self.watching = true;
                note(Some(true));
            }
            // (no renderer takes program hooks: the world counts as drawn, and the mod runs on)
            Err(e) => cx.api.log(api::services::LogLevel::Info, &format!("scene: the world is not watched: {e}")),
        }
        Ok(())
    }

    fn frame(&mut self, cx: &mut ModCx<'_>) {
        if !self.watching {
            return;
        }
        if let Ok(world) = cx.api.gfx().seen(WORLD, GRACE) {
            note(Some(world));
        }
    }

    fn stop(&mut self, _cx: &mut ModCx<'_>) {
        self.watching = false;
        note(None);
    }
}

api::native_mod!(Scene::default());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_manifest_is_the_scene_mods() {
        let m = manifest();
        assert_eq!(m.id, ID);
    }

    #[test]
    fn the_world_is_drawn_until_watched_and_as_seen_after() {
        note(None);
        assert_eq!(world_drawn(), None);
        assert!(world_drawn().unwrap_or(true), "unknown: drawn");
        note(Some(false));
        assert_eq!(world_drawn(), Some(false));
        assert!(!world_drawn().unwrap_or(true));
        note(Some(true));
        assert_eq!(world_drawn(), Some(true));
        note(None);
        assert_eq!(world_drawn(), None);
    }
}
