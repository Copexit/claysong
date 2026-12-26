//! The glyph atlas: glyphs rasterised by zeno from skrifa's outlines (parley's own font reader) into pages the renderer keeps as textures (`docs/dev/reference/ui-draw-list.md`,
//! "Pages").
//!
//! - **Pages** are 1024 x 1024: R8 for coverage masks, RGBA8 (straight alpha, sRGB-encoded) for colour glyphs. A glyph
//!   goes on a shelf of a page of its format (a shelf packer: rows of glyphs of about one height), with a texel of room
//!   round it so sampling never bleeds.
//! - **Keys.** A glyph is rasterised once for its font (the font's blob and index), glyph id, size (in quarters of a
//!   pixel), sub-pixel x position (in quarters of a pixel: 4 buckets), faux bold, and the font's variation coordinates.
//!   Hinting is off: the glyphs keep their shapes at any size, as the layout measured them. Faux bold moves each
//!   contour's points out along their corners' bisectors (FreeType's `FT_Outline_EmboldenXY`, as swash did).
//! - **One font reader.** The outlines are skrifa's, the same version parley shapes with, so the binary carries one
//!   font reader. A colour glyph (COLR layers, a bitmap strike) is drawn as its outline glyph, a coverage mask in the
//!   text's colour: no font the game reads has colour glyphs, and the RGBA8 pages wait for one that does.
//! - **Eviction.** Each page remembers the frame it was last drawn from ([`Atlas::begin_frame`]). With every page of a
//!   format full and the cap of pages reached, the page drawn from longest ago, and not this frame, is cleared and taken
//!   again under a new id (the old id listed as dropped, so the renderer lets its texture go); its glyphs are forgotten
//!   and rasterised again when next drawn. When every page was drawn from this frame, a glyph that fits nowhere is
//!   skipped (counted in [`AtlasStats::skipped`]): a frame with more text than the atlas holds loses glyphs, never panics.
//! - **Uploads.** What changed of a page since the last [`Atlas::take`] is one bounding rect, its texels copied into the
//!   frame; a page made since is fresh, and copied whole.

use std::collections::HashMap;

use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{GlyphId, MetadataProvider};
use zeno::{Format, Mask, Origin, Point, Scratch, Vector, Verb};

use crate::draw::{PageInfo, format};

/// A page's side, texels.
pub const PAGE_SIZE: u32 = 1024;
/// Texels of room round each glyph.
const PAD: u32 = 1;
/// Sub-pixel positions across a pixel.
pub const X_BUCKETS: u8 = 4;
/// R8 pages at most, by default.
pub const R8_PAGES: usize = 4;
/// RGBA8 pages at most, by default.
pub const RGBA_PAGES: usize = 2;
/// The largest glyph rasterised, pixels a side (a larger one is skipped: no shelf could take it).
const GLYPH_MAX: u32 = 512;

/// Where a glyph is in the atlas, and how it sits on its pen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphQuad {
    /// Its page's id.
    pub page: u32,
    /// Its texels in the page, in fractions: u0, v0, u1, v1.
    pub uv: [f32; 4],
    /// Its bitmap's top-left from the pen on the baseline, pixels (y down).
    pub offset: [f32; 2],
    /// Its bitmap's size, pixels.
    pub size: [f32; 2],
    /// A colour glyph (an RGBA8 page: an IMAGE quad), else a coverage mask (R8: a MASK quad).
    pub colour: bool,
}

/// What the atlas holds and has done, for the metrics and the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AtlasStats {
    /// Pages live.
    pub pages: usize,
    /// Glyphs placed on them.
    pub glyphs: usize,
    /// Glyphs that fitted nowhere (every page drawn from in their frame), since the atlas was made.
    pub skipped: u64,
    /// Pages cleared and taken again, since the atlas was made.
    pub evictions: u64,
}

/// A glyph's key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    blob: u64,
    index: u32,
    glyph: u32,
    /// Size in quarters of a pixel.
    size: u32,
    /// Sub-pixel bucket.
    x: u8,
    bold: bool,
    /// The variation coordinates' hash (0: none).
    coords: u64,
}

/// A glyph placed (or known to have no pixels).
#[derive(Debug, Clone, Copy)]
struct Entry {
    /// The page's id (0: an empty glyph, a space).
    page: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    left: i32,
    top: i32,
    colour: bool,
}

