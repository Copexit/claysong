//! The kernels' C interfaces (`kernels/cloth_*.h`), field for field. Each struct is checked against the C++ compiler's
//! layout of it (`kernels/layout.cpp`) by the tests below. What a kernel hands back about its last record (`end`,
//! `last`) is not read here: those are bytes of the C struct's size.

use core::ffi::c_int;

// ---- the bending pass (cloth_bend.h) ----

/// `ClothBendPass`.
#[repr(C)]
pub struct BendPass {
    pub slots: *mut u8,
    pub particles: *const u8,
    pub records: *const u8,
    pub scale: *const u8,
    pub n: u32,
    pub threshold: [u32; 2],
    pub numerator: [u32; 2],
    pub alt_stiffness: [u32; 2],
    pub fz: c_int,
    pub fpsr_in: u32,
    pub done: u32,
    pub fpsr: u32,
    pub slot_lo: u32,
    pub slot_hi: u32,
    pub why: c_int,
}

// ---- the connection pass (cloth_connection.h) ----

/// `ClothConnectionPass`.
#[repr(C)]
pub struct ConnectionPass {
    pub slots: *mut u8,
    pub particles: *const u8,
    pub links: *const u8,
    pub n: u32,
    pub scale: u32,
    pub fz: c_int,
    pub fpsr_in: u32,
    pub done: u32,
    pub fpsr: u32,
    pub slot_lo: u32,
    pub slot_hi: u32,
    pub why: c_int,
    /// `ClothConnectionEnd`: 18 words.
    pub end: [u32; 18],
}

// ---- the bend connection pass (cloth_bend_connection.h) ----

/// `ClothBendConnectionPass`.
#[repr(C)]
pub struct BendConnectionPass {
    pub slots: *mut u8,
    pub particles: *const u8,
    pub links: *const u8,
    pub n: u32,
    pub clamp: [u32; 2],
    pub scale: u32,
    pub fz: c_int,
    pub fpsr_in: u32,
    pub done: u32,
    pub fpsr: u32,
    pub slot_lo: u32,
    pub slot_hi: u32,
    pub why: c_int,
    /// `ClothBendConnectionEnd`: 16 words.
    pub end: [u32; 16],
}

// ---- the tethers (cloth_tether.h) ----

/// `ClothTetherCall`.
#[repr(C)]
pub struct TetherCall {
    pub slots: *mut u8,
    pub records: *const u8,
    pub count: u32,
    pub scale: u32,
    pub fz: c_int,
    pub fpsr: u32,
}

/// `ClothTetherResult`.
#[repr(C)]
pub struct TetherResult {
    pub done: u32,
    pub fpsr: u32,
    pub slot_lo: u32,
    pub slot_hi: u32,
    pub why: c_int,
    /// `ClothTetherLast`: 14 words.
    pub last: [u32; 14],
}

// ---- the skinned-anchor pass (cloth_anchor.h) ----

/// `ClothAnchorRange`: the host pointer of guest bytes, or null.
pub type AnchorRange = extern "C" fn(addr: u64, len: u64) -> *mut core::ffi::c_void;

/// `ClothAnchorCall`.
#[repr(C)]
pub struct AnchorCall {
    pub constraint: u64,
    pub slots: u64,
    pub skin: u64,
    pub factor: u64,
    pub scale: u64,
    pub fz: c_int,
    pub fpsr: u32,
    pub range: AnchorRange,
}

/// `ClothAnchorResult`.
#[repr(C)]
#[derive(Default)]
pub struct AnchorResult {
    pub fpsr: u32,
    pub records: u32,
    pub slot_lo: u32,
    pub slot_hi: u32,
    pub why: c_int,
}

// ---- updateAabbs (cloth_aabb.h) ----

/// `ClothAabbArgs`.
#[repr(C)]
pub struct AabbArgs {
    pub pos: *const u8,
    pub prev: *const u8,
    pub mask: *const u8,
    pub inv_mass: *const u8,
    pub n: u32,
    pub start: [u32; 4],
    pub fz: c_int,
    pub fpsr_in: u32,
}

