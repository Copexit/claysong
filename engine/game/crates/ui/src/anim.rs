//! Animation, CSS's model (docs/modding/ui.md, "Animation"): a style's `transition` eases a property from the value it
//! showed to its new one when the style changes, and `enter` and `exit` play as a node first shows and as a mounted
//! root goes. Everything here is the UI thread's and steps by the present's time: no script runs a frame of it, and no
//! style is resolved again for a step (a node animating is painted again with its values of the moment; a size
//! animating is laid out again too).
//!
//! The properties that animate are the painted ones ([`prop`]: opacity, the colours, `translate`, `scale`, an Icon's `rotate`) and `size`
//! (between two lengths of px). An enter's or an exit's values are its own: a multiple of the node's opacity and scale,
//! and a move added to its place, from the given values to none (an exit: from none to them).

use serde_json::Value;

/// The properties that animate, as indices of a [`Look`].
pub mod prop {
    /// `opacity`.
    pub const OPACITY: usize = 0;
    /// `background`.
    pub const BACKGROUND: usize = 1;
    /// `color` (the text's).
    pub const COLOR: usize = 2;
    /// `borderColor`.
    pub const BORDER_COLOR: usize = 3;
    /// `translate`: x, y.
    pub const TRANSLATE: usize = 4;
    /// `scale`.
    pub const SCALE: usize = 5;
    /// `size`: width, height (NaN: not a length of px).
    pub const SIZE: usize = 6;
    /// `rotate`: an Icon's turn, degrees.
    pub const ROTATE: usize = 7;
    /// How many.
    pub const COUNT: usize = 8;
    /// Their names in a style's `transition` (and `"all"` for every one).
    pub const NAMES: [&str; COUNT] =
        ["opacity", "background", "color", "borderColor", "translate", "scale", "size", "rotate"];
}

/// How a property's progress runs from 0 to 1 (CSS's easing functions).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Easing {
    /// `"linear"`.
    Linear,
    /// `"cubic-bezier(x1, y1, x2, y2)"`; `"ease"`, `"ease-in"`, `"ease-out"`, `"ease-in-out"` are ones of these.
    Bezier([f32; 4]),
    /// `"steps(n)"` (jumping at each step's end), `"steps(n, start)"`; `"step-start"`, `"step-end"`.
    Steps(u16, bool),
}

impl Easing {
    /// CSS's `ease`.
    pub const EASE: Self = Self::Bezier([0.25, 0.1, 0.25, 1.0]);

    /// The eased progress at `t` (0 to 1).
    #[must_use]
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::Steps(n, start) => {
                let n = f32::from(n.max(1));
                let k = if start { (t * n).ceil() } else { (t * n).floor() };
                (k / n).clamp(0.0, 1.0)
            }
            Self::Bezier([x1, y1, x2, y2]) => {
                if t <= 0.0 || t >= 1.0 {
                    return t;
                }
                // (x(s) = t solved for s, Newton's steps then halving, as browsers do; y(s) the progress)
                let curve = |a: f32, b: f32, s: f32| {
                    let u = 1.0 - s;
                    3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
                };
                let slope = |a: f32, b: f32, s: f32| {
                    let u = 1.0 - s;
                    3.0 * u * u * a + 6.0 * u * s * (b - a) + 3.0 * s * s * (1.0 - b)
                };
                let mut s = t;
                for _ in 0..8 {
                    let d = slope(x1, x2, s);
                    if d.abs() < 1e-6 {
                        break;
                    }
                    s = (s - (curve(x1, x2, s) - t) / d).clamp(0.0, 1.0);
                }
                if (curve(x1, x2, s) - t).abs() > 1e-4 {
                    let (mut lo, mut hi) = (0.0f32, 1.0f32);
                    for _ in 0..32 {
                        s = (lo + hi) * 0.5;
                        if curve(x1, x2, s) < t {
                            lo = s;
                        } else {
                            hi = s;
                        }
                    }
                }
                curve(y1, y2, s)
            }
        }
    }
}

/// How long a change takes, after how long, and how it eases.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    /// Seconds.
    pub duration: f32,
    /// Seconds before it starts.
    pub delay: f32,
    /// Its easing.
    pub easing: Easing,
}

