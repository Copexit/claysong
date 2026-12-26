//! HDR, a system mod: the HDR settings, and RenoDX's PsychoV35 tone map for the game's own HDR (#2434; it was the
//! renderer's `ir_opt/scene_tonemap_pass.h` and `psychov35.h`, and its Tone mapper row).
//!
//! **HDR**, **paper white**, **peak brightness** and **contrast** (`hdr`, `hdr_paper_white`, `hdr_peak_brightness`,
//! `hdr_contrast`): declared here, their keys as players' option files hold them; their effect is the renderer's, which
//! reads them from the settings snapshot (`"abi"`): the HDR10 swapchain, the paper white and the peak the game is told,
//! the Expanded picture's grade. Nothing of them is this crate's code.
//!
//! **HDR tone mapper** (`hdr_tone_mapper`): with HDR on Native and an HDR display (the renderer's `hdr`), PsychoV35.
//! The mod puts it in the game's scene mapping programs as a curve patch (`gfx.programs.patchCurve`, [`psychov35`]):
//! the renderer finds them by their Narkowicz fit's constants and channels and emits the curve in place of the fit,
//! knowing neither. And it asks for the scene buffer in RGBA16F (`game_core::render::want_scene_rgba16f`, the hook site
//! `render.sceneFormat`), for the curve's highlights past 1; the host takes it with Native HDR alone, and the
//! upscalers take that scene. Vanilla keeps the game's own fit and its R11G11B10F scene.

pub mod psychov35;

use api::journal::Live;
use api::mods::{Mod, ModCx, ModError};
use api::settings::{Publish, SettingValue};
use api::value::Handle;

/// The mod's id.
pub const ID: &str = "system/hdr";

/// HDR's key: 0 Off, 1 Expanded, 2 Native.
pub const HDR: &str = "hdr";
/// The tone mapper's key: 0 Vanilla, 1 PsychoV35.
pub const TONE_MAPPER: &str = "hdr_tone_mapper";
/// HDR's Native.
pub const NATIVE: i64 = 2;
/// The tone mapper's PsychoV35.
pub const PSYCHOV35: i64 = 1;

/// What the mod asks of the renderer and the host for a choice of the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Plan {
    /// PsychoV35 in the scene mapping programs (the curve patch).
    pub curve: bool,
    /// The scene buffer RGBA16F.
    pub rgba16f_scene: bool,
}

impl Plan {
    /// The plan for HDR `hdr`, the tone mapper `tone`, and whether the display is HDR (`display_hdr`: the renderer's
    /// HDR10 swapchain; without one, Native shows the game's SDR picture and its fit stays).
    #[must_use]
    pub fn of(hdr: i64, tone: i64, display_hdr: bool) -> Plan {
        let on = hdr == NATIVE && tone == PSYCHOV35 && display_hdr;
        Plan { curve: on, rgba16f_scene: on }
    }
}

/// HDR, as a native system mod.
#[derive(Debug, Default)]
pub struct Hdr {
    hook: Option<Handle>,
    applied: Option<Plan>,
    /// HDR and the tone mapper as last read: at the start and when either changes, not each frame.
    hdr: i64,
    tone: i64,
}

fn setting_i64(cx: &mut ModCx<'_>, key: &str) -> i64 {
    cx.settings().get(key).map_or(0, |v: SettingValue| i64::of_value(&v))
}

/// Says the scene buffer is wanted RGBA16F, or no more (the host's word: `game_core::render`).
fn want_scene(on: bool) {
    game_core::render::want_scene_rgba16f(on);
}

impl Hdr {
    /// The two settings read again (at the start and when one changed).
    fn read(&mut self, cx: &mut ModCx<'_>) {
        self.hdr = setting_i64(cx, HDR);
        self.tone = setting_i64(cx, TONE_MAPPER);
    }

    /// The plan of the settings and the renderer now, applied when it changed.
    fn follow(&mut self, cx: &mut ModCx<'_>) {
        let display_hdr = cx.api.gfx().renderer().hdr;
        let plan = Plan::of(self.hdr, self.tone, display_hdr);
        if self.applied == Some(plan) {
            return;
        }
        if plan.curve && self.hook.is_none() {
            match cx.api.gfx().patch_curve(&psychov35::patch()) {
                Ok(h) => self.hook = Some(h),
                Err(e) => cx.api.log(api::services::LogLevel::Warn, &format!("hdr: PsychoV35's curve patch: {e}")),
            }
        } else if !plan.curve
            && let Some(h) = self.hook.take()
        {
            cx.api.gfx().release_hook(h);
        }
        want_scene(plan.rgba16f_scene);
        self.applied = Some(plan);
    }
}

impl Mod for Hdr {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        cx.journal()
            .live(Live { what: "the RGBA16F scene asked for".to_owned(), undo: Box::new(|_, _| want_scene(false)) });
        self.read(cx);
        self.follow(cx);
        Ok(())
    }

    fn frame(&mut self, cx: &mut ModCx<'_>) {
        // (the renderer's HDR10 swapchain comes and goes with the display: its state is read each frame; the settings
        // only when they change)
        self.follow(cx);
    }

    fn setting_changed(&mut self, cx: &mut ModCx<'_>, key: &str) {
        if key == HDR || key == TONE_MAPPER {
            self.read(cx);
            self.follow(cx);
        }
    }

    fn stop(&mut self, _cx: &mut ModCx<'_>) {
        // (the journal releases the curve patch and takes the RGBA16F scene back after this)
        self.hook = None;
        self.applied = None;
    }
}

api::native_mod!(Hdr::default(), keys: [HDR, TONE_MAPPER]);

#[cfg(test)]
mod reference;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_keeps_the_options_files_keys() {
        let m = crate::manifest();
        assert_eq!(m.id, ID);
        assert_eq!(m.permissions.as_ref(), ["gfx.curve"]);
        let keys: Vec<&str> = m.settings.iter().map(|s| s.key.as_ref()).collect();
        assert_eq!(keys, ["hdr", "hdr_paper_white", "hdr_peak_brightness", "hdr_contrast", "hdr_tone_mapper"]);
        for s in m.settings.iter() {
            assert!(matches!(s.store, api::settings::Store::Options), "{}", s.key);
        }
    }

    #[test]
    fn each_setting_has_its_plan() {
        for hdr in 0..=2 {
            for tone in 0..=1 {
                for display in [false, true] {
                    let p = Plan::of(hdr, tone, display);
                    let on = hdr == 2 && tone == 1 && display;
                    assert_eq!(p, Plan { curve: on, rgba16f_scene: on }, "hdr {hdr}, tone {tone}, display {display}");
                }
            }
        }
    }

    #[test]
    fn the_scene_asked_for_reaches_the_host() {
        want_scene(true);
        assert!(host_sys::render::scene_rgba16f_wanted());
        want_scene(false);
        assert!(!host_sys::render::scene_rgba16f_wanted());
    }

    #[test]
    fn the_patch_is_one_the_renderer_takes() {
        let p = psychov35::patch();
        let k = api::services::gfx_programs::curve_hook(&p).unwrap();
        let api::services::host::ProgramHookKind::Curve { find, weights, ops } = k else { panic!("not a curve") };
        assert_eq!(&*find, &psychov35::FIT);
        assert_eq!(weights, psychov35::CHANNEL_WEIGHTS);
        assert_eq!(ops.len(), p.ops.len() * 4);
        // (the game's channel weights as the C++ pass had them, to the bit)
        assert_eq!(psychov35::CHANNEL_WEIGHTS.map(f32::to_bits), [0x3e99_096c, 0x3f16_2b6b, 0x3dea_4a8c]);
    }
}
