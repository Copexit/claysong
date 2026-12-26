//! Shadow resolution and steady sun shadows near Hero (the hook sites
//! `shadow.cascadeSize`, `shadow.fitBasis` and `shadow.fitBox`).
//!
//! **Shadow resolution**: the sun's cascades at the game's own larger sizes. At the quality level the game runs at,
//! its table holds 1600 (the size it uses) and 2200 (the largest of that level's entries); 3072 is its highest
//! level's. Only the sun's shadow object is changed, and the size is raised, never lowered, so a frame where the game
//! asks for more keeps the game's. Nothing is written to the game's memory: Game's gives the game's size again from
//! the next frame.
//!
//! **Steady sun shadows**: every frame the game refits each cascade to the view: a light basis whose sideways axis
//! follows the camera's direction, then the tightest box around the cascade's slice of the view, in that basis.
//! Turning the camera turns the shadow map under the scene, and walking slides and resizes the box by fractions of a
//! texel, so the edges of thin shadows near Hero (fences, chains, ivy, grass) shimmer and crawl. For the nearest
//! cascade (the slice from 0.1 m to about 10 m) [`SteadyFit`] makes:
//!
//! - the basis fixed in the world, whichever way the camera looks: row 2 is the sun's direction as the game made it
//!   (its origin too, so the depth range is the game's), and rows 0 and 1 are carried from one fit to the next by the
//!   smallest turn that follows the sun. Rows rebuilt from the world's up each fit would spin about the sun as its
//!   bearing changes, sliding the map under the scene twice as fast as the game's own fit while Hero stands still.
//!   Rows 0 and 1 measure from an anchor, a point in the world kept at the middle of the slice's depth along the view,
//!   which follows by whole texels along rows 0 and 1 and freely along the sun's direction, so its moves don't move
//!   the map's texels. When the sun jumps (more than a degree between two fits), rows 0 and 1 start again from the
//!   world's up;
//! - the box a square of one size, which holds the slice's bounding sphere and so the slice whichever way the camera
//!   turns. It grows at once when the slice needs more, and shrinks only once it has needed a fifth less for a second
//!   and a half (90 fits);
//! - its centre on whole texels of the map, so the map's texels stay on the same places in the world.
//!
//! The game fits cascade 0's box from two places, on whichever worker thread, so the box hook needs nothing from the
//! basis hook's call: it acts on a cascade whose rows 0 and 1 are exactly the ones the basis hook last stored. The box
//! holds the game's own, so every caster and receiver the game's fit covered is still covered. The other cascades and
//! every other light keep the game's fit. Only on Shadow resolution Highest by default (a map of 3072 texels or more):
//! the square is larger than the game's box standing still, and at 1600 texels thin shadows are visibly softer.

#![allow(clippy::float_cmp, reason = "the fit compares the game's floats exactly: its own rows, its own warp")]

use guest::GuestCtx;

use crate::layout;
use crate::wide::ResSwitch;
use game_core::mem;

/// The Shadow resolution row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShadowRes {
    /// The game's size.
    #[default]
    Game,
    /// The largest of the running level's entries, 2200.
    High,
    /// The game's highest level's, 3072.
    Highest,
}

impl ShadowRes {
    /// The row's choice (0 Game, 1 High, 2 Highest): anything else is the game's.
    #[must_use]
    pub fn from_choice(v: i32) -> Self {
        match v {
            1 => ShadowRes::High,
            2 => ShadowRes::Highest,
            _ => ShadowRes::Game,
        }
    }

    /// The size the sun's cascades are raised to, `None` for the game's.
    #[must_use]
    pub fn size(self) -> Option<u32> {
        match self {
            ShadowRes::Game => None,
            ShadowRes::High => Some(layout::SIZE_HIGH),
            ShadowRes::Highest => Some(layout::SIZE_HIGHEST),
        }
    }
}