impl Timing {
    /// The eased progress `t` seconds after it began (0 through its delay), and whether it is over.
    #[must_use]
    pub fn progress(&self, t: f64) -> (f32, bool) {
        #[allow(clippy::cast_possible_truncation)]
        let after = (t - f64::from(self.delay)) as f32;
        if after >= self.duration {
            return (self.easing.at(1.0), true);
        }
        if after <= 0.0 {
            return (self.easing.at(0.0), false);
        }
        (self.easing.at(after / self.duration), false)
    }
}

/// A style's `transition`: each property's timing (none: it changes at once).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Transitions(pub [Option<Timing>; prop::COUNT]);

impl Transitions {
    /// `other`'s over these, property by property (a state's block over the base, a later style over an earlier).
    pub fn merge(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            if b.is_some() {
                *a = b;
            }
        }
    }

    /// Whether `size` transitions.
    #[must_use]
    pub fn sizes(&self) -> bool {
        self.0[prop::SIZE].is_some()
    }
}

/// An `enter` or an `exit`: its opacity's and scale's multiples and its move, each from and to, and its timing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    /// The opacity's multiple, from and to.
    pub opacity: [f32; 2],
    /// The move, virtual px, from and to.
    pub translate: [[f32; 2]; 2],
    /// The scale's multiple, from and to.
    pub scale: [f32; 2],
    /// Its timing.
    pub timing: Timing,
}

/// What an enter or an exit does to a node at a moment: its opacity and scale multiplied, its place moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Group {
    /// The opacity's multiple.
    pub opacity: f32,
    /// The move, virtual px.
    pub translate: [f32; 2],
    /// The scale's multiple.
    pub scale: f32,
}

impl Group {
    /// Nothing done.
    pub const NONE: Self = Self { opacity: 1.0, translate: [0.0, 0.0], scale: 1.0 };
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl Motion {
    /// Its group `t` seconds after it began, and whether it is over.
    #[must_use]
    pub fn at(&self, t: f64) -> (Group, bool) {
        let (p, done) = self.timing.progress(t);
        let [a, b] = self.translate;
        (
            Group {
                opacity: lerp(self.opacity[0], self.opacity[1], p).max(0.0),
                translate: [lerp(a[0], b[0], p), lerp(a[1], b[1], p)],
                scale: lerp(self.scale[0], self.scale[1], p).max(0.0),
            },
            done,
        )
    }
}

/// A node's animated values: each [`prop`]'s, four numbers (a colour's linear premultiplied channels; opacity's and
/// scale's first; translate's and size's first two).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Look(pub [[f32; 4]; prop::COUNT]);

impl Look {
    /// The opacity.
    #[must_use]
    pub fn opacity(&self) -> f32 {
        self.0[prop::OPACITY][0]
    }

    /// The move, virtual px.
    #[must_use]
    pub fn translate(&self) -> [f32; 2] {
        let t = self.0[prop::TRANSLATE];
        [t[0], t[1]]
    }

    /// The scale.
    #[must_use]
    pub fn scale(&self) -> f32 {
        self.0[prop::SCALE][0]
    }

    /// An Icon's turn, degrees clockwise.
    #[must_use]
    pub fn rotate(&self) -> f32 {
        self.0[prop::ROTATE][0]
    }

    /// The size animating, virtual px (none on an axis that is not a length of px).
    #[must_use]
    pub fn size(&self) -> [Option<f32>; 2] {
        let s = self.0[prop::SIZE];
        [Some(s[0]).filter(|v| v.is_finite()), Some(s[1]).filter(|v| v.is_finite())]
    }

    /// `g` done to it.
    #[must_use]
    pub fn with(mut self, g: Group) -> Self {
        self.0[prop::OPACITY][0] *= g.opacity;
        self.0[prop::TRANSLATE][0] += g.translate[0];
        self.0[prop::TRANSLATE][1] += g.translate[1];
        self.0[prop::SCALE][0] *= g.scale;
        self
    }
}

fn same(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5 || (x.is_nan() && y.is_nan()))
}

#[derive(Debug, Clone, Copy)]
struct Run {
    from: [f32; 4],
    start: f64,
    timing: Timing,
}

