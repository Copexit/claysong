// SPDX-License-Identifier: MIT
//! The reference PsychoV35 is held to: RenoDX's path, as written in scene_tonemap.slangi and psychov/test35.hlsl
//! (github.com/clshortfuse/renodx, MIT; Copyright (c) 2025 Carlos Lopez Jr.: LICENSE-renodx.md), ported line by line in
//! f64: the log-domain response, the residual's normalization before its length, the source and target matrices from
//! their XYZ definitions. [`super::psychov35`] has the reduced form (one anchor power, the logistic) and its matrices
//! baked; both are checked here, the curve as the renderer runs it (`api::services::curve::evaluate`).

#![allow(clippy::excessive_precision, clippy::many_single_char_names)] // (the definitions' digits; the HLSL's names)

use api::services::curve;

use super::psychov35;

type V = [f64; 3];
type M = [[f64; 3]; 3];

fn mul(m: &M, v: V) -> V {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}
fn matmul(a: &M, b: &M) -> M {
    [0, 1, 2].map(|i| [0, 1, 2].map(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(v: V) -> f64 {
    dot(v, v).sqrt()
}
fn mean(v: V) -> f64 {
    v[0] + ((v[1] - v[0]) + (v[2] - v[0])) / 3.0
}

const BT709_TO_XYZ: M = [
    [0.4123907993, 0.3575843394, 0.1804807884],
    [0.2126390059, 0.7151686788, 0.0721923154],
    [0.0193308187, 0.1191947798, 0.9505321522],
];
const XYZ_TO_BT709: M = [
    [3.2409699419, -1.5373831776, -0.4986107603],
    [-0.9692436363, 1.8759675015, 0.0415550574],
    [0.0556300797, -0.2039769589, 1.0569715142],
];
const XYZ_TO_BT2020: M = [
    [1.7166511880, -0.3556707838, -0.2533662814],
    [-0.6666843518, 1.6164812366, 0.0157685458],
    [0.0176398574, -0.0427706133, 0.9421031212],
];
const XYZ_TO_LMS: M = [
    [0.2670502842655792, 0.8471990148492798, -0.03470416612462053],
    [-0.38706882411220156, 1.165429935890458, 0.10302286696614202],
    [0.026727793989083093, -0.02729131667566509, 0.5333267257603284],
];

struct Spaces {
    bt709_to_lms: M,
    lms_to_bt709: M,
    lms_to_bt2020: M,
    white: V,
}

fn spaces() -> Spaces {
    let r = XYZ_TO_LMS;
    let det = dot(r[0], cross(r[1], r[2]));
    let cols = [cross(r[1], r[2]), cross(r[2], r[0]), cross(r[0], r[1])];
    let lms_to_xyz: M = [0, 1, 2].map(|i| [0, 1, 2].map(|j| cols[j][i] / det));
    let bt709_to_lms = matmul(&XYZ_TO_LMS, &BT709_TO_XYZ);
    Spaces {
        bt709_to_lms,
        lms_to_bt709: matmul(&XYZ_TO_BT709, &lms_to_xyz),
        lms_to_bt2020: matmul(&XYZ_TO_BT2020, &lms_to_xyz),
        white: mul(&bt709_to_lms, [1.0; 3]),
    }
}

fn response_logs(log_q: f64, k: f64, n: f64, h: f64) -> (f64, f64) {
    let latent = k.ln() - (-k).ln_1p() + n * log_q;
    let correction = (-latent.abs()).exp().ln_1p();
    let log_u = (latent.min(0.0) - correction) / h;
    let log_tail = -latent.max(0.0) - correction;
    if latent > 20.0 {
        return (log_u, log_tail - h.ln());
    }
    let d = if log_u.abs() < 0.01 {
        -log_u * (1.0 + log_u * (0.5 + log_u * (1.0 / 6.0 + log_u / 24.0)))
    } else {
        1.0 - log_u.exp()
    };
    (log_u, d.ln())
}

/// test35.hlsl's psychotm_test35 as monarch-oot-oz calls it: exposure, highlights, shadows, contrast and purity 1, BT.2020
/// target, gamut compression 1, compression 1, no conditioning, exact fit.
fn psychotm_test35(s: &Spaces, x: V, peak: f64, cone: f64, a_in: f64, a_out: f64) -> V {
    let lms = mul(&s.bt709_to_lms, x);
    let anchor_in = mul(&s.bt709_to_lms, [a_in; 3]);
    let anchor_out = mul(&s.bt709_to_lms, [a_out; 3]);
    let sr: V = [0, 1, 2].map(|i| lms[i] / anchor_in[i]);
    let k: V = [0, 1, 2].map(|i| anchor_out[i] / (s.white[i] * peak));
    let n: V = [0, 1, 2].map(|i| cone / (1.0 - k[i]));
    if sr.iter().all(|&v| v == 0.0) {
        return [0.0; 3];
    }
    let drive = sr.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    let r: V = sr.map(|v| v / drive);
    let stops = drive.log2();
    let (mut resp, mut defi) = ([0.0; 3], [0.0; 3]);
    for i in 0..3 {
        if r[i] == 0.0 {
            (resp[i], defi[i]) = (0.0, 1.0);
        } else {
            let (lu, ld) = response_logs(r[i].ln() + stops * 2f64.ln(), k[i], n[i], 1.0);
            (resp[i], defi[i]) = (lu.exp(), ld.exp());
        }
    }
    let rm = mean(resp);
    let rres: V = if rm > 0.5 { defi.map(|d| mean(defi) - d) } else { resp.map(|v| v - rm) };
    let scale = rres.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    let sres: V = if scale > 0.0 { rres.map(|v| v / scale) } else { [0.0; 3] };
    let srad = norm(sres);
    let radius = scale * srad;
    let mut direction: V = if srad > 0.0 { sres.map(|v| v / srad) } else { [0.0; 3] };
    let source: V = r.map(|v| v - mean(r));
    let source_radius = norm(source);
    if source_radius > 0.0 && radius > 0.0 {
        let middle: V = [0, 1, 2].map(|i| source[i] / source_radius + direction[i]);
        if norm(middle) > 0.0 {
            direction = middle.map(|v| v / norm(middle));
        }
    }
    let (level, headroom) = (peak * rm, peak * mean(defi));
    let residual: V = direction.map(|d| peak * radius * d);
    if residual.iter().all(|&v| v == 0.0) {
        return [level; 3];
    }
    let target = |n: V, to: &M| mul(to, [0, 1, 2].map(|i| n[i] * s.white[i]));
    let td = target(residual, &s.lms_to_bt2020);
    let mut sc = 1.0f64;
    for c in td {
        if c > 0.0 {
            sc = sc.min(headroom / c);
        } else if c < 0.0 {
            sc = sc.min(level / -c);
        }
    }
    let out = target(residual.map(|v| v * sc), &s.lms_to_bt709);
    out.map(|v| level + v)
}

fn aces(m: f64) -> f64 {
    (m * (2.51 * m + 0.03) / (m * (2.43 * m + 0.59) + 0.14)).clamp(0.0, 1.0)
}

/// scene_tonemap.slangi's ApplySceneToneMap at the defaults: hue clip 50%, vanilla midgray and slope, exposure 1, white
/// and graphics white the same; the scene pass's clamp at 0 after it.
fn scene_tonemap(s: &Spaces, scene: V, gain: f64, peak: f64) -> V {
    let mut u = scene;
    let m = u.map(f64::abs);
    let r = m.map(aces);
    let lo = r.iter().copied().fold(f64::INFINITY, f64::min);
    let rng = r.iter().copied().fold(f64::NEG_INFINITY, f64::max) - lo;
    let neutral = rng == 0.0;
    let (mmin, mmax) =
        (m.iter().copied().fold(f64::INFINITY, f64::min), m.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    let mut t: V = [0, 1, 2].map(|i| mmin + (r[i] - lo) / if neutral { 1.0 } else { rng } * (mmax - mmin));
    t = [0, 1, 2].map(|i| t[i].copysign(u[i]));
    if neutral {
        t = u;
    }
    let bent: V = [0, 1, 2].map(|i| u[i] + (t[i] - u[i]) * 0.5);
    let w = [0.2126390059, 0.7151686788, 0.0721923154];
    let (y, yb) = (dot(w, u), dot(w, bent));
    if y > 0.0 && yb > 0.0 {
        u = bent.map(|v| v * (y / yb));
    }
    let a_out = 0.18 * gain * aces(0.18) / 0.18;
    psychotm_test35(s, u, peak, 1.3355037565264822, 0.18, a_out).map(|v| v.max(0.0))
}

/// The baked matrices are the ones the definitions give.
#[test]
fn the_constants_are_the_definitions() {
    let s = spaces();
    let to_ratio: M = [0, 1, 2].map(|i| [0, 1, 2].map(|j| s.bt709_to_lms[i][j] / (0.18 * s.white[i])));
    let to_2020: M = [0, 1, 2].map(|i| [0, 1, 2].map(|j| s.lms_to_bt2020[i][j] * s.white[j]));
    let to_709: M = [0, 1, 2].map(|i| [0, 1, 2].map(|j| s.lms_to_bt709[i][j] * s.white[j]));
    for (name, got, want) in [
        ("TO_RATIO", psychov35::TO_RATIO, to_ratio),
        ("TO_BT2020", psychov35::TO_BT2020, to_2020),
        ("TO_BT709", psychov35::TO_BT709, to_709),
    ] {
        for i in 0..3 {
            for j in 0..3 {
                let (g, w) = (f64::from(got[i][j]), want[i][j]);
                assert!((g - w).abs() <= 1e-7 * w.abs().max(1.0), "{name}[{i}][{j}]: {g}, the definitions give {w}");
            }
        }
    }
    assert_eq!(psychov35::LUMINANCE.map(f64::from), BT709_TO_XYZ[1].map(|v| f64::from(v as f32)));
    assert_eq!(psychov35::FIT, [2.51, 0.03, 2.43, 0.59, 0.14]);
}

/// The curve, run as the renderer runs it, gives RenoDX's path, and midgray stays the game's.
#[test]
fn the_curve_is_renodx_psychov35() {
    let s = spaces();
    let ops = psychov35::curve();
    assert!(curve::check(&ops).is_ok());
    let peak0 = 1000.0 / 203.0;
    let mut cases: Vec<[f64; 5]> = vec![
        [0.18, 0.18, 0.18, 1.0, peak0],
        [1.0, 1.0, 1.0, 1.0, peak0],
        [10.0, 10.0, 10.0, 1.0, peak0],
        [5.0, 1.0, 0.2, 1.0, 4.0],
        [0.0, 0.0, 0.0, 1.0, 5.0],
        [0.0, 2.0, 0.0, 1.5, 5.0],
        [100.0, 0.0, 0.0, 0.7, 10.0],
        [1e-6, 2e-6, 0.0, 1.0, 5.0],
        [2e3, 1e3, 5e3, 1.0, 20.0],
    ];
    // (a fixed generator: the same colours every run)
    let mut seed = 35u64;
    let mut next = move || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    for _ in 0..3000 {
        let scale = 10f64.powf(next() * 5.5 - 3.0);
        let mut c = [next().powi(3) * scale, next().powi(3) * scale, next().powi(3) * scale];
        if next() < 0.1 {
            c[(next() * 3.0) as usize % 3] = 0.0;
        }
        cases.push([c[0], c[1], c[2], 10f64.powf(next() * 1.3 - 0.5), 2.0 + next() * 48.0]);
    }
    let mut worst = 0.0f64;
    for c in &cases {
        let input = c.map(|v| v as f32);
        let got = curve::evaluate(&ops, input).map(f64::from);
        // (the reference of the inputs as the GPU has them: f32)
        let i = input.map(f64::from);
        let want = scene_tonemap(&s, [i[0], i[1], i[2]], i[3], i[4]);
        assert!(got.iter().all(|v| !v.is_nan()), "NaN for {c:?}");
        let big = want.iter().fold(1e-3f64, |m, v| m.max(v.abs()));
        let err = got.iter().zip(want).fold(0.0f64, |m, (a, b)| m.max((a - b).abs())) / big;
        worst = worst.max(err);
        assert!(err <= 2e-4, "{c:?} gives {got:?}, RenoDX's path {want:?}");
    }
    let mid = curve::evaluate(&ops, [0.18, 0.18, 0.18, 1.0, (1000.0 / 203.0) as f32]);
    for v in mid {
        assert!((f64::from(v) - aces(0.18)).abs() <= 1e-5, "midgray {mid:?}, not the game's {}", aces(0.18));
    }
    assert!(worst <= 2e-4);
}
