//! The picture's size and shape for the screen (the widescreen part of `host/hos_main.c`'s boot, over
//! [`crate::wide`]'s size math), and the values every widescreen site reads (`hos_wide_out`,
//! `hos_wide_scene`, `hos_wide_ratio`, `hos_wide_squeeze`, `hos_wide_margin`, `hos_wide_keep_mask`).
//!
//! The host decides the shape the screen asks for (the monitor's, `HOS_ASPECT`, the Aspect ratio row: `game-core`'s
//! `aspect_on`) and the Output resolution; [`Picture::for_screen`] makes the picture of it, and the host's start sets
//! it ([`set_picture`]) before the game makes its render targets. At 16:9 there is none, and every site leaves the
//! game as it shipped.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use crate::wide::{output_own_shape, size_words, wide_clamp, wide_picture};

/// 16:9, the game's shape.
pub const SIXTEEN_NINE: f64 = 16.0 / 9.0;

/// Every screen the game keeps whole at the start: all five (`hos_wide_keep_mask`'s first value).
pub const KEEP_ALL: u32 = 0x1f;
/// The keep mask's bit for the pause and system menus' screen.
pub const KEEP_COMMON: u32 = 2;
/// ... the loading fade's.
pub const KEEP_LOADING_FADE: u32 = 8;
/// ... the system overlay's.
pub const KEEP_SYSTEM_OVERLAY: u32 = 0x10;

/// The picture the game draws, when the screen is not 16:9.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Picture {
    /// The picture's size (the game's 2560 x 1440 at 16:9).
    pub out: (u32, u32),
    /// The scene the game's upscaler takes in: 3/4 of the picture, as shipped (1920 x 1080).
    pub scene: (u32, u32),
    /// The picture's ratio: what the 16:9 cameras take.
    pub ratio: f32,
    /// The middle 16:9's share of the width (1 on a narrower screen: the whole width).
    pub squeeze: f32,
    /// What is left on each side of the middle 16:9, a share of the width: where movies are not drawn.
    pub margin: f32,
}

impl Picture {
    /// The picture for a screen of ratio `want` (0: none known), at an Output resolution of `output` and at most
    /// `max_px` pixels (`game-core`'s `wide_max_px`): `None` for 16:9 (within 1%), the game's own picture. An output of a
    /// shape of its own (21:9, 16:10, 4:3, a 32:9 surround) asks for that shape, over `want`, and keeps its own size
    /// when the game accepts it (7680 x 2160: [`wide_picture`]) unless `max_set`, an explicit `HOS_WIDE_MAX_PX`.
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "casts of positive sizes")]
    pub fn for_screen(want: f64, output: (u32, u32), max_px: f64, max_set: bool) -> Option<Picture> {
        let (output_w, output_h) = output;
        let want = if output_own_shape(output_w, output_h) { f64::from(output_w) / f64::from(output_h) } else { want };
        // (a screen narrower than 16:9 too, 16:10 to 5:4: the picture keeps the game's height and is narrower, the
        // cameras take its ratio, and the HUD fills its width instead of a middle 16:9 wider than the screen)
        let narrow_ok = if cfg!(target_os = "android") { want >= 0.8 } else { want > 1.0 };
        if !(want > SIXTEEN_NINE * 1.01 || (narrow_ok && want < SIXTEEN_NINE * 0.99)) {
            return None;
        }
        let (ow, oh) = wide_picture(output_w, output_h, wide_clamp(want), max_px, max_set);
        let native_hud = std::env::var("HOS_NATIVE_HUD").ok().and_then(|v| v.parse::<i32>().ok()).is_some_and(|v| v != 0)
            || std::env::var("RX_VK_DIRECT_NATIVE_OUT").ok().and_then(|v| v.parse::<i32>().ok()).is_some_and(|v| v != 0);
        let scene_1to1 = std::env::var("HOS_SCENE_1TO1").ok().and_then(|v| v.parse::<i32>().ok()).is_some_and(|v| v != 0);
        let scene = if native_hud {
            let p = std::env::var("HOS_SCREEN_SCALE_PCT").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(40).clamp(20, 100);
            (((ow.wrapping_mul(p) / 100) & !7).max(64), ((oh.wrapping_mul(p) / 100) & !7).max(64))
        } else if scene_1to1 {
            (ow, oh)
        } else {
            ((f64::from(ow) * 0.75 / 8.0 + 0.5) as u32 * 8, oh * 3 / 4)
        };
        let shape = f64::from(ow) / f64::from(oh);
        let squeeze = (SIXTEEN_NINE / shape).min(1.0) as f32;
        Some(Picture { out: (ow, oh), scene, ratio: ow as f32 / oh as f32, squeeze, margin: (1.0 - squeeze) / 2.0 })
    }

    /// The start's log line.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "boot: widescreen: picture {}x{}, scene {}x{}, camera ratio {:.4}, HUD and movies in the middle {:.1}%",
            self.out.0,
            self.out.1,
            self.scene.0,
            self.scene.1,
            self.ratio,
            self.squeeze * 100.0
        )
    }
}

