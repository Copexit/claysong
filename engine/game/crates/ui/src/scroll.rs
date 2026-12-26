//! A Scroll's or List's motion, in virtual px and real seconds: a reveal (the focus moved past its view) is a critically
//! damped spring to its target that keeps its velocity when the target moves (a held D-pad scrolls at a steady speed,
//! never restarting); the wheel and a touchpad fling it, its velocity decaying with friction. It never goes past an
//! end: a fling that reaches one stops there at once (no rubber band, no spring back). Every step is the motion's exact solution over `dt`, so
//! it moves the same at 30 and at 240 presents a second. The tunables are here, by name.

/// How much more than the focused control a reveal shows each way (virtual px): about a row and its gap, so the row
/// past the one the focus reached shows too.
pub const REVEAL_MARGIN: f32 = 68.0;
/// The reveal spring's angular frequency (1/s): critically damped, within a quarter px of its target in about 0.25 s.
pub const SPRING: f32 = 30.0;
/// The friction on a flung scroll (1/s): its velocity falls to 1/e every 1/FRICTION seconds, so a notch's glide is
/// mostly over in 0.15 s and wholly within 0.3 s of the last notch.
pub const FRICTION: f32 = 20.0;
/// How far one wheel notch carries the scroll in all, once it has glided out (virtual px): about 3 lines, the
/// platforms' usual. (The platform's lines per notch are not read: SDL gives notches.) Notches in a row add their
/// travel, never more: a glide still under way carries only what it had left, so a few notches never compound.
pub const NOTCH_TRAVEL: f32 = 100.0;
/// A touchpad's glide after the fingers lift: this share of their last speed (gentler than a notch's fling).
pub const PRECISE_GLIDE: f32 = 0.5;
/// A glide is over once what it has left to travel is under this (virtual px).
pub const REST_GLIDE: f32 = 0.5;
/// A precise (touchpad, high-resolution wheel) delta of one unit, in virtual px, moved 1:1 while the fingers move.
pub const PRECISE_PX: f32 = 40.0;
/// Below this speed (px/s) and this distance from its target (px), the motion is over.
pub const REST_SPEED: f32 = 6.0;
/// Likewise.
pub const REST_DISTANCE: f32 = 0.25;

/// A scroll moving: its velocity (px/s), and where a spring pulls it (none: it glides on its velocity).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScrollMotion {
    /// Its velocity, virtual px a second (down the content positive).
    pub vel: f32,
    /// The spring's target, when one pulls it (a reveal, or the end it went past).
    pub target: Option<f32>,
    /// The spring's angular frequency.
    pub omega: f32,
}

impl ScrollMotion {
    /// A reveal to `to`, keeping the velocity it has (a retarget goes on smoothly).
    #[must_use]
    pub fn reveal(self, to: f32) -> Self {
        Self { target: Some(to), omega: SPRING, ..self }
    }

    /// A fling of `notches` wheel notches (down positive), the spring let go: its travel is NOTCH_TRAVEL a notch plus
    /// what a glide the same way still had left (none from a spring, nor against a glide the other way).
    #[must_use]
    pub fn fling(self, notches: f32) -> Self {
        let same = self.target.is_none() && self.vel * notches > 0.0;
        let left = if same { self.vel } else { 0.0 };
        Self { vel: left + notches * NOTCH_TRAVEL * FRICTION, target: None, omega: 0.0 }
    }

    /// Where it comes to rest from `x`: its spring's target, else where its glide ends.
    #[must_use]
    pub fn rest(&self, x: f32) -> f32 {
        self.target.unwrap_or(x + self.vel / FRICTION)
    }

    /// `dt` seconds on from `x`, its ends `0..=most`: the new place and whether it is at rest.
    pub fn step(&mut self, x: f32, dt: f32, most: f32) -> (f32, bool) {
        let dt = dt.max(0.0);
        let most = most.max(0.0);
        let (nx, nv) = match self.target {
            Some(t) => {
                // (critically damped: x(t) = T + (c1 + c2 t) e^(-w t))
                let w = self.omega.max(1e-3);
                let c1 = x - t;
                let c2 = self.vel + w * c1;
                let e = (-w * dt).exp();
                (t + (c1 + c2 * dt) * e, (c2 - w * (c1 + c2 * dt)) * e)
            }
            None => {
                // (friction: v(t) = v e^(-F t), x(t) = x + v (1 - e^(-F t)) / F)
                let e = (-FRICTION * dt).exp();
                (x + self.vel * (1.0 - e) / FRICTION, self.vel * e)
            }
        };
        // (an end is a hard stop: the motion ends there at once)
        if nx < 0.0 || nx > most {
            *self = Self::default();
            return (nx.clamp(0.0, most), true);
        }
        self.vel = nv;
        let done = match self.target {
            Some(t) => (nx - t).abs() < REST_DISTANCE && nv.abs() < REST_SPEED,
            None => nv.abs() / FRICTION < REST_GLIDE,
        };
        // (at rest: on its target, or where its glide ends, the little it had left added)
        let nx = if done { self.target.unwrap_or((nx + nv / FRICTION).clamp(0.0, most)) } else { nx };
        (nx, done)
    }
}

