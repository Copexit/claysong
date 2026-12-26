//! A path's curve: the game's rail through a mod's waypoints.
//!
//! A rail of the game's maps is a list of points, and the way from one point to the next is a cubic Bezier curve: it
//! leaves the point toward its `Control1` and arrives at the next from its `Control0` (a point without them is a
//! corner: the way leaves and arrives straight). Each point keeps the length of the way to its neighbours
//! (`NextDistance`, `PrevDistance`). Read from the game's own Guide rails, whose stored lengths are this curve's
//! (docs/dev/reference/content.md#paths-and-patrols).
//!
//! A smooth path is a spline through its waypoints: at each one the curve's direction is its two neighbours', the
//! nearer one counting for more (so a short stretch after a long one does not swing wide), and each handle is a third
//! of its own stretch, as most of the game's are.

/// A waypoint as the mod gave it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Knot {
    /// Where, in the map's units.
    pub(super) at: [f64; 3],
    /// A corner: the curve does not round it.
    pub(super) corner: bool,
}

/// A rail's point, as the game's file has one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Point {
    /// Its `Translate`.
    pub(super) at: [f64; 3],
    /// Its `Control0`, where the curve arrives from (`None`: a corner, or an open path's first point).
    pub(super) control0: Option<[f64; 3]>,
    /// Its `Control1`, where the curve leaves toward.
    pub(super) control1: Option<[f64; 3]>,
    /// Its `PrevDistance`: the length of the way from the point before it (`None`: an open path's first point).
    pub(super) prev: Option<f64>,
    /// Its `NextDistance`: the length of the way to the point after it (`None`: an open path's last point).
    pub(super) next: Option<f64>,
}

/// The part of a stretch's length a handle is.
const HANDLE: f64 = 1.0 / 3.0;
/// The straight pieces a way's length is measured over, as the game's own rails' lengths are.
const LENGTH_STEPS: usize = 10;

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn along(a: [f64; 3], dir: [f64; 3], by: f64) -> [f64; 3] {
    [a[0] + dir[0] * by, a[1] + dir[1] * by, a[2] + dir[2] * by]
}

fn length(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// How far apart two places are.
pub(super) fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    length(sub(a, b))
}

/// The place at `t` (0 to 1) of the cubic from `p0` by `p1` and `p2` to `p3`.
pub(super) fn cubic(p0: [f64; 3], p1: [f64; 3], p2: [f64; 3], p3: [f64; 3], t: f64) -> [f64; 3] {
    let u = 1.0 - t;
    let (a, b, c, d) = (u * u * u, 3.0 * t * u * u, 3.0 * t * t * u, t * t * t);
    std::array::from_fn(|k| a * p0[k] + b * p1[k] + c * p2[k] + d * p3[k])
}

/// The length of the way from `a` to `b`.
fn way(a: &Point, b: &Point) -> f64 {
    let (p1, p2) = (a.control1.unwrap_or(a.at), b.control0.unwrap_or(b.at));
    let mut total = 0.0;
    let mut last = a.at;
    for s in 1..=LENGTH_STEPS {
        let now = cubic(a.at, p1, p2, b.at, s as f64 / LENGTH_STEPS as f64);
        total += distance(last, now);
        last = now;
    }
    total
}

/// The rail through `knots`: `closed`, its last point leads back to its first; `smooth`, the curve rounds every knot
/// that is no corner. Two knots or more, no two that follow each other in one place.
pub(super) fn rail(knots: &[Knot], closed: bool, smooth: bool) -> Vec<Point> {
    let n = knots.len();
    let mut points: Vec<Point> =
        knots.iter().map(|k| Point { at: k.at, control0: None, control1: None, prev: None, next: None }).collect();
    for i in 0..n {
        let before = if i > 0 {
            Some(i - 1)
        } else if closed {
            Some(n - 1)
        } else {
            None
        };
        let after = if i + 1 < n {
            Some(i + 1)
        } else if closed {
            Some(0)
        } else {
            None
        };
        let (Some(before), Some(after)) = (before, after) else { continue };
        if !smooth || knots[i].corner {
            continue;
        }
        let (back, ahead) = (sub(knots[i].at, knots[before].at), sub(knots[after].at, knots[i].at));
        let (d0, d1) = (length(back), length(ahead));
        if d0 <= 0.0 || d1 <= 0.0 {
            continue;
        }
        // the two stretches' directions, each weighed by the other's length
        let dir: [f64; 3] = std::array::from_fn(|k| back[k] / d0 * d1 + ahead[k] / d1 * d0);
        let len = length(dir);
        if len <= 1e-9 * (d0 + d1) {
            // (straight back the way it came: no direction to round it by)
            continue;
        }
        let dir = dir.map(|v| v / len);
        points[i].control0 = Some(along(knots[i].at, dir, -d0 * HANDLE));
        points[i].control1 = Some(along(knots[i].at, dir, d1 * HANDLE));
    }
    let spans = if closed { n } else { n.saturating_sub(1) };
    for i in 0..spans {
        let j = (i + 1) % n;
        let d = way(&points[i], &points[j]);
        points[i].next = Some(d);
        points[j].prev = Some(d);
    }
    points
}

