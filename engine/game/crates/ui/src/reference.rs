//! The reference renderer: the draw list drawn on the CPU, pixel by pixel, with the same formulas as the Vulkan
//! renderer's shaders (`gpu/vk/shaders/ui_quad.frag`, `ui_mesh.frag`; the contract
//! `docs/dev/reference/ui-draw-list.md`). It is the contract's executable spec: the snapshot tests draw with it, and
//! `mod test`'s `game.ui.snapshot()` gives its picture. A second renderer that matches it matches the game's.
//!
//! It keeps the textures as a GPU renderer must ([`Textures::take`]: each frame's dirty rects, fresh pages and
//! images, drops), blends premultiplied linear colour over the target in linear light (an sRGB target's view), and
//! gives the picture as sRGB-encoded RGBA8.

use std::collections::HashMap;

use crate::draw::{Frame, PAGE_BIT, Quad, Vertex, batch, format, quad};
use crate::style::srgb_to_linear;

#[derive(Debug, Clone)]
struct Tex {
    width: u32,
    height: u32,
    /// Linear RGBA, straight alpha (an R8 page: its coverage in every channel).
    texels: Vec<[f32; 4]>,
}

/// The pages and images as the frames uploaded them.
#[derive(Debug, Default)]
pub struct Textures {
    pages: HashMap<u32, (u32, Tex)>,
    images: HashMap<u32, Tex>,
}

impl Textures {
    /// What `f` changed of the textures applied, as a renderer does when it takes a frame.
    pub fn take(&mut self, f: &Frame) {
        for id in &f.dropped_pages {
            self.pages.remove(id);
        }
        for id in &f.dropped_images {
            self.images.remove(id);
        }
        for p in &f.pages {
            let bpp = if p.format == format::RGBA8 { 4 } else { 1 };
            let n = usize::try_from(u64::from(p.width) * u64::from(p.height)).unwrap_or(0);
            let e = self
                .pages
                .entry(p.id)
                .or_insert_with(|| (p.format, Tex { width: p.width, height: p.height, texels: vec![[0.0; 4]; n] }));
            if p.fresh {
                *e = (p.format, Tex { width: p.width, height: p.height, texels: vec![[0.0; 4]; n] });
            }
            let [x, y, w, h] = p.dirty;
            if w == 0 {
                continue;
            }
            for row in 0..h {
                for col in 0..w {
                    let src =
                        usize::try_from((u64::from(row) * u64::from(w) + u64::from(col)) * bpp).unwrap_or(usize::MAX);
                    let Some(px) = p.pixels.get(src..src.saturating_add(usize::try_from(bpp).unwrap_or(1))) else {
                        continue;
                    };
                    let at = usize::try_from(u64::from(y + row) * u64::from(p.width) + u64::from(x + col))
                        .unwrap_or(usize::MAX);
                    let Some(t) = e.1.texels.get_mut(at) else { continue };
                    *t = if bpp == 4 {
                        [srgb_to_linear(px[0]), srgb_to_linear(px[1]), srgb_to_linear(px[2]), f32::from(px[3]) / 255.0]
                    } else {
                        let c = f32::from(px[0]) / 255.0;
                        [c; 4]
                    };
                }
            }
        }
        for i in &f.images {
            if let Some(rgba) = &i.fresh {
                let texels = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| {
                        [srgb_to_linear(p[0]), srgb_to_linear(p[1]), srgb_to_linear(p[2]), f32::from(p[3]) / 255.0]
                    })
                    .collect();
                self.images.insert(i.id, Tex { width: i.width, height: i.height, texels });
            }
        }
    }

    fn get(&self, code: u32) -> Option<(&Tex, bool)> {
        if code == 0 {
            None
        } else if code & PAGE_BIT != 0 {
            self.pages.get(&(code & !PAGE_BIT)).map(|(f, t)| (t, *f == format::R8))
        } else {
            self.images.get(&code).map(|t| (t, false))
        }
    }
}