/// A precise delta (`units`, a touchpad's or a high-resolution wheel's, down positive) at `x`, ends `0..=most`: the
/// content follows 1:1, stopping at an end.
#[must_use]
pub fn follow(x: f32, units: f32, most: f32) -> f32 {
    (x + units * PRECISE_PX).clamp(0.0, most.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(mut m: ScrollMotion, mut x: f32, fps: f32, secs: f32, most: f32) -> (f32, ScrollMotion, f32) {
        let dt = 1.0 / fps;
        let mut t = 0.0;
        while t < secs {
            let (nx, done) = m.step(x, dt, most);
            x = nx;
            t += dt;
            if done {
                break;
            }
        }
        (x, m, t)
    }

    #[test]
    fn a_fling_decays_by_friction_and_travels_its_notches() {
        let m = ScrollMotion::default().fling(1.0);
        let (x, m, t) = run(m, 0.0, 120.0, 5.0, 10_000.0);
        assert!((x - NOTCH_TRAVEL).abs() < 2.0, "one notch's travel: {x}");
        assert!(m.vel.abs() / FRICTION < REST_GLIDE && t < 0.5, "at rest within half a second: {t}");
        // (a faster flick, two notches at once, goes twice as far)
        let (x2, _, _) = run(ScrollMotion::default().fling(2.0), 0.0, 120.0, 5.0, 10_000.0);
        assert!((x2 - 2.0 * x).abs() < 4.0);
    }

    /// The platforms' norm, pinned: a notch moves 100 to 120 px in all and is over within 0.3 s; three notches
    /// in quick succession go three notches' way, no further, and are over 0.3 s after the last.
    #[test]
    fn a_wheel_notch_travels_about_three_lines_and_its_glide_ends_quickly() {
        let (x, _, t) = run(ScrollMotion::default().fling(1.0), 0.0, 240.0, 5.0, 10_000.0);
        assert!((99.5..=120.0).contains(&x), "one notch: {x} px");
        assert!(t <= 0.3, "its glide over in {t} s");
        let (x, m, _) = run(ScrollMotion::default().fling(1.0), 0.0, 240.0, 0.05, 10_000.0);
        let (x, m, _) = run(m.fling(1.0), x, 240.0, 0.05, 10_000.0);
        let (x, _, t) = run(m.fling(1.0), x, 240.0, 5.0, 10_000.0);
        assert!(x <= 3.0 * NOTCH_TRAVEL + 1.0 && x > 2.5 * NOTCH_TRAVEL, "three notches, not compounded: {x} px");
        assert!(t <= 0.3, "over {t} s after the last");
        // (a notch against a glide stops it and goes its own way)
        let (x, m, _) = run(ScrollMotion::default().fling(3.0), 0.0, 240.0, 0.02, 10_000.0);
        let (y, _, _) = run(m.fling(-1.0), x, 240.0, 5.0, 10_000.0);
        assert!((x - y - NOTCH_TRAVEL).abs() < 1.0, "back one notch: {x} to {y}");
    }

    #[test]
    fn the_spring_settles_in_about_a_quarter_second_without_overshoot() {
        let m = ScrollMotion::default().reveal(100.0);
        let mut x = 0.0;
        let mut mm = m;
        let mut most_seen: f32 = 0.0;
        let mut t = 0.0;
        loop {
            let (nx, done) = mm.step(x, 1.0 / 240.0, 1000.0);
            x = nx;
            t += 1.0 / 240.0;
            most_seen = most_seen.max(x);
            if done {
                break;
            }
        }
        assert!(t > 0.15 && t < 0.4, "settled in {t} s");
        assert!(most_seen <= 100.0 + 1e-3, "critically damped: no overshoot ({most_seen})");
    }

    #[test]
    fn it_moves_the_same_at_30_and_240_presents_a_second() {
        for m in [ScrollMotion::default().reveal(300.0), ScrollMotion::default().fling(3.0)] {
            let (a, _, _) = run(m, 0.0, 30.0, 0.1, 10_000.0);
            let (b, _, _) = run(m, 0.0, 240.0, 0.1, 10_000.0);
            assert!((a - b).abs() < 3.0, "{a} at 30 fps, {b} at 240");
        }
    }

    #[test]
    fn a_new_target_keeps_the_velocity_it_had() {
        let mut m = ScrollMotion::default().reveal(100.0);
        let _ = m.step(0.0, 0.05, 1000.0);
        let v = m.vel;
        assert!(v > 0.0);
        let m2 = m.reveal(200.0);
        assert_eq!(m2.vel, v, "no restart: the speed it had");
        // (a held pad: targets one row on every 83 ms; the speed never drops to nothing between them)
        let mut m = ScrollMotion::default();
        let mut x = 0.0;
        let mut slowest = f32::INFINITY;
        for step in 1..=24 {
            m = m.reveal(60.0 * step as f32);
            for _ in 0..5 {
                let (nx, _) = m.step(x, 1.0 / 60.0, 100_000.0);
                x = nx;
            }
            if step > 4 {
                slowest = slowest.min(m.vel);
            }
        }
        let _ = x;
        assert!(slowest > 200.0, "steady: {slowest} px/s at its slowest");
    }

    #[test]
    fn an_end_is_a_hard_stop_for_a_fling_and_a_touchpad() {
        // (a fling up from near the top: at 0 at once, never past it, and at rest there)
        let mut m = ScrollMotion::default().fling(-2.0);
        let mut x = 10.0;
        let mut least: f32 = x;
        for _ in 0..240 {
            let (nx, done) = m.step(x, 1.0 / 120.0, 500.0);
            x = nx;
            least = least.min(x);
            if done {
                break;
            }
        }
        assert_eq!(x, 0.0, "at the top");
        assert!(least >= 0.0, "never past it: {least}");
        assert_eq!(m, ScrollMotion::default(), "stopped, no spring back");
        // (down at the bottom likewise)
        let mut m = ScrollMotion::default().fling(3.0);
        let (x, done) = m.step(490.0, 0.1, 500.0);
        assert!(x == 500.0 && done);
        assert_eq!(follow(10.0, 1.0, 500.0), 50.0, "1:1 inside");
        assert_eq!(follow(0.0, -1.0, 500.0), 0.0, "no further than the top");
        assert_eq!(follow(490.0, 1.0, 500.0), 500.0, "nor the bottom");
    }
}
