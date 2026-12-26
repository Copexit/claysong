//! The built-in icons (`Icon`'s `name`): the old renderer UI's 30 shapes, ported, then four chevrons and power, in the same 24 x 24 box (y down)
//! and the same order as the old channel's names (its `ICON_NAMES`, now gone). Each is a few filled
//! polygons, lines and circles in one colour, drawn through [`crate::canvas`]'s fills and strokes with their fringes.

use std::f32::consts::{PI, TAU};

use crate::canvas::{Mesh, circle_points, fill_polygon, stroke_polyline};
use crate::draw::DrawList;

/// The icons' names, by their number.
pub const NAMES: [&str; 35] = [
    "heart",
    "heart-empty",
    "rupee",
    "arrow-up",
    "arrow-down",
    "arrow-left",
    "arrow-right",
    "check",
    "cross",
    "plus",
    "minus",
    "gear",
    "star",
    "map-pin",
    "info",
    "warning",
    "clock",
    "eye",
    "lock",
    "bell",
    "home",
    "search",
    "person",
    "flag",
    "sword",
    "shield",
    "key",
    "dot",
    "circle",
    "square",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "chevron-down",
    "power",
];

/// The side of the box the shapes are in.
const BOX: f32 = 24.0;

/// An icon's number by its name.
#[must_use]
pub fn icon(name: &str) -> Option<usize> {
    NAMES.iter().position(|n| *n == name)
}

/// Shapes in the icon's box, made into a mesh at the target's place and size.
struct Sink<'a> {
    x: f32,
    y: f32,
    k: f32,
    color: [f32; 4],
    mesh: &'a mut Mesh,
}

impl Sink<'_> {
    fn at(&self, p: &[f32]) -> Vec<[f32; 2]> {
        p.as_chunks::<2>().0.iter().map(|[x, y]| [self.x + x * self.k, self.y + y * self.k]).collect()
    }
    fn fill(&mut self, p: &[f32]) {
        let pts = self.at(p);
        fill_polygon(&pts, self.color, self.mesh);
    }
    fn stroke(&mut self, p: &[f32], closed: bool, w: f32) {
        let pts = self.at(p);
        stroke_polyline(&pts, closed, w * self.k, self.color, self.mesh);
    }
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, w: f32) {
        self.stroke(&[x0, y0, x1, y1], false, w);
    }
    fn disc(&mut self, cx: f32, cy: f32, r: f32) {
        let pts = circle_points([self.x + cx * self.k, self.y + cy * self.k], r * self.k);
        fill_polygon(&pts, self.color, self.mesh);
    }
    fn ring(&mut self, cx: f32, cy: f32, r: f32, w: f32) {
        let pts = circle_points([self.x + cx * self.k, self.y + cy * self.k], r * self.k);
        stroke_polyline(&pts, true, w * self.k, self.color, self.mesh);
    }
}

/// An arc's points around (`cx`, `cy`) from `a0` to `a1` (radians, 0 at +x, y down), `n` segments, onto `p`.
#[allow(clippy::cast_precision_loss)]
fn arc(p: &mut Vec<f32>, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, n: usize) {
    for i in 0..=n {
        let a = a0 + (a1 - a0) * i as f32 / n as f32;
        p.push(cx + r * a.cos());
        p.push(cy + r * a.sin());
    }
}

/// The heart's outline: the classic parametric heart, 48 points, fitted to the box.
#[allow(clippy::cast_precision_loss)]
fn heart() -> Vec<f32> {
    let mut p = Vec::with_capacity(96);
    for i in 0..48 {
        let t = TAU * i as f32 / 48.0;
        let st = t.sin();
        let x = 16.0 * st * st * st;
        let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
        p.push(12.0 + x * 0.6);
        p.push(11.5 - (y + 2.5) * 0.6);
    }
    p
}

/// A star of `points` points: outer radius `ro`, inner `ri`, its first point up.
#[allow(clippy::cast_precision_loss)]
fn star(cx: f32, cy: f32, ro: f32, ri: f32, points: usize) -> Vec<f32> {
    let mut p = Vec::new();
    for i in 0..points * 2 {
        let a = -PI / 2.0 + PI * i as f32 / points as f32;
        let r = if i % 2 == 1 { ri } else { ro };
        p.push(cx + r * a.cos());
        p.push(cy + r * a.sin());
    }
    p
}

/// An arrow pointing along (`dx`, `dy`), one of the axes.
fn arrow(s: &mut Sink<'_>, dx: f32, dy: f32) {
    let w = 2.5;
    s.line(12.0 - 7.0 * dx, 12.0 - 7.0 * dy, 12.0 + 7.0 * dx, 12.0 + 7.0 * dy, w);
    let (hx, hy) = (12.0 + 7.0 * dx, 12.0 + 7.0 * dy);
    s.stroke(
        &[
            hx - 6.0 * dx - 6.0 * dy,
            hy - 6.0 * dy - 6.0 * dx,
            hx,
            hy,
            hx - 6.0 * dx + 6.0 * dy,
            hy - 6.0 * dy + 6.0 * dx,
        ],
        false,
        w,
    );
}

