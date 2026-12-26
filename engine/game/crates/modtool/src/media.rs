//! A mod's icon and screenshots: downloaded by the builder into its cache, capped in bytes and in pixels, and given
//! to the game and the launcher as local files. The game draws them as opaque images and never fetches anything.
//!
//! Only PNG and JPEG are kept, read far enough to know their size: a file of another kind, or larger than
//! [`PIXELS_MAX`] on a side, is not kept. Kept at `<cache>/mods/media/<16 hex of the URL's SHA-256>.<png|jpg>`, and
//! not downloaded again while it is there.

use std::path::{Path, PathBuf};

use crate::net::{Net, Watch};

/// The most bytes an image may have.
pub const BYTES_MAX: u64 = 4 << 20;
/// The most pixels on a side.
pub const PIXELS_MAX: u32 = 4096;

/// What kind of image the bytes are, and its width and height: PNG or JPEG only.
#[must_use]
pub fn image_size(b: &[u8]) -> Option<(&'static str, u32, u32)> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") && b.get(12..16) == Some(b"IHDR") {
        let w = u32::from_be_bytes(b.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(b.get(20..24)?.try_into().ok()?);
        return Some(("png", w, h));
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        // (the markers up to the first frame header, SOF0 to SOF15 but DHT, JPG and DAC)
        let mut i = 2usize;
        while i.checked_add(4)? <= b.len() {
            if b[i] != 0xFF {
                return None;
            }
            let marker = b[i + 1];
            if marker == 0xFF {
                i += 1;
                continue;
            }
            let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                let h = u16::from_be_bytes([*b.get(i + 5)?, *b.get(i + 6)?]);
                let w = u16::from_be_bytes([*b.get(i + 7)?, *b.get(i + 8)?]);
                return Some(("jpg", u32::from(w), u32::from(h)));
            }
            i = i.checked_add(2)?.checked_add(len)?;
        }
    }
    None
}

/// The local file of the image at `url`, downloaded once into `<cache>/mods/media`; `None` when it cannot be had
/// or is not an image this module keeps.
pub fn local(net: &dyn Net, cache: &Path, url: &str, watch: &Watch<'_>) -> Option<PathBuf> {
    let dir = cache.join("mods").join("media");
    let stem = mods_stamp::hex(&mods_stamp::sha256(url.as_bytes()))[..16].to_owned();
    for ext in ["png", "jpg"] {
        let p = dir.join(format!("{stem}.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    let bytes = net.get(url, BYTES_MAX, watch).ok()?;
    let (ext, w, h) = image_size(&bytes)?;
    if w == 0 || h == 0 || w > PIXELS_MAX || h > PIXELS_MAX {
        return None;
    }
    let p = dir.join(format!("{stem}.{ext}"));
    build_core::fsx::write_atomic(&p, &bytes).ok()?;
    Some(p)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A PNG's first bytes, of this size (enough for [`image_size`]).
    pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[8, 6, 0, 0, 0]);
        b
    }

    #[test]
    fn sizes_read() {
        assert_eq!(image_size(&png(64, 32)), Some(("png", 64, 32)));
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 11, 8, 0, 20, 0, 40, 3];
        assert_eq!(image_size(&jpeg), Some(("jpg", 40, 20)));
        assert_eq!(image_size(b"GIF89a"), None);
        assert_eq!(image_size(&[0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xFF]), None);
    }

    #[test]
    fn kept_once_and_capped() {
        let net = crate::net::FakeNet::default();
        let cache = crate::testing::Scratch::new("media");
        net.serve("https://m.example/icon.png", png(64, 64));
        net.serve("https://m.example/huge.png", png(10_000, 10));
        net.serve("https://m.example/x.gif", b"GIF89a".to_vec());
        let w = Watch::none();
        let p = local(&net, cache.path(), "https://m.example/icon.png", &w).unwrap();
        assert!(p.to_string_lossy().ends_with(".png"));
        assert_eq!(local(&net, cache.path(), "https://m.example/icon.png", &w), Some(p));
        assert_eq!(net.log.lock().unwrap().len(), 1, "downloaded once");
        assert_eq!(local(&net, cache.path(), "https://m.example/huge.png", &w), None);
        assert_eq!(local(&net, cache.path(), "https://m.example/x.gif", &w), None);
    }
}