/// The size `shadow.cascadeSize` gives the sun's cascades.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CascadeSize {
    /// Raised to at least this, never lowered: a frame where the game asks for more keeps the game's.
    Raise(u32),
    /// This, whatever the game asks (`HOS_SHADOW_RES=<texels>`).
    Set(u32),
}

impl CascadeSize {
    /// The size for the row's resolution, `HOS_SHADOW_RES` and the size past 3072 the render targets' pool has room
    /// for (`granted`, 0 for none; host/nn_applet.c), `None` for the game's. Highest takes the room: none at 16:9 (3072), more
    /// on a wider picture ([`crate::wide`]); with none (the pool already near its 900 MB) it stays 3072.
    #[must_use]
    pub fn of(res: ShadowRes, switch: ResSwitch, granted: u32) -> Option<Self> {
        if let ResSwitch::Forced(n) = switch {
            return Some(CascadeSize::Set(n));
        }
        let size = res.size()?;
        let wide = res == ShadowRes::Highest && switch != ResSwitch::Off && granted > size;
        Some(CascadeSize::Raise(if wide { granted } else { size }))
    }
}

/// `shadow.cascadeSize`'s logic (`hos_game_shadow`): the sun's shadow object's (x19) rounded size in w23 made the
/// size's.
pub fn cascade_size(g: &mut GuestCtx<'_>, size: Option<CascadeSize>) {
    let Some(size) = size else { return };
    let shadow = g.x(layout::SHADOW_REG);
    if shadow == 0 || mem::read::<u64>(shadow, 0) != Some(layout::SUN_SHADOW_VTABLE) {
        return;
    }
    match size {
        CascadeSize::Set(n) => g.set_x(layout::SIZE_REG, u64::from(n)),
        CascadeSize::Raise(n) if g.w(layout::SIZE_REG) < n => g.set_x(layout::SIZE_REG, u64::from(n)),
        CascadeSize::Raise(_) => {}
    }
}

/// The pointer at `at` when the object it points to has `vtable`.
fn linked(at: u64, vtable: u64) -> Option<u64> {
    let o = mem::read_ptr(at, 0)?;
    (mem::read::<u64>(o, 0) == Some(vtable)).then_some(o)
}

/// `n` floats from `base + off`, `None` when any cannot be read.
fn floats<const N: usize>(base: u64, off: u64) -> Option<[f32; N]> {
    let mut out = [0f32; N];
    for (i, v) in out.iter_mut().enumerate() {
        *v = mem::read::<f32>(base, off + 4 * i as u64)?;
    }
    Some(out)
}

/// The sun's shadow object and its view (the one its cascades hang from). Guest memory alone.
fn sun_and_view() -> Option<(u64, u64)> {
    let scene = linked(layout::SCENE_SLOT, layout::SCENE_VTABLE)?;
    let renderer = linked(layout::SCENE_RENDERER.addr(scene)?, layout::RENDERER_VTABLE)?;
    let sun = linked(layout::RENDERER_SUN.addr(renderer)?, layout::SUN_SHADOW_VTABLE)?;
    let state = layout::SUN_STATE.read_ptr(sun)?;
    Some((sun, layout::STATE_VIEW.read_ptr(state)?))
}

/// The sun's view, `None` when there is none (`split_sun_view`). Guest memory alone.
#[must_use]
pub fn sun_view() -> Option<u64> {
    sun_and_view().map(|(_, view)| view)
}

/// The map's size (texels a side) when `cascade` is the sun's cascade 0 on the plain orthographic path, else `None`
/// (`sun_cascade0`). Guest memory alone: no fit's state.
#[must_use]
pub fn sun_cascade0(cascade: u64) -> Option<u32> {
    if cascade == 0 {
        return None;
    }
    let (sun, view) = sun_and_view()?;
    if layout::VIEW_CASCADE0.read(view)? != cascade {
        return None; // (the sun's view, its cascade 0)
    }
    // (the warp after the basis: none but the depth axis's sign, as the nearest cascade has)
    const PLAIN: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    let warp: [f32; 16] = floats(cascade, layout::CASCADE_WARP)?;
    if warp != PLAIN {
        return None;
    }
    let size = layout::SUN_MAP_SIZE.read(sun)?;
    ((64..=16384).contains(&size) && size % 2 == 0).then_some(size)
}

