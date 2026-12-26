//! A mod's textures and models made into the game's files on the player's PC: content.actor's "skin" (PNG images in
//! place of the textures of the copied actor's model) and the checks of a model or animation a mod brings
//! (content.model, its animations, the skeleton check). Ported from `host/mod_assets.c`.
//!
//! No game state: the game's files it reads are given by the caller (through the RomFS layers) and what it makes is
//! handed back, so the caller keeps it in modcache/: made from the player's game, it never leaves the PC. Author's
//! guide: docs/modding/assets.md; what is known of the formats: docs/dev/reference/assets.md.
//!
//! **A skin.** The copied actor's model is `Model/<ModelProjectName>.<FmdbName>.bfres.zs` (its ModelInfo component's
//! names). The skinned actor's model is a copy of it, `Model/<project>.<FmdbName>.bfres` with `project` its own
//! (`<word>_<id>`: its ModelInfo's ModelProjectName and its ActorInfo row's set to it by the content stage, FmdbName
//! kept, so the model inside keeps its name), whose materials name, for each texture the skin gives, `<project>_<n>`
//! (n the skin's order) in place of the game's texture; `Tex/<project>_<n>.bntx` is the mod's PNG made a BNTX. Its
//! format: the texture's own (`Tex/<texture>.bntx` of the game) colour space and channels, encoded BC7 ("auto",
//! "bc7") or left RGBA8 ("rgba8"); a texture the game has no file of is taken as sRGB colour. Every other texture and
//! byte of the model is the game's.
//!
//! The formats: [`bfres`] (models), [`bntx`] (textures) and its [`bc7`] blocks, [`png`] and [`ktx2`] (a mod's
//! images), [`bwav`] (a mod's sound made one of the game's streams), [`gltf`] (a mod's own model, drawn by the world
//! layer, not made a game file).

pub mod bc7;
pub mod bfres;
pub mod bntx;
pub mod bwav;
pub mod gltf;
pub mod ktx2;
pub mod png;
pub mod recipe;

use crate::byml::{self, Node};

/// Pixels a side of a skin's image, at most.
pub const SIDE: u32 = 4096;
/// Textures one skin gives, at most.
pub const SKINS: usize = 32;
/// Animation files the skeleton check reads, at most.
pub const ANIMS: usize = 16;

/// How a skin's texture is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkinFormat {
    /// The content stage's choice: BC7.
    Auto,
    /// BC7.
    Bc7,
    /// RGBA8, as the image is.
    Rgba8,
}

impl SkinFormat {
    /// The format of its name in a pack spec ("auto", "bc7", "rgba8").
    #[must_use]
    pub fn parse(s: &str) -> Option<SkinFormat> {
        match s {
            "auto" => Some(SkinFormat::Auto),
            "bc7" => Some(SkinFormat::Bc7),
            "rgba8" => Some(SkinFormat::Rgba8),
            _ => None,
        }
    }
    /// Its name in a pack spec.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            SkinFormat::Auto => "auto",
            SkinFormat::Bc7 => "bc7",
            SkinFormat::Rgba8 => "rgba8",
        }
    }
}

/// One texture of a skin: a pack spec's `skin <texture> <format> <file>` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinTexture {
    /// The game texture it replaces (under 128 bytes).
    pub texture: String,
    /// How it is encoded.
    pub format: SkinFormat,
    /// The image, by its path in the content stage's folder (under 300 bytes).
    pub file: String,
}

/// An animation file of an actor's: its project (as its AnimationResources name it) and its bytes, decompressed. What
/// the skeleton check of a model given to the actor reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anim<'a> {
    /// Its ModelProjectName.
    pub name: &'a str,
    /// Its file, decompressed.
    pub data: &'a [u8],
}

/// A file a skin made: its path (`Model/<project>.<fmdb>.bfres`, `Tex/<name>.bntx`, decompressed: the caller writes it
/// `.zs`) and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    /// Its RomFS path, without `.zs`.
    pub path: String,
    /// Its bytes.
    pub data: Vec<u8>,
}

