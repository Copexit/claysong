//! The kernel: f_808226e0's cell rasterization and Hi-Z pyramid (+0x48c..+0x117c), bit for bit.
//!
//! Three phases, as the game's loop has them:
//!
//! 1. Each heightfield cell's eight corners projected (on AVX2 + FMA eight lanes at once, else one by one with the same
//!    fused operations in the same order: the same bits either way), its screen rectangle found and clamped, and the
//!    rectangle ORed into the tiles: a tile's coverage mask, its status flags and its depth (the larger). The game does
//!    this pixel by pixel with a division each; here a tile at a time, its rows' bits spread by table (4x4 tiles) or by
//!    loop (smaller tiles). The pixel count it hands back (w8) is the game's: the rectangle's pixels, less the
//!    interior tiles' when its fast path is on (the game counts an interior tile once).
//! 2. Each tile classified (not full: the far depth; full and far: flagged), the four stats, the global min / max /
//!    flags, and the first Hi-Z level reduced from the tiles.
//! 3. The Hi-Z levels reduced from each other, and the highest level the occlusion test may use.
//!
//! Arm's float rules where they differ from IEEE's comparisons: the first corner of a cell at a height of 1 or more
//! starts its box with FMINNM / FMAXNM (a NaN corner gives the other operand), and the depths' min / max keep the
//! game's "not yet set" test (a negative value) and its compare order, so a NaN goes where the game's goes.
//!
//! The memory is the guest's, through host pointers the hook resolved for exactly the ranges read and written
//! ([`Mem`]). A cell whose rectangle falls outside the tiles (a screen the tiles do not cover) stops the kernel: the
//! hook hands the whole call to the lifted code, which does it again over the tiles already ORed (an OR and a max: the
//! same tiles whatever the kernel left).

// (the game's compares, NaN and all: `!(a < b)` is not `a >= b`)
#![allow(clippy::neg_cmp_op_on_partial_ord)]

/// A guest range as the kernel takes it: a host pointer and its length. Every load and store is checked against the
/// length; stores and loads are unaligned and in the order the game makes them (the ranges may overlap, as the game's
/// may).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mem {
    p: *mut u8,
    len: usize,
}

impl Mem {
    /// The `len` bytes at `p`.
    ///
    /// # Safety
    ///
    /// `[p, p + len)` stays readable (and writable, for a range the kernel writes) while the kernel runs.
    pub const unsafe fn new(p: *mut u8, len: usize) -> Self {
        Self { p, len }
    }

    #[inline(always)]
    fn at(self, off: usize, n: usize) -> *mut u8 {
        assert!(off <= self.len && n <= self.len - off, "occ_raster: an access outside its resolved range");
        // SAFETY: off <= len: inside (or one past) the range `new` was given.
        unsafe { self.p.add(off) }
    }

    #[inline(always)]
    pub fn u8(self, off: usize) -> u8 {
        // SAFETY: `at` checked the byte inside the range, readable by `new`'s contract.
        unsafe { self.at(off, 1).read() }
    }

    #[inline(always)]
    pub fn u16(self, off: usize) -> u16 {
        // SAFETY: as `u8`, for 2 bytes.
        unsafe { self.at(off, 2).cast::<u16>().read_unaligned() }
    }

    #[inline(always)]
    pub fn u32(self, off: usize) -> u32 {
        // SAFETY: as `u8`, for 4 bytes.
        unsafe { self.at(off, 4).cast::<u32>().read_unaligned() }
    }

    #[inline(always)]
    pub fn f32(self, off: usize) -> f32 {
        // SAFETY: as `u8`, for 4 bytes.
        f32::from_bits(unsafe { self.at(off, 4).cast::<u32>().read_unaligned() })
    }

    #[inline(always)]
    pub fn set_u8(self, off: usize, v: u8) {
        // SAFETY: as `u8`; writable by `new`'s contract.
        unsafe { self.at(off, 1).write(v) }
    }

    #[inline(always)]
    pub fn set_u16(self, off: usize, v: u16) {
        // SAFETY: as `set_u8`, for 2 bytes.
        unsafe { self.at(off, 2).cast::<u16>().write_unaligned(v) }
    }

