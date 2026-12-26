//! The game's resource size table (RESTBL): `System/Resource/ResourceSizeTable.<version>.rsizetable.zs`, a zstd frame
//! of it. The game sizes the buffer it loads a file into from the file's entry, so a mod's file larger than the game's
//! needs a larger entry, and a file a mod adds needs one of its own. Ported from `host/restbl.c` and the size table's
//! merge of `game/mods.c` (`fit_sizes`, before #2411 deleted it).
//!
//! **The table.** Little-endian: `"RESTBL"`, u32 version (1), u32 name length (160), u32 hashed count, u32 named count;
//! the hashed entries `{u32 crc32 of the key, u32 size}`, sorted by the hash; the named entries `{key, NUL-padded to the
//! name length; u32 size}`, the keys whose hash collides with another's. A key is a RomFS path without `.zs` or `.mc`
//! ([`key`]).
//!
//! **The fit** ([`fit`]). When the mods serve files, the game's own table is served with every mod's table for this
//! game version merged in (an entry larger than the game's wins), the entries of tables made for another version only
//! for their own mod's files, and the entry of every file a mod serves raised to what its size needs: two mods that
//! each grow files load together. The button prompts' font entry is raised in it first, as `host/prompts.c` raises it
//! in the table it serves without mods. [`crate::layers::Builder::fit_sizes`] writes it to the cache and serves it.
//!
//! **The estimates** are the game's, measured against the 1.1.1 table and its own files: most types take the
//! decompressed size plus at most 400 bytes (alignment, a header), a few a multiple of it (the largest seen: bfres and
//! bgyml 10.6, bcul 5, bntx 3.65, bkprcb 2.73, bkprb 2.53, bkres 2.06, bbox 1.91, asb 1.42; bgyml and bkres also a
//! constant of up to 8 KiB). A type the table does not list takes 1.5 times its size plus 8 KiB, as TOTK's does. A file
//! that grew takes its entry in proportion (the same allowance per byte as the game's own copy), not TOTK's per-type
//! factor: the types whose entry is a multiple of the size vary from file to file here. A BYML file that grew takes
//! more still ([`BYML_GROWTH`]). The members of packs (TOTK
//! sizes them each) are left out: the game's packs are sized as a whole.
//!
//! From valentderah/totk-pc-recomp `runtime/restbl.c` and `runtime/mods.c` (MIT):
//!
//! > Copyright (c) 2026 Valiantsin Dzerakh
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
//! > documentation files (the "Software"), to deal in the Software without restriction, including without limitation
//! > the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and
//! > to permit persons to whom the Software is furnished to do so, subject to the following conditions:
//! >
//! > The above copyright notice and this permission notice shall be included in all copies or substantial portions of
//! > the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO
//! > THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! > AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF
//! > CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS
//! > IN THE SOFTWARE.

use std::path::{Path, PathBuf};

use crate::layers::{self, Table};

/// The header's bytes: magic, version, name length, the two counts.
const HEADER: usize = 22;
/// A named entry's key field, at most (the game's is 160).
pub const NAME_MAX: u32 = 4096;
/// A table the fit reads, at most (decoded).
pub const READ_MAX: usize = 64 << 20;
/// An entry, at most: past it an estimate stops (the C's `clamp32`).
pub const ENTRY_MAX: u32 = 0xFFFF_FFF0;
/// The most a mod's own table may set an entry to (256 MiB, past any resource of the game's): one larger is held to it,
/// and said naming the table, so a table cannot make the game size its load buffers near 4 GiB.
pub const MOD_ENTRY_MAX: u32 = 256 << 20;
/// The button prompts' font, whose entry the prompts raise in the game's table (`host/prompts.c`'s `FONT_ROMFS`).
pub const PROMPTS_FONT: &str = "Font2/Scalable/External.Nin_Ounce_NVN2.bfotf.zs";
/// The merged table's file in the cache folder.
pub const MERGED_FILE: &str = "rsizetable.zs";

/// Why bytes are not a size table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RestblError {
    /// Too short, or no `"RESTBL"` at the start.
    #[error("not a resource size table (no RESTBL header)")]
    NotATable,
    /// The name length is 0 or past [`NAME_MAX`].
    #[error("a resource size table's name length is {0}: not 1 to 4096")]
    BadNameLength(u32),
    /// The counts do not add up to the bytes after the header.
    #[error("a resource size table's entries do not fill its bytes")]
    BadLength,
}

