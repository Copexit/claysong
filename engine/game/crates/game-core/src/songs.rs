//! The songs Hero can learn, read from the player's own game: the actors of the game's actor table
//! (`RSDB/ActorInfo.Product.<n>.rstbl.byml.zs`, the last by name) whose names start with `Item_Melody_`.
//!
//! A song is an item actor of that kind that is never a pouch content: Hero knows it by its `IsGet.<actor>` flag
//! ([`crate::items`] reads them). Nothing of the game is in this file or in the build: the names are the player's
//! RomFS's, read once (at the items' first use of a song) and kept.
//!
//! The table is a BYML document whose root is an array of dictionaries, each with its key in `__RowId` (a string). Only
//! the rows' keys are read here, every offset checked against the bytes (the same reading as the content reader's
//! `content.read` of a table, host/mod_read.c, kept to what the songs need).

use crate::layout::songs as layout;

/// The songs the player's game has (`game_song_names`): the item actors named `Item_Melody_*` of its actor table, in
/// byte order, at most [`layout::SONGS_MAX`]. Empty when the RomFS has no table (and said in the log when the table
/// is there but cannot be read).
#[must_use]
pub fn names() -> Vec<String> {
    match table_keys() {
        Ok(Some(keys)) => songs_of(&keys),
        Ok(None) => Vec::new(),
        Err(why) => {
            host_sys::log::info(&format!("items: the songs: {why} (no song is reported learned)"));
            Vec::new()
        }
    }
}

/// The actor whose name hashes to `h` ([`crate::flags::hash`]) in the player's actor table: the game's own name.
/// The table's names are read once, at the first ask, and kept. `None` when no actor has it or no table is read.
#[must_use]
pub fn actor_of_hash(h: u32) -> Option<String> {
    static KEYS: std::sync::OnceLock<Vec<Vec<u8>>> = std::sync::OnceLock::new();
    of_hash(KEYS.get_or_init(|| table_keys().ok().flatten().unwrap_or_default()), h)
}

/// The event whose name hashes to `h` in the player's event table (`RSDB/EventSetting.Product.<n>...`, the last by
/// name): the game's own name, as a teleport's arrival names it. Read once, at the first ask, and kept.
#[must_use]
pub fn event_of_hash(h: u32) -> Option<String> {
    static KEYS: std::sync::OnceLock<Vec<Vec<u8>>> = std::sync::OnceLock::new();
    of_hash(KEYS.get_or_init(|| table_keys_of(layout::EVENT_TABLE_PREFIX).ok().flatten().unwrap_or_default()), h)
}

pub(crate) fn of_hash(keys: &[Vec<u8>], h: u32) -> Option<String> {
    crate::pins::of_hash(keys, h)
}

/// The row keys of the player's actor table (the last by name), `None` when the RomFS has none.
fn table_keys() -> Result<Option<Vec<Vec<u8>>>, String> {
    table_keys_of(layout::ACTOR_TABLE_PREFIX)
}

/// The row keys of the player's table named `prefix`, a number and [`layout::ACTOR_TABLE_SUFFIX`] (the last by name),
/// `None` when the RomFS has none.
fn table_keys_of(prefix: &str) -> Result<Option<Vec<Vec<u8>>>, String> {
    let Some(entries) = host_sys::romfs::list(layout::TABLE_DIR) else { return Ok(None) };
    let best = entries
        .iter()
        .map(|e| e.name.as_str())
        .filter(|n| {
            n.len() > layout::ACTOR_TABLE_SUFFIX.len()
                && n.len() < layout::TABLE_NAME_MAX
                && n.starts_with(prefix)
                && n.ends_with(layout::ACTOR_TABLE_SUFFIX)
        })
        .max();
    let Some(best) = best else { return Ok(None) };
    let path = format!("{}/{best}", layout::TABLE_DIR);
    let read = host_sys::romfs::read_zs(&path, layout::TABLE_MAX).ok_or("it cannot be read");
    read.and_then(|data| row_keys(&data)).map(Some).map_err(|why| format!("{path}: {why}"))
}

/// The songs among a table's row keys: those that start with [`layout::SONG_PREFIX`] (and are more than it), are item
/// names ([`crate::items::name_ok`]), at most [`layout::SONGS_MAX`].
fn songs_of(keys: &[Vec<u8>]) -> Vec<String> {
    keys.iter()
        .filter(|k| k.len() > layout::SONG_PREFIX.len() && k.starts_with(layout::SONG_PREFIX.as_bytes()))
        .filter_map(|k| core::str::from_utf8(k).ok())
        .filter(|k| crate::items::name_ok(k))
        .take(layout::SONGS_MAX)
        .map(str::to_owned)
        .collect()
}

/// A BYML document's bytes, read in place: every read checked against them.
struct Doc<'a> {
    d: &'a [u8],
    be: bool,
    /// The key and string tables' offsets (0: none), and their counts.
    keys: usize,
    strs: usize,
    nkeys: u32,
    nstrs: u32,
    root: usize,
}

