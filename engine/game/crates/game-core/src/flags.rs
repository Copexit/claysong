//! The game's flags (the game's GameDataMgr): the one reader and writer of them on the game side.
//!
//! The Debug tab's tools and the map line, the control bridge's samples and their changes scan
//! ([`crate::state_tap`]), the boss heart containers, the Voice Language option and the mods' writes all come here.
//! [`crate::layout::flags`] has the containers' layout.
//!
//! Every read is bounded: an address outside the guest window, a pointer whose field's address wraps past 2^64, a
//! table larger than 1 << 22 slots or an entry past the count reads as no flag, and is never written. It never
//! faults, so any thread may read; the values are as the game left them at that moment (the game's own writes are not
//! locked against).
//!
//! (On Windows the C copied a flag read or written by name through the kernel, since the game may give a page back
//! under a mod's poll; that copy is the host's and is not in `host-sys` yet: see the crate's report. Elsewhere the
//! window is mapped whole, and the copy is a plain one, as here.)

use crate::call::{self, Caller, GameCallError};
use crate::layout::flags::{self as layout, Container};
use crate::locations::Location;
use crate::mem;

/// A flag's type: which container of GameDataMgr keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlagKind {
    /// A switch, one byte.
    Bool,
    /// A signed 32-bit number.
    Int,
    /// A float.
    Float,
    /// An enum's value, unsigned 32 bits.
    Enum,
    /// A String64's text.
    Text,
    /// An unsigned 32-bit number.
    UInt,
}

impl FlagKind {
    /// Every kind, in the containers' order.
    pub const ALL: [FlagKind; 6] =
        [FlagKind::Bool, FlagKind::Int, FlagKind::Float, FlagKind::Enum, FlagKind::Text, FlagKind::UInt];

    /// Its container's layout.
    #[must_use]
    pub const fn container(self) -> Container {
        match self {
            FlagKind::Bool => layout::BOOL,
            FlagKind::Int => layout::INT,
            FlagKind::Float => layout::FLOAT,
            FlagKind::Enum => layout::ENUM,
            FlagKind::Text => layout::TEXT,
            FlagKind::UInt => layout::UINT,
        }
    }

    /// Its number in the C's `GameFlagKind` (Bool 0 ... UInt 5), as the control bridge names a kind.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The kind of that number, `None` past UInt.
    #[must_use]
    pub fn from_index(i: usize) -> Option<Self> {
        Self::ALL.get(i).copied()
    }
}

/// Why a flag was not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FlagError {
    /// The game has made no GameDataMgr yet (the title, before a file).
    #[error("the game's flags are not made yet")]
    NoManager,
    /// No flag of that name in its container.
    #[error("no flag {0:#010x} of that kind")]
    NoFlag(u32),
    /// The flag is there but its value could not be written.
    #[error("the flag {0:#010x} could not be written")]
    NotWritten(u32),
    /// The game's own setter was not called.
    #[error("the game's flag setter was not called: {0}")]
    Call(#[from] GameCallError),
}

impl FlagError {
    /// A stable number for the error: 1 no manager, 2 no flag, 3 not written, 100 and up a refused call (100 +
    /// [`GameCallError::code`]).
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            FlagError::NoManager => 1,
            FlagError::NoFlag(_) => 2,
            FlagError::NotWritten(_) => 3,
            FlagError::Call(e) => 100 + e.code(),
        }
    }
}

/// The hash a flag is named by: MurmurHash3 (x86, 32 bits, seed 0) of its name's bytes.
#[must_use]
pub fn hash(name: &[u8]) -> u32 {
    const C1: u32 = 0xcc9e_2d51;
    const C2: u32 = 0x1b87_3593;
    let mix = |mut k: u32| {
        k = k.wrapping_mul(C1);
        k = k.rotate_left(15);
        k.wrapping_mul(C2)
    };
    let mut h = 0u32;
    let (chunks, tail) = name.as_chunks::<4>();
    for &c in chunks {
        h ^= mix(u32::from_le_bytes(c));
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xe654_6b64);
    }
    if !tail.is_empty() {
        let mut k = 0u32;
        for (i, &b) in tail.iter().enumerate() {
            k |= u32::from(b) << (8 * i);
        }
        h ^= mix(k);
    }
    // (the length as the C's u32: a name is never 4 GB long)
    h ^= name.len() as u32;
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

