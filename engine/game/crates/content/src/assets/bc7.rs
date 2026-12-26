//! BC7 blocks: a 4x4 block of RGBA8 pixels as the 16 bytes BC7 keeps it, for the textures [`super::bntx`] makes of a
//! mod's images.
//!
//! A port of Richard Geldreich, Jr.'s bc7enc (`bc7enc.c` at f66c2e48, 2022-07-04), the encoder the C texture writer
//! (`host/bntx_write.c`) compiled from `third_party/bc7enc`, with the settings it gave it ([`Params::for_texture`]).
//!
//! - An opaque block is tried in mode 6 (one subset, colour 7 bits a channel and a low bit an endpoint, 4-bit indices)
//!   and, unless that is exact, in mode 1 (two subsets, 6 bits a channel and a low bit a subset, 3-bit indices) over
//!   the partition the estimate picks: the 64 patterns in the order they are used most, each subset scored from its
//!   colours' bounding box, with the filter bank skipping the patterns the best of the first 14 says cannot win.
//! - A block with alpha is tried in mode 6 with alpha, then mode 5 (colour and alpha with indices of their own, alpha
//!   8 bits) and mode 7 (two subsets, colour and alpha together, 5 bits and a low bit an endpoint).
//! - Each subset's endpoints come from its principal axis (the covariance's for colour, an incremental one with
//!   alpha), refined once by least squares on the indices they gave, the low bits chosen per endpoint. A subset of
//!   one colour in mode 1 or 7 takes the best pair from a table of every value's nearest pair.
//! - The error is measured in RGB(A), or with `perceptual` in YCbCr (BT.709), each channel weighted.
//!
//! Modes 0, 2, 3 and 4 are bc7enc's no more than they are here, and the three-subset tables with them.
//!
//! bc7enc is under the MIT licence or the Unlicense, whichever one prefers; Claysong takes it under the MIT licence:
//!
//! > Copyright(c) 2020 Richard Geldreich, Jr.
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
//! > documentation files(the "Software"), to deal in the Software without restriction, including without limitation
//! > the rights to use, copy, modify, merge, publish, distribute, sublicense, and / or sell copies of the Software, and
//! > to permit persons to whom the Software is furnished to do so, subject to the following conditions:
//! >
//! > The above copyright notice and this permission notice shall be included in all copies or substantial portions of
//! > the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO
//! > THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! > AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF
//! > CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS
//! > IN THE SOFTWARE.

#![allow(clippy::needless_range_loop, reason = "bc7enc's loops over channels, pixels and subsets, kept by index")]

use std::sync::OnceLock;

/// A pixel or an endpoint: R, G, B, A.
type Quad = [u8; 4];
/// Four floats: a colour in 0 to 255 (or 0 to 1), an axis, or a selector's least-squares weights.
type Vec4 = [f32; 4];