/// Icon `index`'s shapes into `s`; false for a number that is no icon.
#[allow(clippy::too_many_lines)]
fn shapes(index: usize, s: &mut Sink<'_>) -> bool {
    match index {
        0 => s.fill(&heart()),
        1 => s.stroke(&heart(), true, 2.0),
        2 => {
            s.stroke(&[12.0, 2.0, 18.5, 7.0, 18.5, 17.0, 12.0, 22.0, 5.5, 17.0, 5.5, 7.0], true, 2.0);
            s.fill(&[12.0, 6.0, 15.0, 9.0, 15.0, 15.0, 12.0, 18.0, 9.0, 15.0, 9.0, 9.0]);
        }
        3 => arrow(s, 0.0, -1.0),
        4 => arrow(s, 0.0, 1.0),
        5 => arrow(s, -1.0, 0.0),
        6 => arrow(s, 1.0, 0.0),
        7 => s.stroke(&[4.5, 12.5, 9.5, 17.5, 19.5, 6.5], false, 3.0),
        8 => {
            s.line(6.0, 6.0, 18.0, 18.0, 3.0);
            s.line(18.0, 6.0, 6.0, 18.0, 3.0);
        }
        9 => {
            s.line(12.0, 5.0, 12.0, 19.0, 3.0);
            s.line(5.0, 12.0, 19.0, 12.0, 3.0);
        }
        10 => s.line(5.0, 12.0, 19.0, 12.0, 3.0),
        11 => {
            let mut p = Vec::new();
            let step = TAU / 8.0;
            for t in 0..8u8 {
                let a = TAU * f32::from(t) / 8.0;
                arc(&mut p, 12.0, 12.0, 7.2, a - step * 0.5, a - step * 0.22, 2);
                arc(&mut p, 12.0, 12.0, 10.0, a - step * 0.16, a + step * 0.16, 1);
                arc(&mut p, 12.0, 12.0, 7.2, a + step * 0.22, a + step * 0.5, 2);
            }
            s.stroke(&p, true, 2.0);
            s.ring(12.0, 12.0, 3.0, 2.0);
        }
        12 => s.fill(&star(12.0, 12.8, 10.5, 4.4, 5)),
        13 => {
            let mut p = Vec::new();
            arc(&mut p, 12.0, 9.0, 7.0, PI * 0.78, PI * 2.22, 20);
            p.extend_from_slice(&[12.0, 22.5]);
            s.stroke(&p, true, 2.0);
            s.disc(12.0, 9.0, 2.6);
        }
        14 => {
            s.ring(12.0, 12.0, 9.5, 2.0);
            s.disc(12.0, 7.5, 1.5);
            s.line(12.0, 11.0, 12.0, 17.0, 2.4);
        }
        15 => {
            s.stroke(&[12.0, 3.0, 22.0, 20.5, 2.0, 20.5], true, 2.0);
            s.line(12.0, 9.0, 12.0, 14.5, 2.4);
            s.disc(12.0, 17.4, 1.3);
        }
        16 => {
            s.ring(12.0, 12.0, 9.5, 2.0);
            s.stroke(&[12.0, 6.5, 12.0, 12.0, 16.0, 14.5], false, 2.0);
        }
        17 => {
            let mut p = Vec::new();
            arc(&mut p, 12.0, 20.9, 14.0, PI * 1.22, PI * 1.78, 12);
            arc(&mut p, 12.0, 3.1, 14.0, PI * 0.22, PI * 0.78, 12);
            s.stroke(&p, true, 2.0);
            s.disc(12.0, 12.0, 3.2);
        }
        18 => {
            s.fill(&[5.0, 11.0, 19.0, 11.0, 19.0, 21.5, 5.0, 21.5]);
            let mut p = vec![7.5, 11.0];
            arc(&mut p, 12.0, 8.0, 4.5, PI, TAU, 10);
            p.extend_from_slice(&[16.5, 11.0]);
            s.stroke(&p, false, 2.5);
        }
        19 => {
            let mut p = Vec::new();
            arc(&mut p, 12.0, 10.0, 6.0, PI, TAU, 10);
            p.extend_from_slice(&[18.0, 15.0, 20.5, 18.0, 3.5, 18.0, 6.0, 15.0]);
            s.fill(&p);
            s.disc(12.0, 20.5, 1.9);
            s.line(12.0, 2.5, 12.0, 4.5, 2.0);
        }
        20 => s.fill(&[
            12.0, 3.0, 21.5, 11.5, 19.0, 11.5, 19.0, 21.0, 14.5, 21.0, 14.5, 15.0, 9.5, 15.0, 9.5, 21.0, 5.0, 21.0,
            5.0, 11.5, 2.5, 11.5,
        ]),
        21 => {
            s.ring(10.0, 10.0, 6.5, 2.5);
            s.line(14.8, 14.8, 21.0, 21.0, 3.0);
        }
        22 => {
            s.disc(12.0, 7.5, 4.2);
            let mut p = Vec::new();
            arc(&mut p, 12.0, 21.5, 8.0, PI, TAU, 14);
            s.fill(&p);
        }
        23 => {
            s.line(5.0, 2.5, 5.0, 21.5, 2.0);
            s.fill(&[5.0, 3.5, 19.5, 3.5, 16.0, 8.0, 19.5, 12.5, 5.0, 12.5]);
        }
        24 => {
            s.fill(&[12.0, 1.5, 14.2, 4.5, 14.2, 15.0, 9.8, 15.0, 9.8, 4.5]);
            s.line(6.5, 16.2, 17.5, 16.2, 2.5);
            s.line(12.0, 17.0, 12.0, 21.0, 2.5);
            s.disc(12.0, 22.0, 1.4);
        }
        25 => {
            let mut p = vec![12.0, 2.0, 20.0, 5.0];
            arc(&mut p, 12.0, 11.0, 8.0, 0.0, PI, 12);
            p.extend_from_slice(&[4.0, 5.0]);
            s.fill(&p);
        }
        26 => {
            s.ring(7.5, 12.0, 4.5, 2.5);
            s.line(12.0, 12.0, 21.5, 12.0, 2.5);
            s.line(17.0, 12.0, 17.0, 16.0, 2.2);
            s.line(20.5, 12.0, 20.5, 15.0, 2.2);
        }
        27 => s.disc(12.0, 12.0, 4.5),
        28 => s.ring(12.0, 12.0, 9.0, 2.0),
        29 => s.stroke(&[4.0, 4.0, 20.0, 4.0, 20.0, 20.0, 4.0, 20.0], true, 2.0),
        // (the chevrons: a Choice's arrows, a dropdown's mark, a connection's "more")
        30 => s.stroke(&[15.0, 5.0, 8.0, 12.0, 15.0, 19.0], false, 2.5),
        31 => s.stroke(&[9.0, 5.0, 16.0, 12.0, 9.0, 19.0], false, 2.5),
        32 => s.stroke(&[5.0, 15.5, 12.0, 8.5, 19.0, 15.5], false, 2.5),
        33 => s.stroke(&[5.0, 8.5, 12.0, 15.5, 19.0, 8.5], false, 2.5),
        // (power: a ring open at the top, a bar through its gap, as the chevrons' stroke)
        34 => {
            let mut p = Vec::new();
            arc(&mut p, 12.0, 13.0, 7.5, -PI / 2.0 + 0.75, PI * 1.5 - 0.75, 24);
            s.stroke(&p, false, 2.5);
            s.line(12.0, 3.0, 12.0, 12.0, 2.5);
        }
        _ => return false,
    }
    true
}

