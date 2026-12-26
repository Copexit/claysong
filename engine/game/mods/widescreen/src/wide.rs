//! Widescreen and ultrawide: the picture's size and shape, the engine's site logic at `wide.*` and `ui.*`
//! and the game's 2D layouts as the HUD's planner reads and moves them (host/hos_wide_ui.c,
//! host/hos_wide_size.h).
//!
//! The game draws a 2560x1440 picture whatever the screen and renders its scene at 1920x1080; its cameras use a 16:9
//! ratio. With these sites the picture takes the window's shape (the height stays the game's, the width grows on an
//! ultrawide screen and shrinks on a 16:10 or 4:3 one), the 16:9 cameras take the picture's ratio, the HUD and menus
//! keep their 16:9 shape in the middle of a wider picture (a narrower one: its whole width), pre-rendered movies play
//! in that middle 16:9, and the picture a save keeps shows that middle 16:9. Every value the sites read is 0 for a
//! 16:9 window, so the game runs as shipped then.
//!
//! The sites and what each does come from NX2guidewisp's recomp/patches-v111.txt, where they are credited to Ivan0xFF (MIT,
//! "The matrix-update, UI and movie sites: Copyright (c) 2026 Ivan0xFF"); the picture and scene size sites are the
//! same constants that file names; the save picture's site is Claysong's own. Each is logic after the original
//! instruction instead of a replacement of it. The HUD's layout sites are from
//! <https://upstream.invalid/NotRexed/Upstream/pull/2843> (ozwaldorf's pane planner, "Extended" ultrawide menus).
//!
//! What is here: the sizes and the HUD's scales as numbers ([`wide_size`], [`UiShape`]), each site's register logic as
//! a function of the values it reads, the game's layouts and panes ([`Layout`], [`Pane`]), the pause menu
//! background's record and its pack and draw ([`PictureRecord`]), and the HUD screens' projections. The plan itself
//! (which pane moves where) is the planner's ([`crate::panes`]). This was the core's ([`crate::wide`]): the
//! mod's own now, as the core names no mod.

#![allow(clippy::float_cmp, reason = "the C compares the game's floats exactly: the UI projection, a ratio it stored")]

use guest::GuestCtx;

use game_core::call::{self, Caller, GameCallError};
use game_core::locations::Location;
use game_core::mem;
use guest::CallOpts;

use crate::layout;

// ---- the picture's size (host/hos_wide_size.h) ----

/// Whether a custom output size is one the host and the menu accept (`hos_output_size_valid`): at least 640 x 360, at
/// most 7680 x 2160's pixels (a 32:9 monitor's native size; 5120 x 2880 and every smaller size still fit), from 5:4 to
/// 48:9.
#[must_use]
pub fn output_size_valid(w: u32, h: u32) -> bool {
    let (w, h) = (u64::from(w), u64::from(h));
    #[cfg(target_os = "android")]
    {
        w >= 480 && h >= 320 && w * h <= 7680 * 2160 && w * 10 >= h * 8 && w * 9 <= h * 48
    }
    #[cfg(not(target_os = "android"))]
    {
        w >= 640 && h >= 360 && w * h <= 7680 * 2160 && w * 4 >= h * 5 && w * 9 <= h * 48
    }
}

/// The Output resolution when none is chosen (`hos_output_default`): the game's docked picture, 2560 x 1440, or the
/// main screen's own size (`sw` x `sh`, whole multiples of 8) where that has fewer pixels, so the game draws no more
/// than the screen shows. A screen not known (0 x 0), or of no size the game takes, gets 2560 x 1440.
#[must_use]
pub fn output_default(sw: u32, sh: u32) -> (u32, u32) {
    let (sw, sh) = (sw & !7, sh & !7);
    if u64::from(sw) * u64::from(sh) < 2560 * 1440 && output_size_valid(sw, sh) { (sw, sh) } else { (2560, 1440) }
}

/// Whether an output size has a shape of its own (`hos_output_own_shape`): more than 1% off 16:9 (16:10, 4:3, 21:9,
/// 32:9 ...). The picture then takes that shape, over `HOS_ASPECT` and the Aspect ratio row, which only shape a 16:9
/// output.
#[must_use]
pub fn output_own_shape(w: u32, h: u32) -> bool {
    if w == 0 || h == 0 {
        return false;
    }
    let r = f64::from(w) / f64::from(h);
    let game = 16.0 / 9.0;
    r > game * 1.01 || r < game * 0.99
}

/// The screen's ratio as the picture takes it (`hos_wide_clamp`): 5:4 to 48:9 (the rounded value commonly used for
/// `HOS_ASPECT` is 48:9).
#[must_use]
pub fn wide_clamp(want: f64) -> f64 {
    let surround = 48.0 / 9.0;
    #[cfg(target_os = "android")]
    let floor_r = 0.8;
    #[cfg(not(target_os = "android"))]
    let floor_r = 5.0 / 4.0;
    if want >= surround - 0.0001 {
        surround
    } else if want < floor_r {
        floor_r
    } else {
        want
    }
}

/// The most pixels a widescreen picture takes by default: 5120 x 2160's (a 21:9 screen at the 4K output; 7680 x 1440,
/// 48:9 at 1440, has as many). The game's render targets come from a pool scaled with the picture's pixels: 915 MB for
/// that, from the game's 305 MB for 2560 x 1440. (It was 3840 x 2160's: a 32:9 screen at the 4K output made a picture
/// whose pool ran out as Forest Village loaded, issue 1031.)
pub const WIDE_MAX_PX: f64 = 5120.0 * 2160.0;

/// The most pixels a widescreen picture takes (`hos_wide_max_px`): the switch `HOS_WIDE_MAX_PX=<pixels>`'s value
/// (`max_switch`, read as C's `atof`) when it is at least 640 x 360's, else [`WIDE_MAX_PX`].
#[must_use]
pub fn wide_max_px(max_switch: Option<&str>) -> f64 {
    let v = max_switch.map_or(0.0, leading_f64);
    if v >= 640.0 * 360.0 { v } else { WIDE_MAX_PX }
}

/// C's `atof`: the longest number at the text's start (after spaces), 0 when there is none.
fn leading_f64(s: &str) -> f64 {
    let t = s.trim_start();
    (1..=t.len()).rev().filter(|&n| t.is_char_boundary(n)).find_map(|n| t[..n].parse::<f64>().ok()).unwrap_or(0.0)
}

/// The Aspect ratio row as the game starts with it (`hos_aspect_on`): the monitor's shape (`true`) or the game's 16:9.
/// `saved`: the options file's value, `None` without the line (the default: the monitor's shape); `version`: its
/// `options_version`, 0 without one. A file from before version 6 wrote 16:9 whether chosen or not: on a screen
/// narrower than 16:9 (more than 1% under, and wider than tall), where 16:9 only adds bars, that moves to the
/// monitor's shape. An ultrawide keeps its 16:9, and a file from version 6 on keeps whichever it says.
#[must_use]
pub fn aspect_on(saved: Option<i32>, version: i32, screen_w: i32, screen_h: i32) -> bool {
    let Some(saved) = saved else { return true };
    if saved == 0
        && version < 6
        && screen_w > screen_h
        && screen_h > 0
        && f64::from(screen_w) / f64::from(screen_h) < 16.0 / 9.0 * 0.99
    {
        return true;
    }
    saved != 0
}