/// A row of glyphs on a page.
#[derive(Debug, Clone, Copy)]
struct Shelf {
    y: u32,
    h: u32,
    /// Its next free x.
    x: u32,
}

/// One page.
#[derive(Debug)]
struct Page {
    id: u32,
    format: u32,
    pixels: Vec<u8>,
    shelves: Vec<Shelf>,
    /// The next shelf's top.
    next_y: u32,
    /// The frame it was last drawn from.
    used: u64,
    /// What changed since the last take: x0, y0, x1, y1.
    dirty: Option<[u32; 4]>,
    fresh: bool,
    glyphs: usize,
}

impl Page {
    fn new(id: u32, format: u32, frame: u64) -> Self {
        let bpp = bytes_per_texel(format);
        Self {
            id,
            format,
            pixels: vec![0; (PAGE_SIZE * PAGE_SIZE * bpp) as usize],
            shelves: Vec::new(),
            next_y: 0,
            used: frame,
            dirty: None,
            fresh: true,
            glyphs: 0,
        }
    }

    /// Room for a `w` x `h` glyph (its padding included): its top-left.
    fn place(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (pw, ph) = (w + 2 * PAD, h + 2 * PAD);
        if pw > PAGE_SIZE || ph > PAGE_SIZE {
            return None;
        }
        // (the best shelf: tall enough, not much taller, with room left)
        let mut best: Option<usize> = None;
        for (i, s) in self.shelves.iter().enumerate() {
            if s.h >= ph
                && s.h <= ph + ph / 4 + 2
                && PAGE_SIZE - s.x >= pw
                && best.is_none_or(|b| self.shelves[b].h > s.h)
            {
                best = Some(i);
            }
        }
        let i = match best {
            Some(i) => i,
            None => {
                if PAGE_SIZE - self.next_y < ph {
                    return None;
                }
                self.shelves.push(Shelf { y: self.next_y, h: ph, x: 0 });
                self.next_y += ph;
                self.shelves.len() - 1
            }
        };
        let s = &mut self.shelves[i];
        let at = (s.x + PAD, s.y + PAD);
        s.x += pw;
        Some(at)
    }

    fn mark_dirty(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        self.dirty = Some(match self.dirty {
            Some(d) => [d[0].min(x0), d[1].min(y0), d[2].max(x1), d[3].max(y1)],
            None => [x0, y0, x1, y1],
        });
    }

    fn clear(&mut self, id: u32, frame: u64) {
        self.id = id;
        self.pixels.fill(0);
        self.shelves.clear();
        self.next_y = 0;
        self.used = frame;
        self.dirty = None;
        self.fresh = true;
        self.glyphs = 0;
    }
}

fn bytes_per_texel(format: u32) -> u32 {
    if format == format::RGBA8 { 4 } else { 1 }
}

/// The glyph atlas.
pub struct Atlas {
    scratch: Scratch,
    outline: Outline,
    pages: Vec<Page>,
    glyphs: HashMap<Key, Entry>,
    dropped: Vec<u32>,
    next_id: u32,
    frame: u64,
    r8_cap: usize,
    rgba_cap: usize,
    skipped: u64,
    evictions: u64,
}

impl std::fmt::Debug for Atlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Atlas").field("stats", &self.stats()).finish_non_exhaustive()
    }
}

impl Default for Atlas {
    fn default() -> Self {
        Self::new()
    }
}

impl Atlas {
    /// An empty atlas of the default caps ([`R8_PAGES`], [`RGBA_PAGES`]).
    #[must_use]
    pub fn new() -> Self {
        Self::with_pages(R8_PAGES, RGBA_PAGES)
    }

    /// An empty atlas of at most `r8` mask pages and `rgba` colour pages (each at least 1).
    #[must_use]
    pub fn with_pages(r8: usize, rgba: usize) -> Self {
        Self {
            scratch: Scratch::new(),
            outline: Outline::default(),
            pages: Vec::new(),
            glyphs: HashMap::new(),
            dropped: Vec::new(),
            next_id: 1,
            frame: 1,
            r8_cap: r8.max(1),
            rgba_cap: rgba.max(1),
            skipped: 0,
            evictions: 0,
        }
    }