impl RestblError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            RestblError::NotATable => "restbl.not_a_table",
            RestblError::BadNameLength(_) => "restbl.bad_name_length",
            RestblError::BadLength => "restbl.bad_length",
        }
    }
}

/// A resource size table, decoded (`Restbl`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restbl {
    version: u32,
    name_len: u32,
    /// `(crc32 of the key, size)`, sorted by the hash.
    hashed: Vec<(u32, u32)>,
    /// `(key field: name_len bytes, NUL-padded; size)`, in the file's order.
    named: Vec<(Vec<u8>, u32)>,
}

fn rd32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The CRC-32 (IEEE, reflected) of a key: its hashed entry's hash.
#[must_use]
pub fn crc32(key: &str) -> u32 {
    crate::crc::crc32(key.as_bytes())
}

/// The table's key of a RomFS path: the path without a trailing `.zs` or `.mc`.
#[must_use]
pub fn key(path: &str) -> &str {
    path.strip_suffix(".zs").or_else(|| path.strip_suffix(".mc")).unwrap_or(path)
}

/// Whether a layers key (lower case, `/`) is a size table's, of any game version.
#[must_use]
pub fn is_size_table(key: &str) -> bool {
    key.starts_with("system/resource/resourcesizetable.") && key.len() > 14 && key.ends_with(".rsizetable.zs")
}

/// Whether a named entry's key field holds `key`: its bytes, then a NUL.
fn name_is(field: &[u8], key: &str) -> bool {
    let k = key.as_bytes();
    field.len() > k.len() && &field[..k.len()] == k && field[k.len()] == 0
}

impl Restbl {
    /// The table of a decoded RESTBL.
    pub fn parse(data: &[u8]) -> Result<Restbl, RestblError> {
        if data.len() < HEADER || &data[..6] != b"RESTBL" {
            return Err(RestblError::NotATable);
        }
        let (version, name_len, nh, nn) = (rd32(data, 6), rd32(data, 10), rd32(data, 14), rd32(data, 18));
        if name_len == 0 || name_len > NAME_MAX {
            return Err(RestblError::BadNameLength(name_len));
        }
        let entry = u64::from(name_len) + 4;
        if u64::from(nh) * 8 + u64::from(nn) * entry != (data.len() - HEADER) as u64 {
            return Err(RestblError::BadLength);
        }
        let hashed = (0..nh as usize).map(|i| (rd32(data, HEADER + i * 8), rd32(data, HEADER + i * 8 + 4))).collect();
        let at = HEADER + nh as usize * 8;
        let named = data[at..]
            .chunks_exact(entry as usize)
            .map(|e| (e[..name_len as usize].to_vec(), rd32(e, name_len as usize)))
            .collect();
        Ok(Restbl { version, name_len, hashed, named })
    }

    /// The number of entries, hashed and named.
    #[must_use]
    pub fn len(&self) -> usize {
        self.hashed.len() + self.named.len()
    }