/// The picture for an output height at ratio `r` ([`wide_clamp`]'s), at most `max_px` pixels with the shape kept
/// (`hos_wide_size`): `(width, height)`, the width in whole multiples of 8.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "the C's unsigned casts of positive sizes")]
pub fn wide_size(out_h: u32, r: f64, max_px: f64) -> (u32, u32) {
    let mut oh = out_h;
    let mut ow = ((f64::from(oh) * r / 8.0 + 0.5) as u32) * 8;
    if f64::from(ow) * f64::from(oh) > max_px {
        // (the shape kept: at 48:9, 24 rows keep both sides aligned to 8 without changing the ratio)
        let aligned = if r == 48.0 / 9.0 { 24 } else { 8 };
        oh = (((max_px / r).sqrt() / f64::from(aligned)) as u32) * aligned;
        ow = ((f64::from(oh) * r / 8.0) as u32) * 8;
    }
    (ow, oh)
}

/// The picture for an output of `ow` x `oh` drawn at ratio `r` ([`wide_clamp`]'s), at most `max_px` pixels
/// (`hos_wide_picture`, [`wide_size`]). An output that is already that shape and a size the game accepts keeps its own
/// pixels when that is more than `max_px`: 7680 x 2160, so a 32:9 monitor's native mode is not scaled to 6256 x 1760.
/// Widening a smaller 16:9 output is a different shape from its output and stays on the budget. `max_set`: the budget
/// is an explicit `HOS_WIDE_MAX_PX`, which holds for a native output too.
#[must_use]
pub fn wide_picture(ow: u32, oh: u32, r: f64, max_px: f64, max_set: bool) -> (u32, u32) {
    let (w, h) = wide_size(oh, r, max_px);
    if max_set || oh == 0 || !output_size_valid(ow, oh) {
        return (w, h);
    }
    let got = f64::from(ow) / f64::from(oh);
    let off = if got > r { got / r - 1.0 } else { r / got - 1.0 };
    if off <= 0.02 && u64::from(ow) * u64::from(oh) > u64::from(w) * u64::from(h) { (ow, oh) } else { (w, h) }
}

/// Whether `HOS_WIDE_MAX_PX`'s text (`max_switch`) sets the budget ([`wide_max_px`] takes it): at least 640 x 360's.
#[must_use]
pub fn wide_max_set(max_switch: Option<&str>) -> bool {
    max_switch.map_or(0.0, leading_f64) >= 640.0 * 360.0
}

// ---- the HUD's scales (hos_wide_ui_tick) ----

/// 16:9.
const GAME: f32 = layout::SIXTEEN_NINE;
/// Wider than this (12:5, the widest "21:9" screens: 3840x1600) the HUD's side moves stop, so on a 32:9 screen the
/// hearts and the minimap stay where the eyes are.
pub const HUD_MAX: f32 = 12.0 / 5.0;
/// Narrower than this (3:2: a 4:3 or 5:4 screen) the 16:9 HUD would take too much of the width: it is drawn smaller.
pub const HUD_FULL: f32 = 1.5;
/// Three 16:9 screens: the HUD stays on the middle one.
pub const SURROUND: f32 = 48.0 / 9.0;

/// The ratio the HUD's side panes reach out to on a picture of ratio `r` (`hos_hud_reach`; `max` the limit, 0: the
/// screen's edges at any width).
#[must_use]
pub fn hud_reach(r: f32, max: f32) -> f32 {
    if r >= SURROUND * 0.99 && max == HUD_MAX {
        return GAME; // (three screens: the middle one's)
    }
    if max > 0.0 && r > max { max.max(GAME) } else { r }
}

/// The HUD's size against 16:9's (1: the same) on a picture of ratio `r` (`hos_hud_scale`; `full` the limit).
#[must_use]
pub fn hud_scale(r: f32, full: f32) -> f32 {
    if r > 0.0 && full > 0.0 && r < full { r / full } else { 1.0 }
}

/// The HUD's and the menus' scales and moves for the picture's shape (each present: `hos_wide_ui_tick`'s numbers).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct UiShape {
    /// Every 2D screen not kept whole draws with the UI projection's across row times this (0: the game's; before
    /// the first present the squeeze across stands in).
    pub qx: f32,
    /// ... and its up row times this.
    pub qy: f32,
    /// A menu's root is drawn this much smaller on a narrower screen, to fit its width (1: not).
    pub fit: f32,
    /// The canvas units a HUD side pane moves out (below 0: in, on a screen narrower than the HUD's canvas).
    pub ex: f32,
    /// The same up and down.
    pub ey: f32,
    /// The menus are placed as the HUD is (the Ultrawide menus row at Extended, on a wider screen).
    pub menus: bool,
    /// The canvas units a menu's side pane moves out (the screen's whole extra half width), with `menus`.
    pub mex: f32,
    /// The loading fade's spanning pane drawn this much wider (a wider screen).
    pub fill_x: f32,
    /// ... and taller (a narrower one).
    pub fill_y: f32,
}

impl UiShape {
    /// The shape for a picture of ratio `r` (0 or 16:9: the game's). `hud_moves`: the HUD layout row is not Middle
    /// 16:9; `hud_max`, `hud_full`: [`HUD_MAX`] and [`HUD_FULL`] (others in the tests);
    /// `menus_extended`: the Ultrawide menus row is at Extended.
    #[must_use]
    pub fn of(r: f32, hud_moves: bool, hud_max: f32, hud_full: f32, menus_extended: bool) -> Self {
        let half = layout::CANVAS_HALF;
        let mut s = UiShape { fit: 1.0, ..UiShape::default() };
        if r > GAME * 1.001 {
            // (wider: the middle 16:9 at the height's scale, as before)
            s.qx = GAME / r;
            s.qy = 1.0;
            if hud_moves {
                s.ex = half * (hud_reach(r, hud_max) / GAME - 1.0);
            }
        } else if r > 0.0 && r < GAME * 0.999 {
            // (narrower: never stretched; the HUD's size off, the width's, as the menus)
            let k = if hud_moves { hud_scale(r, hud_full) } else { r / GAME };
            s.qx = k * GAME / r;
            s.qy = k;
            s.fit = r / GAME / k;
            if hud_moves {
                s.ex = half * (r / (k * GAME) - 1.0);
                s.ey = layout::CANVAS_HALF_Y * (1.0 / k - 1.0);
            }
        }
        s.menus = r > GAME * 1.001 && menus_extended;
        s.mex = if s.menus { half * (r / GAME - 1.0) } else { 0.0 };
        s.fill_x = if s.qx > 0.0 && s.qx < 1.0 { 1.0 / s.qx } else { 1.0 };
        s.fill_y = if s.qy > 0.0 && s.qy < 1.0 { 1.0 / s.qy } else { 1.0 };
        s
    }

    /// A spanning HUD pane's width factor.
    #[must_use]
    pub fn wx(&self) -> f32 {
        1.0 + self.ex / layout::CANVAS_HALF
    }

    /// A spanning menu pane's width factor.
    #[must_use]
    pub fn mwx(&self) -> f32 {
        1.0 + self.mex / layout::CANVAS_HALF
    }
}

// ---- the sites ----

/// `wide.outSize`, `wide.outSizeOther` and `wide.sceneSize`: the size just made in x8 (`{w, h}` as two words) becomes
/// the host's `size` when it gives one (not 0).
pub fn size(g: &mut GuestCtx<'_>, size: u64) {
    if size != 0 {
        g.set_x(layout::SIZE_REG, size);
    }
}