/// The interpolation weights of 2-, 3- and 4-bit indices, out of 64.
const WEIGHTS2: [u32; 4] = [0, 21, 43, 64];
const WEIGHTS3: [u32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const WEIGHTS4: [u32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

/// For each weight w (as a fraction of 1) of the tables above, the least-squares fit's terms: w * w, (1 - w) * w,
/// (1 - w) * (1 - w), w (bc7enc's precomputed values, kept as they are).
const WEIGHTS2X: [Vec4; 4] = [
    [0.000000, 0.000000, 1.000000, 0.000000],
    [0.107666, 0.220459, 0.451416, 0.328125],
    [0.451416, 0.220459, 0.107666, 0.671875],
    [1.000000, 0.000000, 0.000000, 1.000000],
];
const WEIGHTS3X: [Vec4; 8] = [
    [0.000000, 0.000000, 1.000000, 0.000000],
    [0.019775, 0.120850, 0.738525, 0.140625],
    [0.079102, 0.202148, 0.516602, 0.281250],
    [0.177979, 0.243896, 0.334229, 0.421875],
    [0.334229, 0.243896, 0.177979, 0.578125],
    [0.516602, 0.202148, 0.079102, 0.718750],
    [0.738525, 0.120850, 0.019775, 0.859375],
    [1.000000, 0.000000, 0.000000, 1.000000],
];
const WEIGHTS4X: [Vec4; 16] = [
    [0.000000, 0.000000, 1.000000, 0.000000],
    [0.003906, 0.058594, 0.878906, 0.062500],
    [0.019775, 0.120850, 0.738525, 0.140625],
    [0.041260, 0.161865, 0.635010, 0.203125],
    [0.070557, 0.195068, 0.539307, 0.265625],
    [0.107666, 0.220459, 0.451416, 0.328125],
    [0.165039, 0.241211, 0.352539, 0.406250],
    [0.219727, 0.249023, 0.282227, 0.468750],
    [0.282227, 0.249023, 0.219727, 0.531250],
    [0.352539, 0.241211, 0.165039, 0.593750],
    [0.451416, 0.220459, 0.107666, 0.671875],
    [0.539307, 0.195068, 0.070557, 0.734375],
    [0.635010, 0.161865, 0.041260, 0.796875],
    [0.738525, 0.120850, 0.019775, 0.859375],
    [0.878906, 0.058594, 0.003906, 0.937500],
    [1.000000, 0.000000, 0.000000, 1.000000],
];

/// BC7's 64 two-subset partitions: each pixel's subset, rows top first.
const PARTITION2: [[u8; 16]; 64] = [
    [0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
    [0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1],
    [0, 1, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1],
    [0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 1, 1, 1],
    [0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 1, 1],
    [0, 0, 1, 1, 0, 1, 1, 1, 0, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 0, 1, 0, 0, 1, 1, 0, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 0, 1, 1, 1],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1],
    [0, 0, 1, 1, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 1, 1],
    [0, 0, 0, 1, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1],
    [0, 0, 0, 0, 1, 0, 0, 0, 1, 1, 1, 0, 1, 1, 1, 1],
    [0, 1, 1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1, 1, 0],
    [0, 1, 1, 1, 0, 0, 1, 1, 0, 0, 0, 1, 0, 0, 0, 0],
    [0, 0, 1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1, 1, 1, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1, 0, 0],
    [0, 1, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 0, 1],
    [0, 0, 1, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0],
    [0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 1, 0, 0],
    [0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0],
    [0, 0, 1, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 1, 0, 0],
    [0, 0, 0, 1, 0, 1, 1, 1, 1, 1, 1, 0, 1, 0, 0, 0],
    [0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0],
    [0, 1, 1, 1, 0, 0, 0, 1, 1, 0, 0, 0, 1, 1, 1, 0],
    [0, 0, 1, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 1, 0, 0],
    [0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1],
    [0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 0, 0, 1, 1, 1, 1],
    [0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0],
    [0, 0, 1, 1, 0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 0, 0],
    [0, 0, 1, 1, 1, 1, 0, 0, 0, 0, 1, 1, 1, 1, 0, 0],
    [0, 1, 0, 1, 0, 1, 0, 1, 1, 0, 1, 0, 1, 0, 1, 0],
    [0, 1, 1, 0, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 0, 1],
    [0, 1, 0, 1, 1, 0, 1, 0, 1, 0, 1, 0, 0, 1, 0, 1],
    [0, 1, 1, 1, 0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 1, 0],
    [0, 0, 0, 1, 0, 0, 1, 1, 1, 1, 0, 0, 1, 0, 0, 0],
    [0, 0, 1, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 1, 0, 0],
    [0, 0, 1, 1, 1, 0, 1, 1, 1, 1, 0, 1, 1, 1, 0, 0],
    [0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 1, 0],
    [0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 0, 0, 0, 0, 1, 1],
    [0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 1, 1, 0, 0, 1],
    [0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 0, 0, 0],
    [0, 1, 0, 0, 1, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0],
    [0, 0, 1, 0, 0, 1, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 1, 0, 0, 1, 0],
    [0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 1, 0, 0, 1, 0, 0],
    [0, 1, 1, 0, 1, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 1],
    [0, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 0, 1, 0, 0, 1],
    [0, 1, 1, 0, 0, 0, 1, 1, 1, 0, 0, 1, 1, 1, 0, 0],
    [0, 0, 1, 1, 1, 0, 0, 1, 1, 1, 0, 0, 0, 1, 1, 0],
    [0, 1, 1, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 0, 0, 1],
    [0, 1, 1, 0, 0, 0, 1, 1, 0, 0, 1, 1, 1, 0, 0, 1],
    [0, 1, 1, 1, 1, 1, 1, 0, 1, 0, 0, 0, 0, 0, 0, 1],
    [0, 0, 0, 1, 1, 0, 0, 0, 1, 1, 1, 0, 0, 1, 1, 1],
    [0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
    [0, 0, 1, 1, 0, 0, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0],
    [0, 0, 1, 0, 0, 0, 1, 0, 1, 1, 1, 0, 1, 1, 1, 0],
    [0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 1, 1, 0, 1, 1, 1],
];

/// The second subset's anchor pixel (its index's top bit is implied 0) for each two-subset partition.
const ANCHOR_SECOND_SUBSET: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8, 2, 2, 8, 8, 2, 2,
    15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2, 2, 15, 15, 15, 15, 15, 2, 2, 15,
];

/// Per mode: subsets, partition bits, colour and alpha index bits, colour and alpha endpoint bits, whether its
/// endpoints have low bits and whether a subset's two share one.
const NUM_SUBSETS: [usize; 8] = [3, 2, 3, 2, 1, 1, 1, 2];
const PARTITION_BITS: [u32; 8] = [4, 6, 6, 6, 0, 0, 0, 6];
const COLOR_INDEX_BITS: [u32; 8] = [3, 3, 2, 2, 2, 2, 4, 2];
const ALPHA_INDEX_BITS: [u32; 8] = [0, 0, 0, 0, 3, 2, 4, 2];
const COLOR_PRECISION: [u32; 8] = [4, 6, 5, 7, 5, 7, 7, 5];
const ALPHA_PRECISION: [u32; 8] = [0, 0, 0, 0, 6, 8, 7, 5];
const HAS_PBITS: [bool; 8] = [true, true, false, true, false, false, true, true];
const SHARED_PBITS: [bool; 8] = [false, true, false, false, false, false, false, false];

/// The index mode 1's one-colour table is made for (a 3-bit index), and mode 7's (a 2-bit index).
const MODE1_ONE_COLOR_INDEX: usize = 2;
const MODE7_ONE_COLOR_INDEX: usize = 1;

/// Mode 1's and 7's partitions the estimate tries, at most.
pub const MAX_PARTITIONS: u32 = 64;
/// The highest uber level.
pub const MAX_UBER_LEVEL: u32 = 4;

/// The two-subset partitions in the order bc7enc found them used, most first, over a large test corpus (pattern 34, the
/// checkerboard, in place 34): a shorter search loses little.
const SORTED_PARTITIONS: [u8; 64] = [
    0, 13, 1, 2, 15, 14, 10, 16, 3, 23, 26, 6, 7, 21, 19, 29, 8, 4, 9, 20, 5, 31, 22, 17, 18, 11, 12, 30, 24, 25, 28,
    27, 32, 33, 34, 45, 46, 51, 49, 50, 48, 38, 39, 37, 53, 52, 54, 36, 57, 58, 55, 41, 40, 42, 43, 59, 44, 56, 47, 35,
    60, 63, 62, 61,
];

/// The filter bank: for the partitions tried 14th to 34th, the bits (1 << (k + 1)) of the "key" partitions k (the best
/// of the first 14) after which this one is worth trying at all.
const PARTITION_PREDICTORS: [u32; 35] = [
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    (1 << 1) | (1 << 2) | (1 << 8),
    (1 << 1) | (1 << 3) | (1 << 7),
    u32::MAX,
    u32::MAX,
    (1 << 2) | (1 << 8) | (1 << 16),
    (1 << 7) | (1 << 3) | (1 << 15),
    u32::MAX,
    (1 << 8) | (1 << 14) | (1 << 16),
    (1 << 7) | (1 << 14) | (1 << 15),
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    (1 << 14) | (1 << 15),
    (1 << 16) | (1 << 22) | (1 << 14),
    (1 << 17) | (1 << 24) | (1 << 14),
    (1 << 2) | (1 << 14) | (1 << 15) | (1 << 1),
    u32::MAX,
    (1 << 1) | (1 << 3) | (1 << 14) | (1 << 16) | (1 << 22),
    u32::MAX,
    (1 << 1) | (1 << 2) | (1 << 15) | (1 << 17) | (1 << 24),
    (1 << 1) | (1 << 3) | (1 << 22),
    u32::MAX,
    u32::MAX,
    u32::MAX,
    (1 << 14) | (1 << 15) | (1 << 16) | (1 << 17),
    u32::MAX,
    u32::MAX,
    (1 << 1) | (1 << 2) | (1 << 3) | (1 << 27) | (1 << 4) | (1 << 24),
    (1 << 14) | (1 << 15) | (1 << 16) | (1 << 11) | (1 << 17) | (1 << 27),
];

/// bc7enc's settings (`bc7enc_compress_block_params`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Params {
    /// Mode 1's and mode 7's partitions the estimate tries, 0 (mode 1 off) to [`MAX_PARTITIONS`]: more is slower and
    /// better.
    pub max_partitions: u32,
    /// The channels' relative weights: R, G, B, A, or with `perceptual` Y, Cr, Cb, A.
    pub weights: [u32; 4],
    /// 0 to [`MAX_UBER_LEVEL`]: how far each subset's endpoints are searched past the least-squares fit, by moving its
    /// indices (slower, better).
    pub uber_level: u32,
    /// The error is measured in YCbCr (BT.709) rather than RGB.
    pub perceptual: bool,
    /// The axis's endpoints are refined by least squares (off: a little faster, a little worse).
    pub least_squares: bool,
    /// Mode 1's and 7's estimate skips the less used partitions the best of the 14 most used says will not win (about
    /// 0.08 dB worse, up to 11 % faster).
    pub partition_filterbank: bool,
    /// Mode 5 is tried for a block with alpha.
    pub mode5_for_alpha: bool,
    /// Mode 7 is tried for a block with alpha.
    pub mode7_for_alpha: bool,
}

impl Params {
    /// The settings the C texture writer gave bc7enc (`host/bntx_write.c`): every partition, least squares, the filter
    /// bank, modes 5 and 7 for alpha, uber level 0; for an sRGB texture bc7enc's perceptual weights (128, 64, 16, 32
    /// on Y, Cr, Cb, A), for data every channel alike in RGB.
    #[must_use]
    pub const fn for_texture(srgb: bool) -> Params {
        Params {
            max_partitions: MAX_PARTITIONS,
            weights: if srgb { [128, 64, 16, 32] } else { [1, 1, 1, 1] },
            uber_level: 0,
            perceptual: srgb,
            least_squares: true,
            partition_filterbank: true,
            mode5_for_alpha: true,
            mode7_for_alpha: true,
        }
    }
}

impl Default for Params {
    /// bc7enc's own defaults (`bc7enc_compress_block_params_init`): [`Params::for_texture`] of an sRGB texture.
    fn default() -> Params {
        Params::for_texture(true)
    }
}

/// One 4x4 block of RGBA8 pixels (rows top first, R first in each) as a BC7 block, with the texture writer's settings
/// ([`Params::for_texture`]): perceptual for an sRGB texture, linear for data.
#[must_use]
pub fn block(rgba: &[u8; 64], srgb: bool) -> [u8; 16] {
    encode_block(rgba, &Params::for_texture(srgb))
}

/// One 4x4 block of RGBA8 pixels (rows top first, R first in each) as a BC7 block (`bc7enc_compress_block`): a block
/// with any alpha below 255 in mode 6, 5 or 7, an opaque one in mode 6 or 1, whichever comes nearest.
#[must_use]
pub fn encode_block(rgba: &[u8; 64], params: &Params) -> [u8; 16] {
    let pixels: [Quad; 16] = core::array::from_fn(|i| [rgba[i * 4], rgba[i * 4 + 1], rgba[i * 4 + 2], rgba[i * 4 + 3]]);
    let weights = if params.perceptual {
        // (BT.709's YCbCr: the chroma channels' scale, squared)
        let pr = (0.5f32 / (1.0 - 0.2126)) * (0.5 / (1.0 - 0.2126));
        let pb = (0.5f32 / (1.0 - 0.0722)) * (0.5 / (1.0 - 0.0722));
        [
            (params.weights[0] as f32 * 4.0) as u32,
            (params.weights[1] as f32 * 4.0 * pr) as u32,
            (params.weights[2] as f32 * 4.0 * pb) as u32,
            params.weights[3] * 4,
        ]
    } else {
        params.weights
    };
    if pixels.iter().any(|p| p[3] < 255) {
        alpha_block(&pixels, params, weights)
    } else {
        opaque_block(&pixels, params, weights)
    }
}

// ---- the single-colour tables

/// The best endpoint pair for one value at one index: its squared error and the two endpoints' quantized values.
#[derive(Debug, Clone, Copy, Default)]
struct EndpointErr {
    error: u16,
    lo: u8,
    hi: u8,
}

/// For each 8-bit value, the endpoints that come nearest it at mode 1's index 2 (per low bit) and mode 7's index 1
/// (per low bit of each endpoint).
struct Tables {
    mode1: [[EndpointErr; 2]; 256],
    mode7: [[[EndpointErr; 2]; 2]; 256],
}

/// The tables, made once (`bc7enc_compress_block_init`).
fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(make_tables)
}