/// One node's animation: the values its style gives now, each property's transition running, and its enter.
#[derive(Debug, Clone)]
pub struct NodeAnim {
    /// The root it is laid out in.
    pub root: u32,
    /// Its style's `drift`: a move at a constant speed, added to what it shows ([`NodeAnim::drift_to`]).
    pub drift: Option<Drift>,
    target: Look,
    runs: [Option<Run>; prop::COUNT],
    enter: Option<(f64, Motion)>,
    /// What it shows now (its transitions' values, its enter done to them).
    pub out: Look,
    /// Its transitions' values now, its enter not done to them (where a new transition starts from).
    shown: Look,
}

impl NodeAnim {
    /// A node first laid out with these values at `now`: its enter plays, if it has one.
    #[must_use]
    pub fn new(root: u32, target: Look, enter: Option<&Motion>, now: f64) -> Self {
        let mut a = Self {
            root,
            drift: None,
            target,
            runs: [None; prop::COUNT],
            enter: enter.map(|m| (now, *m)),
            out: target,
            shown: target,
        };
        a.step(now);
        a
    }

    /// Its style's values now, laid out again at `now`: a property that changed eases from what it shows, if its
    /// `transition` names it, else changes at once.
    pub fn retarget(&mut self, target: Look, tr: Option<&Transitions>, now: f64) {
        for p in 0..prop::COUNT {
            if same(self.target.0[p], target.0[p]) {
                continue;
            }
            let from = self.shown.0[p];
            // (a size from or to what is no length of px: no transition, as CSS's from or to auto)
            let to = target.0[p];
            let can = p != prop::SIZE
                || ((0..2).all(|i| from[i].is_finite() == to[i].is_finite()) && (0..2).any(|i| to[i].is_finite()));
            self.runs[p] = tr.and_then(|t| t.0[p]).filter(|t| can && t.duration + t.delay > 0.0).map(|timing| Run {
                from,
                start: now,
                timing,
            });
        }
        self.target = target;
    }

    /// Its values at `now`: whether something of it still runs, and whether its size does (it is laid out again).
    pub fn step(&mut self, now: f64) -> (bool, bool) {
        let mut running = false;
        let mut sizing = false;
        for p in 0..prop::COUNT {
            let to = self.target.0[p];
            self.shown.0[p] = match self.runs[p] {
                Some(r) => {
                    let (k, done) = r.timing.progress(now - r.start);
                    if done {
                        self.runs[p] = None;
                        to
                    } else {
                        running = true;
                        sizing |= p == prop::SIZE;
                        std::array::from_fn(|i| lerp(r.from[i], to[i], k))
                    }
                }
                None => to,
            };
        }
        let mut out = self.shown;
        if let Some((start, m)) = self.enter {
            let (g, done) = m.at(now - start);
            if done {
                self.enter = None;
            } else {
                running = true;
            }
            out = out.with(g);
        }
        self.out = out;
        (running, sizing)
    }

    /// Its drift's move at `clock_ms` (the present clock, `Input::now_ns`'s) added to what it shows; true while it
    /// has one (it moves every present).
    pub fn drift_to(&mut self, clock_ms: f64) -> bool {
        let Some(d) = self.drift else { return false };
        let at = d.at(clock_ms);
        let t = &mut self.out.0[prop::TRANSLATE];
        t[0] += at[0];
        t[1] += at[1];
        true
    }

    /// Its size now while a transition of it runs (what it is laid out at).
    #[must_use]
    pub fn sizing(&self) -> Option<[Option<f32>; 2]> {
        self.runs[prop::SIZE].map(|_| self.shown.size())
    }
}

// ---- reading a style's ----

type R<T> = Result<T, String>;

#[allow(clippy::cast_possible_truncation)]
fn num(v: &Value, what: &str, lo: f64, hi: f64) -> R<f32> {
    match v.as_f64() {
        Some(n) if n.is_finite() && (lo..=hi).contains(&n) => Ok(n as f32),
        _ => Err(format!("{what} is a number from {lo} to {hi}")),
    }
}

/// A style's `drift`: a move at `velocity` (virtual px a second, x and y) since `since` (ms on the present clock,
/// claysong/time's `now()`), added to the node's translate every present by the UI, no script a frame. With `every`
/// (ms) it starts again each `every`: its move is `velocity` times the time since `since`, modulo `every`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drift {
    /// Virtual px a second.
    pub velocity: [f32; 2],
    /// Its start, ms on the present clock.
    pub since: f64,
    /// Its period, ms (0: none).
    pub every: f64,
}