/// The two words of a size register: `{w, h}`.
#[must_use]
pub fn size_words(w: u32, h: u32) -> u64 {
    u64::from(w) | u64::from(h) << 32
}

/// `wide.cameraRatio` and the projection ratio sites: a ratio just loaded that is 16:9 (within 0.01) becomes the
/// picture's `ratio` (0: the game's), and is stored back in the projection when the site has one.
pub fn ratio(g: &mut GuestCtx<'_>, site: layout::RatioSite, ratio: f32) {
    if ratio.is_nan() || ratio <= 0.0 {
        return;
    }
    let r = g.vreg_f32(site.vreg);
    let d = r - layout::SIXTEEN_NINE;
    if (-layout::RATIO_NEAR..=layout::RATIO_NEAR).contains(&d) {
        g.set_vreg_f32(site.vreg, ratio);
        if let Some(base) = site.base {
            // (sead's perspective projection keeps it there, and culling reads it)
            let _ = layout::PROJECTION_RATIO.write(g.x(base), ratio.to_bits());
        }
    }
}

/// `wide.clearance` and `wide.clearanceFollow`: the camera's near-plane clearance sphere keeps the game's ratio, not
/// the picture's (issue 1703): a ratio just loaded that is the picture's `ratio` (not 16:9) becomes 16:9 again.
/// Whether it changed (the diagnostics count it).
pub fn clearance(g: &mut GuestCtx<'_>, site: layout::ClearanceSite, ratio: f32) -> bool {
    if ratio > 0.0 && ratio != layout::SIXTEEN_NINE && g.vreg_f32(site.vreg) == ratio {
        g.set_vreg_f32(site.vreg, layout::SIXTEEN_NINE);
        return true;
    }
    false
}

/// The bit of the screens kept whole (`hos_wide_keep_mask`) a 2D screen of `vtable` is: 1 the item wheel's background
/// (UIShortCutBGScreen), 2 the pause and system menus' (UICommonScreen), 4 the event fade, 8 the loading fade, 16 the
/// system overlay (the item quick select's background, the system menus' header and buttons); 0 any other.
#[must_use]
pub fn keep_bit(vtable: u64) -> u32 {
    if vtable == 0 {
        return 0;
    }
    [
        (Location::wide_keepShortcutBg, 1),
        (Location::wide_keepCommon, 2),
        (Location::wide_keepEventFade, 4),
        (Location::wide_keepLoadingFade, 8),
        (Location::wide_keepSystemOverlay, 16),
    ]
    .into_iter()
    .find(|(at, _)| at.addr() == vtable)
    .map_or(0, |(_, bit)| bit)
}

/// A vector register's four float lanes.
#[allow(clippy::cast_possible_truncation, reason = "each lane is the word's 32 bits")]
fn lanes(v: [u64; 2]) -> [f32; 4] {
    [
        f32::from_bits(v[0] as u32),
        f32::from_bits((v[0] >> 32) as u32),
        f32::from_bits(v[1] as u32),
        f32::from_bits((v[1] >> 32) as u32),
    ]
}

/// Four float lanes as a vector register.
fn from_lanes(l: [f32; 4]) -> [u64; 2] {
    [
        u64::from(l[0].to_bits()) | u64::from(l[1].to_bits()) << 32,
        u64::from(l[2].to_bits()) | u64::from(l[3].to_bits()) << 32,
    ]
}

/// `wide.hud`: the UI projection of every 2D screen not kept whole (`keep_mask`'s bits, [`keep_bit`]) scaled across
/// and up by `qx` and `qy` (0 before the first present: `squeeze` across), which also places the HUD's panes and fits
/// the menus. Only the game's full-screen projection is changed; at 16:9 (`squeeze` 0) it is the game's.
pub fn hud(g: &mut GuestCtx<'_>, squeeze: f32, qx: f32, qy: f32, keep_mask: u32) {
    if squeeze.is_nan() || squeeze <= 0.0 {
        return;
    }
    let row_x = lanes(g.vreg(layout::HUD_ROW_X_VREG));
    let row_y = lanes(g.vreg(layout::HUD_ROW_Y_VREG));
    if !(row_x[0] == layout::UI_M00 && row_y[1] == layout::UI_M11) {
        return;
    }
    let screen = g.x(layout::HUD_CANVAS_REG).wrapping_sub(layout::HUD_CANVAS_SCREEN_BACK);
    let vtable = mem::read::<u64>(screen, 0).unwrap_or(0);
    if keep_bit(vtable) & keep_mask != 0 {
        return;
    }
    let (qx, qy) = if qx > 0.0 { (qx, qy) } else { (squeeze, 1.0) };
    if qx != 1.0 {
        g.set_vreg(layout::HUD_ROW_X_VREG, from_lanes(row_x.map(|v| v * qx)));
    }
    if qy > 0.0 && qy != 1.0 {
        g.set_vreg(layout::HUD_ROW_Y_VREG, from_lanes(row_y.map(|v| v * qy)));
    }
}

/// Writes only the low 32 bits of a vector register (the rest kept, as the C's 4-byte copy).
fn set_low_f32(g: &mut GuestCtx<'_>, n: usize, v: f32) {
    let r = g.vreg(n);
    g.set_vreg(n, [(r[0] & !u64::from(u32::MAX)) | u64::from(v.to_bits()), r[1]]);
}

/// `wide.bubble`: the speech bubble over a talking NPC (`BalloonMessage_00`) is anchored at the speaker's place on
/// the screen times the canvas's half size, but its screen draws through the HUD's scaled projection: divided by `qx`
/// and `qy`, it lands over its speaker. Only the low 32 bits of s0 and s1 are written.
pub fn bubble(g: &mut GuestCtx<'_>, qx: f32, qy: f32) {
    if qx > 0.0 && qy > 0.0 {
        let (x, y) = (g.vreg_f32(layout::BUBBLE_X_VREG), g.vreg_f32(layout::BUBBLE_Y_VREG));
        set_low_f32(g, layout::BUBBLE_X_VREG, x / qx);
        set_low_f32(g, layout::BUBBLE_Y_VREG, y / qy);
    }
}

/// `wide.movie`: the movie layer's viewport (below x29) brought to 16:9. On a picture wider than 16:9 its x is
/// narrowed by `margin` of its width on each side, to the middle 16:9; on one narrower (`ratio` below 16:9 by more
/// than 1%) its y is moved in, bars above and below, as the C's two branches did. `ratio`: the picture's (0 at 16:9).
pub fn movie(g: &mut GuestCtx<'_>, margin: f32, ratio: f32) {
    let vp = g.x(layout::MOVIE_FRAME_REG).wrapping_sub(layout::MOVIE_VIEWPORT_BELOW);
    let (lo, hi, share) = if margin > 0.0 {
        (layout::MOVIE_MIN_X, layout::MOVIE_MAX_X, margin)
    } else if ratio > 0.0 && ratio < layout::SIXTEEN_NINE * layout::MOVIE_NARROW {
        (layout::MOVIE_MIN_Y, layout::MOVIE_MAX_Y, (1.0 - ratio / layout::SIXTEEN_NINE) / 2.0)
    } else {
        return; // (16:9, or a margin or ratio not known: NaN compares false)
    };
    let (Some(a), Some(b)) = (lo.read(vp), hi.read(vp)) else { return };
    let (a, b) = (f32::from_bits(a), f32::from_bits(b));
    let inset = (b - a) * share;
    let _ = lo.write(vp, (a + inset).to_bits());
    let _ = hi.write(vp, (b - inset).to_bits());
}