fn make_tables() -> Tables {
    let mut t = Tables { mode1: [[EndpointErr::default(); 2]; 256], mode7: [[[EndpointErr::default(); 2]; 2]; 256] };
    let w1 = WEIGHTS3[MODE1_ONE_COLOR_INDEX];
    let w7 = WEIGHTS2[MODE7_ONE_COLOR_INDEX];
    for c in 0..256i32 {
        // (mode 1: 6 bits and a shared low bit, 7 bits in all, expanded to 8)
        for lp in 0..2u32 {
            let mut best = EndpointErr { error: u16::MAX, lo: 0, hi: 0 };
            for l in 0..64u32 {
                let mut low = ((l << 1) | lp) << 1;
                low |= low >> 7;
                for h in 0..64u32 {
                    let mut high = ((h << 1) | lp) << 1;
                    high |= high >> 7;
                    let k = ((low * (64 - w1) + high * w1 + 32) >> 6) as i32;
                    let err = (k - c) * (k - c);
                    if err < i32::from(best.error) {
                        best = EndpointErr { error: err as u16, lo: l as u8, hi: h as u8 };
                    }
                }
            }
            t.mode1[c as usize][lp as usize] = best;
        }
        // (mode 7: 5 bits and a low bit an endpoint, 6 bits in all, expanded to 8)
        for hp in 0..2u32 {
            for lp in 0..2u32 {
                let mut best = EndpointErr { error: u16::MAX, lo: 0, hi: 0 };
                for l in 0..32u32 {
                    let mut low = ((l << 1) | lp) << 2;
                    low |= low >> 6;
                    for h in 0..32u32 {
                        let mut high = ((h << 1) | hp) << 2;
                        high |= high >> 6;
                        let k = ((low * (64 - w7) + high * w7 + 32) >> 6) as i32;
                        let err = (k - c) * (k - c);
                        if err < i32::from(best.error) {
                            best = EndpointErr { error: err as u16, lo: l as u8, hi: h as u8 };
                        }
                    }
                }
                t.mode7[c as usize][hp as usize][lp as usize] = best;
            }
        }
    }
    t
}

// ---- small vector helpers

fn vec_of(c: &Quad) -> Vec4 {
    c.map(f32::from)
}

fn add(a: Vec4, b: Vec4) -> Vec4 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]
}

fn sub(a: Vec4, b: Vec4) -> Vec4 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]
}

fn mul(a: Vec4, s: f32) -> Vec4 {
    [a[0] * s, a[1] * s, a[2] * s, a[3] * s]
}

fn dot(a: Vec4, b: Vec4) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}

/// Clamped to 0 to 1 (bc7enc's `saturate`).
fn saturate(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

fn saturate4(a: Vec4) -> Vec4 {
    a.map(saturate)
}

fn normalize(v: &mut Vec4) {
    let s = dot(*v, *v);
    if s != 0.0 {
        *v = mul(*v, 1.0 / s.sqrt());
    }
}

// ---- one subset's endpoints and indices

/// What one subset is encoded with (`color_cell_compressor_params`).
struct Cell<'a> {
    /// Its pixels.
    pixels: &'a [Quad],
    /// The index's interpolation weights (2, 3 or 4 bits).
    selector_weights: &'static [u32],
    /// Their least-squares terms.
    selector_weightsx: &'static [Vec4],
    /// Bits an endpoint's channel keeps, without its low bit.
    comp_bits: u32,
    /// The channels' weights, as [`encode_block`] converted them.
    weights: [u32; 4],
    /// Alpha is encoded with the colour (modes 6 and 7 for a block with alpha).
    has_alpha: bool,
    /// Its endpoints have low bits.
    has_pbits: bool,
    /// Its two endpoints share one low bit (mode 1).
    endpoints_share_pbit: bool,
    /// The error is measured in YCbCr.
    perceptual: bool,
}

/// The best a subset found (`color_cell_compressor_results`).
#[derive(Debug, Clone, Copy)]
struct CellResult {
    /// Its error, `u64::MAX` before any.
    best_err: u64,
    /// Its endpoints, quantized (without their low bits).
    low: Quad,
    high: Quad,
    /// The low bits: the low endpoint's, the high's.
    pbits: [u32; 2],
    /// Each pixel's index.
    selectors: [u8; 16],
}

impl CellResult {
    const NONE: CellResult =
        CellResult { best_err: u64::MAX, low: [0; 4], high: [0; 4], pbits: [0; 2], selectors: [0; 16] };
}

/// A quantized endpoint (with its low bit, when it has one) expanded to 8 bits a channel.
fn scale_color(c: &Quad, p: &Cell<'_>) -> Quad {
    let n = p.comp_bits + u32::from(p.has_pbits);
    c.map(|v| {
        let v = u32::from(v) << (8 - n);
        (v | (v >> n)) as u8
    })
}

/// A colour's luma and two chroma terms (bc7enc's integer YCbCr, scaled by 512).
fn ycc(c: &Quad) -> (i32, i32, i32) {
    let (r, g, b) = (i32::from(c[0]), i32::from(c[1]), i32::from(c[2]));
    let l = r * 109 + g * 366 + b * 37;
    (l, (r << 9) - l, (b << 9) - l)
}

/// The weighted squared distance of two colours' RGB, in YCbCr when `perceptual`.
fn distance_rgb(a: &Quad, b: &Quad, perceptual: bool, w: &[u32; 4]) -> u64 {
    let (d0, d1, d2) = if perceptual {
        let ((l1, cr1, cb1), (l2, cr2, cb2)) = (ycc(a), ycc(b));
        ((l1 - l2) >> 8, (cr1 - cr2) >> 8, (cb1 - cb2) >> 8)
    } else {
        (i32::from(a[0]) - i32::from(b[0]), i32::from(a[1]) - i32::from(b[1]), i32::from(a[2]) - i32::from(b[2]))
    };
    u64::from(w[0]) * (d0 * d0) as u64 + u64::from(w[1]) * (d1 * d1) as u64 + u64::from(w[2]) * (d2 * d2) as u64
}

/// [`distance_rgb`] with alpha's weighted squared difference.
fn distance_rgba(a: &Quad, b: &Quad, perceptual: bool, w: &[u32; 4]) -> u64 {
    let da = i32::from(a[3]) - i32::from(b[3]);
    distance_rgb(a, b, perceptual, w) + u64::from(w[3]) * (da * da) as u64
}