/// Icon `index` drawn into `rect` (target px: left, top, right, bottom; the box's shorter side, centred) in `color`
/// (linear, premultiplied), cut to `clip`. A number that is no icon draws nothing.
pub fn paint(index: usize, rect: [f32; 4], color: [f32; 4], clip: u32, out: &mut DrawList) {
    let side = (rect[2] - rect[0]).min(rect[3] - rect[1]);
    if !(side.is_finite() && side > 0.0) {
        return;
    }
    let x = rect[0] + ((rect[2] - rect[0]) - side) * 0.5;
    let y = rect[1] + ((rect[3] - rect[1]) - side) * 0.5;
    let mut mesh = Mesh::default();
    let mut s = Sink { x, y, k: side / BOX, color, mesh: &mut mesh };
    if shapes(index, &mut s) {
        mesh.flush(out, clip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_draws_inside_its_box() {
        assert_eq!(icon("heart"), Some(0));
        assert_eq!(icon("square"), Some(29));
        assert_eq!(icon("nope"), None);
        for (i, name) in NAMES.iter().enumerate() {
            let mut out = DrawList::new();
            paint(i, [10.0, 10.0, 58.0, 58.0], [1.0; 4], 0, &mut out);
            assert!(!out.indices.is_empty(), "{name} draws");
            for v in &out.vertices {
                assert!(v.pos[0] > 5.0 && v.pos[0] < 63.0 && v.pos[1] > 5.0 && v.pos[1] < 63.0, "{name}: {v:?}");
            }
        }
        let mut none = DrawList::new();
        paint(NAMES.len(), [0.0, 0.0, 24.0, 24.0], [1.0; 4], 0, &mut none);
        assert!(none.is_empty());
    }
}
