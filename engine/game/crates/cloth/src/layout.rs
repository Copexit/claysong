//! Build e0f3ccfa's addresses the callbacks read (docs/dev/reference/hooks.md: a callback naming an address belongs to
//! the build whose table names its site; a second build's table brings its own values for these).

/// The bending pass: `cloth.bend`'s function, run whole from its callback (check mode, and the rest of a call done in
/// part).
pub(crate) const BEND_FN: u64 = 0x81c7_f880;
/// The skinned-anchor pass: `cloth.anchor`'s (check mode).
pub(crate) const ANCHOR_FN: u64 = 0x81c7_bd00;
/// Prepare Matrices: `cloth.matrices`' (check mode).
pub(crate) const PM_FN: u64 = 0x81cd_ff40;
/// The solver's constants: a pointer the game keeps (`[+0x50]`, `[+0x60]`, `[+0x160]`, `[+0x250]` read at run time).
pub(crate) const TABLE_PTR: u64 = 0x84ca_4680;
/// The image's 16-byte lane mask the capsule's and the sphere's contact dispatch read.
pub(crate) const CAP_MASK_CONST: u64 = 0x83e4_0bc0;
/// The image's four 15-entry u16 jump tables of the capsule's mode 0 (0x78 bytes).
pub(crate) const CAP_TABLES: u64 = 0x83eb_8814;
/// The image's four 15-entry u16 jump tables of the sphere's mode 0 (0x78 bytes).
pub(crate) const SPH_TABLES: u64 = 0x83eb_9624;
