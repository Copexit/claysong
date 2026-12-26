//! The `game.h` entries of the native system mods the host's input and present reach directly: Sprint and Walk
//! (`sysmod_sprint_walk`, on the thread that reads the controllers) and the widescreen picture, its present tick, the
//! HUD toggle and the HUD screens' update (`sysmod_widescreen`). Each keeps #2411's name and signature where #2411 had
//! one (`hos_sprint_input`, `hos_wide_ui_tick`, `hos_gameplay_hud_toggle`, `hos_gameplay_hud_screen`); the walk reads
//! and the boot picture are new (they were `host/nn_hid.c`'s and `host/hos_main.c`'s own code). While a mod is off
//! each answers as the game shipped: the buttons as they are, no walk, no plan.

use core::ffi::c_int;
use std::sync::OnceLock;

use guest::Ctx;
use sysmod_sprint_walk::{Blocked, InputRead};
use sysmod_widescreen::Picture;

// ---- Sprint and Walk (host/nn_hid.c) ----

/// One read of the controllers (`host/nn_hid.c`'s, on its thread): the buttons the game gets, with Sprint's dash held,
/// toggled or let go. `on` the Sprint row with its bindings laid out; `down` Sprint's key or gamepad input held; `l3`
/// that input is the left stick's press alone; `toggle` Sprint's Toggle; `reset` a toggled sprint ends; `blocked`
/// `SPRINT_BLOCKED` 1, `SPRINT_AWAY` 2, `SPRINT_PAUSE` 4.
#[unsafe(no_mangle)]
pub extern "C" fn hos_sprint_input(
    buttons: u64,
    on: c_int,
    down: c_int,
    l3: c_int,
    toggle: c_int,
    reset: c_int,
    blocked: c_int,
) -> u64 {
    sysmod_sprint_walk::input(InputRead {
        buttons,
        on: on != 0,
        down: down != 0,
        l3: l3 != 0,
        toggle: toggle != 0,
        reset: reset != 0,
        blocked: Blocked(u32::try_from(blocked).unwrap_or(0)),
    })
}

/// One read of the Walk key (`down` the key now; `readable` 0 while the keys are not the game's): 1 while Hero walks.
/// The Walk mode (Hold or Toggle) is the mod's setting.
#[unsafe(no_mangle)]
pub extern "C" fn game_walk_read(down: c_int, readable: c_int) -> c_int {
    c_int::from(sysmod_sprint_walk::walk_read(down != 0, readable != 0))
}

/// The movement keys' left stick for `x` and `y` (-1, 0 or 1) into `out`: at the Walk speed row's share of the way while
/// Hero `walking`, else at its edge.
///
/// # Safety
///
/// `out` null or writable for two `int32_t`s.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_walk_stick(x: c_int, y: c_int, walking: c_int, out: *mut i32) {
    if out.is_null() {
        return;
    }
    let s = sysmod_sprint_walk::walk_stick(x.clamp(-1, 1), y.clamp(-1, 1), walking != 0);
    // SAFETY: the caller's contract: two words.
    unsafe { core::ptr::copy_nonoverlapping(s.as_ptr(), out, 2) };
}

// ---- the widescreen picture and the HUD (host/hos_main.c, host/rx_backend.c, host/nn_hid.c) ----

/// `game.h`'s `GameWidePicture`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GameWidePicture {
    /// The picture's width.
    pub out_w: u32,
    /// The picture's height.
    pub out_h: u32,
    /// The scene's width (3/4 of the picture, a multiple of 8).
    pub scene_w: u32,
    /// The scene's height.
    pub scene_h: u32,
    /// The picture's ratio.
    pub ratio: f32,
    /// The middle 16:9's share of the width.
    pub squeeze: f32,
    /// What is left each side of it.
    pub margin: f32,
}

impl From<Picture> for GameWidePicture {
    fn from(p: Picture) -> Self {
        GameWidePicture {
            out_w: p.out.0,
            out_h: p.out.1,
            scene_w: p.scene.0,
            scene_h: p.scene.1,
            ratio: p.ratio,
            squeeze: p.squeeze,
            margin: p.margin,
        }
    }
}

/// `HOS_SHADOW_RES`'s text (null when unset) as the render targets' pool reads it (host/shadow_res.h): -1 off, the
/// size forced, 0 the menu's (unset or not understood). The Shadows mod's reading, the one there is.
///
/// # Safety
///
/// `text` null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_shadow_res_switch(text: *const core::ffi::c_char) -> c_int {
    // SAFETY: the caller's contract.
    let text = (!text.is_null()).then(|| unsafe { core::ffi::CStr::from_ptr(text) }.to_string_lossy());
    sysmod_shadows::wide::ResSwitch::parse(text.as_deref()).code()
}

