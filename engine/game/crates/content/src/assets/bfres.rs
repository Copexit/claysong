//! The game's models (BFRES 10, `Model/<project>.<fmdb>.bfres.zs`), read and renamed on the player's PC: what a skin
//! and the checks of a mod's model need. Ported from `host/bfres_edit.c`.
//!
//! Every offset of the file is checked before it is read (a mod's model is untrusted input). What is known of the
//! format, read from the game's own files (docs/dev/reference/assets.md says which and how sure): the header
//! `"FRES    "`, version 10.x (the game's are 10.4.0); its string pool (`_STR`: a count, then each string a u16 length,
//! its bytes and a NUL, 2-aligned) and relocation table (`_RLT`: sections of pointers, each pointer a u64 offset from the
//! file's start until the game relocates it); one model (FMDL: its name, skeleton, materials); a material (FMAT, 0xB0
//! bytes each) names its textures by an array of string pointers (+0x20, the count at +0xA2); a skeleton (FSKL) its
//! bones (0x58 bytes each, the name first; the count at +0x38).
//!
//! A rename changes no structure: the new names are strings added to the pool (in the room the file has between its
//! pool and its GPU buffers, the pool's section grown over them; or, where there is none, after everything, before the
//! relocation table, which moves), and the materials' pointers (and the file's own name) are set to them. Every other
//! byte is the copied model's.

use crate::bin::{put_u16, put_u32, put_u64};

/// Bytes of a name, at most.
pub const NAME_MAX: usize = 255;
const FMAT_SIZE: u64 = 0xB0;
const BONE_SIZE: u64 = 0x58;
const MAX_MATERIALS: usize = 4096;
const MAX_BONES: usize = 4096;
/// Distinct texture names a model's materials may use, and textures one rename may rename, at most.
pub const MAX_TEXTURES: usize = 255;

/// Why a model cannot be read or renamed. Each message is the C's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BfresError {
    /// No `"FRES    "` header, or shorter than one.
    #[error("not a BFRES file")]
    NotBfres,
    /// Another major version than 10.
    #[error("a BFRES of version {major}.{minor}, not 10 (the game's are 10.4)")]
    Version {
        /// The major version.
        major: u32,
        /// The minor version.
        minor: u32,
    },
    /// A big-endian file.
    #[error("a BFRES that is not little-endian")]
    NotLittleEndian,
    /// The header's size is past the bytes given, or smaller than a header.
    #[error("a BFRES whose size field is past its end")]
    SizePastEnd,
    /// Not exactly one model.
    #[error("a BFRES with {models} models, not one")]
    Models {
        /// How many it has.
        models: u32,
    },
    /// The model's record is past the file's end.
    #[error("a BFRES whose model is past its end")]
    ModelPastEnd,
    /// The materials are past the file's end, or too many.
    #[error("a BFRES whose materials are past its end")]
    MaterialsPastEnd,
    /// A material record without its magic.
    #[error("a BFRES whose material {index} is not one")]
    MaterialNotOne {
        /// Its index.
        index: usize,
    },
    /// No skeleton.
    #[error("a BFRES with no skeleton")]
    NoSkeleton,
    /// The bones are past the file's end, or too many.
    #[error("a BFRES whose bones are past its end")]
    BonesPastEnd,
    /// No string pool.
    #[error("a BFRES with no string pool")]
    NoStringPool,
    /// No relocation table, or one before the pool's end.
    #[error("a BFRES with no relocation table")]
    NoRelocationTable,
    /// The model's name is not a string.
    #[error("a BFRES whose model has no name")]
    ModelNoName,
    /// A material's texture names are not strings, or more than [`MAX_TEXTURES`] distinct ones.
    #[error("a BFRES whose materials' texture names are past its end")]
    TextureNamesPastEnd,
    /// A bone's name is not a string.
    #[error("a BFRES whose bones' names are past its end")]
    BoneNamesPastEnd,
    /// More renames than [`MAX_TEXTURES`].
    #[error("at most {max} textures are renamed")]
    TooManyRenamed {
        /// The most.
        max: usize,
    },
    /// A new name empty or longer than [`NAME_MAX`].
    #[error("a new name is 1 to {max} bytes")]
    NewName {
        /// The most bytes.
        max: usize,
    },
    /// A material's texture-name array is past the file's end.
    #[error("a material's texture names are past the file's end")]
    MaterialTexturesPastEnd,
    /// A texture to rename that no material names.
    #[error("the model's materials name no texture \"{name}\"")]
    NoSuchTexture {
        /// The texture (its first 80 bytes, as the C showed it).
        name: String,
    },
    /// The relocation table's sections are past the file's end.
    #[error("a BFRES whose relocation table is past its end")]
    RelocationsPastEnd,
    /// The first relocation section is not the file's start.
    #[error("a BFRES whose first relocation section is not its start's")]
    FirstSection,
    /// The relocation entries are past the file's end.
    #[error("a BFRES whose relocation entries are past its end")]
    EntriesPastEnd,
    /// An entry's pointers are past the file's end.
    #[error("a BFRES whose relocated pointers are past its end")]
    PointersPastEnd,
    /// The entries name more pointers than the file has room for.
    #[error("a BFRES whose relocation table names more pointers than the file holds")]
    TooManyPointers,
    /// A texture pointer to change is not relocated by the file (it would not be moved by the game).
    #[error("a material's texture name is not a pointer the file relocates")]
    TextureNotRelocated,
    /// The file's name pointer is not relocated.
    #[error("the file's name is not a pointer the file relocates")]
    FileNameNotRelocated,
}