/// `ClothAabbResult`.
#[repr(C)]
#[derive(Default)]
pub struct AabbResult {
    pub pos_min: [u32; 4],
    pub pos_max: [u32; 4],
    pub moving_min: [u32; 4],
    pub moving_max: [u32; 4],
    pub marked_min: [u32; 4],
    pub marked_max: [u32; 4],
    /// The last particle's values (not read here): `last_pos` to `ahead_step`, 18 words.
    pub last: [u32; 18],
}

// ---- the capsule cull (cloth_cull.h) ----

/// `ClothCullArgs`.
#[repr(C)]
pub struct CullArgs {
    pub positions: *const u8,
    pub masses: *const u8,
    pub masks: *const u8,
    pub box_: *const u8,
    pub list: *mut u8,
    pub n: u32,
    pub group: u32,
    pub mass_form: c_int,
    pub box_test: c_int,
    pub fz: c_int,
}

/// `ClothCullResult`.
#[repr(C)]
#[derive(Default)]
pub struct CullResult {
    pub count: u32,
    pub status: u32,
    /// The values the loop leaves (not read here): `inside_all` to `word`, 16 words.
    pub last: [u32; 16],
}

// ---- the Verlet step (cloth_verlet.h) ----

/// `ClothVerletLast`: 73 words (not read here).
pub type VerletLast = [u32; 73];

/// `ClothVerletArgs`.
#[repr(C)]
pub struct VerletArgs {
    pub pos: *mut u8,
    pub prev: *mut u8,
    pub force: *const u8,
    pub scale: *const u8,
    pub gravity: *const u8,
    pub groups: u32,
    pub singles: u32,
    pub dt2: u32,
    pub damping: [u32; 4],
    pub fz: c_int,
    pub fpsr_in: u32,
    pub last: *mut VerletLast,
}

// ---- Prepare Matrices (cloth_matrices.h) ----

/// `CLOTH_MX_LEFT`: the columns left for the caller.
pub const MX_LEFT: usize = 7;

/// `ClothMatricesArgs`.
#[repr(C)]
pub struct MatricesArgs {
    pub model: *const u8,
    pub bones: *const u8,
    pub index: *const u8,
    pub in_: *const u8,
    pub out: *mut u8,
    pub count_word: u32,
    pub fz: c_int,
    pub fpsr_in: u32,
    pub left: *mut u8,
}

// ---- the capsule collision (cloth_capsule.h) ----

/// `ClothCapsule`.
#[repr(C)]
#[derive(Default)]
pub struct Capsule {
    pub a: [u32; 4],
    pub b: [u32; 4],
    pub radius: u32,
    pub inv_len2: u32,
    pub eps: [u32; 4],
    pub one: [u32; 4],
    pub dt: u32,
    pub centre: [u32; 4],
    pub lin_vel: [u32; 4],
    pub ang_vel: [u32; 4],
    pub fz: c_int,
}

/// `CLOTH_CAP_INDEX`: a batch's indices repeat.
pub const CAP_INDEX: u32 = 2;

/// `ClothCapBatches`.
#[repr(C)]
pub struct CapBatches {
    pub k: *const Capsule,
    pub indices: *const u8,
    pub radii: *const u8,
    pub frictions: *const u8,
    pub pos: *mut u8,
    pub prev: *mut u8,
    pub n: u32,
    pub done: u32,
    pub why: u32,
    pub contacts: *mut u16,
}

/// `ClothCapSingles`.
#[repr(C)]
pub struct CapSingles {
    pub k: *const Capsule,
    pub indices: *const u8,
    pub pos: *mut u8,
    pub prev: *mut u8,
    pub data: *const u8,
    pub n: u32,
    pub done: u32,
    pub why: u32,
    pub contacts: u32,
}

// ---- the sphere collision (cloth_sphere.h) ----