/// A subset of one colour in mode 1, from the table: its endpoints into `r` (every index [`MODE1_ONE_COLOR_INDEX`], for
/// the caller to set) and the error over the subset's pixels.
fn pack_mode1_one_color(p: &Cell<'_>, r: &mut CellResult, rgb: [usize; 3]) -> u64 {
    let t = &tables().mode1;
    let mut best_err = u32::MAX;
    let mut best_p = 0;
    for pb in 0..2 {
        let err = rgb.iter().map(|&c| u32::from(t[c][pb].error)).sum::<u32>();
        if err < best_err {
            best_err = err;
            best_p = pb;
            if best_err == 0 {
                break;
            }
        }
    }
    let e = rgb.map(|c| t[c][best_p]);
    r.low = [e[0].lo, e[1].lo, e[2].lo, 0];
    r.high = [e[0].hi, e[1].hi, e[2].hi, 0];
    r.pbits = [best_p as u32, 0];
    let w = WEIGHTS3[MODE1_ONE_COLOR_INDEX];
    let mut px = [0, 0, 0, 255u8];
    for i in 0..3 {
        let mut low = ((u32::from(r.low[i]) << 1) | r.pbits[0]) << 1;
        low |= low >> 7;
        let mut high = ((u32::from(r.high[i]) << 1) | r.pbits[0]) << 1;
        high |= high >> 7;
        px[i] = ((low * (64 - w) + high * w + 32) >> 6) as u8;
    }
    let total: u64 = p.pixels.iter().map(|c| distance_rgb(&px, c, p.perceptual, &p.weights)).sum();
    r.best_err = total;
    total
}

/// The same in mode 7, alpha included (every index [`MODE7_ONE_COLOR_INDEX`]).
fn pack_mode7_one_color(p: &Cell<'_>, r: &mut CellResult, rgba: [usize; 4]) -> u64 {
    let t = &tables().mode7;
    let mut best_err = u32::MAX;
    let mut best_p = 0;
    for pb in 0..4 {
        let (hi_p, lo_p) = (pb >> 1, pb & 1);
        let err = rgba.iter().map(|&c| u32::from(t[c][hi_p][lo_p].error)).sum::<u32>();
        if err < best_err {
            best_err = err;
            best_p = pb;
            if best_err == 0 {
                break;
            }
        }
    }
    let (hi_p, lo_p) = (best_p >> 1, best_p & 1);
    let e = rgba.map(|c| t[c][hi_p][lo_p]);
    r.low = e.map(|e| e.lo);
    r.high = e.map(|e| e.hi);
    r.pbits = [lo_p as u32, hi_p as u32];
    let w = WEIGHTS2[MODE7_ONE_COLOR_INDEX];
    let px: Quad = core::array::from_fn(|i| {
        let mut low = (u32::from(r.low[i]) << 1) | r.pbits[0];
        let mut high = (u32::from(r.high[i]) << 1) | r.pbits[1];
        low = (low << 2) | (low >> 6);
        high = (high << 2) | (high >> 6);
        ((low * (64 - w) + high * w + 32) >> 6) as u8
    });
    let total: u64 = p.pixels.iter().map(|c| distance_rgba(&px, c, p.perceptual, &p.weights)).sum();
    r.best_err = total;
    total
}

/// The indices and error of a pair of quantized endpoints (with their low bits `pbits`): kept in `r` when better than
/// what it has. The error.
fn evaluate_solution(low: &Quad, high: &Quad, pbits: [u32; 2], p: &Cell<'_>, r: &mut CellResult) -> u64 {
    let mut qmin = *low;
    let mut qmax = *high;
    if p.has_pbits {
        let (min_p, max_p) = if p.endpoints_share_pbit { (pbits[0], pbits[0]) } else { (pbits[0], pbits[1]) };
        qmin = low.map(|v| ((u32::from(v) << 1) | min_p) as u8);
        qmax = high.map(|v| ((u32::from(v) << 1) | max_p) as u8);
    }
    let amin = scale_color(&qmin, p);
    let amax = scale_color(&qmax, p);

    let n = p.selector_weights.len();
    let mut colors = [[0u8; 4]; 16];
    colors[0] = amin;
    colors[n - 1] = amax;
    let nc = if p.has_alpha { 4 } else { 3 };
    for i in 1..n - 1 {
        let w = p.selector_weights[i];
        for j in 0..nc {
            colors[i][j] = ((u32::from(amin[j]) * (64 - w) + u32::from(amax[j]) * w + 32) >> 6) as u8;
        }
    }

    let (lr, lg, lb) = (i32::from(amin[0]), i32::from(amin[1]), i32::from(amin[2]));
    let (dr, dg, db) = (i32::from(amax[0]) - lr, i32::from(amax[1]) - lg, i32::from(amax[2]) - lb);
    let mut selectors = [0u8; 16];
    let mut total_err = 0u64;
    if !p.perceptual {
        // (the index from the pixel's projection on the endpoints' line, then the nearer of it and the one below)
        if p.has_alpha {
            let la = i32::from(amin[3]);
            let da = i32::from(amax[3]) - la;
            let f = n as f32 / ((dr * dr + dg * dg + db * db + da * da) as f32 + 0.000_001_25);
            for (i, c) in p.pixels.iter().enumerate() {
                let (r_, g, b, a) = (i32::from(c[0]), i32::from(c[1]), i32::from(c[2]), i32::from(c[3]));
                let mut sel =
                    (((r_ - lr) * dr + (g - lg) * dg + (b - lb) * db + (a - la) * da) as f32 * f + 0.5) as i32;
                sel = sel.clamp(1, n as i32 - 1);
                let err0 = distance_rgba(&colors[sel as usize - 1], c, false, &p.weights);
                let mut err1 = distance_rgba(&colors[sel as usize], c, false, &p.weights);
                if err1 > err0 {
                    err1 = err0;
                    sel -= 1;
                }
                total_err += err1;
                selectors[i] = sel as u8;
            }
        } else {
            let f = n as f32 / ((dr * dr + dg * dg + db * db) as f32 + 0.000_001_25);
            for (i, c) in p.pixels.iter().enumerate() {
                let (r_, g, b) = (i32::from(c[0]), i32::from(c[1]), i32::from(c[2]));
                let mut sel = (((r_ - lr) * dr + (g - lg) * dg + (b - lb) * db) as f32 * f + 0.5) as i32;
                sel = sel.clamp(1, n as i32 - 1);
                let err0 = distance_rgb(&colors[sel as usize - 1], c, false, &p.weights);
                let err1 = distance_rgb(&colors[sel as usize], c, false, &p.weights);
                let (mut best_sel, mut best_err) = (sel, err1);
                if err0 < best_err {
                    best_err = err0;
                    best_sel = sel - 1;
                }
                total_err += best_err;
                selectors[i] = best_sel as u8;
            }
        }
    } else {
        // (every index tried)
        for (i, c) in p.pixels.iter().enumerate() {
            let mut best_err = u64::MAX;
            let mut best_sel = 0;
            for (j, color) in colors[..n].iter().enumerate() {
                let err = if p.has_alpha {
                    distance_rgba(color, c, true, &p.weights)
                } else {
                    distance_rgb(color, c, true, &p.weights)
                };
                if err < best_err {
                    best_err = err;
                    best_sel = j;
                }
            }
            total_err += best_err;
            selectors[i] = best_sel as u8;
        }
    }

    if total_err < r.best_err {
        r.best_err = total_err;
        r.low = *low;
        r.high = *high;
        r.pbits = pbits;
        r.selectors = selectors;
    }
    total_err
}

/// Mode 1: a channel whose endpoints quantized to one value though the fit's ends differ is given one step between
/// them, toward the middle of the range (a grey ramp would otherwise lose every step).
fn fix_degenerate_endpoints(mode: u32, min: &mut Quad, max: &mut Quad, xl: &Vec4, xh: &Vec4, iscale: u32) {
    if mode != 1 {
        return;
    }
    for i in 0..3 {
        if min[i] == max[i] && (xl[i] - xh[i]).abs() > 0.0 {
            if u32::from(min[i]) > (iscale >> 1) {
                if min[i] > 0 {
                    min[i] -= 1;
                } else if u32::from(max[i]) < iscale {
                    max[i] += 1;
                }
            } else if u32::from(max[i]) < iscale {
                max[i] += 1;
            } else if min[i] > 0 {
                min[i] -= 1;
            }
        }
    }
}