/// Places along a rail, `steps` to each way, its points first among them: for a test's or a reader's measure of how
/// far the curve goes from its waypoints.
#[cfg(test)]
pub(super) fn samples(points: &[Point], closed: bool, steps: usize) -> Vec<[f64; 3]> {
    let n = points.len();
    let spans = if closed { n } else { n.saturating_sub(1) };
    let mut out = Vec::new();
    for i in 0..spans {
        let (a, b) = (&points[i], &points[(i + 1) % n]);
        for s in 0..steps {
            let t = s as f64 / steps as f64;
            out.push(cubic(a.at, a.control1.unwrap_or(a.at), b.control0.unwrap_or(b.at), b.at, t));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn knots(at: &[[f64; 3]]) -> Vec<Knot> {
        at.iter().map(|&at| Knot { at, corner: false }).collect()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_straight_path_has_no_handles_and_its_ways_are_its_stretches() {
        let r = rail(&knots(&[[0.0, 0.0, 0.0], [3.0, 0.0, 4.0], [3.0, 0.0, 10.0]]), false, false);
        assert!(r.iter().all(|p| p.control0.is_none() && p.control1.is_none()));
        assert_eq!((r[0].prev, r[2].next), (None, None), "an open path's ends");
        assert!(close(r[0].next.unwrap(), 5.0) && close(r[1].prev.unwrap(), 5.0));
        assert!(close(r[1].next.unwrap(), 6.0) && close(r[2].prev.unwrap(), 6.0));
    }

    #[test]
    fn a_closed_square_is_rounded_the_same_at_every_corner() {
        let r = rail(&knots(&[[0.0, 0.0, 0.0], [6.0, 0.0, 0.0], [6.0, 0.0, 6.0], [0.0, 0.0, 6.0]]), true, true);
        // (at the first corner the way comes up from (0, 6) and leaves toward (6, 0): its direction is their mean)
        let (c0, c1) = (r[0].control0.unwrap(), r[0].control1.unwrap());
        let h = 2.0 / 2.0f64.sqrt();
        assert!(close(c1[0], h) && close(c1[2], -h), "{c1:?}");
        assert!(close(c0[0], -h) && close(c0[2], h), "{c0:?}");
        let first = r[0].next.unwrap();
        assert!(r.iter().all(|p| close(p.next.unwrap(), first) && close(p.prev.unwrap(), first)), "one length a side");
        assert!(first > 6.0 && first < 6.0 * 1.2, "a little longer than the straight side: {first}");
        // (the curve stays near its waypoints' square)
        let far =
            samples(&r, true, 32).iter().map(|p| (p[0] - 3.0).abs().max((p[2] - 3.0).abs())).fold(0.0f64, f64::max);
        assert!(far < 3.0 + 1.25, "{far}");
    }

    #[test]
    fn a_handle_is_a_third_of_its_own_stretch_and_follows_the_slope() {
        // a long flat stretch, then a short one uphill
        let r = rail(&knots(&[[0.0, 0.0, 0.0], [9.0, 0.0, 0.0], [12.0, 3.0, 0.0]]), false, true);
        assert_eq!((r[0].control0, r[0].control1), (None, None), "an open path's end is not rounded");
        let (c0, c1) = (r[1].control0.unwrap(), r[1].control1.unwrap());
        assert!(close(distance(c0, r[1].at), 3.0), "a third of the 9 before it");
        assert!(close(distance(c1, r[1].at), 18.0f64.sqrt() / 3.0), "a third of the stretch after it");
        assert!(c1[1] > 0.0 && c0[1] < 0.0, "the handles follow the grade");
        // (the short stretch counts for more: the direction leans past the mean of the two, toward the climb)
        let dir = sub(c1, r[1].at);
        assert!(dir[1] / dir[0] > 22.5f64.to_radians().tan(), "{dir:?}");
    }

    #[test]
    fn a_corner_and_a_turn_straight_back_are_not_rounded() {
        let mut k = knots(&[[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 0.0, 4.0], [0.0, 0.0, 4.0]]);
        k[1].corner = true;
        let r = rail(&k, true, true);
        assert_eq!((r[1].control0, r[1].control1), (None, None));
        assert!(r[2].control0.is_some());
        let back = rail(&knots(&[[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 0.0, 0.0]]), false, true);
        assert_eq!(back[1].control1, None);
    }

    #[test]
    fn a_way_measures_as_the_games_own() {
        // A span of one of the game's kind: stretched handles on a gentle bend. Its length is within a few
        // millimetres of the fine curve's, as the game's stored lengths are.
        let a = Point { at: [0.0, 0.0, 0.0], control0: None, control1: Some([2.0, 0.0, 0.5]), prev: None, next: None };
        let b = Point { at: [8.0, 0.0, 0.0], control0: Some([6.0, 0.0, 0.5]), control1: None, prev: None, next: None };
        let coarse = way(&a, &b);
        let fine: f64 = {
            let pts = samples(&[a, b], false, 4096);
            pts.windows(2).map(|w| distance(w[0], w[1])).sum::<f64>() + distance(*pts.last().unwrap(), b.at)
        };
        assert!(coarse <= fine && fine - coarse < 0.01, "{coarse} {fine}");
    }
}