    /// A new frame: the glyphs looked up from now are this frame's (their pages are not evicted in it).
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.saturating_add(1);
    }

    /// Page `page` marked drawn from this frame without a glyph looked up (a cached list that still samples it), so it
    /// is not evicted in this frame. An id no longer live does nothing.
    pub fn touch(&mut self, page: u32) {
        let frame = self.frame;
        if let Some(p) = self.pages.iter_mut().find(|p| p.id == page) {
            p.used = frame;
        }
    }

    fn new_id(&mut self) -> u32 {
        let id = self.next_id;
        // (ids stay below the page bit and are never given again in a run)
        self.next_id = self.next_id.saturating_add(1).min(crate::draw::PAGE_BIT - 1);
        id
    }

    /// Glyph `glyph_id` of `font` (with its variation `coords`, faux bold when `bold`) at `size_px` pixels, its pen
    /// `x_fract` of a pixel past a whole one: where it is in the atlas, rasterised now if it was not. `None`: it has
    /// no pixels (a space), the font cannot be read, or it fits nowhere this frame.
    pub fn glyph(
        &mut self,
        font: &parley::FontData,
        coords: &[i16],
        bold: bool,
        glyph_id: u32,
        size_px: f32,
        x_fract: f32,
    ) -> Option<GlyphQuad> {
        if !(size_px.is_finite() && size_px > 0.0 && size_px < 4096.0) {
            return None;
        }
        let fract = if x_fract.is_finite() { x_fract.rem_euclid(1.0) } else { 0.0 };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let key = Key {
            blob: font.data.id(),
            index: font.index,
            glyph: glyph_id,
            size: (size_px * 4.0).round() as u32,
            x: ((fract * f32::from(X_BUCKETS)) as u8).min(X_BUCKETS - 1),
            bold,
            coords: hash_coords(coords),
        };
        let e = match self.glyphs.get(&key) {
            Some(e) => *e,
            None => {
                let e = self.rasterise(&key, font, coords)?;
                self.glyphs.insert(key, e);
                e
            }
        };
        if e.page == 0 {
            return None;
        }
        let frame = self.frame;
        let page = self.pages.iter_mut().find(|p| p.id == e.page)?;
        page.used = frame;
        #[allow(clippy::cast_precision_loss)]
        let (s, x, y, w, h) = (PAGE_SIZE as f32, e.x as f32, e.y as f32, e.w as f32, e.h as f32);
        #[allow(clippy::cast_precision_loss)]
        Some(GlyphQuad {
            page: e.page,
            uv: [x / s, y / s, (x + w) / s, (y + h) / s],
            offset: [e.left as f32, -(e.top as f32)],
            size: [w, h],
            colour: e.colour,
        })
    }

    /// The glyph rasterised and put on a page: its entry (`page` 0 when it has no pixels), `None` when it could not be
    /// (the font unreadable, the glyph too large, or no room).
    fn rasterise(&mut self, key: &Key, font: &parley::FontData, coords: &[i16]) -> Option<Entry> {
        let fref = skrifa::FontRef::from_index(font.data.data(), font.index).ok()?;
        let glyph = fref.outline_glyphs().get(GlyphId::new(key.glyph))?;
        #[allow(clippy::cast_precision_loss)]
        let size = key.size as f32 / 4.0;
        let coords: Vec<NormalizedCoord> = coords.iter().map(|&c| NormalizedCoord::from_bits(c)).collect();
        self.outline.clear();
        glyph.draw(DrawSettings::unhinted(Size::new(size), LocationRef::new(&coords)), &mut self.outline).ok()?;
        if key.bold {
            self.outline.embolden(size * 0.03);
        }
        let offset = Vector::new(f32::from(key.x) / f32::from(X_BUCKETS), 0.0);
        let (mask, placement) =
            Mask::with_scratch((&self.outline.points[..], &self.outline.verbs[..]), &mut self.scratch)
                .format(Format::Alpha)
                .origin(Origin::BottomLeft)
                .offset(offset)
                .render_offset(offset)
                // (zeno measures the mask here: without it a bottom-left origin's placement.top leaves the height
                //  out, which swash's own call of it knew)
                .inspect(|_, _, _| {})
                .render();
        let (w, h) = (placement.width, placement.height);
        if w == 0 || h == 0 {
            return Some(Entry { page: 0, x: 0, y: 0, w: 0, h: 0, left: 0, top: 0, colour: false });
        }
        if w > GLYPH_MAX || h > GLYPH_MAX {
            self.skipped += 1;
            return None;
        }
        let Some((pi, x, y)) = self.room(format::R8, w, h) else {
            self.skipped += 1;
            return None;
        };
        let page = &mut self.pages[pi];
        let row = w as usize;
        if mask.len() < row * h as usize {
            return None;
        }
        for r in 0..h as usize {
            let at = (y as usize + r) * PAGE_SIZE as usize + x as usize;
            page.pixels[at..at + row].copy_from_slice(&mask[r * row..(r + 1) * row]);
        }
        page.mark_dirty(x, y, x + w, y + h);
        page.glyphs += 1;
        Some(Entry { page: page.id, x, y, w, h, left: placement.left, top: placement.top, colour: false })
    }

    /// A page of `fmt` with room for a `w` x `h` glyph: its index and the glyph's top-left. A new page while under
    /// the cap, else the page of that format drawn from longest ago and not this frame, cleared under a new id.
    fn room(&mut self, fmt: u32, w: u32, h: u32) -> Option<(usize, u32, u32)> {
        for (i, p) in self.pages.iter_mut().enumerate().rev() {
            if p.format == fmt
                && let Some((x, y)) = p.place(w, h)
            {
                return Some((i, x, y));
            }
        }
        let cap = if fmt == format::RGBA8 { self.rgba_cap } else { self.r8_cap };
        let have = self.pages.iter().filter(|p| p.format == fmt).count();
        let frame = self.frame;
        let i = if have < cap {
            let id = self.new_id();
            self.pages.push(Page::new(id, fmt, frame));
            self.pages.len() - 1
        } else {
            let (i, _) = self
                .pages
                .iter()
                .enumerate()
                .filter(|(_, p)| p.format == fmt && p.used < frame)
                .min_by_key(|(_, p)| p.used)?;
            let old = self.pages[i].id;
            self.glyphs.retain(|_, e| e.page != old);
            self.dropped.push(old);
            let id = self.new_id();
            self.pages[i].clear(id, frame);
            self.evictions += 1;
            i
        };
        let (x, y) = self.pages[i].place(w, h)?;
        Some((i, x, y))
    }

    /// Every page live, with what changed of it since the last take (its texels copied), and the pages let go since.
    pub fn take(&mut self) -> (Vec<PageInfo>, Vec<u32>) {
        let mut out = Vec::with_capacity(self.pages.len());
        for p in &mut self.pages {
            let bpp = bytes_per_texel(p.format) as usize;
            let rect = if p.fresh { Some([0, 0, PAGE_SIZE, PAGE_SIZE]) } else { p.dirty };
            let (dirty, pixels) = match rect {
                Some([x0, y0, x1, y1]) if x1 > x0 && y1 > y0 => {
                    let w = (x1 - x0) as usize;
                    let mut px = Vec::with_capacity(w * (y1 - y0) as usize * bpp);
                    for y in y0..y1 {
                        let at = (y as usize * PAGE_SIZE as usize + x0 as usize) * bpp;
                        px.extend_from_slice(&p.pixels[at..at + w * bpp]);
                    }
                    ([x0, y0, x1 - x0, y1 - y0], px)
                }
                _ => ([0; 4], Vec::new()),
            };
            out.push(PageInfo {
                id: p.id,
                format: p.format,
                width: PAGE_SIZE,
                height: PAGE_SIZE,
                whole: (!p.fresh && dirty[2] > 0).then(|| std::sync::Arc::from(p.pixels.as_slice())),
                dirty,
                pixels,
                fresh: p.fresh,
            });
            p.fresh = false;
            p.dirty = None;
        }
        (out, std::mem::take(&mut self.dropped))
    }

    /// A live page's texels, whole (a frame the renderer never took merged into the next sends it whole).
    #[must_use]
    pub fn page_pixels(&self, id: u32) -> Option<&[u8]> {
        self.pages.iter().find(|p| p.id == id).map(|p| p.pixels.as_slice())
    }

    /// The pages' memory, bytes (their CPU copies; the renderer's textures are as large again).
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.pages.iter().map(|p| p.pixels.len()).sum()
    }

    /// What it holds and has done.
    #[must_use]
    pub fn stats(&self) -> AtlasStats {
        AtlasStats {
            pages: self.pages.len(),
            glyphs: self.pages.iter().map(|p| p.glyphs).sum(),
            skipped: self.skipped,
            evictions: self.evictions,
        }
    }
}