/// The endpoints `xl` and `xh` (0 to 1 a channel) quantized, their low bits chosen, and evaluated when they differ
/// from the best so far. The best error.
fn find_optimal_solution(mode: u32, xl: Vec4, xh: Vec4, p: &Cell<'_>, r: &mut CellResult) -> u64 {
    let xl = saturate4(xl);
    let xh = saturate4(xh);
    if p.has_pbits {
        let iscalep = (1i32 << (p.comp_bits + 1)) - 1;
        let scalep = iscalep as f32;
        let total_comps = if p.has_alpha { 4 } else { 3 };
        let mut best_pbits = [0u32; 2];
        let mut best_min = [0u8; 4];
        let mut best_max = [0u8; 4];
        // (with low bit pb a channel's 2^(bits+1) levels are the even or the odd ones: the nearest of those)
        let quant = |x: f32, pb: i32| -> u8 {
            ((((x * scalep - pb as f32) / 2.0 + 0.5) as i32) * 2 + pb).clamp(pb, iscalep - 1 + pb) as u8
        };
        if !p.endpoints_share_pbit {
            let mut best_err0 = 1e9f32;
            let mut best_err1 = 1e9f32;
            for pb in 0..2i32 {
                let xmin: Quad = core::array::from_fn(|c| quant(xl[c], pb));
                let xmax: Quad = core::array::from_fn(|c| quant(xh[c], pb));
                let scaled_low = scale_color(&xmin, p);
                let scaled_high = scale_color(&xmax, p);
                let mut err0 = 0f32;
                let mut err1 = 0f32;
                for i in 0..total_comps {
                    let e0 = f32::from(scaled_low[i]) - xl[i] * 255.0;
                    let e1 = f32::from(scaled_high[i]) - xh[i] * 255.0;
                    err0 += e0 * e0;
                    err1 += e1 * e1;
                }
                if err0 < best_err0 {
                    best_err0 = err0;
                    best_pbits[0] = pb as u32;
                    best_min = xmin.map(|v| v >> 1);
                }
                if err1 < best_err1 {
                    best_err1 = err1;
                    best_pbits[1] = pb as u32;
                    best_max = xmax.map(|v| v >> 1);
                }
            }
        } else {
            let mut best_err = 1e9f32;
            for pb in 0..2i32 {
                let xmin: Quad = core::array::from_fn(|c| quant(xl[c], pb));
                let xmax: Quad = core::array::from_fn(|c| quant(xh[c], pb));
                let scaled_low = scale_color(&xmin, p);
                let scaled_high = scale_color(&xmax, p);
                let mut err = 0f32;
                for i in 0..total_comps {
                    let e0 = f32::from(scaled_low[i]) / 255.0 - xl[i];
                    let e1 = f32::from(scaled_high[i]) / 255.0 - xh[i];
                    err += e0 * e0 + e1 * e1;
                }
                if err < best_err {
                    best_err = err;
                    best_pbits = [pb as u32; 2];
                    best_min = xmin.map(|v| v >> 1);
                    best_max = xmax.map(|v| v >> 1);
                }
            }
        }
        fix_degenerate_endpoints(mode, &mut best_min, &mut best_max, &xl, &xh, (iscalep >> 1) as u32);
        if r.best_err == u64::MAX || best_min != r.low || best_max != r.high || best_pbits != r.pbits {
            evaluate_solution(&best_min, &best_max, best_pbits, p, r);
        }
    } else {
        let iscale = (1i32 << p.comp_bits) - 1;
        let scale = iscale as f32;
        let mut trial_min: Quad = core::array::from_fn(|c| ((xl[c] * scale + 0.5) as i32).clamp(0, 255) as u8);
        let mut trial_max: Quad = core::array::from_fn(|c| ((xh[c] * scale + 0.5) as i32).clamp(0, 255) as u8);
        fix_degenerate_endpoints(mode, &mut trial_min, &mut trial_max, &xl, &xh, iscale as u32);
        if r.best_err == u64::MAX || trial_min != r.low || trial_max != r.high {
            let pbits = r.pbits;
            evaluate_solution(&trial_min, &trial_max, pbits, p, r);
        }
    }
    r.best_err
}

/// The endpoints that fit `pixels` best for the indices `selectors` (least squares, by the normal equations), 0 to 255
/// a channel; alpha 255 unless `alpha`. A channel the fit puts outside 0 to 255 whose pixels are all one value takes
/// that value.
fn least_squares(pixels: &[Quad], selectors: &[u8], wx: &[Vec4], alpha: bool) -> (Vec4, Vec4) {
    let nc = if alpha { 4 } else { 3 };
    let (mut z00, mut z10, mut z11) = (0f32, 0f32, 0f32);
    let mut q00 = [0f32; 4];
    let mut t = [0f32; 4];
    for (c, &sel) in pixels.iter().zip(selectors) {
        let w = wx[usize::from(sel)];
        z00 += w[0];
        z10 += w[1];
        z11 += w[2];
        for k in 0..nc {
            q00[k] += w[3] * f32::from(c[k]);
            t[k] += f32::from(c[k]);
        }
    }
    let z01 = z10;
    let mut det = z00 * z11 - z01 * z10;
    if det != 0.0 {
        det = 1.0 / det;
    }
    let (iz00, iz01, iz10, iz11) = (z11 * det, -z01 * det, -z10 * det, z00 * det);
    let mut xl = [255f32; 4];
    let mut xh = [255f32; 4];
    for k in 0..nc {
        let q10 = t[k] - q00[k];
        xl[k] = iz00 * q00[k] + iz01 * q10;
        xh[k] = iz10 * q00[k] + iz11 * q10;
    }
    for k in 0..nc {
        if xl[k] < 0.0 || xh[k] > 255.0 {
            let lo = pixels.iter().map(|c| c[k]).min().unwrap_or(0);
            let hi = pixels.iter().map(|c| c[k]).max().unwrap_or(0);
            if lo == hi {
                xl[k] = f32::from(lo);
                xh[k] = f32::from(hi);
            }
        }
    }
    (xl, xh)
}

/// [`least_squares`] of alpha alone (mode 5's alpha).
fn least_squares_alpha(pixels: &[Quad], selectors: &[u8], wx: &[Vec4]) -> (f32, f32) {
    let (mut z00, mut z10, mut z11) = (0f32, 0f32, 0f32);
    let (mut q00, mut t) = (0f32, 0f32);
    for (c, &sel) in pixels.iter().zip(selectors) {
        let w = wx[usize::from(sel)];
        z00 += w[0];
        z10 += w[1];
        z11 += w[2];
        q00 += w[3] * f32::from(c[3]);
        t += f32::from(c[3]);
    }
    let q10 = t - q00;
    let z01 = z10;
    let mut det = z00 * z11 - z01 * z10;
    if det != 0.0 {
        det = 1.0 / det;
    }
    let (iz00, iz01, iz10, iz11) = (z11 * det, -z01 * det, -z10 * det, z00 * det);
    let mut xl = iz00 * q00 + iz01 * q10;
    let mut xh = iz10 * q00 + iz11 * q10;
    if xl < 0.0 || xh > 255.0 {
        let lo = pixels.iter().map(|c| c[3]).min().unwrap_or(0);
        let hi = pixels.iter().map(|c| c[3]).max().unwrap_or(0);
        if lo == hi {
            xl = f32::from(lo);
            xh = f32::from(hi);
        }
    }
    (xl, xh)
}