    /// Whether it has no entry.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn named_of(&self, key: &str) -> Option<usize> {
        if key.len() >= self.name_len as usize {
            return None;
        }
        self.named.iter().position(|(f, _)| name_is(f, key))
    }

    /// The position of `hash` in the hashed entries, or where it would go.
    fn hashed_at(&self, hash: u32) -> Result<usize, usize> {
        self.hashed.binary_search_by_key(&hash, |&(h, _)| h)
    }

    /// A key's entry: its named entry, else its hash's.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<u32> {
        if let Some(i) = self.named_of(key) {
            return Some(self.named[i].1);
        }
        self.hashed_at(crc32(key)).ok().map(|i| self.hashed[i].1)
    }

    /// The hashed entry of `hash` raised to `size` (added when missing): whether the table changed.
    fn raise_hash(&mut self, hash: u32, size: u32) -> bool {
        match self.hashed_at(hash) {
            Ok(i) if self.hashed[i].1 >= size => false,
            Ok(i) => {
                self.hashed[i].1 = size;
                true
            }
            Err(i) => {
                self.hashed.insert(i, (hash, size));
                true
            }
        }
    }

    /// A key's entry raised to `size`: its named entry when it has one, else its hash's (added when missing). Whether
    /// the table changed.
    pub fn raise(&mut self, key: &str, size: u32) -> bool {
        match self.named_of(key) {
            Some(i) if self.named[i].1 >= size => false,
            Some(i) => {
                self.named[i].1 = size;
                true
            }
            None => self.raise_hash(crc32(key), size),
        }
    }

    /// A key's named entry raised to `size` (added when missing): for a key whose CRC is another file's hashed entry.
    /// A key too long for the table's names goes to its hash's entry all the same. Whether the table changed.
    pub fn raise_named(&mut self, key: &str, size: u32) -> bool {
        if key.len() >= self.name_len as usize {
            return self.raise_hash(crc32(key), size);
        }
        match self.named_of(key) {
            Some(i) if self.named[i].1 >= size => false,
            Some(i) => {
                self.named[i].1 = size;
                true
            }
            None => {
                let mut field = key.as_bytes().to_vec();
                field.resize(self.name_len as usize, 0);
                self.named.push((field, size));
                true
            }
        }
    }

    /// Whether a hashed entry has `key`'s CRC.
    #[must_use]
    pub fn has_hash_of(&self, key: &str) -> bool {
        self.hashed_at(crc32(key)).is_ok()
    }

    /// Every entry of `shipped` (a mod's table) larger than `base`'s (the game's), or missing from it, raised in this
    /// one, at most to [`MOD_ENTRY_MAX`] (the entries held to it counted in `clamped`). A named entry only when the two
    /// tables' name lengths agree. The number of entries raised.
    pub fn merge(&mut self, base: &Restbl, shipped: &Restbl, clamped: &mut usize) -> usize {
        let mut raised = 0;
        let mut bound = |size: u32| {
            if size > MOD_ENTRY_MAX {
                *clamped += 1;
            }
            size.min(MOD_ENTRY_MAX)
        };
        for &(hash, size) in &shipped.hashed {
            let size = bound(size);
            if base.hashed_at(hash).is_ok_and(|k| base.hashed[k].1 >= size) {
                continue;
            }
            raised += usize::from(self.raise_hash(hash, size));
        }
        if shipped.name_len != self.name_len {
            return raised;
        }
        for (field, size) in &shipped.named {
            let size = &bound(*size);
            // (the key: the field up to its first NUL)
            let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
            let key = String::from_utf8_lossy(&field[..end]);
            if base.get(&key).is_some_and(|have| have >= *size) {
                continue;
            }
            match self.named_of(&key) {
                Some(i) => {
                    if self.named[i].1 < *size {
                        self.named[i].1 = *size;
                        raised += 1;
                    }
                }
                None => {
                    self.named.push((field.clone(), *size));
                    raised += 1;
                }
            }
        }
        raised
    }

    /// The table as a decoded RESTBL.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out =
            Vec::with_capacity(HEADER + self.hashed.len() * 8 + self.named.len() * (self.name_len as usize + 4));
        out.extend_from_slice(b"RESTBL");
        for v in [self.version, self.name_len, self.hashed.len() as u32, self.named.len() as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for &(h, s) in &self.hashed {
            out.extend_from_slice(&h.to_le_bytes());
            out.extend_from_slice(&s.to_le_bytes());
        }
        for (field, s) in &self.named {
            out.extend_from_slice(field);
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }
}

/// The factor a type's entry needs over its decompressed size (1000 = 1.0); 0 for a type the table never lists. The
/// type is the key's last extension (the game's keys carry more than one: `x.anim.bfres`, `x.child.bake_ao.extm`).
fn type_factor(key: &str) -> u64 {
    const TYPES: &[(&str, u64)] = &[
        ("bfres", 10700),
        ("bgyml", 10700),
        ("bcul", 5000),
        ("bntx", 3650),
        ("bkprcb", 2730),
        ("bkprb", 2530),
        ("bkres", 2060),
        ("bbox", 1910),
        ("asb", 1420),
        ("bars", 1370),
        ("blarc", 1270),
        ("byml", 1120),
        ("bphsc", 1050),
        ("sarc", 1030),
        ("extm", 1000),
        ("pack", 1000),
        ("bphsh", 1000),
        ("hght", 1000),
        ("mate", 1000),
        ("ainb", 1000),
        ("bpvsts", 1000),
        ("baev", 1000),
        ("bfevfl", 1000),
        ("bphnm", 1000),
        ("flnt", 1000),
        ("bphcl", 1000),
        ("bklight", 1000),
        ("bkprmb", 1000),
        ("tscb", 1000),
        ("bfotf", 1000),
        ("bfttf", 1000),
        ("bfarc", 1000),
        ("bfsha", 1000),
        ("belnk", 1000),
        ("wbr", 1000),
        ("genvb", 1000),
        ("bslnk", 1000),
        ("baatarc", 1000),
        ("bagst", 1000),
        ("bwav", 0),
        ("webm", 0),
    ];
    let leaf = key.rsplit('/').next().unwrap_or(key);
    let Some((_, ext)) = leaf.rsplit_once('.') else { return 1500 };
    TYPES.iter().find(|(t, _)| *t == ext).map_or(1500, |&(_, f)| f)
}