/// `wide.savePicture`: the pause menu draws the whole picture into a 543 x 306 texture, the save's JPEG, through the
/// game's viewport helper. Wider than 16:9, that one viewport is made wider than the texture by the picture's `ratio`
/// over 16:9, centred: the middle 16:9 fills it (the scissor keeps the texture's), as a 16:9 window would show.
/// Narrower, it is made taller instead: the picture's middle band fills the texture at its own shape.
#[allow(clippy::cast_possible_truncation, reason = "the C's int of a small positive float")]
pub fn save_picture(g: &mut GuestCtx<'_>, ratio: f32) {
    let viewport = [layout::SAVE_X_REG, layout::SAVE_Y_REG, layout::SAVE_W_REG, layout::SAVE_H_REG].map(|r| g.w(r));
    if ratio.is_nan() || ratio <= 0.0 || viewport != [0, 0, layout::SAVE_W, layout::SAVE_H] {
        return;
    }
    let (sw, sh) = (543i32, 306i32);
    if ratio > layout::SIXTEEN_NINE {
        let w = (543.0f32 * ratio / layout::SIXTEEN_NINE + 0.5) as i32;
        g.set_x(layout::SAVE_X_REG, u64::from(((sw - w) / 2).cast_unsigned()));
        g.set_x(layout::SAVE_W_REG, u64::from(w.cast_unsigned()));
    } else {
        let h = (306.0f32 * layout::SIXTEEN_NINE / ratio + 0.5) as i32;
        g.set_x(layout::SAVE_Y_REG, u64::from(((sh - h) / 2).cast_unsigned()));
        g.set_x(layout::SAVE_H_REG, u64::from(h.cast_unsigned()));
    }
}

/// `ui.calcDirty`: the calculate pass returns at once for a pane with no dirty bits, so a pane that never changes
/// would never remake its transform. While `forced`, its transform bit is set where the pass reads the bits (w8, and
/// the pane's own word), so it reaches f_8154caa0.
pub fn calc_dirty(g: &mut GuestCtx<'_>, forced: bool) {
    if forced {
        let bits = g.w(layout::DIRTY_REG) | layout::DIRTY_TRANSFORM;
        g.set_x(layout::DIRTY_REG, g.x(layout::DIRTY_REG) | u64::from(layout::DIRTY_TRANSFORM));
        let _ = layout::PANE_DIRTY.write(g.x(layout::CALC_PANE_REG), bits);
    }
}

/// `ui.paneDirty`: every pane remakes its transform while `forced` (w8, the pane's dirty bits, gets the transform bit).
pub fn pane_dirty(g: &mut GuestCtx<'_>, forced: bool) {
    if forced {
        g.set_x(layout::DIRTY_REG, g.x(layout::DIRTY_REG) | u64::from(layout::DIRTY_TRANSFORM));
    }
}

/// `ui.paneParent`: the parent pane f_8154cab0 multiplies by (x0); `ui.paneNoParent` has none.
#[must_use]
pub fn site_parent(g: &GuestCtx<'_>) -> Pane {
    Pane(g.x(layout::PARENT_REG))
}

/// `ui.panePlaced`: the pane whose translation was just stored (x19).
#[must_use]
pub fn site_placed(g: &GuestCtx<'_>) -> Pane {
    Pane(g.x(layout::PLACED_REG))
}

/// `ui.paneSize`: the pane whose size as drawn was just loaded (x0), and that size (s0, s1).
#[must_use]
pub fn site_size(g: &GuestCtx<'_>) -> (Pane, f32, f32) {
    (Pane(g.x(layout::SIZE_PANE_REG)), g.vreg_f32(layout::SIZE_W_VREG), g.vreg_f32(layout::SIZE_H_VREG))
}

/// `ui.paneSize`: the size as drawn times `wide` across and `tall` up (each only when it is not 1 and above 0), the
/// low 32 bits of s0 and s1 written.
pub fn scale_drawn_size(g: &mut GuestCtx<'_>, wide: Option<f32>, tall: Option<f32>) {
    if let Some(k) = wide.filter(|&k| k != 1.0 && k > 0.0) {
        let v = g.vreg_f32(layout::SIZE_W_VREG) * k;
        set_low_f32(g, layout::SIZE_W_VREG, v);
    }
    if let Some(k) = tall.filter(|&k| k != 1.0 && k > 0.0) {
        let v = g.vreg_f32(layout::SIZE_H_VREG) * k;
        set_low_f32(g, layout::SIZE_H_VREG, v);
    }
}

/// `ui.layoutBuilt`: the layout whose panes were just built (x19).
#[must_use]
pub fn site_built(g: &GuestCtx<'_>) -> Layout {
    Layout(g.x(layout::BUILT_LAYOUT_REG))
}

/// `ui.listSetup`: the layout of the list whose engine is about to be set up, and the list's pane's index in it
/// (`None` when the engine has no owner or layout yet).
#[must_use]
pub fn site_list_setup(g: &GuestCtx<'_>) -> Option<(Layout, u32)> {
    let engine = g.x(layout::LIST_ENGINE_REG);
    if engine == 0 {
        return None;
    }
    let owner = layout::LIST_OWNER.read_ptr(engine)?;
    let l = layout::OWNER_LAYOUT.read_ptr(owner)?;
    Some((Layout(l), layout::LIST_PANE.read(engine)?))
}

// ---- the game's 2D layouts ----

/// The most bytes of a layout's or a pane's name read.
pub const NAME_MAX: usize = 64;

/// A guest string, at most [`NAME_MAX`] bytes before its NUL, read into `buf`: its length, `None` when it cannot be
/// read or is longer. At most two reads (the bytes to the page's end, then the rest), not a read a byte.
fn name_into(ptr: u64, buf: &mut [u8; NAME_MAX + 1]) -> Option<usize> {
    if ptr == 0 {
        return None;
    }
    // (a name may end just before a page that may not be read: never read past the page the first read ends in)
    let to_page = usize::try_from(0x1000 - (ptr & 0xfff)).unwrap_or(NAME_MAX + 1).min(NAME_MAX + 1);
    let mut got = 0;
    for chunk in [to_page, NAME_MAX + 1 - to_page] {
        if chunk == 0 {
            continue;
        }
        if !mem::read_bytes(ptr, got as u64, &mut buf[got..got + chunk]) {
            return None;
        }
        if let Some(n) = buf[got..got + chunk].iter().position(|&b| b == 0) {
            return Some(got + n);
        }
        got += chunk;
    }
    None
}

/// A guest string, at most [`NAME_MAX`] bytes before its NUL: `None` when it cannot be read or is longer.
fn name_at(ptr: u64) -> Option<Vec<u8>> {
    let mut buf = [0u8; NAME_MAX + 1];
    name_into(ptr, &mut buf).map(|n| buf[..n].to_vec())
}

/// Whether the guest string at `ptr` is `s` (`guest_is`: 64 characters at most), with no allocation.
#[must_use]
pub fn guest_is(ptr: u64, s: &str) -> bool {
    let mut buf = [0u8; NAME_MAX + 1];
    name_into(ptr, &mut buf).is_some_and(|n| &buf[..n] == s.as_bytes())
}