impl BfresError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            BfresError::NotBfres => "bfres.not_bfres",
            BfresError::Version { .. } => "bfres.version",
            BfresError::NotLittleEndian => "bfres.not_little_endian",
            BfresError::SizePastEnd => "bfres.size_past_end",
            BfresError::Models { .. } => "bfres.models",
            BfresError::ModelPastEnd => "bfres.model_past_end",
            BfresError::MaterialsPastEnd => "bfres.materials_past_end",
            BfresError::MaterialNotOne { .. } => "bfres.material_not_one",
            BfresError::NoSkeleton => "bfres.no_skeleton",
            BfresError::BonesPastEnd => "bfres.bones_past_end",
            BfresError::NoStringPool => "bfres.no_string_pool",
            BfresError::NoRelocationTable => "bfres.no_relocation_table",
            BfresError::ModelNoName => "bfres.model_no_name",
            BfresError::TextureNamesPastEnd => "bfres.texture_names_past_end",
            BfresError::BoneNamesPastEnd => "bfres.bone_names_past_end",
            BfresError::TooManyRenamed { .. } => "bfres.too_many_renamed",
            BfresError::NewName { .. } => "bfres.new_name",
            BfresError::MaterialTexturesPastEnd => "bfres.material_textures_past_end",
            BfresError::NoSuchTexture { .. } => "bfres.no_such_texture",
            BfresError::RelocationsPastEnd => "bfres.relocations_past_end",
            BfresError::FirstSection => "bfres.first_section",
            BfresError::EntriesPastEnd => "bfres.entries_past_end",
            BfresError::PointersPastEnd => "bfres.pointers_past_end",
            BfresError::TooManyPointers => "bfres.too_many_pointers",
            BfresError::TextureNotRelocated => "bfres.texture_not_relocated",
            BfresError::FileNameNotRelocated => "bfres.file_name_not_relocated",
        }
    }
}

/// A model file's facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// The header's version (0x000A0400 is 10.4.0).
    pub version: u32,
    /// Models (always 1: a file with another count is refused).
    pub models: usize,
    /// Materials.
    pub materials: usize,
    /// Bones of the skeleton.
    pub bones: usize,
    /// Distinct texture names the materials use.
    pub textures: usize,
    /// The model's (FMDL's) name.
    pub model: String,
    /// The file's own name (`"<project>.<fmdb>"`), "" when it has none.
    pub file: String,
}

// (reads at offsets already checked to fit; past the end they give 0, never panic)
pub(crate) fn r16(b: &[u8], at: u64) -> u32 {
    usize::try_from(at).ok().and_then(|a| crate::bin::u16_at(b, a)).map_or(0, u32::from)
}
pub(crate) fn r32(b: &[u8], at: u64) -> u32 {
    usize::try_from(at).ok().and_then(|a| crate::bin::u32_at(b, a)).unwrap_or(0)
}
pub(crate) fn r64(b: &[u8], at: u64) -> u64 {
    usize::try_from(at).ok().and_then(|a| crate::bin::u64_at(b, a)).unwrap_or(0)
}

/// Where a model file's parts are, its offsets checked.
struct Fres<'a> {
    b: &'a [u8],
    /// The header's file size (at most the bytes given).
    n: u64,
    fmdl: u64,
    mats: u64,
    bones_at: u64,
    str_at: u64,
    pool_end: u64,
    rlt: u64,
    nmat: usize,
    nbones: usize,
}

