//! KTX2 images of texture packs, read into RGBA8 as a [`super::png`] image is: the renderer makes its own mip chain
//! (docs/modding/textures.md). Ported from `host/ktx2_decode.c`. The container is Khronos' KTX 2.0 (its
//! identifier, a fixed header, the level index), read with every offset and size checked against the file.
//!
//! Taken: the 8-bit uncompressed formats (R8, R8G8, R8G8B8, B8G8R8, R8G8B8A8, B8G8R8A8; UNORM or sRGB, the renderer
//! following the game's texture's colour space either way), no supercompression, one 2D image (one layer, one face);
//! its first level is read, the others are left. Not taken: Basis Universal, BC and the other block formats, Zstandard
//! or ZLIB supercompression, 16-bit and float formats: each refused with its reason.

use super::png::Image;

/// KTX 2.0's identifier, the file's first 12 bytes.
pub const IDENTIFIER: [u8; 12] = [0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A];
/// The largest side taken when the caller names none.
pub const MAX_SIDE: u32 = 8192;

/// Why a KTX2 file is not taken. Each message is the C's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Ktx2Error {
    /// No identifier, or shorter than its header and first level's entry.
    #[error("not a KTX2 file")]
    NotKtx2,
    /// Format 0: Basis Universal, or another undefined format.
    #[error("a Basis Universal (or other undefined-format) KTX2 file: only uncompressed 8-bit formats are taken")]
    Basis,
    /// A format that is not one of the 8-bit uncompressed ones.
    #[error("a KTX2 format that is not taken (BC, ASTC, 16-bit or float): use an uncompressed 8-bit one")]
    Format,
    /// Supercompressed.
    #[error("a supercompressed KTX2 file (Zstandard, ZLIB or Basis): write it without supercompression")]
    Supercompressed,
    /// More than one 2D image.
    #[error("a KTX2 array, cube map or 3D image: only one 2D image is taken")]
    NotOne2d,
    /// A side of 0.
    #[error("a KTX2 image of no size")]
    NoSize,
    /// A side over the largest taken.
    #[error("a KTX2 image larger than the largest side taken")]
    TooLarge,
    /// Its first level lies past the file's end.
    #[error("a damaged KTX2 file: its first level lies past its end")]
    Damaged,
}

impl Ktx2Error {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Ktx2Error::NotKtx2 => "ktx2.not_ktx2",
            Ktx2Error::Basis => "ktx2.basis",
            Ktx2Error::Format => "ktx2.format",
            Ktx2Error::Supercompressed => "ktx2.supercompressed",
            Ktx2Error::NotOne2d => "ktx2.not_one_2d",
            Ktx2Error::NoSize => "ktx2.no_size",
            Ktx2Error::TooLarge => "ktx2.too_large",
            Ktx2Error::Damaged => "ktx2.damaged",
        }
    }
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

fn u64_at(d: &[u8], at: usize) -> u64 {
    u64::from(u32_at(d, at)) | u64::from(u32_at(d, at + 4)) << 32
}