/// One subset encoded in `mode` (`color_cell_compression`): its endpoints along its principal axis, refined by least
/// squares (and with an uber level, by moved indices), or for one colour in mode 1 or 7 from the tables.
fn color_cell_compression(mode: u32, p: &Cell<'_>, comp: &Params) -> CellResult {
    debug_assert!(mode == 6 || mode == 7 || !p.has_alpha);
    let mut r = CellResult::NONE;
    let n = p.pixels.len();

    // (a subset of one colour in mode 1 or 7: the table's pair)
    let first = p.pixels[0];
    if mode == 1 && p.pixels.iter().all(|c| c[..3] == first[..3]) {
        pack_mode1_one_color(p, &mut r, [first[0], first[1], first[2]].map(usize::from));
        r.selectors[..n].fill(MODE1_ONE_COLOR_INDEX as u8);
        return r;
    }
    if mode == 7 && p.pixels.iter().all(|c| *c == first) {
        pack_mode7_one_color(p, &mut r, first.map(usize::from));
        r.selectors[..n].fill(MODE7_ONE_COLOR_INDEX as u8);
        return r;
    }

    // (the mean colour and the principal axis)
    let mut sum = [0f32; 4];
    for c in p.pixels {
        sum = add(sum, vec_of(c));
    }
    let mean_scaled = mul(sum, 1.0 / n as f32);
    let mean = saturate4(mul(sum, 1.0 / (n as f32 * 255.0)));

    let mut axis = [0f32; 4];
    if p.has_alpha {
        // (an incremental PCA for RGBA: simple)
        for (i, c) in p.pixels.iter().enumerate() {
            let color = sub(vec_of(c), mean_scaled);
            let a = mul(color, color[0]);
            let b = mul(color, color[1]);
            let cc = mul(color, color[2]);
            let d = mul(color, color[3]);
            let mut nv = if i > 0 { axis } else { color };
            normalize(&mut nv);
            axis[0] += dot(a, nv);
            axis[1] += dot(b, nv);
            axis[2] += dot(cc, nv);
            axis[3] += dot(d, nv);
        }
        normalize(&mut axis);
    } else {
        // (the covariance's dominant eigenvector for RGB, by three power iterations: no per-pixel normalizing)
        let mut cov = [0f32; 6];
        for c in p.pixels {
            let r_ = f32::from(c[0]) - mean_scaled[0];
            let g = f32::from(c[1]) - mean_scaled[1];
            let b = f32::from(c[2]) - mean_scaled[2];
            cov[0] += r_ * r_;
            cov[1] += r_ * g;
            cov[2] += r_ * b;
            cov[3] += g * g;
            cov[4] += g * b;
            cov[5] += b * b;
        }
        let (mut vfr, mut vfg, mut vfb) = (0.9f32, 1.0f32, 0.7f32);
        for _ in 0..3 {
            let mut r_ = vfr * cov[0] + vfg * cov[1] + vfb * cov[2];
            let mut g = vfr * cov[1] + vfg * cov[3] + vfb * cov[4];
            let mut b = vfr * cov[2] + vfg * cov[4] + vfb * cov[5];
            let mut m = r_.abs().max(g.abs()).max(b.abs());
            if m > 1e-10 {
                m = 1.0 / m;
                r_ *= m;
                g *= m;
                b *= m;
            }
            vfr = r_;
            vfg = g;
            vfb = b;
        }
        let mut len = vfr * vfr + vfg * vfg + vfb * vfb;
        if len >= 1e-10 {
            len = 1.0 / len.sqrt();
            axis = [vfr * len, vfg * len, vfb * len, 0.0];
        }
    }
    if dot(axis, axis) < 0.5 {
        let a = if p.has_alpha { 1.0 } else { 0.0 };
        axis = if p.perceptual { [0.213, 0.715, 0.072, 0.715 * a] } else { [1.0, 1.0, 1.0, a] };
        normalize(&mut axis);
    }

    // (the pixels' extent along the axis)
    let (mut l, mut h) = (1e9f32, -1e9f32);
    for c in p.pixels {
        let d = dot(sub(vec_of(c), mean_scaled), axis);
        l = if l < d { l } else { d };
        h = if h > d { h } else { d };
    }
    l *= 1.0 / 255.0;
    h *= 1.0 / 255.0;
    let mut min_color = saturate4(add(mean, mul(axis, l)));
    let mut max_color = saturate4(add(mean, mul(axis, h)));
    let white = [1f32; 4];
    if dot(min_color, white) > dot(max_color, white) {
        core::mem::swap(&mut min_color, &mut max_color);
    }

    // (the axis's endpoints first, then least squares on the indices they gave)
    if find_optimal_solution(mode, min_color, max_color, p, &mut r) == 0 {
        return r;
    }
    let refine = |sel: &[u8; 16], r: &mut CellResult| -> u64 {
        let (xl, xh) = least_squares(p.pixels, &sel[..n], p.selector_weightsx, p.has_alpha);
        find_optimal_solution(mode, mul(xl, 1.0 / 255.0), mul(xh, 1.0 / 255.0), p, r)
    };
    if comp.least_squares {
        let sel = r.selectors;
        if refine(&sel, &mut r) == 0 {
            return r;
        }
    }

    if comp.uber_level > 0 {
        // (the least indices raised, then the most lowered, then both, each refit: somewhat as a cluster fit)
        let sel0 = r.selectors;
        let top = p.selector_weights.len() - 1;
        let min_sel = sel0[..n].iter().copied().min().unwrap_or(0);
        let max_sel = sel0[..n].iter().copied().max().unwrap_or(0);
        let mut sel1 = [0u8; 16];
        for i in 0..n {
            let s = sel0[i];
            sel1[i] = if s == min_sel && usize::from(s) < top { s + 1 } else { s };
        }
        if refine(&sel1, &mut r) == 0 {
            return r;
        }
        for i in 0..n {
            let s = sel0[i];
            sel1[i] = if s == max_sel && s > 0 { s - 1 } else { s };
        }
        if refine(&sel1, &mut r) == 0 {
            return r;
        }
        for i in 0..n {
            let s = sel0[i];
            sel1[i] = if s == min_sel && usize::from(s) < top {
                s + 1
            } else if s == max_sel && s > 0 {
                s - 1
            } else {
                s
            };
        }
        if refine(&sel1, &mut r) == 0 {
            return r;
        }
        // (from uber level 2: the indices stretched one way or the other, to use the endpoints' extrapolation)
        let thresh = (n as u64 * 56) >> 4;
        if comp.uber_level >= 2 && r.best_err > thresh {
            let max_selector = top as i32;
            let q = if comp.uber_level >= 4 { comp.uber_level as i32 - 2 } else { 1 };
            for ly in -q..=1 {
                for hy in (max_selector - 1)..=(max_selector + q) {
                    if ly == 0 && hy == max_selector {
                        continue;
                    }
                    for i in 0..n {
                        let v = (max_selector as f32 * (f32::from(sel0[i]) - ly as f32) / (hy as f32 - ly as f32)
                            + 0.5)
                            .floor();
                        sel1[i] = v.clamp(0.0, max_selector as f32) as u8;
                    }
                    if refine(&sel1, &mut r) == 0 {
                        return r;
                    }
                }
            }
        }
    }

    // (mode 1 and 7: the subset's mean colour from the tables, when that comes nearer)
    if mode == 1 || mode == 7 {
        let mut avg = r;
        let q = |v: f32| (0.5 + v * 255.0) as i32 as usize;
        let avg_err = if mode == 1 {
            pack_mode1_one_color(p, &mut avg, [q(mean[0]), q(mean[1]), q(mean[2])])
        } else {
            pack_mode7_one_color(p, &mut avg, [q(mean[0]), q(mean[1]), q(mean[2]), q(mean[3])])
        };
        if avg_err < r.best_err {
            r = avg;
            let index = if mode == 1 { MODE1_ONE_COLOR_INDEX } else { MODE7_ONE_COLOR_INDEX };
            r.selectors[..n].fill(index as u8);
            r.best_err = avg_err;
        }
    }
    r
}

// ---- the partition estimate (modes 1 and 7)

