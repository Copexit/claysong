//! The rendering sites' callbacks against what host/render_sites.c did (the old builder's text patch before it), game-free:
//! the C's bodies are written out here as the oracle, and each callback runs over the same registers, guest memory and
//! host state as it, for every setting the fixtures of tests/test_scene_format.py, test_dynres_sites.py and
//! test_fixed_scale_sites.py ran.

use guest::GuestCtx;
use host_sys::fake;

use super::*;

/// The registers every case starts from (as the C fixtures had them: a spread of values, none of them 0).
fn regs() -> guest::Ctx {
    let mut raw = guest::Ctx::zeroed();
    for (r, x) in raw.x.iter_mut().enumerate().take(31) {
        *x = 0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(r as u64 + 1);
    }
    raw
}

fn bits(f: f32) -> u32 {
    f.to_bits()
}

#[test]
fn the_scene_format_is_rgba16f_while_native_hdr_asks_for_it() {
    for rgba16f in [false, true] {
        let mut raw = regs();
        let mut want = raw.x;
        // (C: c->x[9] = hos_scene_rgba16f ? 0x2cULL : 0x1aULL;)
        want[9] = if rgba16f { 0x2c } else { 0x1a };
        scene_format(&mut GuestCtx::new(&mut raw), rgba16f);
        assert_eq!(raw.x, want, "rgba16f {rgba16f}: only w9 set, to the format");
    }
}

/// The C's path and frames for one hit of the test (`dynres.fixedPath` before the `tbz w8, #0`, then
/// `dynres.dynamicFrame` on the dynamic path): `(fixed path taken, dynamic frames counted)`.
fn dynres_test(fixed: bool, w8: u64) -> (bool, i32) {
    fake::with_render(|r| r.dynamic_frames = 0);
    // (the branch hook takes the branch on a non-zero answer, else the tbz decides)
    let taken = fixed_path(fixed) != 0 || w8 & 1 == 0;
    if !taken {
        host_sys::render::count_dynamic_frame();
    }
    (taken, fake::render().dynamic_frames)
}

#[test]
fn the_fixed_path_is_taken_whenever_the_host_holds_it() {
    fake::reset();
    for fixed in [false, true] {
        for w8 in 0..4u64 {
            // (C, the text patch: if (hos_fixed_resolution || !(w8 & 1)) goto fixed; hos_dynres_runs++;)
            let taken = fixed || w8 & 1 == 0;
            assert_eq!(dynres_test(fixed, w8), (taken, i32::from(!taken)), "fixed {fixed}, w8 {w8}");
        }
    }
}

#[test]
fn the_fixed_scale_is_the_hosts_zero_extended() {
    for scale in [0x3f80_0000_u32, 0x3f40_0000, 0x4000_0000, 0xbf80_0000] {
        let mut raw = regs();
        raw.x[9] = 0x12_3456_7890;
        let mut want = raw.x;
        // (C: c->x[9] = hos_fixed_scale_bits; c->x[9] &= 0xFFFFFFFFULL;)
        want[9] = u64::from(scale);
        fixed_scale(&mut GuestCtx::new(&mut raw), scale);
        assert_eq!(raw.x, want);
    }
}

const OBJECT: u64 = 0x8100_0000;

/// host/render_sites.c's hos_site_fixed_scale_apply and hos_site_fixed_scale_flags, over the same guest fields.
fn c_apply(x8: u64, fixed: bool, scale: u32, e5c: f32, e50: f32, e58: f32) -> u64 {
    let mut x8 = x8;
    if fixed {
        let (now, want) = (e5c, f32::from_bits(scale));
        let d = now - (if e50 != 0.0 { want * e58 / e50 } else { want });
        if d > 1e-4 || d < -1e-4 {
            x8 |= 8;
        }
    }
    x8
}

fn c_flags(x8: u64, fixed: bool) -> u64 {
    if fixed { x8 & !0x18 } else { x8 }
}

