//! The port's blocks decoded and compared with their source, and with the mode-6 encoder that stood in for it.

#![allow(clippy::needless_range_loop, reason = "pixels and channels by index, as the decoder's spec lays them out")]

use super::*;

/// A BC7 block of the modes the encoder makes (1, 5, 6, 7) read back: its mode and its 16 pixels.
fn decode(block: [u8; 16]) -> (usize, [Quad; 16]) {
    let bits = u128::from_le_bytes(block);
    let mode = bits.trailing_zeros() as usize;
    assert!(matches!(mode, 1 | 5 | 6 | 7), "mode {mode} is not one the encoder makes");
    let mut at = mode as u32 + 1;
    let mut take = |n: u32| -> u32 {
        let v = ((bits >> at) & ((1u128 << n) - 1)) as u32;
        at += n;
        v
    };
    let subsets = NUM_SUBSETS[mode];
    let rotation = if mode == 5 { take(2) } else { 0 };
    let partition = if PARTITION_BITS[mode] > 0 { take(PARTITION_BITS[mode]) as usize } else { 0 };
    let has_alpha = ALPHA_PRECISION[mode] > 0;
    let mut e = [[0u32; 4]; 4];
    let comps = if has_alpha { 4 } else { 3 };
    for c in 0..comps {
        let n = if c == 3 { ALPHA_PRECISION[mode] } else { COLOR_PRECISION[mode] };
        for ep in e.iter_mut().take(2 * subsets) {
            ep[c] = take(n);
        }
    }
    let mut p = [0u32; 4];
    if HAS_PBITS[mode] {
        if SHARED_PBITS[mode] {
            for s in 0..subsets {
                let b = take(1);
                p[2 * s] = b;
                p[2 * s + 1] = b;
            }
        } else {
            for pb in p.iter_mut().take(2 * subsets) {
                *pb = take(1);
            }
        }
    }
    let unquantize = |v: u32, bits: u32, pb: Option<u32>| -> u32 {
        let (v, n) = match pb {
            Some(pb) => ((v << 1) | pb, bits + 1),
            None => (v, bits),
        };
        let v = v << (8 - n);
        v | (v >> n)
    };
    let mut ends = [[255u32; 4]; 4];
    for ep in 0..2 * subsets {
        for c in 0..4 {
            if c == 3 && !has_alpha {
                continue;
            }
            let n = if c == 3 { ALPHA_PRECISION[mode] } else { COLOR_PRECISION[mode] };
            ends[ep][c] = unquantize(e[ep][c], n, HAS_PBITS[mode].then_some(p[ep]));
        }
    }
    let part: [u8; 16] = if subsets == 1 { [0; 16] } else { PARTITION2[partition] };
    let anchor = |i: usize| i == 0 || (subsets == 2 && i == usize::from(ANCHOR_SECOND_SUBSET[partition]));
    let cbits = COLOR_INDEX_BITS[mode];
    let color_idx: [u32; 16] = core::array::from_fn(|i| take(cbits - u32::from(anchor(i))));
    let separate = mode == 5;
    let abits = ALPHA_INDEX_BITS[mode];
    let alpha_idx: [u32; 16] =
        if separate { core::array::from_fn(|i| take(abits - u32::from(i == 0))) } else { color_idx };
    assert_eq!(at, 128, "every bit read");
    let weights = |bits: u32| -> &'static [u32] {
        match bits {
            2 => &WEIGHTS2,
            3 => &WEIGHTS3,
            _ => &WEIGHTS4,
        }
    };
    let pixels = core::array::from_fn(|i| {
        let s = usize::from(part[i]);
        let (lo, hi) = (ends[2 * s], ends[2 * s + 1]);
        let wc = weights(cbits)[color_idx[i] as usize];
        let wa = weights(if separate { abits } else { cbits })[alpha_idx[i] as usize];
        let mut px: Quad = core::array::from_fn(|c| {
            let w = if c == 3 { wa } else { wc };
            (((64 - w) * lo[c] + w * hi[c] + 32) >> 6) as u8
        });
        match rotation {
            1 => px.swap(0, 3),
            2 => px.swap(1, 3),
            3 => px.swap(2, 3),
            _ => {}
        }
        px
    });
    (mode, pixels)
}

/// The mode-6 encoder that stood in for the port (`host_sys::image::bc7_block`, removed with it), kept to compare.
mod stand_in {
    const WEIGHTS: [u32; 16] = crate::assets::bc7::WEIGHTS4;

