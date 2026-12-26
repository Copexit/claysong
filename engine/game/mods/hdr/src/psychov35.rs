// SPDX-License-Identifier: MIT
//! PsychoV35, the scene tone mapper of RenoDX's monarch-oot-oz mod (github.com/clshortfuse/renodx,
//! src/games/monarch-oot-oz/scene_tonemap.slangi and src/shaders/tonemap/psychov/test35.hlsl; Copyright (c) 2025 Carlos
//! Lopez Jr., MIT: LICENSE-renodx.md beside this crate), at the mod's defaults: midgray matched to the game's, the game's
//! tone slope, hue clip emulation at 50%, the grading sliders neutral, BT.2020 target with the exact fit.
//!
//! [`scene_tone_map`] is written once over [`Ops`]: [`curve`] runs it over a [`CurveBuilder`] for the curve patch the
//! renderer emits in the game's scene mapping programs, and the tests run it on floats against RenoDX's own path.
//!
//! With both anchors grey (0.18 and the game's own exposure of it, times white), the cones' anchor power is one number
//! and the response, at a compression of 1, a logistic of the log of each cone's ratio: the HLSL's log-domain
//! evaluation of it, with the same result.

#![allow(clippy::excessive_precision)] // (the constants as the derivation gives them, to the digit: each the f32 nearest it)

use api::services::curve::{self, CurveBuilder, CurveOp};

/// (ACES(0.18) / 0.18, the game's Narkowicz fit: the vanilla midgray's exposure)
pub const REFERENCE_EXPOSURE: f32 = 1.4827717799416489;
/// (x V'(x) / V(x) at V''(x) = 0, x = 0.120305925: the game's tone slope)
pub const CONE_EXPONENT: f32 = 1.3355037565264822;
/// Hue clip emulation's share.
pub const HUE_CLIP: f32 = 0.5;
/// The anchor power's limits (the output midgray above 95% of the peak has no room left for highlights).
pub const MIN_ANCHOR: f32 = 1e-6;
/// Its upper limit.
pub const MAX_ANCHOR: f32 = 0.95;

/// BT.709 to the cones over the input anchor (0.18 times the D65 white's cones): each cone's ratio to its anchor.
pub const TO_RATIO: [[f32; 3]; 3] =
    [[1.51324785, 3.64325256, 0.39905514], [0.55073221, 4.31962362, 0.68519973], [0.14901612, 0.51444296, 4.89209648]];
/// Normalized cones (times the D65 white's) to BT.2020, the fit's target.
pub const TO_BT2020: [[f32; 3]; 3] = [
    [3.09283412, -2.19752558, 0.10469146],
    [-0.24194003, 1.40626676, -0.16432673],
    [-0.05344957, 0.03725273, 1.01619683],
];
/// And to BT.709, the output.
pub const TO_BT709: [[f32; 3]; 3] = [
    [5.28169094, -4.47806552, 0.19637458],
    [-0.65886152, 1.86655129, -0.20768976],
    [-0.09159885, -0.05987826, 1.15147711],
];
/// BT.709's luminance (its XYZ matrix's Y row).
pub const LUMINANCE: [f32; 3] = [0.2126390059, 0.7151686788, 0.0721923154];

/// The game's Narkowicz fit, `x (2.51 x + 0.03) / (x (2.43 x + 0.59) + 0.14)`: its five constants, which each scene
/// mapping program holds (the first two its multiply-add, which the patch finds).
pub const FIT: [f32; 5] = [2.51, 0.03, 2.43, 0.59, 0.14];
/// The weights of the luminance the game's scene mapping programs take of the fit's channels (for their own HDR
/// expansion), which tell the channels apart: red, green, blue.
pub const CHANNEL_WEIGHTS: [f32; 3] = [0.2989, 0.5866, 0.1144];