    #[inline(always)]
    pub fn set_f32(self, off: usize, v: f32) {
        // SAFETY: as `set_u8`, for 4 bytes.
        unsafe { self.at(off, 4).cast::<u32>().write_unaligned(v.to_bits()) }
    }
}

/// A tile: depth (f32) at 0, coverage mask (u16) at 4, pad flags (u8) at 6, status flags (u8) at 7.
pub(crate) const TILE: usize = 8;
/// A Hi-Z cell: min depth (f32) at 0, max depth (f32) at 4, flags (u8) at 8, 3 bytes of padding.
pub(crate) const MIP: usize = 12;
/// A Hi-Z level's description: width, height, offset (u16 each).
pub(crate) const MIP_DESC: usize = 6;
/// The stride of the x and z bounds records (the kernel reads their first four floats).
pub(crate) const BOUNDS: usize = 48;

/// What the kernel reads: the call's values (from the routine's object, its stack frame and registers) and its memory.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Args {
    pub grid_w: i32,
    pub grid_h: i32,
    pub tile_w: i32,
    pub tile_h: i32,
    pub screen_h: i32,
    pub tile_dim: u8,
    pub n_mips: u8,
    pub max_mip_cfg: u8,
    pub use_interior_fastpath: bool,

    pub flag_mask: u32,
    pub flag_hi_bit: u32,
    pub x_cnt: u32,
    pub z_cnt: u32,
    pub mip_cap: u32,
    pub mip_desc_cnt: u32,

    pub y_min: f32,
    pub y_range: f32,
    pub height_step: f32,
    pub far_depth: f32,
    pub cull_min_z: f32,
    pub clamp_depth_min: f32,
    pub flag_depth_thresh: f32,
    pub bias: f32,
    pub sw: f32,
    pub sw_m1: f32,
    pub sh: f32,
    pub sh_m1: f32,

    /// The transform's rows (the routine's +0x48c set-up).
    pub vx: [f32; 4],
    pub vy: [f32; 4],
    pub vz: [f32; 4],
    pub vw: [f32; 4],

    /// f32 a cell, `grid_w * grid_h`.
    pub heights: Mem,
    /// u8 a cell.
    pub cell_flags: Mem,
    /// [`BOUNDS`]-byte records, up to the last one read.
    pub x_bounds: Mem,
    pub z_bounds: Mem,
    /// [`MIP_DESC`]-byte descriptions (`None` when `n_mips` is 0).
    pub mip_descs: Option<Mem>,
    /// [`TILE`]-byte tiles, `tile_w * tile_h`.
    pub tiles: Mem,
    /// [`MIP`]-byte Hi-Z cells, `mip_cap` (`None` when `n_mips` is 0).
    pub mips: Option<Mem>,
}

/// What the kernel hands back besides the tiles and the Hi-Z cells.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Out {
    /// w8 at +0x117c.
    pub pixel_count: u32,
    /// self+0x690..0x69c.
    pub stats: [f32; 4],
    /// self+0x6a0.
    pub global_min: f32,
    /// self+0x6a4.
    pub global_max: f32,
    /// self+0x6a8.
    pub global_flags: u8,
    /// self+0x6da.
    pub max_mip_out: u8,
}

impl Out {
    /// The values as the bits the game stores, for exact comparison.
    #[cfg(test)]
    pub fn bits(&self) -> (u32, [u32; 4], u32, u32, u8, u8) {
        (
            self.pixel_count,
            self.stats.map(f32::to_bits),
            self.global_min.to_bits(),
            self.global_max.to_bits(),
            self.global_flags,
            self.max_mip_out,
        )
    }
}

/// Which code projects the corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Path {
    /// One corner at a time (any CPU).
    Scalar,
    /// Eight lanes (AVX2 + FMA).
    Avx2,
}

impl Path {
    /// The fastest this CPU runs (looked up once).
    pub fn detect() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *HAS.get_or_init(|| is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")) {
                return Self::Avx2;
            }
        }
        Self::Scalar
    }
}