/// `ui_quad.frag`'s `sd_round_rect`.
#[must_use]
pub fn sd_round_rect(p: [f32; 2], r: [f32; 4], radii: [f32; 4]) -> f32 {
    let c = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    let h = [((r[2] - r[0]) * 0.5).max(0.0), ((r[3] - r[1]) * 0.5).max(0.0)];
    let d = [p[0] - c[0], p[1] - c[1]];
    let k = if d[0] < 0.0 {
        if d[1] < 0.0 { radii[0] } else { radii[3] }
    } else if d[1] < 0.0 {
        radii[1]
    } else {
        radii[2]
    };
    let k = k.clamp(0.0, h[0].min(h[1]));
    let q = [d[0].abs() - h[0] + k, d[1].abs() - h[1] + k];
    q[0].max(q[1]).min(0.0) + (q[0].max(0.0).powi(2) + q[1].max(0.0).powi(2)).sqrt() - k
}

/// `coverage`.
#[must_use]
pub fn coverage(sd: f32) -> f32 {
    (0.5 - sd).clamp(0.0, 1.0)
}

fn erf(x: f32) -> f32 {
    let s = x.signum();
    let a = x.abs();
    let mut y = 1.0 + (0.278_393 + (0.230_389 + 0.078_108 * (a * a)) * a) * a;
    y *= y;
    s - s / (y * y)
}

fn gaussian(x: f32, sigma: f32) -> f32 {
    (-(x * x) / (2.0 * sigma * sigma)).exp() / (2.506_628_3 * sigma)
}

fn shadow_x(x: f32, y: f32, sigma: f32, corner: f32, half: [f32; 2]) -> f32 {
    let delta = (half[1] - corner - y.abs()).min(0.0);
    let curved = half[0] - corner + (corner * corner - delta * delta).max(0.0).sqrt();
    let k = std::f32::consts::FRAC_1_SQRT_2 / sigma;
    let lo = 0.5 + 0.5 * erf((x - curved) * k);
    let hi = 0.5 + 0.5 * erf((x + curved) * k);
    hi - lo
}

/// `shadow`: the rounded rect `r` blurred by a Gaussian of `sigma`, at `p`.
#[must_use]
pub fn shadow(r: [f32; 4], p: [f32; 2], sigma: f32, corner: f32) -> f32 {
    let center = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    let half = [((r[2] - r[0]) * 0.5).max(0.0), ((r[3] - r[1]) * 0.5).max(0.0)];
    let p = [p[0] - center[0], p[1] - center[1]];
    let corner = corner.min(half[0].min(half[1]));
    let (low, high) = (p[1] - half[1], p[1] + half[1]);
    let start = (-3.0 * sigma).clamp(low, high);
    let end = (3.0 * sigma).clamp(low, high);
    let step = (end - start) / 4.0;
    let mut y = start + step * 0.5;
    let mut v = 0.0;
    for _ in 0..4 {
        v += shadow_x(p[0], p[1] - y, sigma, corner, half) * gaussian(y, sigma) * step;
        y += step;
    }
    v
}

fn sample(t: &Tex, uv: [f32; 2]) -> [f32; 4] {
    // (nearest: the snapshots' masks are drawn at their own size, so nearest and linear agree at texel centres)
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let x = ((uv[0] * t.width as f32).floor().max(0.0) as u32).min(t.width.saturating_sub(1));
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let y = ((uv[1] * t.height as f32).floor().max(0.0) as u32).min(t.height.saturating_sub(1));
    let at = usize::try_from(u64::from(y) * u64::from(t.width) + u64::from(x)).unwrap_or(usize::MAX);
    t.texels.get(at).copied().unwrap_or([0.0; 4])
}

fn mul(c: [f32; 4], k: f32) -> [f32; 4] {
    [c[0] * k, c[1] * k, c[2] * k, c[3] * k]
}