/// The operations [`scene_tone_map`] is written over: a float `F`, a bool `B`.
pub trait Ops {
    /// A float.
    type F: Copy;
    /// A bool.
    type B: Copy;
    /// A constant.
    fn imm(&mut self, x: f32) -> Self::F;
    /// a + b.
    fn add(&mut self, a: Self::F, b: Self::F) -> Self::F;
    /// a - b.
    fn sub(&mut self, a: Self::F, b: Self::F) -> Self::F;
    /// a * b.
    fn mul(&mut self, a: Self::F, b: Self::F) -> Self::F;
    /// a * b + c.
    fn fma(&mut self, a: Self::F, b: Self::F, c: Self::F) -> Self::F;
    /// a / b (a times b's reciprocal, as the renderer emits it).
    fn div(&mut self, a: Self::F, b: Self::F) -> Self::F;
    /// -a.
    fn neg(&mut self, a: Self::F) -> Self::F;
    /// |a|.
    fn abs(&mut self, a: Self::F) -> Self::F;
    /// The smaller.
    fn min(&mut self, a: Self::F, b: Self::F) -> Self::F;
    /// The larger.
    fn max(&mut self, a: Self::F, b: Self::F) -> Self::F;
    /// The square root.
    fn sqrt(&mut self, a: Self::F) -> Self::F;
    /// log2.
    fn log2(&mut self, a: Self::F) -> Self::F;
    /// exp2.
    fn exp2(&mut self, a: Self::F) -> Self::F;
    /// c ? a : b.
    fn select(&mut self, c: Self::B, a: Self::F, b: Self::F) -> Self::F;
    /// a > b.
    fn gt(&mut self, a: Self::F, b: Self::F) -> Self::B;
    /// a < b.
    fn lt(&mut self, a: Self::F, b: Self::F) -> Self::B;
    /// a == b.
    fn eq(&mut self, a: Self::F, b: Self::F) -> Self::B;
    /// a && b.
    fn and(&mut self, a: Self::B, b: Self::B) -> Self::B;
}

impl Ops for CurveBuilder {
    type F = curve::F;
    type B = curve::B;
    fn imm(&mut self, x: f32) -> curve::F {
        CurveBuilder::imm(self, x)
    }
    fn add(&mut self, a: curve::F, b: curve::F) -> curve::F {
        CurveBuilder::add(self, a, b)
    }
    fn sub(&mut self, a: curve::F, b: curve::F) -> curve::F {
        CurveBuilder::sub(self, a, b)
    }
    fn mul(&mut self, a: curve::F, b: curve::F) -> curve::F {
        CurveBuilder::mul(self, a, b)
    }
    fn fma(&mut self, a: curve::F, b: curve::F, c: curve::F) -> curve::F {
        CurveBuilder::fma(self, a, b, c)
    }
    fn div(&mut self, a: curve::F, b: curve::F) -> curve::F {
        CurveBuilder::div(self, a, b)
    }
    fn neg(&mut self, a: curve::F) -> curve::F {
        CurveBuilder::neg(self, a)
    }
    fn abs(&mut self, a: curve::F) -> curve::F {
        CurveBuilder::abs(self, a)
    }
    fn min(&mut self, a: curve::F, b: curve::F) -> curve::F {
        CurveBuilder::min(self, a, b)
    }
    fn max(&mut self, a: curve::F, b: curve::F) -> curve::F {
        CurveBuilder::max(self, a, b)
    }
    fn sqrt(&mut self, a: curve::F) -> curve::F {
        CurveBuilder::sqrt(self, a)
    }
    fn log2(&mut self, a: curve::F) -> curve::F {
        CurveBuilder::log2(self, a)
    }
    fn exp2(&mut self, a: curve::F) -> curve::F {
        CurveBuilder::exp2(self, a)
    }
    fn select(&mut self, c: curve::B, a: curve::F, b: curve::F) -> curve::F {
        CurveBuilder::select(self, c, a, b)
    }
    fn gt(&mut self, a: curve::F, b: curve::F) -> curve::B {
        CurveBuilder::gt(self, a, b)
    }
    fn lt(&mut self, a: curve::F, b: curve::F) -> curve::B {
        CurveBuilder::lt(self, a, b)
    }
    fn eq(&mut self, a: curve::F, b: curve::F) -> curve::B {
        CurveBuilder::eq(self, a, b)
    }
    fn and(&mut self, a: curve::B, b: curve::B) -> curve::B {
        CurveBuilder::and(self, a, b)
    }
}