static OUT: AtomicU64 = AtomicU64::new(0);
static SCENE: AtomicU64 = AtomicU64::new(0);
static RATIO: AtomicU32 = AtomicU32::new(0);
static SQUEEZE: AtomicU32 = AtomicU32::new(0);
static MARGIN: AtomicU32 = AtomicU32::new(0);
static KEEP_MASK: AtomicU32 = AtomicU32::new(KEEP_ALL);

/// The picture this run draws (`None`: the game's own, 16:9). Set once by the host's start, before the game's first
/// frame.
pub fn set_picture(p: Option<Picture>) {
    let p = p.unwrap_or(Picture { out: (0, 0), scene: (0, 0), ratio: 0.0, squeeze: 0.0, margin: 0.0 });
    OUT.store(if p.out.1 == 0 { 0 } else { size_words(p.out.0, p.out.1) }, Ordering::Relaxed);
    SCENE.store(if p.scene.1 == 0 { 0 } else { size_words(p.scene.0, p.scene.1) }, Ordering::Relaxed);
    RATIO.store(p.ratio.to_bits(), Ordering::Relaxed);
    SQUEEZE.store(p.squeeze.to_bits(), Ordering::Relaxed);
    MARGIN.store(p.margin.to_bits(), Ordering::Relaxed);
}

/// The picture's size as the size sites write it (`{w, h}` in two words), 0 for the game's own.
#[must_use]
pub fn out_word() -> u64 {
    OUT.load(Ordering::Relaxed)
}

/// The scene's size, as [`out_word`].
#[must_use]
pub fn scene_word() -> u64 {
    SCENE.load(Ordering::Relaxed)
}

/// The picture's ratio, 0 at 16:9.
#[must_use]
pub fn ratio() -> f32 {
    f32::from_bits(RATIO.load(Ordering::Relaxed))
}

/// The middle 16:9's share of the width, 0 at 16:9.
#[must_use]
pub fn squeeze() -> f32 {
    f32::from_bits(SQUEEZE.load(Ordering::Relaxed))
}

/// The share of the width each side of the middle 16:9, 0 at 16:9.
#[must_use]
pub fn margin() -> f32 {
    f32::from_bits(MARGIN.load(Ordering::Relaxed))
}

/// The screens kept whole now (`hos_wide_keep_mask`, bits as `game-core`'s `keep_bit`).
#[must_use]
pub fn keep_mask() -> u32 {
    KEEP_MASK.load(Ordering::Relaxed)
}

/// Sets the screens kept whole.
pub(crate) fn set_keep_mask(mask: u32) {
    KEEP_MASK.store(mask, Ordering::Relaxed);
}

