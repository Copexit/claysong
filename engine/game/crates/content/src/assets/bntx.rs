//! A one-texture BNTX file of the Switch 2's: the container the game reads its textures from (`Tex/<name>.bntx.zs`, a
//! zstd frame of it), written on the player's PC from a mod's own image (a skin's images, a model's PNG textures).
//! Ported from `host/bntx_write.c`.
//!
//! The layout is the game's own files', read on the player's PC (docs/dev/reference/assets.md): header version 4.1.1,
//! platform `"Ounc"`, one BRTI, its data in a BRTD at 0x1000, the relocation table after it; the texture block-linear
//! in the Switch 2's GOB (the Tegra X1's with the offset bits 5 and 6 swapped), each level in whole blocks of GOBs, the
//! block height of a level the first one's lowered to the level's rows (NVN's rule). Formats written: R8G8B8A8 and
//! BC7, each unorm or sRGB; the image is the mod's, never the game's.
//!
//! BC7 blocks are encoded by [`super::bc7`], the port of the bc7enc the C used, with the C's settings.

use crate::bin::{put_u16, put_u32, put_u64};

/// nn::gfx's image formats as a BRTI holds them: channels << 8 | type (1 unorm, 6 sRGB).
pub mod format {
    /// R8G8B8A8, unorm.
    pub const RGBA8_UNORM: u32 = 0x0B01;
    /// R8G8B8A8, sRGB.
    pub const RGBA8_SRGB: u32 = 0x0B06;
    /// BC7, unorm.
    pub const BC7_UNORM: u32 = 0x2001;
    /// BC7, sRGB.
    pub const BC7_SRGB: u32 = 0x2006;
}

/// Mip levels of a texture, at most.
pub const MAX_LEVELS: usize = 15;
/// Pixels a side of an image [`from_rgba`] takes, at most.
pub const MAX_SIDE: u32 = 8192;
/// Bytes of a texture's name, at most.
pub const NAME_MAX: usize = 127;

/// Why a texture file cannot be written. Each message is the C's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BntxError {
    /// A name empty, too long, or holding only NULs.
    #[error("a texture's name is 1 to {max} bytes")]
    Name {
        /// The most bytes.
        max: usize,
    },
    /// A format, size or level count this does not lay out.
    #[error("a texture of format {format:#x}, {width}x{height}, {levels} levels is not one this writes")]
    Unwritable {
        /// The format.
        format: u32,
        /// Pixels across.
        width: u32,
        /// Pixels down.
        height: u32,
        /// Mip levels.
        levels: u32,
    },
    /// The data is not the layout's size.
    #[error("the texture's data is {got} bytes, not its layout's {want}")]
    DataSize {
        /// Bytes given.
        got: u64,
        /// Bytes the layout needs.
        want: u64,
    },
    /// The name leaves no room for the level table below the BRTD.
    #[error("a texture's name is too long")]
    NameTooLong,
    /// Another format than RGBA8 or BC7.
    #[error("format {format:#x} is not RGBA8 or BC7")]
    Format {
        /// The format.
        format: u32,
    },
    /// An image side of 0 or over [`MAX_SIDE`], or pixels that are not width x height x 4 bytes.
    #[error("an image is 1 to {max} pixels a side")]
    Side {
        /// The most pixels.
        max: u32,
    },
    /// No layout for the image.
    #[error("no layout for {width}x{height}")]
    NoLayout {
        /// Pixels across.
        width: u32,
        /// Pixels down.
        height: u32,
    },
}

impl BntxError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            BntxError::Name { .. } => "bntx.name",
            BntxError::Unwritable { .. } => "bntx.unwritable",
            BntxError::DataSize { .. } => "bntx.data_size",
            BntxError::NameTooLong => "bntx.name_too_long",
            BntxError::Format { .. } => "bntx.format",
            BntxError::Side { .. } => "bntx.side",
            BntxError::NoLayout { .. } => "bntx.no_layout",
        }
    }
}

