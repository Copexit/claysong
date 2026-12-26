//! The core's callbacks on the rendering sites (`render.sceneFormat`, `dynres.*`, `render.fixedScale*`): the scene
//! buffer's format for Native HDR, the dynamic resolution's fixed path, its frames counted and its scale, and the fixed
//! scale reaching the 3D. Each reads the renderer's state the host sets from the Insert menu's rows at each present
//! (`host_sys::render`, host/nn_vi.c) and does at its site what the old builder's text patch did there (this was
//! host/render_sites.c). [`crate::engine`] installs them.

use game_sites::SiteCx;
use guest::GuestCtx;
use host_sys::render as host;

use crate::layout::render as layout;

/// A mod asks for the scene buffer in RGBA16F, or no more (the hdr system mod, for its tone map's range): the host takes
/// it with Native HDR alone, and `render.sceneFormat` picks it from then on.
pub fn want_scene_rgba16f(on: bool) {
    host::want_scene_rgba16f(on);
}

/// `render.sceneFormat` (in place of `mov w9, #0x1a`): RGBA16F in place of R11G11B10F while a mod asks for it with
/// Native HDR.
pub fn on_scene_format(cx: &mut SiteCx<'_, '_>) -> i32 {
    scene_format(cx.guest(), host::scene_rgba16f());
    0
}

fn scene_format(g: &mut GuestCtx<'_>, rgba16f: bool) {
    g.set_x(layout::PICKED_REG, if rgba16f { layout::SCENE_RGBA16F } else { layout::SCENE_R11G11B10F });
}

/// `dynres.fixedPath` (a branch before `tbz w8, #0` to the fixed path): taken while the host holds the fixed path.
pub fn on_fixed_path(_cx: &mut SiteCx<'_, '_>) -> i32 {
    fixed_path(host::fixed_resolution())
}

/// The branch's answer: non-zero takes the fixed path.
fn fixed_path(fixed: bool) -> i32 {
    i32::from(fixed)
}

/// `dynres.dynamicFrame` (before the instruction after the test, reached only from it): a frame of the dynamic path.
pub fn on_dynamic_frame(_cx: &mut SiteCx<'_, '_>) -> i32 {
    host::count_dynamic_frame();
    0
}

/// `dynres.fixedScale` (in place of `mov w9, #0x3f800000`): w9 the fixed path's scale, 1.0 as shipped.
pub fn on_fixed_scale(cx: &mut SiteCx<'_, '_>) -> i32 {
    fixed_scale(cx.guest(), host::fixed_scale_bits());
    0
}

fn fixed_scale(g: &mut GuestCtx<'_>, bits: u32) {
    g.set_x(layout::PICKED_REG, u64::from(bits));
}

/// `render.fixedScaleApply` (before the update of +0xe2c): on the fixed path, a recompute asked for (w8 bit 3) while
/// the 3D's scale is not the chosen one; a recompute every frame remade the render targets.
pub fn on_fixed_scale_apply(cx: &mut SiteCx<'_, '_>) -> i32 {
    if host::fixed_resolution() {
        fixed_scale_apply(cx.guest(), f32::from_bits(host::fixed_scale_bits()));
    }
    0
}

fn fixed_scale_apply(g: &mut GuestCtx<'_>, want: f32) {
    let object = g.x(layout::RES_OBJECT_REG);
    let (Some(now), Some(base), Some(factor)) =
        (layout::SCALE_NOW.read(object), layout::SCALE_BASE.read(object), layout::SCALE_FACTOR.read(object))
    else {
        return;
    };
    if needs_recompute(now, want, base, factor) {
        g.set_x(layout::RES_FLAGS_REG, g.x(layout::RES_FLAGS_REG) | layout::RECOMPUTE);
    }
}

/// Whether the 3D's scale `now` is not the one `want` makes (`want * factor / base`, or `want` itself for a `base` of
/// 0), by more than 1e-4. f32 throughout, in the C's order; a NaN never asks.
fn needs_recompute(now: f32, want: f32, base: f32, factor: f32) -> bool {
    let chosen = if base != 0.0 { want * factor / base } else { want };
    let d = now - chosen;
    d > 1e-4 || d < -1e-4
}

/// `render.fixedScaleFlags` (after `ldr x8, [x20, #0xe20]`): the object for the host; on the fixed path the flags'
/// bits 3 and 4 (a hardcoded 0.75 and 0.5) not looked at.
pub fn on_fixed_scale_flags(cx: &mut SiteCx<'_, '_>) -> i32 {
    fixed_scale_flags(cx.guest(), host::fixed_resolution());
    0
}

fn fixed_scale_flags(g: &mut GuestCtx<'_>, fixed: bool) {
    host::publish_res_module(g.x(layout::RES_OBJECT_REG));
    if fixed {
        g.set_x(layout::RES_FLAGS_REG, g.x(layout::RES_FLAGS_REG) & !layout::HARDCODED_SCALES);
    }
}

/// The core's callbacks here, by site.
pub(crate) const ENGINE_CALLBACKS: &[(&str, game_sites::SiteFn)] = &[
    ("render.sceneFormat", on_scene_format),
    ("dynres.fixedPath", on_fixed_path),
    ("dynres.dynamicFrame", on_dynamic_frame),
    ("dynres.fixedScale", on_fixed_scale),
    ("render.fixedScaleApply", on_fixed_scale_apply),
    ("render.fixedScaleFlags", on_fixed_scale_flags),
];

#[cfg(test)]
mod tests;
