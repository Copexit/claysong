//! Texture packs' and recipes' rules (the Modding API spec's 6.3), game-free: which of the game's textures a pack's
//! image replaces, the numbers the renderer knows a texture's upload by, the texture index made from the player's own
//! RomFS, the hashes kept from one start to the next, and the recipes ([`recipe`]) with an upscale recipe's job
//! ([`upscale`]). Ported from `host/texture_packs.c` and `host/modapi/recipes.c`.
//!
//! A pack is a manifest mod that lists `gfx.textures` and has a `textures/` folder of PNG (or KTX2) images, each named
//! for one of the game's textures:
//!
//! - `textures/<name>.png`: the texture of that name, when only one file of the game has one so named;
//! - `textures/<file>/<name>.png`: texture `<name>` of the game's `<file>.bntx.zs` (`<file>`: its RomFS path).
//!
//! The names come from the player's own texture index (`modcache/texture_index.txt` in the game folder, made from the
//! player's RomFS at the first start with a pack), never from the pack: a pack holds its own images and nothing of the
//! game's. Making it reads each `.bntx.zs` file's first few KB only (its header), once: the index holds a key of the
//! RomFS's texture files and their sizes, and is made again when it changed.
//!
//! The renderer knows a texture by its bytes (`gpu/vk/texture_pack.h`): for each texture a pack replaces, the game side
//! gives the size of its data in the file the game is served, its [`signature`] and its [`full_hash`]. The author's
//! guide is docs/modding/textures.md; the renderer's rules docs/dev/reference/architecture.md#texture-packs-replace-at-upload.
//! The start that uses these (the files read, the packs walked) is `api::textures`.

pub mod recipe;
pub mod upscale;

use std::fmt::Write as _;

/// The permission a pack lists.
pub const PERMISSION: &str = "gfx.textures";
/// The texture index's file, in the mods' cache folder (`modcache/`).
pub const INDEX_NAME: &str = "texture_index.txt";
/// Its first line: a file of another version is made again.
pub const INDEX_HEAD: &str = "# claysong texture index 3";
/// The hashes kept from the last start, in the mods' cache folder.
pub const HASHES_NAME: &str = "texture_hashes.txt";
/// The largest side a pack's image is given at (`GAME_TEXTURE_PACK_MAX_SIDE`).
pub const MAX_SIDE: u32 = 8192;
/// The largest image file read.
pub const MAX_FILE: usize = 64 << 20;
/// A pack's images looked at, all packs together.
pub const MAX_IMAGES: usize = 100_000;
/// Folders deep a pack's `textures/` is walked.
pub const MAX_DEPTH: usize = 16;
/// Folders walked, the RomFS's or a pack's: a connection loop or a huge tree stops there.
pub const MAX_DIRS: usize = 100_000;
/// `astc_reuse::Hasher`'s pieces.
const CHUNK: usize = 64 << 20;

// ---- the numbers: gpu/vk/astc_reuse.h's XXH64 and Hasher, gpu/vk/texture_pack.h's signature ----

const P1: u64 = 0x9E37_79B1_85EB_CA87;
const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
const P3: u64 = 0x1656_67B1_9E37_79F9;
const P4: u64 = 0x85EB_CA77_C2B2_AE63;
const P5: u64 = 0x27D4_EB2F_1656_67C5;

fn rd64(p: &[u8]) -> u64 {
    u64::from_le_bytes([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]])
}

fn rd32(p: &[u8]) -> u32 {
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}

fn rd16(p: &[u8]) -> u16 {
    u16::from_le_bytes([p[0], p[1]])
}

fn round(acc: u64, input: u64) -> u64 {
    acc.wrapping_add(input.wrapping_mul(P2)).rotate_left(31).wrapping_mul(P1)
}

fn merge(acc: u64, v: u64) -> u64 {
    (acc ^ round(0, v)).wrapping_mul(P1).wrapping_add(P4)
}