/// A format's block: its pixels across and down and its bytes (1x1 for plain formats); `None` when it is not one this
/// knows (the plain 8-bit ones, BC1 to BC7 and ASTC 4x4 to 12x12).
#[must_use]
pub fn format_block(format: u32) -> Option<(u32, u32, u32)> {
    const ASTC: [(u32, u32); 14] = [
        (4, 4),
        (5, 4),
        (5, 5),
        (6, 5),
        (6, 6),
        (8, 5),
        (8, 6),
        (8, 8),
        (10, 5),
        (10, 6),
        (10, 8),
        (10, 10),
        (12, 10),
        (12, 12),
    ];
    let ch = format >> 8;
    match ch {
        0x02 => Some((1, 1, 1)),
        0x09 => Some((1, 1, 2)),
        0x0B | 0x0C => Some((1, 1, 4)),
        0x1A | 0x1D => Some((4, 4, 8)),
        0x1B | 0x1C | 0x1E | 0x1F | 0x20 => Some((4, 4, 16)),
        0x2D..=0x3A => {
            let (w, h) = ASTC[(ch - 0x2D) as usize];
            Some((w, h, 16))
        }
        _ => None,
    }
}

fn side(s: u32, level: u32) -> u32 {
    (s >> level).max(1)
}

/// NVN's lowering of a block height to a level's rows (the unit 8 rows a GOB).
fn level_bh(bh: u32, rows: u64) -> u32 {
    if bh == 0 {
        return 0;
    }
    let mut bh = bh;
    let mut x = 8u64 << (bh - 1);
    if x >= rows {
        loop {
            bh -= 1;
            if bh == 0 {
                break;
            }
            x >>= 1;
            if x < rows {
                break;
            }
        }
    }
    bh
}

/// One level of a block-linear layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    /// Its offset from the first level's.
    pub offset: u64,
    /// Its bytes.
    pub size: u64,
    /// Its block height (log2 of GOBs).
    pub bh: u32,
}

/// The block-linear layout of a 2D texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// Each level, the first first.
    pub levels: Vec<Level>,
    /// All levels' bytes.
    pub total: u64,
}

/// The layout of a texture of that format and size, `levels` levels, the first's block height `bh_log2` (0 to 5).
/// `None` for a format this does not know, a side of 0 or over 16384, 0 or more than [`MAX_LEVELS`] levels.
#[must_use]
pub fn layout(format: u32, width: u32, height: u32, levels: u32, bh_log2: u32) -> Option<Layout> {
    let (bw, bhp, bytes) = format_block(format)?;
    if width == 0
        || height == 0
        || width > 16384
        || height > 16384
        || levels == 0
        || levels as usize > MAX_LEVELS
        || bh_log2 > 5
    {
        return None;
    }
    let mut out = Vec::with_capacity(levels as usize);
    let mut off = 0u64;
    for l in 0..levels {
        let cols = u64::from(side(width, l).div_ceil(bw));
        let rows = u64::from(side(height, l).div_ceil(bhp));
        let b = level_bh(bh_log2, rows);
        let gx = (cols * u64::from(bytes)).div_ceil(64);
        let block_rows = 8u64 << b;
        let size = gx * rows.div_ceil(block_rows) * (512u64 << b);
        out.push(Level { offset: off, size, bh: b });
        off += size;
    }
    Some(Layout { levels: out, total: off })
}

/// The first level's block height NVN picks for a texture of that height (its rows of blocks times 1.5, in GOBs: 1 to
/// 16); 0 for a format this does not know.
#[must_use]
pub fn auto_block_height(format: u32, height: u32) -> u32 {
    let Some((_, bh, _)) = format_block(format) else { return 0 };
    let rows = u64::from(height.div_ceil(bh));
    let gobs = (rows + rows / 2) / 8;
    match gobs {
        16.. => 4,
        8.. => 3,
        4.. => 2,
        2.. => 1,
        _ => 0,
    }
}

/// A byte's place in a block-linear level (x in bytes, y in rows of blocks): the Switch 2's GOB.
fn gob_offset(x: u64, y: u64, gobs: u64, pitch: u64) -> u64 {
    let a = (y / (8 * gobs)) * 512 * gobs * pitch + (x / 64) * 512 * gobs + (y % (8 * gobs) / 8) * 512;
    a + ((((x & 63) >> 5) << 8)
        | (((y & 7) >> 2) << 7)
        | (((x & 31) >> 4) << 6)
        | (((y >> 1) & 1) << 5)
        | ((y & 1) << 4)
        | (x & 15))
}