impl Drift {
    /// Its move at `clock_ms`: none before its start.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn at(&self, clock_ms: f64) -> [f32; 2] {
        let mut t = (clock_ms - self.since).max(0.0);
        if self.every > 0.0 {
            t = t.rem_euclid(self.every);
        }
        let s = (t / 1000.0) as f32;
        [self.velocity[0] * s, self.velocity[1] * s]
    }
}

impl Drift {
    /// The drift a node keeps: one with no `since` starts when the node first drifts (`clock_ms`), and keeps
    /// the start it had (`was`) while it drifts on.
    #[must_use]
    pub fn settle(mut self, was: Option<Drift>, clock_ms: f64) -> Drift {
        if self.since < 0.0 {
            self.since = was.map_or(clock_ms, |w| w.since);
        }
        self
    }
}

/// A style's `drift`: `{ x, y, since, repeat: { every } }` (x, y: virtual px a second; since, every: ms).
pub fn drift(v: &Value, what: &str) -> R<Drift> {
    let Some(o) = v.as_object() else { return Err(format!("{what} is {{ x, y, since, repeat: {{ every }} }}")) };
    for k in o.keys() {
        if !["x", "y", "since", "repeat"].contains(&k.as_str()) {
            return Err(format!("{what} is {{ x, y, since, repeat: {{ every }} }}: it has no \"{k}\""));
        }
    }
    let n = |k: &str, lo: f64, hi: f64| o.get(k).map_or(Ok(0.0), |x| num(x, &format!("{what}.{k}"), lo, hi));
    let since = match o.get("since") {
        None => -1.0, // (none: from when the node first drifts: `Drift::settle`)
        Some(x) => match x.as_f64() {
            Some(t) if t.is_finite() && t >= 0.0 => t,
            _ => return Err(format!("{what}.since is ms on the present clock (claysong/time's now()), 0 or more")),
        },
    };
    let every = match o.get("repeat") {
        None => 0.0,
        Some(r) => match r.get("every").and_then(Value::as_f64) {
            Some(e) if e.is_finite() && e > 0.0 && e <= SECONDS_MAX * 1000.0 => e,
            _ => return Err(format!("{what}.repeat is {{ every }}: ms, more than 0, at most 60000")),
        },
    };
    Ok(Drift { velocity: [n("x", -1e5, 1e5)?, n("y", -1e5, 1e5)?], since, every })
}

/// The most seconds a duration or a delay is.
pub const SECONDS_MAX: f64 = 60.0;

/// An easing: `"linear"`, `"ease"`, `"ease-in"`, `"ease-out"`, `"ease-in-out"`, `"step-start"`, `"step-end"`,
/// `"cubic-bezier(x1, y1, x2, y2)"` (each x 0 to 1) or `"steps(n)"`, `"steps(n, start)"`, `"steps(n, end)"`.
pub fn easing(v: &Value, what: &str) -> R<Easing> {
    let bad = || {
        format!(
            "{what} is \"linear\", \"ease\", \"ease-in\", \"ease-out\", \"ease-in-out\", \"step-start\", \"step-end\", \
             \"cubic-bezier(x1, y1, x2, y2)\" or \"steps(n)\""
        )
    };
    let s = v.as_str().ok_or_else(bad)?.trim();
    Ok(match s {
        "linear" => Easing::Linear,
        "ease" => Easing::EASE,
        "ease-in" => Easing::Bezier([0.42, 0.0, 1.0, 1.0]),
        "ease-out" => Easing::Bezier([0.0, 0.0, 0.58, 1.0]),
        "ease-in-out" => Easing::Bezier([0.42, 0.0, 0.58, 1.0]),
        "step-start" => Easing::Steps(1, true),
        "step-end" => Easing::Steps(1, false),
        _ => {
            let args =
                |name: &str| s.strip_prefix(name).and_then(|r| r.strip_prefix('(')).and_then(|r| r.strip_suffix(')'));
            if let Some(a) = args("cubic-bezier") {
                let n: Vec<f32> = a.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).collect();
                let ok = n.len() == 4
                    && n.iter().all(|x| x.is_finite() && x.abs() <= 16.0)
                    && (0.0..=1.0).contains(&n[0])
                    && (0.0..=1.0).contains(&n[2]);
                if !ok {
                    return Err(format!("{what}: a cubic-bezier's four numbers, each x from 0 to 1"));
                }
                Easing::Bezier([n[0], n[1], n[2], n[3]])
            } else if let Some(a) = args("steps") {
                let mut parts = a.split(',').map(str::trim);
                let n = parts.next().and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=1000).contains(n));
                let start = match parts.next() {
                    None | Some("end" | "jump-end") => false,
                    Some("start" | "jump-start") => true,
                    Some(_) => return Err(format!("{what}: steps(n, start) or steps(n, end)")),
                };
                match (n, parts.next()) {
                    (Some(n), None) => Easing::Steps(n, start),
                    _ => return Err(format!("{what}: steps(n) has 1 to 1000 steps")),
                }
            } else {
                return Err(bad());
            }
        }
    })
}