/// XXH64 of `p` with `seed`.
#[must_use]
pub fn xxh64(p: &[u8], seed: u64) -> u64 {
    let n = p.len();
    let mut rest = p;
    let mut h = if n >= 32 {
        let mut v = [seed.wrapping_add(P1).wrapping_add(P2), seed.wrapping_add(P2), seed, seed.wrapping_sub(P1)];
        while rest.len() >= 32 {
            for (k, v) in v.iter_mut().enumerate() {
                *v = round(*v, rd64(&rest[k * 8..]));
            }
            rest = &rest[32..];
        }
        let h = v[0]
            .rotate_left(1)
            .wrapping_add(v[1].rotate_left(7))
            .wrapping_add(v[2].rotate_left(12))
            .wrapping_add(v[3].rotate_left(18));
        v.iter().fold(h, |h, &v| merge(h, v))
    } else {
        seed.wrapping_add(P5)
    };
    h = h.wrapping_add(n as u64);
    while rest.len() >= 8 {
        h = (h ^ round(0, rd64(rest))).rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        rest = &rest[8..];
    }
    if rest.len() >= 4 {
        h = (h ^ u64::from(rd32(rest)).wrapping_mul(P1)).rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        rest = &rest[4..];
    }
    for &b in rest {
        h = (h ^ u64::from(b).wrapping_mul(P5)).rotate_left(11).wrapping_mul(P1);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^ (h >> 32)
}

/// A texture's data's full hash, as the renderer makes `Texture::blocks_hash` (`astc_reuse::Hasher` over 64 MB pieces,
/// each seeded with the hash so far and its length, the low bit set).
#[must_use]
pub fn full_hash(p: &[u8]) -> u64 {
    p.chunks(CHUNK).fold(0u64, |h, piece| xxh64(piece, h ^ piece.len() as u64)) | 1
}

/// A texture's data's shape-free signature (`texture_pack.h`'s `sample_signature`): FNV-1a over its size and eight runs
/// of 64 bytes spread over it; never 0.
#[must_use]
pub fn signature(p: &[u8]) -> u64 {
    let mut h: u64 = 1_469_598_103_934_665_603;
    let mut mix = |v: u64| h = (h ^ v).wrapping_mul(1_099_511_628_211);
    let n = p.len();
    for v in [0, 0, 0, 0, 0, n as u64] {
        mix(v);
    }
    if n >= 64 {
        for k in 0..8 {
            let at = (n - 64) / 7 * k;
            for i in (0..64).step_by(8) {
                mix(rd64(&p[at + i..]));
            }
        }
    }
    if h == 0 { 1 } else { h }
}

// ---- the BNTX's textures ----

/// What a texture is, as the index's `kind` column says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One 2D layer: the only kind a pack replaces.
    Plain2d,
    /// An array.
    Array,
    /// 3D.
    ThreeD,
    /// A cube map.
    Cube,
    /// Anything else.
    Other,
}

impl Kind {
    /// Its name in the index.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Kind::Plain2d => "2d",
            Kind::Array => "array",
            Kind::ThreeD => "3d",
            Kind::Cube => "cube",
            Kind::Other => "other",
        }
    }

    /// The kind of that name (an unknown one: [`Kind::Other`]).
    #[must_use]
    pub fn parse(s: &str) -> Kind {
        match s {
            "2d" => Kind::Plain2d,
            "array" => Kind::Array,
            "3d" => Kind::ThreeD,
            "cube" => Kind::Cube,
            _ => Kind::Other,
        }
    }
}

/// One texture (BRTI) of a Switch 2 BNTX.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brti {
    /// Its name.
    pub name: String,
    /// nn::gfx's format (channels << 8 | type).
    pub format: u32,
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// Mip levels.
    pub levels: u32,
    /// What it is.
    pub kind: Kind,
    /// Where its data starts in the file.
    pub data: u64,
    /// Its data's size.
    pub size: u32,
    /// log2 of its block-linear blocks' height in GOBs.
    pub gobs: u32,
}

impl Brti {
    /// Its data in `b`, the whole file (`None` when it lies past `b`'s end).
    #[must_use]
    pub fn bytes<'a>(&self, b: &'a [u8]) -> Option<&'a [u8]> {
        let at = usize::try_from(self.data).ok()?;
        b.get(at..at.checked_add(self.size as usize)?)
    }
}

