//! The game's own banner for the launcher's Steam tile: one pinned frame of the game's staff-roll movie, from the
//! player's own dump, with Claysong's mark drawn over its middle.
//!
//! Nothing composed ships. The picture exists only in the player's own game folder (`claysong_hero.png`), made from
//! the player's own romfs and the repository's own glyph master and face; the launcher (ClaysongLauncher's
//! `SteamShortcuts.GameHero`) prefers it for the tile's detail-page banner and drops its generated logo capsule beside
//! it, which would otherwise be a second mark over this one. A game without the movie, or a PC without a decoder, gets
//! no banner and the launcher's own stands: nothing here stops or fails a build.
//!
//! The recipe is pinned to the dump it was chosen on (the movie, the frame, the 1920x620 band of the 1920x1080 frame,
//! by eye over the two seconds around it), and every step verifies the shape it was promised before using it.
//!
//! - The frame is decoded whole and the band is cut here, not by ffmpeg's crop filter, which clamps an out-of-bounds
//!   band silently and hands back the wrong rows at the right size.
//! - An existing `claysong_hero.png` is never replaced, whole or broken: the game folder is the player's, and a banner
//!   they put there (or one an earlier build made) is theirs.
//! - The mark is drawn from the files the repository already ships, the start-up screen's glyph master and the
//!   Libertinus face its fallback word is set in. The start-up screen's flourish under the wording is deliberately not
//!   drawn: review had the line out of the banner, and it does not creep back.
//! - The mark's ink is measured as it is laid down and kept above the band Steam paints its Play gradient over.
//!
//! Decoding a frame needs no program the player must have: the demuxer and the AV1 decoder are built in
//! (`webm.rs` reads the WebM's video track, `re_rav1d` decodes its temporal units). A Windows PC has no ffmpeg at
//! all and a Steam Deck's is whatever its system image ships that month, so a banner that depended on one would
//! simply never appear for most players; a movie this cannot read is reported and leaves no banner. Nothing is staged
//! to disk between runs: the frame travels decoder to memory to the game folder in one call, so a half-finished
//! banner cannot be mistaken for a whole one.

use crate::font::outline::Outline;
use crate::raster::{Filter, Image};
use crate::romfs::Romfs;
use build_core::report::Reporter;
use build_core::{Error, Result, fsx};
use re_rav1d::pixel::{MatrixCoefficients, YUVRange};
use re_rav1d::{Decoder, Picture, PixelLayout, PlanarImageComponent, Plane, Settings};
use std::borrow::Cow;
use std::path::Path;

/// The banner's file in the game folder: the name the launcher reads for its Steam hero
/// (https://git.upstream.invalid/ClaysongDev/ClaysongLauncher/pulls/377 is that half).
pub const HERO_FILE: &str = "claysong_hero.png";
/// The hero slot's size (Steam's detail page; `3840x1240` is its 2x).
pub const HERO_W: usize = 1920;
/// See [`HERO_W`].
pub const HERO_H: usize = 620;
/// The size of every frame in this dump's romfs: what the decoder must hand over before the band is cut.
pub const FRAME_W: usize = 1920;
/// See [`FRAME_W`].
pub const FRAME_H: usize = 1080;
/// The most pixels a movie's frame may have for the decoder to take it on.
const MAX_FRAME_PIXELS: u32 = 120_000_000;
/// The most a banner PNG may be (one sits near 1 MB; well over reads as broken output).
pub const MAX_HERO_BYTES: usize = 8 << 20;