/// The slice's bounding sphere from its near and far distances and the view's projection scales (`slice_sphere`):
/// `(radius, along)`, how far along the view axis its centre is (at the far plane when that is where its middle
/// falls). `None` when they don't make a slice.
#[must_use]
pub fn slice_sphere(near: f64, far: f64, p00: f64, p11: f64) -> Option<(f64, f64)> {
    if !(far > near && near >= 0.0 && far < 1e4 && p00 > 1e-3 && p11 > 1e-3) {
        return None;
    }
    let k2 = 1.0 / (p00 * p00) + 1.0 / (p11 * p11);
    let mid = 0.5 * (near + far) * (1.0 + k2);
    Some(if mid >= far { (far * k2.sqrt(), far) } else { (((far - mid) * (far - mid) + far * far * k2).sqrt(), mid) })
}

/// A cascade's slice sphere as the game holds it (`+0x144` near, `+0x154` far, the projection at `+0x318`).
#[must_use]
pub fn cascade_sphere(cascade: u64) -> Option<(f64, f64)> {
    slice_sphere(
        f64::from(layout::CASCADE_NEAR.read(cascade)?),
        f64::from(layout::CASCADE_FAR.read(cascade)?),
        f64::from(layout::CASCADE_P00.read(cascade)?),
        f64::from(layout::CASCADE_P11.read(cascade)?),
    )
}

/// The slice's bounds at `shadow.fitBox`, in the light's basis: min x (s5), max x (s4), min y (s2), max y (s3).
#[must_use]
pub fn fit_box_bounds(g: &GuestCtx<'_>) -> [f32; 4] {
    layout::FIT_BOX_VREGS.map(|r| g.vreg_f32(r))
}

/// Writes the bounds back, as whole registers (the rest of each zeroed).
pub fn set_fit_box_bounds(g: &mut GuestCtx<'_>, b: [f32; 4]) {
    for (r, v) in layout::FIT_BOX_VREGS.into_iter().zip(b) {
        g.set_vreg_f32(r, v);
    }
}

/// Where the steady fit runs: Steady sun shadows' choice (`shadow_steady_fit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FitMode {
    /// Off: the game's fit at every size, as shipped.
    Off,
    /// With Highest: the steady fit on Shadow resolution Highest only (the default).
    #[default]
    Highest,
    /// Always: the steady fit at every size.
    Always,
}

/// The smallest map the steady fit runs at by default: Shadow resolution Highest's.
pub const FIT_MIN_SIZE: u32 = 3072;
/// The cosine of a degree: a bigger turn of the sun between two fits starts the rows afresh.
pub const FIT_RESET: f64 = 0.99985;

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// What the steady fit keeps between cascade 0's fits.
///
/// The game fits cascade 0's basis and box on whichever worker thread; a trace showed one fit after another, never
/// two at once, but nothing in the game promises it. So its user keeps it behind a lock it holds for each hook's call
/// (after [`sun_cascade0`], which reads guest memory alone: the other cascades and lights never take the lock).
#[derive(Debug, Clone, Default)]
pub struct SteadyFit {
    /// The box's half size kept, in the light's units (metres); 0 before the first fit.
    held: f64,
    /// Fits in a row that could have used a box a fifth smaller.
    under: u32,
    /// The point rows 0 and 1 measure from (metres, world).
    anchor: [f64; 3],
    /// Rows 0 and 1, carried from fit to fit.
    axes: [[f64; 3]; 2],
    /// Row 2 at the last fit.
    sun_was: [f64; 3],
    /// `axes`, `sun_was` and `anchor` hold a fit (not before the first, nor after the sun overhead).
    carried: bool,
    /// Rows 0 and 1 with their origins, as the basis hook last stored them.
    stored: Option<[[f32; 4]; 2]>,
    /// The map's size at cascade 0's last fit, steady or not; 0 before the first.
    size_was: u32,
}