/// One level's blocks, rows top first (`cols` x `rows` blocks of `bytes` bytes each), into its block-linear form in
/// `out` (the level's size; zeroed first).
pub fn swizzle(linear: &[u8], cols: u32, rows: u32, bytes: u32, bh_log2: u32, out: &mut [u8]) {
    out.fill(0);
    let row_bytes = u64::from(cols) * u64::from(bytes);
    let pitch = row_bytes.div_ceil(64);
    let gobs = 1u64 << bh_log2;
    let bytes = u64::from(bytes);
    for y in 0..u64::from(rows) {
        let mut x = 0;
        while x < row_bytes {
            // (a block's bytes go together: a block of 1 to 16 bytes never crosses a GOB's 16-byte unit)
            let at = gob_offset(x, y, gobs, pitch);
            if at + bytes <= out.len() as u64 {
                let src = (y * row_bytes + x) as usize;
                out[at as usize..(at + bytes) as usize].copy_from_slice(&linear[src..src + bytes as usize]);
            }
            x += bytes;
        }
    }
}

/// The bit of a dictionary key the game's radix tree tests (nn::util::ResDic): bit i is bit i % 8 of the key's byte
/// len - 1 - i / 8. A one-key tree's node tests the key's first set bit.
fn first_bit(key: &[u8]) -> Option<u32> {
    let n = key.len();
    (0..n * 8).find(|&i| (key[n - 1 - i / 8] >> (i % 8)) & 1 != 0).map(|i| i as u32)
}

const NX: usize = 0x20;
const POOL: u64 = 0x58;
const INFO: usize = 0x198;
const STR: usize = 0x1A0;
const NAME: usize = 0x1B8;
const BRTD: usize = 0xFF0;
const DATA: usize = 0x1000;
const BRTI_HEAD: usize = 0xA0;