/// A glyph's outline as skrifa draws it (pixels, y up), in zeno's path form.
#[derive(Debug, Default)]
struct Outline {
    points: Vec<Point>,
    verbs: Vec<Verb>,
}

impl Outline {
    fn clear(&mut self) {
        self.points.clear();
        self.verbs.clear();
    }

    /// Every contour's points moved out by `strength` px (FreeType's `FT_Outline_EmboldenXY`, swash's port of it): the
    /// stems thicken by about twice that, the glyph's box grows by it.
    fn embolden(&mut self, strength: f32) {
        let winding_out = signed_area(&self.points) > 0.0;
        let (mut start, mut at) = (0, 0);
        for verb in &self.verbs {
            let n = match verb {
                Verb::MoveTo => {
                    if at > start {
                        embolden_contour(&mut self.points[start..at], winding_out, strength);
                    }
                    start = at;
                    1
                }
                Verb::LineTo => 1,
                Verb::QuadTo => 2,
                Verb::CurveTo => 3,
                Verb::Close => 0,
            };
            at += n;
        }
        if at > start && at <= self.points.len() {
            embolden_contour(&mut self.points[start..at], winding_out, strength);
        }
    }
}

impl OutlinePen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.points.push(Point::new(x, y));
        self.verbs.push(Verb::MoveTo);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.points.push(Point::new(x, y));
        self.verbs.push(Verb::LineTo);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.points.extend([Point::new(cx0, cy0), Point::new(x, y)]);
        self.verbs.push(Verb::QuadTo);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.points.extend([Point::new(cx0, cy0), Point::new(cx1, cy1), Point::new(x, y)]);
        self.verbs.push(Verb::CurveTo);
    }

    fn close(&mut self) {
        self.verbs.push(Verb::Close);
    }
}