/// Why a skin, a model or an animation cannot be used. Each message is the C's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AssetsError {
    /// No textures, or more than [`SKINS`].
    #[error("a skin has 1 to {max} textures")]
    SkinCount {
        /// The most.
        max: usize,
    },
    /// The copied model cannot be read.
    #[error("the copied model: {0}")]
    CopiedModel(bfres::BfresError),
    /// A skin's texture name (`<project>_<n>`) is 160 bytes or longer.
    #[error("a skin's name is too long")]
    SkinNameTooLong,
    /// The copied model cannot be renamed.
    #[error("the copied model ({file}): {why}")]
    CopiedModelRename {
        /// The copied model's own name.
        file: String,
        /// Why.
        why: bfres::BfresError,
    },
    /// A skin's image the caller cannot read.
    #[error("the skin's image for {texture} cannot be read")]
    ImageUnreadable {
        /// The texture it replaces.
        texture: String,
    },
    /// A skin's image that is not a PNG this decodes.
    #[error("the skin's image for {texture}: {why}")]
    Image {
        /// The texture it replaces.
        texture: String,
        /// Why.
        why: png::PngError,
    },
    /// A skin's texture that cannot be made.
    #[error("the skin's texture for {texture}: {why}")]
    Texture {
        /// The texture it replaces.
        texture: String,
        /// Why.
        why: bntx::BntxError,
    },
    /// A mod's model that is not a model this reads.
    #[error("{0}")]
    Model(bfres::BfresError),
    /// A mod's model whose model has another name than its file's.
    #[error("its model is named {model}, not {fmdb} (the game finds it by the file's name)")]
    ModelName {
        /// Its model's name (its first 80 bytes).
        model: String,
        /// The name its file gives (its first 80 bytes).
        fmdb: String,
    },
    /// A mod's model without bones.
    #[error("its skeleton has no bones")]
    NoBones,
    /// A texture its materials name that neither the mod nor the game has.
    #[error("its materials name the texture {texture}, which neither the mod nor the game has")]
    MissingTexture {
        /// The texture (its first 150 bytes).
        texture: String,
    },
    /// The skeleton check: bones the actor uses on its own model that the model lacks.
    #[error("its skeleton lacks the bone{} {said}", plural_s(.plural))]
    SkeletonLacks {
        /// More than one bone.
        plural: bool,
        /// The bones by what uses them ("Head, Weapon_R that its animations move, and Tail that its components name").
        said: String,
    },
    /// An animation file that is not a BFRES.
    #[error("not a BFRES file")]
    NotBfres,
    /// An animation file of another major version.
    #[error("a BFRES of version {version}, not 10")]
    AnimVersion {
        /// Its major version.
        version: u32,
    },
    /// An animation file whose size field is past its end.
    #[error("a BFRES whose size field is past its end")]
    AnimSize,
    /// An animation file with a model.
    #[error("a BFRES with a model in it: an animation file has none")]
    AnimHasModel,
    /// An animation file without skeletal animations.
    #[error("a BFRES with no skeletal animations")]
    NoAnims,
    /// An animation that is not an FSKA, or without a name.
    #[error("animation {index} is not one")]
    AnimNotOne {
        /// Its index.
        index: u32,
    },
    /// An animation's bones past the file's end.
    #[error("animation {anim}'s bones are past the file's end")]
    AnimBonesPastEnd {
        /// The animation.
        anim: String,
    },
    /// An animation's bone without a name.
    #[error("animation {anim}'s bone {index} has no name")]
    AnimBoneNoName {
        /// The animation.
        anim: String,
        /// The bone's index.
        index: u32,
    },
    /// An animation's curves past the file's end.
    #[error("animation {anim}'s curves are past the file's end")]
    AnimCurvesPastEnd {
        /// The animation.
        anim: String,
    },
    /// A curve's frames or keys past the file's end (or of a type that is not one).
    #[error("animation {anim}'s curve {index} of {bone} is past the file's end")]
    AnimCurvePastEnd {
        /// The animation.
        anim: String,
        /// The curve's index.
        index: u32,
        /// Its bone.
        bone: String,
    },
}