/// How an entry index at or past its container's count is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PastCount {
    /// As no flag: the bounded reader's rule.
    Refuse,
    /// As entry 0, as the game's own getters read it (when the container has any entry).
    AsGame,
}

/// A container's header, read whole and checked: what a scan of its table works from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagTable {
    kind: FlagKind,
    /// The entries' guest address.
    pub entries: u64,
    /// The `{hash, entry}` table's guest address.
    pub table: u64,
    /// The entry count.
    pub count: u32,
    /// The table's size in slots.
    pub size: u32,
}

/// One slot of a container's table, as [`FlagTable::slot`] read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// A flag: its hash, and its value (a Bool's byte, or the 32 bits of the others).
    Flag {
        /// The flag's hash.
        key: u32,
        /// Its value's bits.
        value: u32,
    },
    /// An empty slot.
    Empty,
    /// Unreadable, or torn: the slot changed while it was read, or names an entry past the count.
    Torn,
}

impl FlagTable {
    /// Its kind.
    #[must_use]
    pub fn kind(&self) -> FlagKind {
        self.kind
    }

    /// One slot of the table. The pair is read again after the value, so a slot rewritten while it was read (which
    /// would name another entry's value) reads as torn.
    #[must_use]
    pub fn slot(&self, slot: u32) -> Slot {
        if slot >= self.size {
            return Slot::Torn;
        }
        let off = u64::from(slot) * layout::SLOT_SIZE;
        let Some(pair) = read_pair(self.table, off) else { return Slot::Torn };
        if pair[0] == 0 {
            return Slot::Empty;
        }
        if pair[1] >= self.count {
            return Slot::Torn;
        }
        let c = self.kind.container();
        let at = u64::from(pair[1]) * c.stride + c.value;
        let value = if self.kind == FlagKind::Bool {
            mem::read::<u8>(self.entries, at).map(u32::from)
        } else {
            mem::read::<u32>(self.entries, at)
        };
        let Some(value) = value else { return Slot::Torn };
        match read_pair(self.table, off) {
            Some(again) if again == pair => Slot::Flag { key: pair[0], value },
            _ => Slot::Torn,
        }
    }
}

/// A table slot's `{hash, entry}`.
fn read_pair(table: u64, off: u64) -> Option<[u32; 2]> {
    let mut b = [0u8; 8];
    mem::read_bytes(table, off, &mut b)
        .then(|| [u32::from_le_bytes([b[0], b[1], b[2], b[3]]), u32::from_le_bytes([b[4], b[5], b[6], b[7]])])
}

/// Where a Bool64bitKey flag was found, so a read after the first is one entry, not a search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bool64Cursor(Option<u32>);

/// The game's GameDataMgr: every flag of the running game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GameData(u64);

impl GameData {
    /// The game's GameDataMgr now, `None` before the game made it.
    #[must_use]
    pub fn current() -> Option<Self> {
        let holder = mem::read_ptr(Location::flags_manager.addr(), 0)?;
        mem::read_ptr(holder, 0).map(GameData)
    }

    /// A GameDataMgr at a known guest address (a test's, or one the caller read).
    #[must_use]
    pub const fn at(addr: u64) -> Self {
        Self(addr)
    }

    /// Its guest address.
    #[must_use]
    pub const fn addr(self) -> u64 {
        self.0
    }