/// Each BRTI of a Switch 2 BNTX: `b` the start of the file, `total` its whole size. A texture whose fields do not fit
/// the file is left out. `None` when a header field lies past `b` but within the file: read more of it and ask again.
/// Not a BNTX: none.
#[must_use]
pub fn brtis(b: &[u8], total: u64) -> Option<Vec<Brti>> {
    let have = b.len() as u64;
    if have < 0x30 || &b[..4] != b"BNTX" {
        return if have < 0x30 && total > have { None } else { Some(Vec::new()) };
    }
    let count = rd32(&b[0x24..]);
    let info = rd64(&b[0x28..]);
    let mut out = Vec::new();
    // (a field at `at` of `n` bytes: Ok when it is in b, Err(true) when it is past b but in the file, Err(false) past
    // the file)
    let need = |at: u64, n: u64| -> Result<usize, bool> {
        if at <= have && have - at >= n { Ok(at as usize) } else { Err(at <= total && total - at >= n) }
    };
    for i in 0..u64::from(count.min(4096)) {
        let ptr = info.saturating_add(8 * i);
        if ptr > total || total - ptr < 8 {
            break;
        }
        macro_rules! field {
            ($at:expr, $n:expr) => {
                match need($at, $n) {
                    Ok(at) => at,
                    Err(true) => return None,
                    Err(false) => continue,
                }
            };
        }
        let p = rd64(&b[field!(ptr, 8)..]);
        let p = field!(p, 0x78);
        if &b[p..p + 4] != b"BRTI" {
            continue;
        }
        let no = rd64(&b[p + 0x60..]);
        let mips = rd64(&b[p + 0x70..]);
        let no_at = field!(no, 2);
        let nl = u64::from(rd16(&b[no_at..]));
        let name_at = field!(no.saturating_add(2), nl);
        let data = rd64(&b[field!(mips, 8)..]);
        let size = rd32(&b[p + 0x50..]);
        if size == 0 || nl == 0 || data > total || u64::from(size) > total - data {
            continue;
        }
        let view = b[p + 0x5C];
        let (depth, layers) = (rd32(&b[p + 0x2C..]), rd32(&b[p + 0x30..]));
        let kind = match view {
            1 if depth <= 1 && layers <= 1 => Kind::Plain2d,
            4 | 5 => Kind::Array,
            2 => Kind::ThreeD,
            3 | 8 => Kind::Cube,
            _ => Kind::Other,
        };
        out.push(Brti {
            name: String::from_utf8_lossy(&b[name_at..name_at + nl as usize]).into_owned(),
            format: rd32(&b[p + 0x1C..]),
            width: rd32(&b[p + 0x24..]),
            height: rd32(&b[p + 0x28..]),
            levels: u32::from(rd16(&b[p + 0x16..])),
            kind,
            data,
            size,
            gobs: rd32(&b[p + 0x34..]),
        });
    }
    Some(out)
}

/// A whole BNTX's texture `name` (its name as stored, case kept).
#[must_use]
pub fn find(b: &[u8], name: &str) -> Option<Brti> {
    brtis(b, b.len() as u64)?.into_iter().find(|t| t.name == name)
}

// ---- the index: every texture of the game, by name ----

/// One texture of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its file's RomFS path (`Tex/Grass_A_Alb/Grass_A_Alb.bntx.zs`... as the RomFS spells it).
    pub file: String,
    /// Its name.
    pub name: String,
    /// Its format, as the index writes it (hex of nn::gfx's).
    pub format: u32,
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// Mip levels.
    pub levels: u32,
    /// What it is.
    pub kind: Kind,
}

impl Entry {
    /// Its file's path without `.bntx.zs`: the folder its long form's image is in.
    #[must_use]
    pub fn stem(&self) -> &str {
        strip_ci(&self.file, ".bntx.zs").unwrap_or(&self.file)
    }

    /// `<file>:<name>`, as the log names it.
    #[must_use]
    pub fn label(&self) -> String {
        format!("{}:{}", self.file, self.name)
    }
}

/// `s` without `tail` at its end, matched without regard to case.
#[must_use]
pub fn strip_ci<'a>(s: &'a str, tail: &str) -> Option<&'a str> {
    let n = s.len().checked_sub(tail.len())?;
    (s.is_char_boundary(n) && s[n..].eq_ignore_ascii_case(tail)).then(|| &s[..n])
}

fn ci_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