fn clamp32(v: u128) -> u32 {
    v.min(u128::from(ENTRY_MAX)) as u32
}

/// The entry a file of the key's type and decompressed size needs when the game has none for it, rounded up to 4 KiB;
/// 0 for a type the table never lists (streamed sound).
#[must_use]
pub fn estimate(key: &str, size: u64) -> u32 {
    let f = type_factor(key);
    if f == 0 {
        return 0;
    }
    let e = (u128::from(size) * u128::from(f)).div_ceil(1000) + 8192;
    clamp32((e + 4095) & !4095)
}

/// Entry bytes a grown BYML parameter file (`.bgyml`, `.byml`) gets at least for each byte it grew, on top of its
/// entry and [`BYML_SLACK`].
///
/// Such a file is parsed into objects in the heap its entry sizes, and what a mod adds to one is mostly list elements,
/// which cost far more there than their bytes: over the game's 5,602 ControllerSetParam files the entry is 6,619 + 1.04
/// a byte + 60 to 180 an element of each list, over its 170 ClothParam files 4,653 + 1.90 a byte + 289 a mesh + 31 a
/// collision shape. A player's ControllerSetParam grown from 15,256 to 56,116 bytes needs about 178,600 by that fit;
/// in proportion it got 125,664 and the game's loading thread failed on a null object. This allowance is twice what
/// the fits ask of such growth (the C's `RESTBL_BYML_GROWTH`).
pub const BYML_GROWTH: u64 = 8;
/// Entry bytes a grown BYML parameter file gets on top of [`BYML_GROWTH`] a byte (the C's `RESTBL_BYML_SLACK`).
pub const BYML_SLACK: u64 = 4096;

/// The entry of a file the game lists with `entry` for its own copy of `old` bytes (decompressed), now `new_size`:
/// raised in proportion, and never by less than the growth itself (a BYML file never by less than [`BYML_GROWTH`] a
/// byte grown plus [`BYML_SLACK`]), rounded up to 32 bytes; never lowered.
#[must_use]
pub fn grow(key: &str, entry: u32, old: u64, new_size: u64) -> u32 {
    if new_size <= old {
        return entry;
    }
    if old == 0 {
        return estimate(key, new_size).max(entry);
    }
    let grown = u128::from(new_size - old);
    let scaled = (u128::from(entry) * u128::from(new_size)).div_ceil(u128::from(old));
    let mut e = scaled.max(u128::from(entry) + grown);
    if key.ends_with(".bgyml") || key.ends_with(".byml") {
        e = e.max(u128::from(entry) + grown * u128::from(BYML_GROWTH) + u128::from(BYML_SLACK));
    }
    clamp32((e + 31) & !31)
}

// ---- the fit

/// What the fit reads and writes of the host: the game's RomFS, the mods' files, the cache. [`HostSizes`] is the
/// game's; tests give their own.
pub trait SizeHost {
    /// The game's table's RomFS path (`System/Resource/ResourceSizeTable.*.rsizetable.zs`, the first of the folder's
    /// listing whose name matches in any case), `None` when the RomFS has none.
    fn game_table(&self) -> Option<String>;
    /// A `.zs` file of the game's RomFS decoded whole, at most [`READ_MAX`] bytes.
    fn game_zs(&self, rel: &str) -> Option<Vec<u8>>;
    /// The game's file a RomFS path names, its letters in any case: its spelling in the RomFS and its size.
    fn game_file(&self, rel: &str) -> Option<(String, u64)>;
    /// The size a `.zs` file of the game's RomFS decodes to (0 when there is none).
    fn game_zs_size(&self, rel: &str) -> u64;
    /// A host `.zs` file (a mod's) decoded whole, at most [`READ_MAX`] bytes.
    fn host_zs(&self, path: &Path) -> Option<Vec<u8>>;
    /// The size a host `.zs` file decodes to, as its frame says (0 when there is none).
    fn host_zs_size(&self, path: &Path) -> u64;
    /// A host file's size.
    fn host_size(&self, path: &Path) -> Option<u64>;
    /// The entry the button prompts' font needs in a table whose entry for the game's font is `entry`
    /// (`hos_prompts_font_entry`: `entry` when that fits, 0 when no prompts' font is served).
    fn prompts_font_entry(&self, entry: u32) -> u32;
    /// `data` written as a zstd frame at `path`, whole or not at all: whether written.
    fn write_zs(&self, path: &Path, data: &[u8]) -> bool;
}