/// Twice the outline's signed area (its points as one polygon): its sign is the contours' winding.
fn signed_area(points: &[Point]) -> f32 {
    let Some(&last) = points.last() else { return 0.0 };
    let mut prev = last;
    let mut area = 0.0;
    for &p in points {
        area += (p.y - prev.y) * (p.x + prev.x);
        prev = p;
    }
    area
}

/// One closed contour emboldened (FreeType's algorithm): each run of points between two corners shifted along the
/// corner's bisector, held so a short edge is not crossed.
fn embolden_contour(points: &mut [Point], winding_out: bool, strength: f32) {
    let Some(last) = points.len().checked_sub(1) else { return };
    let next = |i: usize| if i < last { i + 1 } else { 0 };
    let (mut i, mut j, mut k) = (last, 0, usize::MAX);
    let (mut in_dir, mut in_len) = (Point::new(0.0, 0.0), 0.0f32);
    let (mut anchor, mut anchor_len) = (Point::new(0.0, 0.0), 0.0f32);
    while j != i && i != k {
        let (out, out_len) = if j == k {
            (anchor, anchor_len)
        } else {
            let d = Point::new(points[j].x - points[i].x, points[j].y - points[i].y);
            let len = d.x.hypot(d.y);
            if len == 0.0 {
                j = next(j);
                continue;
            }
            (Point::new(d.x / len, d.y / len), len)
        };
        if in_len == 0.0 {
            i = j;
        } else {
            if k == usize::MAX {
                k = i;
                anchor = in_dir;
                anchor_len = in_len;
            }
            let mut d = in_dir.x * out.x + in_dir.y * out.y;
            let shift = if d > -0.9396 {
                d += 1.0;
                let (mut sx, mut sy) = (in_dir.y + out.y, in_dir.x + out.x);
                if winding_out {
                    sy = -sy;
                } else {
                    sx = -sx;
                }
                let mut q = out.x * in_dir.y - out.y * in_dir.x;
                if !winding_out {
                    q = -q;
                }
                let l = in_len.min(out_len);
                let s = if strength * q <= l * d { strength / d } else { l / q };
                Point::new(sx * s, sy * s)
            } else {
                Point::new(0.0, 0.0)
            };
            while i != j {
                points[i].x += strength + shift.x;
                points[i].y += strength + shift.y;
                i = next(i);
            }
        }
        in_dir = out;
        in_len = out_len;
        j = next(j);
    }
}

