//! Grass, a system mod: how far the short grass blades reach (#2434: it was the renderer's, `gpu/vk/grass_distance.h`).
//!
//! **Grass distance** (`grass_distance`: Game's, 2x, 3x, 4x, Phone 0.7x, None 0x). The game draws the short decorative blades (ForestFolk
//! Forest's tufts, the moss on its stones) from patches a compute program picks around Hero, whose scene buffer's word
//! 75 is the radius (22 m), or where that one doesn't run (RiverClan's Domain) from the game's GPU culling, which hands them out
//! within the same word 75 (30 m there): both are scaled, or the fades moved past a radius left alone and whole patches
//! popped in at its edge. Each blade then goes through a random cut by its distance in both programs that draw it,
//! words 46 and 47 of their scene buffer giving a fade from 12 to 22 m. At n times the reach the radius is n times
//! as large and both fades n times as far: [`PROGRAMS`], each word a `gfx.programs.scaleConstant` hook on the copy the
//! GPU reads (never the game's memory), `reciprocal` on the fades' words, which hold a reciprocal. At Game's the mod
//! holds no hook, so the renderer copies nothing.
//!
//! The simulated turf around Hero (#2772: its renderer, preset, density, reach and fade) is the renderer's, its rows
//! system/graphics' settings (`gpu/vk/menu/sim_turf.cpp`); the per-area turf profiles this mod tuned before are gone
//! with the renderer's page that had them.

use api::mods::{Mod, ModCx, ModError};
use api::settings::Publish;
use api::value::Handle;

/// The mod's id.
pub const ID: &str = "system/grass";

/// Grass distance's key.
pub const GRASS_DISTANCE: &str = "grass_distance";

/// A word of a program's scene buffer (its `c3`) that Grass distance scales.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramWord {
    /// The program's key, as the renderer's log names it.
    pub program: &'static str,
    /// The word in `c3`.
    pub word: u32,
    /// The word holds a reciprocal (a fade's): divided by the reach.
    pub reciprocal: bool,
}

/// The scene buffer the words are in (`c3`).
pub const BUFFER: u32 = 3;

/// The short blades' words: the radius in the patch picker and in the game's GPU culling, and both drawing programs' two
/// fades.
pub const PROGRAMS: [ProgramWord; 6] = [
    ProgramWord { program: "383a566958350efe", word: 75, reciprocal: false },
    ProgramWord { program: "b612216258832b9c", word: 75, reciprocal: false },
    ProgramWord { program: "43ec86f35fd937b9", word: 46, reciprocal: true },
    ProgramWord { program: "43ec86f35fd937b9", word: 47, reciprocal: true },
    ProgramWord { program: "8a8304edb7bdf4bf", word: 46, reciprocal: true },
    ProgramWord { program: "8a8304edb7bdf4bf", word: 47, reciprocal: true },
];

/// The reach Grass distance's choice gives: 1 (Game's), 2, 3, 4, 0.7 (Phone) or 0 (None) times the game's; anything
/// else the game's.
#[must_use]
pub fn reach(choice: i64) -> f64 {
    match choice {
        1..=3 => (choice + 1) as f64,
        4 => 0.7,
        5 => 0.0,
        _ => 1.0,
    }
}

/// The hooks' factor for a reach: None (0x) is the smallest factor a hook takes (1/1024, `FACTOR_MAX`): the patch
/// picker's and the culling's radius 2 cm and both fades over by 2 cm, so no blade is handed out or drawn. Only the
/// uniform words the GPU reads change: no program, pipeline or cache key does.
#[must_use]
pub fn factor(reach: f64) -> f64 {
    reach.max(1.0 / api::services::gfx_programs::FACTOR_MAX)
}

/// A hook's options for `scaleConstant`.
#[must_use]
pub fn hook_options(w: &ProgramWord, factor: f64) -> serde_json::Value {
    serde_json::json!({ "buffer": BUFFER, "word": w.word, "factor": factor, "reciprocal": w.reciprocal })
}

/// The mod: the Grass distance hooks (none at Game's).
#[derive(Debug, Default)]
pub struct Grass {
    hooks: Vec<Handle>,
    reach: f64,
}

fn int(cx: &mut ModCx<'_>, key: &str) -> i64 {
    cx.settings().get(key).map(|v| i64::of_value(&v)).unwrap_or(0)
}

impl Grass {
    /// The hooks made to follow the reach: released at Game's, made at the first other, their factor set after.
    fn follow_reach(&mut self, cx: &mut ModCx<'_>) {
        let reach = reach(int(cx, GRASS_DISTANCE));
        if reach == self.reach && (reach == 1.0 || !self.hooks.is_empty()) {
            return;
        }
        self.reach = reach;
        let mut gfx = cx.api.gfx();
        if reach == 1.0 {
            for h in self.hooks.drain(..) {
                gfx.release_hook(h);
            }
            return;
        }
        if self.hooks.is_empty() {
            for w in &PROGRAMS {
                match gfx.scale_constant(w.program, &hook_options(w, factor(reach))) {
                    Ok(h) => self.hooks.push(h),
                    Err(e) => host_sys::log::warn(&format!("grass: program {} word {}: {e}", w.program, w.word)),
                }
            }
        } else {
            for &h in &self.hooks {
                if let Err(e) = gfx.set_factor(h, factor(reach)) {
                    host_sys::log::warn(&format!("grass: a hook's factor: {e}"));
                }
            }
        }
        host_sys::log::info(&format!("grass: Grass distance {reach}x"));
    }
}

impl Mod for Grass {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        self.reach = 1.0;
        self.follow_reach(cx);
        Ok(())
    }

    fn setting_changed(&mut self, cx: &mut ModCx<'_>, key: &str) {
        if key == GRASS_DISTANCE {
            self.follow_reach(cx);
        }
    }
}

api::native_mod!(Grass::default(), keys: [GRASS_DISTANCE]);

#[cfg(test)]
mod tests;