fn srgb_encode(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

fn srgb_decode(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Interleaved gradient noise (Jimenez, 2014) at the pixel of `p`: -0.5 to 0.5.
#[must_use]
pub fn dither(p: [f32; 2]) -> f32 {
    let d = p[0].floor() * 0.067_110_56 + p[1].floor() * 0.005_837_15;
    (52.982_918 * d.fract()).fract() - 0.5
}

/// A GRADIENT quad's premultiplied colour at pixel centre `p`: its two colours mixed in sRGB encoding by
/// `(1 - t^2)^2`, `t` the distance from the centre in radii, with half an 8-bit step of dither either way.
#[must_use]
pub fn gradient(q: &Quad, p: [f32; 2]) -> [f32; 4] {
    let d = [(p[0] - q.uv[0]) / q.uv[2].max(1e-3), (p[1] - q.uv[1]) / q.uv[3].max(1e-3)];
    let u = (1.0 - (d[0] * d[0] + d[1] * d[1])).max(0.0);
    let w = u * u;
    // (sRGB-encoded, still premultiplied)
    let encoded = |c: [f32; 4]| {
        let s = |v: f32| if c[3] > 0.0 { srgb_encode(v / c[3]) * c[3] } else { 0.0 };
        [s(c[0]), s(c[1]), s(c[2]), c[3]]
    };
    let (outer, centre) = (encoded(q.color), encoded(q.border_color));
    let m: [f32; 4] = std::array::from_fn(|i| outer[i] + (centre[i] - outer[i]) * w);
    if m[3] <= 0.0 {
        return [0.0; 4];
    }
    let n = dither(p) / 255.0;
    let c = |v: f32| srgb_decode(v / m[3] + n) * m[3];
    [c(m[0]), c(m[1]), c(m[2]), m[3]]
}

/// The quad's premultiplied colour at pixel centre `p` (`main` of `ui_quad.frag`), before its clip.
fn quad_color(q: &Quad, p: [f32; 2], tex: Option<(&Tex, bool)>) -> [f32; 4] {
    let t = || {
        [
            ((p[0] - q.rect[0]) / (q.rect[2] - q.rect[0]).max(1e-6)).clamp(0.0, 1.0),
            ((p[1] - q.rect[1]) / (q.rect[3] - q.rect[1]).max(1e-6)).clamp(0.0, 1.0),
        ]
    };
    let uv = |t: [f32; 2]| [q.uv[0] + (q.uv[2] - q.uv[0]) * t[0], q.uv[1] + (q.uv[3] - q.uv[1]) * t[1]];
    match q.kind {
        quad::SHADOW => {
            let d = [p[0] - (q.rect[0] + q.rect[2]) * 0.5, p[1] - (q.rect[1] + q.rect[3]) * 0.5];
            let corner = if d[0] < 0.0 {
                if d[1] < 0.0 { q.radii[0] } else { q.radii[3] }
            } else if d[1] < 0.0 {
                q.radii[1]
            } else {
                q.radii[2]
            };
            let a = if q.blur > 0.25 {
                // (cut out under its box, a pixel in from its edge)
                let hole = q.uv;
                let under = if hole[2] > hole[0] && hole[3] > hole[1] {
                    coverage(sd_round_rect(p, hole, q.radii) + 1.0)
                } else {
                    0.0
                };
                shadow(q.rect, p, q.blur, corner) * (1.0 - under)
            } else {
                coverage(sd_round_rect(p, q.rect, q.radii))
            };
            mul(q.color, a)
        }
        quad::GRADIENT => mul(gradient(q, p), coverage(sd_round_rect(p, q.rect, q.radii))),
        quad::MASK => {
            let s = tex.map_or([1.0; 4], |(t2, _)| sample(t2, uv(t())));
            mul(q.color, s[0])
        }
        quad::IMAGE => {
            let s = tex.map_or([1.0; 4], |(t2, r8)| {
                let s = sample(t2, uv(t()));
                if r8 { [1.0, 1.0, 1.0, s[0]] } else { s }
            });
            let pm = [s[0] * s[3], s[1] * s[3], s[2] * s[3], s[3]];
            let k = coverage(sd_round_rect(p, q.rect, q.radii));
            [pm[0] * q.color[0] * k, pm[1] * q.color[1] * k, pm[2] * q.color[2] * k, pm[3] * q.color[3] * k]
        }
        _ => {
            let outer = coverage(sd_round_rect(p, q.rect, q.radii));
            let inner = if q.border.iter().any(|w| *w > 0.0) {
                coverage(sd_round_rect(
                    p,
                    crate::draw::inset(q.rect, q.border),
                    crate::draw::inner_radii(q.radii, q.border),
                ))
            } else {
                outer
            };
            let band = (outer - inner).max(0.0);
            let f = mul(q.color, inner);
            let b = mul(q.border_color, band);
            [f[0] + b[0], f[1] + b[1], f[2] + b[2], f[3] + b[3]]
        }
    }
}

/// A picture of the target: linear premultiplied RGBA a pixel.
#[derive(Debug, Clone)]
pub struct Picture {
    /// Pixels across.
    pub width: u32,
    /// Down.
    pub height: u32,
    /// Linear, premultiplied.
    pub px: Vec<[f32; 4]>,
}

impl Picture {
    /// A transparent picture.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        let n = usize::try_from(u64::from(width) * u64::from(height)).unwrap_or(0);
        Self { width, height, px: vec![[0.0; 4]; n] }
    }

    fn over(&mut self, x: u32, y: u32, c: [f32; 4]) {
        let at = usize::try_from(u64::from(y) * u64::from(self.width) + u64::from(x)).unwrap_or(usize::MAX);
        if let Some(d) = self.px.get_mut(at) {
            let k = 1.0 - c[3];
            *d = [c[0] + d[0] * k, c[1] + d[1] * k, c[2] + d[2] * k, c[3] + d[3] * k];
        }
    }

    /// A pixel, linear premultiplied.
    #[must_use]
    pub fn at(&self, x: u32, y: u32) -> [f32; 4] {
        let at = usize::try_from(u64::from(y) * u64::from(self.width) + u64::from(x)).unwrap_or(usize::MAX);
        self.px.get(at).copied().unwrap_or([0.0; 4])
    }

    /// The picture as sRGB-encoded RGBA8, straight alpha.
    #[must_use]
    pub fn rgba8(&self) -> Vec<u8> {
        let enc = |c: f32| {
            let c = c.clamp(0.0, 1.0);
            let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let b = (s * 255.0 + 0.5) as u8;
            b
        };
        let mut out = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px {
            let a = p[3];
            let s = |c: f32| if a > 0.0 { enc(c / a) } else { 0 };
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let ab = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out.extend_from_slice(&[s(p[0]), s(p[1]), s(p[2]), ab]);
        }
        out
    }

    /// The picture as a PNG file's bytes.
    #[must_use]
    pub fn png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, self.width, self.height);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            if let Ok(mut w) = e.write_header() {
                let _ = w.write_image_data(&self.rgba8());
            }
        }
        out
    }
}

