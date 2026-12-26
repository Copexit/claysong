//! Data rules: the values and tables the lifted code reads in C at a rule site, never calling back.
//!
//! A value is one word the rule's C reads with one load; [`set_value`] writes it with one atomic store. A table is a
//! pointer to data nobody writes again; [`publish`] puts a new one in place of the old with one atomic swap, and the
//! old one is retired until its readers have left (the rule's C counts itself in and out around its read:
//! `hos_table_enter` and `hos_table_leave` in the generated hook).

use core::ffi::c_void;
use std::sync::atomic::Ordering;

use crate::retire::{self, Gone};
use crate::table::{TABLES, VALUES, ValueCell};

/// A data rule's value, by its index in the core's `[[value]]`s (`game/sites/sites.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValueId(pub(crate) usize);

/// A data rule's table, by its index in the core's `[[table]]`s (`game/sites/sites.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TableId(pub(crate) usize);

impl ValueId {
    /// The value of that name (`"frame.seconds"`), `None` when the host has none.
    #[must_use]
    pub fn by_name(name: &str) -> Option<Self> {
        VALUES.iter().position(|v| v.name == name).map(ValueId)
    }

    /// Its name.
    #[must_use]
    pub fn name(self) -> &'static str {
        VALUES[self.0].name
    }
}

impl TableId {
    /// The table of that name (`"rules.life"`), `None` when the host has none.
    #[must_use]
    pub fn by_name(name: &str) -> Option<Self> {
        TABLES.iter().position(|t| t.name == name).map(TableId)
    }

    /// Its name.
    #[must_use]
    pub fn name(self) -> &'static str {
        TABLES[self.0].name
    }
}

/// Sets a value: its low bytes, as wide as the value, in one atomic store the hook's one load sees whole.
pub fn set_value(id: ValueId, v: u64) {
    match (VALUES[id.0].cell)() {
        ValueCell::U8(c) => c.store(v as u8, Ordering::Release),
        ValueCell::U16(c) => c.store(v as u16, Ordering::Release),
        ValueCell::U32(c) => c.store(v as u32, Ordering::Release),
        ValueCell::U64(c) => c.store(v, Ordering::Release),
    }
}

/// A value's bits now.
#[must_use]
pub fn value(id: ValueId) -> u64 {
    match (VALUES[id.0].cell)() {
        ValueCell::U8(c) => u64::from(c.load(Ordering::Acquire)),
        ValueCell::U16(c) => u64::from(c.load(Ordering::Acquire)),
        ValueCell::U32(c) => u64::from(c.load(Ordering::Acquire)),
        ValueCell::U64(c) => c.load(Ordering::Acquire),
    }
}

/// A rule's table: what the rule's C reads, in the layout its template expects (a `#[repr(C)]` type of the
/// caller's). The table is never written again once published.
pub trait RuleTable: Send + Sync + 'static {}
impl<T: Send + Sync + 'static> RuleTable for T {}

/// Publishes `table` for the rule (`None`: the rule off). The table it replaces is retired, and dropped once no
/// hook can still read it. Publishing the live table again changes nothing (it is not retired: it is still the one
/// the hooks read). Any thread.
pub fn publish<T: RuleTable>(id: TableId, table: Option<Box<T>>) {
    let t = &TABLES[id.0];
    let ptr = table.as_ref().map_or(core::ptr::null_mut(), |b| core::ptr::from_ref::<T>(b).cast_mut().cast::<c_void>());
    let old = t.at.swap(ptr, Ordering::SeqCst);
    if old == ptr {
        // (the same table again: the box the caller handed is the live one already, so it must not be dropped)
        core::mem::forget(table);
        return;
    }
    // (the box's allocation does not move with the box: the pointer the hooks read stays valid while it is kept)
    if let Some(b) = table {
        OWNED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((id.0, ptr as usize, b));
    }
    retire_old(id.0, old);
}

/// A table the game side published: its table's index, its pointer's address and the table itself.
type OwnedTable = (usize, usize, Box<dyn Send + Sync>);