/// A BNTX file of one 2D texture whose levels are already block-linear (`data`: the layout's total bytes). `comp`: its
/// channels' sources as the BRTI keeps them (2 red, 3 green, 4 blue, 5 alpha, 0 zero, 1 one; `[2, 3, 4, 5]` as they
/// are).
#[allow(clippy::too_many_arguments)]
pub fn write_tiled(
    name: &str,
    format: u32,
    width: u32,
    height: u32,
    levels: u32,
    bh_log2: u32,
    comp: [u8; 4],
    data: &[u8],
) -> Result<Vec<u8>, BntxError> {
    let nl = name.len();
    let Some(bit) = first_bit(name.as_bytes()).filter(|_| nl > 0 && nl <= NAME_MAX && !name.contains('\0')) else {
        return Err(BntxError::Name { max: NAME_MAX });
    };
    let lay = layout(format, width, height, levels, bh_log2).ok_or(BntxError::Unwritable {
        format,
        width,
        height,
        levels,
    })?;
    if data.len() as u64 != lay.total {
        return Err(BntxError::DataSize { got: data.len() as u64, want: lay.total });
    }
    let total = lay.total as usize;
    let dic = (NAME + 2 + nl + 1 + 7) & !7;
    let brti = dic + 8 + 2 * 16;
    let mips = brti + BRTI_HEAD + 0x200;
    let rlt = (DATA + total + 0xFFF) & !0xFFF;
    let single = levels == 1;
    let nent = 4 + if single { 1 } else { 2 };
    let size = rlt + 0x10 + 2 * 0x18 + nent * 8;
    if mips + 8 * levels as usize > BRTD {
        return Err(BntxError::NameTooLong);
    }
    let mut b = vec![0u8; size];
    let w64 = |b: &mut Vec<u8>, at: usize, v: u64| put_u64(b, at, v);
    // the header
    b[..4].copy_from_slice(b"BNTX");
    put_u32(&mut b, 8, 0x0004_0101); // (4.1.1)
    put_u16(&mut b, 0xC, 0xFEFF);
    b[0xE] = 0x0C;
    b[0xF] = 0x40;
    put_u32(&mut b, 0x10, (NAME + 2) as u32);
    put_u16(&mut b, 0x16, STR as u16);
    put_u32(&mut b, 0x18, rlt as u32);
    put_u32(&mut b, 0x1C, size as u32);
    b[NX..NX + 4].copy_from_slice(b"Ounc");
    put_u32(&mut b, NX + 4, 1);
    w64(&mut b, NX + 8, INFO as u64);
    w64(&mut b, NX + 0x10, BRTD as u64);
    w64(&mut b, NX + 0x18, dic as u64);
    w64(&mut b, NX + 0x20, POOL);
    w64(&mut b, INFO, brti as u64);
    // the strings: an empty one in the count's padding (the dictionary's root), then the name
    b[STR..STR + 4].copy_from_slice(b"_STR");
    put_u32(&mut b, STR + 4, (brti - STR) as u32);
    w64(&mut b, STR + 8, (brti - STR) as u64);
    put_u32(&mut b, STR + 0x10, 1);
    put_u16(&mut b, NAME, nl as u16);
    b[NAME + 2..NAME + 2 + nl].copy_from_slice(name.as_bytes());
    b[dic..dic + 4].copy_from_slice(b"_DIC");
    put_u32(&mut b, dic + 4, 1);
    put_u32(&mut b, dic + 8, 0xFFFF_FFFF);
    put_u16(&mut b, dic + 12, 1);
    put_u16(&mut b, dic + 14, 0);
    w64(&mut b, dic + 16, (STR + 0x14) as u64);
    put_u32(&mut b, dic + 24, bit);
    put_u16(&mut b, dic + 28, 0);
    put_u16(&mut b, dic + 30, 1);
    w64(&mut b, dic + 32, NAME as u64);
    // the texture
    let t = brti;
    b[t..t + 4].copy_from_slice(b"BRTI");
    put_u32(&mut b, t + 4, (BRTD - brti) as u32);
    w64(&mut b, t + 8, (BRTD - brti) as u64);
    b[t + 0x10] = 0x09; // (flags as the game's files have them)
    b[t + 0x11] = 2; // (2D)
    put_u16(&mut b, t + 0x16, levels as u16);
    put_u32(&mut b, t + 0x18, 1);
    put_u32(&mut b, t + 0x1C, format);
    put_u32(&mut b, t + 0x20, 0x21);
    put_u32(&mut b, t + 0x24, width);
    put_u32(&mut b, t + 0x28, height);
    put_u32(&mut b, t + 0x2C, 1);
    put_u32(&mut b, t + 0x30, 1);
    put_u32(&mut b, t + 0x34, bh_log2);
    put_u32(&mut b, t + 0x38, 0x0001_00C9);
    put_u32(&mut b, t + 0x50, lay.total as u32);
    put_u32(&mut b, t + 0x54, 0x200);
    b[t + 0x58..t + 0x5C].copy_from_slice(&comp);
    b[t + 0x5C] = 1; // (a 2D view)
    w64(&mut b, t + 0x60, NAME as u64);
    w64(&mut b, t + 0x68, NX as u64);
    w64(&mut b, t + 0x70, mips as u64);
    w64(&mut b, t + 0x80, (brti + BRTI_HEAD) as u64);
    w64(&mut b, t + 0x88, (brti + BRTI_HEAD + 0x100) as u64);
    for (l, level) in lay.levels.iter().enumerate() {
        w64(&mut b, mips + 8 * l, DATA as u64 + level.offset);
    }
    b[BRTD..BRTD + 4].copy_from_slice(b"BRTD");
    w64(&mut b, BRTD + 8, (rlt - BRTD) as u64);
    b[DATA..DATA + total].copy_from_slice(data);
    // the relocation table: the pointers below the data (section 0) and into it (section 1), as the game's files group
    // them
    let r = rlt;
    b[r..r + 4].copy_from_slice(b"_RLT");
    put_u32(&mut b, r + 4, rlt as u32);
    put_u32(&mut b, r + 8, 2);
    put_u32(&mut b, r + 0x18, 0);
    put_u32(&mut b, r + 0x1C, (mips + 8 * levels as usize) as u32);
    put_u32(&mut b, r + 0x20, 0);
    put_u32(&mut b, r + 0x24, 4);
    put_u32(&mut b, r + 0x30, BRTD as u32);
    put_u32(&mut b, r + 0x34, (rlt - BRTD) as u32);
    put_u32(&mut b, r + 0x38, 4);
    put_u32(&mut b, r + 0x3C, if single { 1 } else { 2 });
    let mut e = r + 0x40;
    let mut entry = |b: &mut Vec<u8>, at: usize, structs: u16, offsets: usize, pad: usize| {
        put_u32(b, e, at as u32);
        put_u16(b, e + 4, structs);
        b[e + 6] = offsets as u8;
        b[e + 7] = pad as u8;
        e += 8;
    };
    entry(&mut b, NX + 8, 2, 1, (INFO - NX - 8) / 8 - 1);
    entry(&mut b, NX + 0x18, 2, 2, (brti + 0x80 - NX - 0x18) / 8 - 2);
    entry(&mut b, dic + 16, 2, 1, 1);
    entry(&mut b, brti + 0x60, 1, 3, 0);
    if single {
        entry(&mut b, NX + 0x10, 2, 1, (mips - NX - 0x10) / 8 - 1);
    } else {
        entry(&mut b, NX + 0x10, 1, 1, 0);
        entry(&mut b, mips, 1, levels as usize, 0);
    }
    Ok(b)
}