/// Highest's sun shadow size for a picture `w` x `h` (0 x 0 for 16:9), for the render targets' pool's room
/// (host/shadow_res.h): the Shadows mod's [`sysmod_shadows::wide::res_wide`].
#[unsafe(no_mangle)]
pub extern "C" fn game_shadow_res_wide(w: u32, h: u32) -> u32 {
    sysmod_shadows::wide::res_wide(w, h)
}

/// The picture for a screen of ratio `want` (0: none known) at the Output resolution `output_w` x `output_h`, at most
/// `HOS_WIDE_MAX_PX` pixels: 1 with `*out` filled and the widescreen sites given it, 0 for 16:9 (the game's own
/// picture). Once, at the start, before the game makes its render targets; logs the picture as the C's boot did.
///
/// # Safety
///
/// `out` null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_wide_picture(
    want: f64,
    output_w: u32,
    output_h: u32,
    out: *mut GameWidePicture,
) -> c_int {
    let max_switch = host_sys::paths::switch("HOS_WIDE_MAX_PX");
    let max_px = sysmod_widescreen::wide::wide_max_px(max_switch.as_deref());
    let max_set = sysmod_widescreen::wide::wide_max_set(max_switch.as_deref());
    let picture = Picture::for_screen(want, (output_w, output_h), max_px, max_set);
    sysmod_widescreen::set_picture(picture);
    let Some(p) = picture else {
        // (the shape asked for, as the picture took it: an output of a shape of its own over want)
        let asked = if sysmod_widescreen::wide::output_own_shape(output_w, output_h) {
            f64::from(output_w) / f64::from(output_h)
        } else {
            want
        };
        if asked > 1.0 {
            host_sys::log::info(&format!("boot: widescreen: a {asked:.4} screen is 16:9: the game's own picture"));
        }
        return 0;
    };
    host_sys::log::info(&p.line());
    // SAFETY: the caller's contract.
    if let Some(out) = unsafe { out.as_mut() } {
        *out = p.into();
    }
    1
}

/// `HOS_WIDE_KEEP=<hex mask>`, read once as the C's `strtoul(.., 16)` did: the screens kept whole whatever the
/// Ultrawide menus row says. `None` when it is not set.
fn wide_keep_forced() -> Option<u32> {
    static FORCED: OnceLock<Option<u32>> = OnceLock::new();
    *FORCED.get_or_init(|| host_sys::paths::switch("HOS_WIDE_KEEP").map(|v| hex_prefix(&v)))
}

/// The hex number at the start of `s` (after blanks, an optional `0x`), 0 when there is none: `strtoul(s, NULL, 16)`
/// for the values a mask takes.
#[must_use]
pub fn hex_prefix(s: &str) -> u32 {
    let t = s.trim_start();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let end = t.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(t.len());
    // (more than 8 digits overflows: strtoul's ULONG_MAX on Windows, all of the mask's 32 bits)
    if end > 8 {
        return u32::MAX;
    }
    u32::from_str_radix(&t[..end], 16).unwrap_or(0)
}

/// Ultrawide's menu sides at a present (`game.h`'s `GameWideSides`), as the widescreen mod decided them.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GameWideSides {
    /// The middle 16:9's left edge, a share of the width; 0 with no sides.
    pub x0: f32,
    /// 0 no sides, 1 out of focus, 2 black.
    pub side: i32,
    /// 1 when the sides may show (the renderer keeps its scale pass ready).
    pub possible: i32,
    /// 1 when the frame drew the game's 3D world, in the last presents (the output effects' `worldDrawn`): the scene
    /// mod's, whether or not the widescreen mod runs.
    pub world: i32,
}

impl GameWideSides {
    /// The widescreen mod's sides with the scene mod's `world` (drawn when unknown).
    #[must_use]
    pub fn of(s: sysmod_widescreen::Sides, world: Option<bool>) -> Self {
        let world = i32::from(world.unwrap_or(true));
        GameWideSides { x0: s.x0, side: s.side, possible: i32::from(s.possible), world }
    }
}

/// Each present (`host/rx_backend.c`'s `host_wide_sides`, on the presenting thread): the widescreen mod's tick, the
/// HUD's layout planned for the picture's shape, and the menu sides it gives the renderer in `*out`, with the scene
/// mod's world (the output effects' `worldDrawn`, the widescreen mod on or off).
///
/// # Safety
///
/// `out` is null or points at a `GameWideSides` this call may write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_wide_ui_tick(out: *mut GameWideSides) {
    let world = sysmod_scene::world_drawn();
    let sides = GameWideSides::of(sysmod_widescreen::present(wide_keep_forced(), world), world);
    // SAFETY: the caller's contract.
    if let Some(out) = unsafe { out.as_mut() } {
        *out = sides;
    }
}

/// The HUD toggle's key was pressed (`host/nn_hid.c`): the gameplay HUD hidden or shown again. Nothing while the
/// widescreen mod is off.
#[unsafe(no_mangle)]
pub extern "C" fn hos_gameplay_hud_toggle() {
    let _hidden = sysmod_widescreen::toggle_hud();
}