/// The tables the game side published, kept with their pointers until they are replaced.
static OWNED: std::sync::Mutex<Vec<OwnedTable>> = std::sync::Mutex::new(Vec::new());

fn retire_old(i: usize, old: *mut c_void) {
    if old.is_null() {
        return;
    }
    let owned = {
        let mut list = OWNED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        list.iter().position(|(t, p, _)| *t == i && *p == old as usize).map(|at| list.swap_remove(at).2)
    };
    let gone = match owned {
        Some(b) => Gone::Owned(Box::new(b)),
        // (not one of ours: a table the host's C published through hos_table_publish, from its malloc)
        None => Gone::Host(old),
    };
    retire::retire(gone, TABLES[i].readers, None);
    retire::reclaim();
}

/// The table published for a rule now, lent to `f` (`None`: the rule off), read as a rule's C reads it, on any
/// thread: its reader count entered (a sequentially consistent add, then a sequentially consistent load of the
/// pointer), and left after `f` (a release add), so a table replaced meanwhile is not freed under `f`. For an engine
/// callback at another site that applies the same rules (`player.lifeWrite`'s, over "rules.life"). `T` must be the
/// type the table was published as.
pub fn with_live<T: RuleTable, R>(id: TableId, f: impl FnOnce(Option<&T>) -> R) -> R {
    let t = &TABLES[id.0];
    t.readers.fetch_add(1, Ordering::SeqCst);
    let p = t.at.load(Ordering::SeqCst);
    // SAFETY: the table was published as a `T` (the caller's contract) and is not freed while the count holds this
    // reader: a replaced table is retired until its readers have left (retire::retire).
    let r = f(unsafe { p.cast::<T>().as_ref() });
    t.readers.fetch_sub(1, Ordering::Release);
    r
}

/// The table published for a rule now, as the hooks read it, lent to `f` (`None`: the rule off). For a fake game
/// (the feature `fake`: `Longshot.exe mod test`), which plays the hooks; `T` must be the type it was published as.
#[cfg(feature = "fake")]
pub fn with_published<T: RuleTable, R>(id: TableId, f: impl FnOnce(Option<&T>) -> R) -> R {
    let p = TABLES[id.0].at.load(Ordering::SeqCst);
    // SAFETY: the table was published as a `T` (the caller's contract) and stays alive while it is the live one: it is
    // retired only when replaced, and a fake game publishes and reads on one thread, so nothing replaces it during `f`.
    f(unsafe { p.cast::<T>().as_ref() })
}

/// A table the host's C allocated (`hos_table_publish`): published as `publish` does, freed with the host's free.
pub(crate) fn publish_host(id: TableId, table: *const c_void) {
    let t = &TABLES[id.0];
    let ptr = table.cast_mut();
    let old = t.at.swap(ptr, Ordering::SeqCst);
    if old != ptr {
        retire_old(id.0, old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_republished_is_not_retired() {
        let _turn = crate::turn();
        let id = TableId::by_name("rules.heals").expect("game/sites/sites.toml has rules.heals");
        let before = retire::waiting();
        publish(id, Some(Box::new([1u32, 2, 3])));
        let live = TABLES[id.0].at.load(Ordering::SeqCst);
        // the same allocation handed again (as a caller that kept a copy of the pointer would)
        // SAFETY: test only: the live table's box, rebuilt from its pointer; publish forgets it again.
        let again: Box<[u32; 3]> = unsafe { Box::from_raw(live.cast()) };
        publish(id, Some(again));
        assert_eq!(TABLES[id.0].at.load(Ordering::SeqCst), live, "still the live table");
        assert!(retire::waiting() <= before, "nothing retired by publishing it again");
        publish::<[u32; 3]>(id, None);
    }

    #[test]
    fn values_are_set_at_their_width() {
        let _turn = crate::turn();
        let id = ValueId::by_name("frame.seconds").expect("game/sites/sites.toml has frame.seconds");
        set_value(id, 0x1_2345_6789);
        assert_eq!(value(id), 0x2345_6789, "a 32-bit value keeps its low bytes");
    }
}