    pub fn bc7_block(rgba: &[u8; 64], srgb: bool) -> [u8; 16] {
        let weight: [u32; 4] = if srgb { [3, 4, 2, 1] } else { [1, 1, 1, 1] };
        let px: [[u8; 4]; 16] =
            core::array::from_fn(|i| [rgba[i * 4], rgba[i * 4 + 1], rgba[i * 4 + 2], rgba[i * 4 + 3]]);
        let mut lo = [255u8; 4];
        let mut hi = [0u8; 4];
        let mut sum = [0i32; 4];
        for p in &px {
            for c in 0..4 {
                lo[c] = lo[c].min(p[c]);
                hi[c] = hi[c].max(p[c]);
                sum[c] += i32::from(p[c]);
            }
        }
        let widest = (0..4).max_by_key(|&c| hi[c] - lo[c]).unwrap_or(0);
        for c in 0..4 {
            let cov: i32 =
                px.iter().map(|p| (16 * i32::from(p[c]) - sum[c]) * (16 * i32::from(p[widest]) - sum[widest])).sum();
            if cov < 0 {
                core::mem::swap(&mut lo[c], &mut hi[c]);
            }
        }
        let (mut e0, mut p0) = quantize(lo, &weight);
        let (mut e1, mut p1) = quantize(hi, &weight);
        let (a, b) = (expand(e0, p0), expand(e1, p1));
        let colours: [[u32; 4]; 16] = core::array::from_fn(|k| {
            core::array::from_fn(|c| ((64 - WEIGHTS[k]) * a[c] + WEIGHTS[k] * b[c] + 32) >> 6)
        });
        let mut index = [0u8; 16];
        for (i, p) in px.iter().enumerate() {
            let err =
                |k: usize| -> u32 { (0..4).map(|c| weight[c] * colours[k][c].abs_diff(u32::from(p[c])).pow(2)).sum() };
            index[i] = (0..16).min_by_key(|&k| err(k)).unwrap_or(0) as u8;
        }
        if index[0] >= 8 {
            core::mem::swap(&mut e0, &mut e1);
            core::mem::swap(&mut p0, &mut p1);
            for k in &mut index {
                *k = 15 - *k;
            }
        }
        let mut bits = crate::assets::bc7::Bits::default();
        bits.put(1 << 6, 7);
        for c in 0..4 {
            bits.put(u32::from(e0[c]), 7);
            bits.put(u32::from(e1[c]), 7);
        }
        bits.put(u32::from(p0), 1);
        bits.put(u32::from(p1), 1);
        bits.put(u32::from(index[0]), 3);
        for &k in &index[1..] {
            bits.put(u32::from(k), 4);
        }
        bits.bits.to_le_bytes()
    }

    fn quantize(v: [u8; 4], weight: &[u32; 4]) -> ([u8; 4], u8) {
        let fit = |p: u8| -> ([u8; 4], u32) {
            let q: [u8; 4] = core::array::from_fn(|c| {
                let half = (i32::from(v[c]) - i32::from(p) + 1).div_euclid(2);
                half.clamp(0, 127) as u8
            });
            let err = (0..4).map(|c| weight[c] * u32::from((q[c] << 1 | p).abs_diff(v[c])).pow(2)).sum();
            (q, err)
        };
        let ((q0, err0), (q1, err1)) = (fit(0), fit(1));
        if err1 < err0 { (q1, 1) } else { (q0, 0) }
    }

    fn expand(q: [u8; 4], p: u8) -> [u32; 4] {
        core::array::from_fn(|c| u32::from(q[c] << 1 | p))
    }
}

/// A test image: its side (a multiple of 4) and RGBA8 pixels, rows top first.
struct Image {
    name: &'static str,
    side: usize,
    px: Vec<u8>,
}

/// A small generator of the same numbers each run (a 32-bit LCG).
struct Lcg(u32);

impl Lcg {
    fn next(&mut self) -> u8 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 24) as u8
    }
}

fn image(name: &'static str, side: usize, f: impl Fn(usize, usize) -> [u8; 4]) -> Image {
    let mut px = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        for x in 0..side {
            px.extend_from_slice(&f(x, y));
        }
    }
    Image { name, side, px }
}

