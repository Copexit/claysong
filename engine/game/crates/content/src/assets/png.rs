//! PNG images a mod brings (a skin's images, a model's PNG textures), decoded to RGBA8 on the player's PC, never by the
//! game. Ported from `host/png_decode.c`.
//!
//! The file is untrusted input: every size is checked before it is used. The chunks are read and checked here; the
//! image data is inflated by miniz_oxide into at most the size the header says, so a stream that inflates to more
//! stops there. What a texture needs is small (one image, not interlaced), and a smaller decoder is less to trust with
//! a file anyone can write.

use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;

/// The largest side [`decode_rgba`] takes at all (a caller's `max_side` above it is lowered to it).
pub const MAX_SIDE: u32 = 16384;
/// The largest side of an image of 16 bits a channel, whose inflated rows are twice an 8-bit image's (the decode's
/// peak: the inflated rows and the RGBA8 result, about 8 times the pixels for an 8-bit RGBA image, 12 at 16 bits).
pub const MAX_SIDE_16: u32 = 4096;

/// A decoded image: RGBA8 rows, top first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// `width * height * 4` bytes: red, green, blue, alpha for each pixel.
    pub rgba: Vec<u8>,
}

/// Why a PNG cannot be decoded. Each message is the C's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PngError {
    /// No PNG signature.
    #[error("not a PNG file")]
    NotPng,
    /// A chunk's length runs past the file.
    #[error("a chunk runs past the end of the file")]
    ChunkPastEnd,
    /// A chunk's CRC is not its bytes'.
    #[error("the chunk {chunk} has a wrong CRC (the file is damaged)")]
    Crc {
        /// The chunk's type (a byte that is not an ASCII letter shown as '?').
        chunk: String,
    },
    /// The first chunk is another.
    #[error("the first chunk is not IHDR")]
    FirstNotIhdr,
    /// IHDR twice, or of the wrong length.
    #[error("a wrong IHDR chunk")]
    Ihdr,
    /// A compression or filter method other than 0.
    #[error("an unknown compression or filter method")]
    Method,
    /// An interlaced image.
    #[error("an interlaced PNG: save it without interlacing")]
    Interlaced,
    /// A side of 0.
    #[error("an image of {width}x{height} pixels")]
    Empty {
        /// Pixels across.
        width: u32,
        /// Pixels down.
        height: u32,
    },
    /// A side over the cap.
    #[error("{width}x{height} pixels: at most {max} on a side")]
    TooLarge {
        /// Pixels across.
        width: u32,
        /// Pixels down.
        height: u32,
        /// The cap.
        max: u32,
    },
    /// A colour type and depth the standard does not have.
    #[error("colour type {colour} with {depth} bits is not a PNG's")]
    ColourType {
        /// The colour type.
        colour: u8,
        /// Its bits.
        depth: u8,
    },
    /// A side over [`MAX_SIDE_16`] at 16 bits a channel.
    #[error("{width}x{height} pixels at 16 bits a channel: at most {max} on a side; save it with 8 bits a channel")]
    TooLarge16 {
        /// Pixels across.
        width: u32,
        /// Pixels down.
        height: u32,
        /// The cap.
        max: u32,
    },
    /// A palette after the image data, twice, empty, of more than 256 colours or not whole colours.
    #[error("a wrong PLTE chunk")]
    Plte,
    /// A palette's transparency longer than the palette.
    #[error("a tRNS chunk longer than the palette")]
    TrnsLong,
    /// A critical chunk this decoder does not know: the image cannot be read right.
    #[error("an unknown critical chunk {chunk}")]
    UnknownCritical {
        /// The chunk's type ('?' for a byte that is not an ASCII letter).
        chunk: String,
    },
    /// Image data but no IEND.
    #[error("no IEND chunk (the file is cut short)")]
    NoIend,
    /// No image data.
    #[error("no image data")]
    NoData,
    /// A palette image without its palette.
    #[error("a palette image with no palette")]
    NoPalette,
    /// The data does not inflate, or inflates to more than the image.
    #[error("the image data cannot be inflated, or holds more than the image")]
    Inflate,
    /// The data inflates to less than the image.
    #[error("the image data is shorter than the image")]
    Short,
    /// A row's filter is not 0 to 4.
    #[error("row {row} has an unknown filter {filter}")]
    Filter {
        /// The row.
        row: u32,
        /// Its filter byte.
        filter: u8,
    },
    /// A palette index past the palette.
    #[error("a pixel's palette index {index} is past the palette's {colours} colours")]
    PaletteIndex {
        /// The index.
        index: u32,
        /// The palette's colours.
        colours: usize,
    },
}