fn clip_cover(f: &Frame, i: u32, p: [f32; 2]) -> f32 {
    if i == 0 {
        return 1.0;
    }
    let Some(c) = f.list.clips.get(i as usize) else { return 1.0 };
    if p[0] < c.rect[0] || p[1] < c.rect[1] || p[0] >= c.rect[2] || p[1] >= c.rect[3] {
        return 0.0;
    }
    if c.radii == [0.0; 4] {
        return 1.0;
    }
    coverage(sd_round_rect(p, c.round, c.radii))
}

fn bounds(lo: [f32; 2], hi: [f32; 2], pic: &Picture) -> Option<(u32, u32, u32, u32)> {
    #[allow(clippy::cast_precision_loss)]
    let (w, h) = (pic.width as f32, pic.height as f32);
    let x0 = lo[0].floor().clamp(0.0, w);
    let y0 = lo[1].floor().clamp(0.0, h);
    let x1 = hi[0].ceil().clamp(0.0, w);
    let y1 = hi[1].ceil().clamp(0.0, h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some((x0 as u32, y0 as u32, x1 as u32, y1 as u32))
}

fn triangle(pic: &mut Picture, f: &Frame, v: [Vertex; 3], clip: u32) {
    let [a, b, c] = v;
    let area = (b.pos[0] - a.pos[0]) * (c.pos[1] - a.pos[1]) - (b.pos[1] - a.pos[1]) * (c.pos[0] - a.pos[0]);
    if area.abs() < 1e-12 {
        return;
    }
    let lo = [a.pos[0].min(b.pos[0]).min(c.pos[0]), a.pos[1].min(b.pos[1]).min(c.pos[1])];
    let hi = [a.pos[0].max(b.pos[0]).max(c.pos[0]), a.pos[1].max(b.pos[1]).max(c.pos[1])];
    let Some((x0, y0, x1, y1)) = bounds(lo, hi, pic) else { return };
    for y in y0..y1 {
        for x in x0..x1 {
            #[allow(clippy::cast_precision_loss)]
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            let w0 = ((b.pos[0] - p[0]) * (c.pos[1] - p[1]) - (b.pos[1] - p[1]) * (c.pos[0] - p[0])) / area;
            let w1 = ((c.pos[0] - p[0]) * (a.pos[1] - p[1]) - (c.pos[1] - p[1]) * (a.pos[0] - p[0])) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let k = clip_cover(f, clip, p);
            let col: [f32; 4] = std::array::from_fn(|i| (a.color[i] * w0 + b.color[i] * w1 + c.color[i] * w2) * k);
            pic.over(x, y, col);
        }
    }
}

/// `f` drawn over `pic` with the textures `t` holds (apply `f`'s with [`Textures::take`] first).
pub fn draw(f: &Frame, t: &Textures, pic: &mut Picture) {
    for b in &f.list.batches {
        let first = b.first as usize;
        let n = b.count as usize;
        if b.kind == batch::QUADS {
            let tex = t.get(b.texture);
            for q in f.list.quads.iter().skip(first).take(n) {
                let grow = match q.kind {
                    quad::SHADOW => 3.0 * q.blur.max(0.0) + 1.0,
                    quad::MASK => 0.0,
                    _ => 1.0,
                };
                let Some((x0, y0, x1, y1)) =
                    bounds([q.rect[0] - grow, q.rect[1] - grow], [q.rect[2] + grow, q.rect[3] + grow], pic)
                else {
                    continue;
                };
                for y in y0..y1 {
                    for x in x0..x1 {
                        #[allow(clippy::cast_precision_loss)]
                        let p = [x as f32 + 0.5, y as f32 + 0.5];
                        let c = mul(quad_color(q, p, tex), clip_cover(f, q.clip, p));
                        if c[3] > 0.0 || c[0] > 0.0 || c[1] > 0.0 || c[2] > 0.0 {
                            pic.over(x, y, c);
                        }
                    }
                }
            }
        } else {
            let idx: Vec<u32> = f.list.indices.iter().skip(first).take(n).copied().collect();
            for tri in idx.as_chunks::<3>().0 {
                let v = |i: u32| f.list.vertices.get(i as usize).copied().unwrap_or_default();
                triangle(pic, f, [v(tri[0]), v(tri[1]), v(tri[2])], b.clip);
            }
        }
    }
}

/// One frame drawn alone on a transparent picture of its size.
#[must_use]
pub fn render(f: &Frame, t: &Textures) -> Picture {
    let mut pic = Picture::new(f.width, f.height);
    draw(f, t, &mut pic);
    pic
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::{DrawList, Texture};
    use crate::style::rgba8;

    #[test]
    fn a_wide_faint_gradient_is_dithered_so_it_shows_no_bands() {
        // (the start-up screen's glow: 33 8-bit steps of blue over 960 px)
        let q = Quad {
            rect: [0.0, 0.0, 1920.0, 2.0],
            uv: [0.0, 1.0, 960.0, 960.0],
            color: rgba8(8, 9, 12, 255),
            border_color: rgba8(21, 28, 45, 255),
            kind: quad::GRADIENT,
            ..Quad::default()
        };
        let stored = |x: f32| {
            let c = gradient(&q, [x + 0.5, 0.5]);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "0 to 255")]
            let b = (srgb_encode(c[2]) * 255.0).round() as u8;
            b
        };
        let row: Vec<u8> = (0..960u16).map(|x| stored(f32::from(x))).collect();
        assert!(row[0].abs_diff(45) <= 1 && row[959].abs_diff(12) <= 1, "its centre and its edge: {row:?}");
        // (undithered, each of the 33 steps would be one hard edge; dithered, the two sides of each mix over a width)
        let changes = row.windows(2).filter(|w| w[0] != w[1]).count();
        assert!(changes > 200, "{changes} changes: bands");
        // (the dither moves a pixel by one step at most: no speckle)
        for (i, w) in row.windows(2).enumerate() {
            assert!(w[0].abs_diff(w[1]) <= 2, "a jump at {i}: {w:?}");
        }
    }

    #[test]
    fn each_side_of_a_border_has_its_own_width() {
        let q = Quad {
            rect: [0.0, 0.0, 40.0, 20.0],
            color: [0.0, 0.0, 1.0, 1.0],
            border_color: [1.0, 0.0, 0.0, 1.0],
            border: [6.0, 0.0, 2.0, 0.0],
            ..Quad::default()
        };
        // (left 6 px of border, right 2, none top and bottom)
        assert_eq!(quad_color(&q, [3.5, 10.5], None), [1.0, 0.0, 0.0, 1.0], "inside the left band");
        assert_eq!(quad_color(&q, [8.5, 10.5], None), [0.0, 0.0, 1.0, 1.0], "past it: the fill");
        assert_eq!(quad_color(&q, [38.5, 10.5], None), [1.0, 0.0, 0.0, 1.0], "the right band");
        assert_eq!(quad_color(&q, [36.5, 10.5], None), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(quad_color(&q, [20.5, 0.5], None), [0.0, 0.0, 1.0, 1.0], "no top band");
        assert_eq!(crate::draw::inner_radii([8.0; 4], q.border), [2.0, 6.0, 6.0, 2.0]);
    }

    #[test]
    fn a_red_rounded_rect_is_red_inside_clear_outside_and_soft_at_its_corner() {
        let mut l = DrawList::new();
        l.quad(
            Quad { rect: [10.0, 10.0, 50.0, 30.0], color: rgba8(255, 0, 0, 255), radii: [8.0; 4], ..Quad::default() },
            Texture::None,
        );
        let mut f = Frame { width: 64, height: 40, ..Frame::default() };
        f.push_list(&l);
        let pic = render(&f, &Textures::default());
        assert!((pic.at(30, 20)[0] - 1.0).abs() < 1e-4);
        assert_eq!(pic.at(2, 2), [0.0; 4]);
        let corner = pic.at(10, 10)[3];
        assert!(corner < 0.2, "the corner's outside is cut: {corner}");
        let png = pic.png();
        assert_eq!(&png[1..4], b"PNG");
    }

    #[test]
    fn a_shadow_fades_out_past_its_box() {
        let r = [0.0, 0.0, 100.0, 100.0];
        assert!(shadow(r, [50.0, 50.0], 8.0, 0.0) > 0.99);
        assert!((shadow(r, [100.0, 50.0], 8.0, 0.0) - 0.5).abs() < 0.02);
        assert!(shadow(r, [130.0, 50.0], 8.0, 0.0) < 0.01);
    }

    #[test]
    fn a_clip_cuts_and_a_mesh_is_drawn() {
        let mut l = DrawList::new();
        let c = l.clip(0, [0.0, 0.0, 16.0, 32.0], [0.0; 4]);
        let red = rgba8(255, 0, 0, 255);
        let v = [
            Vertex { pos: [0.0, 0.0], color: red },
            Vertex { pos: [32.0, 0.0], color: red },
            Vertex { pos: [0.0, 32.0], color: red },
        ];
        l.mesh(&v, &[0, 1, 2], c);
        let mut f = Frame { width: 32, height: 32, ..Frame::default() };
        f.push_list(&l);
        let pic = render(&f, &Textures::default());
        assert!(pic.at(4, 4)[3] > 0.99);
        assert_eq!(pic.at(20, 2)[3], 0.0, "cut by the clip");
    }
}