/// What a fit asks its user to log (its lines).
#[derive(Debug, Clone, PartialEq)]
pub enum FitNote {
    /// A new map size: whether the fit is kept steady at it (Highest mode only).
    Size {
        /// The map's size.
        size: u32,
        /// Steady at it.
        steady: bool,
    },
    /// The box's size changed: its side in metres, at the map's size.
    Side {
        /// The side, metres.
        metres: f64,
        /// The map's size.
        size: u32,
    },
}

impl FitNote {
    /// The log line.
    #[must_use]
    pub fn line(&self) -> String {
        match self {
            FitNote::Size { size, steady: true } => {
                format!("shadow: the sun's nearest cascade is kept steady ({size} texels)")
            }
            FitNote::Size { size, steady: false } => format!(
                "shadow: the sun's nearest cascade keeps the game's fit below Shadow resolution Highest ({size} texels)"
            ),
            FitNote::Side { metres, size } => {
                format!("shadow: the sun's nearest cascade is {metres:.1} m a side ({size} texels)")
            }
        }
    }
}

impl SteadyFit {
    /// Nothing fitted yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The map's size when the steady fit runs at it, else `None` (the game's fit). A new size starts the fit afresh.
    fn fit_size(&mut self, size: u32, mode: FitMode, notes: &mut Vec<FitNote>) -> Option<u32> {
        if mode == FitMode::Off {
            return None;
        }
        if size != self.size_was {
            // (a new size, Shadow resolution changed: the fit starts afresh, the game's below Highest)
            self.held = 0.0;
            self.under = 0;
            self.carried = false;
            self.stored = None;
            if mode == FitMode::Highest {
                notes.push(FitNote::Size { size, steady: size >= FIT_MIN_SIZE });
            }
            self.size_was = size;
        }
        (mode == FitMode::Always || size >= FIT_MIN_SIZE).then_some(size)
    }

    /// `shadow.fitBasis` (`hos_shadow_fit_basis`), after the game's light basis for the sun's cascade 0 (`size` from
    /// [`sun_cascade0`]): its rows 0 and 1 become the carried ones, measured from the anchor. What to log, in order.
    pub fn basis(&mut self, cascade: u64, size: u32, mode: FitMode) -> Vec<FitNote> {
        let mut notes = Vec::new();
        if let Some(size) = self.fit_size(size, mode, &mut notes) {
            self.fit_basis(cascade, size);
        }
        notes
    }

    /// `shadow.fitBox` (`hos_shadow_fit_box`): the slice's bounds `b` (`{min x, max x, min y, max y}`) made the steady
    /// square when the sun's cascade 0 (`size` from [`sun_cascade0`]) has the basis hook's rows. Whether `b` changed,
    /// and what to log.
    pub fn fit_box(&mut self, cascade: u64, size: u32, mode: FitMode, b: &mut [f32; 4]) -> (bool, Vec<FitNote>) {
        let mut notes = Vec::new();
        let changed = match self.fit_size(size, mode, &mut notes) {
            Some(size) => self.square(cascade, size, b, &mut notes),
            None => false,
        };
        (changed, notes)
    }