impl AssetsError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            AssetsError::SkinCount { .. } => "assets.skin_count",
            AssetsError::CopiedModel(_) => "assets.copied_model",
            AssetsError::SkinNameTooLong => "assets.skin_name_too_long",
            AssetsError::CopiedModelRename { .. } => "assets.copied_model_rename",
            AssetsError::ImageUnreadable { .. } => "assets.image_unreadable",
            AssetsError::Image { .. } => "assets.image",
            AssetsError::Texture { .. } => "assets.texture",
            AssetsError::Model(_) => "assets.model",
            AssetsError::ModelName { .. } => "assets.model_name",
            AssetsError::NoBones => "assets.no_bones",
            AssetsError::MissingTexture { .. } => "assets.missing_texture",
            AssetsError::SkeletonLacks { .. } => "assets.skeleton_lacks",
            AssetsError::NotBfres => "assets.not_bfres",
            AssetsError::AnimVersion { .. } => "assets.anim_version",
            AssetsError::AnimSize => "assets.anim_size",
            AssetsError::AnimHasModel => "assets.anim_has_model",
            AssetsError::NoAnims => "assets.no_anims",
            AssetsError::AnimNotOne { .. } => "assets.anim_not_one",
            AssetsError::AnimBonesPastEnd { .. } => "assets.anim_bones_past_end",
            AssetsError::AnimBoneNoName { .. } => "assets.anim_bone_no_name",
            AssetsError::AnimCurvesPastEnd { .. } => "assets.anim_curves_past_end",
            AssetsError::AnimCurvePastEnd { .. } => "assets.anim_curve_past_end",
        }
    }
}

use bfres::cut;

/// "s" for more than one, for [`AssetsError::SkeletonLacks`]'s message.
fn plural_s(plural: &bool) -> &'static str {
    if *plural { "s" } else { "" }
}

/// The format of a skin's texture: the game texture's colour space (type 6 sRGB, else unorm; sRGB when the game has
/// no file of it) and the skin's encoding.
fn skin_format(how: SkinFormat, orig: Option<&bntx::Info>) -> u32 {
    let srgb = orig.is_none_or(|o| o.format & 0xFF == 6);
    match (how, srgb) {
        (SkinFormat::Rgba8, true) => bntx::format::RGBA8_SRGB,
        (SkinFormat::Rgba8, false) => bntx::format::RGBA8_UNORM,
        (_, true) => bntx::format::BC7_SRGB,
        (_, false) => bntx::format::BC7_UNORM,
    }
}

/// A skin's files, from the copied actor's model (decompressed) and its FmdbName: each texture's
/// `Tex/<project>_<n>.bntx`, then the model's copy `Model/<project>.<fmdb>.bfres`. `read` gives a file by its path:
/// `"Tex/<name>.bntx"` (the game's texture, decompressed, as the layers serve it; `None`: the game has none) or a
/// skin's image (its `file`, from the content stage's folder).
///
/// (The C handed each file to a callback as it was made, and a callback that refused stopped the skin; here they are
/// returned together, so the caller writes all or none.)
pub fn skin(
    model: &[u8],
    project: &str,
    fmdb: &str,
    textures: &[SkinTexture],
    mut read: impl FnMut(&str) -> Option<Vec<u8>>,
) -> Result<Vec<Made>, AssetsError> {
    if textures.is_empty() || textures.len() > SKINS {
        return Err(AssetsError::SkinCount { max: SKINS });
    }
    let info = bfres::info(model).map_err(AssetsError::CopiedModel)?;
    let mut names = Vec::with_capacity(textures.len());
    for i in 0..textures.len() {
        let name = format!("{project}_{i}");
        if name.len() >= 160 {
            return Err(AssetsError::SkinNameTooLong);
        }
        names.push(name);
    }
    // the model's copy first: it says whether each texture is one the model names
    let file_name = cut(&format!("{project}.{fmdb}"), 299).to_owned();
    let renames: Vec<(&str, &str)> =
        textures.iter().zip(&names).map(|(t, n)| (t.texture.as_str(), n.as_str())).collect();
    let copy = bfres::rename_textures(model, &renames, Some(&file_name))
        .map_err(|why| AssetsError::CopiedModelRename { file: info.file.clone(), why })?;
    let mut made = Vec::with_capacity(textures.len() + 1);
    for (t, name) in textures.iter().zip(&names) {
        let orig = read(&format!("Tex/{}.bntx", cut(&t.texture, 127)));
        let png = read(&t.file);
        let oi = orig.as_deref().and_then(bntx::info);
        let png = png.ok_or_else(|| AssetsError::ImageUnreadable { texture: t.texture.clone() })?;
        let img = png::decode_rgba(&png, SIDE).map_err(|why| AssetsError::Image { texture: t.texture.clone(), why })?;
        let comp = oi.as_ref().map_or([2, 3, 4, 5], |o| o.comp);
        let data = bntx::from_rgba(name, skin_format(t.format, oi.as_ref()), comp, &img.rgba, img.width, img.height)
            .map_err(|why| AssetsError::Texture { texture: t.texture.clone(), why })?;
        made.push(Made { path: format!("Tex/{}.bntx", cut(name, 150)), data });
    }
    made.push(Made { path: format!("Model/{file_name}.bfres"), data: copy });
    Ok(made)
}