/// The glyph master, from the repository's own assets (the picture the start-up screen renders).
const GLYPH_PNG: &str = "assets/claysong.png";
/// The face the start-up screen sets its fallback word in (`gpu/vk/vk_menu.cpp`), from `third_party/`.
const WORD_FONT: &str = "third_party/fonts/libertinus/LibertinusSerif-Semibold.ttf";
/// The word under the glyph.
const WORD: &str = "CLAYSONG";
/// `ui::kBannerInk`'s heading colour on the start-up screen, opaque (`paste_colour` takes a value a channel).
const CREAM: [u8; 4] = [246, 232, 204, 255];
/// `ui::spaced`'s gap as a share of the letter size.
const GAP_RATIO: f64 = 0.14;
/// The master's soft edge: below this alpha it is glow haze, not mark.
const GLYPH_HAZE: u8 = 60;
/// The glyph's tall side in px (the word is [`MARK_EM_RATIO`] of it).
const MARK_GLYPH_H: usize = 251;
/// The word's size against the glyph's height (the start-up screen's proportions).
const MARK_EM_RATIO: f64 = 0.15;
/// Below this the detail page's Play gradient starts: the mark must end above it.
const MARK_SAFE_BOTTOM: i64 = 498;
/// The word's top below the glyph, as a share of the word size.
const WORD_GAP_RATIO: f64 = 0.30;