/// A pane's type (`(flags >> 22) & 0xf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneKind {
    /// A null pane (groups others, draws nothing).
    Null,
    /// A scissor: clips what is in it.
    Scissor,
    /// A capture (not drawn by f_8154ac30: its across axis is scaled instead).
    Capture,
    /// A part: another layout's panes.
    Part,
    /// A host of other layouts: a list.
    Host,
    /// Any other (a picture, a text, a window ...).
    Other(u32),
}

impl PaneKind {
    /// The kind of a type number.
    #[must_use]
    pub fn of(t: u32) -> Self {
        match t {
            0 => PaneKind::Null,
            4 => PaneKind::Scissor,
            5 => PaneKind::Capture,
            6 => PaneKind::Part,
            7 => PaneKind::Host,
            t => PaneKind::Other(t),
        }
    }

    /// Whether the pane draws (neither null nor a part).
    #[must_use]
    pub fn drawn(self) -> bool {
        !matches!(self, PaneKind::Null | PaneKind::Part)
    }
}

/// Where a pane's origin is along one axis (f_8154a820): across 0 left, 1 centre, 2 right; up 0 top, 1 centre, 2
/// bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// Left, or top.
    Start,
    /// The centre.
    Centre,
    /// Right, or bottom.
    End,
}

impl Anchor {
    fn of(v: u32) -> Self {
        match v {
            1 => Anchor::Centre,
            2 => Anchor::End,
            _ => Anchor::Start,
        }
    }

    /// How far before the origin the pane's near side is, for a size of `len`.
    #[must_use]
    pub fn back(self, len: f32) -> f32 {
        match self {
            Anchor::Start => 0.0,
            Anchor::Centre => len * 0.5,
            Anchor::End => len,
        }
    }
}

/// One of the game's 2D layouts, by its guest address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Layout(pub u64);

impl Layout {
    /// Its panes' array, `None` for none.
    #[must_use]
    pub fn panes(self) -> Option<u64> {
        layout::LAYOUT_PANES.read_ptr(self.0)
    }

    /// How many panes it has (the count's low 16 bits).
    #[must_use]
    pub fn count(self) -> u32 {
        layout::LAYOUT_COUNT.read(self.0).map_or(0, |c| c & 0xffff)
    }

    /// Its pane `i`, `None` past the count.
    #[must_use]
    pub fn pane(self, i: u32) -> Option<Pane> {
        (i < self.count()).then(|| self.panes().map(|base| Pane(base + u64::from(i) * layout::PANE_SIZE))).flatten()
    }

    /// Its file's layout name's guest string (the UIL header's), `None` for none.
    #[must_use]
    pub fn name_ptr(self) -> Option<u64> {
        let res = layout::LAYOUT_RES.read_ptr(self.0)?;
        layout::RES_NAME.read_ptr(res)
    }

    /// Its name (`"PlayerStatus_00"`), `None` when it cannot be read.
    #[must_use]
    pub fn name(self) -> Option<String> {
        name_at(self.name_ptr()?).map(|n| String::from_utf8_lossy(&n).into_owned())
    }

    /// The guest string of the name of its pane `pane`, by the pane's place in the array (`None` for none).
    #[must_use]
    pub fn pane_name_ptr(self, pane: Pane) -> Option<u64> {
        let res = layout::LAYOUT_RES.read_ptr(self.0)?;
        let names = layout::RES_PANE_NAMES.read_ptr(res)?;
        let base = self.panes()?;
        let index = pane.0.checked_sub(base)? / layout::PANE_SIZE;
        mem::read_ptr(names, index.checked_mul(8)?)
    }

    /// Whether `pane` is still one of its panes (`alive`): a layout let go (a menu closed) leaves its panes' addresses
    /// to others.
    #[must_use]
    pub fn holds(self, pane: Pane) -> bool {
        if pane.layout() != Some(self) {
            return false;
        }
        let Some(base) = self.panes() else { return false };
        let Some(off) = pane.0.checked_sub(base) else { return false };
        off % layout::PANE_SIZE == 0 && off / layout::PANE_SIZE < u64::from(self.count())
    }
}

/// One pane of a 2D layout, by its guest address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pane(pub u64);

impl Pane {
    /// Its layout, `None` for none.
    #[must_use]
    pub fn layout(self) -> Option<Layout> {
        layout::PANE_LAYOUT.read_ptr(self.0).map(Layout)
    }

    /// Its flags word.
    #[must_use]
    pub fn flags(self) -> Option<u32> {
        layout::PANE_FLAGS.read(self.0)
    }

    /// Its type.
    #[must_use]
    pub fn kind(self) -> Option<PaneKind> {
        self.flags().map(|f| PaneKind::of((f >> layout::PANE_TYPE_SHIFT) & 0xf))
    }

    /// Where its origin is: across and up.
    #[must_use]
    pub fn anchors(self) -> Option<(Anchor, Anchor)> {
        let o = (self.flags()? >> layout::PANE_ORIGIN_SHIFT) & 0x7f;
        Some((Anchor::of(o % 3), Anchor::of(o / 3 % 3)))
    }

    /// Its dirty bits.
    #[must_use]
    pub fn dirty(self) -> Option<u32> {
        layout::PANE_DIRTY.read(self.0)
    }

    /// Sets dirty bits (keeping the others): `false` when it could not be written.
    pub fn mark(self, bits: u32) -> bool {
        self.dirty().is_some_and(|d| layout::PANE_DIRTY.write(self.0, d | bits))
    }

    /// Float `i` of its final 3x4 transform (by rows; the translation is each row's last).
    #[must_use]
    pub fn transform(self, i: u64) -> Option<f32> {
        (i < 12).then(|| mem::read::<f32>(self.0, layout::PANE_TRANSFORM + 4 * i)).flatten()
    }

    /// Sets float `i` of its transform.
    pub fn set_transform(self, i: u64, v: f32) -> bool {
        i < 12 && mem::write::<f32>(self.0, layout::PANE_TRANSFORM + 4 * i, v)
    }

    /// Multiplies the transform's first `n` floats by `k` (the C's scale of a pane: 9 for the whole, 3 for its across
    /// row).
    pub fn scale_transform(self, n: u64, k: f32) {
        for i in 0..n.min(12) {
            if let Some(v) = self.transform(i) {
                let _ = self.set_transform(i, v * k);
            }
        }
    }

    /// Its translation across.
    #[must_use]
    pub fn x(self) -> Option<f32> {
        layout::PANE_X.read(self.0)
    }

    /// Its translation up.
    #[must_use]
    pub fn y(self) -> Option<f32> {
        layout::PANE_Y.read(self.0)
    }

    /// Sets its translation across.
    pub fn set_x(self, v: f32) -> bool {
        layout::PANE_X.write(self.0, v)
    }

    /// Sets its translation up.
    pub fn set_y(self, v: f32) -> bool {
        layout::PANE_Y.write(self.0, v)
    }

    /// Its own width.
    #[must_use]
    pub fn w(self) -> Option<f32> {
        layout::PANE_W.read(self.0)
    }

    /// Its own height.
    #[must_use]
    pub fn h(self) -> Option<f32> {
        layout::PANE_H.read(self.0)
    }

    /// Sets its own width.
    pub fn set_w(self, v: f32) -> bool {
        layout::PANE_W.write(self.0, v)
    }