/// A subset's error estimated cheaply: its endpoints its bounding box's corners, each pixel's index from its
/// projection on the box's diagonal. Stops once past `best_so_far`.
fn estimate_cell(pixels: &[Quad], perceptual: bool, w: &[u32; 4], best_so_far: u64, mode7: bool) -> u64 {
    let (nc, weights): (usize, &[u32]) = if mode7 { (4, &WEIGHTS2[..]) } else { (3, &WEIGHTS3[..]) };
    let n = weights.len();
    let mut lo = [255u8; 4];
    let mut hi = [0u8; 4];
    for c in pixels {
        for k in 0..nc {
            lo[k] = lo[k].min(c[k]);
            hi[k] = hi[k].max(c[k]);
        }
    }
    if !mode7 {
        lo[3] = 0;
        hi[3] = 0;
    }
    let mut colors = [[0u8; 4]; 8];
    colors[0] = lo;
    colors[n - 1] = hi;
    for i in 1..n - 1 {
        for k in 0..nc {
            colors[i][k] = ((u32::from(lo[k]) * (64 - weights[i]) + u32::from(hi[k]) * weights[i] + 32) >> 6) as u8;
        }
    }
    let axis: [i32; 4] = core::array::from_fn(|k| if k < nc { i32::from(hi[k]) - i32::from(lo[k]) } else { 0 });
    let project = |c: &Quad| -> i32 { (0..nc).map(|k| axis[k] * i32::from(c[k])).sum() };
    let mut thresh = [0i32; 7];
    for i in 0..n - 1 {
        thresh[i] = (project(&colors[i]) + project(&colors[i + 1]) + 1) >> 1;
    }
    let yccs: [(i32, i32, i32); 8] = core::array::from_fn(|j| ycc(&colors[j]));

    let mut total = 0u64;
    for c in pixels {
        let d = project(c);
        let s = (0..n - 1).rev().find(|&k| d >= thresh[k]).map_or(0, |k| k + 1);
        let e = if perceptual {
            let (l1, cr1, cb1) = yccs[s];
            let (l2, cr2, cb2) = ycc(c);
            let (dl, dcr, dcb) = ((l1 - l2) >> 8, (cr1 - cr2) >> 8, (cb1 - cb2) >> 8);
            let da = if mode7 { i32::from(c[3]) - i32::from(colors[s][3]) } else { 0 };
            u64::from(w[0]) * (dl * dl) as u64
                + u64::from(w[1]) * (dcr * dcr) as u64
                + u64::from(w[2]) * (dcb * dcb) as u64
                + if mode7 { u64::from(w[3]) * (da * da) as u64 } else { 0 }
        } else {
            let e = &colors[s];
            let d: [i32; 4] = core::array::from_fn(|k| i32::from(e[k]) - i32::from(c[k]));
            u64::from(w[0]) * (d[0] * d[0]) as u64
                + u64::from(w[1]) * (d[1] * d[1]) as u64
                + u64::from(w[2]) * (d[2] * d[2]) as u64
                + if mode7 { u64::from(w[3]) * (d[3] * d[3]) as u64 } else { 0 }
        };
        total += e;
        if total > best_so_far {
            break;
        }
    }
    total
}

/// The two-subset partition mode 1 or 7 is encoded with: each tried in the order they are used most, scored by
/// [`estimate_cell`], the filter bank skipping the unlikely ones after the 14th.
fn estimate_partition(pixels: &[Quad; 16], comp: &Params, w: &[u32; 4], mode: u32) -> usize {
    let total = comp.max_partitions.min(MAX_PARTITIONS) as usize;
    if total <= 1 {
        return 0;
    }
    let mut best_err = u64::MAX;
    let mut best_partition = 0usize;
    let mut best_key_partition = 0usize;
    let mut iter = 0;
    while iter < total && best_err > 0 {
        let partition = usize::from(SORTED_PARTITIONS[iter]);
        if comp.partition_filterbank && (14..=34).contains(&iter) {
            let key_bit = 1u32 << (best_key_partition + 1);
            if PARTITION_PREDICTORS[partition] & key_bit == 0 {
                if iter == 34 {
                    break;
                }
                iter += 1;
                continue;
            }
        }
        let (subsets, _, counts) = split(pixels, partition);
        let mut err = 0u64;
        for s in 0..2 {
            if err >= best_err {
                break;
            }
            err += estimate_cell(&subsets[s][..counts[s]], comp.perceptual, w, best_err, mode == 7);
        }
        if err < best_err {
            best_err = err;
            best_partition = partition;
        }
        // (the checkerboard not best against the more used patterns: the rarer ones after it will not be either)
        if partition == 34 && best_partition != 34 {
            break;
        }
        if iter == 13 {
            best_key_partition = best_partition;
        }
        iter += 1;
    }
    best_partition
}

/// A block's pixels split by a two-subset partition: each subset's pixels, their places in the block, and how many.
fn split(pixels: &[Quad; 16], partition: usize) -> ([[Quad; 16]; 2], [[u8; 16]; 2], [usize; 2]) {
    let mut colors = [[[0u8; 4]; 16]; 2];
    let mut index = [[0u8; 16]; 2];
    let mut counts = [0usize; 2];
    for (i, &s) in PARTITION2[partition].iter().enumerate() {
        let s = usize::from(s);
        colors[s][counts[s]] = pixels[i];
        index[s][counts[s]] = i as u8;
        counts[s] += 1;
    }
    (colors, index, counts)
}

// ---- the block

/// A block's encoding, before its bits are laid out (`bc7_optimization_results`).
#[derive(Debug, Clone, Copy, Default)]
struct Encoding {
    mode: u32,
    partition: u32,
    selectors: [u8; 16],
    alpha_selectors: [u8; 16],
    low: [Quad; 2],
    high: [Quad; 2],
    pbits: [[u32; 2]; 2],
    rotation: u32,
    index_selector: u32,
}

/// A block's 128 bits, filled from the lowest.
#[derive(Default)]
struct Bits {
    bits: u128,
    at: u32,
}

impl Bits {
    fn put(&mut self, v: u32, n: u32) {
        debug_assert!(n <= 32 && u64::from(v) < (1u64 << n), "{v} in {n} bits");
        self.bits |= u128::from(v & ((1u64 << n) - 1) as u32) << self.at;
        self.at += n;
    }
}

/// The block's bits (`encode_bc7_block`): each subset's endpoints and indices turned around where its anchor's index
/// would need its top bit, then laid out as the mode says.
fn encode(e: &Encoding) -> [u8; 16] {
    let mode = e.mode as usize;
    debug_assert!(matches!(mode, 1 | 5 | 6 | 7), "mode {mode} is not made");
    let subsets = NUM_SUBSETS[mode];
    let partition: [u8; 16] = if subsets == 1 { [0; 16] } else { PARTITION2[e.partition as usize] };
    let separate_alpha = mode == 4 || mode == 5;
    let mut color_sel = e.selectors;
    let mut alpha_sel = e.alpha_selectors;
    let mut low = e.low;
    let mut high = e.high;
    let mut pbits = e.pbits;
    let mut anchors = [0usize; 2];
    let color_bits = COLOR_INDEX_BITS[mode] + e.index_selector;
    let alpha_bits = ALPHA_INDEX_BITS[mode].saturating_sub(e.index_selector);
    for k in 0..subsets {
        let anchor = if k == 0 { 0 } else { usize::from(ANCHOR_SECOND_SUBSET[e.partition as usize]) };
        anchors[k] = anchor;
        let num = 1u32 << color_bits;
        if u32::from(color_sel[anchor]) & (num >> 1) != 0 {
            for i in 0..16 {
                if usize::from(partition[i]) == k {
                    color_sel[i] = (num - 1) as u8 - color_sel[i];
                }
            }
            if separate_alpha {
                for q in 0..3 {
                    core::mem::swap(&mut low[k][q], &mut high[k][q]);
                }
            } else {
                core::mem::swap(&mut low[k], &mut high[k]);
            }
            if !SHARED_PBITS[mode] {
                pbits[k].swap(0, 1);
            }
        }
        if separate_alpha {
            let num = 1u32 << alpha_bits;
            if u32::from(alpha_sel[anchor]) & (num >> 1) != 0 {
                for i in 0..16 {
                    if usize::from(partition[i]) == k {
                        alpha_sel[i] = (num - 1) as u8 - alpha_sel[i];
                    }
                }
                core::mem::swap(&mut low[k][3], &mut high[k][3]);
            }
        }
    }

    let mut bits = Bits::default();
    bits.put(1 << mode, mode as u32 + 1);
    if mode == 4 || mode == 5 {
        bits.put(e.rotation, 2);
    }
    if mode == 4 {
        bits.put(e.index_selector, 1);
    }
    if PARTITION_BITS[mode] > 0 {
        bits.put(e.partition, PARTITION_BITS[mode]);
    }
    let comps = if mode >= 4 { 4 } else { 3 };
    for comp in 0..comps {
        let precision = if comp == 3 { ALPHA_PRECISION[mode] } else { COLOR_PRECISION[mode] };
        for s in 0..subsets {
            bits.put(u32::from(low[s][comp]), precision);
            bits.put(u32::from(high[s][comp]), precision);
        }
    }
    if HAS_PBITS[mode] {
        for pb in &pbits[..subsets] {
            bits.put(pb[0], 1);
            if !SHARED_PBITS[mode] {
                bits.put(pb[1], 1);
            }
        }
    }
    let is_anchor = |idx: usize| anchors[..subsets].contains(&idx);
    let (first, first_bits, second, second_bits) = if e.index_selector != 0 {
        (&alpha_sel, alpha_bits, &color_sel, color_bits)
    } else {
        (&color_sel, color_bits, &alpha_sel, alpha_bits)
    };
    for idx in 0..16 {
        bits.put(u32::from(first[idx]), first_bits - u32::from(is_anchor(idx)));
    }
    if separate_alpha {
        for idx in 0..16 {
            bits.put(u32::from(second[idx]), second_bits - u32::from(is_anchor(idx)));
        }
    }
    debug_assert_eq!(bits.at, 128);
    bits.bits.to_le_bytes()
}