/// sRGB to linear light, for each byte value (made per image: a table of 256 floats).
fn srgb_to_linear_table() -> [f32; 256] {
    let mut t = [0f32; 256];
    for (i, v) in t.iter_mut().enumerate() {
        let c = i as f32 / 255.0;
        *v = if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    }
    t
}

fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

/// The level below an image: each pixel the mean of the 2x2 above it (an odd side's last row or column left out, as
/// the level is half the side rounded down; a side of 1 kept);
/// an sRGB image's colour averaged in linear light, alpha as it is.
fn halve(src: &[u8], w: u32, h: u32, srgb: Option<&[f32; 256]>) -> Vec<u8> {
    let (dw, dh) = ((w / 2).max(1), (h / 2).max(1));
    let mut dst = vec![0u8; dw as usize * dh as usize * 4];
    for y in 0..dh {
        for x in 0..dw {
            let x0 = if w > 1 { 2 * x } else { 0 };
            let y0 = if h > 1 { 2 * y } else { 0 };
            let x1 = if w > 1 { x0 + 1 } else { x0 };
            let y1 = if h > 1 { y0 + 1 } else { y0 };
            let px = |xx: u32, yy: u32| 4 * (yy as usize * w as usize + xx as usize);
            let p = [px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1)];
            let d = 4 * (y as usize * dw as usize + x as usize);
            for c in 0..4 {
                dst[d + c] = match srgb {
                    Some(lin) if c < 3 => {
                        let v = (lin[src[p[0] + c] as usize]
                            + lin[src[p[1] + c] as usize]
                            + lin[src[p[2] + c] as usize]
                            + lin[src[p[3] + c] as usize])
                            / 4.0;
                        linear_to_srgb(v)
                    }
                    _ => {
                        let sum: u32 = p.iter().map(|&q| u32::from(src[q + c])).sum();
                        ((sum + 2) / 4) as u8
                    }
                };
            }
        }
    }
    dst
}

/// A level's blocks in rows, from its pixels: RGBA8 as it is, BC7 a block of each 4x4 (the edge's pixels repeated past
/// it), each encoded by bc7enc's port (perceptual weights for an sRGB texture, linear for data).
fn encode(px: &[u8], w: u32, h: u32, bc7: bool, srgb: bool) -> Vec<u8> {
    if !bc7 {
        return px[..w as usize * h as usize * 4].to_vec();
    }
    let (cols, rows) = (w.div_ceil(4), h.div_ceil(4));
    let mut blocks = Vec::with_capacity(cols as usize * rows as usize * 16);
    let mut block = [0u8; 64];
    for by in 0..rows {
        for bx in 0..cols {
            for y in 0..4 {
                for x in 0..4 {
                    let sx = (bx * 4 + x).min(w - 1) as usize;
                    let sy = (by * 4 + y).min(h - 1) as usize;
                    let s = 4 * (sy * w as usize + sx);
                    let d = 4 * (y as usize * 4 + x as usize);
                    block[d..d + 4].copy_from_slice(&px[s..s + 4]);
                }
            }
            blocks.extend_from_slice(&super::bc7::block(&block, srgb));
        }
    }
    blocks
}