    /// Its transform's across scale.
    #[must_use]
    pub fn xx(self) -> Option<f32> {
        layout::PANE_XX.read(self.0)
    }

    /// Its transform's up scale.
    #[must_use]
    pub fn yy(self) -> Option<f32> {
        layout::PANE_YY.read(self.0)
    }

    /// Its size on the canvas: its own width and height times its transform's scales.
    #[must_use]
    pub fn canvas_size(self) -> Option<(f32, f32)> {
        Some((self.w()? * self.xx()?.abs(), self.h()? * self.yy()?.abs()))
    }

    /// Its name's guest string, by its layout's file.
    #[must_use]
    pub fn name_ptr(self) -> Option<u64> {
        self.layout()?.pane_name_ptr(self)
    }

    /// Its name (`"Pa_HeartGauge_00"`), `None` when it cannot be read.
    #[must_use]
    pub fn name(self) -> Option<String> {
        name_at(self.name_ptr()?).map(|n| String::from_utf8_lossy(&n).into_owned())
    }
}

// ---- the pause menu's background in pieces (Ultrawide menus at Extended) ----

/// A picture's record as f_815505b0 fills it on its stack (`sp + 0x54`), before its pack: what a piece changes.
///
/// For `P_MenuBg_00` the record is packed three times, each with a piece of the picture: its left half the extra
/// further left, the column at its centre over the gap between, its right half the extra further right. The drawer
/// keeps the left half's; the other two are drawn just before it, with the drawer's +0x48 set to theirs for each.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PictureRecord {
    /// Its size across.
    pub w: f32,
    /// Its matrix's first column, by rows.
    pub m0: [f32; 3],
    /// Its matrix's translation, by rows.
    pub t: [f32; 3],
    /// Each texture's corner coordinates (top left, top right, bottom left, bottom right; u, v each).
    pub uv: [[f32; 8]; 6],
    /// How many textures (at most 6).
    pub count: usize,
}

/// The quad's left side, in widths from the translation.
const QUAD_LEFT: f32 = -0.5;

impl PictureRecord {
    /// The record at `rec`, `None` when it cannot be read.
    #[must_use]
    pub fn read(rec: u64) -> Option<Self> {
        let mut o = PictureRecord { w: layout::REC_SIZE.read(rec)?, ..PictureRecord::default() };
        for r in 0..3u64 {
            o.m0[r as usize] = mem::read::<f32>(rec, layout::REC_MTX + 16 * r)?;
            o.t[r as usize] = mem::read::<f32>(rec, layout::REC_MTX + 16 * r + 12)?;
        }
        o.count = (layout::REC_TEXTURES.read(rec)? & 7).min(6) as usize;
        for (i, at) in layout::REC_UV.iter().enumerate().take(o.count) {
            for k in 0..8u64 {
                o.uv[i][k as usize] = mem::read::<f32>(rec, at + 4 * k)?;
            }
        }
        Some(o)
    }

    /// Writes into the record at `rec` the piece from `t0` to `t1` of the picture's width, drawn `wide` (local units)
    /// and moved `d` across the canvas (`split_piece`).
    pub fn write_piece(&self, rec: u64, t0: f32, t1: f32, wide: f32, d: f32) {
        let at = QUAD_LEFT * (self.w - wide) + t0 * self.w; // (its left side where t0 was)
        for r in 0..3usize {
            let moved = self.t[r] + self.m0[r] * at + if r == 0 { d } else { 0.0 };
            let _ = mem::write::<f32>(rec, layout::REC_MTX + 16 * r as u64 + 12, moved);
        }
        let _ = layout::REC_SIZE.write(rec, wide);
        for (i, q) in self.uv.iter().enumerate().take(self.count) {
            let base = layout::REC_UV[i];
            for k in 0..2usize {
                let (a, b) = (&q[4 * k..4 * k + 2], &q[4 * k + 2..4 * k + 4]);
                for j in 0..2usize {
                    let off = base + 16 * k as u64 + 4 * j as u64;
                    let _ = mem::write::<f32>(rec, off, a[j] + (b[j] - a[j]) * t0);
                    let _ = mem::write::<f32>(rec, off + 8, a[j] + (b[j] - a[j]) * t1);
                }
            }
        }
    }
}

/// At `ui.pictureConstants`: the drawer (x19), the pane (x20), the record (`sp + 0x54`), where the pack returns
/// (`sp + 8`), and what it draws with (x23).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureSite {
    /// The drawer.
    pub drawer: u64,
    /// The pane.
    pub pane: Pane,
    /// The record.
    pub record: u64,
    /// Where the pack writes its three words.
    pub out: u64,
    /// What the picture draws with.
    pub info: u64,
}

impl PictureSite {
    /// The site's registers.
    #[must_use]
    pub fn of(g: &GuestCtx<'_>) -> Self {
        let sp = g.sp();
        PictureSite {
            drawer: g.x(layout::BG_DRAWER_REG),
            pane: Pane(g.x(layout::BG_PANE_REG)),
            record: sp.wrapping_add(layout::REC_AT),
            out: sp.wrapping_add(layout::REC_OUT),
            info: g.x(layout::BG_INFO_REG),
        }
    }

    /// The three words the pack wrote at `out`.
    #[must_use]
    pub fn packed(&self) -> Option<[u64; 3]> {
        Some([mem::read(self.out, 0)?, mem::read(self.out, 8)?, mem::read(self.out, 16)?])
    }

    /// f_8154f1c0 on the record into `out`, on the game's thread (`split_pack`): the three words it wrote.
    pub fn pack(&self, caller: &mut impl Caller) -> Result<Option<[u64; 3]>, GameCallError> {
        let a = layout::INFO_PACK_A.read(self.info).unwrap_or(0);
        let b = layout::INFO_PACK_B.read(self.info).unwrap_or(0);
        pack_picture(caller, self.record, a, b, self.out)?;
        Ok(self.packed())
    }

    /// The drawer's own constants after the last pack: x8 and x9 as the drawer keeps them.
    pub fn set_packed_regs(g: &mut GuestCtx<'_>, packed: [u64; 3]) {
        g.set_x(layout::BG_PACKED_X8, packed[0]);
        g.set_x(layout::BG_PACKED_X9, packed[1]);
    }
}

/// The constants a drawer keeps (its +0x48, three words).
#[must_use]
pub fn drawer_packed(drawer: u64) -> Option<[u64; 3]> {
    let at = layout::DRAWER_PACKED;
    Some([mem::read(drawer, at)?, mem::read(drawer, at + 8)?, mem::read(drawer, at + 16)?])
}

/// Sets the constants a drawer keeps.
pub fn set_drawer_packed(drawer: u64, packed: [u64; 3]) -> bool {
    packed.iter().enumerate().all(|(k, v)| mem::write(drawer, layout::DRAWER_PACKED + 8 * k as u64, *v))
}

/// At `ui.pictureDraw`: the drawer (x0) and what it draws with (x1).
#[must_use]
pub fn draw_site(g: &GuestCtx<'_>) -> (u64, u64) {
    (g.x(layout::DRAW_DRAWER_REG), g.x(layout::DRAW_WITH_REG))
}