/// A title's banner recipe: its movie (`/`-separated under the romfs), the whole-file frame, the band's top row.
pub type Recipe = (&'static str, u32, i32);

/// The recipes by title id: the movie, the frame and the band, chosen by the project lead by eye on a real dump. The
/// frame is one of the movie's keyframes, so it is the only one decoded: a frame between two keyframes costs every
/// frame since the earlier one.
pub static RECIPES: [(u64, Recipe); 1] = [(0x0400_4860_24DE_C000, ("Event/Movie/Dm_StaffCredit_0005.webm", 1284, 110))];

/// The first recipe whose movie this romfs has: a folder built without its .nup, or a game of several titles, still
/// says which it is by the movies it has.
pub fn recipe_in(romfs: &dyn Romfs) -> Option<Recipe> {
    RECIPES.iter().map(|(_, r)| *r).find(|(movie, _, _)| romfs.has(movie))
}

/// The movie's `frame` as its whole [`FRAME_W`] x [`FRAME_H`] rgb24, decoded here in process: the movie's own
/// container ([`crate::webm`]) and codec, no program on the player's PC to find and nothing downloaded. A movie
/// shorter than the recipe says is an error naming the frame; a codec this build does not carry is an error
/// naming the codec.
pub fn extract(bytes: &[u8], frame: u32) -> Result<Vec<u8>> {
    let (w, h, raw) = decode(bytes, frame)?;
    if w as usize != FRAME_W || h as usize != FRAME_H {
        return Err(Error::format("the movie", format!("its frame {w}x{h} is not {FRAME_W}x{FRAME_H}")));
    }
    Ok(raw)
}

/// The `frame` shown, with its size, whatever that size is ([`extract`] holds the recipe's own).
pub(crate) fn decode(bytes: &[u8], frame: u32) -> Result<(u32, u32, Vec<u8>)> {
    // (the demuxer and the decoder (dav1d's C turned into Rust) run with the release build's arithmetic checks: a
    //  damaged movie can overflow one, and that is this movie's error and no banner, never a builder that stops)
    std::panic::catch_unwind(|| decode_unguarded(bytes, frame))
        .unwrap_or_else(|_| Err(Error::format("the movie", "it stopped its reader or its decoder: left unmade")))
}

/// [`decode`], a panic and all.
fn decode_unguarded(bytes: &[u8], frame: u32) -> Result<(u32, u32, Vec<u8>)> {
    let movie = crate::webm::read(bytes)?;
    match movie.codec.as_str() {
        "V_AV1" => decode_av1(&movie.frames, &movie.keyframes, frame),
        other => Err(Error::format(
            "the movie",
            format!("its video is {other}: this build decodes AV1 (V_AV1), and {HERO_FILE} is left unmade"),
        )),
    }
}

/// The `frame` shown, counted in display order, out of an AV1 movie's temporal units, as rgb24.
fn decode_av1(units: &[Vec<u8>], keyframes: &[bool], want: u32) -> Result<(u32, u32, Vec<u8>)> {
    // (start at the last keyframe at or before the frame wanted, not at the movie's first byte: the frames before it
    //  are decoded only to be thrown away, and on a staff roll that is most of a minute of video)
    let start = keyframes
        .iter()
        .enumerate()
        .take(want as usize + 1)
        .filter(|(_, key)| **key)
        .map(|(at, _)| at)
        .next_back()
        .unwrap_or(0);
    let wanted = want as usize - start;
    let mut settings = Settings::new();
    // (one thread: a unit's picture comes out as soon as the unit is in, never some units later)
    settings.set_n_threads(1);
    // (a stream the reference decoder would refuse is refused, not concealed, and so is a frame of absurd size)
    settings.set_strict_std_compliance(true);
    settings.set_frame_size_limit(MAX_FRAME_PIXELS);
    let mut decoder = Decoder::with_settings(&settings)
        .map_err(|e| Error::format("the movie", format!("a decoder for its AV1 does not start ({e})")))?;
    let undecoded = |e| Error::format("the movie", format!("its AV1 does not decode ({e})"));
    let mut shown = 0usize;
    for unit in &units[start..] {
        decoder.send_data(unit.clone(), None, None, None).map_err(undecoded)?;
        let frame = match decoder.get_picture() {
            Ok(frame) => frame,
            Err(re_rav1d::Error::Again) => continue, // (the unit shows nothing)
            Err(e) => return Err(undecoded(e)),
        };
        if shown == wanted {
            return Ok((frame.width(), frame.height(), to_rgb(&frame)?));
        }
        shown += 1;
    }
    Err(Error::format(
        "the movie",
        format!("no frame {want}: the movie is shorter than the recipe says ({shown} shown)"),
    ))
}

/// A decoded 8-bit plane by its rows, each `stride` bytes: the frame's own samples, then the decoder's padding.
struct Rows {
    samples: Plane,
    stride: usize,
}

impl Rows {
    fn row(&self, j: usize) -> &[u8] {
        &self.samples[j * self.stride..][..self.stride]
    }
}

/// A decoded frame as the display shows it: its own matrix and range from the stream (an untagged AV1 movie is
/// BT.601, the matrix ffmpeg's swscale takes for one), chroma bilinear between samples (MPEG siting), rgb24.
fn to_rgb(frame: &Picture) -> Result<Vec<u8>> {
    let (w, h) = (frame.width() as usize, frame.height() as usize);
    if frame.bit_depth() != 8 {
        return Err(Error::format("the movie", "its frame is more than 8 bits a sample: left unmade"));
    }
    if frame.pixel_layout() != PixelLayout::I420 {
        return Err(Error::format("the movie", format!("its frame is {:?}, not 4:2:0", frame.pixel_layout())));
    }
    let [y, u, v] = [PlanarImageComponent::Y, PlanarImageComponent::U, PlanarImageComponent::V]
        .map(|c| Rows { samples: frame.plane(c), stride: frame.stride(c) as usize });
    let full = frame.color_range() == YUVRange::Full;
    let bt709 = frame.matrix_coefficients() == MatrixCoefficients::BT709;
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    // (a chroma sample sits at 2x + 0.5, so luma i falls at (i - 0.5) / 2 chroma samples: bilinear, clamped)
    let sample = |pl: &Rows, i: usize, j: usize| -> f32 {
        let (cx, cy) = ((i as f32 - 0.5) / 2.0, (j as f32 - 0.5) / 2.0);
        let (x0, y0) = (cx.floor(), cy.floor());
        let (fx, fy) = (cx - x0, cy - y0);
        let xi = |x: f32| (x.max(0.0) as usize).min(cw - 1);
        let yi = |yy: f32| (yy.max(0.0) as usize).min(ch - 1);
        let (xa, xb, ya, yb) = (xi(x0), xi(x0 + 1.0), yi(y0), yi(y0 + 1.0));
        let top = pl.row(ya)[xa] as f32 * (1.0 - fx) + pl.row(ya)[xb] as f32 * fx;
        let bot = pl.row(yb)[xa] as f32 * (1.0 - fx) + pl.row(yb)[xb] as f32 * fx;
        top * (1.0 - fy) + bot * fy
    };
    let mut out = vec![0u8; w * h * 3];
    for j in 0..h {
        let yr = y.row(j);
        for (i, &luma) in yr.iter().take(w).enumerate() {
            let luma = luma as f32;
            let cb = sample(&u, i, j) - 128.0;
            let cr = sample(&v, i, j) - 128.0;
            let (yy, cb, cr) = if full {
                (luma, cb, cr)
            } else {
                (255.0 / 219.0 * (luma - 16.0), 255.0 / 224.0 * cb, 255.0 / 224.0 * cr)
            };
            let (r, g, b) = if bt709 {
                (yy + 1.5748 * cr, yy - 0.1873 * cb - 0.4681 * cr, yy + 1.8556 * cb)
            } else {
                (yy + 1.402 * cr, yy - 0.3441 * cb - 0.7141 * cr, yy + 1.772 * cb)
            };
            let o = (j * w + i) * 3;
            out[o] = r.round().clamp(0.0, 255.0) as u8;
            out[o + 1] = g.round().clamp(0.0, 255.0) as u8;
            out[o + 2] = b.round().clamp(0.0, 255.0) as u8;
        }
    }
    Ok(out)
}

/// The hero band: `top`'s [`HERO_H`] rows of a whole [`FRAME_W`] x [`FRAME_H`] frame, as the RGBA picture the tile
/// slot carries (its alpha all opaque; [`Image`] is grey or RGBA). A frame of any other size, or a band off the
/// frame's ends, is refused rather than clamped.
pub fn cut_band(frame: &Image, top: i32) -> Result<Image> {
    if (frame.width, frame.height) != (FRAME_W, FRAME_H) || frame.channels != 4 {
        return Err(Error::format(
            "the banner",
            format!(
                "the frame is {}x{} of {} channels, not {FRAME_W}x{FRAME_H} of 4",
                frame.width, frame.height, frame.channels
            ),
        ));
    }
    if top < 0 || top as usize + HERO_H > FRAME_H {
        return Err(Error::format(
            "the banner",
            format!("the band's top {top} would run off the {FRAME_H}-tall frame"),
        ));
    }
    Ok(frame.crop(0, i64::from(top), HERO_W as i64, i64::from(top) + HERO_H as i64))
}

/// The mark laid out but not yet drawn: the glyph, the word's letters (each a grey mask where it goes), and the box
/// their ink covers.
struct Mark {
    glyph: Image,
    glyph_at: (i64, i64),
    letters: Vec<(Image, i64, i64)>,
    ink: (i64, i64, i64, i64),
}

/// The mark's layout at the recipe's numbers: the glyph at [`MARK_GLYPH_H`] tall, centred over the word, the word
/// [`MARK_EM_RATIO`] of the glyph with [`GAP_RATIO`]'s spacing, and the block's ink centred in the hero, across and
/// down, never below [`MARK_SAFE_BOTTOM`] (the band Steam paints its Play gradient over). The ink box is measured
/// from what is laid down, not from arithmetic about where a pen should land.
fn mark(glyph_master: &Image, face: &ttf_parser::Face<'_>) -> Result<Mark> {
    let mut master = glyph_master.to_rgba();
    for p in master.data.as_chunks_mut::<4>().0 {
        if p[3] < GLYPH_HAZE {
            p[3] = 0;
        }
    }
    let b = master.bbox().ok_or_else(|| Error::format("the mark", format!("{GLYPH_PNG} has no ink above the haze")))?;
    let master = master.crop(b.0 as i64, b.1 as i64, b.2 as i64, b.3 as i64);
    let gw = (MARK_GLYPH_H as f64 * master.width as f64 / master.height as f64).round().max(1.0) as usize;
    let glyph = master.resize(gw, MARK_GLYPH_H, Filter::Lanczos);

    let em = (MARK_GLYPH_H as f64 * MARK_EM_RATIO).max(8.0).floor();
    let scale = em / f64::from(face.units_per_em());
    let gap = em * GAP_RATIO;
    let mut advances = Vec::with_capacity(WORD.chars().count());
    let mut masks: Vec<Option<(Image, f64, f64)>> = Vec::with_capacity(WORD.chars().count());
    for ch in WORD.chars() {
        let gid =
            face.glyph_index(ch).ok_or_else(|| Error::format("the mark", format!("{WORD_FONT} has no {ch:?}")))?;
        advances.push(f64::from(face.glyph_hor_advance(gid).unwrap_or(0)) * scale);
        let outline = Outline::of(face, gid).transformed(scale, 0.0, 0.0);
        let Some((x0, y0, x1, y1)) = outline.bounds() else {
            masks.push(None); // (no ink: a space, were one ever in the word)
            continue;
        };
        // (a pixel of margin each side: the rasterizer draws only inside its box)
        let (left, top) = (x0 - 1.0, y1 + 1.0);
        let (w, h) = ((x1 - x0).ceil() as usize + 2, (y1 - y0).ceil() as usize + 2);
        masks.push(Some((outline.rasterize(1.0, left, top, w, h), left, top)));
    }
    let word_w: f64 = advances.iter().sum::<f64>() + gap * (WORD.chars().count() as f64 - 1.0);
    let block_w = (gw as f64).max(word_w);
    // (laid out at the top left, then moved to the middle by its ink)
    let glyph_at = (((block_w - gw as f64) / 2.0).round() as i64, 0);
    let word_top = MARK_GLYPH_H as i64 + (em * WORD_GAP_RATIO) as i64;
    let baseline = word_top as f64 + f64::from(face.ascender()) * scale;

    let mut letters = Vec::with_capacity(masks.len());
    let mut pen = (block_w - word_w) / 2.0;
    for (advance, mask) in advances.iter().zip(masks) {
        if let Some((mask, left, top)) = mask {
            letters.push((mask, (pen + left).round() as i64, (baseline - top).round() as i64));
        }
        pen += advance + gap;
    }

    // (the ink's own box: the glyph's ink and every letter's, where they were put)
    let mut ink: Option<(i64, i64, i64, i64)> = None;
    if let Some((x0, y0, x1, y1)) = glyph.bbox() {
        ink = Some((glyph_at.0 + x0 as i64, glyph_at.1 + y0 as i64, glyph_at.0 + x1 as i64, glyph_at.1 + y1 as i64));
    }
    for (mask, x, y) in &letters {
        if let Some((x0, y0, x1, y1)) = mask.bbox() {
            let b = (x + x0 as i64, y + y0 as i64, x + x1 as i64, y + y1 as i64);
            ink = Some(match ink {
                None => b,
                Some((ax0, ay0, ax1, ay1)) => (ax0.min(b.0), ay0.min(b.1), ax1.max(b.2), ay1.max(b.3)),
            });
        }
    }
    let ink = ink.ok_or_else(|| Error::format("the mark", "nothing of the mark has ink"))?;
    let dx = (HERO_W as i64 - ink.0 - ink.2) / 2;
    let dy = ((HERO_H as i64 - ink.1 - ink.3) / 2).min(MARK_SAFE_BOTTOM - ink.3);
    Ok(Mark {
        glyph_at: (glyph_at.0 + dx, glyph_at.1 + dy),
        letters: letters.into_iter().map(|(m, x, y)| (m, x + dx, y + dy)).collect(),
        ink: (ink.0 + dx, ink.1 + dy, ink.2 + dx, ink.3 + dy),
        glyph,
    })
}

impl Mark {
    /// The mark drawn onto the hero: the glyph blended in by its own alpha, the word's letters by their coverage.
    fn draw(&self, hero: &mut Image) {
        debug_assert!(
            self.ink.0 >= 0 && self.ink.1 >= 0 && self.ink.2 <= hero.width as i64 && self.ink.3 <= hero.height as i64,
            "the mark's ink box, {:?}, is inside the hero",
            self.ink
        );
        hero.paste(&self.glyph, &self.glyph.channel(3), self.glyph_at.0, self.glyph_at.1);
        for (mask, x, y) in &self.letters {
            hero.paste_colour(&CREAM, mask, *x, *y);
        }
    }
}

/// A checkout's mark source, or the builder's own copy when no tools root is needed (`steam-art`).
fn source_bytes(root: &Path, rel: &str, embedded: &'static [u8]) -> Result<Cow<'static, [u8]>> {
    if root.as_os_str().is_empty() {
        return Ok(Cow::Borrowed(embedded));
    }
    let path = root.join(rel);
    std::fs::read(&path).map(Cow::Owned).map_err(|e| Error::io(path, e))
}

/// A whole banner PNG of the hero's exact size (the launcher's `SteamShortcuts.GameHero` reads no less).
pub fn whole_hero(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_HERO_BYTES && Image::from_png(bytes, 4, "a banner").is_ok_and(|im| im.size() == (HERO_W, HERO_H))
}

/// `game`'s [`HERO_FILE`], made from the romfs at `root`'s glyph master and face: whether the game folder has a whole
/// banner after this (made now, or already there). An empty `root` uses the builder's embedded glyph and face,
/// so a standalone `steam-art` needs no checkout. Every fault ends the step with no banner and no half one:
/// nothing is ever staged beside the destination, and no file at that name is ever replaced, whole or broken.
pub fn make(romfs: &dyn Romfs, game: &Path, root: &Path, r: &Reporter) -> Result<bool> {
    let dst = game.join(HERO_FILE);
    match std::fs::read(&dst) {
        Ok(b) if whole_hero(&b) => return Ok(true), // (the recipe the player's or an earlier build's banner stands)
        Ok(_) => {
            r.log(format!(
                "a {HERO_FILE} is already in the game folder and is not a whole {HERO_W}x{HERO_H} banner: left exactly as it is, the tile keeps the launcher's own"
            ));
            return Ok(false);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Error::io(&dst, e)),
    }
    let Some((movie, frame, top)) = recipe_in(romfs) else {
        r.log("no banner recipe for this game's movies: the tile keeps the launcher's own banner");
        return Ok(false);
    };
    let glyph = source_bytes(root, GLYPH_PNG, include_bytes!("../../../../assets/claysong.png"))?;
    let glyph = crate::icon::decode(&glyph, GLYPH_PNG)?;
    let font = source_bytes(
        root,
        WORD_FONT,
        include_bytes!("../../../../third_party/fonts/libertinus/LibertinusSerif-Semibold.ttf"),
    )?;
    let face = ttf_parser::Face::parse(&font, 0)
        .map_err(|e| Error::format(WORD_FONT, format!("not a face this reads ({e})")))?;

    let raw = extract(&romfs.read(movie)?, frame)?;
    let mut still = Image::new(FRAME_W, FRAME_H, 4, &[0, 0, 0, 255]);
    for (px, rgb) in still.data.as_chunks_mut::<4>().0.iter_mut().zip(raw.as_chunks::<3>().0) {
        px[..3].copy_from_slice(rgb);
    }
    let mut hero = cut_band(&still, top)?;
    mark(&glyph, &face)?.draw(&mut hero);
    if hero.size() != (HERO_W, HERO_H) {
        return Err(Error::format("the banner", format!("the hero came out {}x{}", hero.width, hero.height)));
    }
    let png = hero.png();
    if png.len() > MAX_HERO_BYTES {
        return Err(Error::format(
            "the banner",
            format!("the banner is {} bytes, more than {MAX_HERO_BYTES}: left unmade", png.len()),
        ));
    }
    fsx::write_if_changed(&dst, &png)?;
    r.log(format!(
        "the banner: {HERO_FILE}, from {movie}'s frame {frame}, with Claysong's mark drawn from the repository's own glyph and face"
    ));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::romfs::Folder;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("build-assets-hero-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The repository the tests stand in: its glyph master and face are the real ones (they are what ships).
    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }

    fn reporter() -> Reporter {
        Reporter::to(build_core::report::Format::Text, Box::new(Vec::new()))
    }

    fn glyph() -> Image {
        let bytes = std::fs::read(root().join(GLYPH_PNG)).unwrap();
        crate::icon::decode(&bytes, GLYPH_PNG).unwrap()
    }

    #[test]
    fn an_empty_tools_root_uses_the_embedded_mark_sources() {
        let bytes = source_bytes(Path::new(""), "no-checkout-here", b"the shipped mark").unwrap();
        assert_eq!(bytes.as_ref(), b"the shipped mark");
    }

    #[test]
    fn a_recipe_is_found_by_the_movie_the_romfs_has() {
        let d = scratch("recipe");
        let romfs = Folder::new(&d).unwrap();
        assert!(recipe_in(&romfs).is_none(), "an empty romfs has no recipe");
        let (movie_name, _, _) = RECIPES[0].1;
        let movie = d.join(movie_name);
        std::fs::create_dir_all(movie.parent().unwrap()).unwrap();
        std::fs::write(&movie, b"stand-in").unwrap();
        assert_eq!(recipe_in(&Folder::new(&d).unwrap()), Some(RECIPES[0].1));
    }

    #[test]
    fn the_band_is_cut_from_a_whole_frame_and_any_other_shape_is_refused() {
        let mut frame = Image::rgba(FRAME_W, FRAME_H);
        for y in 0..FRAME_H {
            for x in 0..FRAME_W {
                let p = frame.px_mut(x, y);
                p.copy_from_slice(&[(y >> 4) as u8, (x >> 3) as u8, 7, 255]);
            }
        }
        let band = cut_band(&frame, 110).unwrap();
        assert_eq!(band.size(), (HERO_W, HERO_H));
        assert_eq!(band.channels, 4);
        assert_eq!(band.px(5, 0)[0], (110 >> 4) as u8, "the band's first row is the frame's row 110");
        assert_eq!(band.px(5, HERO_H - 1)[0], ((110 + HERO_H - 1) >> 4) as u8);
        assert!(cut_band(&Image::rgba(1920, 720), 0).is_err(), "not the movie's frame");
        assert!(cut_band(&frame, -1).is_err(), "a band off the top");
        assert!(cut_band(&frame, (FRAME_H - HERO_H + 1) as i32).is_err(), "a band off the foot");
    }

    #[test]
    fn the_mark_is_glyph_over_word_with_nothing_hanging_under_it() {
        // (the review asked the gold rule out from under the wording: the mark's ink must stop at the word's own
        //  box, where the rule's line, curls and diamond all hung. A flat hero, the real master and face)
        let font = std::fs::read(root().join(WORD_FONT)).unwrap();
        let face = ttf_parser::Face::parse(&font, 0).unwrap();
        let mark = mark(&glyph(), &face).unwrap();
        let (x0, y0, x1, y1) = mark.ink;
        assert!((x0 + x1 - HERO_W as i64).abs() <= 1, "centred across: {x0}..{x1}");
        assert!((y0 + y1 - HERO_H as i64).abs() <= 1, "centred down: {y0}..{y1}");
        assert!(y1 <= MARK_SAFE_BOTTOM, "the ink's foot stays inside the band Steam paints clean");
        let word_top = mark.glyph_at.1 + MARK_GLYPH_H as i64 + (mark_word_em() * WORD_GAP_RATIO) as i64;
        let word_bottom = word_top + (f64::from(face.ascender()) - f64::from(face.descender())) as i64;
        assert!(y1 <= word_bottom + 2, "nothing of the mark hangs under the word: the rule lived there");

        let mut hero = Image::new(HERO_W, HERO_H, 4, &[128, 128, 128, 255]);
        mark.draw(&mut hero);
        assert_eq!(hero.size(), (HERO_W, HERO_H));
        let (mut cream, mut blended) = (0, 0);
        for y in 0..HERO_H {
            for x in 0..HERO_W {
                let p = hero.px(x, y);
                if p == CREAM {
                    cream += 1;
                } else if p != [128, 128, 128, 255] {
                    blended += 1;
                }
            }
        }
        assert!(cream > 300, "the word's strokes are their cream");
        assert!(blended > 300, "the glyph's and the letters' edges blend into the still, not replace it");
        let below = (y1 + 3) as usize;
        for y in below..HERO_H {
            for x in 0..HERO_W {
                assert_eq!(hero.px(x, y), &[128, 128, 128, 255], "the still under the mark's foot is untouched");
            }
        }
    }

    fn mark_word_em() -> f64 {
        (MARK_GLYPH_H as f64 * MARK_EM_RATIO).max(8.0).floor()
    }

    #[test]
    fn an_existing_file_at_the_banners_name_is_never_replaced() {
        let d = scratch("existing");
        let work = d.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let whole = Image::new(HERO_W, HERO_H, 4, &[1, 2, 3, 255]).png();
        std::fs::write(d.join(HERO_FILE), &whole).unwrap();
        let romfs = Folder::new(&d).unwrap();
        assert!(make(&romfs, &d, &root(), &reporter()).unwrap(), "a whole banner already there is one");
        assert_eq!(std::fs::read(d.join(HERO_FILE)).unwrap(), whole, "and it is left exactly as it is");

        std::fs::write(d.join(HERO_FILE), b"not a png").unwrap();
        assert!(!make(&romfs, &d, &root(), &reporter()).unwrap());
        assert_eq!(std::fs::read(d.join(HERO_FILE)).unwrap(), b"not a png", "a broken one is left too");
    }

    fn fixture() -> Vec<u8> {
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/av1-4.webm")).unwrap()
    }

    /// The real movie, on a PC that has the dump: `CLAYSONG_HERO_ROMFS=<romfs> cargo test -p build-assets
    /// the_dump_on_this_pc_makes_the_banner`. Skipped (not failed) where there is no dump to name.
    #[test]
    fn the_dump_on_this_pc_makes_the_banner() {
        let Ok(romfs) = std::env::var("CLAYSONG_HERO_ROMFS") else { return };
        let d = scratch("dump");
        let made = make(&Folder::new(Path::new(&romfs)).unwrap(), &d, &root(), &reporter()).unwrap();
        assert!(made, "the real movie makes a banner");
        let bytes = std::fs::read(d.join(HERO_FILE)).unwrap();
        assert!(whole_hero(&bytes), "a whole {HERO_W}x{HERO_H} banner");
        let (_, (name, frame, _)) = RECIPES[0];
        let movie = crate::webm::read(&Folder::new(Path::new(&romfs)).unwrap().read(name).unwrap()).unwrap();
        assert!(movie.keyframes[frame as usize], "the recipe's frame {frame} is a keyframe: it alone is decoded");
        assert!(bytes.len() > 10_000, "a picture, not a flat fill ({} bytes)", bytes.len());

        // and a second run leaves it exactly as it is (the player's own, or the one just made)
        let made = make(&Folder::new(Path::new(&romfs)).unwrap(), &d, &root(), &reporter()).unwrap();
        assert!(made);
        assert_eq!(std::fs::read(d.join(HERO_FILE)).unwrap(), bytes, "never replaced");
    }

    #[test]
    fn the_movie_is_read_by_its_container_and_decoded_in_process() {
        let bytes = fixture();
        let (w, h, raw) = decode(&bytes, 3).unwrap();
        assert_eq!((w, h), (64, 64), "the fixture's own size");
        assert_eq!(raw.len(), 64 * 64 * 3, "frame 3 is the fixture's fourth, whole");
        assert!(raw.iter().any(|&b| b != raw[0]), "and it is a picture, not one flat colour");
        let err = decode(&bytes, 4).unwrap_err();
        assert!(format!("{err}").contains("no frame 4"), "a frame past the end is named: {err}");
    }

    /// A damaged movie that makes the reader's or the decoder's arithmetic overflow (a byte of the fixture flipped,
    /// found by flipping each) is an error and no banner, not a stopped builder.
    #[test]
    fn a_damaged_movie_that_panics_is_an_error_and_no_banner() {
        let movie = fixture();
        for flip in [0x01u8, 0x80, 0xff] {
            let mut bad = movie.clone();
            bad[565] ^= flip;
            let _ = decode(&bad, 3);
        }
    }

    /// The fixture's last frame to the byte: a decoder or a conversion that reads a plane, a stride or a colour in
    /// another way makes another picture.
    #[test]
    fn the_fixtures_frame_is_the_same_to_the_byte() {
        let (_, _, raw) = decode(&fixture(), 3).unwrap();
        assert_eq!(sha1_smol::Sha1::from(&raw).digest().to_string(), "dbb16ffdb31c45732584945d0fbf6f05ae110505");
    }

    #[test]
    fn a_movie_this_cannot_read_is_an_error_and_no_banner() {
        let err = extract(b"not a webm", 0).unwrap_err();
        assert!(format!("{err}").contains("the movie"), "the fault names the movie: {err}");
    }
}