/// The file's first level as RGBA8, no side over `max_side` (0: [`MAX_SIDE`]). A channel the format lacks reads 0, and
/// alpha 255.
pub fn decode_rgba(d: &[u8], max_side: u32) -> Result<Image, Ktx2Error> {
    if d.len() < 104 || d[..12] != IDENTIFIER {
        return Err(Ktx2Error::NotKtx2);
    }
    let (format, width, height, depth) = (u32_at(d, 12), u32_at(d, 20), u32_at(d, 24), u32_at(d, 28));
    let (layers, faces, supercompression) = (u32_at(d, 32), u32_at(d, 36), u32_at(d, 44));
    // (VkFormat's numbers, UNORM and SRGB: bytes a pixel, and where R, G, B, A are in one)
    let (bpp, at): (usize, [Option<usize>; 4]) = match format {
        9 | 15 => (1, [Some(0), None, None, None]),
        16 | 22 => (2, [Some(0), Some(1), None, None]),
        23 | 29 => (3, [Some(0), Some(1), Some(2), None]),
        30 | 36 => (3, [Some(2), Some(1), Some(0), None]),
        37 | 43 => (4, [Some(0), Some(1), Some(2), Some(3)]),
        44 | 50 => (4, [Some(2), Some(1), Some(0), Some(3)]),
        0 => return Err(Ktx2Error::Basis),
        _ => return Err(Ktx2Error::Format),
    };
    if supercompression != 0 {
        return Err(Ktx2Error::Supercompressed);
    }
    if depth > 1 || layers > 1 || faces != 1 {
        return Err(Ktx2Error::NotOne2d);
    }
    if width == 0 || height == 0 {
        return Err(Ktx2Error::NoSize);
    }
    let max_side = if max_side == 0 { MAX_SIDE } else { max_side };
    if width > max_side || height > max_side {
        return Err(Ktx2Error::TooLarge);
    }
    // (level 0: the first entry of the level index, after the 80-byte header)
    let (off, len) = (u64_at(d, 80), u64_at(d, 88));
    let pixels = u64::from(width) * u64::from(height);
    let need = pixels * bpp as u64;
    let n = d.len() as u64;
    if len < need || off > n || n - off < need {
        return Err(Ktx2Error::Damaged);
    }
    // (in range of the file now, so each fits a usize)
    let src = &d[off as usize..(off + need) as usize];
    let mut rgba = Vec::with_capacity(pixels as usize * 4);
    for s in src.chunks_exact(bpp) {
        for (c, a) in at.iter().enumerate() {
            rgba.push(match a {
                Some(i) => s[*i],
                None if c == 3 => 255,
                None => 0,
            });
        }
    }
    Ok(Image { width, height, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A KTX2 file of one level: format, sides, the pixels' bytes, and the fields that must be left as they are.
    pub(crate) fn file(format: u32, w: u32, h: u32, px: &[u8], layers: u32, faces: u32, sc: u32) -> Vec<u8> {
        let mut d = vec![0u8; 104];
        d[..12].copy_from_slice(&IDENTIFIER);
        for (at, v) in [(12, format), (16, 1), (20, w), (24, h), (28, 0), (32, layers), (36, faces), (40, 1), (44, sc)]
        {
            d[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        d[80..88].copy_from_slice(&104u64.to_le_bytes());
        d[88..96].copy_from_slice(&(px.len() as u64).to_le_bytes());
        d.extend_from_slice(px);
        d
    }

    #[test]
    fn eight_bit_formats_are_read_into_rgba() {
        let i = decode_rgba(&file(37, 2, 1, &[1, 2, 3, 4, 5, 6, 7, 8], 0, 1, 0), 0).unwrap();
        assert_eq!((i.width, i.height, i.rgba), (2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]));
        let i = decode_rgba(&file(50, 1, 1, &[1, 2, 3, 4], 0, 1, 0), 0).unwrap();
        assert_eq!(i.rgba, [3, 2, 1, 4], "B8G8R8A8 sRGB: its blue and red swapped into place");
        assert_eq!(decode_rgba(&file(9, 1, 1, &[7], 0, 1, 0), 0).unwrap().rgba, [7, 0, 0, 255], "R8: red, opaque");
        assert_eq!(decode_rgba(&file(22, 1, 1, &[7, 8], 1, 1, 0), 0).unwrap().rgba, [7, 8, 0, 255]);
        assert_eq!(decode_rgba(&file(30, 1, 1, &[1, 2, 3], 0, 1, 0), 0).unwrap().rgba, [3, 2, 1, 255]);
    }

    #[test]
    fn what_is_not_taken_is_refused_with_its_reason() {
        let px = [0u8; 16];
        assert_eq!(decode_rgba(b"PNG", 0), Err(Ktx2Error::NotKtx2));
        assert_eq!(decode_rgba(&file(0, 1, 1, &px, 0, 1, 1), 0), Err(Ktx2Error::Basis));
        assert_eq!(decode_rgba(&file(131, 4, 4, &px, 0, 1, 0), 0), Err(Ktx2Error::Format), "BC1");
        assert_eq!(decode_rgba(&file(37, 1, 1, &px, 0, 1, 2), 0), Err(Ktx2Error::Supercompressed), "Zstandard");
        assert_eq!(decode_rgba(&file(37, 1, 1, &px, 0, 6, 0), 0), Err(Ktx2Error::NotOne2d), "a cube map");
        assert_eq!(decode_rgba(&file(37, 1, 1, &px, 2, 1, 0), 0), Err(Ktx2Error::NotOne2d), "an array");
        assert_eq!(decode_rgba(&file(37, 0, 1, &px, 0, 1, 0), 0), Err(Ktx2Error::NoSize));
        assert_eq!(decode_rgba(&file(37, 9, 1, &[0; 36], 0, 1, 0), 8), Err(Ktx2Error::TooLarge));
        assert_eq!(decode_rgba(&file(37, 2, 2, &px[..8], 0, 1, 0), 0), Err(Ktx2Error::Damaged), "short");
        let mut far = file(37, 1, 1, &px[..4], 0, 1, 0);
        far[80..88].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(decode_rgba(&far, 0), Err(Ktx2Error::Damaged), "an offset past the end, not wrapped");
    }
}