    fn fit_basis(&mut self, cascade: u64, size: u32) {
        let Some(row2) = floats::<3>(cascade, layout::CASCADE_BASIS + 0x20) else { return };
        let mut z = row2.map(f64::from);
        let zl = dot(z, z);
        if zl.is_nan() || (zl - 1.0).abs() > 1e-3 {
            return; // (row 2 isn't the sun's direction)
        }
        z = z.map(|v| v / zl.sqrt());
        // (the middle of the slice's depth along the view, in the world: the camera's eye and its forward (-Z) from
        // its view, three rows of four)
        let (Some(nr), Some(fr)) = (layout::CASCADE_NEAR.read(cascade), layout::CASCADE_FAR.read(cascade)) else {
            return;
        };
        let (nr, fr) = (f64::from(nr), f64::from(fr));
        if !(fr > nr && nr >= 0.0 && fr < 1e4) {
            return;
        }
        let Some(v) = floats::<12>(cascade, layout::CASCADE_VIEW) else { return };
        let v = v.map(f64::from);
        let mut target = [0f64; 3];
        for (j, t) in target.iter_mut().enumerate() {
            *t = -(v[j] * v[3] + v[4 + j] * v[7] + v[8 + j] * v[11]) - v[8 + j] * 0.5 * (nr + fr);
            if t.is_nan() || t.abs() >= 1e6 {
                return;
            }
        }
        let turn = dot(self.sun_was, z);
        let fresh = !self.carried || turn.is_nan() || turn < FIT_RESET;
        let x = if fresh {
            // (level: the world's up (Y) x the sun)
            let h = z[0] * z[0] + z[2] * z[2];
            if h.is_nan() || h <= 1e-4 {
                self.carried = false; // (the sun straight overhead: the game's basis)
                return;
            }
            [z[2] / h.sqrt(), 0.0, -z[0] / h.sqrt()]
        } else {
            // (row 0 turned as the sun turned, about the axis square to both (Rodrigues), then kept square to it)
            let mut k = cross(self.sun_was, z);
            let sn = dot(k, k).sqrt();
            let mut x = self.axes[0];
            if sn > 1e-12 {
                k = k.map(|c| c / sn);
                let kx = cross(k, x);
                let kd = dot(k, x);
                for j in 0..3 {
                    x[j] = x[j] * turn + kx[j] * sn + k[j] * kd * (1.0 - turn);
                }
            }
            let xz = dot(x, z);
            for j in 0..3 {
                x[j] -= xz * z[j];
            }
            let xl = dot(x, x).sqrt();
            if xl.is_nan() || xl <= 0.5 {
                self.carried = false;
                return;
            }
            x.map(|c| c / xl)
        };
        let y = cross(z, x);
        #[allow(clippy::cast_possible_truncation, reason = "the game's rows are floats")]
        let rows: [[f32; 3]; 2] = [x.map(|c| c as f32), y.map(|c| c as f32)];
        self.axes = [x, y];
        self.sun_was = z;
        // (the anchor follows the slice's middle: along rows 0 and 1 by whole texels of the map, so the map's texels
        // stay where they were, and along the sun's row all the way, which moves no texel)
        if fresh || self.held <= 0.0 {
            self.anchor = target;
        } else {
            let d = [target[0] - self.anchor[0], target[1] - self.anchor[1], target[2] - self.anchor[2]];
            let texel = 2.0 * self.held / f64::from(size);
            for row in &rows {
                let r = row.map(f64::from);
                let s = (dot(r, d) / texel + 0.5).floor() * texel;
                for (a, c) in self.anchor.iter_mut().zip(r) {
                    *a += s * c;
                }
            }
            let s = dot(z, d);
            for (a, c) in self.anchor.iter_mut().zip(z) {
                *a += s * c;
            }
        }
        self.carried = true;
        let mut stored = [[0f32; 4]; 2];
        for (k, row) in rows.iter().enumerate() {
            let mut t = 0f64;
            for j in 0..3 {
                stored[k][j] = row[j];
                t -= f64::from(row[j]) * self.anchor[j];
            }
            #[allow(clippy::cast_possible_truncation, reason = "the game's origin is a float")]
            {
                stored[k][3] = t as f32;
            }
            for (j, v) in stored[k].iter().enumerate() {
                let _ = mem::write::<f32>(cascade, layout::CASCADE_BASIS + 16 * k as u64 + 4 * j as u64, *v);
            }
        }
        self.stored = Some(stored);
    }