    /// The header of a container, checked: `(entries, table, count, size)`.
    fn header(self, kind: FlagKind) -> Option<(u64, u64, u32, u32)> {
        let (from, len) = layout::HEADER_SPAN;
        let base = kind.container().at;
        let mut h = [0u8; 32];
        debug_assert_eq!(len, h.len());
        if self.0 == 0 || !mem::read_bytes(self.0, base + from, &mut h) {
            return None;
        }
        // (offsets in the header from the container: count +8, entries +16, table +24, size +36)
        let at = |f: u64| (f - from) as usize;
        let u32_at = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
        let u64_at = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&h[i..i + 8]);
            u64::from_le_bytes(b)
        };
        Some((
            u64_at(at(layout::HEADER_ENTRIES.offset())),
            u64_at(at(layout::HEADER_TABLE.offset())),
            u32_at(at(layout::HEADER_COUNT.offset())),
            u32_at(at(layout::HEADER_SIZE.offset())),
        ))
    }

    fn entry_of(self, kind: FlagKind, hash: u32, past: PastCount) -> Option<u64> {
        let (entries, table, count, size) = self.header(kind)?;
        if entries == 0 || table == 0 || size == 0 || size > layout::TABLE_MAX || hash == 0 {
            return None;
        }
        let stride = kind.container().stride;
        let mut slot = hash % size;
        for _ in 0..size {
            let pair = read_pair(table, u64::from(slot) * layout::SLOT_SIZE)?;
            if pair[0] == 0 {
                return None;
            }
            if pair[0] == hash {
                let index = if pair[1] < count {
                    pair[1]
                } else if past == PastCount::AsGame && count > 0 {
                    0
                } else {
                    return None;
                };
                // (the whole entry in the window: its address and every value's offset in it, which is less than
                // the stride, do not wrap)
                let off = u64::from(index) * stride;
                return mem::at(entries, off, stride).map(|_| entries + off);
            }
            slot = if slot + 1 == size { 0 } else { slot + 1 };
        }
        None
    }

    /// The guest address of the entry of flag `hash` in its kind's container, `None` when it has none.
    #[must_use]
    pub fn entry(self, kind: FlagKind, hash: u32) -> Option<u64> {
        self.entry_of(kind, hash, PastCount::Refuse)
    }

    fn number_at(entry: Option<u64>, kind: FlagKind) -> Option<i64> {
        let e = entry?;
        let at = kind.container().value;
        match kind {
            FlagKind::Bool => mem::read::<u8>(e, at).map(i64::from),
            FlagKind::Int => mem::read::<i32>(e, at).map(i64::from),
            FlagKind::Enum | FlagKind::UInt => mem::read::<u32>(e, at).map(i64::from),
            FlagKind::Float | FlagKind::Text => None,
        }
    }

    /// A Bool, Int, Enum or UInt flag (an Int signed, the others unsigned; a Bool's byte as it is), `None` when none
    /// (or the kind is Float or Text).
    #[must_use]
    pub fn number(self, kind: FlagKind, hash: u32) -> Option<i64> {
        Self::number_at(self.entry_of(kind, hash, PastCount::Refuse), kind)
    }

    /// [`number`](Self::number), but an entry index past the container's count read as entry 0, as the game's own
    /// getters read it (the Voice Language option, which the game reads that way; `number` refuses such an index).
    #[must_use]
    pub fn number_as_game(self, kind: FlagKind, hash: u32) -> Option<i64> {
        Self::number_at(self.entry_of(kind, hash, PastCount::AsGame), kind)
    }

    /// A Bool flag (its low bit), `None` when none.
    #[must_use]
    pub fn bool(self, hash: u32) -> Option<bool> {
        self.number(FlagKind::Bool, hash).map(|v| v & 1 != 0)
    }

    /// A Float flag, `None` when none or not a finite number.
    #[must_use]
    pub fn float(self, hash: u32) -> Option<f32> {
        let e = self.entry(FlagKind::Float, hash)?;
        mem::read::<f32>(e, FlagKind::Float.container().value).filter(|f| f.is_finite())
    }

    /// A String64 flag's text: at most 63 bytes, up to its first NUL (the 64 bytes read in one copy, as the C), `None`
    /// when none or unreadable. Bytes that are not UTF-8 are replaced.
    #[must_use]
    pub fn text(self, hash: u32) -> Option<String> {
        let e = self.entry(FlagKind::Text, hash)?;
        let p = mem::read_ptr(e, FlagKind::Text.container().value)?;
        let mut buf = [0u8; 64];
        if !mem::read_bytes(p, 0, &mut buf) {
            return None;
        }
        buf[63] = 0;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(63);
        Some(String::from_utf8_lossy(&buf[..end]).into_owned())
    }

    /// Writes a Bool flag's live byte. The game's own setter also queues the save's copy; this does not (see
    /// [`set_bool_queued`](Self::set_bool_queued)).
    pub fn set_bool(self, hash: u32, value: bool) -> Result<(), FlagError> {
        let e = self.entry(FlagKind::Bool, hash).ok_or(FlagError::NoFlag(hash))?;
        if mem::write::<u8>(e, FlagKind::Bool.container().value, u8::from(value)) {
            Ok(())
        } else {
            Err(FlagError::NotWritten(hash))
        }
    }

    /// Writes an Int flag's live value in place (32 bits: no setter of the game's is known for Int flags), in one
    /// store when it is aligned.
    pub fn set_int(self, hash: u32, value: i32) -> Result<(), FlagError> {
        let e = self.entry(FlagKind::Int, hash).ok_or(FlagError::NoFlag(hash))?;
        if mem::write::<i32>(e, FlagKind::Int.container().value, value) {
            Ok(())
        } else {
            Err(FlagError::NotWritten(hash))
        }
    }

    /// Sets a Bool flag through the game's own Bool setter `(GameDataMgr, value, hash)`: the one write of a switch
    /// that reaches the save. The setter queues the change for the live value and the save's copy, and the game
    /// applies the queue at its next update. (The teleport found it for the minimap flag: writing only the live
    /// byte restores the HUD until the next load, but saves keep the old hidden value.)
    ///
    /// From a guest thread only (the acquire phase's main thread is one).
    pub fn set_bool_queued(self, caller: &mut impl Caller, hash: u32, value: bool) -> Result<(), FlagError> {
        if self.0 == 0 {
            return Err(FlagError::NoManager);
        }
        if hash == 0 {
            return Err(FlagError::NoFlag(hash));
        }
        call::at(caller, Location::flags_setBool, &[self.0, u64::from(value), u64::from(hash)])?;
        Ok(())
    }

    /// Sets an Enum flag through the game's own Enum setter `(GameDataMgr, value, hash)`, `value` the hash of the
    /// value's name: queued for the live value and the save's copy, as [`set_bool_queued`](Self::set_bool_queued).
    pub fn set_enum_queued(self, caller: &mut impl Caller, hash: u32, value: u32) -> Result<(), FlagError> {
        if self.0 == 0 {
            return Err(FlagError::NoManager);
        }
        if hash == 0 {
            return Err(FlagError::NoFlag(hash));
        }
        call::at(caller, Location::flags_setEnum, &[self.0, u64::from(value), u64::from(hash)])?;
        Ok(())
    }

    /// Adds `delta` to an Int flag through the game's own Int adder `(GameDataMgr, delta, hash)`: queued for the live
    /// value and the save's copy, as [`set_bool_queued`](Self::set_bool_queued).
    pub fn add_int_queued(self, caller: &mut impl Caller, hash: u32, delta: i32) -> Result<(), FlagError> {
        if self.0 == 0 {
            return Err(FlagError::NoManager);
        }
        if hash == 0 {
            return Err(FlagError::NoFlag(hash));
        }
        #[allow(
            clippy::cast_sign_loss,
            reason = "the adder takes the delta's 32 bits, as the C passed (uint32_t)delta"
        )]
        call::at(caller, Location::flags_addInt, &[self.0, u64::from(delta as u32), u64::from(hash)])?;
        Ok(())
    }

    /// A Bool64bitKey flag, named by an actor's 64-bit placement id: `Some(set)`, or `None` when not known.
    /// `cursor` keeps where `id` was found, so a read after the first is one entry, not a search.
    pub fn bool64(self, id: u64, cursor: &mut Bool64Cursor) -> Option<bool> {
        // (the list is read a part at a time: 256 entries a copy)
        const PART: u32 = 256;
        if self.0 == 0 {
            return None;
        }
        let count = mem::read::<u32>(self.0, layout::BOOL64_AT)?;
        let entries = mem::read::<u64>(self.0, layout::BOOL64_AT + 8)?;
        if count == 0 || count > layout::BOOL64_MAX || entries < guest::NULL_PAGE_END {
            return None;
        }
        let stride = layout::BOOL64_STRIDE;
        mem::at(entries, 0, u64::from(count) * stride)?;
        let entry = |i: u32, b: &[u8]| -> Option<bool> {
            let at = i as usize * stride as usize;
            let mut k = [0u8; 8];
            k.copy_from_slice(&b[at + layout::BOOL64_ID as usize..at + layout::BOOL64_ID as usize + 8]);
            (u64::from_le_bytes(k) == id).then(|| b[at + layout::BOOL64_VALUE as usize] != 0)
        };
        if let Some(i) = cursor.0.filter(|&i| i < count) {
            let mut e = [0u8; 16];
            if mem::read_bytes(entries, u64::from(i) * stride, &mut e)
                && let Some(v) = entry(0, &e)
            {
                return Some(v);
            }
        }
        let mut buf = vec![0u8; PART as usize * stride as usize];
        let mut i = 0;
        while i < count {
            let m = (count - i).min(PART);
            let part = &mut buf[..m as usize * stride as usize];
            if !mem::read_bytes(entries, u64::from(i) * stride, part) {
                return None;
            }
            for j in 0..m {
                if let Some(v) = entry(j, part) {
                    cursor.0 = Some(i + j);
                    return Some(v);
                }
            }
            i += m;
        }
        None
    }

    /// A container's header, read whole and checked (its table and entries mapped, its size at most 1 << 22, its
    /// count at most its size): what the changes scan works from. A scan reads it again after a pass, to know the
    /// pass saw one table.
    #[must_use]
    pub fn table(self, kind: FlagKind) -> Option<FlagTable> {
        let (entries, table, count, size) = self.header(kind)?;
        let ok = entries >= guest::NULL_PAGE_END
            && table >= guest::NULL_PAGE_END
            && size != 0
            && size <= layout::TABLE_MAX
            && count <= size
            && host_sys::mem::range(table, u64::from(size) * layout::SLOT_SIZE).is_some()
            && (count == 0 || host_sys::mem::range(entries, u64::from(count) * kind.container().stride).is_some());
        ok.then_some(FlagTable { kind, entries, table, count, size })
    }
}