/// The images the encoders are compared on: smooth and busy, opaque and with alpha, as a mod's icons and skins are.
fn images() -> Vec<Image> {
    let mut noise = Lcg(0x1234_5678);
    let noisy: Vec<[u8; 4]> = (0..32 * 32).map(|_| [noise.next(), noise.next(), noise.next(), 255]).collect();
    let mut grain = Lcg(0x0bad_cafe);
    let grainy: Vec<i32> = (0..32 * 32).map(|_| i32::from(grain.next() % 24) - 12).collect();
    let mut alpha_noise = Lcg(0x5eed_0001);
    let alphas: Vec<u8> = (0..32 * 32).map(|_| alpha_noise.next()).collect();
    let clamp = |v: i32| v.clamp(0, 255) as u8;
    vec![
        image("gradient", 32, |x, y| [(x * 8) as u8, (y * 8) as u8, 128, 255]),
        image("hue sweep", 32, |x, y| {
            let t = (x + y) as f32 / 62.0 * 6.0;
            let c = |o: f32| (((t + o) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
            [(c(0.0) * 255.0) as u8, (c(4.0) * 255.0) as u8, (c(2.0) * 255.0) as u8, 255]
        }),
        image("noise", 32, |x, y| noisy[y * 32 + x]),
        image("grainy ramp", 32, |x, y| {
            let n = grainy[y * 32 + x];
            [clamp(x as i32 * 6 + n), clamp(200 - y as i32 * 3 + n), clamp(60 + n), 255]
        }),
        image("edges", 32, |x, y| {
            // (a diagonal edge and a few stripes: two-subset blocks)
            if x + y < 30 {
                [220, 40, 30, 255]
            } else if (x / 3) % 2 == 0 {
                [20, 60, 200, 255]
            } else {
                [240, 230, 40, 255]
            }
        }),
        image("icon with alpha", 32, |x, y| {
            let (dx, dy) = (x as i32 - 15, y as i32 - 15);
            let d = dx * dx + dy * dy;
            let a = if d < 120 {
                255
            } else if d < 200 {
                clamp(255 - (d - 120) * 3)
            } else {
                0
            };
            [clamp(255 - d / 2), clamp(100 + dx * 4), clamp(100 + dy * 4), a]
        }),
        image("cut-out", 32, |x, y| {
            let a = if (x / 5 + y / 7) % 2 == 0 { 255 } else { 0 };
            [(x * 7) as u8, 255 - (y * 7) as u8, 90, a]
        }),
        image("alpha noise", 32, |x, y| [(x * 8) as u8, 128, (y * 8) as u8, alphas[y * 32 + x]]),
    ]
}

/// Each 4x4 block of an image.
fn blocks(img: &Image) -> Vec<[u8; 64]> {
    let mut out = Vec::new();
    for by in 0..img.side / 4 {
        for bx in 0..img.side / 4 {
            let mut b = [0u8; 64];
            for y in 0..4 {
                for x in 0..4 {
                    let s = 4 * ((by * 4 + y) * img.side + bx * 4 + x);
                    b[4 * (y * 4 + x)..4 * (y * 4 + x) + 4].copy_from_slice(&img.px[s..s + 4]);
                }
            }
            out.push(b);
        }
    }
    out
}

/// Whether a block has alpha: else its alpha is not counted (bc7enc keeps an opaque block's colour, and its mode 6 may
/// read alpha back as 254, as the C's did).
fn has_alpha(src: &[u8; 64]) -> bool {
    (0..16).any(|i| src[i * 4 + 3] < 255)
}

/// The squared error of a block read back, every channel alike (alpha only for a block with alpha).
fn squared_error(src: &[u8; 64], out: &[Quad; 16]) -> u64 {
    let channels = if has_alpha(src) { 4 } else { 3 };
    (0..64).filter(|j| j % 4 < channels).map(|j| u64::from(src[j].abs_diff(out[j / 4][j % 4])).pow(2)).sum()
}

/// The error the perceptual encoder minimizes (its YCbCr weights, alpha's too).
fn perceptual_error(src: &[u8; 64], out: &[Quad; 16]) -> u64 {
    let pr = (0.5f32 / (1.0 - 0.2126)) * (0.5 / (1.0 - 0.2126));
    let pb = (0.5f32 / (1.0 - 0.0722)) * (0.5 / (1.0 - 0.0722));
    let w = [128 * 4, (64.0 * 4.0 * pr) as u32, (16.0 * 4.0 * pb) as u32, 32 * 4];
    (0..16)
        .map(|i| {
            let s = [src[i * 4], src[i * 4 + 1], src[i * 4 + 2], src[i * 4 + 3]];
            if has_alpha(src) { distance_rgba(&s, &out[i], true, &w) } else { distance_rgb(&s, &out[i], true, &w) }
        })
        .sum()
}

fn block(f: impl Fn(usize) -> [u8; 4]) -> [u8; 64] {
    let mut b = [0u8; 64];
    for i in 0..16 {
        b[i * 4..i * 4 + 4].copy_from_slice(&f(i));
    }
    b
}

fn worst(src: &[u8; 64], out: &[Quad; 16]) -> u8 {
    (0..64).map(|j| src[j].abs_diff(out[j / 4][j % 4])).max().unwrap_or(0)
}

#[test]
fn a_flat_block_comes_back_within_one() {
    for rgba in [[0, 0, 0, 0], [255, 255, 255, 255], [200, 31, 77, 128], [1, 2, 3, 4], [10, 200, 30, 255]] {
        let src = block(|_| rgba);
        for srgb in [false, true] {
            let (_, out) = decode(super::block(&src, srgb));
            assert!(worst(&src, &out) <= 1, "{rgba:?} srgb {srgb}");
        }
    }
}

#[test]
fn a_two_endpoint_block_is_exact() {
    // (two colours, one at each end of mode 6's line; alpha may read 254, bc7enc's opaque mode 6)
    let src = block(|i| if i % 3 == 0 { [255, 255, 255, 255] } else { [0, 0, 0, 255] });
    let (mode, out) = decode(super::block(&src, false));
    assert_eq!(mode, 6);
    for i in 0..16 {
        assert_eq!(out[i][..3], src[i * 4..i * 4 + 3], "pixel {i}");
        assert!(out[i][3] >= 254, "pixel {i}");
    }
}

#[test]
fn two_regions_of_two_colours_take_mode_1() {
    // (left half two reds, right half two blues: no one line holds the four, two subsets do)
    let src = block(|i| match (i % 4 < 2, i / 4 % 2 == 0) {
        (true, true) => [200, 20, 20, 255],
        (true, false) => [140, 60, 10, 255],
        (false, true) => [20, 40, 210, 255],
        (false, false) => [60, 160, 230, 255],
    });
    let (mode, out) = decode(super::block(&src, false));
    assert_eq!(mode, 1);
    assert!(worst(&src, &out) <= 3, "{out:?}");
}

#[test]
fn a_cut_out_keeps_its_alpha() {
    // (the clear pixels stay clear; the solid ones may read 254, as bc7enc writes them: mode 6 shares an endpoint's low
    // bit between colour and alpha, and 180, 90, 30 exact with alpha 254 is a smaller error than 255 with each colour
    // one off)
    let src = block(|i| if i % 2 == 0 { [180, 90, 30, 255] } else { [10, 120, 250, 0] });
    for srgb in [false, true] {
        let (mode, out) = decode(super::block(&src, srgb));
        assert!(matches!(mode, 5..=7));
        for i in 0..16 {
            if src[i * 4 + 3] == 0 {
                assert_eq!(out[i][3], 0, "pixel {i}'s alpha, srgb {srgb}");
            } else {
                assert!(out[i][3] >= 254, "pixel {i}'s alpha {}, srgb {srgb}", out[i][3]);
            }
        }
    }
}

#[test]
fn every_block_reads_back_whole() {
    // (every bit laid out, each mode's anchors right: decode asserts both)
    for img in images() {
        for b in blocks(&img) {
            for srgb in [false, true] {
                let (mode, _) = decode(super::block(&b, srgb));
                if has_alpha(&b) {
                    assert!(matches!(mode, 5..=7), "{}: a block with alpha in mode {mode}", img.name);
                } else {
                    assert!(matches!(mode, 1 | 6), "{}: an opaque block in mode {mode}", img.name);
                }
            }
        }
    }
}

#[test]
fn the_port_comes_nearer_than_the_stand_in() {
    for img in images() {
        let (mut port, mut stand_in) = (0u64, 0u64);
        for b in blocks(&img) {
            port += squared_error(&b, &decode(super::block(&b, false)).1);
            stand_in += squared_error(&b, &decode(stand_in::bc7_block(&b, false)).1);
        }
        assert!(port <= stand_in, "{}: the port's error {port}, the stand-in's {stand_in}", img.name);
    }
}

#[test]
fn the_port_comes_nearer_for_srgb_too() {
    // (each encoder's sRGB weighting is its own: compared in the perceptual error, over every image)
    let (mut port, mut stand_in) = (0u64, 0u64);
    for img in images() {
        for b in blocks(&img) {
            port += perceptual_error(&b, &decode(super::block(&b, true)).1);
            stand_in += perceptual_error(&b, &decode(stand_in::bc7_block(&b, true)).1);
        }
    }
    assert!(port <= stand_in, "the port's error {port}, the stand-in's {stand_in}");
}

#[test]
fn the_single_colour_tables_are_exact_where_they_can_be() {
    let t = tables();
    // (mode 1 with its low bit: 7 bits, every even value or every odd one, interpolated: never more than 1 off)
    for c in 0..256 {
        assert!(t.mode1[c].iter().any(|e| e.error <= 1), "mode 1, {c}");
        assert!(t.mode7[c].iter().flatten().any(|e| e.error <= 1), "mode 7, {c}");
    }
}

#[test]
fn more_effort_is_no_worse() {
    let mut uber = Params::for_texture(false);
    uber.uber_level = MAX_UBER_LEVEL;
    for img in images() {
        let (mut plain, mut more) = (0u64, 0u64);
        for b in blocks(&img) {
            plain += squared_error(&b, &decode(super::block(&b, false)).1);
            more += squared_error(&b, &decode(encode_block(&b, &uber)).1);
        }
        assert!(more <= plain, "{}: uber {more}, plain {plain}", img.name);
    }
}