impl PngError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            PngError::NotPng => "png.not_png",
            PngError::ChunkPastEnd => "png.chunk_past_end",
            PngError::Crc { .. } => "png.crc",
            PngError::FirstNotIhdr => "png.first_not_ihdr",
            PngError::Ihdr => "png.ihdr",
            PngError::Method => "png.method",
            PngError::Interlaced => "png.interlaced",
            PngError::Empty { .. } => "png.empty",
            PngError::TooLarge { .. } => "png.too_large",
            PngError::ColourType { .. } => "png.colour_type",
            PngError::TooLarge16 { .. } => "png.too_large_16",
            PngError::Plte => "png.plte",
            PngError::TrnsLong => "png.trns_long",
            PngError::UnknownCritical { .. } => "png.unknown_critical",
            PngError::NoIend => "png.no_iend",
            PngError::NoData => "png.no_data",
            PngError::NoPalette => "png.no_palette",
            PngError::Inflate => "png.inflate",
            PngError::Short => "png.short",
            PngError::Filter { .. } => "png.filter",
            PngError::PaletteIndex { .. } => "png.palette_index",
        }
    }
}

pub use crate::crc::crc32;

/// An RGBA8 image (rows top first, `width * height * 4` bytes) as a PNG: 8-bit RGBA, each row filtered as Paeth, zlib
/// at level 3, as the C's `tdefl_write_image_to_png_file_in_memory_ex` wrote the upscale runner's pictures. `None` when
/// the sides do not match the bytes, or one is 0.
#[must_use]
pub fn encode_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let row = (width as usize).checked_mul(4)?;
    if width == 0 || height == 0 || row.checked_mul(height as usize)? != rgba.len() {
        return None;
    }
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(4);
        let (cur, up) = (&rgba[y * row..(y + 1) * row], (y > 0).then(|| &rgba[(y - 1) * row..y * row]));
        for x in 0..row {
            let a = if x >= 4 { i32::from(cur[x - 4]) } else { 0 };
            let b = up.map_or(0, |u| i32::from(u[x]));
            let c = if x >= 4 { up.map_or(0, |u| i32::from(u[x - 4])) } else { 0 };
            raw.push(cur[x].wrapping_sub(paeth(a, b, c) as u8));
        }
    }
    let chunk = |out: &mut Vec<u8>, ty: &[u8; 4], body: &[u8]| {
        out.extend_from_slice(&u32::try_from(body.len()).unwrap_or(u32::MAX).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(ty);
        out.extend_from_slice(body);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    };
    let mut out = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 3));
    chunk(&mut out, b"IEND", &[]);
    Some(out)
}