/// The keep mask at a present (`host/rx_backend.c`'s `host_wide_menus`): the renderer's (by the Ultrawide menus
/// row), or `forced`'s (`HOS_WIDE_KEEP`, the host's switch). On a picture narrower than 16:9 the menus fit its width
/// whatever the row says, never stretched up and down: their screen is not kept whole.
#[must_use]
pub fn present_mask(renderer: u32, forced: Option<u32>, ratio: f32) -> u32 {
    match forced {
        Some(m) => m,
        None if ratio > 0.0 && f64::from(ratio) < SIXTEEN_NINE * 0.999 => {
            renderer & !(KEEP_COMMON | KEEP_SYSTEM_OVERLAY)
        }
        None => renderer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wide::WIDE_MAX_PX;

    #[test]
    fn a_16_9_screen_has_the_games_picture() {
        assert_eq!(Picture::for_screen(16.0 / 9.0, (2560, 1440), WIDE_MAX_PX, false), None);
        assert_eq!(Picture::for_screen(0.0, (2560, 1440), WIDE_MAX_PX, false), None, "no screen known");
    }

    #[test]
    fn an_ultrawide_screen_keeps_the_height() {
        let p = Picture::for_screen(21.0 / 9.0, (2560, 1440), WIDE_MAX_PX, false).unwrap();
        assert_eq!(p.out, (3360, 1440));
        assert_eq!(p.scene, (2520, 1080));
        assert!((p.ratio - 3360.0 / 1440.0).abs() < 1e-6);
        assert!((f64::from(p.squeeze) - 16.0 / 9.0 / (3360.0 / 1440.0)).abs() < 1e-6);
        assert!((p.margin - (1.0 - p.squeeze) / 2.0).abs() < 1e-7);
        assert_eq!(
            p.line(),
            "boot: widescreen: picture 3360x1440, scene 2520x1080, camera ratio 2.3333, HUD and movies in the middle 76.2%"
        );
    }

    #[test]
    fn a_narrower_screen_uses_the_whole_width() {
        let p = Picture::for_screen(4.0 / 3.0, (2560, 1440), WIDE_MAX_PX, false).unwrap();
        assert_eq!(p.out, (1920, 1440));
        assert_eq!(p.scene, (1440, 1080));
        assert_eq!((p.squeeze, p.margin), (1.0, 0.0));
    }

    #[test]
    fn an_output_of_its_own_shape_asks_for_it() {
        let p = Picture::for_screen(16.0 / 9.0, (2560, 1600), WIDE_MAX_PX, false).unwrap();
        assert_eq!(p.out, (2560, 1600), "16:10 at the output's height");
        assert_eq!(p.scene, (1920, 1200));
    }

    /// A picture as tests/test_widescreen_shapes.py checks it: picture, scene, camera ratio, HUD width and movie
    /// margin ("0x0 0x0 0.0000 0.0000 0.0000" for the game's own).
    fn shape(p: Option<Picture>) -> String {
        let p = p.unwrap_or(Picture { out: (0, 0), scene: (0, 0), ratio: 0.0, squeeze: 0.0, margin: 0.0 });
        format!(
            "{}x{} {}x{} {:.4} {:.4} {:.4}",
            p.out.0,
            p.out.1,
            p.scene.0,
            p.scene.1,
            f64::from(p.ratio),
            f64::from(p.squeeze),
            f64::from(p.margin)
        )
    }

    /// The screen's ratio as the host's start hands it over: a float (host/hos_main.c's `want`), widened.
    fn screen(want: &str) -> f64 {
        f64::from(want.parse::<f32>().unwrap())
    }

    // (tests/test_widescreen_shapes.py holds this table to its cases: the host's C compiled them before the math moved
    // here)
    #[test]
    fn the_shapes_of_every_screen() {
        // (screen ratio, output height at 16:9) -> picture, scene, camera ratio, HUD width, movie margin: 4:3
        // (2048 x 1536, 1600 x 1200 CRTs), 16:10, 5:4, a square (no ratio from the screen), narrower than 5:4 (kept
        // at 5:4), 4:3 at the 4K output, 16:9 (the game's own picture), 21:9 (3440 x 1440), 32:9, 48:9 at 1080 and at
        // 1440 (5120 x 2160's pixels), Ultrawide off; at the 4K output a 21:9 screen's native picture (5120 x 2160,
        // the most pixels), a 32:9 one kept to those pixels with its shape, and 48:9 exactly
        let cases = [
            ("1.3333", 1440, "1920x1440 1440x1080 1.3333 1.0000 0.0000"),
            ("1.6", 1440, "2304x1440 1728x1080 1.6000 1.0000 0.0000"),
            ("1.25", 1440, "1800x1440 1352x1080 1.2500 1.0000 0.0000"),
            ("1.0", 1440, "0x0 0x0 0.0000 0.0000 0.0000"),
            ("1.1", 1440, "1800x1440 1352x1080 1.2500 1.0000 0.0000"),
            ("1.3333", 2160, "2880x2160 2160x1620 1.3333 1.0000 0.0000"),
            ("1.7778", 1440, "0x0 0x0 0.0000 0.0000 0.0000"),
            ("2.3889", 1440, "3440x1440 2584x1080 2.3889 0.7442 0.1279"),
            ("3.5556", 1440, "5120x1440 3840x1080 3.5556 0.5000 0.2500"),
            ("5.333333", 1080, "5760x1080 4320x810 5.3333 0.3333 0.3333"),
            ("5.333333", 1440, "7680x1440 5760x1080 5.3333 0.3333 0.3333"),
            ("5.3333", 1440, "7680x1440 5760x1080 5.3333 0.3333 0.3333"),
            ("0", 1440, "0x0 0x0 0.0000 0.0000 0.0000"),
            ("2.3704", 2160, "5120x2160 3840x1620 2.3704 0.7500 0.1250"),
            ("3.5556", 2160, "6256x1760 4696x1320 3.5545 0.5001 0.2499"),
            ("5.333333", 2160, "7680x1440 5760x1080 5.3333 0.3333 0.3333"),
        ];
        for (want, height, expect) in cases {
            let got = shape(Picture::for_screen(screen(want), (height * 16 / 9, height), WIDE_MAX_PX, false));
            assert_eq!(got, expect, "ratio {want} at {height}");
        }
        // (an output of a 48:9 shape of its own: a surround, whatever the screen says)
        let surrounds = [
            (5760, 1080, "5760x1080 4320x810 5.3333 0.3333 0.3333"),
            (7680, 1440, "7680x1440 5760x1080 5.3333 0.3333 0.3333"),
            // (#2637: the output is already 7680x2160, a size the game accepts: kept, not scaled to 6256x1760)
            (7680, 2160, "7680x2160 5760x1620 3.5556 0.5000 0.2500"),
        ];
        for (width, height, expect) in surrounds {
            let got = shape(Picture::for_screen(screen("1.7778"), (width, height), WIDE_MAX_PX, false));
            assert_eq!(got, expect, "explicit surround {width}x{height}");
        }
        // (HOS_WIDE_MAX_PX at 3840 x 2160's pixels, the cap before: 21:9 at the 4K output below native, and 48:9 at
        // 1440 at its aligned 6528 x 1224)
        let old_cap = crate::wide::wide_max_px(Some("8294400"));
        let capped = [
            ("2.3704", (3840, 2160), "4416x1864 3312x1398 2.3691 0.7504 0.1248"),
            ("5.333333", (2560, 1440), "6528x1224 4896x918 5.3333 0.3333 0.3333"),
            ("5.3333", (2560, 1440), "6528x1224 4896x918 5.3333 0.3333 0.3333"),
            ("1.7778", (7680, 1440), "6528x1224 4896x918 5.3333 0.3333 0.3333"),
        ];
        for (want, output, expect) in capped {
            let got = shape(Picture::for_screen(screen(want), output, old_cap, true));
            assert_eq!(got, expect, "HOS_WIDE_MAX_PX=8294400, ratio {want} at {output:?}");
        }
    }

    #[test]
    fn the_narrower_pictures_menus_are_never_kept_whole() {
        assert_eq!(present_mask(0x1f, None, 1.5), 0x1d);
        assert_eq!(present_mask(0x1f, None, 2.4), 0x1f);
        assert_eq!(present_mask(0x1f, Some(0x3), 1.5), 0x3, "the switch stands");
    }
}