/// The bones named once, in their first order, each a name of 1 to 127 bytes that is no path or file (no '/' or '.'),
/// at most 65,536 of them.
#[derive(Default)]
struct Named {
    v: Vec<String>,
}

impl Named {
    fn add(&mut self, s: &str) {
        if s.is_empty() || s.len() >= 128 || s.contains('/') || s.contains('.') || self.v.iter().any(|b| b == s) {
            return;
        }
        if self.v.len() >= 65536 {
            return;
        }
        self.v.push(s.to_owned());
    }
}

/// Every string under a key with "Bone" in it (but a key starting with "Fmdb": FmdbNameForRepresentativeBone), a list's
/// strings under its key.
fn bones_walk(v: &Node, key: Option<&[u8]>, out: &mut Named, depth: usize) {
    if depth > byml::DEPTH {
        return;
    }
    match v {
        Node::String(s) => {
            if let Some(k) = key
                && k.windows(4).any(|w| w == b"Bone")
                && !k.starts_with(b"Fmdb")
            {
                out.add(&crate::bin::lossy(s));
            }
        }
        Node::Dict(d) => {
            for (k, c) in d.iter() {
                bones_walk(c, Some(k), out, depth + 1);
            }
        }
        Node::Array(items) => {
            for c in items {
                bones_walk(c, key, out, depth + 1);
            }
        }
        Node::Hash32(h) | Node::Hash64(h) => {
            for (_, c) in h.iter() {
                bones_walk(c, key, out, depth + 1);
            }
        }
        _ => {}
    }
}

/// The bones an actor's components name: every string under a key with "Bone" in it (FmdbNameForRepresentativeBone
/// and paths aside) in every BYML member (`.bgyml`, `.byml`) of its pack (decompressed), each once, in the order
/// found. A pack that is not a SARC archive names none; a member that is no BYML document is passed over.
#[must_use]
pub fn bones_named(pack: &[u8]) -> Vec<String> {
    let mut out = Named::default();
    // (the C walked the members until one lay outside the archive, keeping what it had found; such a pack names none
    // here)
    for m in crate::sarc::members(pack).unwrap_or_default() {
        let n = m.name;
        let byml = (n.len() > 6 && n.ends_with(b".bgyml")) || (n.len() > 5 && n.ends_with(b".byml"));
        if !byml {
            continue;
        }
        if let Ok(doc) = byml::Document::read(m.data)
            && let Some(root) = &doc.root
        {
            bones_walk(root, None, &mut out, 0);
        }
    }
    out.v
}

/// `names` joined with ", ", each one only while the text stays under `cap` bytes with room for its end (the C's
/// fixed buffers: a list cut short, never a name cut in two). For the callers' messages.
#[must_use]
pub fn join_listed(names: &[String], cap: usize) -> String {
    let mut s = String::new();
    for n in names {
        if s.len() + n.len() + 3 < cap {
            if !s.is_empty() {
                s.push_str(", ");
            }
            s.push_str(n);
        }
    }
    s
}

