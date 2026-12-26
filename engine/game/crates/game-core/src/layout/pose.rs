//! The layout of an actor's skeleton (its bones' local transforms and world matrices) and of the frame flag that
//! skips an actor's update: what posing and holding an actor read and write.
//!
//! Read from the lifted code of build e0f3ccfa (docs/dev/reference/actors.md#posing):
//!
//! - a skeleton object (the site `actors.pose`'s x0) holds its resource at +0, its bones' local transforms at +0x18
//!   (96 bytes a bone) and their world matrices at +0x20 (64 bytes a bone). Its step makes each bone's world matrix
//!   from its parent's and its local transform, in the array's order (a parent before its children);
//! - the resource holds the bones' records at +0x10 (88 bytes a bone: the name first, the parent's index at +0x22,
//!   0xffff for the root) and the bone count (u16) at +0x38;
//! - a local transform: a flags word, the scale at +0x10 (three floats), then four rows of four floats at +0x20: the
//!   bone's three axes in its parent's space, then its translation. Both bits of [`FLAGS_IDENTITY`] set: no rotation
//!   and no translation (the world matrix is the parent's); both bits of [`FLAGS_SCALE_ONE`]: a scale of 1;
//! - an actor's model: its components' +0x08 is the model component, whose +0x18 is the model, whose +0x3c8 is its
//!   skeleton's world matrices, the same array the skeleton's +0x20 names. That pointer ties a skeleton to its actor;
//! - an actor's frame flags (+0x6a4) are rebuilt once a frame at the start of its update, and the update skips the
//!   rest of the frame when [`FRAME_SKIP`] is set.

use crate::mem::Field;

/// The one game build whose skeleton this is.
pub const BUILD: &str = "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348";

// ---- an actor's frame flags ----

/// Of the actor: its frame flags (u32), rebuilt at the start of each frame's update.
pub const FRAME_FLAGS: Field<u32> = Field::new(0x6a4);
/// The bit of [`FRAME_FLAGS`] that skips the rest of the update.
pub const FRAME_SKIP: u32 = 1 << 6;

// ---- an actor's model ----

/// Of the components: the model component.
pub const COMPONENTS_MODEL: Field<u64> = Field::new(0x08);
/// Of the model component: the model.
pub const MODEL_OBJECT: Field<u64> = Field::new(0x18);
/// Of the model: its skeleton's world matrices (the skeleton's [`SKELETON_WORLD`]).
pub const MODEL_WORLD: Field<u64> = Field::new(0x3c8);

// ---- a skeleton ----

/// Of the skeleton: its resource.
pub const SKELETON_RESOURCE: Field<u64> = Field::new(0x00);
/// Of the skeleton: its bones' local transforms, [`LOCAL_SIZE`] bytes a bone.
pub const SKELETON_LOCAL: Field<u64> = Field::new(0x18);
/// Of the skeleton: its bones' world matrices, 64 bytes a bone.
pub const SKELETON_WORLD: Field<u64> = Field::new(0x20);

/// Of the resource: its bones' records, [`BONE_SIZE`] bytes a bone.
pub const RESOURCE_BONES: Field<u64> = Field::new(0x10);
/// Of the resource: the bone count (u16).
pub const RESOURCE_COUNT: Field<u16> = Field::new(0x38);
/// A bone's record's bytes.
pub const BONE_SIZE: u64 = 88;
/// Of a bone's record: its name, a pointer to the name's length (u16) and then its bytes.
pub const BONE_NAME: Field<u64> = Field::new(0x00);
/// Of a bone's record: its parent's index (u16), [`NO_PARENT`] for the root.
pub const BONE_PARENT: Field<u16> = Field::new(0x22);
/// A root bone's parent index.
pub const NO_PARENT: u16 = 0xffff;

// ---- a bone's local transform ----

/// A local transform's bytes.
pub const LOCAL_SIZE: usize = 96;
/// Its flags word (u32).
pub const LOCAL_FLAGS: usize = 0x00;
/// Its scale, three floats.
pub const LOCAL_SCALE: usize = 0x10;
/// Its rows: the bone's x, y and z axes in its parent's space, then its translation, each four floats (the fourth
/// not read).
pub const LOCAL_ROWS: usize = 0x20;
/// Both bits set: no rotation and no translation.
pub const FLAGS_IDENTITY: u32 = 0x0c00_0000;
/// Both bits set: a scale of 1.
pub const FLAGS_SCALE_ONE: u32 = 0x0300_0000;

/// The most bones a skeleton is read with (more: not a skeleton).
pub const BONES_MAX: u16 = 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_transform_holds_its_rows() {
        const { assert!(LOCAL_ROWS + 4 * 16 == LOCAL_SIZE) }
        const { assert!(LOCAL_SCALE + 12 <= LOCAL_ROWS) }
        assert_eq!(FLAGS_IDENTITY & FLAGS_SCALE_ONE, 0);
    }
}