/// An actor's placement id, the key of its Bool64bitKey flags, `None` when it has none the save keeps: the actor's
/// placement record, whose flags' bit 3 says the save keeps it by its id. Bounded reads: any thread.
#[must_use]
pub fn actor_placement_id(actor: u64) -> Option<u64> {
    if actor == 0 {
        return None;
    }
    let record = layout::ACTOR_PLACEMENT.read_ptr(actor)?;
    let flags = layout::PLACEMENT_FLAGS.read(record)?;
    if flags & layout::PLACEMENT_SAVED == 0 {
        return None;
    }
    layout::PLACEMENT_ID.read(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    const MGR: u64 = 0x8000_0000;
    const TABLE: u64 = 0x8001_0000;
    const ENTRIES: u64 = 0x8002_0000;

    /// A GameDataMgr with one container of `kind`: `size` slots, and `flags` (hash, entry index) placed by probing.
    fn container(kind: FlagKind, count: u32, size: u32, flags: &[(u32, u32)]) {
        fake::reset();
        fake::map(MGR, 0x1000);
        fake::map(TABLE, 0x1000);
        fake::map(ENTRIES, 0x2000);
        let c = kind.container();
        fake::write_u32(MGR + c.at + 8, count);
        fake::write_u64(MGR + c.at + 16, ENTRIES);
        fake::write_u64(MGR + c.at + 24, TABLE);
        fake::write_u32(MGR + c.at + 36, size);
        for &(h, i) in flags {
            let mut s = h % size;
            while fake::read(TABLE + u64::from(s) * 8, 4) != [0; 4] {
                s = (s + 1) % size;
            }
            fake::write_u32(TABLE + u64::from(s) * 8, h);
            fake::write_u32(TABLE + u64::from(s) * 8 + 4, i);
        }
    }

    #[test]
    fn the_hash_is_murmur3() {
        assert_eq!(hash(b"PlayerStatus.Life"), 0x31ab_5580);
        assert_eq!(hash(b""), 0);
        // (MurmurHash3_x86_32's published vectors, seed 0)
        assert_eq!(hash(b"a"), 0x3c25_69b2);
        assert_eq!(hash(b"abc"), 0xb3dd_93fa);
        assert_eq!(hash(b"Hello, world!"), 0xc036_3e43);
    }

    #[test]
    fn a_flag_is_found_by_probing_past_a_collision() {
        // two hashes in the same slot: the second is one slot on
        container(FlagKind::Int, 2, 16, &[(0x10, 0), (0x20, 1)]);
        fake::write_u32(ENTRIES + 0x1c, (-5i32) as u32);
        fake::write_u32(ENTRIES + 0x28 + 0x1c, 9);
        let g = GameData::at(MGR);
        assert_eq!(g.number(FlagKind::Int, 0x10), Some(-5), "an Int is signed");
        assert_eq!(g.number(FlagKind::Int, 0x20), Some(9));
        assert_eq!(g.number(FlagKind::Int, 0x30), None, "an empty slot ends the walk");
        assert_eq!(g.number(FlagKind::Int, 0), None, "a hash of 0 is no flag");
        assert_eq!(g.number(FlagKind::Float, 0x10), None, "no number for a Float");
    }

    #[test]
    fn an_entry_past_the_count_is_no_flag_but_the_game_reads_entry_0() {
        container(FlagKind::Enum, 1, 8, &[(0x42, 5)]);
        fake::write_u32(ENTRIES + 0x1c, 3);
        let g = GameData::at(MGR);
        assert_eq!(g.number(FlagKind::Enum, 0x42), None);
        assert_eq!(g.number_as_game(FlagKind::Enum, 0x42), Some(3), "the Voice Language rule");
        container(FlagKind::Enum, 0, 8, &[(0x42, 5)]);
        assert_eq!(GameData::at(MGR).number_as_game(FlagKind::Enum, 0x42), None, "no entry 0 to read");
    }

    #[test]
    fn a_table_too_large_or_a_full_walk_is_no_flag() {
        container(FlagKind::Bool, 1, layout::TABLE_MAX + 1, &[]);
        assert_eq!(GameData::at(MGR).entry(FlagKind::Bool, 1), None);
        // every slot taken by others: the walk stops after size probes
        container(FlagKind::Bool, 1, 4, &[(1, 0), (2, 0), (3, 0), (4, 0)]);
        assert_eq!(GameData::at(MGR).entry(FlagKind::Bool, 9), None);
    }

    #[test]
    fn bools_floats_and_texts() {
        container(FlagKind::Bool, 1, 8, &[(0x7, 0)]);
        fake::write(ENTRIES + 0x16, &[3]);
        let g = GameData::at(MGR);
        assert_eq!(g.number(FlagKind::Bool, 7), Some(3), "the byte as it is");
        assert_eq!(g.bool(7), Some(true), "its low bit");
        g.set_bool(7, false).unwrap();
        assert_eq!(fake::read(ENTRIES + 0x16, 1), [0]);
        assert_eq!(g.set_bool(8, true), Err(FlagError::NoFlag(8)));

        container(FlagKind::Float, 1, 8, &[(0x9, 0)]);
        fake::write_u32(ENTRIES + 0x1c, f32::NAN.to_bits());
        assert_eq!(GameData::at(MGR).float(9), None, "not finite");
        fake::write_u32(ENTRIES + 0x1c, 2.5f32.to_bits());
        assert_eq!(GameData::at(MGR).float(9), Some(2.5));

        container(FlagKind::Text, 1, 8, &[(0xa, 0)]);
        fake::write_u64(ENTRIES + 0x68, ENTRIES + 0x1000);
        fake::write(ENTRIES + 0x1000, &[b'x'; 64]);
        assert_eq!(GameData::at(MGR).text(0xa).map(|t| t.len()), Some(63), "at most 63 bytes");
        fake::write(ENTRIES + 0x1000, b"Overworld\0");
        assert_eq!(GameData::at(MGR).text(0xa).as_deref(), Some("Overworld"));
    }

    #[test]
    fn an_int_write_is_one_store() {
        container(FlagKind::Int, 1, 8, &[(0x5, 0)]);
        GameData::at(MGR).set_int(5, -2).unwrap();
        assert_eq!(fake::read(ENTRIES + 0x1c, 4), (-2i32).to_le_bytes());
        assert_eq!(fake::marks(), [(ENTRIES + 0x1c, 4)]);
    }

    #[test]
    fn a_torn_header_pointer_does_not_wrap() {
        container(FlagKind::Int, 1, 8, &[]);
        fake::write_u64(MGR + FlagKind::Int.container().at + 16, u64::MAX);
        fake::write_u32(TABLE + 5 * 8, 5);
        assert_eq!(GameData::at(MGR).entry(FlagKind::Int, 5), None);
    }

    #[test]
    fn the_table_scan_reads_slots_and_refuses_torn_ones() {
        container(FlagKind::Int, 1, 8, &[(0x3, 0)]);
        fake::write_u32(ENTRIES + 0x1c, 77);
        let t = GameData::at(MGR).table(FlagKind::Int).unwrap();
        assert_eq!(t.slot(3), Slot::Flag { key: 3, value: 77 });
        assert_eq!(t.slot(4), Slot::Empty);
        assert_eq!(t.slot(8), Slot::Torn, "past the size");
        fake::write_u32(TABLE + 4 * 8, 0x99);
        fake::write_u32(TABLE + 4 * 8 + 4, 1);
        assert_eq!(t.slot(4), Slot::Torn, "an entry past the count");
    }

    #[test]
    fn bool64_finds_then_remembers() {
        fake::reset();
        fake::map(MGR, 0x1000);
        fake::map(ENTRIES, 0x2000);
        fake::write_u32(MGR + layout::BOOL64_AT, 300);
        fake::write_u64(MGR + layout::BOOL64_AT + 8, ENTRIES);
        let at = ENTRIES + 270 * 16;
        fake::write_u64(at, 0xabcd);
        fake::write(at + 12, &[1]);
        let g = GameData::at(MGR);
        let mut cursor = Bool64Cursor::default();
        assert_eq!(g.bool64(0xabcd, &mut cursor), Some(true), "found in the second part");
        assert_eq!(cursor, Bool64Cursor(Some(270)));
        fake::write(at + 12, &[0]);
        assert_eq!(g.bool64(0xabcd, &mut cursor), Some(false), "read at the cursor");
        assert_eq!(g.bool64(0x1234, &mut Bool64Cursor::default()), None);
    }

    #[test]
    fn the_manager_is_read_through_its_holder() {
        fake::reset();
        crate::locations::fake::reset();
        assert_eq!(GameData::current(), None, "no location: nothing read");
        fake::map(MGR, 0x100);
        crate::locations::fake::set(Location::flags_manager, MGR);
        assert_eq!(GameData::current(), None, "the holder is empty");
        fake::write_u64(MGR, MGR + 0x10);
        fake::write_u64(MGR + 0x10, MGR + 0x80);
        assert_eq!(GameData::current(), Some(GameData::at(MGR + 0x80)));
    }

    #[test]
    fn a_placement_id_needs_the_saved_bit() {
        fake::reset();
        fake::map(MGR, 0x1000);
        let (actor, record) = (MGR, MGR + 0x800);
        fake::write_u64(actor + 0x3d8, record);
        fake::write_u64(record + 0x88, 0x55);
        assert_eq!(actor_placement_id(actor), None);
        fake::write_u32(record + 0x14, 0x8);
        assert_eq!(actor_placement_id(actor), Some(0x55));
    }
}