/// A mod's model for an actor whose new pack is `pack`: a BFRES 10 of one model named `fmdb` (the file's `<fmdb>`,
/// the ModelInfo's FmdbName; `None`: not checked), each texture its materials name one `has_texture` says the mod
/// gives or the game has (`None`: not checked). Ok with the bones the actor's components name (in `pack`) that its
/// skeleton lacks, empty when none or no pack is given (those components then find no bone: the caller notes it).
pub fn model_check(
    model: &[u8],
    fmdb: Option<&str>,
    has_texture: Option<&mut dyn FnMut(&str) -> bool>,
    pack: Option<&[u8]>,
) -> Result<Vec<String>, AssetsError> {
    let info = bfres::info(model).map_err(AssetsError::Model)?;
    if let Some(f) = fmdb
        && info.model != f
    {
        return Err(AssetsError::ModelName { model: cut(&info.model, 80).to_owned(), fmdb: cut(f, 80).to_owned() });
    }
    if info.bones == 0 {
        return Err(AssetsError::NoBones);
    }
    if let Some(has) = has_texture
        && let Some(t) = bfres::first_texture_without(model, has)
    {
        return Err(AssetsError::MissingTexture { texture: cut(&t, 150).to_owned() });
    }
    let Some(pack) = pack else { return Ok(Vec::new()) };
    Ok(bones_named(pack).into_iter().filter(|b| !bfres::has_bone(model, b)).collect())
}

// ---- animation files: a BFRES 10 of skeletal animations (FSKA) and no model

const FSKA_SIZE: u64 = 0x50;
const BONE_ANIM_SIZE: u64 = 0x38;
const CURVE_SIZE: u64 = 0x30;

use bfres::{r16, r32, r64};

fn fits(n: u64, at: u64, k: u64) -> bool {
    at <= n && n - at >= k
}

/// A name by its pointer (u16 length, its bytes), under 256 bytes, with no NUL inside.
fn name_at(b: &[u8], n: u64, p: u64) -> Option<String> {
    if !fits(n, p, 2) {
        return None;
    }
    let len = u64::from(r16(b, p));
    if len >= 256 || !fits(n, p + 2, len) {
        return None;
    }
    let s = &b[(p + 2) as usize..(p + 2 + len) as usize];
    (!s.contains(&0)).then(|| crate::bin::lossy(s))
}

/// The bones an animation file's skeletal animations move, to `each` (a name more than once, as it is); `false` when
/// it is not such a file (its bones then unknown, none given).
fn fska_bones(b: &[u8], mut each: impl FnMut(&str)) -> bool {
    if b.len() < 0x100 || &b[..8] != b"FRES    " || (r32(b, 8) >> 16) & 0xFF != 10 || r32(b, 0x1C) as usize > b.len() {
        return false;
    }
    if r16(b, 0xDC) != 0 {
        return false;
    }
    let n = u64::from(r32(b, 0x1C));
    let count = u64::from(r16(b, 0xE2));
    let arr = r64(b, 0x58);
    if count > 4096 || !fits(n, arr, FSKA_SIZE * count) {
        return false;
    }
    for i in 0..count {
        let a = arr + FSKA_SIZE * i;
        let nb = u64::from(r16(b, a + 0x4C));
        let ba = r64(b, a + 0x28);
        if &b[a as usize..a as usize + 4] != b"FSKA" || (nb > 0 && !fits(n, ba, BONE_ANIM_SIZE * nb)) {
            return false;
        }
        for j in 0..nb {
            if let Some(bone) = name_at(b, n, r64(b, ba + BONE_ANIM_SIZE * j)) {
                each(&bone);
            }
        }
    }
    true
}

/// What the skeleton check found lacking, by what uses each bone.
#[derive(Default)]
struct Lacks {
    seen: Vec<String>,
    /// The listed bones' text of each group: the animations', the components', the trees'.
    said: [String; 3],
    count: [usize; 3],
    listed: [usize; 3],
}

impl Lacks {
    fn lack(&mut self, model: &[u8], own: &[u8], group: usize, bone: &str) {
        if bone.is_empty() || bone.len() >= 128 || self.seen.iter().any(|s| s == bone) {
            return; // (once, though several animations move it)
        }
        if self.seen.len() >= 65536 {
            return;
        }
        self.seen.push(bone.to_owned());
        if !bfres::has_bone(own, bone) || bfres::has_bone(model, bone) {
            return; // (a bone its own model lacks the game does without already)
        }
        self.count[group] += 1;
        let s = &mut self.said[group];
        if s.len() + bone.len() + 3 < 600 - 24 {
            if !s.is_empty() {
                s.push_str(", ");
            }
            s.push_str(bone);
            self.listed[group] += 1;
        }
    }
}