/// A BNTX file of an RGBA8 image (rows top first): its mip chain (each level the one above it halved, a 2x2 box: sRGB
/// formats averaged in linear light, alpha as it is) down to 1x1, each level encoded in `format` (RGBA8 or BC7, unorm
/// or sRGB) and laid out with NVN's block height.
pub fn from_rgba(
    name: &str,
    format: u32,
    comp: [u8; 4],
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, BntxError> {
    let bc7 = format == format::BC7_UNORM || format == format::BC7_SRGB;
    let srgb = format & 0xFF == 6;
    if !bc7 && format != format::RGBA8_UNORM && format != format::RGBA8_SRGB {
        return Err(BntxError::Format { format });
    }
    if width == 0
        || height == 0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || rgba.len() != width as usize * height as usize * 4
    {
        return Err(BntxError::Side { max: MAX_SIDE });
    }
    let lin = srgb.then(srgb_to_linear_table);
    let mut levels = 1u32;
    while (levels as usize) < MAX_LEVELS && (width >> levels != 0 || height >> levels != 0) {
        levels += 1;
    }
    let bh = auto_block_height(format, height);
    let lay = layout(format, width, height, levels, bh).ok_or(BntxError::NoLayout { width, height })?;
    let mut tiled = vec![0u8; lay.total as usize];
    let mut img = rgba.to_vec();
    for (l, level) in lay.levels.iter().enumerate() {
        let l = l as u32;
        let (w, h) = (side(width, l), side(height, l));
        if l > 0 {
            img = halve(&img, side(width, l - 1), side(height, l - 1), lin.as_ref());
        }
        let blocks = encode(&img, w, h, bc7, srgb);
        let (cols, rows, bytes) = if bc7 { (w.div_ceil(4), h.div_ceil(4), 16) } else { (w, h, 4) };
        let out = &mut tiled[level.offset as usize..(level.offset + level.size) as usize];
        swizzle(&blocks, cols, rows, bytes, level.bh, out);
    }
    write_tiled(name, format, width, height, levels, bh, comp, &tiled)
}

/// The first texture of a BNTX file (a game's, to make a new one like it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// Its name.
    pub name: String,
    /// Its format ([`format`]).
    pub format: u32,
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// Mip levels.
    pub levels: u32,
    /// The first level's block height.
    pub bh_log2: u32,
    /// Depth.
    pub depth: u32,
    /// Array layers.
    pub layers: u32,
    /// The view's kind.
    pub view: u8,
    /// Its channels' sources.
    pub comp: [u8; 4],
    /// Its first level's bytes, from the file's start.
    pub data: u64,
    /// All levels' bytes.
    pub size: u64,
}