#[test]
fn the_fixed_scale_reaches_the_3d_as_the_c_had_it() {
    fake::reset();
    fake::map(OBJECT, 0x1000);
    let scales = [1.0f32, 0.75, 0.5];
    let e5cs = [1.0f32, 0.75, 0.5625, 0.3, f32::NAN];
    let e50s = [1.0f32, 0.0, 2.0];
    let mut asked = 0;
    for fixed in [false, true] {
        for &scale in &scales {
            for &e5c in &e5cs {
                for &e50 in &e50s {
                    for flags in (0..32u64).step_by(3) {
                        fake::write(OBJECT + 0xe5c, &bits(e5c).to_le_bytes());
                        fake::write(OBJECT + 0xe50, &bits(e50).to_le_bytes());
                        fake::write(OBJECT + 0xe58, &bits(0.75).to_le_bytes());
                        let mut raw = regs();
                        raw.x[20] = OBJECT;
                        raw.x[8] = flags & 8;
                        let mut want = raw.x;
                        want[8] = c_apply(raw.x[8], fixed, bits(scale), e5c, e50, 0.75);
                        let mut g = GuestCtx::new(&mut raw);
                        if fixed {
                            fixed_scale_apply(&mut g, scale);
                        }
                        assert_eq!(raw.x, want, "apply: fixed {fixed}, scale {scale}, +0xe5c {e5c}, +0xe50 {e50}");
                        asked += usize::from(want[8] & 8 != 0 && flags & 8 == 0);

                        let mut raw = regs();
                        raw.x[20] = OBJECT;
                        raw.x[8] = flags;
                        let mut want = raw.x;
                        want[8] = c_flags(flags, fixed);
                        fake::with_render(|r| r.res_module = 1);
                        fixed_scale_flags(&mut GuestCtx::new(&mut raw), fixed);
                        assert_eq!(raw.x, want, "flags: fixed {fixed}, flags {flags:#x}");
                        assert_eq!(fake::render().res_module, OBJECT, "the object for the host");
                    }
                }
            }
        }
    }
    assert!(asked > 0, "some case asks for the recompute");
}

#[test]
fn the_recompute_follows_the_chosen_scale() {
    // (0.75 * 0.75 / 1.0 = 0.5625: the scale held; 0.3 is not; a base of 0 compares to the scale itself; NaN never asks)
    assert!(!needs_recompute(0.5625, 0.75, 1.0, 0.75));
    assert!(needs_recompute(0.3, 0.75, 1.0, 0.75));
    assert!(!needs_recompute(0.75, 0.75, 0.0, 0.75));
    assert!(!needs_recompute(f32::NAN, 0.75, 1.0, 0.75));
}

#[test]
fn an_unreadable_object_asks_for_nothing() {
    fake::reset();
    let mut raw = regs();
    raw.x[20] = 0;
    let want = raw.x;
    fixed_scale_apply(&mut GuestCtx::new(&mut raw), 0.5);
    assert_eq!(raw.x, want);
}

#[test]
fn each_callback_is_on_its_row_with_the_registers_it_reads() {
    use game_sites::{Form, SiteId};
    let rows: [(&str, Form, &str); 6] = [
        ("render.sceneFormat", Form::Replace, "w9:u32:format"),
        ("dynres.fixedPath", Form::Branch, "w8:u32:flags"),
        ("dynres.dynamicFrame", Form::Before, ""),
        ("dynres.fixedScale", Form::Replace, "w9:u32:scaleBits"),
        ("render.fixedScaleApply", Form::Before, "x20:ptr:object w8:u32:recompute"),
        ("render.fixedScaleFlags", Form::After, "x20:ptr:object x8:u64:flags"),
    ];
    for (name, form, args) in rows {
        assert!(ENGINE_CALLBACKS.iter().any(|&(s, _)| s == name), "{name} has no callback here");
        let f = SiteId::by_name(name).and_then(SiteId::form).unwrap_or_else(|| panic!("{name} is not in the tables"));
        assert_eq!((f.form, f.args), (form, args), "{name}'s row");
    }
}