/// A timing: seconds of duration alone, or `{duration, delay, easing}` (easing `"ease"` when not given, as CSS's).
fn timing(v: &Value, what: &str, keys: &[&str]) -> R<Timing> {
    if v.is_number() {
        return Ok(Timing { duration: num(v, what, 0.0, SECONDS_MAX)?, delay: 0.0, easing: Easing::EASE });
    }
    let Some(o) = v.as_object() else { return Err(format!("{what} is seconds, or {{ duration, delay, easing }}")) };
    let mut t = Timing { duration: 0.0, delay: 0.0, easing: Easing::EASE };
    for (k, x) in o {
        match k.as_str() {
            "duration" => t.duration = num(x, &format!("{what}.duration"), 0.0, SECONDS_MAX)?,
            "delay" => t.delay = num(x, &format!("{what}.delay"), 0.0, SECONDS_MAX)?,
            "easing" => t.easing = easing(x, &format!("{what}.easing"))?,
            _ if keys.contains(&k.as_str()) => {}
            _ => {
                let all: Vec<&str> = ["duration", "delay", "easing"].iter().chain(keys).copied().collect();
                return Err(format!("{what} has no \"{k}\" ({})", all.join(", ")));
            }
        }
    }
    Ok(t)
}

/// A style's `transition`: `{ <property>: seconds or {duration, delay, easing}, ... }`, `"all"` for every property
/// ([`prop::NAMES`]), or seconds alone for every one.
pub fn transitions(v: &Value, what: &str) -> R<Transitions> {
    let mut out = Transitions::default();
    if v.is_number() {
        out.0 = [Some(timing(v, what, &[])?); prop::COUNT];
        return Ok(out);
    }
    let Some(o) = v.as_object() else {
        return Err(format!("{what} is {{ <property>: seconds or {{ duration, delay, easing }} }}"));
    };
    // ("all" first, the properties named over it)
    if let Some(a) = o.get("all") {
        out.0 = [Some(timing(a, &format!("{what}.all"), &[])?); prop::COUNT];
    }
    for (k, x) in o {
        if k == "all" {
            continue;
        }
        let i = prop::NAMES.iter().position(|n| n == k).ok_or_else(|| {
            format!("{what} has no \"{k}\": the properties that animate are all, {}", prop::NAMES.join(", "))
        })?;
        out.0[i] = Some(timing(x, &format!("{what}.{k}"), &[])?);
    }
    Ok(out)
}

/// A `{x, y}` move, virtual px.
pub fn point(v: &Value, what: &str) -> R<[f32; 2]> {
    let Some(o) = v.as_object() else { return Err(format!("{what} is {{ x, y }}, virtual px")) };
    let mut p = [0.0; 2];
    for (k, x) in o {
        let i = match k.as_str() {
            "x" => 0,
            "y" => 1,
            _ => return Err(format!("{what} has no \"{k}\" (x, y)")),
        };
        p[i] = num(x, &format!("{what}.{k}"), -16384.0, 16384.0)?;
    }
    Ok(p)
}