    fn square(&mut self, cascade: u64, size: u32, b: &mut [f32; 4], notes: &mut Vec<FitNote>) -> bool {
        let Some(stored) = self.stored else { return false };
        for (k, row) in stored.iter().enumerate() {
            let Some(now) = floats::<4>(cascade, layout::CASCADE_BASIS + 16 * k as u64) else { return false };
            if now != *row {
                return false; // (the game's basis: its box)
            }
        }
        let Some((r, _along)) = cascade_sphere(cascade) else { return false };
        if !(b[1] >= b[0] && b[3] >= b[2]) {
            return false;
        }
        let need = r.max(f64::from(b[1] - b[0]) * 0.5).max(f64::from(b[3] - b[2]) * 0.5);
        let q = (need * 1.01 / 0.5).ceil() * 0.5; // (half-metre steps, a little room)
        if !(q > 0.0 && q < 1e4) {
            return false;
        }
        if q > self.held {
            self.held = q;
            self.under = 0;
            notes.push(FitNote::Side { metres: 2.0 * self.held, size });
        } else if q <= self.held * 0.8 {
            self.under += 1;
            if self.under >= 90 {
                self.held = q;
                self.under = 0;
                notes.push(FitNote::Side { metres: 2.0 * self.held, size });
            }
        } else {
            self.under = 0;
        }
        let texel = 2.0 * self.held / f64::from(size);
        let cx = (0.5 * f64::from(b[0] + b[1]) / texel + 0.5).floor() * texel;
        let cy = (0.5 * f64::from(b[2] + b[3]) / texel + 0.5).floor() * texel;
        #[allow(clippy::cast_possible_truncation, reason = "the game's bounds are floats")]
        {
            *b = [(cx - self.held) as f32, (cx + self.held) as f32, (cy - self.held) as f32, (cy + self.held) as f32];
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    #[test]
    fn the_size_is_raised_never_lowered() {
        fake::reset();
        fake::map(0x9000_0000, 0x10);
        fake::write_u64(0x9000_0000, layout::SUN_SHADOW_VTABLE);
        let mut raw = guest::Ctx::zeroed();
        raw.x[19] = 0x9000_0000;
        raw.x[23] = 1600;
        let mut g = GuestCtx::new(&mut raw);
        let menu = |r| CascadeSize::of(r, ResSwitch::Menu, 0);
        cascade_size(&mut g, menu(ShadowRes::Game));
        assert_eq!(g.w(23), 1600);
        cascade_size(&mut g, menu(ShadowRes::High));
        assert_eq!(g.w(23), 2200);
        g.set_x(23, 4000);
        cascade_size(&mut g, menu(ShadowRes::Highest));
        assert_eq!(g.w(23), 4000, "the game asked for more");
        assert_eq!(ShadowRes::from_choice(3), ShadowRes::Game);
        // (HOS_SHADOW_RES=<texels>: that size, whatever the row or the game asks; not on another object)
        for r in [ShadowRes::Game, ShadowRes::High, ShadowRes::Highest] {
            for asked in [1600, 3072, 8000] {
                g.set_x(23, asked);
                cascade_size(&mut g, CascadeSize::of(r, ResSwitch::Forced(4104), 0));
                assert_eq!(g.w(23), 4104);
            }
        }
        g.set_x(19, 0x9000_0008);
        g.set_x(23, 1600);
        cascade_size(&mut g, CascadeSize::of(ShadowRes::Highest, ResSwitch::Forced(4104), 0));
        assert_eq!(g.w(23), 1600, "another object");
    }

    #[test]
    fn highest_takes_the_pools_room() {
        let of = CascadeSize::of;
        for (granted, want) in [(4096, 4096), (4512, 4512), (5120, 5120), (0, 3072)] {
            assert_eq!(of(ShadowRes::Highest, ResSwitch::Menu, granted), Some(CascadeSize::Raise(want)));
            assert_eq!(of(ShadowRes::Highest, ResSwitch::Bad, granted), Some(CascadeSize::Raise(want)));
        }
        assert_eq!(of(ShadowRes::Highest, ResSwitch::Off, 5120), Some(CascadeSize::Raise(3072)), "HOS_SHADOW_RES=0");
        assert_eq!(of(ShadowRes::High, ResSwitch::Menu, 5120), Some(CascadeSize::Raise(2200)), "High unchanged");
        assert_eq!(of(ShadowRes::Game, ResSwitch::Menu, 5120), None, "Game's unchanged");
    }

    #[test]
    fn the_slice_sphere_holds_the_slice() {
        assert_eq!(slice_sphere(1.0, 1.0, 1.0, 1.0), None, "no depth");
        assert_eq!(slice_sphere(0.1, 10.0, 0.0, 1.0), None, "no projection");
        let (r, along) = slice_sphere(0.1, 10.0, 1.0, 1.7).expect("a slice");
        assert!(along <= 10.0 && r >= (10.0 - along), "{r} {along}");
        // (the far corners are on the sphere: r^2 = (far - along)^2 + far^2 k2 when the centre is inside)
        let k2 = 1.0 + 1.0 / (1.7 * 1.7);
        assert!(((10.0 - along).powi(2) + 100.0 * k2 - r * r).abs() < 1e-9);
    }

    #[test]
    fn below_highest_the_games_fit_is_kept() {
        let mut f = SteadyFit::new();
        let mut notes = Vec::new();
        assert_eq!(f.fit_size(1600, FitMode::Highest, &mut notes), None);
        assert_eq!(notes, [FitNote::Size { size: 1600, steady: false }]);
        assert_eq!(f.fit_size(1600, FitMode::Always, &mut Vec::new()), Some(1600));
        assert_eq!(f.fit_size(3072, FitMode::Off, &mut Vec::new()), None);
    }

    #[test]
    fn the_basis_is_level_and_the_box_square_on_whole_texels() {
        fake::reset();
        let c = 0x9000_0000u64;
        fake::map(c, 0x400);
        let put = |off: u64, v: &[f32]| {
            for (i, x) in v.iter().enumerate() {
                fake::write_u32(c + off + 4 * i as u64, x.to_bits());
            }
        };
        // (the sun straight down a slope: row 2 its direction; the view at the origin looking along -Z)
        let s = 0.5f32.sqrt();
        put(layout::CASCADE_BASIS + 0x20, &[s, -s, 0.0, 0.0]);
        put(layout::CASCADE_NEAR.offset(), &[0.1]);
        put(layout::CASCADE_FAR.offset(), &[10.0]);
        put(layout::CASCADE_P00.offset(), &[1.0]);
        put(layout::CASCADE_P11.offset(), &[1.7]);
        put(layout::CASCADE_VIEW, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        let mut f = SteadyFit::new();
        assert_eq!(f.basis(c, 3072, FitMode::Highest), [FitNote::Size { size: 3072, steady: true }]);
        let row0: [f32; 4] = floats(c, layout::CASCADE_BASIS).expect("row 0");
        assert!(row0[1].abs() < 1e-6, "level: no up in row 0");
        let mut b = [-3.0f32, 2.0, -1.0, 1.5];
        let (changed, notes) = f.fit_box(c, 3072, FitMode::Highest, &mut b);
        assert!(changed);
        assert!(matches!(notes.as_slice(), [FitNote::Side { .. }]));
        assert!(((b[1] - b[0]) - (b[3] - b[2])).abs() < 1e-4, "a square");
        let texel = f64::from(b[1] - b[0]) / 3072.0;
        let cx = f64::from(b[0] + b[1]) * 0.5;
        assert!(((cx / texel) - (cx / texel).round()).abs() < 1e-3, "its centre on a whole texel");
        // (the game's own basis again: its box)
        put(layout::CASCADE_BASIS, &[1.0]);
        let mut b2 = [-3.0f32, 2.0, -1.0, 1.5];
        assert!(!f.fit_box(c, 3072, FitMode::Highest, &mut b2).0);
    }
}
