//! The layout of camera: the few fields of the game's a mod's camera rig writes.
//!
//! The camera service ([`crate::camera`]) is handed what it records by the sites that already sit on the game's
//! camera: the free camera's view site (camera zero's view, after the game's own camera update) gives its eye, target
//! and view matrix, and the field of view's lens site gives the projection's vertical angle. It reads none of that
//! itself.
//!
//! What a rig writes: the player camera's yaw at `camera.update` (below), and the near plane of the gameplay
//! projection at the lens site. The site (`camera.lens`, in f_804e48c0 at +0xa38, build e0f3ccfa) is after `ldr s0,
//! [x19, #0x13c]`, and the next instruction stores the angle with `str s0, [x20, #0xa0]`: x20 is the camera's
//! `sead::PerspectiveProjection` there, whose angle is at +0xa0. The rest of the projection's layout is sead's own and agrees with what the repository already reads of it: +0x8 its
//! dirty byte (the same update's `strb w21, [x20, #8]` at `wide.cameraRatio`), the near plane at +0x98 and the far at
//! +0x9c just before the angle, the half-angle's sine, cosine and tangent after it, and the ratio at +0xb0
//! (`wide.projectionRatio`'s `ldp s0, s1, [x0, #0xac]`, the tangent and the ratio). Read from the code, not yet seen in
//! a run.
//!
//! The player camera (`camera.update`, f_80644c80's entry, x0) is the one [`crate::camera::mouse`] turns with the mouse:
//! its pitch limits at +0x178, its pitch at +0x18c and its yaw at +0x1a4 (degrees; the yaw falls as the view turns
//! right, wrapped at 180), its state at +0x204 (3 while it follows Hero by itself, 4 while the player turns it; any
//! other, another camera draws). Found there with write watchpoints; the same fields, read the same way.

use crate::mem::Field;

/// `camera.update`: the register holding the player camera.
pub const PLAYER_CAMERA_REG: usize = 0;
/// Of the player camera: its lowest and highest pitch (two f32, degrees). (also crate::camera::mouse)
pub const PLAYER_CAMERA_LIMITS: u64 = 0x178;
/// Of the player camera: its pitch (f32, degrees). (also crate::camera::mouse)
pub const PLAYER_CAMERA_PITCH: Field<f32> = Field::new(0x18c);
/// Of the player camera: its yaw (f32, degrees). (also crate::camera::mouse)
pub const PLAYER_CAMERA_YAW: Field<f32> = Field::new(0x1a4);
/// Of the player camera: its state (u32). (also crate::camera::mouse)
pub const PLAYER_CAMERA_STATE: Field<u32> = Field::new(0x204);
/// The player camera's states while it is the view: following Hero by itself, and turned by the player.
pub const PLAYER_CAMERA_FREE: [u32; 2] = [3, 4];
/// Of the player camera: its state block, as an input recording keeps it (14 words from the limits on).
pub const PLAYER_CAMERA_BLOCK: u64 = PLAYER_CAMERA_LIMITS;
/// Of the object at `camera.viewInputs`: the player camera's inputs, as an input recording keeps them (13 words).
pub const VIEW_INPUTS_AT: u64 = 0x45c;

/// `camera.lens`: the register holding the gameplay camera's perspective projection.
pub const LENS_PROJECTION_REG: usize = 20;
/// Of a perspective projection: its dirty byte; not 0, its matrix is built again before it is used.
pub const PROJECTION_DIRTY: Field<u8> = Field::new(0x8);
/// Of a perspective projection: the near plane, in metres (f32).
pub const PROJECTION_NEAR: Field<f32> = Field::new(0x98);
/// Of a perspective projection: the vertical angle, in radians (f32): what the lens site's next instruction stores.
pub const PROJECTION_ANGLE: Field<f32> = Field::new(0xa0);

/// `camera.lens` (after the camera update loads its vertical angle into s0; x19 the camera), before the game builds its
/// projection (including the cached half-angle tangent CPU culling uses): the gameplay view's angle, its camera, and
/// the links that tell camera zero's gameplay view from the others ([`crate::camera::lens`]).
pub mod lens {
    use crate::mem::Field;

    /// The camera, at the site.
    pub const CAMERA_REG: usize = 19;
    /// The vertical angle the game just loaded, in radians (`s0`).
    pub const ANGLE_VREG: usize = 0;
    /// A camera's views.
    pub const CAMERA_VIEWS: Field<u64> = Field::new(0x18);
    /// The views' first: the view the camera builds.
    pub const VIEWS_FIRST: Field<u64> = Field::new(8);
    /// The vtable of `sead::LookAtCamera`: only such a view is a gameplay view.
    pub const LOOK_AT_CAMERA_VTABLE: u64 = 0x84c1_8a88;
    /// The pointer to CameraMgr's pointer (`0x84ca6bc0`). (the free view makes the same check)
    pub const CAMERA_MGR_HOLDER: u64 = 0x84ca_6bc0;
    /// CameraMgr's count of cameras.
    pub const CAMERA_MGR_COUNT: Field<u32> = Field::new(32);
    /// CameraMgr's cameras: the first is camera zero, the one that supplies the gameplay view.
    pub const CAMERA_MGR_CAMERAS: Field<u64> = Field::new(40);
    /// A camera's view (camera zero's is the gameplay view).
    pub const CAMERA_VIEW: Field<u64> = Field::new(120);
    /// The smallest vertical lens a scaled angle keeps: 5 degrees, in radians.
    pub const ANGLE_MIN: f32 = 0.087_266_46;
    /// The largest: 140 degrees, in radians.
    pub const ANGLE_MAX: f32 = 2.443_461;
    /// An angle at or past this (pi) is no lens.
    pub const ANGLE_PI: f32 = core::f32::consts::PI;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_projection_is_seads() {
        // (near, far, then the angle; the ratio 0x10 after it, sine, cosine and tangent between: the widescreen mod's
        // layout checks that one)
        assert_eq!(PROJECTION_NEAR.offset() + 8, PROJECTION_ANGLE.offset());
    }
}