/// Draws the drawer once with `packed` in place of its own constants, then puts its own back
/// (`hos_wide_ui_bg_draw`'s draw of one piece; f_81550720 on the game's thread). The caller keeps itself out of the
/// site while it draws (the draw reaches `ui.pictureDraw` again).
pub fn draw_piece(caller: &mut impl Caller, drawer: u64, with: u64, packed: [u64; 3]) -> Result<(), GameCallError> {
    let own = drawer_packed(drawer);
    set_drawer_packed(drawer, packed);
    let r = draw_picture(caller, drawer, with);
    if let Some(own) = own {
        set_drawer_packed(drawer, own);
    }
    r
}

// ---- the HUD screens' projections (hos_gameplay_hud_screen, a wrap of the HUD screens' update) ----

/// Whether a screen of `vtable` is one of the gameplay HUD's (hidden by the HUD toggle).
#[must_use]
pub fn is_gameplay_hud_screen(vtable: u64) -> bool {
    layout::GAMEPLAY_HUD_VTABLES.contains(&vtable)
}

/// Whether `screen` is UIMapMenuScreen, which runs both maps.
#[must_use]
pub fn is_map_screen(screen: u64) -> bool {
    mem::read::<u64>(screen, 0) == Some(layout::MAP_SCREEN_VTABLE)
}

/// Whether UIMapMenuScreen draws the minimap now (its IsMiniMap byte is 1).
#[must_use]
pub fn is_minimap(screen: u64) -> bool {
    layout::MAP_IS_MINIMAP.read(screen) == Some(1)
}

/// The screen's canvas projections' scales collapsed to 0 for a draw that shows nothing (the update also draws):
/// the four words as they were, to put back after the update; `None` (nothing changed) when the two projections are
/// not the game's pair (each scale finite and above 0, the second flipping up).
pub fn collapse_projection(screen: u64) -> Option<[u32; 4]> {
    let p = screen.checked_add(layout::HUD_PROJECTION)?;
    let f = |i: u64| mem::read::<f32>(p, 4 * i);
    let (mx, my) = (f(0)?, f(5)?);
    if !(mx > 0.0 && mx.is_finite() && my > 0.0 && my.is_finite() && Some(mx) == f(16) && Some(-my) == f(21)) {
        return None;
    }
    let mut saved = [0u32; 4];
    for (s, i) in saved.iter_mut().zip(layout::HUD_PROJECTION_SCALES) {
        *s = mem::read::<u32>(p, 4 * i)?;
    }
    for i in layout::HUD_PROJECTION_SCALES {
        let _ = mem::write::<u32>(p, 4 * i, 0);
    }
    Some(saved)
}

/// Puts back what [`collapse_projection`] took.
pub fn restore_projection(screen: u64, saved: [u32; 4]) {
    let Some(p) = screen.checked_add(layout::HUD_PROJECTION) else { return };
    for (s, i) in saved.into_iter().zip(layout::HUD_PROJECTION_SCALES) {
        let _ = mem::write::<u32>(p, 4 * i, s);
    }
}

// ---- the pause menu background's calls into the game

/// f_8154f1c0(record, a, b): packs the picture's record at `record` into the frame's constants, which it writes at
/// `out` (its x8: three words). `a` and `b` are what the picture draws with's +0x18 and +0x20.
///
/// On the game's thread that draws (a site's context): the record is on that thread's stack.
pub fn pack_picture(caller: &mut impl Caller, record: u64, a: u64, b: u64, out: u64) -> Result<(), GameCallError> {
    let f = call::fixed(layout::BG_PACK, "the picture record's pack (f_8154f1c0)")?;
    caller.call_with(f, CallOpts { x8: Some(out), ..CallOpts::default() }, &[record, a, b])?;
    Ok(())
}

/// f_81550720(drawer, with): draws the drawer with the constants it keeps (at its +0x48).
pub fn draw_picture(caller: &mut impl Caller, drawer: u64, with: u64) -> Result<(), GameCallError> {
    let f = call::fixed(layout::BG_DRAW, "the picture's draw (f_81550720)")?;
    caller.call(f, &[drawer, with])?;
    Ok(())
}

