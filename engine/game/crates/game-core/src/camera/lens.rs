//! The gameplay lens: camera zero's vertical angle at the hook site `camera.lens`, scaled by the mods' field-of-view
//! factors (`claysong/camera`'s `setFovScale`), told to a mod's camera, and an override's angle put in its place.
//!
//! The site is after the camera update loads its vertical angle into s0, before the game builds its projection
//! (including the cached half-angle tangent CPU culling uses). Only camera zero's gameplay view is changed, and not
//! during an event: event cameras keep their authored angle; portraits, reflections and the UI are left alone. The
//! source camera is never written: zooms still vary with the game, each update starts from its own angle, and a
//! factor of 1 gives the game's back at the next update.
//!
//! The factor is the product of every running mod's (the API composes them on the main thread, [`compose`]) and is
//! read here with one relaxed load: the core's engine callback on `camera.lens` applies it, so no mod's code runs on
//! the game's threads for it.

use core::sync::atomic::{AtomicU32, Ordering};

use guest::GuestCtx;

use crate::layout::camera::lens as layout;
use crate::mem;

/// The mods' factor on the gameplay angle, an f32's bits (1.0: the game's angle).
static SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// The factor on the gameplay angle from the next camera update on (the API's, composed: [`compose`]); one that is not
/// finite and above 0 is 1 (the game's angle).
pub fn set_scale(k: f32) {
    let k = if k.is_finite() && k > 0.0 { k } else { 1.0 };
    SCALE.store(k.to_bits(), Ordering::Relaxed);
}

/// The factor on the gameplay angle now (1: the game's).
#[must_use]
pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

/// The mods' factors as the one the site applies: their product, as an f32 (1 with none).
#[must_use]
pub fn compose(factors: impl IntoIterator<Item = f64>) -> f32 {
    #[allow(clippy::cast_possible_truncation, reason = "the site's angle is an f32: its factor is one")]
    let k = factors.into_iter().product::<f64>() as f32;
    k
}

/// Whether `camera` builds the gameplay view: its view is a `sead::LookAtCamera`, the view CameraMgr's camera zero
/// supplies (the same ownership check as the free camera's), and no event runs.
#[must_use]
pub fn is_gameplay_camera(camera: u64) -> bool {
    let Some(views) = layout::CAMERA_VIEWS.read_ptr(camera) else { return false };
    let Some(view) = layout::VIEWS_FIRST.read_ptr(views) else { return false };
    if mem::read::<u64>(view, 0) != Some(layout::LOOK_AT_CAMERA_VTABLE) {
        return false;
    }
    if main_camera_view() != Some(view) {
        return false;
    }
    crate::state::event() != Some(true)
}

/// The view CameraMgr's first camera builds, `None` when there is no manager or no camera.
#[must_use]
pub fn main_camera_view() -> Option<u64> {
    let holder = mem::read_ptr(layout::CAMERA_MGR_HOLDER, 0)?;
    let manager = mem::read_ptr(holder, 0)?;
    if layout::CAMERA_MGR_COUNT.read(manager)? == 0 {
        return None;
    }
    let cameras = layout::CAMERA_MGR_CAMERAS.read_ptr(manager)?;
    let first = mem::read_ptr(cameras, 0)?;
    layout::CAMERA_VIEW.read_ptr(first)
}

/// Whether `angle` is a lens the site changes: finite, above 0, below pi.
#[must_use]
pub fn is_lens(angle: f32) -> bool {
    angle.is_finite() && angle > 0.0 && angle < layout::ANGLE_PI
}

/// The game's angle times the factor, kept within 5 to 140 degrees even during an extreme zoom.
#[must_use]
pub fn scaled(angle: f32, k: f32) -> f32 {
    (angle * k).clamp(layout::ANGLE_MIN, layout::ANGLE_MAX)
}

/// The angle a lens of `angle` (radians) is drawn with at the factor `k`: `None` when it is none the site changes
/// (the fake game's camera uses it as the site does).
#[must_use]
pub fn angle_at(angle: f32, k: f32) -> Option<f32> {
    (is_lens(angle) && k != 1.0).then(|| scaled(angle, k))
}

/// `camera.lens`'s logic, the core's engine callback there: the vertical angle in s0 of camera zero's gameplay view
/// (the camera in x19) becomes the game's times the mods' factor ([`scale`]); a mod's camera hears it, and an
/// override's angle takes its place (and its near plane the projection's, x20). s0 is written only when it changes.
pub fn lens(g: &mut GuestCtx<'_>) {
    lens_by(g, scale());
}