impl<'a> Fres<'a> {
    fn fits(&self, at: u64, k: u64) -> bool {
        at <= self.n && self.n - at >= k
    }

    /// A string by its pointer (its u16 length, its bytes, room for its NUL), with no NUL inside.
    fn str_at(&self, p: u64) -> Option<&'a [u8]> {
        if !self.fits(p, 2) {
            return None;
        }
        let len = u64::from(r16(self.b, p));
        if len as usize > NAME_MAX || !self.fits(p + 2, len + 1) {
            return None;
        }
        let s = &self.b[(p + 2) as usize..(p + 2 + len) as usize];
        (!s.contains(&0)).then_some(s)
    }

    fn open(b: &'a [u8]) -> Result<Fres<'a>, BfresError> {
        if b.len() < 0x100 || &b[..8] != b"FRES    " {
            return Err(BfresError::NotBfres);
        }
        let v = r32(b, 8);
        if (v >> 16) & 0xFF != 10 {
            return Err(BfresError::Version { major: (v >> 16) & 0xFF, minor: (v >> 8) & 0xFF });
        }
        if r16(b, 0xC) != 0xFEFF {
            return Err(BfresError::NotLittleEndian);
        }
        let size = u64::from(r32(b, 0x1C));
        if size > b.len() as u64 || size < 0x100 {
            return Err(BfresError::SizePastEnd);
        }
        let mut f =
            Fres { b, n: size, fmdl: 0, mats: 0, bones_at: 0, str_at: 0, pool_end: 0, rlt: 0, nmat: 0, nbones: 0 };
        if r16(b, 0xDC) != 1 {
            return Err(BfresError::Models { models: r16(b, 0xDC) });
        }
        f.fmdl = r64(b, 0x28);
        if !f.fits(f.fmdl, 0x78) || &b[f.fmdl as usize..f.fmdl as usize + 4] != b"FMDL" {
            return Err(BfresError::ModelPastEnd);
        }
        let fskl = r64(b, f.fmdl + 0x18);
        f.mats = r64(b, f.fmdl + 0x38);
        f.nmat = r16(b, f.fmdl + 0x6C) as usize;
        if f.nmat > MAX_MATERIALS || (f.nmat > 0 && !f.fits(f.mats, FMAT_SIZE * f.nmat as u64)) {
            return Err(BfresError::MaterialsPastEnd);
        }
        for i in 0..f.nmat {
            let at = (f.mats + FMAT_SIZE * i as u64) as usize;
            if &b[at..at + 4] != b"FMAT" {
                return Err(BfresError::MaterialNotOne { index: i });
            }
        }
        if !f.fits(fskl, 0x40) || &b[fskl as usize..fskl as usize + 4] != b"FSKL" {
            return Err(BfresError::NoSkeleton);
        }
        f.bones_at = r64(b, fskl + 0x10);
        f.nbones = r16(b, fskl + 0x38) as usize;
        if f.nbones > MAX_BONES || (f.nbones > 0 && !f.fits(f.bones_at, BONE_SIZE * f.nbones as u64)) {
            return Err(BfresError::BonesPastEnd);
        }
        // (the header names the pool's empty string, 0x14 into _STR)
        let empty = r64(b, 0xD0);
        f.str_at = empty.wrapping_sub(0x14);
        if empty < 0x14 || !f.fits(f.str_at, 0x18) || &b[f.str_at as usize..f.str_at as usize + 4] != b"_STR" {
            return Err(BfresError::NoStringPool);
        }
        f.pool_end = f.str_at + u64::from(r32(b, 0xD8));
        f.rlt = u64::from(r32(b, 0x18));
        if !f.fits(f.rlt, 0x10) || &b[f.rlt as usize..f.rlt as usize + 4] != b"_RLT" || f.pool_end > f.rlt {
            return Err(BfresError::NoRelocationTable);
        }
        Ok(f)
    }

    /// The texture-name array of material `i` and its count, `None` when it is past the file.
    fn tex_array(&self, i: usize) -> Option<(u64, usize)> {
        let m = self.mats + FMAT_SIZE * i as u64;
        let (arr, count) = (r64(self.b, m + 0x20), usize::from(self.b[(m + 0xA2) as usize]));
        (count == 0 || self.fits(arr, 8 * count as u64)).then_some((arr, count))
    }

    /// Each distinct texture name, in the materials' order, to `each` until it says stop: how many were seen.
    fn each_texture(&self, mut each: impl FnMut(&'a [u8]) -> bool) -> Result<usize, BfresError> {
        let mut seen: Vec<&[u8]> = Vec::new();
        for i in 0..self.nmat {
            let (arr, count) = self.tex_array(i).ok_or(BfresError::TextureNamesPastEnd)?;
            for t in 0..count {
                let s = self.str_at(r64(self.b, arr + 8 * t as u64)).ok_or(BfresError::TextureNamesPastEnd)?;
                if seen.contains(&s) {
                    continue;
                }
                if seen.len() == MAX_TEXTURES {
                    return Err(BfresError::TextureNamesPastEnd);
                }
                seen.push(s);
                if each(s) {
                    return Ok(seen.len());
                }
            }
        }
        Ok(seen.len())
    }

    /// Each bone's name, in the skeleton's order, to `each` until it says stop: how many were given.
    fn each_bone(&self, mut each: impl FnMut(&'a [u8]) -> bool) -> Result<usize, BfresError> {
        for i in 0..self.nbones {
            let s =
                self.str_at(r64(self.b, self.bones_at + BONE_SIZE * i as u64)).ok_or(BfresError::BoneNamesPastEnd)?;
            if each(s) {
                return Ok(i + 1);
            }
        }
        Ok(self.nbones)
    }
}

/// The file's facts, or why it is not a model this reads: not a BFRES, a version other than 10, not one model, a
/// field past the file.
pub fn info(b: &[u8]) -> Result<Info, BfresError> {
    let f = Fres::open(b)?;
    let model = f.str_at(r64(b, f.fmdl + 8)).ok_or(BfresError::ModelNoName)?;
    let file = f.str_at(r64(b, 0x20)).unwrap_or_default();
    let textures = f.each_texture(|_| false)?;
    f.each_bone(|_| false)?;
    Ok(Info {
        version: r32(b, 8),
        models: 1,
        materials: f.nmat,
        bones: f.nbones,
        textures,
        model: crate::bin::lossy(model),
        file: crate::bin::lossy(file),
    })
}

/// Each distinct texture name the model's materials use, in their order.
pub fn textures(b: &[u8]) -> Result<Vec<String>, BfresError> {
    let f = Fres::open(b)?;
    let mut out = Vec::new();
    f.each_texture(|s| {
        out.push(crate::bin::lossy(s));
        false
    })?;
    Ok(out)
}

/// Each bone of the model's skeleton, in its order.
pub fn bones(b: &[u8]) -> Result<Vec<String>, BfresError> {
    let f = Fres::open(b)?;
    let mut out = Vec::new();
    f.each_bone(|s| {
        out.push(crate::bin::lossy(s));
        false
    })?;
    Ok(out)
}

/// A bone's rotation at rest, as its flags say it is written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rotation {
    /// A quaternion: x, y, z, w.
    Quaternion([f32; 4]),
    /// Euler angles in radians: x, y, z.
    Euler([f32; 3]),
}

/// A bone of a model's skeleton (FSKL's bones, 0x58 bytes each): its name, its parent and its rest pose.
#[derive(Debug, Clone, PartialEq)]
pub struct Bone {
    /// Its name.
    pub name: String,
    /// Its parent's index in the skeleton (`None`: a root, or an index past the skeleton).
    pub parent: Option<usize>,
    /// Its scale (+0x30).
    pub scale: [f32; 3],
    /// Its rotation (+0x3C; Euler angles when bit 12 of its flags, +0x2C, is set).
    pub rotation: Rotation,
    /// Its translation (+0x4C).
    pub translation: [f32; 3],
}

/// The model's skeleton: each bone in its order, with its parent and its rest pose (`mod skeleton`'s reading).
pub fn skeleton(b: &[u8]) -> Result<Vec<Bone>, BfresError> {
    let f = Fres::open(b)?;
    let mut out = Vec::with_capacity(f.nbones);
    for i in 0..f.nbones {
        let p = f.bones_at + BONE_SIZE * i as u64;
        let name = f.str_at(r64(b, p)).ok_or(BfresError::BoneNamesPastEnd)?;
        let fl = |k: u64| f32::from_bits(r32(b, p + k));
        let parent = r16(b, p + 0x22);
        let rotation = if (r32(b, p + 0x2C) >> 12) & 1 == 1 {
            Rotation::Euler([fl(0x3C), fl(0x40), fl(0x44)])
        } else {
            Rotation::Quaternion([fl(0x3C), fl(0x40), fl(0x44), fl(0x48)])
        };
        out.push(Bone {
            name: crate::bin::lossy(name),
            // (0xFFFF, -1 as an i16, is a root)
            parent: usize::try_from(parent).ok().filter(|&p| p < f.nbones),
            scale: [fl(0x30), fl(0x34), fl(0x38)],
            rotation,
            translation: [fl(0x4C), fl(0x50), fl(0x54)],
        });
    }
    Ok(out)
}

/// Whether the model's skeleton has a bone of that name. A file this cannot read has none; a bone found before a
/// broken name further on is still found (the C stopped at the first match).
#[must_use]
pub fn has_bone(b: &[u8], bone: &str) -> bool {
    let Ok(f) = Fres::open(b) else { return false };
    let mut found = false;
    let _ = f.each_bone(|s| {
        found = s == bone.as_bytes();
        found
    });
    found
}

/// The first texture name the model's materials use for which `has` says no, in their order (`None`: every one is
/// had). A file this cannot read names none.
pub fn first_texture_without(b: &[u8], mut has: impl FnMut(&str) -> bool) -> Option<String> {
    let f = Fres::open(b).ok()?;
    let mut missing = None;
    let _ = f.each_texture(|s| {
        let name = crate::bin::lossy(s);
        if has(&name) {
            false
        } else {
            missing = Some(name);
            true
        }
    });
    missing
}

/// Section 0's pointers (the file's own structures, relocated against its start), sorted, and the first section after
/// the pool's that holds bytes (the GPU buffers; the table itself when none).
fn section0(f: &Fres<'_>) -> Result<(Vec<u64>, u64), BfresError> {
    let b = f.b;
    let ns = u64::from(r32(b, f.rlt + 8));
    if ns == 0 || ns > 64 || !f.fits(f.rlt + 0x10, 0x18 * ns) {
        return Err(BfresError::RelocationsPastEnd);
    }
    let eb = f.rlt + 0x10 + 0x18 * ns;
    let s = f.rlt + 0x10;
    if r64(b, s) != 0 || r32(b, s + 8) != 0 {
        return Err(BfresError::FirstSection);
    }
    let mut next = f.rlt;
    for k in 1..ns {
        let t = s + 0x18 * k;
        let off = u64::from(r32(b, t + 8));
        if r32(b, t + 0xC) != 0 && off >= f.pool_end && off < next {
            next = off;
        }
    }
    let (ei, ec) = (u64::from(r32(b, s + 0x10)), u64::from(r32(b, s + 0x14)));
    if !f.fits(eb + 8 * ei, 8 * ec) {
        return Err(BfresError::EntriesPastEnd);
    }
    // (each pointer is 8 bytes of the file, inside it: no more of them than the file has room for, and an entry whose
    // last one is past its end is refused before anything is kept)
    let most = (f.n / 8).min(1 << 24);
    let mut v: Vec<u64> = Vec::new();
    for e in ei..ei + ec {
        let p = eb + 8 * e;
        let at = u64::from(r32(b, p));
        let structs = u64::from(r16(b, p + 4));
        let (offs, pad) = (u64::from(b[(p + 6) as usize]), u64::from(b[(p + 7) as usize]));
        if structs > 0 && offs > 0 && !f.fits(at + 8 * ((structs - 1) * (offs + pad) + offs - 1), 8) {
            return Err(BfresError::PointersPastEnd);
        }
        if v.len() as u64 + structs * offs > most {
            return Err(BfresError::TooManyPointers);
        }
        for k in 0..structs {
            for j in 0..offs {
                v.push(at + 8 * (k * (offs + pad) + j));
            }
        }
    }
    v.sort_unstable();
    Ok((v, next))
}

/// The room a new string takes in the pool: its u16 length, its bytes, its NUL, padded to 2.
fn string_room(s: &str) -> u64 {
    ((2 + s.len() + 1 + 1) & !1) as u64
}

/// A copy of the model with each texture `from` its materials name named `to` instead (each `from` one its materials
/// use), and the file's own name `file_name` (`None`: kept).
pub fn rename_textures(b: &[u8], renames: &[(&str, &str)], file_name: Option<&str>) -> Result<Vec<u8>, BfresError> {
    let f = Fres::open(b)?;
    if renames.len() > MAX_TEXTURES {
        return Err(BfresError::TooManyRenamed { max: MAX_TEXTURES });
    }
    // the strings added: each new name, then the file's
    let added: Vec<&str> = renames.iter().map(|(_, to)| *to).chain(file_name).collect();
    if added.iter().any(|s| s.is_empty() || s.len() > NAME_MAX) {
        return Err(BfresError::NewName { max: NAME_MAX });
    }
    let add: u64 = added.iter().map(|s| string_room(s)).sum();
    for (from, _) in renames {
        let mut used = false;
        for i in 0..f.nmat {
            let (arr, c) = f.tex_array(i).ok_or(BfresError::MaterialTexturesPastEnd)?;
            used = (0..c).any(|t| f.str_at(r64(b, arr + 8 * t as u64)) == Some(from.as_bytes()));
            if used {
                break;
            }
        }
        if !used {
            return Err(BfresError::NoSuchTexture { name: cut(from, 80).to_owned() });
        }
    }
    let (locs, next) = section0(&f)?;
    let relocated = |at: u64| locs.binary_search(&at).is_ok();
    let at0 = (f.pool_end + 1) & !1;
    let room = at0 + add <= next && b[f.pool_end as usize..(at0 + add) as usize].iter().all(|&c| c == 0);
    // in the room: the pool's section and size grown over the new strings; else after everything, the table moved
    let at = if room { at0 } else { (f.rlt + 7) & !7 };
    let new_rlt = if room { f.rlt } else { (at + add + 7) & !7 };
    let shift = new_rlt - f.rlt;
    let size = f.n + shift;
    let mut o = vec![0u8; size as usize];
    o[..f.rlt as usize].copy_from_slice(&b[..f.rlt as usize]);
    o[new_rlt as usize..].copy_from_slice(&b[f.rlt as usize..f.n as usize]);
    let mut q = at;
    let mut place = Vec::with_capacity(added.len());
    for s in &added {
        place.push(q);
        let p = q as usize;
        put_u16(&mut o, p, s.len() as u16);
        o[p + 2..p + 2 + s.len()].copy_from_slice(s.as_bytes());
        q += string_room(s);
    }
    // the materials' references
    for i in 0..f.nmat {
        let (arr, c) = f.tex_array(i).ok_or(BfresError::MaterialTexturesPastEnd)?;
        for t in 0..c as u64 {
            let ptr = arr + 8 * t;
            let Some(s) = f.str_at(r64(b, ptr)) else { continue };
            if let Some(k) = renames.iter().position(|(from, _)| from.as_bytes() == s) {
                if !relocated(ptr) {
                    return Err(BfresError::TextureNotRelocated);
                }
                put_u64(&mut o, ptr as usize, place[k]);
            }
        }
    }
    if file_name.is_some() {
        if !relocated(0x20) {
            return Err(BfresError::FileNameNotRelocated);
        }
        let name = place[renames.len()];
        put_u64(&mut o, 0x20, name);
        put_u32(&mut o, 0x10, (name + 2) as u32);
    }
    if room {
        // the pool: its count of strings, its size, its section
        let grow = (at + add - f.pool_end) as u32;
        // (the pool's count and section 0's size are the file's: checked, a crafted one is refused)
        let strings = u32::try_from(added.len())
            .ok()
            .and_then(|n| r32(b, f.str_at + 0x10).checked_add(n))
            .ok_or(BfresError::NoStringPool)?;
        put_u32(&mut o, (f.str_at + 0x10) as usize, strings);
        put_u32(&mut o, 0xD8, r32(b, 0xD8) + grow);
        let s0 = (new_rlt + 0x10 + 0xC) as usize;
        let s0_size = r32(b, f.rlt + 0x10 + 0xC).checked_add(grow).ok_or(BfresError::RelocationsPastEnd)?;
        put_u32(&mut o, s0, s0_size);
    } else {
        // the table moved: the header's offsets of it and of the end, its own, the sections after the end
        put_u32(&mut o, 0x18, new_rlt as u32);
        put_u32(&mut o, 0x1C, size as u32);
        put_u32(&mut o, (new_rlt + 4) as usize, new_rlt as u32);
        if r64(b, f.str_at + 8) == f.rlt - f.str_at {
            put_u64(&mut o, (f.str_at + 8) as usize, new_rlt - f.str_at);
        }
        let ns = u64::from(r32(b, f.rlt + 8));
        for k in 1..ns {
            let t = (new_rlt + 0x10 + 0x18 * k + 8) as usize;
            let off = u64::from(r32(&o, t as u64));
            if off >= f.rlt {
                put_u32(&mut o, t, (off + shift) as u32);
            }
        }
    }
    Ok(o)
}

/// The first `max` bytes of `s`, cut back to a character's start.
pub(crate) fn cut(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Test helpers: a model file laid out by hand, as small as the readers take (the `testkit` feature gives them to
/// other crates' tests).
#[cfg(any(test, feature = "testkit"))]
pub mod make {
    use crate::bin::{put_u16, put_u32, put_u64};

    /// A BFRES of one model `model` (file name `file`) with one material naming `textures` and a skeleton of `bones`;
    /// `slack` zero bytes between the pool and the relocation table (room for renames when large enough).
    #[must_use]
    pub fn bfres(model: &str, file: &str, textures: &[&str], bones: &[&str], slack: usize) -> Vec<u8> {
        let mut b = vec![0u8; 0x100];
        b[..8].copy_from_slice(b"FRES    ");
        put_u32(&mut b, 8, 0x000A_0400);
        put_u16(&mut b, 0xC, 0xFEFF);
        put_u16(&mut b, 0xDC, 1);
        // the model at 0x100, its skeleton at 0x180, one material at 0x1C0, the bones at 0x270
        let (fmdl, fskl, mat, bones_at) = (0x100usize, 0x180usize, 0x1C0usize, 0x270usize);
        let tex_arr = bones_at + 0x58 * bones.len();
        let str_at = tex_arr + 8 * textures.len();
        b.resize(str_at, 0);
        put_u64(&mut b, 0x28, fmdl as u64);
        b[fmdl..fmdl + 4].copy_from_slice(b"FMDL");
        put_u64(&mut b, fmdl + 0x18, fskl as u64);
        put_u64(&mut b, fmdl + 0x38, mat as u64);
        put_u16(&mut b, fmdl + 0x6C, 1);
        b[fskl..fskl + 4].copy_from_slice(b"FSKL");
        put_u64(&mut b, fskl + 0x10, bones_at as u64);
        put_u16(&mut b, fskl + 0x38, bones.len() as u16);
        b[mat..mat + 4].copy_from_slice(b"FMAT");
        put_u64(&mut b, mat + 0x20, tex_arr as u64);
        b[mat + 0xA2] = textures.len() as u8;
        // the pool: "_STR", ..., the count at +0x10, the empty string at +0x14, then the names
        b.resize(str_at + 0x18, 0);
        b[str_at..str_at + 4].copy_from_slice(b"_STR");
        put_u64(&mut b, 0xD0, (str_at + 0x14) as u64);
        let mut ptrs = Vec::new();
        let add = |b: &mut Vec<u8>, s: &str| -> u64 {
            let at = b.len();
            b.extend_from_slice(&(s.len() as u16).to_le_bytes());
            b.extend_from_slice(s.as_bytes());
            b.push(0);
            if b.len() % 2 == 1 {
                b.push(0);
            }
            at as u64
        };
        let m = add(&mut b, model);
        let f = add(&mut b, file);
        let ts: Vec<u64> = textures.iter().map(|t| add(&mut b, t)).collect();
        let bs: Vec<u64> = bones.iter().map(|t| add(&mut b, t)).collect();
        put_u64(&mut b, fmdl + 8, m);
        put_u64(&mut b, 0x20, f);
        for (i, p) in ts.iter().enumerate() {
            put_u64(&mut b, tex_arr + 8 * i, *p);
            ptrs.push((tex_arr + 8 * i) as u32);
        }
        for (i, p) in bs.iter().enumerate() {
            put_u64(&mut b, bones_at + 0x58 * i, *p);
        }
        let pool_end = b.len();
        put_u32(&mut b, 0xD8, (pool_end - str_at) as u32);
        put_u32(&mut b, str_at + 0x10, (2 + textures.len() + bones.len()) as u32);
        b.resize(pool_end + slack, 0);
        let rlt = (b.len() + 7) & !7;
        b.resize(rlt, 0);
        put_u32(&mut b, 0x18, rlt as u32);
        // the table: one section (the file's start), its entries: 0x20 and each texture pointer
        ptrs.insert(0, 0x20);
        b.resize(rlt + 0x10 + 0x18, 0);
        b[rlt..rlt + 4].copy_from_slice(b"_RLT");
        put_u32(&mut b, rlt + 4, rlt as u32);
        put_u32(&mut b, rlt + 8, 1);
        put_u32(&mut b, rlt + 0x10 + 0xC, pool_end as u32);
        put_u32(&mut b, rlt + 0x10 + 0x10, 0);
        put_u32(&mut b, rlt + 0x10 + 0x14, ptrs.len() as u32);
        for p in ptrs {
            let e = b.len();
            b.resize(e + 8, 0);
            put_u32(&mut b, e, p);
            put_u16(&mut b, e + 4, 1);
            b[e + 6] = 1;
        }
        let n = b.len();
        put_u32(&mut b, 0x1C, n as u32);
        b
    }
}

#[cfg(test)]
mod tests {
    use super::make::bfres;
    use super::*;

    #[test]
    fn reads_the_skeleton() {
        let mut b = bfres("Body", "Proj.Body", &["Tex_A"], &["Root", "Head"], 0);
        let at = 0x270;
        crate::bin::put_u16(&mut b, at + 0x22, 0xFFFF);
        crate::bin::put_u32(&mut b, at + 0x48, 1f32.to_bits());
        crate::bin::put_u32(&mut b, at + 0x58 + 0x2C, 1 << 12);
        crate::bin::put_u32(&mut b, at + 0x58 + 0x40, 0.5f32.to_bits());
        crate::bin::put_u32(&mut b, at + 0x58 + 0x50, 2f32.to_bits());
        let s = skeleton(&b).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].name.as_str(), s[0].parent), ("Root", None));
        assert_eq!(s[0].rotation, Rotation::Quaternion([0.0, 0.0, 0.0, 1.0]));
        assert_eq!((s[1].name.as_str(), s[1].parent), ("Head", Some(0)));
        assert_eq!(s[1].rotation, Rotation::Euler([0.0, 0.5, 0.0]));
        assert_eq!(s[1].translation, [0.0, 2.0, 0.0]);
        assert!(skeleton(b"not a model").is_err());
    }

    #[test]
    fn reads_the_facts() {
        let b = bfres("Body", "Proj.Body", &["Tex_A", "Tex_B", "Tex_A"], &["Root", "Head"], 0);
        let i = info(&b).unwrap();
        assert_eq!((i.models, i.materials, i.bones, i.textures), (1, 1, 2, 2));
        assert_eq!((i.model.as_str(), i.file.as_str()), ("Body", "Proj.Body"));
        assert_eq!(textures(&b).unwrap(), ["Tex_A", "Tex_B"]);
        assert_eq!(bones(&b).unwrap(), ["Root", "Head"]);
        assert!(has_bone(&b, "Head"));
        assert!(!has_bone(&b, "Tail"));
        assert_eq!(first_texture_without(&b, |t| t == "Tex_A"), Some("Tex_B".to_owned()));
    }

    #[test]
    fn refuses_what_is_not_one() {
        assert_eq!(info(b"FRES"), Err(BfresError::NotBfres));
        let mut b = bfres("Body", "P.Body", &[], &["Root"], 0);
        b[0xA] = 9;
        assert_eq!(info(&b), Err(BfresError::Version { major: 9, minor: 4 }));
        let mut two = bfres("Body", "P.Body", &[], &["Root"], 0);
        two[0xDC] = 2;
        assert_eq!(info(&two), Err(BfresError::Models { models: 2 }));
    }

    #[test]
    fn renames_in_the_room() {
        let b = bfres("Body", "P.Body", &["Tex_A", "Tex_B"], &["Root"], 64);
        let out = rename_textures(&b, &[("Tex_A", "W_0")], Some("W.Body")).unwrap();
        assert_eq!(out.len(), b.len(), "nothing moved");
        assert_eq!(textures(&out).unwrap(), ["W_0", "Tex_B"]);
        assert_eq!(info(&out).unwrap().file, "W.Body");
    }

    #[test]
    fn renames_past_the_table_when_there_is_no_room() {
        let b = bfres("Body", "P.Body", &["Tex_A"], &["Root"], 0);
        let out = rename_textures(&b, &[("Tex_A", "AVeryLongNewTextureName_0")], None).unwrap();
        assert!(out.len() > b.len(), "the table moved");
        assert_eq!(textures(&out).unwrap(), ["AVeryLongNewTextureName_0"]);
        assert_eq!(info(&out).unwrap().file, "P.Body");
    }

    #[test]
    fn refuses_a_texture_it_does_not_name() {
        let b = bfres("Body", "P.Body", &["Tex_A"], &["Root"], 64);
        assert_eq!(
            rename_textures(&b, &[("Tex_Z", "W_0")], None),
            Err(BfresError::NoSuchTexture { name: "Tex_Z".into() })
        );
        assert_eq!(rename_textures(&b, &[("Tex_A", "")], None), Err(BfresError::NewName { max: NAME_MAX }));
    }
}