/// `CLOTH_SPHERE_FLOAT_MODE`, `CLOTH_SPHERE_REPEATED`: why a record was left.
pub const SPHERE_FLOAT_MODE: u32 = 1;
/// (see [`SPHERE_FLOAT_MODE`])
pub const SPHERE_REPEATED: u32 = 3;

/// `ClothSphereArgs`.
#[repr(C)]
pub struct SphereArgs {
    pub indices: *const u8,
    pub radii: *const u8,
    pub frictions: *const u8,
    pub positions: *mut u8,
    pub previous: *mut u8,
    pub records: u32,
    pub fpcr: u32,
    pub fpsr: u32,
    pub sphere: [u32; 4],
    pub eps: [u32; 4],
    pub dt: u32,
    pub body: [u32; 3],
    pub velocity: [u32; 4],
    pub spin: [u32; 3],
}

/// `ClothSphereResult`.
#[repr(C)]
#[derive(Default)]
pub struct SphereResult {
    pub done: u32,
    pub why: u32,
}

// ---- Object Space Deform (cloth_skin.h) ----

/// `ClothSkinParams`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct SkinParams {
    pub pos_low: [u16; 4],
    pub weight_scale: [u32; 4],
    pub fourth_weight: u32,
    pub fz: c_int,
    pub fpsr_in: u32,
}

/// `ClothSkinBlock`.
#[repr(C)]
pub struct SkinBlock {
    pub influences: c_int,
    pub positions: *const u8,
    pub record: *const u8,
    pub bones: *const u8,
    pub bone_base: u32,
    pub out: *mut u8,
    pub out_base: u32,
    pub first: u32,
    pub stride: u32,
}

/// `ClothSkinLast`: 100 words (not read here).
pub type SkinLast = [u32; 100];

/// `CLOTH_SKIN_RECORD(n)`: the bytes of a record of `n` influences.
#[must_use]
pub const fn skin_record(n: u32) -> u64 {
    match n {
        4 => 0xe0,
        3 => 0xb0,
        2 => 0x80,
        _ => 0x40,
    }
}

/// `CLOTH_SKIN_READABLE(n)`: the bytes from a record's start the hook guarantees readable.
#[must_use]
pub const fn skin_readable(n: u32) -> u64 {
    match n {
        4 => 0xe4,
        3 => 0xb0,
        2 => 0x86,
        _ => 0x40,
    }
}

// ---- Mesh Bone Deform (cloth_bones.h) ----

/// `ClothBonesLast`: 39 words (not read here).
pub type BonesLast = [u32; 39];

/// `ClothBonesArgs`.
#[repr(C)]
pub struct BonesArgs {
    pub positions: *const u8,
    pub pos_first: u32,
    pub triangles: *const u8,
    pub tri_first: u32,
    pub pairs: *const u8,
    pub records: *const u8,
    pub out: *mut u8,
    pub out_first: u32,
    pub count: u32,
    pub centre_weight: [u32; 4],
    pub t: u32,
    pub fz: c_int,
    pub fpsr_in: u32,
    pub last: *mut BonesLast,
}

unsafe extern "C" {
    pub fn cloth_bend_pass(p: *mut BendPass);
    pub fn cloth_connection_pass(p: *mut ConnectionPass);
    pub fn cloth_bend_connection_pass(p: *mut BendConnectionPass);
    pub fn cloth_tether_81c88940(call: *const TetherCall, res: *mut TetherResult);
    pub fn cloth_anchor_81c7bd00(call: *const AnchorCall, res: *mut AnchorResult) -> c_int;
    pub fn cloth_aabb_81b38800(a: *const AabbArgs, r: *mut AabbResult) -> u32;
    pub fn cloth_cull_81b5a3c0(a: *const CullArgs, r: *mut CullResult);
    pub fn cloth_verlet_81c66a60(a: *const VerletArgs) -> u32;
    pub fn cloth_matrices_81cdff40(a: *const MatricesArgs) -> u32;
    pub fn cloth_capsule_batches(b: *mut CapBatches);
    pub fn cloth_capsule_singles(s: *mut CapSingles);
    pub fn cloth_sphere_records(a: *const SphereArgs, r: *mut SphereResult);
    pub fn cloth_skin_81db9a40(p: *const SkinParams, b: *const SkinBlock, last: *mut SkinLast) -> u32;
    pub fn cloth_bones_81ce6500(a: *const BonesArgs) -> u32;
    #[cfg(test)]
    /// `kernels/layout.cpp`: (size, offset of the struct's last field) of each interface struct, in [`LAYOUT`]'s order.
    static cloth_layout: [u32; 2 * LAYOUT_N];
}