/// The skeleton check, before an actor given a model is added (a mod's model, or a game model of content.modelOf, on
/// a copy or a changed game actor): the bones the actor uses that `model` lacks. A bone it uses is one its animations
/// move (`anims`: the files its Animation component's AnimationResources name, as the layers serve them,
/// decompressed), its components name ([`bones_named`] of its new `pack`: binds, attachments, physics) or its behaviour
/// trees attach to (`trees`: the bones its trees name), and that its own model (`own`: the model of the actor it copies
/// or changes) has: a bone that one lacks, the game does without already. Ok when the model has every one (or `own`
/// is `None` or not a model: nothing to hold it to); an error naming each it lacks ("its skeleton lacks the bones
/// Head, Weapon_R that its animations move, and Tail that its components name"), or a model it cannot read.
pub fn skeleton_check(
    model: &[u8],
    own: Option<&[u8]>,
    pack: Option<&[u8]>,
    anims: &[Anim<'_>],
    trees: &[&str],
) -> Result<(), AssetsError> {
    bfres::info(model).map_err(AssetsError::Model)?;
    let Some(own) = own.filter(|o| bfres::info(o).is_ok()) else { return Ok(()) };
    let mut k = Lacks::default();
    for a in anims {
        fska_bones(a.data, |bone| k.lack(model, own, 0, bone));
    }
    if let Some(pack) = pack {
        for bone in bones_named(pack) {
            k.lack(model, own, 1, &bone);
        }
    }
    for bone in trees {
        k.lack(model, own, 2, bone);
    }
    let total: usize = k.count.iter().sum();
    if total == 0 {
        return Ok(());
    }
    const BY: [&str; 3] = ["its animations move", "its components name", "its behaviour trees attach to"];
    let mut said = String::new();
    for (g, by) in BY.iter().enumerate() {
        if k.count[g] == 0 {
            continue;
        }
        if !said.is_empty() {
            said.push_str(", and ");
        }
        said.push_str(&k.said[g]);
        if k.count[g] > k.listed[g] {
            said.push_str(&format!(" and {} more", k.count[g] - k.listed[g]));
        }
        said.push_str(" that ");
        said.push_str(by);
    }
    Err(AssetsError::SkeletonLacks { plural: total > 1, said })
}

/// What [`anim_check`] found in an animation file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimFile {
    /// Its skeletal animations.
    pub count: u32,
    /// The first animations' names (at most 16).
    pub names: Vec<String>,
    /// The bones it animates that the model's skeleton lacks, each once (empty when no model is given).
    pub missing: Vec<String>,
}

/// Whether an animation file (a BFRES 10's skeletal animations, as the game's own `Model/<name>.anim.bfres` are) has an
/// animation of one of these names. False for a file that is not one.
#[must_use]
pub fn anim_named(b: &[u8], names: &[&str]) -> bool {
    if b.len() < 0x100 || &b[..8] != b"FRES    " || r32(b, 0x1C) as usize > b.len() {
        return false;
    }
    let n = u64::from(r32(b, 0x1C));
    let (count, arr) = (u64::from(r16(b, 0xE2)), r64(b, 0x58));
    if count > 4096 || !fits(n, arr, FSKA_SIZE * count) {
        return false;
    }
    (0..count).any(|i| {
        let a = arr + FSKA_SIZE * i;
        &b[a as usize..a as usize + 4] == b"FSKA"
            && name_at(b, n, r64(b, a + 8)).is_some_and(|nm| names.contains(&nm.as_str()))
    })
}