/// The host's side of the fit, through `host-sys`.
#[derive(Debug, Default, Clone, Copy)]
pub struct HostSizes;

impl SizeHost for HostSizes {
    fn game_table(&self) -> Option<String> {
        let entries = host_sys::romfs::list("System/Resource")?;
        entries
            .into_iter()
            .find(|e| {
                let n = e.name.to_ascii_lowercase();
                !e.is_dir && n.starts_with("resourcesizetable.") && n.ends_with(".rsizetable.zs")
            })
            .map(|e| format!("System/Resource/{}", e.name))
    }
    fn game_zs(&self, rel: &str) -> Option<Vec<u8>> {
        host_sys::romfs::read_zs(rel, READ_MAX)
    }
    fn game_file(&self, rel: &str) -> Option<(String, u64)> {
        let spelled = host_sys::romfs::case(rel)?;
        let size = host_sys::romfs::stat(&spelled)?;
        Some((spelled, size))
    }
    fn game_zs_size(&self, rel: &str) -> u64 {
        host_sys::romfs::zs_content_size(rel)
    }
    fn host_zs(&self, path: &Path) -> Option<Vec<u8>> {
        host_sys::files::zs_read(path, READ_MAX)
    }
    fn host_zs_size(&self, path: &Path) -> u64 {
        host_sys::files::zs_content_size(path)
    }
    fn host_size(&self, path: &Path) -> Option<u64> {
        std::fs::metadata(path).ok().map(|m| m.len())
    }
    fn prompts_font_entry(&self, entry: u32) -> u32 {
        host_sys::prompts::font_entry(entry)
    }
    fn write_zs(&self, path: &Path, data: &[u8]) -> bool {
        if let Some(dir) = path.parent() {
            // (the cache folder, made at its first file; a failure shows as the write's)
            let _ = std::fs::create_dir_all(dir);
        }
        host_sys::files::zs_write(path, data)
    }
}

/// What the fit made of the layers' files.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fit {
    /// The game's table's key (lower case, `/`): the path the merged table is served at.
    pub key: String,
    /// The merged table (decoded), `None` when the game's fits every file as it is.
    pub table: Option<Vec<u8>>,
    /// Mods' tables read.
    pub tables: usize,
    /// Their entries merged in.
    pub merged: usize,
    /// Entries raised for the mods' files.
    pub raised: usize,
    /// Of those, entries estimated for files the game has not.
    pub estimated: usize,
}

/// Why no table was fitted: the layers serve the last mod's own table, if one has it, as they would anyway.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FitError {
    /// The RomFS has no size table (or its index is not read).
    #[error("the game's RomFS has no resource size table")]
    NoGameTable,
    /// The game's table could not be read or is not one.
    #[error("cannot read the resource size table {0}")]
    GameTableUnread(String),
}

impl FitError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            FitError::NoGameTable => "restbl.no_game_table",
            FitError::GameTableUnread(_) => "restbl.game_table_unread",
        }
    }
}