/// Mode 5 for a block with alpha: the colour as one subset of 2-bit indices, alpha apart with its own (its ends the
/// block's least and most alpha, refit by least squares). The encoding and its error, colour and alpha together.
fn mode5(pixels: &[Quad; 16], comp: &Params, weights: [u32; 4], mut lo_a: u32, mut hi_a: u32) -> (Encoding, u64) {
    let p = Cell {
        pixels,
        selector_weights: &WEIGHTS2,
        selector_weightsx: &WEIGHTS2X,
        comp_bits: 7,
        weights,
        has_alpha: false,
        has_pbits: false,
        endpoints_share_pbit: false,
        perceptual: comp.perceptual,
    };
    let r = color_cell_compression(5, &p, comp);
    let mut err = r.best_err;
    let mut e = Encoding { mode: 5, selectors: r.selectors, ..Encoding::default() };
    e.low[0] = r.low;
    e.high[0] = r.high;
    if lo_a == hi_a {
        e.low[0][3] = lo_a as u8;
        e.high[0][3] = hi_a as u8;
        e.alpha_selectors = [0; 16];
        return (e, err);
    }
    let mut alpha_err = u64::MAX;
    let passes = if comp.uber_level >= 1 { 3 } else { 2 };
    for pass in 0..passes {
        let v0 = lo_a as i32;
        let v3 = hi_a as i32;
        let vals = [v0, (v0 * (64 - 21) + v3 * 21 + 32) >> 6, (v0 * (64 - 43) + v3 * 43 + 32) >> 6, v3];
        let mut trial = [0u8; 16];
        let mut trial_err = 0u64;
        for (i, c) in pixels.iter().enumerate() {
            let a = i32::from(c[3]);
            let mut s = 0;
            let mut be = (a - vals[0]).abs();
            for (k, v) in vals.iter().enumerate().skip(1) {
                let d = (a - v).abs();
                if d < be {
                    be = d;
                    s = k;
                }
            }
            trial[i] = s as u8;
            trial_err += u64::from((be * be) as u32) * u64::from(weights[3]);
        }
        if trial_err < alpha_err {
            alpha_err = trial_err;
            e.low[0][3] = lo_a as u8;
            e.high[0][3] = hi_a as u8;
            e.alpha_selectors = trial;
        }
        if pass != passes - 1 {
            let (xl, xh) = least_squares_alpha(pixels, &trial, &WEIGHTS2X);
            let mut new_lo = ((xl + 0.5).floor() as i32).clamp(0, 255) as u32;
            let mut new_hi = ((xh + 0.5).floor() as i32).clamp(0, 255) as u32;
            if new_lo > new_hi {
                core::mem::swap(&mut new_lo, &mut new_hi);
            }
            if new_lo == lo_a && new_hi == hi_a {
                break;
            }
            lo_a = new_lo;
            hi_a = new_hi;
        }
    }
    err += alpha_err;
    (e, err)
}

/// Mode 1 or 7 over the estimated partition: both subsets encoded, or `None` once their error passes `best_err`.
fn two_subsets(
    pixels: &[Quad; 16],
    comp: &Params,
    weights: [u32; 4],
    mode: u32,
    best_err: u64,
) -> Option<(Encoding, u64)> {
    let partition = estimate_partition(pixels, comp, &weights, mode);
    let (colors, index, counts) = split(pixels, partition);
    let (weights_of, weightsx_of, comp_bits): (&'static [u32], &'static [Vec4], u32) =
        if mode == 7 { (&WEIGHTS2[..], &WEIGHTS2X[..], 5) } else { (&WEIGHTS3[..], &WEIGHTS3X[..], 6) };
    let mut results = [CellResult::NONE; 2];
    let mut err = 0u64;
    for s in 0..2 {
        let p = Cell {
            pixels: &colors[s][..counts[s]],
            selector_weights: weights_of,
            selector_weightsx: weightsx_of,
            comp_bits,
            weights,
            has_alpha: mode == 7,
            has_pbits: true,
            endpoints_share_pbit: mode == 1,
            perceptual: comp.perceptual,
        };
        results[s] = color_cell_compression(mode, &p, comp);
        err += results[s].best_err;
        if err > best_err {
            return None;
        }
    }
    let mut e = Encoding { mode, partition: partition as u32, ..Encoding::default() };
    for s in 0..2 {
        for i in 0..counts[s] {
            e.selectors[usize::from(index[s][i])] = results[s].selectors[i];
        }
        e.low[s] = results[s].low;
        e.high[s] = results[s].high;
        e.pbits[s][0] = results[s].pbits[0];
        if mode == 7 {
            e.pbits[s][1] = results[s].pbits[1];
        }
    }
    Some((e, err))
}

/// A block with alpha: mode 6 with alpha, then mode 5 and mode 7 when they are on and mode 6 was not exact.
fn alpha_block(pixels: &[Quad; 16], comp: &Params, weights: [u32; 4]) -> [u8; 16] {
    let p = Cell {
        pixels,
        selector_weights: &WEIGHTS4,
        selector_weightsx: &WEIGHTS4X,
        comp_bits: 7,
        weights,
        has_alpha: true,
        has_pbits: true,
        endpoints_share_pbit: false,
        perceptual: comp.perceptual,
    };
    let r = color_cell_compression(6, &p, comp);
    let mut best_err = r.best_err;
    let mut best = Encoding { mode: 6, selectors: r.selectors, ..Encoding::default() };
    best.low[0] = r.low;
    best.high[0] = r.high;
    best.pbits[0] = r.pbits;

    if best_err > 0 && comp.mode5_for_alpha {
        let lo_a = pixels.iter().map(|c| u32::from(c[3])).min().unwrap_or(0);
        let hi_a = pixels.iter().map(|c| u32::from(c[3])).max().unwrap_or(0);
        let (e, err) = mode5(pixels, comp, weights, lo_a, hi_a);
        if err < best_err {
            best_err = err;
            best = e;
        }
    }
    if best_err > 0
        && comp.mode7_for_alpha
        && let Some((e, err)) = two_subsets(pixels, comp, weights, 7, best_err)
        && err < best_err
    {
        best = e;
    }
    encode(&best)
}

/// An opaque block: mode 6, then mode 1 when mode 6 was not exact and mode 1's partitions are on.
fn opaque_block(pixels: &[Quad; 16], comp: &Params, weights: [u32; 4]) -> [u8; 16] {
    let p = Cell {
        pixels,
        selector_weights: &WEIGHTS4,
        selector_weightsx: &WEIGHTS4X,
        comp_bits: 7,
        weights,
        has_alpha: false,
        has_pbits: true,
        endpoints_share_pbit: false,
        perceptual: comp.perceptual,
    };
    let r = color_cell_compression(6, &p, comp);
    let best_err = r.best_err;
    let mut best = Encoding { mode: 6, selectors: r.selectors, ..Encoding::default() };
    best.low[0] = r.low;
    best.high[0] = r.high;
    best.pbits[0] = r.pbits;

    if best_err > 0
        && comp.max_partitions > 0
        && let Some((e, err)) = two_subsets(pixels, comp, weights, 1, best_err)
        && err < best_err
    {
        best = e;
    }
    encode(&best)
}

#[cfg(test)]
mod tests;