impl<'a> Doc<'a> {
    /// An unsigned number of `bytes` bytes at `o`, in the document's byte order (0 for bytes past the end, which the
    /// callers check first).
    fn rd(&self, o: usize, bytes: usize) -> u32 {
        let mut v = 0u32;
        for i in 0..bytes {
            let at = if self.be { bytes - 1 - i } else { i };
            let b = o.checked_add(at).and_then(|a| self.d.get(a)).copied().unwrap_or(0);
            v |= u32::from(b) << (8 * i);
        }
        v
    }

    /// Whether `len` bytes at `o` are in the document.
    fn fits(&self, o: usize, len: usize) -> bool {
        o <= self.d.len() && len <= self.d.len() - o
    }

    fn byte(&self, o: usize) -> u8 {
        self.d.get(o).copied().unwrap_or(0)
    }

    /// A string table's count (0 for none), `None` when `off` is no table.
    fn table_count(&self, off: usize) -> Option<u32> {
        if off == 0 {
            return Some(0);
        }
        if !self.fits(off, 4) || self.byte(off) != layout::BYML_STRING_TABLE {
            return None;
        }
        let c = self.rd(off + 1, 3);
        self.fits(off + 4, (c as usize + 1) * 4).then_some(c)
    }

    fn open(d: &'a [u8]) -> Result<Self, &'static str> {
        if d.len() < layout::BYML_HEADER || !(d.starts_with(b"BY") || d.starts_with(b"YB")) {
            return Err("not a BYML document");
        }
        let mut x = Self { d, be: d[0] == b'B', keys: 0, strs: 0, nkeys: 0, nstrs: 0, root: 0 };
        if !layout::BYML_VERSIONS.contains(&x.rd(2, 2)) {
            return Err("a BYML version this does not read");
        }
        x.keys = x.rd(4, 4) as usize;
        x.strs = x.rd(8, 4) as usize;
        x.root = x.rd(12, 4) as usize;
        let (Some(nk), Some(ns)) = (x.table_count(x.keys), x.table_count(x.strs)) else {
            return Err("its key or string table is broken");
        };
        x.nkeys = nk;
        x.nstrs = ns;
        Ok(x)
    }

    /// String `i` of the table at `off` (of `count`): its bytes before its NUL, `None` when it is not one.
    fn table_str(&self, off: usize, count: u32, i: u32) -> Option<&'a [u8]> {
        if off == 0 || i >= count {
            return None;
        }
        let at = off + 4 + 4 * i as usize;
        let (a, b) = (self.rd(at, 4) as usize, self.rd(at + 4, 4) as usize);
        if a > b || !self.fits(off + a, b - a) {
            return None;
        }
        let s = &self.d[off + a..off + b];
        let end = s.iter().position(|&c| c == 0)?;
        Some(&s[..end])
    }

    /// The index of a key in the key table.
    fn key_index(&self, key: &str) -> Option<u32> {
        (0..self.nkeys).find(|&i| self.table_str(self.keys, self.nkeys, i) == Some(key.as_bytes()))
    }
}

/// Every string of a BYML document (its key table's, then its string table's): the names a map's placements file
/// holds.
pub(crate) fn byml_strings(d: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    let x = Doc::open(d)?;
    let mut out = Vec::new();
    for (off, n) in [(x.keys, x.nkeys), (x.strs, x.nstrs)] {
        out.extend((0..n).filter_map(|i| x.table_str(off, n, i)).map(<[u8]>::to_vec));
    }
    Ok(out)
}