/// The game's size table fitted to the files the layers serve (`fit_sizes`): `Ok(None)` when they serve no file and
/// carry no table (nothing to fit). The tables the mods carry are the layers' entries at a size table's path; a
/// table at the game's own path is merged whole, one at another version's path gives only the entries of its own mod's
/// files. Then each file the layers serve (a mod's top copy or a file made of the copies) gets the entry its decoded
/// size needs: grown in proportion from the game's entry for its own copy (found in the game's case when the mod's
/// differs), or for a file the game has not, estimated unless a mod's table gives one. A file the game has with no
/// entry is left alone: the game sizes it without the table (streamed).
pub fn fit(table: &Table, host: &dyn SizeHost) -> Result<Option<Fit>, FitError> {
    let shipped: Vec<(&str, &layers::Entry)> = table.iter().filter(|(k, e)| !e.is_dir() && is_size_table(k)).collect();
    let files: Vec<&layers::Entry> =
        table.iter().filter(|(k, e)| !e.is_dir() && !is_size_table(k)).map(|(_, e)| e).collect();
    if shipped.is_empty() && files.iter().all(|e| e.served().is_none()) {
        return Ok(None);
    }
    let rel = host.game_table().ok_or(FitError::NoGameTable)?;
    let sizes_key = layers::key(&rel);
    let base = host
        .game_zs(&rel)
        .and_then(|raw| Restbl::parse(&raw).ok())
        .ok_or_else(|| FitError::GameTableUnread(rel.clone()))?;
    let mut out = base.clone();
    let mut res = Fit { key: sizes_key.clone(), ..Fit::default() };

    // (the game's own table, the button prompts' font entry raised in it as host/prompts.c raises it without mods)
    let font_key = key(PROMPTS_FONT);
    if let Some(entry) = base.get(font_key) {
        let need = host.prompts_font_entry(entry);
        if need > entry {
            out.raise(font_key, need);
        }
    }

    for (k, e) in &shipped {
        for copy in e.copies() {
            let Some(t) = host.host_zs(&copy.host).and_then(|raw| Restbl::parse(&raw).ok()) else {
                host_sys::log::info(&format!("mods: {} is not a resource size table: left out", copy.host.display()));
                continue;
            };
            res.tables += 1;
            if *k == sizes_key {
                let mut clamped = 0;
                res.merged += out.merge(&base, &t, &mut clamped);
                if clamped > 0 {
                    host_sys::log::info(&format!(
                        "mods: {}: {clamped} resource size entries past {} MiB, held to it",
                        copy.host.display(),
                        MOD_ENTRY_MAX >> 20
                    ));
                }
                continue;
            }
            // (another version's table: the entries of its own mod's files)
            for f in &files {
                if f.top().is_some_and(|top| top.layer == copy.layer)
                    && let Some(size) = t.get(key(f.rel()))
                {
                    if size > MOD_ENTRY_MAX {
                        host_sys::log::info(&format!(
                            "mods: {}: the resource size entry of {} past {} MiB, held to it",
                            copy.host.display(),
                            f.rel(),
                            MOD_ENTRY_MAX >> 20
                        ));
                    }
                    res.merged += usize::from(out.raise(key(f.rel()), size.min(MOD_ENTRY_MAX)));
                }
            }
        }
    }

    for f in &files {
        let Some(served) = f.served() else { continue };
        let rel = f.rel();
        let zs = rel.len() >= 3 && rel.as_bytes()[rel.len() - 3..].eq_ignore_ascii_case(b".zs");
        let now = if zs {
            host.host_zs_size(served)
        } else if f.made().is_some() {
            host.host_size(served).unwrap_or(0)
        } else {
            f.top().map_or(0, |t| t.size)
        };
        let mut k = key(rel).to_owned();
        let want = if let Some((game, game_size)) = host.game_file(rel) {
            let entry = match base.get(&k) {
                Some(entry) => entry,
                // (the mod's path in another case than the game's: the CRC is of the game's spelling)
                None if game != rel => match base.get(key(&game)) {
                    Some(entry) => {
                        k = key(&game).to_owned();
                        entry
                    }
                    None => continue,
                },
                None => continue,
            };
            let was = if zs { host.game_zs_size(&game) } else { game_size };
            grow(&k, entry, was, now)
        } else {
            // (a file the game has not: a hashed entry of the game's with its CRC is another file's, so it gets a
            // named entry of its own; else one a mod's table gave stands)
            let collides = base.has_hash_of(&k);
            if out.named_of(&k).is_some() || (!collides && out.get(&k).is_some()) {
                continue;
            }
            let want = estimate(&k, now);
            res.estimated += usize::from(want != 0);
            if collides {
                res.raised += usize::from(want != 0 && out.raise_named(&k, want));
                continue;
            }
            want
        };
        res.raised += usize::from(want != 0 && out.raise(&k, want));
    }

    if res.merged > 0 || res.raised > 0 {
        res.table = Some(out.to_bytes());
    }
    Ok(Some(res))
}

/// Where the merged table is written: the cache folder's [`MERGED_FILE`].
#[must_use]
pub fn merged_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(MERGED_FILE)
}

#[cfg(test)]
pub(crate) mod tests;