/// FNV-1a over the coordinates' bits (0 for none).
fn hash_coords(coords: &[i16]) -> u64 {
    if coords.is_empty() {
        return 0;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for c in coords {
        for b in c.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h | 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn libertinus() -> parley::FontData {
        let bytes: &'static [u8] =
            include_bytes!("../../../../third_party/fonts/libertinus/LibertinusSans-Regular.ttf");
        parley::FontData::new(parley::fontique::Blob::new(std::sync::Arc::new(bytes)), 0)
    }

    #[test]
    fn a_glyph_is_rasterised_once_and_packed() {
        let f = libertinus();
        let mut a = Atlas::new();
        let g = a.glyph(&f, &[], false, 36, 32.0, 0.0).expect("a glyph");
        assert!(g.size[0] > 0.0 && g.size[1] > 0.0 && !g.colour);
        assert_eq!(a.stats().glyphs, 1);
        let again = a.glyph(&f, &[], false, 36, 32.0, 0.1).unwrap();
        assert_eq!(g, again);
        assert_eq!(a.stats().glyphs, 1, "the same bucket");
        let other = a.glyph(&f, &[], false, 36, 32.0, 0.6).unwrap();
        assert_ne!(g.uv, other.uv, "another sub-pixel bucket, another glyph");
        assert_eq!(a.stats().glyphs, 2);
        assert_eq!(a.bytes(), (PAGE_SIZE * PAGE_SIZE) as usize);
    }

    #[test]
    fn take_copies_the_whole_fresh_page_then_only_the_dirty_rect() {
        let f = libertinus();
        let mut a = Atlas::new();
        a.glyph(&f, &[], false, 36, 20.0, 0.0).unwrap();
        let (pages, dropped) = a.take();
        assert!(dropped.is_empty());
        assert_eq!(pages.len(), 1);
        assert!(pages[0].fresh);
        assert_eq!(pages[0].dirty, [0, 0, PAGE_SIZE, PAGE_SIZE]);
        assert_eq!(pages[0].pixels.len(), (PAGE_SIZE * PAGE_SIZE) as usize);
        let (pages, _) = a.take();
        assert_eq!(pages[0].dirty, [0; 4], "nothing changed");
        assert!(pages[0].pixels.is_empty() && !pages[0].fresh);
        let g1 = a.glyph(&f, &[], false, 37, 20.0, 0.0).unwrap();
        let g2 = a.glyph(&f, &[], false, 38, 20.0, 0.0).unwrap();
        let (pages, _) = a.take();
        let d = pages[0].dirty;
        assert!(d[2] > 0 && d[3] > 0);
        assert_eq!(pages[0].pixels.len(), (d[2] * d[3]) as usize, "exactly the dirty rect's texels");
        // (the rect bounds both glyphs, which are on it)
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        for g in [g1, g2] {
            let x = (g.uv[0] * PAGE_SIZE as f32).round() as u32;
            assert!(x >= d[0] && x + g.size[0] as u32 <= d[0] + d[2]);
        }
    }

    #[test]
    fn a_full_page_is_evicted_under_a_new_id_but_not_in_the_frame_it_is_used() {
        let f = libertinus();
        let mut a = Atlas::with_pages(1, 1);
        let first = a.glyph(&f, &[], false, 36, 300.0, 0.0).unwrap();
        // (glyphs of 300 px: a few fill the page)
        let mut n = 37;
        while a.stats().skipped == 0 && n < 200 {
            a.glyph(&f, &[], false, n, 300.0, 0.0);
            n += 1;
        }
        assert!(a.stats().skipped > 0, "the page fills, and this frame uses it: skipped");
        assert_eq!(a.stats().evictions, 0);
        a.begin_frame();
        let g = a.glyph(&f, &[], false, n - 1, 300.0, 0.0).expect("the next frame evicts the page");
        assert_ne!(g.page, first.page, "a new id");
        let (pages, dropped) = a.take();
        assert_eq!(dropped, vec![first.page]);
        assert_eq!(pages.len(), 1);
        assert!(pages[0].fresh);
        assert_eq!(a.stats().evictions, 1);
    }

    #[test]
    fn a_space_has_no_pixels_and_no_place() {
        let f = libertinus();
        let mut a = Atlas::new();
        // (glyph 3 is the space in most fonts; whichever it is, an empty glyph gives None and takes no page)
        let mut empties = 0;
        for g in 0..8 {
            if a.glyph(&f, &[], false, g, 20.0, 0.0).is_none() {
                empties += 1;
            }
        }
        assert!(empties > 0);
        assert!(a.glyph(&f, &[], false, 36, f32::NAN, 0.0).is_none());
    }
}