/// The row keys of a table (a BYML document whose root is an array of dictionaries, each with a string `__RowId`),
/// sorted in byte order. A row with no such key is left out; a document that is not such a table is an error.
fn row_keys(d: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    let x = Doc::open(d)?;
    let root = x.root;
    if root == 0 || !x.fits(root, 4) || x.byte(root) != layout::BYML_ARRAY {
        return Err("its root is not an array of rows");
    }
    let count = x.rd(root + 1, 3);
    let vals = root + 4 + ((count as usize + 3) & !3);
    if count > layout::ROWS_MAX || !x.fits(root + 4, count as usize) || !x.fits(vals, count as usize * 4) {
        return Err("its array of rows does not fit");
    }
    let mut keys = Vec::new();
    let Some(row_id) = x.key_index(layout::ROW_ID) else { return Ok(keys) };
    for i in 0..count as usize {
        let off = x.rd(vals + 4 * i, 4) as usize;
        if x.byte(root + 4 + i) != layout::BYML_DICT || !x.fits(off, 4) || x.byte(off) != layout::BYML_DICT {
            continue;
        }
        let n = x.rd(off + 1, 3) as usize;
        if !x.fits(off + 4, n * 8) {
            continue;
        }
        if let Some(e) = (0..n).map(|k| off + 4 + 8 * k).find(|&e| x.rd(e, 3) == row_id)
            && x.byte(e + 3) == layout::BYML_STRING
            && let Some(s) = x.table_str(x.strs, x.nstrs, x.rd(e + 4, 4))
        {
            keys.push(s.to_vec());
        }
    }
    keys.sort();
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A string table's bytes (little-endian), at its offset in the document.
    fn string_table(strings: &[&str]) -> Vec<u8> {
        let n = strings.len();
        let mut t = vec![layout::BYML_STRING_TABLE, n as u8, 0, 0];
        let mut at = 4 + 4 * (n + 1);
        let mut body = Vec::new();
        for s in strings {
            t.extend_from_slice(&(at as u32).to_le_bytes());
            body.extend_from_slice(s.as_bytes());
            body.push(0);
            at += s.len() + 1;
        }
        t.extend_from_slice(&(at as u32).to_le_bytes());
        t.extend_from_slice(&body);
        while t.len() % 4 != 0 {
            t.push(0);
        }
        t
    }

    /// A table whose rows' `__RowId` are `rows`.
    fn table(rows: &[&str]) -> Vec<u8> {
        let keys = string_table(&["__RowId"]);
        let strs = string_table(rows);
        let (koff, soff) = (16, 16 + keys.len());
        let root = soff + strs.len();
        let n = rows.len();
        let vals = root + 4 + ((n + 3) & !3);
        let dicts = vals + 4 * n;
        let mut d = b"YB".to_vec();
        d.extend_from_slice(&2u16.to_le_bytes());
        for o in [koff, soff, root] {
            d.extend_from_slice(&(o as u32).to_le_bytes());
        }
        d.extend_from_slice(&keys);
        d.extend_from_slice(&strs);
        d.extend_from_slice(&[layout::BYML_ARRAY, n as u8, 0, 0]);
        d.extend(core::iter::repeat_n(layout::BYML_DICT, n));
        d.resize(vals, 0);
        for i in 0..n {
            d.extend_from_slice(&((dicts + 12 * i) as u32).to_le_bytes());
        }
        for i in 0..n {
            d.extend_from_slice(&[layout::BYML_DICT, 1, 0, 0]);
            d.extend_from_slice(&[0, 0, 0, layout::BYML_STRING]);
            d.extend_from_slice(&(i as u32).to_le_bytes());
        }
        d
    }

    #[test]
    fn the_rows_keys_are_read_sorted() {
        let d = table(&["Item_Melody_B", "Item_Bomb", "Item_Melody_A"]);
        let keys = row_keys(&d).expect("a table");
        assert_eq!(keys, [b"Item_Bomb".to_vec(), b"Item_Melody_A".to_vec(), b"Item_Melody_B".to_vec()]);
        assert_eq!(songs_of(&keys), ["Item_Melody_A", "Item_Melody_B"]);
    }

    #[test]
    fn an_actor_is_found_by_its_name_hash() {
        let keys = row_keys(&table(&["Item_Bomb", "Item_Hammer"])).expect("a table");
        assert_eq!(of_hash(&keys, crate::flags::hash(b"Item_Hammer")).as_deref(), Some("Item_Hammer"));
        assert_eq!(of_hash(&keys, crate::flags::hash(b"Item_Bottle")), None);
    }

    #[test]
    fn a_documents_strings_are_its_keys_and_strings() {
        let strings = byml_strings(&table(&["Vale_Entrance", "Arrive_Vale"])).expect("a document");
        assert_eq!(strings, [b"__RowId".to_vec(), b"Vale_Entrance".to_vec(), b"Arrive_Vale".to_vec()]);
        assert!(byml_strings(b"not one").is_err());
    }

    #[test]
    fn an_event_is_found_by_its_name_hash_in_the_event_table() {
        host_sys::fake::reset();
        host_sys::fake::put_romfs("RSDB/EventSetting.Product.110.rstbl.byml.zs", &table(&["Arrive_Vale"]));
        assert_eq!(event_of_hash(crate::flags::hash(b"Arrive_Vale")).as_deref(), Some("Arrive_Vale"));
    }

    #[test]
    fn a_broken_document_is_refused_not_read_past() {
        let d = table(&["Item_Melody_A"]);
        assert_eq!(row_keys(&d[..10]).err(), Some("not a BYML document"));
        for cut in 16..d.len() {
            // (cut anywhere: an error or fewer rows, never a read past the end)
            let _ = row_keys(&d[..cut]);
        }
        let mut v9 = d.clone();
        v9[2] = 9;
        assert_eq!(row_keys(&v9).err(), Some("a BYML version this does not read"));
    }

    #[test]
    fn a_bare_prefix_or_a_bad_name_is_no_song() {
        let keys = [b"Item_Melody_".to_vec(), b"Item_Melody_A-B".to_vec(), b"Item_Melody_Ok".to_vec()];
        assert_eq!(songs_of(&keys), ["Item_Melody_Ok"]);
    }

    #[test]
    fn the_last_actor_table_by_name_is_read() {
        host_sys::fake::reset();
        host_sys::fake::put_romfs("RSDB/ActorInfo.Product.100.rstbl.byml.zs", &table(&["Item_Melody_Old"]));
        host_sys::fake::put_romfs("RSDB/ActorInfo.Product.110.rstbl.byml.zs", &table(&["Item_Melody_New"]));
        host_sys::fake::put_romfs("RSDB/Other.Product.120.rstbl.byml.zs", &table(&["Item_Melody_No"]));
        assert_eq!(names(), ["Item_Melody_New"]);
    }
}