/// Whether this build has the picture's draw (the pieces are drawn only then).
#[must_use]
pub fn has_draw_picture() -> bool {
    layout::BG_DRAW.exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    #[test]
    fn the_picture_keeps_the_height_and_takes_the_shape() {
        assert_eq!(wide_size(1440, 21.0 / 9.0, WIDE_MAX_PX), (3360, 1440));
        let (w, h) = wide_size(2160, 48.0 / 9.0, WIDE_MAX_PX);
        assert!(f64::from(w) * f64::from(h) <= WIDE_MAX_PX, "{w}x{h}");
        assert_eq!(h % 24, 0, "48:9 aligned to 24 rows");
        assert_eq!(w % 8, 0);
        assert_eq!(output_default(1280, 800), (1280, 800), "a Steam Deck");
        assert_eq!(output_default(3840, 2160), (2560, 1440));
        assert_eq!(output_default(0, 0), (2560, 1440));
        assert!(output_own_shape(2560, 1600));
        assert!(!output_own_shape(2560, 1440));
        assert_eq!(wide_clamp(5.3333), 48.0 / 9.0);
        assert_eq!(wide_clamp(1.0), 1.25);
        assert_eq!(wide_max_px(Some("8294400")), 8_294_400.0);
        assert_eq!(wide_max_px(Some("12")), WIDE_MAX_PX, "too small");
        assert_eq!(wide_max_px(None), WIDE_MAX_PX);
    }

    #[test]
    fn an_old_16_9_on_a_narrow_screen_takes_its_shape() {
        assert!(aspect_on(None, 0, 1920, 1080));
        assert!(aspect_on(Some(0), 5, 1280, 800), "16:10 from before version 6");
        assert!(!aspect_on(Some(0), 6, 1280, 800));
        assert!(!aspect_on(Some(0), 5, 3440, 1440), "an ultrawide keeps it");
    }

    #[test]
    fn the_hud_moves_for_the_shape() {
        let s = UiShape::of(GAME, true, HUD_MAX, HUD_FULL, true);
        assert_eq!((s.qx, s.ex, s.fit, s.menus), (0.0, 0.0, 1.0, false), "16:9: the game's");
        let wide = UiShape::of(21.0 / 9.0, true, HUD_MAX, HUD_FULL, false);
        assert!((wide.qx - GAME / (21.0 / 9.0)).abs() < 1e-6);
        assert!(wide.ex > 0.0 && wide.ey == 0.0);
        assert!(!wide.menus);
        let narrow = UiShape::of(4.0 / 3.0, true, HUD_MAX, HUD_FULL, false);
        assert!(narrow.qy < 1.0 && narrow.ey > 0.0 && narrow.fit < 1.0);
        assert_eq!(hud_reach(SURROUND, HUD_MAX), GAME, "three screens: the middle one");
        assert_eq!(hud_reach(3.0, 0.0), 3.0, "no limit");
        assert_eq!(hud_scale(2.0, HUD_FULL), 1.0);
    }

    #[test]
    fn a_ratio_of_16_9_becomes_the_pictures() {
        fake::reset();
        fake::map(0x9000_0000, 0x100);
        let mut raw = guest::Ctx::zeroed();
        raw.x[0] = 0x9000_0000;
        let mut g = GuestCtx::new(&mut raw);
        g.set_vreg_f32(1, 16.0 / 9.0 + 0.005);
        ratio(&mut g, layout::PROJECTION_RATIO_SITE, 2.4);
        assert_eq!(g.vreg_f32(1), 2.4);
        assert_eq!(fake::read(0x9000_00b0, 4), 2.4f32.to_bits().to_le_bytes());
        g.set_vreg_f32(1, 1.5);
        ratio(&mut g, layout::PROJECTION_RATIO_SITE, 2.4);
        assert_eq!(g.vreg_f32(1), 1.5, "not 16:9: left");
        g.set_vreg_f32(10, 2.4);
        assert!(clearance(&mut g, layout::CLEARANCE, 2.4));
        assert_eq!(g.vreg_f32(10), layout::SIXTEEN_NINE);
    }

    #[test]
    fn the_save_picture_shows_the_middle() {
        let mut raw = guest::Ctx::zeroed();
        raw.x[3] = 543;
        raw.x[4] = 306;
        let mut g = GuestCtx::new(&mut raw);
        save_picture(&mut g, 32.0 / 9.0);
        assert_eq!(g.w(3), 1086);
        assert_eq!(g.w(1) as i32, (543 - 1086) / 2, "centred: a negative x");
        let mut raw = guest::Ctx::zeroed();
        raw.x[3] = 543;
        raw.x[4] = 306;
        let mut g = GuestCtx::new(&mut raw);
        save_picture(&mut g, 4.0 / 3.0);
        assert_eq!(g.w(4), 408);
        assert_eq!(g.w(3), 543);
    }

    /// The movie layer's viewport after `wide.movie` at that margin and ratio, from 0..1920 x 0..1080: (min x, min
    /// y, max x, max y).
    fn movie_viewport(margin: f32, ratio: f32) -> [f32; 4] {
        const FRAME: u64 = 0x9000_0100;
        fake::reset();
        fake::map(0x9000_0000, 0x1000);
        let vp = FRAME - layout::MOVIE_VIEWPORT_BELOW;
        for (k, v) in [0.0f32, 0.0, 1920.0, 1080.0].into_iter().enumerate() {
            fake::write_u32(vp + 8 + 4 * k as u64, v.to_bits());
        }
        let mut raw = guest::Ctx::zeroed();
        raw.x[layout::MOVIE_FRAME_REG] = FRAME;
        movie(&mut GuestCtx::new(&mut raw), margin, ratio);
        [0u64, 1, 2, 3].map(|k| f32::from_bits(u32::from_le_bytes(fake::read(vp + 8 + 4 * k, 4).try_into().unwrap())))
    }

    #[test]
    fn a_movie_is_letterboxed_or_pillarboxed_to_16_9() {
        assert_eq!(movie_viewport(0.0, 0.0), [0.0, 0.0, 1920.0, 1080.0], "16:9: the game's own");
        // (21:9: the middle 16:9 of the width, the margin each side its share)
        let wide = movie_viewport(0.125, 21.0 / 9.0);
        assert_eq!((wide[0], wide[2]), (240.0, 1680.0));
        assert_eq!((wide[1], wide[3]), (0.0, 1080.0), "the height kept");
        // (4:3: bars above and below, a quarter of the height in all)
        let tall = movie_viewport(0.0, 4.0 / 3.0);
        assert_eq!((tall[0], tall[2]), (0.0, 1920.0), "the width kept");
        assert!((tall[1] - 135.0).abs() < 1e-3 && (tall[3] - 945.0).abs() < 1e-3, "{tall:?}");
        // (16:10, the Steam Deck)
        let deck = movie_viewport(0.0, 1.6);
        assert!((deck[1] - 54.0).abs() < 1e-3 && (deck[3] - 1026.0).abs() < 1e-3, "{deck:?}");
        // (within 1% of 16:9: left alone, as the C did)
        assert_eq!(movie_viewport(0.0, 16.0 / 9.0 * 0.995), [0.0, 0.0, 1920.0, 1080.0]);
    }

    #[test]
    fn the_bubble_keeps_the_rest_of_its_registers() {
        let mut raw = guest::Ctx::zeroed();
        raw.vreg[0] = [u64::from(960f32.to_bits()) | 0xdead_0000_0000_0000, 7];
        let mut g = GuestCtx::new(&mut raw);
        bubble(&mut g, 0.5, 1.0);
        assert_eq!(g.vreg_f32(0), 1920.0);
        assert_eq!(raw.vreg[0][1], 7);
        assert_eq!(raw.vreg[0][0] >> 48, 0xdead);
    }

    #[test]
    fn a_pane_is_its_layouts_while_it_is_in_its_array() {
        fake::reset();
        let (lay, panes, res, names) = (0x9000_0000u64, 0x9000_1000u64, 0x9000_0400u64, 0x9000_0500u64);
        fake::map(lay, 0x2000);
        fake::write_u64(lay + layout::LAYOUT_PANES.offset(), panes);
        fake::write_u32(lay + layout::LAYOUT_COUNT.offset(), 0x0001_0002);
        fake::write_u64(lay + layout::LAYOUT_RES.offset(), res);
        fake::write_u64(res + layout::RES_NAME.offset(), 0x9000_0600);
        fake::write(0x9000_0600, b"PlayerStatus_00\0");
        fake::write_u64(res + layout::RES_PANE_NAMES.offset(), names);
        fake::write_u64(names + 8, 0x9000_0700);
        fake::write(0x9000_0700, b"Pa_HeartGauge_00\0");
        let p = Layout(lay).pane(1).expect("pane 1");
        assert_eq!(Layout(lay).count(), 2, "the count's low 16 bits");
        assert_eq!(Layout(lay).pane(2), None);
        fake::write_u64(p.0 + layout::PANE_LAYOUT.offset(), lay);
        fake::write_u32(p.0 + layout::PANE_FLAGS.offset(), (7 << 22) | (5 << 11));
        assert!(Layout(lay).holds(p));
        assert!(!Layout(lay).holds(Pane(p.0 + 8)), "not on a pane's boundary");
        assert_eq!(p.kind(), Some(PaneKind::Host));
        assert_eq!(p.anchors(), Some((Anchor::End, Anchor::Centre)));
        assert_eq!(Layout(lay).name().as_deref(), Some("PlayerStatus_00"));
        assert_eq!(p.name().as_deref(), Some("Pa_HeartGauge_00"));
        assert!(guest_is(0x9000_0700, "Pa_HeartGauge_00"));
        assert!(!guest_is(0x9000_0700, "Pa_HeartGauge"));
    }

    #[test]
    fn a_piece_takes_its_part_of_the_texture() {
        fake::reset();
        let rec = 0x9000_0000u64;
        fake::map(rec, 0x800);
        let o = PictureRecord {
            w: 100.0,
            m0: [1.0, 0.0, 0.0],
            t: [10.0, 0.0, 0.0],
            uv: [[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0]; 6],
            count: 1,
        };
        o.write_piece(rec, 0.5, 1.0, 50.0, 7.0);
        let back = PictureRecord::read(rec).expect("the record");
        assert_eq!(back.w, 50.0);
        assert_eq!(back.t[0], 10.0 + (-0.5 * 50.0 + 50.0) + 7.0);
        assert_eq!(&o.uv[0][..], &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
        let uv0 = (0..8u64).map(|k| mem::read::<f32>(rec, layout::REC_UV[0] + 4 * k).unwrap()).collect::<Vec<_>>();
        assert_eq!(uv0, [0.5, 0.0, 1.0, 0.0, 0.5, 1.0, 1.0, 1.0]);
    }
}