/// The index's key: what it was made from (each texture file's RomFS path and size, in order). A changed RomFS has
/// another key, and the index is made again.
#[must_use]
pub fn index_key(files: &[(String, u64)]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (f, size) in files {
        for b in f.bytes().chain(size.to_le_bytes()) {
            h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
    format!("{h:016x} {}", files.len())
}

/// The index's text of the textures of each file (in the order given), with its key.
#[must_use]
pub fn index_text(key: &str, files: &[(String, Vec<Brti>)]) -> String {
    let mut s = format!(
        "{INDEX_HEAD}\n# made from this game folder's own RomFS: it stays on this PC, never share it\n# key\t{key}\n\
         # file\tname\tformat\twidth\theight\tlevels\tkind\toffset\tsize\n"
    );
    for (file, ts) in files {
        for t in ts {
            // (a name a line cannot hold, or a path cannot: left out)
            if t.name.bytes().any(|c| c < b' ' || c == b'/' || c == b'\\') {
                continue;
            }
            let _ = writeln!(
                s,
                "{file}\t{}\t{:x}\t{}\t{}\t{}\t{}\t{}\t{}",
                t.name,
                t.format,
                t.width,
                t.height,
                t.levels,
                t.kind.name(),
                t.data,
                t.size
            );
        }
    }
    s
}

/// The texture index, by name (then file), without regard to case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Index {
    entries: Vec<Entry>,
}

impl Index {
    /// The index of `text` when it is this version's and made with `key`; `None` when it must be made again.
    #[must_use]
    pub fn parse(text: &str, key: &str) -> Option<Index> {
        let mut lines = text.lines();
        if lines.next()? != INDEX_HEAD {
            return None;
        }
        let mut keyed = false;
        let mut entries = Vec::new();
        for line in lines {
            if let Some(k) = line.strip_prefix("# key\t") {
                keyed = k == key;
                if !keyed {
                    return None;
                }
                continue;
            }
            if line.starts_with('#') {
                continue;
            }
            let c: Vec<&str> = line.split('\t').collect();
            if c.len() != 9 || c[0].is_empty() || c[1].is_empty() {
                continue;
            }
            entries.push(Entry {
                file: c[0].to_owned(),
                name: c[1].to_owned(),
                format: u32::from_str_radix(c[2], 16).unwrap_or(0),
                width: c[3].parse().unwrap_or(0),
                height: c[4].parse().unwrap_or(0),
                levels: c[5].parse().unwrap_or(0),
                kind: Kind::parse(c[6]),
            });
        }
        keyed.then(|| Index::new(entries))
    }

    /// An index of these entries.
    #[must_use]
    pub fn new(mut entries: Vec<Entry>) -> Index {
        entries.sort_by(|a, b| ci_cmp(&a.name, &b.name).then_with(|| ci_cmp(&a.file, &b.file)));
        Index { entries }
    }

    /// Its entries, by name then file.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Whether it has none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries named `name` (any case): the first's place, and how many.
    fn named(&self, name: &str) -> (usize, usize) {
        let first = self.entries.partition_point(|e| ci_cmp(&e.name, name).is_lt());
        let n = self.entries[first..].iter().take_while(|e| ci_cmp(&e.name, name).is_eq()).count();
        (first, n)
    }

    /// A pack's image's path under `textures/` (`/` between folders, its extension taken off): the entry it
    /// replaces, or why not. `"a/b/name"`: texture `name` of `a/b.bntx.zs`; `"name"`: the one texture of that name.
    pub fn resolve(&self, stem: &str) -> Result<usize, String> {
        let (dir, name) = match stem.rfind('/') {
            Some(at) => (Some(&stem[..at]), &stem[at + 1..]),
            None => (None, stem),
        };
        let (first, count) = self.named(name);
        let found = match dir {
            None if count > 1 => {
                return Err(format!(
                    "{count} of the game's files have a texture named {name}: name the file (textures/<file>/{name}.png; \
                     Longshot.exe mod data lists them)"
                ));
            }
            None => (count == 1).then_some(first),
            Some(dir) => (first..first + count).find(|&k| self.entries[k].stem().eq_ignore_ascii_case(dir)),
        };
        let k =
            found.ok_or_else(|| "the game has no such texture (Longshot.exe mod data lists the names)".to_owned())?;
        if self.entries[k].kind != Kind::Plain2d {
            return Err(format!(
                "{} is an array, cube or 3D texture: only a plain 2D texture can be replaced",
                self.entries[k].name
            ));
        }
        Ok(k)
    }
}

// ---- the hashes kept from the last start: modcache/texture_hashes.txt, by the served file, its size and time ----

/// A texture's numbers, as worked out from a served file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// Where the file was (`romfs:<rel>` for the game's own, else a mod's file's path).
    pub source: String,
    /// The texture's name.
    pub name: String,
    /// The file's size.
    pub file_size: u64,
    /// Its last write (0: not known, the game's own).
    pub mtime: u64,
    /// The data's signature.
    pub signature: u64,
    /// Its full hash.
    pub hash: u64,
    /// Its size.
    pub size: u64,
}

/// The kept hashes of `text` (lines that do not read are left out).
#[must_use]
pub fn known_parse(text: &str) -> Vec<Known> {
    text.lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.splitn(7, '\t').collect();
            (c.len() == 7).then_some(())?;
            Some(Known {
                file_size: c[0].parse().ok()?,
                mtime: c[1].parse().ok()?,
                signature: u64::from_str_radix(c[2], 16).ok()?,
                hash: u64::from_str_radix(c[3], 16).ok()?,
                size: c[4].parse().ok()?,
                name: c[5].to_owned(),
                source: c[6].to_owned(),
            })
        })
        .collect()
}

/// The text of the kept hashes.
#[must_use]
pub fn known_text(known: &[Known]) -> String {
    let mut s = String::new();
    for k in known {
        let _ = writeln!(
            s,
            "{}\t{}\t{:016x}\t{:016x}\t{}\t{}\t{}",
            k.file_size, k.mtime, k.signature, k.hash, k.size, k.name, k.source
        );
    }
    s
}

#[cfg(test)]
mod tests;