/// The kernel on `a`'s memory: `None` when a cell's rectangle falls outside the tiles (the call is the lifted code's;
/// see the module's comment), else what it hands back. `path` [`Path::Avx2`] on a CPU without it runs the scalar
/// path.
pub(crate) fn run(a: &Args, path: Path) -> Option<Out> {
    #[cfg(target_arch = "x86_64")]
    if path == Path::Avx2 && Path::detect() == Path::Avx2 {
        // SAFETY: the CPU has AVX2 and FMA (detected just above).
        return unsafe { run_avx2(a) };
    }
    let _ = path;
    body::<false>(a)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn run_avx2(a: &Args) -> Option<Out> {
    body::<true>(a)
}

/// Arm's FPMinNum for a quiet NaN against a number (the other operand), else the IEEE minimum with Arm's NaN choice.
pub(crate) fn arm_fminnm(a: f32, b: f32) -> f32 {
    let (au, bu) = (a.to_bits(), b.to_bits());
    let (aq, bq) = (is_qnan(au), is_qnan(bu));
    if aq && !bq {
        return b;
    }
    if bq && !aq {
        return a;
    }
    if (au | bu) & 0x7fff_ffff == 0 {
        return f32::from_bits((au | bu) & 0x8000_0000);
    }
    if a.is_nan() || b.is_nan() {
        return nan_pick(au, bu);
    }
    if a < b { a } else { b }
}

/// Arm's FPMaxNum, as [`arm_fminnm`].
pub(crate) fn arm_fmaxnm(a: f32, b: f32) -> f32 {
    let (au, bu) = (a.to_bits(), b.to_bits());
    let (aq, bq) = (is_qnan(au), is_qnan(bu));
    if aq && !bq {
        return b;
    }
    if bq && !aq {
        return a;
    }
    if (au | bu) & 0x7fff_ffff == 0 {
        return f32::from_bits(au & bu & 0x8000_0000);
    }
    if a.is_nan() || b.is_nan() {
        return nan_pick(au, bu);
    }
    if a > b { a } else { b }
}

fn is_qnan(u: u32) -> bool {
    u & 0x7fc0_0000 == 0x7fc0_0000 && u & 0x007f_ffff != 0
}

/// Arm's NaN result: the first signalling NaN quietened, else the first operand quietened.
fn nan_pick(au: u32, bu: u32) -> f32 {
    if au & 0x7fff_ffff > 0x7f80_0000 && au & 0x0040_0000 == 0 {
        return f32::from_bits(au | 0x0040_0000);
    }
    if bu & 0x7fff_ffff > 0x7f80_0000 && bu & 0x0040_0000 == 0 {
        return f32::from_bits(bu | 0x0040_0000);
    }
    f32::from_bits(au | 0x0040_0000)
}

/// Arm's FCVTZS to 32 bits: toward zero, saturating, NaN to 0 (Rust's `as`).
#[inline(always)]
pub(crate) fn fcvtzs(v: f32) -> i32 {
    v as i32
}

/// A screen coordinate clamped to `[0, max_v]` as the game clamps it (the upper bound first, then a negative value to
/// 0), then truncated.
#[inline(always)]
pub(crate) fn clamp_screen(v: f32, max_v: f32) -> i32 {
    let mut c = v;
    if c > max_v {
        c = max_v;
    }
    if v < 0.0 {
        c = 0.0;
    }
    fcvtzs(c)
}

/// A cell's box on screen: min / max x, y (NDC) and z.
struct Bounds {
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
    min_z: f32,
    max_z: f32,
}

/// The eight corners' NDC x, y and clip z, from the corners' x (`px`), z (`pz`) and y (`py`), one at a time.
#[inline(always)]
fn corners_scalar(a: &Args, px: &[f32; 8], pz: &[f32; 8], py: &[f32; 8], need_z: bool) -> [[f32; 8]; 3] {
    let mut out = [[0.0f32; 8]; 3];
    for i in 0..8 {
        let wy = (-a.vw[2]).mul_add(py[i], a.vw[3]);
        let xy = (-a.vx[2]).mul_add(py[i], a.vx[3]);
        let yy = (-a.vy[2]).mul_add(py[i], a.vy[3]);
        let wxy = a.vw[0].mul_add(px[i], wy);
        let xxy = a.vx[0].mul_add(px[i], xy);
        let yxy = a.vy[0].mul_add(px[i], yy);
        let w = a.vw[1].mul_add(pz[i], wxy);
        let inv_w = 1.0 / w;
        out[0][i] = a.vx[1].mul_add(pz[i], xxy) * inv_w;
        out[1][i] = a.vy[1].mul_add(pz[i], yxy) * inv_w;
        if need_z {
            let zy = (-a.vz[2]).mul_add(py[i], a.vz[3]);
            let zxy = a.vz[0].mul_add(px[i], zy);
            out[2][i] = (-a.vz[1]).mul_add(pz[i], -zxy);
        }
    }
    out
}

/// [`corners_scalar`] on eight AVX2 lanes: the same fused operations in the same order (fnmadd is `-(a b) + c`,
/// fnmsub `-(a b) - c`, each rounded once: the scalar's `(-a) b + c` and `(-a) b + (-c)` exactly).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
fn corners_avx2(a: &Args, px: &[f32; 8], pz: &[f32; 8], py: &[f32; 8], need_z: bool) -> [[f32; 8]; 3] {
    use core::arch::x86_64::{
        _mm256_div_ps, _mm256_fmadd_ps, _mm256_fnmadd_ps, _mm256_fnmsub_ps, _mm256_loadu_ps, _mm256_mul_ps,
        _mm256_set1_ps, _mm256_storeu_ps,
    };
    let mut out = [[0.0f32; 8]; 3];
    // SAFETY: the loads and stores are of 8-float arrays; the CPU has AVX2 and FMA (this function's features).
    unsafe {
        let px = _mm256_loadu_ps(px.as_ptr());
        let pz = _mm256_loadu_ps(pz.as_ptr());
        let py = _mm256_loadu_ps(py.as_ptr());
        let s = |v: f32| _mm256_set1_ps(v);
        let wy = _mm256_fnmadd_ps(s(a.vw[2]), py, s(a.vw[3]));
        let xy = _mm256_fnmadd_ps(s(a.vx[2]), py, s(a.vx[3]));
        let yy = _mm256_fnmadd_ps(s(a.vy[2]), py, s(a.vy[3]));
        let wxy = _mm256_fmadd_ps(s(a.vw[0]), px, wy);
        let xxy = _mm256_fmadd_ps(s(a.vx[0]), px, xy);
        let yxy = _mm256_fmadd_ps(s(a.vy[0]), px, yy);
        let w = _mm256_fmadd_ps(s(a.vw[1]), pz, wxy);
        let x = _mm256_fmadd_ps(s(a.vx[1]), pz, xxy);
        let y = _mm256_fmadd_ps(s(a.vy[1]), pz, yxy);
        let inv_w = _mm256_div_ps(s(1.0), w);
        _mm256_storeu_ps(out[0].as_mut_ptr(), _mm256_mul_ps(x, inv_w));
        _mm256_storeu_ps(out[1].as_mut_ptr(), _mm256_mul_ps(y, inv_w));
        if need_z {
            let zy = _mm256_fnmadd_ps(s(a.vz[2]), py, s(a.vz[3]));
            let zxy = _mm256_fmadd_ps(s(a.vz[0]), px, zy);
            _mm256_storeu_ps(out[2].as_mut_ptr(), _mm256_fnmsub_ps(s(a.vz[1]), pz, zxy));
        }
    }
    out
}

/// A cell's eight corners projected and boxed. `need_z` (a height below 1, or NaN): the corners' z boxed too; else
/// the box's z is the far depth's, and its first corner starts the x and y box by FMINNM / FMAXNM.
#[inline(always)]
fn project<const SIMD: bool>(a: &Args, h: f32, xb: &[f32; 4], zb: &[f32; 4], need_z: bool) -> Bounds {
    let h2 = a.height_step + h;
    let (dx0, dx1) = (xb[2] - xb[0], xb[3] - xb[1]);
    let (dz0, dz1) = (zb[2] - zb[0], zb[3] - zb[1]);
    let (x00, x10) = (dx0.mul_add(h, xb[0]), dx1.mul_add(h, xb[1]));
    let (z00, z10) = (dz0.mul_add(h, zb[0]), dz1.mul_add(h, zb[1]));
    let y0 = a.y_range.mul_add(h, a.y_min);
    let (x01, x11) = (dx0.mul_add(h2, xb[0]), dx1.mul_add(h2, xb[1]));
    let (z01, z11) = (dz0.mul_add(h2, zb[0]), dz1.mul_add(h2, zb[1]));
    let y1 = a.y_range.mul_add(h2, a.y_min);

    let px = [x00, x00, x10, x10, x01, x01, x11, x11];
    let pz = [z00, z10, z00, z10, z01, z11, z01, z11];
    let py = [y0, y0, y0, y0, y1, y1, y1, y1];

    #[cfg(target_arch = "x86_64")]
    let [nx, ny, cz] = if SIMD {
        // SAFETY: SIMD is set only in `run_avx2`, on a CPU with AVX2 and FMA.
        unsafe { corners_avx2(a, &px, &pz, &py, need_z) }
    } else {
        corners_scalar(a, &px, &pz, &py, need_z)
    };
    #[cfg(not(target_arch = "x86_64"))]
    let [nx, ny, cz] = corners_scalar(a, &px, &pz, &py, need_z);

    let mut b;
    if need_z {
        b = Bounds {
            min_x: f32::MAX,
            max_x: -f32::MAX,
            min_y: f32::MAX,
            max_y: -f32::MAX,
            min_z: f32::MAX,
            max_z: -f32::MAX,
        };
        for i in 0..8 {
            if b.min_x > nx[i] {
                b.min_x = nx[i];
            }
            if b.min_y > ny[i] {
                b.min_y = ny[i];
            }
            if b.min_z > cz[i] {
                b.min_z = cz[i];
            }
            if b.max_x < nx[i] {
                b.max_x = nx[i];
            }
            if b.max_y < ny[i] {
                b.max_y = ny[i];
            }
            if b.max_z < cz[i] {
                b.max_z = cz[i];
            }
        }
    } else {
        b = Bounds {
            min_x: arm_fminnm(nx[0], f32::MAX),
            max_x: arm_fmaxnm(nx[0], -f32::MAX),
            min_y: arm_fminnm(ny[0], f32::MAX),
            max_y: arm_fmaxnm(ny[0], -f32::MAX),
            min_z: arm_fminnm(a.far_depth, f32::MAX),
            max_z: arm_fmaxnm(a.far_depth, -f32::MAX),
        };
        for i in 1..8 {
            if b.min_x > nx[i] {
                b.min_x = nx[i];
            }
            if b.min_y > ny[i] {
                b.min_y = ny[i];
            }
            if b.max_x < nx[i] {
                b.max_x = nx[i];
            }
            if b.max_y < ny[i] {
                b.max_y = ny[i];
            }
        }
    }
    b
}

/// Rows `ly0..=ly1` of a 4x4 tile: bit `4 r` set for each row r.
const Y_SPREAD4: [[u16; 4]; 4] = [
    [0x0001, 0x0011, 0x0111, 0x1111],
    [0x0000, 0x0010, 0x0110, 0x1110],
    [0x0000, 0x0000, 0x0100, 0x1100],
    [0x0000, 0x0000, 0x0000, 0x1000],
];

/// A tile touched: `mask` ORed in, `flag` ORed into its status, its depth raised to `depth` (the game's order).
#[inline(always)]
fn touch(tiles: Mem, i: usize, mask: u16, flag: u8, depth: f32) {
    let o = i * TILE;
    tiles.set_u16(o + 4, tiles.u16(o + 4) | mask);
    tiles.set_u8(o + 7, tiles.u8(o + 7) | flag);
    if tiles.f32(o) < depth {
        tiles.set_f32(o, depth);
    }
}

/// The two reads of a depth pair's "set" test: both 0 or more.
#[inline(always)]
fn valid(lo: f32, hi: f32) -> bool {
    lo >= 0.0 && hi >= 0.0
}

#[inline(always)]
#[allow(clippy::too_many_lines)]
fn body<const SIMD: bool>(a: &Args) -> Option<Out> {
    let mut pixel_count = 0u32;
    let td = a.tile_dim;
    let tdi = i32::from(td);
    let tile_w = a.tile_w;
    let tiles = a.tiles;

    // ---- phase 1: the cells into the tiles ----
    for iy in 0..a.grid_h {
        let row_base = u64::from(iy as u32) * u64::from(a.grid_w as u32);
        let zoff = if (iy as u32) < a.z_cnt { iy as usize * BOUNDS } else { 0 };
        let zb = [a.z_bounds.f32(zoff), a.z_bounds.f32(zoff + 4), a.z_bounds.f32(zoff + 8), a.z_bounds.f32(zoff + 12)];
        for ix in 0..a.grid_w {
            let idx = (row_base + u64::from(ix as u32)) as usize;
            let h = a.heights.f32(idx * 4);
            let raw_flag = a.cell_flags.u8(idx);
            let xoff = if (ix as u32) < a.x_cnt { ix as usize * BOUNDS } else { 0 };
            let xb =
                [a.x_bounds.f32(xoff), a.x_bounds.f32(xoff + 4), a.x_bounds.f32(xoff + 8), a.x_bounds.f32(xoff + 12)];

            let b = project::<SIMD>(a, h, &xb, &zb, !(h >= 1.0));
            if b.min_z < a.cull_min_z {
                continue;
            }

            let flag_hi = if b.min_z > a.flag_depth_thresh { 0 } else { a.flag_hi_bit };
            let cell_flag = (flag_hi | (u32::from(raw_flag) & a.flag_mask)) as u8;
            let cell_depth = if a.clamp_depth_min > b.max_z { a.clamp_depth_min } else { b.max_z };

            let sx0 = ((b.min_x + 1.0) * 0.5).mul_add(a.sw, a.bias);
            let sy0 = ((b.max_y + 1.0) * 0.5).mul_add(a.sh, -a.bias);
            let sx1 = ((b.max_x + 1.0) * 0.5).mul_add(a.sw, -a.bias);
            let sy1 = ((b.min_y + 1.0) * 0.5).mul_add(a.sh, a.bias);

            let x0 = clamp_screen(sx0, a.sw_m1);
            let x1 = clamp_screen(sx1, a.sw_m1);
            let y0 = a.screen_h.wrapping_sub(1).wrapping_sub(clamp_screen(sy0, a.sh_m1));
            let y1 = a.screen_h.wrapping_sub(1).wrapping_sub(clamp_screen(sy1, a.sh_m1));

            if x0 > x1 || y0 > y1 {
                continue;
            }
            // (a rectangle the tiles do not hold: the game writes outside them; the lifted code does it)
            if x0 < 0 || y0 < 0 || x1 / tdi >= tile_w || y1 / tdi >= a.tile_h {
                return None;
            }

            let rect_pixels = ((x1 - x0 + 1) as u32).wrapping_mul((y1 - y0 + 1) as u32);
            if a.use_interior_fastpath {
                let tx_in_lo = (x0 + tdi - 1) / tdi;
                let tx_in_hi = (x1 + 1) / tdi;
                let ty_in_lo = (y0 + tdi - 1) / tdi;
                let ty_in_hi = (y1 + 1) / tdi;
                if ty_in_lo < ty_in_hi && tx_in_lo < tx_in_hi {
                    let int_tiles = ((tx_in_hi - tx_in_lo) as u32).wrapping_mul((ty_in_hi - ty_in_lo) as u32);
                    pixel_count = pixel_count.wrapping_add(
                        rect_pixels.wrapping_sub(int_tiles.wrapping_mul(u32::from(td) * u32::from(td) - 1)),
                    );
                } else {
                    pixel_count = pixel_count.wrapping_add(rect_pixels);
                }
            } else {
                pixel_count = pixel_count.wrapping_add(rect_pixels);
            }

            let row_of = |ty: i32| ty as usize * tile_w as usize;
            if td == 4 {
                let (tx0, tx1) = (x0 >> 2, x1 >> 2);
                let (ty0, ty1) = (y0 >> 2, y1 >> 2);
                if tx0 == tx1 && ty0 == ty1 {
                    let lx = (1u32 << ((x1 & 3) + 1)).wrapping_sub(1u32 << (x0 & 3));
                    let mask = lx.wrapping_mul(u32::from(Y_SPREAD4[(y0 & 3) as usize][(y1 & 3) as usize])) as u16;
                    touch(tiles, row_of(ty0) + tx0 as usize, mask, cell_flag, cell_depth);
                } else {
                    for ty in ty0..=ty1 {
                        let ly0 = if ty == ty0 { y0 & 3 } else { 0 };
                        let ly1 = if ty == ty1 { y1 & 3 } else { 3 };
                        let y_spread = u32::from(Y_SPREAD4[ly0 as usize][ly1 as usize]);
                        let row = row_of(ty);
                        if tx0 == tx1 {
                            let lx = (1u32 << ((x1 & 3) + 1)).wrapping_sub(1u32 << (x0 & 3));
                            touch(tiles, row + tx0 as usize, lx.wrapping_mul(y_spread) as u16, cell_flag, cell_depth);
                        } else {
                            // (the left edge tile)
                            let lx_left = 0x10u32.wrapping_sub(1u32 << (x0 & 3));
                            touch(
                                tiles,
                                row + tx0 as usize,
                                lx_left.wrapping_mul(y_spread) as u16,
                                cell_flag,
                                cell_depth,
                            );
                            // (the whole tiles between: every column, the rows of this tile row)
                            let mid = (0xfu32 * y_spread) as u16;
                            for tx in tx0 + 1..tx1 {
                                touch(tiles, row + tx as usize, mid, cell_flag, cell_depth);
                            }
                            // (the right edge tile)
                            let lx_right = (1u32 << ((x1 & 3) + 1)) - 1;
                            touch(
                                tiles,
                                row + tx1 as usize,
                                lx_right.wrapping_mul(y_spread) as u16,
                                cell_flag,
                                cell_depth,
                            );
                        }
                    }
                }
            } else {
                let (tx0, tx1) = (x0 / tdi, x1 / tdi);
                let (ty0, ty1) = (y0 / tdi, y1 / tdi);
                for ty in ty0..=ty1 {
                    let ly0 = if ty == ty0 { y0 - ty * tdi } else { 0 };
                    let ly1 = if ty == ty1 { y1 - ty * tdi } else { tdi - 1 };
                    let mut y_spread = 0u32;
                    for ly in ly0..=ly1 {
                        y_spread |= (1u32 << (ly * tdi)) & 0xffff;
                    }
                    let row = row_of(ty);
                    for tx in tx0..=tx1 {
                        let lx0 = if tx == tx0 { x0 - tx * tdi } else { 0 };
                        let lx1 = if tx == tx1 { x1 - tx * tdi } else { tdi - 1 };
                        let lx = (1u32 << (lx1 + 1)).wrapping_sub(1u32 << lx0) & 0xffff;
                        touch(tiles, row + tx as usize, lx.wrapping_mul(y_spread) as u16, cell_flag, cell_depth);
                    }
                }
            }
        }
    }

    // ---- phase 2: the tiles classified, the stats, the first Hi-Z level ----
    let not_full_mask = !0u32 << (u32::from(td) * u32::from(td));
    let far_thresh = a.far_depth * 0.999_f32;
    let (mut far_cnt, mut unfilled_cnt, mut unflagged_cnt) = (0u32, 0u32, 0u32);
    let (mut g_min, mut g_max) = (-1.0f32, -1.0f32);
    let mut g_flags = 0u8;
    let mip0_w = match (a.n_mips, a.mip_descs) {
        (0, _) | (_, None) => 0,
        (_, Some(d)) => d.u16(0),
    };

    for ty in 0..a.tile_h {
        let row = ty as usize * tile_w as usize;
        let my_base = ((ty >> 1) as u32).wrapping_mul(u32::from(mip0_w));
        for tx in 0..tile_w {
            let o = (row + tx as usize) * TILE;
            let d;
            if (u32::from(tiles.u16(o + 4)) ^ not_full_mask) != 0xffff_ffff {
                tiles.set_u8(o + 6, tiles.u8(o + 6) | 2);
                d = a.far_depth;
                tiles.set_f32(o, d);
                unfilled_cnt += 1;
            } else {
                d = tiles.f32(o);
                if far_thresh <= d {
                    tiles.set_u8(o + 6, tiles.u8(o + 6) | 1);
                    far_cnt += 1;
                }
                if tiles.u8(o + 7) & 3 == 0 {
                    unflagged_cnt += 1;
                }
            }

            let tf = tiles.u8(o + 7);
            let g_valid = valid(g_min, g_max);
            if !g_valid || !(g_min < d) {
                g_min = d;
            }
            if !g_valid || !(g_max > d) {
                g_max = d;
            }
            g_flags |= tf;

            if a.n_mips != 0
                && let Some(mips) = a.mips
            {
                let mut mi = my_base.wrapping_add((tx >> 1) as u32);
                if mi >= a.mip_cap {
                    mi = 0;
                }
                let m = mi as usize * MIP;
                let m_valid = valid(mips.f32(m), mips.f32(m + 4));
                if !m_valid || !(mips.f32(m) < d) {
                    mips.set_f32(m, d);
                }
                if !m_valid || !(mips.f32(m + 4) > d) {
                    mips.set_f32(m + 4, d);
                }
                mips.set_u8(m + 8, mips.u8(m + 8) | tf);
            }
        }
    }

    let inv_total = 1.0f32 / (tile_w.wrapping_mul(a.tile_h) as f32);
    let mut out = Out {
        pixel_count,
        stats: [
            far_cnt as f32 * inv_total,
            unfilled_cnt as f32 * inv_total,
            inv_total * 0.0,
            unflagged_cnt as f32 * inv_total,
        ],
        global_min: g_min,
        global_max: g_max,
        global_flags: g_flags,
        max_mip_out: 0,
    };

    // ---- phase 3: the Hi-Z levels ----
    if a.n_mips >= 2
        && let (Some(descs), Some(mips)) = (a.mip_descs, a.mips)
    {
        let desc = |i: u32| {
            let o = i as usize * MIP_DESC;
            (descs.u16(o), descs.u16(o + 2), descs.u16(o + 4))
        };
        for k in 0..a.n_mips - 1 {
            let src_idx = if u32::from(k) < a.mip_desc_cnt { u32::from(k) } else { 0 };
            let dst_idx = if u32::from(k) + 1 < a.mip_desc_cnt { u32::from(k) + 1 } else { 0 };
            let (sw, sh, soff) = desc(src_idx);
            let (dw, _, doff) = desc(dst_idx);
            if sh == 0 || sw == 0 {
                continue;
            }
            for sy in 0..sh {
                let dy_base = u32::from(doff).wrapping_add(u32::from(sy >> 1).wrapping_mul(u32::from(dw)));
                let sy_base = u32::from(soff).wrapping_add(u32::from(sy).wrapping_mul(u32::from(sw)));
                for sx in 0..sw {
                    let mut d_off = dy_base.wrapping_add(u32::from(sx >> 1));
                    if d_off >= a.mip_cap {
                        d_off = 0;
                    }
                    let mut s_off = sy_base.wrapping_add(u32::from(sx));
                    if s_off >= a.mip_cap {
                        s_off = 0;
                    }
                    let dm = d_off as usize * MIP;
                    if (sy | sx) & 1 == 0 {
                        mips.set_f32(dm, -1.0);
                        mips.set_f32(dm + 4, -1.0);
                        mips.set_u8(dm + 8, 0);
                    }
                    let sm = s_off as usize * MIP;
                    let (s_min, s_max) = (mips.f32(sm), mips.f32(sm + 4));
                    if !valid(s_min, s_max) {
                        continue;
                    }
                    let dm_valid = valid(mips.f32(dm), mips.f32(dm + 4));
                    if !dm_valid || !(mips.f32(dm) < s_min) {
                        mips.set_f32(dm, s_min);
                    }
                    if !dm_valid || !(mips.f32(dm + 4) > s_max) {
                        mips.set_f32(dm + 4, s_max);
                    }
                    mips.set_u8(dm + 8, mips.u8(dm + 8) | mips.u8(sm + 8));
                }
            }
        }
    }

    out.max_mip_out = a.max_mip_cfg.min(a.n_mips).wrapping_sub(1);
    Some(out)
}