/// A chunk's type for a refusal's text: each byte that is not an ASCII letter (a damaged file's) as '?', so the reason,
/// which the log and the Mods tab show, stays plain ASCII.
fn chunk_name(ty: &[u8]) -> String {
    ty.iter().map(|&c| if c.is_ascii_alphabetic() { c as char } else { '?' }).collect()
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn paeth(a: i32, b: i32, c: i32) -> i32 {
    let p = a + b - c;
    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// The PNG in `data` as RGBA8 rows, top first. Takes every PNG of the standard's colour types and bit depths (grey,
/// grey and alpha, RGB, RGBA, a palette; 1 to 16 bits, 16 kept as their high byte; tRNS), not interlaced, with sides
/// of at most `max_side` (0 or above [`MAX_SIDE`]: [`MAX_SIDE`]). Refused: not a PNG, a chunk past the end or with a
/// wrong CRC, an unknown critical chunk, no IEND, a side of 0 or over the cap, an interlaced image, image data that
/// inflates to more or less than the image needs, an unknown row filter, a palette index past the palette.
#[allow(clippy::too_many_lines)]
pub fn decode_rgba(data: &[u8], max_side: u32) -> Result<Image, PngError> {
    const MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
    if data.len() < 8 || data[..8] != MAGIC {
        return Err(PngError::NotPng);
    }
    let max_side = if max_side == 0 || max_side > MAX_SIDE { MAX_SIDE } else { max_side };
    let (mut w, mut h, mut depth, mut colour) = (0u32, 0u32, 0u8, 0u8);
    let (mut seen_ihdr, mut seen_iend, mut seen_idat) = (false, false, false);
    let mut palette = [[0u8; 4]; 256];
    let mut npalette = 0usize;
    let mut key: Option<[u16; 3]> = None;
    let mut idat: Vec<u8> = Vec::new();
    let n = data.len();
    let mut at = 8;
    while at < n {
        if n - at < 12 {
            return Err(PngError::ChunkPastEnd);
        }
        let len = be32(data, at);
        if len > 0x7FFF_FFFF || len as usize > n - at - 12 {
            return Err(PngError::ChunkPastEnd);
        }
        let len = len as usize;
        let ty = &data[at + 4..at + 8];
        let body = &data[at + 8..at + 8 + len];
        if crc32(&data[at + 4..at + 8 + len]) != be32(data, at + 8 + len) {
            return Err(PngError::Crc { chunk: chunk_name(ty) });
        }
        at += 12 + len;
        if !seen_ihdr && ty != b"IHDR" {
            return Err(PngError::FirstNotIhdr);
        }
        match ty {
            b"IHDR" => {
                if seen_ihdr || len != 13 {
                    return Err(PngError::Ihdr);
                }
                seen_ihdr = true;
                (w, h, depth, colour) = (be32(body, 0), be32(body, 4), body[8], body[9]);
                if body[10] != 0 || body[11] != 0 {
                    return Err(PngError::Method);
                }
                if body[12] != 0 {
                    return Err(PngError::Interlaced);
                }
                if w == 0 || h == 0 {
                    return Err(PngError::Empty { width: w, height: h });
                }
                if w > max_side || h > max_side {
                    return Err(PngError::TooLarge { width: w, height: h, max: max_side });
                }
                let ok = match colour {
                    0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
                    3 => matches!(depth, 1 | 2 | 4 | 8),
                    2 | 4 | 6 => matches!(depth, 8 | 16),
                    _ => false,
                };
                if !ok {
                    return Err(PngError::ColourType { colour, depth });
                }
                if depth == 16 && (w > MAX_SIDE_16 || h > MAX_SIDE_16) {
                    return Err(PngError::TooLarge16 { width: w, height: h, max: MAX_SIDE_16 });
                }
            }
            b"PLTE" => {
                if seen_idat || npalette != 0 || !len.is_multiple_of(3) || len == 0 || len / 3 > 256 {
                    return Err(PngError::Plte);
                }
                npalette = len / 3;
                for (i, rgb) in body.as_chunks::<3>().0.iter().enumerate() {
                    palette[i] = [rgb[0], rgb[1], rgb[2], 255];
                }
            }
            b"tRNS" => {
                if colour == 3 {
                    if len > npalette {
                        return Err(PngError::TrnsLong);
                    }
                    for (i, &a) in body.iter().enumerate() {
                        palette[i][3] = a;
                    }
                } else if colour == 0 && len == 2 {
                    key = Some([u16::from_be_bytes([body[0], body[1]]), 0, 0]);
                } else if colour == 2 && len == 6 {
                    key = Some([
                        u16::from_be_bytes([body[0], body[1]]),
                        u16::from_be_bytes([body[2], body[3]]),
                        u16::from_be_bytes([body[4], body[5]]),
                    ]);
                }
                // (any other: ignored, as the standard's decoders do)
            }
            b"IDAT" => {
                seen_idat = true;
                idat.extend_from_slice(body);
            }
            b"IEND" => {
                seen_iend = true;
                break;
            }
            _ if ty[0] & 0x20 == 0 => return Err(PngError::UnknownCritical { chunk: chunk_name(ty) }),
            _ => {}
        }
    }
    if !seen_iend || !seen_idat {
        return Err(if seen_idat { PngError::NoIend } else { PngError::NoData });
    }
    if colour == 3 && npalette == 0 {
        return Err(PngError::NoPalette);
    }
    let channels: usize = match colour {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        _ => 4,
    };
    let depth_n = usize::from(depth);
    // (the filter byte comes on top of each row)
    let row = (w as usize * channels * depth_n).div_ceil(8);
    let raw_n = (row + 1) * h as usize;
    let bpp = (channels * depth_n).div_ceil(8);
    // (exactly the image's bytes: one more is refused, as a stream that does not end where the image does)
    let mut raw = decompress_to_vec_zlib_with_limit(&idat, raw_n).map_err(|_| PngError::Inflate)?;
    drop(idat);
    if raw.len() != raw_n {
        return Err(PngError::Short);
    }
    // the rows' filters undone in place: each row's bytes after its filter byte
    for y in 0..h as usize {
        let (done, rest) = raw.split_at_mut(y * (row + 1));
        let prev = if y > 0 { Some(&done[(y - 1) * (row + 1) + 1..]) } else { None };
        let (f, x) = (rest[0], &mut rest[1..=row]);
        if f > 4 {
            return Err(PngError::Filter { row: y as u32, filter: f });
        }
        for i in 0..row {
            let a = if i >= bpp { i32::from(x[i - bpp]) } else { 0 };
            let b = prev.map_or(0, |p| i32::from(p[i]));
            let c = match prev {
                Some(p) if i >= bpp => i32::from(p[i - bpp]),
                _ => 0,
            };
            let add = match f {
                1 => a,
                2 => b,
                3 => (a + b) >> 1,
                4 => paeth(a, b, c),
                _ => 0,
            };
            x[i] = x[i].wrapping_add(add as u8);
        }
    }
    // to RGBA8
    let maxv = (1u32 << depth) - 1;
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h as usize {
        let x = &raw[y * (row + 1) + 1..(y + 1) * (row + 1)];
        for i in 0..w as usize {
            let o = &mut out[(y * w as usize + i) * 4..][..4];
            let mut s = [0u32; 4];
            for (c, sample) in s.iter_mut().enumerate().take(channels) {
                let bit = (i * channels + c) * depth_n;
                *sample = match depth {
                    16 => u32::from(x[bit / 8]) << 8 | u32::from(x[bit / 8 + 1]),
                    8 => u32::from(x[bit / 8]),
                    _ => (u32::from(x[bit / 8]) >> (8 - depth_n - bit % 8)) & maxv,
                };
            }
            if colour == 3 {
                if s[0] as usize >= npalette {
                    return Err(PngError::PaletteIndex { index: s[0], colours: npalette });
                }
                o.copy_from_slice(&palette[s[0] as usize]);
                continue;
            }
            let keyed = key.is_some_and(|k| match colour {
                0 => s[0] == u32::from(k[0]),
                2 => s[0] == u32::from(k[0]) && s[1] == u32::from(k[1]) && s[2] == u32::from(k[2]),
                _ => false,
            });
            let mut v = [0u8; 4];
            for c in 0..channels {
                v[c] = match depth {
                    16 => (s[c] >> 8) as u8,
                    8 => s[c] as u8,
                    _ => (s[c] * 255 / maxv) as u8,
                };
            }
            let alpha = if keyed { 0 } else { 255 };
            o.copy_from_slice(&match colour {
                0 => [v[0], v[0], v[0], alpha],
                2 => [v[0], v[1], v[2], alpha],
                4 => [v[0], v[0], v[0], v[1]],
                _ => v,
            });
        }
    }
    Ok(Image { width: w, height: h, rgba: out })
}

/// Test helpers: PNG files written by hand (stored deflate blocks, so no compressor is needed).
#[cfg(test)]
pub(crate) mod make {
    use super::crc32;

    /// The bytes as a zlib stream of stored blocks.
    pub(crate) fn zlib_stored(raw: &[u8]) -> Vec<u8> {
        let mut z = vec![0x78, 0x01];
        let chunks: Vec<&[u8]> = if raw.is_empty() { vec![&[][..]] } else { raw.chunks(65535).collect() };
        for (i, c) in chunks.iter().enumerate() {
            z.push(u8::from(i + 1 == chunks.len()));
            let len = c.len() as u16;
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&(!len).to_le_bytes());
            z.extend_from_slice(c);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &x in raw {
            a = (a + u32::from(x)) % 65521;
            b = (b + a) % 65521;
        }
        z.extend_from_slice(&(b << 16 | a).to_be_bytes());
        z
    }

    /// One chunk with its length and CRC.
    pub(crate) fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut t = ty.to_vec();
        t.extend_from_slice(body);
        out.extend_from_slice(&t);
        out.extend_from_slice(&crc32(&t).to_be_bytes());
    }

    /// A PNG of colour type `colour` at `depth` bits whose rows (each with its filter byte) are `rows`.
    pub(crate) fn png(w: u32, h: u32, depth: u8, colour: u8, rows: &[u8], extra: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[depth, colour, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        for (ty, body) in extra {
            chunk(&mut out, ty, body);
        }
        chunk(&mut out, b"IDAT", &zlib_stored(rows));
        chunk(&mut out, b"IEND", &[]);
        out
    }

    /// A 8-bit RGBA PNG of the pixels (no filter).
    pub(crate) fn rgba(w: u32, h: u32, px: &[u8]) -> Vec<u8> {
        let mut rows = Vec::new();
        for r in px.chunks(w as usize * 4) {
            rows.push(0);
            rows.extend_from_slice(r);
        }
        png(w, h, 8, 6, &rows, &[])
    }
}

#[cfg(test)]
mod tests {
    use super::make::*;
    use super::*;

    #[test]
    fn decodes_rgba8() {
        let px = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let img = decode_rgba(&rgba(2, 2, &px), 0).unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(img.rgba, px);
    }

    #[test]
    fn undoes_the_filters() {
        // one grey 8-bit row of 3 pixels with the Sub filter: 10, +5, +5; the next with Up: +1 each
        let rows = [1, 10, 5, 5, 2, 1, 1, 1];
        let img = decode_rgba(&png(3, 2, 8, 0, &rows, &[]), 0).unwrap();
        let grey: Vec<u8> = img.rgba.chunks(4).map(|p| p[0]).collect();
        assert_eq!(grey, [10, 15, 20, 11, 16, 21]);
        assert!(img.rgba.chunks(4).all(|p| p[3] == 255));
    }

    #[test]
    fn reads_a_palette_with_transparency_and_low_depths() {
        // 2-bit palette indices 0, 1, 2, 1 in one byte
        let plte = vec![255, 0, 0, 0, 255, 0, 0, 0, 255];
        let img = decode_rgba(&png(4, 1, 2, 3, &[0, 0b0001_1001], &[(b"PLTE", plte.clone()), (b"tRNS", vec![0])]), 0)
            .unwrap();
        assert_eq!(&img.rgba[..8], &[255, 0, 0, 0, 0, 255, 0, 255]);
        assert_eq!(&img.rgba[8..12], &[0, 0, 255, 255]);
        let bad = png(1, 1, 8, 3, &[0, 3], &[(b"PLTE", plte)]);
        assert_eq!(decode_rgba(&bad, 0), Err(PngError::PaletteIndex { index: 3, colours: 3 }));
    }

    #[test]
    fn a_grey_key_is_transparent() {
        let img = decode_rgba(&png(2, 1, 8, 0, &[0, 7, 8], &[(b"tRNS", vec![0, 7])]), 0).unwrap();
        assert_eq!(img.rgba, [7, 7, 7, 0, 8, 8, 8, 255]);
    }

    #[test]
    fn refuses_what_is_broken() {
        assert_eq!(decode_rgba(b"GIF89a....", 0), Err(PngError::NotPng));
        let good = rgba(1, 1, &[0, 0, 0, 0]);
        let mut bad_crc = good.clone();
        let at = bad_crc.len() - 20;
        bad_crc[at] ^= 1;
        assert!(matches!(decode_rgba(&bad_crc, 0), Err(PngError::Crc { .. })));
        assert_eq!(decode_rgba(&good[..good.len() - 12], 0), Err(PngError::NoIend));
        assert_eq!(decode_rgba(&rgba(2, 2, &[0; 16]), 1), Err(PngError::TooLarge { width: 2, height: 2, max: 1 }));
        let short = png(2, 1, 8, 0, &[0, 1], &[]);
        assert_eq!(decode_rgba(&short, 0), Err(PngError::Short));
        let more = png(1, 1, 8, 0, &[0, 1, 2], &[]);
        assert_eq!(decode_rgba(&more, 0), Err(PngError::Inflate));
        let filter = png(1, 1, 8, 0, &[5, 1], &[]);
        assert_eq!(decode_rgba(&filter, 0), Err(PngError::Filter { row: 0, filter: 5 }));
        let odd = png(1, 1, 3, 0, &[0, 0], &[]);
        assert_eq!(decode_rgba(&odd, 0), Err(PngError::ColourType { colour: 0, depth: 3 }));
        let critical = png(1, 1, 8, 0, &[0, 1], &[(b"ABCD", vec![])]);
        assert_eq!(decode_rgba(&critical, 0), Err(PngError::UnknownCritical { chunk: "ABCD".into() }));
        let ancillary = png(1, 1, 8, 0, &[0, 1], &[(b"aBCD", vec![1])]);
        assert!(decode_rgba(&ancillary, 0).is_ok(), "an ancillary chunk is skipped");
    }
}