/// PsychoV35 of `scene` (before the exposure), the game's exposure `gain` and its `peak`, over `o`.
pub fn scene_tone_map<O: Ops>(o: &mut O, scene: [O::F; 3], gain: O::F, peak: O::F) -> [O::F; 3] {
    let zero = o.imm(0.0);
    let one = o.imm(1.0);
    let min3 = |o: &mut O, v: [O::F; 3]| {
        let m = o.min(v[0], v[1]);
        o.min(m, v[2])
    };
    let max3 = |o: &mut O, v: [O::F; 3]| {
        let m = o.max(v[0], v[1]);
        o.max(m, v[2])
    };
    let mean3 = |o: &mut O, v: [O::F; 3]| {
        let s = o.add(v[0], v[1]);
        let s = o.add(s, v[2]);
        let third = o.imm(1.0 / 3.0);
        o.mul(s, third)
    };
    let dot3 = |o: &mut O, a: [O::F; 3], b: [O::F; 3]| {
        let p = o.mul(a[0], b[0]);
        let p = o.fma(a[1], b[1], p);
        o.fma(a[2], b[2], p)
    };
    let mat = |o: &mut O, m: &[[f32; 3]; 3], v: [O::F; 3]| {
        let mut r = v;
        for (i, row) in m.iter().enumerate() {
            let c0 = o.imm(row[0]);
            let c1 = o.imm(row[1]);
            let c2 = o.imm(row[2]);
            let p = o.mul(c0, v[0]);
            let p = o.fma(c1, v[1], p);
            r[i] = o.fma(c2, v[2], p);
        }
        r
    };

    // Hue clip emulation: the game's fit bends hues as it clips them; keep half of that bend, at the input's luminance
    let mut u = scene;
    let mut magnitude = scene;
    let mut fit = scene;
    for i in 0..3 {
        magnitude[i] = o.abs(u[i]);
        let m = magnitude[i];
        let [a, b, c, d, e] = FIT.map(|f| o.imm(f));
        let top = o.fma(m, a, b);
        let top = o.mul(m, top);
        let bottom = o.fma(m, c, d);
        let bottom = o.fma(m, bottom, e);
        let q = o.div(top, bottom);
        let q = o.min(one, q);
        fit[i] = o.max(zero, q);
    }
    let fit_min = min3(o, fit);
    let fit_max = max3(o, fit);
    let fit_range = o.sub(fit_max, fit_min);
    let neutral = o.eq(fit_range, zero);
    let span = o.select(neutral, one, fit_range);
    let low = min3(o, magnitude);
    let high = max3(o, magnitude);
    let wide = o.sub(high, low);
    let mut bent = scene;
    for i in 0..3 {
        let d = o.sub(fit[i], fit_min);
        let d = o.div(d, span);
        let mut moved = o.fma(d, wide, low);
        let negative = o.lt(u[i], zero);
        let flipped = o.neg(moved);
        moved = o.select(negative, flipped, moved);
        moved = o.select(neutral, u[i], moved);
        let delta = o.sub(moved, u[i]);
        let clip = o.imm(HUE_CLIP);
        bent[i] = o.fma(delta, clip, u[i]);
    }
    let weights = LUMINANCE.map(|w| o.imm(w));
    let y = dot3(o, weights, u);
    let bent_y = dot3(o, weights, bent);
    let y_pos = o.gt(y, zero);
    let bent_pos = o.gt(bent_y, zero);
    let keeps = o.and(y_pos, bent_pos);
    let to_y = o.div(y, bent_y);
    for i in 0..3 {
        let scaled = o.mul(bent[i], to_y);
        u[i] = o.select(keeps, scaled, u[i]);
    }

    // The cones' response around the anchors: in at 0.18, out at the game's exposure of 0.18 (midgray as the game has it)
    let mid = o.imm(0.18 * REFERENCE_EXPOSURE);
    let anchor = o.mul(gain, mid);
    let anchor = o.div(anchor, peak);
    let hi = o.imm(MAX_ANCHOR);
    let anchor = o.min(hi, anchor);
    let lo = o.imm(MIN_ANCHOR);
    let anchor = o.max(lo, anchor);
    let rest = o.sub(one, anchor);
    let cone = o.imm(CONE_EXPONENT);
    let exponent = o.div(cone, rest);
    let ratio_anchor = o.div(anchor, rest);
    let offset = o.log2(ratio_anchor);
    let mut ratio = mat(o, &TO_RATIO, u);
    let mut response = ratio;
    let mut deficit = ratio;
    for i in 0..3 {
        ratio[i] = o.max(ratio[i], zero);
        let l = o.log2(ratio[i]);
        let latent = o.fma(exponent, l, offset); // (-inf at a zero cone: response 0, deficit 1)
        let nl = o.neg(latent);
        let e = o.exp2(nl);
        let d = o.add(one, e);
        response[i] = o.div(one, d);
        let e = o.exp2(latent);
        let d = o.add(one, e);
        deficit[i] = o.div(one, d);
    }
    let response_mean = mean3(o, response);
    let deficit_mean = mean3(o, deficit);
    let half = o.imm(0.5);
    let bright = o.gt(response_mean, half);
    let mut residual = response;
    for i in 0..3 {
        let a = o.sub(deficit_mean, deficit[i]);
        let b = o.sub(response[i], response_mean);
        residual[i] = o.select(bright, a, b);
    }
    let rr = dot3(o, residual, residual);
    let radius = o.sqrt(rr);
    let has_radius = o.gt(radius, zero);
    let mut direction = residual;
    for i in 0..3 {
        let d = o.div(residual[i], radius);
        direction[i] = o.select(has_radius, d, zero);
    }
    // (the Mean-A2 midpoint: halfway between the source's direction and the response's)
    let ratio_mean = mean3(o, ratio);
    let mut source = ratio;
    for i in 0..3 {
        source[i] = o.sub(ratio[i], ratio_mean);
    }
    let ss = dot3(o, source, source);
    let source_radius = o.sqrt(ss);
    let mut middle = source;
    for i in 0..3 {
        let s = o.div(source[i], source_radius);
        middle[i] = o.add(s, direction[i]);
    }
    let mm = dot3(o, middle, middle);
    let middle_length = o.sqrt(mm);
    let a = o.gt(source_radius, zero);
    let b = o.and(a, has_radius);
    let c = o.gt(middle_length, zero);
    let midpoint = o.and(b, c);
    for i in 0..3 {
        let d = o.div(middle[i], middle_length);
        direction[i] = o.select(midpoint, d, direction[i]);
    }

    // The exact fit into BT.2020 under the peak: the residual scaled down to the nearest face
    let level = o.mul(peak, response_mean);
    let headroom = o.mul(peak, deficit_mean);
    let length = o.mul(peak, radius);
    let mut offset_lms = direction;
    for i in 0..3 {
        offset_lms[i] = o.mul(length, direction[i]);
    }
    let target = mat(o, &TO_BT2020, offset_lms);
    let mut scale = one;
    for t in target {
        let up = o.div(headroom, t);
        let nt = o.neg(t);
        let down = o.div(level, nt);
        let positive = o.gt(t, zero);
        let negative = o.lt(t, zero);
        let inner = o.select(negative, down, one);
        let pick = o.select(positive, up, inner);
        scale = o.min(scale, pick);
    }
    for v in &mut offset_lms {
        *v = o.mul(*v, scale);
    }
    let out709 = mat(o, &TO_BT709, offset_lms);
    let mut out = out709;
    for i in 0..3 {
        let v = o.add(level, out709[i]);
        out[i] = o.max(v, zero); // (the scene buffer's later passes take no negative)
    }
    out
}

/// PsychoV35 as a curve patch's operations.
#[must_use]
pub fn curve() -> Vec<CurveOp> {
    let mut b = CurveBuilder::new();
    let (scene, gain, peak) = b.inputs();
    let out = scene_tone_map(&mut b, scene, gain, peak);
    b.finish(out)
}

/// The curve patch: the game's scene mapping programs, found by their fit's constants and channels, PsychoV35 in
/// place of their fit.
#[must_use]
pub fn patch() -> api::services::gfx_programs::CurvePatch {
    api::services::gfx_programs::CurvePatch { find: FIT.to_vec(), weights: CHANNEL_WEIGHTS, ops: curve() }
}