/// An animation file a mod brings (`Model/<name>.anim.bfres`: a BFRES 10 of skeletal animations, FSKA, and no model),
/// checked whole (every animation, bone and curve inside the file), against the skeleton of the actor's model
/// (`model`, decompressed; `None` not known). Never a refusal for missing bones: the game binds an animation's bones
/// by name, and leaves out those it does not find.
pub fn anim_check(b: &[u8], model: Option<&[u8]>) -> Result<AnimFile, AssetsError> {
    if b.len() < 0x100 || &b[..8] != b"FRES    " {
        return Err(AssetsError::NotBfres);
    }
    let version = (r32(b, 8) >> 16) & 0xFF;
    if version != 10 {
        return Err(AssetsError::AnimVersion { version });
    }
    if r32(b, 0x1C) as usize > b.len() {
        return Err(AssetsError::AnimSize);
    }
    let n = u64::from(r32(b, 0x1C));
    if r16(b, 0xDC) != 0 {
        return Err(AssetsError::AnimHasModel);
    }
    let count = r16(b, 0xE2);
    let arr = r64(b, 0x58);
    if count == 0 || count > 4096 || !fits(n, arr, FSKA_SIZE * u64::from(count)) {
        return Err(AssetsError::NoAnims);
    }
    let mut out = AnimFile { count, names: Vec::new(), missing: Vec::new() };
    for i in 0..count {
        let a = arr + FSKA_SIZE * u64::from(i);
        let nm = (&b[a as usize..a as usize + 4] == b"FSKA").then(|| name_at(b, n, r64(b, a + 8))).flatten();
        let nm = nm.ok_or(AssetsError::AnimNotOne { index: i })?;
        if i < 16 {
            out.names.push(nm.clone());
        }
        let nb = u64::from(r16(b, a + 0x4C));
        let ba = r64(b, a + 0x28);
        if nb > 0 && !fits(n, ba, BONE_ANIM_SIZE * nb) {
            return Err(AssetsError::AnimBonesPastEnd { anim: nm });
        }
        for j in 0..nb {
            let bo = ba + BONE_ANIM_SIZE * j;
            let bone = name_at(b, n, r64(b, bo))
                .ok_or_else(|| AssetsError::AnimBoneNoName { anim: nm.clone(), index: j as u32 })?;
            let curves = u64::from(b[(bo + 0x2E) as usize]);
            let at = r64(b, bo + 8);
            if curves > 0 && !fits(n, at, CURVE_SIZE * curves) {
                return Err(AssetsError::AnimCurvesPastEnd { anim: nm });
            }
            // each curve's frames and keys inside the file
            for k in 0..curves {
                let c = at + CURVE_SIZE * k;
                let (fl, keys) = (r16(b, c + 0x10), u64::from(r16(b, c + 0x12)));
                let (ft, kt) = (fl & 3, (fl >> 2) & 3);
                let size = |t: u32| match t {
                    0 => 4u64,
                    1 => 2,
                    _ => 1,
                };
                let fsz = size(ft);
                let ksz = size(kt) * if fl & 0x80 != 0 { 4 } else { 2 };
                if ft == 3 || kt == 3 || !fits(n, r64(b, c), fsz * keys) || !fits(n, r64(b, c + 8), ksz * keys) {
                    return Err(AssetsError::AnimCurvePastEnd { anim: nm, index: k as u32, bone });
                }
            }
            if let Some(m) = model
                && !bfres::has_bone(m, &bone)
                && !out.missing.contains(&bone)
            {
                out.missing.push(bone);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::bfres::make::bfres;
    use super::*;
    use crate::byml::{Dict, Document};
    use crate::sarc;

    fn component(key: &str, bone: &str) -> Vec<u8> {
        let mut d = Dict::new();
        d.insert(key, Node::string(bone));
        d.insert("FmdbNameForRepresentativeBone", Node::string("Ignored"));
        d.insert("List", Node::Array(vec![Node::string("NotABone")]));
        Document { big_endian: false, version: 7, root: Some(Node::Dict(d)) }.write().unwrap()
    }

    #[test]
    fn formats_parse() {
        for f in [SkinFormat::Auto, SkinFormat::Bc7, SkinFormat::Rgba8] {
            assert_eq!(SkinFormat::parse(f.name()), Some(f));
        }
        assert_eq!(SkinFormat::parse("dxt1"), None);
        assert_eq!(skin_format(SkinFormat::Auto, None), bntx::format::BC7_SRGB);
        assert_eq!(skin_format(SkinFormat::Rgba8, None), bntx::format::RGBA8_SRGB);
    }

    #[test]
    fn bones_named_by_the_components() {
        let a = component("BindBoneName", "Hand_R");
        let b = component("AttachBone", "Head");
        let skip = component("BoneName", "Files/x.bfres");
        let pack = sarc::build(&[
            ("Component/A.game__x.bgyml", &a[..]),
            ("Component/B.byml", &b[..]),
            ("Component/C.bgyml", &skip[..]),
            ("Other.txt", b"BindBoneName"),
        ])
        .unwrap();
        let mut got = bones_named(&pack);
        got.sort();
        assert_eq!(got, ["Hand_R", "Head"]);
    }

    #[test]
    fn model_check_names_what_it_lacks() {
        let m = bfres("Body", "P.Body", &["Tex_A"], &["Root", "Head"], 0);
        let c = component("BindBoneName", "Hand_R");
        let pack = sarc::build(&[("Component/A.bgyml", &c[..])]).unwrap();
        assert_eq!(model_check(&m, Some("Body"), None, Some(&pack)).unwrap(), ["Hand_R"]);
        assert!(matches!(model_check(&m, Some("Other"), None, None), Err(AssetsError::ModelName { .. })));
        let mut no = |_: &str| false;
        assert_eq!(
            model_check(&m, None, Some(&mut no), None),
            Err(AssetsError::MissingTexture { texture: "Tex_A".into() })
        );
    }

    #[test]
    fn skeleton_check_holds_a_model_to_the_actors_own() {
        let own = bfres("Own", "P.Own", &[], &["Root", "Head", "Tail"], 0);
        let new = bfres("New", "Q.New", &[], &["Root"], 0);
        let c = component("AttachBoneName", "Head");
        let pack = sarc::build(&[("Component/A.bgyml", &c[..])]).unwrap();
        let e = skeleton_check(&new, Some(&own), Some(&pack), &[], &["Tail", "Wing"]).unwrap_err();
        assert_eq!(
            e.to_string(),
            "its skeleton lacks the bones Head that its components name, and Tail that its behaviour trees attach to"
        );
        assert!(skeleton_check(&new, None, Some(&pack), &[], &["Tail"]).is_ok(), "nothing to hold it to");
        assert!(skeleton_check(&own, Some(&own), Some(&pack), &[], &["Tail"]).is_ok());
    }

    #[test]
    fn anim_check_refuses_a_model() {
        let m = bfres("Body", "P.Body", &[], &["Root"], 0);
        assert_eq!(anim_check(&m, None), Err(AssetsError::AnimHasModel));
        assert_eq!(anim_check(b"nope", None), Err(AssetsError::NotBfres));
    }

    #[test]
    fn join_listed_cuts_the_list_not_a_name() {
        let v = vec!["Alpha".to_owned(), "Beta".to_owned(), "Gamma".to_owned()];
        assert_eq!(join_listed(&v, 100), "Alpha, Beta, Gamma");
        assert_eq!(join_listed(&v, 14), "Alpha, Beta");
    }

    #[test]
    fn skin_makes_the_textures_and_the_model() {
        let model = bfres("Body", "Game.Body", &["Tex_A", "Tex_B"], &["Root"], 64);
        let img = png::make::rgba(1, 1, &[255, 0, 0, 255]);
        let skins = [SkinTexture { texture: "Tex_A".into(), format: SkinFormat::Rgba8, file: "skins/w/0.png".into() }];
        let made =
            skin(&model, "M1234abcd_W", "Body", &skins, |rel| (rel == "skins/w/0.png").then(|| img.clone())).unwrap();
        let paths: Vec<&str> = made.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(paths, ["Tex/M1234abcd_W_0.bntx", "Model/M1234abcd_W.Body.bfres"]);
        let t = bntx::info(&made[0].data).unwrap();
        assert_eq!((t.name.as_str(), t.format), ("M1234abcd_W_0", bntx::format::RGBA8_SRGB));
        assert_eq!(bfres::textures(&made[1].data).unwrap(), ["M1234abcd_W_0", "Tex_B"]);
        let e = skin(&model, "M1234abcd_W", "Body", &skins, |_| None).unwrap_err();
        assert_eq!(e, AssetsError::ImageUnreadable { texture: "Tex_A".into() });
        assert_eq!(skin(&model, "P", "Body", &[], |_| None), Err(AssetsError::SkinCount { max: SKINS }));
    }
}