#[cfg(test)]
const LAYOUT_N: usize = 23;

/// The structs [`cloth_layout`] measures, as Rust has them: (name, size, offset of the last field).
#[cfg(test)]
fn rust_layout() -> [(&'static str, usize, usize); LAYOUT_N] {
    use core::mem::{offset_of, size_of};
    [
        ("ClothBendPass", size_of::<BendPass>(), offset_of!(BendPass, why)),
        ("ClothConnectionPass", size_of::<ConnectionPass>(), offset_of!(ConnectionPass, end)),
        ("ClothBendConnectionPass", size_of::<BendConnectionPass>(), offset_of!(BendConnectionPass, end)),
        ("ClothTetherCall", size_of::<TetherCall>(), offset_of!(TetherCall, fpsr)),
        ("ClothTetherResult", size_of::<TetherResult>(), offset_of!(TetherResult, last)),
        ("ClothAnchorCall", size_of::<AnchorCall>(), offset_of!(AnchorCall, range)),
        ("ClothAnchorResult", size_of::<AnchorResult>(), offset_of!(AnchorResult, why)),
        ("ClothAabbArgs", size_of::<AabbArgs>(), offset_of!(AabbArgs, fpsr_in)),
        ("ClothAabbResult", size_of::<AabbResult>(), offset_of!(AabbResult, last)),
        ("ClothCullArgs", size_of::<CullArgs>(), offset_of!(CullArgs, fz)),
        ("ClothCullResult", size_of::<CullResult>(), offset_of!(CullResult, last)),
        ("ClothVerletArgs", size_of::<VerletArgs>(), offset_of!(VerletArgs, last)),
        ("ClothVerletLast", size_of::<VerletLast>(), 0),
        ("ClothMatricesArgs", size_of::<MatricesArgs>(), offset_of!(MatricesArgs, left)),
        ("ClothCapsule", size_of::<Capsule>(), offset_of!(Capsule, fz)),
        ("ClothCapBatches", size_of::<CapBatches>(), offset_of!(CapBatches, contacts)),
        ("ClothCapSingles", size_of::<CapSingles>(), offset_of!(CapSingles, contacts)),
        ("ClothSphereArgs", size_of::<SphereArgs>(), offset_of!(SphereArgs, spin)),
        ("ClothSphereResult", size_of::<SphereResult>(), offset_of!(SphereResult, why)),
        ("ClothSkinParams", size_of::<SkinParams>(), offset_of!(SkinParams, fpsr_in)),
        ("ClothSkinBlock", size_of::<SkinBlock>(), offset_of!(SkinBlock, stride)),
        ("ClothSkinLast", size_of::<SkinLast>(), 0),
        ("ClothBonesArgs", size_of::<BonesArgs>(), offset_of!(BonesArgs, last)),
    ]
}

/// The C++ compiler's layout of the structs, as `kernels/layout.cpp` measured it.
#[cfg(test)]
fn c_layout() -> [u32; 2 * LAYOUT_N] {
    // SAFETY: a constant array the kernels' object defines.
    unsafe { cloth_layout }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_struct_is_laid_out_as_the_kernels_have_it() {
        let c = c_layout();
        for (i, (name, size, last)) in rust_layout().into_iter().enumerate() {
            assert_eq!(size, c[2 * i] as usize, "{name}: its size");
            assert_eq!(last, c[2 * i + 1] as usize, "{name}: its last field's offset");
        }
    }
}