/// [`lens`] at the factor `k`.
pub fn lens_by(g: &mut GuestCtx<'_>, k: f32) {
    // (a mod's camera: with no mod watching, one relaxed load)
    let mods = super::active();
    let camera = g.x(layout::CAMERA_REG);
    #[allow(clippy::float_cmp, reason = "1 exactly is the game's angle: no factor set")]
    let plain = k == 1.0;
    if (plain && !mods) || camera == 0 || !is_gameplay_camera(camera) {
        return;
    }
    if mods {
        // (a rig's near plane, written into the projection the site's next instruction stores the angle in)
        super::near_hook(g.x(crate::layout::camera::LENS_PROJECTION_REG));
    }
    let mut angle = g.vreg_f32(layout::ANGLE_VREG);
    if !is_lens(angle) {
        return;
    }
    if !plain {
        angle = scaled(angle, k);
    }
    // (a mod's camera.override with a field of view puts its own here, 5 to 140 degrees already)
    let replaced = if mods { super::fov_hook(angle) } else { None };
    if let Some(theirs) = replaced {
        angle = theirs;
    }
    if mods {
        // (what an override's lens tells the gameplay projection's rows by at the jitter sites)
        super::lens_angle(angle);
    }
    if replaced.is_none() && plain {
        return; // (only seen: the register is the game's, untouched)
    }
    g.set_vreg_f32(layout::ANGLE_VREG, angle);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::{Location, fake as locations};
    use host_sys::fake;

    /// The field-of-view percentages a slider of 50 to 150 in steps of 5 gives.
    fn percents() -> impl Iterator<Item = i32> {
        (50..=150).step_by(5)
    }

    #[test]
    fn a_percentage_over_100_is_the_f32_factor_the_c_had() {
        for p in percents() {
            #[allow(clippy::cast_precision_loss, reason = "50 to 150: exact")]
            let c = p as f32 / 100.0;
            assert_eq!(compose([f64::from(p) / 100.0]).to_bits(), c.to_bits(), "{p}%");
        }
        assert_eq!(compose([]), 1.0);
        assert!((compose([1.5, 0.5]) - 0.75).abs() < f32::EPSILON, "several mods' factors multiply");
    }

    #[test]
    fn a_factor_that_is_no_factor_is_the_games() {
        for k in [f32::NAN, f32::INFINITY, 0.0, -1.0] {
            set_scale(k);
            assert_eq!(scale(), 1.0, "{k}");
        }
        set_scale(1.25);
        assert_eq!(scale(), 1.25);
        set_scale(1.0);
    }

    #[test]
    fn the_scaled_angle_stays_a_lens() {
        assert!(!is_lens(f32::NAN));
        assert!(!is_lens(0.0));
        assert!(!is_lens(3.2));
        assert!((scaled(1.0, 1.2) - 1.2).abs() < 1e-6);
        assert_eq!(scaled(2.4, 1.5), layout::ANGLE_MAX, "140 degrees at most");
        assert_eq!(scaled(0.1, 0.5), layout::ANGLE_MIN, "5 at least");
        assert_eq!(angle_at(1.0, 1.0), None);
        assert_eq!(angle_at(f32::NAN, 1.5), None);
        assert_eq!(angle_at(1.0, 1.5), Some(1.5));
    }

    /// The made-up world of one camera update: camera zero's gameplay view, no event. The camera's address and the
    /// addresses of the links a test may break.
    pub(crate) struct World {
        pub(crate) camera: u64,
        pub(crate) views: u64,
        pub(crate) view: u64,
        pub(crate) holder: u64,
        pub(crate) mgr: u64,
        pub(crate) cameras: u64,
        pub(crate) zero: u64,
        pub(crate) events: u64,
    }

    /// The event manager's holder in the made-up world.
    pub(crate) const EVENT_MGR_HOLDER: u64 = 0x84c9_e090;
    /// EventMgr's event, in it.
    pub(crate) const EVENT_ACTIVE: u64 = 0x68;

    pub(crate) fn world() -> World {
        fake::reset();
        locations::reset();
        locations::set(Location::state_eventMgr, EVENT_MGR_HOLDER);
        let heap = 0x9000_0000;
        fake::map(heap, 0x1000);
        fake::map(layout::CAMERA_MGR_HOLDER, 8);
        fake::map(EVENT_MGR_HOLDER, 8);
        let (camera, views, view, mgr, cameras, zero, holder, events) =
            (heap, heap + 0x100, heap + 0x200, heap + 0x300, heap + 0x400, heap + 0x500, heap + 0x800, heap + 0x900);
        fake::write_u64(camera + layout::CAMERA_VIEWS.offset(), views);
        fake::write_u64(views + layout::VIEWS_FIRST.offset(), view);
        fake::write_u64(view, layout::LOOK_AT_CAMERA_VTABLE);
        fake::write_u64(layout::CAMERA_MGR_HOLDER, holder);
        fake::write_u64(holder, mgr);
        fake::write_u32(mgr + layout::CAMERA_MGR_COUNT.offset(), 1);
        fake::write_u64(mgr + layout::CAMERA_MGR_CAMERAS.offset(), cameras);
        fake::write_u64(cameras, zero);
        fake::write_u64(zero + layout::CAMERA_VIEW.offset(), view);
        fake::write_u64(EVENT_MGR_HOLDER, heap + 0xa00);
        fake::write_u64(heap + 0xa00, events);
        World { camera, views, view, holder, mgr, cameras, zero, events }
    }

    /// V0 after one update of `camera` at the factor `k` from `angle`, V0's other bits set as the game leaves them.
    pub(crate) fn v0_after(camera: u64, k: f32, angle: f32) -> [u64; 2] {
        let mut raw = guest::Ctx::zeroed();
        raw.x[layout::CAMERA_REG] = camera;
        raw.vreg[layout::ANGLE_VREG] = game(angle);
        lens_by(&mut GuestCtx::new(&mut raw), k);
        raw.vreg[layout::ANGLE_VREG]
    }

    pub(crate) fn game(angle: f32) -> [u64; 2] {
        [0x5a5a_5a5a_0000_0000 | u64::from(angle.to_bits()), 7]
    }

    fn angle_of(v: [u64; 2]) -> f32 {
        f32::from_bits(v[0] as u32)
    }

    #[test]
    fn only_camera_zeros_look_at_view_is_the_gameplay_camera() {
        let w = world();
        assert!(is_gameplay_camera(w.camera));
        fake::write_u64(w.holder, 0);
        assert!(!is_gameplay_camera(w.camera), "no camera manager");
        let w = world();
        fake::write_u64(w.zero + layout::CAMERA_VIEW.offset(), w.view + 8);
        assert!(!is_gameplay_camera(w.camera), "another camera's view");
    }

    #[test]
    fn the_factor_scales_the_gameplay_angle() {
        let w = world();
        let [lo, hi] = v0_after(w.camera, 1.2, 1.0);
        assert_eq!(f32::from_bits(lo as u32), 1.2);
        assert_eq!((lo >> 32, hi), (0, 0), "s0 written as a scalar write: the rest of V0 cleared");
        assert!((angle_of(v0_after(w.camera, 1.5, 1.0)) - 1.5).abs() < 1e-6);
        assert!((angle_of(v0_after(w.camera, 0.5, 1.0)) - 0.5).abs() < 1e-6);
        assert!((angle_of(v0_after(w.camera, 1.25, 0.4)) - 0.5).abs() < 1e-6, "a zoom, from its current angle");
    }

    #[test]
    fn the_scaled_angle_is_bounded_and_nothing_else_is_changed() {
        let w = world();
        assert!((angle_of(v0_after(w.camera, 1.5, 3.0)) - layout::ANGLE_MAX).abs() < 1e-6, "140 degrees at most");
        assert!((angle_of(v0_after(w.camera, 0.5, 0.01)) - layout::ANGLE_MIN).abs() < 1e-6, "5 at least");
        for angle in [f32::NAN, f32::INFINITY, 0.0, -1.0, 3.2] {
            let got = v0_after(w.camera, 1.5, angle);
            assert_eq!(got[1], 7, "{angle}: not a lens, left as the game left it");
            assert_eq!(got[0] >> 32, 0x5a5a_5a5a, "{angle}");
        }
    }

    #[test]
    fn the_games_factor_leaves_the_register_as_the_game_left_it() {
        let w = world();
        assert_eq!(v0_after(w.camera, 1.0, 1.0), game(1.0));
        assert_eq!(v0_after(w.camera, 1.0, 0.4), game(0.4), "each update starts from the game's own angle");
    }

    #[test]
    fn another_view_an_event_or_a_broken_hero_keeps_the_games_angle() {
        let w = world();
        assert_eq!(v0_after(0, 1.5, 1.0), game(1.0), "no camera");
        fake::write_u64(EVENT_ACTIVE + w.events, 1);
        assert_eq!(v0_after(w.camera, 1.5, 1.0), game(1.0), "an event runs");
        let breaks: [(u64, u64); 7] = [
            (w.view, 0),
            (w.camera + layout::CAMERA_VIEWS.offset(), 0),
            (w.views + layout::VIEWS_FIRST.offset(), 0),
            (layout::CAMERA_MGR_HOLDER, 0),
            (w.holder, 0),
            (w.mgr + layout::CAMERA_MGR_CAMERAS.offset(), 0),
            (w.cameras, 0), // (a null first camera)
        ];
        for (at, value) in breaks {
            let w = world();
            fake::write_u64(at, value);
            assert_eq!(v0_after(w.camera, 1.5, 1.0), game(1.0), "the hero at {at:#x} broken");
        }
        let w = world();
        fake::write_u32(w.mgr + layout::CAMERA_MGR_COUNT.offset(), 0);
        assert_eq!(v0_after(w.camera, 1.5, 1.0), game(1.0), "no camera in the manager");
    }

    /// With no EventMgr, or its slot holding null, no event is known to run: the angle is the factor's, whatever an
    /// event word behind it holds.
    #[test]
    fn no_event_manager_is_no_event() {
        for (what, at) in [("no EventMgr", EVENT_MGR_HOLDER), ("EventMgr's slot holding null", 0x9000_0a00)] {
            let w = world();
            fake::write_u64(EVENT_ACTIVE + w.events, 1);
            fake::write_u64(at, 0);
            assert!((angle_of(v0_after(w.camera, 1.5, 1.0)) - 1.5).abs() < 1e-6, "{what}: the factor's angle");
        }
    }
}