/// The first texture of a BNTX file, `None` when `b` is no BNTX this reads.
#[must_use]
pub fn info(b: &[u8]) -> Option<Info> {
    use super::bfres::{r16, r32, r64};
    let n = b.len() as u64;
    if n < 0x48 || &b[..4] != b"BNTX" || r32(b, 0x24) < 1 {
        return None;
    }
    let info = r64(b, 0x28);
    if info > n - 8 {
        return None;
    }
    let p = r64(b, info);
    if p > n || n - p < 0xA0 || &b[p as usize..p as usize + 4] != b"BRTI" {
        return None;
    }
    let (no, mips) = (r64(b, p + 0x60), r64(b, p + 0x70));
    if no > n - 2 {
        return None;
    }
    let len = u64::from(r16(b, no));
    if len > NAME_MAX as u64 || len > n - no - 2 || mips > n - 8 {
        return None;
    }
    let name = crate::bin::lossy(&b[(no + 2) as usize..(no + 2 + len) as usize]);
    let comp = [b[(p + 0x58) as usize], b[(p + 0x59) as usize], b[(p + 0x5A) as usize], b[(p + 0x5B) as usize]];
    let o = Info {
        name,
        format: r32(b, p + 0x1C),
        width: r32(b, p + 0x24),
        height: r32(b, p + 0x28),
        levels: r16(b, p + 0x16),
        bh_log2: r32(b, p + 0x34),
        depth: r32(b, p + 0x2C),
        layers: r32(b, p + 0x30),
        view: b[(p + 0x5C) as usize],
        comp,
        data: r64(b, mips),
        size: u64::from(r32(b, p + 0x50)),
    };
    (o.data <= n && o.size <= n - o.data).then_some(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_and_heights() {
        assert_eq!(format_block(format::RGBA8_SRGB), Some((1, 1, 4)));
        assert_eq!(format_block(format::BC7_UNORM), Some((4, 4, 16)));
        assert_eq!(format_block(0x3A01), Some((12, 12, 16)));
        assert_eq!(format_block(0x0101), None);
        assert_eq!(auto_block_height(format::RGBA8_UNORM, 1), 0);
        assert_eq!(auto_block_height(format::RGBA8_UNORM, 128), 4);
        assert_eq!(level_bh(4, 128), 4);
        assert_eq!(level_bh(4, 8), 0);
        assert_eq!(level_bh(4, 9), 1);
    }

    #[test]
    fn a_layout_is_whole_gobs() {
        let l = layout(format::RGBA8_UNORM, 16, 16, 5, 1).unwrap();
        // 16 px x 4 bytes = one GOB across; 16 rows in blocks of 16 rows: 1024 bytes
        assert_eq!(l.levels[0], Level { offset: 0, size: 1024, bh: 1 });
        assert_eq!(l.levels[1].bh, 0);
        assert_eq!(l.total, l.levels.iter().map(|x| x.size).sum::<u64>());
        assert!(layout(format::RGBA8_UNORM, 0, 16, 1, 0).is_none());
        assert!(layout(format::RGBA8_UNORM, 16, 16, 16, 0).is_none());
    }

    #[test]
    fn swizzle_puts_the_gob_bits_where_the_switch_2_reads_them() {
        // one GOB (64 bytes x 8 rows); byte (x, y) is x + 64y
        let linear: Vec<u8> = (0..512).map(|i| i as u8).collect();
        let mut out = vec![0u8; 512];
        swizzle(&linear, 64, 8, 1, 0, &mut out);
        assert_eq!(out[0], 0);
        assert_eq!(out[16], 64, "row 1 at bit 4");
        assert_eq!(out[32], 128, "row 2 at bit 5");
        assert_eq!(out[64], 16, "x 16 at bit 6");
        assert_eq!(out[128], (64 * 4) as u8, "row 4 at bit 7");
        assert_eq!(out[256], 32, "x 32 at bit 8");
    }

    #[test]
    fn writes_a_file_info_reads_back() {
        let px: Vec<u8> = (0..4 * 4 * 4).map(|i| i as u8).collect();
        let file = from_rgba("W_0", format::RGBA8_SRGB, [2, 3, 4, 5], &px, 4, 4).unwrap();
        assert_eq!(&file[..4], b"BNTX");
        assert_eq!(file.len() % 8, 0);
        let i = info(&file).unwrap();
        assert_eq!(i.name, "W_0");
        assert_eq!((i.format, i.width, i.height, i.levels), (format::RGBA8_SRGB, 4, 4, 3));
        assert_eq!(i.comp, [2, 3, 4, 5]);
        assert_eq!(i.data, DATA as u64);
        assert_eq!(&file[0x20..0x24], b"Ounc");
    }

    #[test]
    fn halving_averages_srgb_in_linear_light() {
        let lin = srgb_to_linear_table();
        let src = [0, 0, 0, 0, 255, 255, 255, 255];
        let d = halve(&src, 2, 1, Some(&lin));
        assert_eq!(d[3], 128, "alpha as it is: (0 + 255 + 0 + 255 + 2) / 4");
        assert_eq!(d[0], 188, "half the light is sRGB 188, not 128");
        let plain = halve(&src, 2, 1, None);
        assert_eq!(plain[0], 128);
    }

    #[test]
    fn refuses() {
        assert_eq!(from_rgba("x", 0x0101, [2, 3, 4, 5], &[0; 4], 1, 1), Err(BntxError::Format { format: 0x0101 }));
        assert_eq!(
            from_rgba("x", format::RGBA8_UNORM, [2, 3, 4, 5], &[0; 3], 1, 1),
            Err(BntxError::Side { max: MAX_SIDE })
        );
        assert_eq!(
            write_tiled("", format::RGBA8_UNORM, 1, 1, 1, 0, [2, 3, 4, 5], &[]),
            Err(BntxError::Name { max: NAME_MAX })
        );
        assert!(matches!(
            write_tiled("x", format::RGBA8_UNORM, 1, 1, 1, 0, [2, 3, 4, 5], &[0; 3]),
            Err(BntxError::DataSize { got: 3, .. })
        ));
    }
}