/// An `enter` (`exit`: `leaving`): `{ opacity, translate, scale, duration, delay, easing }`, each value `[from, to]`
/// or one value (an enter's from, an exit's to; the other none: opacity and scale 1, translate `{x: 0, y: 0}`).
pub fn motion(v: &Value, what: &str, leaving: bool) -> R<Motion> {
    let Some(o) = v.as_object() else {
        return Err(format!("{what} is {{ opacity, translate, scale, duration, delay, easing }}"));
    };
    let mut m = Motion {
        opacity: [1.0; 2],
        translate: [[0.0; 2]; 2],
        scale: [1.0; 2],
        timing: timing(v, what, &["opacity", "translate", "scale"])?,
    };
    // (one value: where it starts entering, or where it ends leaving)
    let pair = |x: &Value, w: &str, one: &dyn Fn(&Value, &str) -> R<[f32; 2]>| -> R<[[f32; 2]; 2]> {
        match x.as_array() {
            Some(a) if a.len() == 2 => Ok([one(&a[0], &format!("{w}[0]"))?, one(&a[1], &format!("{w}[1]"))?]),
            Some(_) => Err(format!("{w} is one value, or [from, to]")),
            None => {
                let v = one(x, w)?;
                Ok(if leaving { [[f32::NAN; 2], v] } else { [v, [f32::NAN; 2]] })
            }
        }
    };
    let fill = |p: [[f32; 2]; 2], none: [f32; 2]| p.map(|e| if e[0].is_nan() { none } else { e });
    let scalar = |lo: f64, hi: f64| move |x: &Value, w: &str| num(x, w, lo, hi).map(|n| [n, 0.0]);
    if let Some(x) = o.get("opacity") {
        let p = fill(pair(x, &format!("{what}.opacity"), &scalar(0.0, 1.0))?, [1.0, 0.0]);
        m.opacity = [p[0][0], p[1][0]];
    }
    if let Some(x) = o.get("scale") {
        let p = fill(pair(x, &format!("{what}.scale"), &scalar(0.0, 16.0))?, [1.0, 0.0]);
        m.scale = [p[0][0], p[1][0]];
    }
    if let Some(x) = o.get("translate") {
        m.translate = fill(pair(x, &format!("{what}.translate"), &point)?, [0.0, 0.0]);
    }
    if m.timing.duration + m.timing.delay <= 0.0 {
        return Err(format!("{what} has a duration (seconds)"));
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 2e-3
    }

    #[test]
    fn easings_are_css_s() {
        assert!(near(Easing::Linear.at(0.25), 0.25));
        let e = easing(&json!("ease-in-out"), "e").unwrap();
        assert!(near(e.at(0.5), 0.5), "symmetric");
        assert!(e.at(0.1) < 0.1 && e.at(0.9) > 0.9);
        let out = easing(&json!("ease-out"), "e").unwrap();
        assert!(out.at(0.5) > 0.5, "fast first");
        let inn = easing(&json!("ease-in"), "e").unwrap();
        assert!(inn.at(0.5) < 0.5, "slow first");
        // (CSS's ease at the middle: 0.8024)
        assert!(near(Easing::EASE.at(0.5), 0.8024), "{}", Easing::EASE.at(0.5));
        let b = easing(&json!("cubic-bezier(0, 0, 1, 1)"), "e").unwrap();
        assert!(near(b.at(0.3), 0.3), "a straight curve is linear");
        assert_eq!(easing(&json!("steps(4)"), "e").unwrap().at(0.3), 0.25);
        assert_eq!(easing(&json!("steps(4, start)"), "e").unwrap().at(0.3), 0.5);
        assert_eq!(easing(&json!("step-end"), "e").unwrap().at(0.99), 0.0);
        for bad in [json!("bounce"), json!("cubic-bezier(2, 0, 1, 1)"), json!("steps(0)"), json!(3)] {
            assert!(easing(&bad, "e").is_err(), "{bad}");
        }
    }

    #[test]
    fn a_timing_waits_its_delay_and_ends() {
        let t = Timing { duration: 2.0, delay: 1.0, easing: Easing::Linear };
        assert_eq!(t.progress(0.5), (0.0, false));
        assert_eq!(t.progress(2.0), (0.5, false));
        assert_eq!(t.progress(3.0), (1.0, true));
    }

    #[test]
    fn transitions_read_all_and_each() {
        let t = transitions(&json!({ "all": 0.2, "opacity": { "duration": 1, "easing": "ease-out" } }), "t").unwrap();
        assert_eq!(t.0[prop::BACKGROUND].unwrap().duration, 0.2);
        let o = t.0[prop::OPACITY].unwrap();
        assert_eq!((o.duration, o.easing), (1.0, Easing::Bezier([0.0, 0.0, 0.58, 1.0])));
        assert!(transitions(&json!({ "width": 1 }), "t").unwrap_err().contains("size"));
        assert!(transitions(&json!({ "opacity": { "time": 1 } }), "t").is_err());
        assert!(transitions(&json!({ "opacity": -1 }), "t").is_err());
    }

    #[test]
    fn a_motion_reads_one_value_or_two() {
        let e = motion(&json!({ "opacity": 0, "translate": { "y": -20 }, "duration": 0.5 }), "enter", false).unwrap();
        assert_eq!((e.opacity, e.translate), ([0.0, 1.0], [[0.0, -20.0], [0.0, 0.0]]));
        let x = motion(&json!({ "opacity": 0, "scale": [1, 0.5], "duration": 1 }), "exit", true).unwrap();
        assert_eq!((x.opacity, x.scale), ([1.0, 0.0], [1.0, 0.5]));
        let (g, done) = x.at(0.5);
        assert!(!done && near(g.opacity, 1.0 - Easing::EASE.at(0.5)));
        assert!(x.at(1.0).1);
        assert!(motion(&json!({ "opacity": 0 }), "enter", false).is_err(), "no duration");
        assert!(motion(&json!({ "opacity": [0], "duration": 1 }), "enter", false).is_err());
    }

    fn look(opacity: f32, width: f32) -> Look {
        let mut l = Look::default();
        l.0[prop::OPACITY][0] = opacity;
        l.0[prop::SCALE][0] = 1.0;
        l.0[prop::SIZE] = [width, f32::NAN, 0.0, 0.0];
        l
    }

    #[test]
    fn a_change_eases_from_what_shows() {
        let lin = Timing { duration: 1.0, delay: 0.0, easing: Easing::Linear };
        let mut tr = Transitions::default();
        tr.0[prop::OPACITY] = Some(lin);
        let mut a = NodeAnim::new(1, look(1.0, 100.0), None, 0.0);
        assert_eq!(a.step(0.0), (false, false), "first laid out: no transition");
        a.retarget(look(0.0, 100.0), Some(&tr), 1.0);
        assert_eq!(a.step(1.5), (true, false));
        assert!(near(a.out.opacity(), 0.5));
        // (turned back halfway: from 0.5, not from 0)
        a.retarget(look(1.0, 100.0), Some(&tr), 1.5);
        a.step(2.0);
        assert!(near(a.out.opacity(), 0.75), "{}", a.out.opacity());
        assert_eq!(a.step(3.0), (false, false));
        assert!(near(a.out.opacity(), 1.0));
        // (a property its transition does not name changes at once; a size eases, laid out as it does)
        a.retarget(look(0.2, 200.0), Some(&tr), 3.0);
        a.step(3.0);
        assert!(near(a.out.size()[0].unwrap(), 200.0));
        tr.0[prop::SIZE] = Some(lin);
        a.retarget(look(0.2, 300.0), Some(&tr), 4.0);
        assert_eq!(a.step(4.25), (true, true));
        assert!(near(a.sizing().unwrap()[0].unwrap(), 225.0));
        assert_eq!(a.sizing().unwrap()[1], None, "an axis that is no length of px");
    }

    #[test]
    fn an_enter_plays_over_the_values() {
        let m =
            motion(&json!({ "opacity": 0, "scale": 0.5, "duration": 1, "easing": "linear" }), "enter", false).unwrap();
        let mut a = NodeAnim::new(1, look(0.8, 10.0), Some(&m), 0.0);
        assert!(near(a.out.opacity(), 0.0) && near(a.out.scale(), 0.5));
        a.step(0.5);
        assert!(near(a.out.opacity(), 0.4) && near(a.out.scale(), 0.75));
        assert_eq!(a.step(1.0), (false, false));
        assert!(near(a.out.opacity(), 0.8) && near(a.out.scale(), 1.0));
    }
}