/// The game's code a host wrap calls on: `update(c)`.
pub type GameGuestUpdate = Option<unsafe extern "C" fn(c: *mut Ctx)>;

/// The builder's wrap around a HUD screen's update (`builder/crates/edits`' `hos_gameplay_hud_screen`, the lifted code
/// calls it with the update's context and the update): the minimap's placement and the hidden HUD set before the update
/// and put back after it, on this thread.
///
/// # Safety
///
/// `c` the context the lifted code passed, `update` the game's function it wraps: called with `c` once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_gameplay_hud_screen(c: *mut Ctx, update: GameGuestUpdate) {
    let Some(update) = update else { return };
    // SAFETY: the caller's contract: c is null or this call's context.
    let screen = unsafe { c.as_ref() }.map_or(0, |c| c.x[0]);
    let u = sysmod_widescreen::hud_update_begin(screen);
    // SAFETY: the caller's contract: the wrapped update, on its own context.
    unsafe { update(c) };
    sysmod_widescreen::hud_update_end(u);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pool_reads_the_shadows_mods_sizes() {
        // (16:9 and narrower 3072 (the game's), 21:9 about 4512, 32:9 5120, capped past it)
        for ((w, h), want) in [
            ((0, 0), 3072),
            ((2560, 1440), 3072),
            ((1920, 1200), 3072),
            ((3440, 1440), 4512),
            ((2560, 1080), 4496),
            ((5120, 2160), 4496),
            ((3840, 1080), 5120),
            ((5120, 1440), 5120),
            ((7680, 1440), 5120),
            ((7680, 2160), 5120),
        ] {
            assert_eq!(game_shadow_res_wide(w, h), want, "{w}x{h}");
        }
        let code = |t: Option<&std::ffi::CStr>| {
            // SAFETY: test: null or a literal.
            unsafe { game_shadow_res_switch(t.map_or(core::ptr::null(), std::ffi::CStr::as_ptr)) }
        };
        assert_eq!(code(None), 0);
        assert_eq!(code(Some(c"0")), -1, "off: the pool gives no room");
        assert_eq!(code(Some(c"off")), -1);
        assert_eq!(code(Some(c"4100")), 4104, "forced");
        assert_eq!(code(Some(c"8193")), 0, "not understood: the menu's");
    }

    #[test]
    fn a_mask_reads_as_strtoul_did() {
        assert_eq!(hex_prefix("1f"), 0x1f);
        assert_eq!(hex_prefix(" 0x1D"), 0x1d);
        assert_eq!(hex_prefix("3z"), 3);
        assert_eq!(hex_prefix(""), 0);
        assert_eq!(hex_prefix("zz"), 0);
        assert_eq!(hex_prefix("123456789"), u32::MAX);
    }

    #[test]
    fn a_16_9_screen_gives_no_picture() {
        let mut p = GameWidePicture { out_w: 7, ..GameWidePicture::default() };
        // SAFETY: test: a local.
        assert_eq!(unsafe { game_wide_picture(16.0 / 9.0, 2560, 1440, &raw mut p) }, 0);
        assert_eq!(p.out_w, 7, "nothing written");
    }

    #[test]
    fn a_wide_screen_fills_the_picture() {
        let mut p = GameWidePicture::default();
        // SAFETY: test: a local.
        assert_eq!(unsafe { game_wide_picture(21.0 / 9.0, 2560, 1440, &raw mut p) }, 1);
        assert_eq!(p.out_h, 1440, "the height kept");
        assert!(p.out_w > 2560);
        assert!(p.margin > 0.0 && p.squeeze < 1.0);
        sysmod_widescreen::set_picture(None);
    }

    /// An output effect's `when: world` / `noWorld` follows the scene mod while the widescreen mod is off.
    #[test]
    fn the_world_reaches_the_renderer_with_the_widescreen_mod_off() {
        let tick = || {
            let mut out = GameWideSides { x0: 1.0, side: 9, possible: 9, world: 9 };
            // SAFETY: test: a local.
            unsafe { hos_wide_ui_tick(&raw mut out) };
            out
        };
        sysmod_scene::note(Some(false));
        assert_eq!(tick(), GameWideSides { x0: 0.0, side: 0, possible: 0, world: 0 }, "a menu: no world, no sides");
        sysmod_scene::note(Some(true));
        assert_eq!(tick().world, 1);
        sysmod_scene::note(None);
        assert_eq!(tick().world, 1, "not watched: drawn");
    }

    #[test]
    fn while_the_mods_are_off_input_passes() {
        assert_eq!(hos_sprint_input(0x55, 1, 1, 0, 0, 0, 0), 0x55);
        assert_eq!(game_walk_read(1, 1), 0);
        let mut s = [0i32; 2];
        // SAFETY: test: two words.
        unsafe { game_walk_stick(1, 0, 0, s.as_mut_ptr()) };
        assert_eq!(s, [32767, 0]);
    }
}
