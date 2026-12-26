//! `claysong/items` (items.c): the item service's events, and the mods' grants with their queue kept on the PC.
//!
//! **Events.** While a running mod holds `items.read` or `items.grant`, game-core's item service watches and is polled after
//! `update`: each check fires `items.checked`, each add `items.granted`, in the order the game made them.
//!
//! **Grants.** `grant(item, { count, key })` queues (mod, item, count, key) in one of three states: queued (waits; one
//! grant a frame is given when the game can take one and its mod runs), given (the game took it since its last save: a
//! save loaded puts it back to queued, and so does the game's next start) and saved (the game saved after it was
//! given: a grant with a key is kept so for ever, so the key stays known; one without is dropped then).
//!
//! **Save slots.** Each grant belongs to the save slot whose playthrough was loaded when it was made (storage's
//! `slot()`: the slot last loaded or saved), and is given only while that slot's playthrough is the one played: a
//! multiworld's items follow the save they were sent to. A grant made with no slot's playthrough loaded (the title
//! screen, a new game not saved yet) belongs to none: it is given in whatever is played, and takes the slot the game next
//! loads or saves. A queued one whose key its mod has in that slot already is dropped then (`known`); a given or saved
//! one takes the slot, and the other row of its key there goes. Keys are known per mod and slot. `pending()` counts the
//! grants the current slot would be given. After a save is loaded, nothing is given until storage has seen which slot
//! it was (or [`RELOAD_WAIT_FRAMES`] passed), so an old slot's grant is not given into the new one.
//!
//! Storage tells what became of each slot ([`crate::storage::SlotChange`]): a slot deleted, or a new playthrough in it
//! (a new game made there, or a new game saved over it), drops its saved grants and hands its queued and given ones to
//! no slot; the played playthrough saved into another slot copies its saved and given grants there (its given ones are
//! queued again in the slot it came from, whose file does not have them), and its queued ones stay with that slot.
//!
//! The queue is one file in the player's user folder, `claysong_mod_items.txt`, written whole at a frame's end when it
//! changed: one line a grant, `<q|g|s> <slot> <count> <mod id> <item> <key>`, the slot `-` for none, `*` for every slot
//! and the key %-escaped and `-` for none. A line of five fields (an older file's, with no slot) reads as belonging to
//! none, and a saved one with a key as known in every slot (`*`), so nothing granted before is granted twice in any slot.

use std::path::PathBuf;

use game_sites::MainThread;

use crate::bindings::{
    EventId, GrantOptions, GrantResult, ItemCheckedEvent, ItemGrantedEvent, ItemReason, ItemsApi, Permission,
    RemoveOptions,
};
use crate::call::{CallCx, ModId, Promise};
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::journal::Write;
use crate::script::ScriptHost;
use crate::value::ToValue;

use super::Services;

/// Grants kept at most.
pub const GRANTS_MAX: usize = 65_536;
/// The longest key, in bytes.
pub const KEY_MAX: usize = 200;
/// Grants with a key one mod keeps at most.
pub const KEYED_PER_MOD: usize = 16_384;
/// Frames after a give in which a reload only the flags tell of leaves it given (giving can read as a load).
pub const GIVEN_GRACE_FRAMES: i64 = 600;
/// Frames a grant waits after a full pouch took nothing of it.
pub const FULL_RETRY_FRAMES: i64 = 300;
/// The queue's file, in the user folder.
pub const JOURNAL_NAME: &str = "claysong_mod_items.txt";
/// The file's most bytes read.
pub const JOURNAL_MAX: usize = GRANTS_MAX * 820;
/// Frames giving waits after a save was loaded for storage to see which slot it was.
pub const RELOAD_WAIT_FRAMES: i64 = 30;
/// The slot of a saved grant with a key known in every slot (an older file's, from before grants had a slot).
pub const EVERY_SLOT: i32 = -1;
/// Grants a save dropped kept by tag, for an add reported after the save.
const RECENT: usize = 64;

/// A grant's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantState {
    /// Waits to be given.
    Queued,
    /// Given since the last save.
    Given,
    /// In a save.
    Saved,
}

impl GrantState {
    fn char(self) -> char {
        match self {
            GrantState::Queued => 'q',
            GrantState::Given => 'g',
            GrantState::Saved => 's',
        }
    }
}

/// One grant.
#[derive(Debug)]
pub struct Grant {
    /// The mod's id.
    pub owner: String,
    /// Its key ("" none).
    pub key: String,
    /// The item's name.
    pub item: String,
    /// How many.
    pub count: i32,
    /// Its state.
    pub state: GrantState,
    /// The save slot it belongs to (`None`: none yet).
    pub slot: Option<i32>,
    tag: u32,
    retry: i64,
    given_at: i64,
    told_full: bool,
    promise: Option<Promise>,
}

impl Grant {
    fn new(owner: &str, item: &str, count: i32, key: &str, state: GrantState) -> Self {
        Self {
            owner: owner.into(),
            key: key.into(),
            item: item.into(),
            count,
            state,
            slot: None,
            tag: 0,
            retry: 0,
            given_at: 0,
            told_full: false,
            promise: None,
        }
    }

    fn settle(&mut self, r: GrantResult) {
        if let Some(p) = self.promise.take() {
            crate::bindings::resolve::items_grant(p, r);
        }
    }
}

/// A key %-escaped: `[A-Za-z0-9._~:/]` as they are, every other byte `%XX`; `-` for none.
#[must_use]
pub fn key_escape(key: &str) -> String {
    if key.is_empty() {
        return "-".into();
    }
    let mut out = String::new();
    for b in key.bytes() {
        if b.is_ascii_alphanumeric() || b"._~:/".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// An escaped key back; `None` when it is not one [`key_escape`] writes.
#[must_use]
pub fn key_unescape(s: &str) -> Option<String> {
    if s == "-" {
        return Some(String::new());
    }
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let k = String::from_utf8(out).ok()?;
    (!k.is_empty() && k.len() <= KEY_MAX).then_some(k)
}

/// One line of the file as a grant; `None` when it is not one the file holds. A given grant reads as queued (a new
/// start begins from a save, which does not have it).
#[must_use]
pub fn parse_line(line: &str) -> Option<Grant> {
    let n = line.split_ascii_whitespace().count();
    let mut parts = line.split_ascii_whitespace();
    let st = parts.next()?;
    let slot = match n {
        5 => None,
        6 => match parts.next()? {
            "-" => None,
            "*" => Some(EVERY_SLOT),
            v => Some(v.parse::<i32>().ok().filter(|s| (0..crate::storage::SLOTS).contains(s))?),
        },
        _ => return None,
    };
    let count: i32 = parts.next()?.parse().ok()?;
    let owner = parts.next()?;
    let item = parts.next()?;
    let key = key_unescape(parts.next()?)?;
    if parts.next().is_some() || !(1..=999).contains(&count) || owner.len() > 127 || !game_core::items::name_ok(item) {
        return None;
    }
    let state = match st {
        "q" | "g" => GrantState::Queued,
        "s" => GrantState::Saved,
        _ => return None,
    };
    let mut g = Grant::new(owner, item, count, &key, state);
    g.slot = slot;
    if n == 5 && state == GrantState::Saved && !key.is_empty() {
        g.slot = Some(EVERY_SLOT);
    }
    // (only a saved grant with a key is known everywhere)
    if g.slot == Some(EVERY_SLOT) && (state != GrantState::Saved || key.is_empty()) {
        return None;
    }
    Some(g)
}

/// The queue as the file's text.
#[must_use]
pub fn format(grants: &[Grant]) -> String {
    let mut out =
        String::from("# Claysong: the grants of script mods (items.grant). Written by the game: do not edit.\n");
    for g in grants {
        let slot = match g.slot {
            None => "-".to_owned(),
            Some(EVERY_SLOT) => "*".to_owned(),
            Some(s) => s.to_string(),
        };
        out.push_str(&format!("{} {slot} {} {} {} {}\n", g.state.char(), g.count, g.owner, g.item, key_escape(&g.key)));
    }
    out
}

/// The items service's state.
#[derive(Default)]
pub(crate) struct ItemsService {
    grants: Vec<Grant>,
    read: bool,
    frozen: bool,
    dirty: bool,
    next_tag: u32,
    recent: Vec<(u32, String)>,
    frames: i64,
    /// Storage's save serial at the last step.
    last_serial: u32,
    /// After a reload storage had not yet seen: its serial then and the frame giving waits until.
    hold: Option<(u32, i64)>,
    pub(crate) path: Option<PathBuf>,
}

fn reason(r: game_core::items::Reason) -> ItemReason {
    use game_core::items::Reason as R;
    match r {
        R::PickedUp => ItemReason::PickedUp,
        R::Bought => ItemReason::Bought,
        R::Sold => ItemReason::Sold,
        R::Borrowed => ItemReason::Borrowed,
        R::Used => ItemReason::Used,
        R::PutBack => ItemReason::PutBack,
        R::Broke => ItemReason::Broke,
        R::Event => ItemReason::Event,
        R::Script => ItemReason::Script,
        R::Sequence => ItemReason::Sequence,
        R::MuseumTrade => ItemReason::MuseumTrade,
        R::MuseumReturn => ItemReason::MuseumReturn,
        R::Learned => ItemReason::Learned,
        _ => ItemReason::Unknown,
    }
}

/// The game's number of an item reason, as the pouch's add gives it; `None` for one it never gives.
pub(crate) fn reason_game_value(r: ItemReason) -> Option<u32> {
    use game_core::items::Reason as R;
    let o = match r {
        ItemReason::PickedUp => R::PickedUp,
        ItemReason::Bought => R::Bought,
        ItemReason::Sold => R::Sold,
        ItemReason::Borrowed => R::Borrowed,
        ItemReason::Used => R::Used,
        ItemReason::PutBack => R::PutBack,
        ItemReason::Broke => R::Broke,
        ItemReason::Event => R::Event,
        ItemReason::Script => R::Script,
        ItemReason::Sequence => R::Sequence,
        ItemReason::MuseumTrade => R::MuseumTrade,
        ItemReason::MuseumReturn => R::MuseumReturn,
        ItemReason::Learned | ItemReason::Unknown => return None,
    };
    game_core::items::reason_value(o)
}

/// What a poll saw, gathered so the events fire with no borrow held.
#[derive(Default)]
struct Seen {
    /// Each event, with an add's tag (0: none).
    out: Vec<(EventId, crate::value::Value, u32)>,
    reloaded: Vec<bool>,
    saved: usize,
}

impl game_core::items::Sink for Seen {
    fn checked(&mut self, c: &game_core::items::Check) {
        let id = format!("{:016x}", c.id);
        let map = if c.map.is_ascii() { c.map.clone() } else { String::new() };
        let ev = ItemCheckedEvent { location: format!("{map}/{id}"), map, id, resets: c.resets };
        self.out.push((EventId::ItemsChecked, ev.to_value(), 0));
    }
    fn granted(&mut self, g: &game_core::items::Grant) {
        // (the mod and key are filled from the queue by tag, below)
        let ev = ItemGrantedEvent {
            item: g.item.clone(),
            count: i64::from(g.count),
            reason: reason(g.reason),
            r#mod: None,
            key: None,
        };
        self.out.push((EventId::ItemsGranted, ev.to_value(), g.tag));
    }
    fn reloaded(&mut self, certain: bool) {
        self.reloaded.push(certain);
    }
    fn saved(&mut self) {
        self.saved += 1;
    }
}

impl ItemsService {
    /// The service, its queue kept in the file at `path` (`None`: this session only).
    pub(crate) fn with_path(path: Option<PathBuf>) -> Self {
        Self { path, ..Self::default() }
    }

    fn load(&mut self, disk: &dyn crate::disk::Disk) {
        if self.read {
            return;
        }
        self.read = true;
        let Some(path) = self.path.clone() else {
            host_sys::log::warn("items: no user folder: the mods' grants are kept for this session only");
            return;
        };
        let Ok(bytes) = disk.read(&path, JOURNAL_MAX + 1) else { return };
        if bytes.len() > JOURNAL_MAX {
            self.frozen = true;
            host_sys::log::error(&format!(
                "items: {JOURNAL_NAME} is larger than {JOURNAL_MAX} bytes: the rest of it is not read, and it is not written this session"
            ));
        }
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(JOURNAL_MAX)]).into_owned();
        let (mut n, mut bad) = (0, 0);
        for line in text.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match parse_line(line) {
                Some(g) if self.grants.len() < GRANTS_MAX => {
                    self.grants.push(g);
                    n += 1;
                }
                _ => bad += 1,
            }
        }
        let line = format!(
            "items: {n} grant(s) of the mods read from {JOURNAL_NAME}{}",
            if bad > 0 { " (some lines were not grants: skipped)" } else { "" }
        );
        if bad > 0 { host_sys::log::warn(&line) } else { host_sys::log::info(&line) }
    }

    fn write(&mut self, disk: &dyn crate::disk::Disk) {
        self.dirty = false;
        let Some(path) = &self.path else { return };
        if self.frozen {
            return;
        }
        if !disk.write_atomic(path, format(&self.grants).as_bytes()) {
            host_sys::log::error(&format!("items: {JOURNAL_NAME} could not be written: the mods' grants may be lost"));
        }
    }

    fn remove(&mut self, i: usize) {
        let mut g = self.grants.remove(i);
        g.settle(GrantResult::Given);
    }

    /// The grants that belong to no slot given to `slot`, the playthrough now played. A queued one whose key its mod
    /// has in that slot already is dropped (`known`); a given or saved one takes the slot, and the other row of its
    /// key there is dropped instead.
    fn bind(&mut self, slot: i32) {
        let mut i = self.grants.len();
        while i > 0 {
            i -= 1;
            if i >= self.grants.len() || self.grants[i].slot.is_some() {
                continue;
            }
            self.dirty = true;
            let g = &self.grants[i];
            let same = |o: &Grant| !g.key.is_empty() && o.owner == g.owner && o.key == g.key;
            if g.state == GrantState::Queued {
                if self.grants.iter().any(|o| same(o) && knows(o.slot, Some(slot))) {
                    let mut g = self.grants.remove(i);
                    g.settle(GrantResult::Known);
                } else {
                    self.grants[i].slot = Some(slot);
                }
                continue;
            }
            let (owner, key) = (g.owner.clone(), g.key.clone());
            self.grants[i].slot = Some(slot);
            if key.is_empty() {
                continue;
            }
            let mut j = self.grants.len();
            while j > 0 {
                j -= 1;
                let o = &self.grants[j];
                if j != i && o.slot == Some(slot) && o.owner == owner && o.key == key {
                    let mut o = self.grants.remove(j);
                    o.settle(GrantResult::Known);
                    if j < i {
                        i -= 1;
                    }
                }
            }
        }
    }

    /// What became of a slot's playthrough (storage's notes) followed by its grants.
    fn slot_changed(&mut self, c: crate::storage::SlotChange) {
        use crate::storage::SlotChange as C;
        let fresh = |it: &mut Self, s: i32| {
            let before = it.grants.len();
            it.grants.retain(|g| !(g.slot == Some(s) && g.state == GrantState::Saved));
            let mut moved = 0;
            for g in it.grants.iter_mut().filter(|g| g.slot == Some(s)) {
                g.slot = None;
                moved += 1;
            }
            if before != it.grants.len() || moved > 0 {
                it.dirty = true;
            }
        };
        match c {
            C::Gone(s) | C::New(s) => fresh(self, s),
            C::Copied { from, to } => {
                fresh(self, to);
                let mut copies = Vec::new();
                for g in self.grants.iter_mut().filter(|g| g.slot == Some(from)) {
                    let keep = match g.state {
                        GrantState::Saved => !g.key.is_empty(),
                        GrantState::Given => true,
                        GrantState::Queued => false,
                    };
                    if !keep {
                        continue;
                    }
                    let mut n = Grant::new(&g.owner, &g.item, g.count, &g.key, g.state);
                    n.slot = Some(to);
                    if g.state == GrantState::Given {
                        // (the playthrough saved as `to` has it; `from`'s file does not)
                        (n.tag, n.given_at, n.promise) = (g.tag, g.given_at, g.promise.take());
                        (g.state, g.tag) = (GrantState::Queued, 0);
                    }
                    copies.push(n);
                }
                let room = GRANTS_MAX.saturating_sub(self.grants.len());
                if copies.len() > room {
                    host_sys::log::warn(
                        "items: the grants' queue is full: some grants were not copied to the slot saved into",
                    );
                }
                self.dirty |= !copies.is_empty();
                self.grants.extend(copies.into_iter().take(room));
            }
        }
    }

    /// Whether giving may go on this frame: not while a save loaded (`reloaded`) is one storage has not yet seen
    /// (its save `serial` the same as at the last step), up to [`RELOAD_WAIT_FRAMES`].
    fn may_give(&mut self, serial: u32, reloaded: bool) -> bool {
        if reloaded && serial == self.last_serial {
            self.hold = Some((serial, self.frames + RELOAD_WAIT_FRAMES));
        }
        self.last_serial = serial;
        match self.hold {
            Some((s, until)) if s == serial && self.frames < until => false,
            Some(_) => {
                self.hold = None;
                true
            }
            None => true,
        }
    }
}

/// Whether a grant's key, kept in `kept`, is known in `slot`: the same slot, or every slot.
fn knows(kept: Option<i32>, slot: Option<i32>) -> bool {
    kept == slot || kept == Some(EVERY_SLOT)
}

/// Whether a grant of `slot` is given while `now` is played: its own slot's playthrough, or it belongs to none.
#[must_use]
pub fn for_slot(slot: Option<i32>, now: Option<i32>) -> bool {
    slot.is_none() || slot == now
}

impl Services {
    /// An item a mod's content declared, by its id (`"owner/name:id"`, `":id"` the mod's own), as its game name; any
    /// other text as it is.
    fn item_name(&self, id: &ModId, item: &str) -> String {
        if item.contains(':')
            && let Some(n) = self.content_resolve(id, item)
        {
            return n;
        }
        item.to_owned()
    }

    /// The items' frame, after `update`: the service's events, then one grant given; the file written when it
    /// changed.
    pub(crate) fn items_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        // (no list made while no running mod may grant: the frame's usual case)
        let read = self.held_by_any_p(Permission::ItemsRead);
        let grant_ids: Vec<ModId> = if self.held_by_any_p(Permission::ItemsGrant) {
            self.running_ids().into_iter().filter(|id| self.holds_p(id, Permission::ItemsGrant)).collect()
        } else {
            Vec::new()
        };
        let grant = !grant_ids.is_empty();
        let f = game_core::items::features();
        let has = f.checked || f.granted || f.give || f.held;
        let watch = (read || grant) && has;
        let disk = std::sync::Arc::clone(&self.disk);
        self.items.get_mut().frames += 1;
        // (what became of the slots: followed whether or not a mod grants now, as the file holds their grants)
        let changes = self.storage.get_mut().take_slot_changes(main);
        if !changes.is_empty() {
            let it = self.items.get_mut();
            it.load(disk.as_ref());
            for c in changes {
                it.slot_changed(c);
            }
        }
        if watch != game_core::items::watching() {
            game_core::items::watch(main, watch);
        }
        if watch {
            if grant {
                let now = self.storage.get_mut().slot(main);
                let it = self.items.get_mut();
                it.load(disk.as_ref());
                if let Some(slot) = now
                    && it.grants.iter().any(|g| g.slot.is_none())
                {
                    it.bind(slot);
                }
            }
            let mut seen = Seen::default();
            game_core::items::poll(main, &mut seen);
            let reloaded = !seen.reloaded.is_empty();
            self.items_apply(seen, main, scripts);
            let serial = self.storage.get_mut().save_serial();
            if self.items.get_mut().may_give(serial, reloaded) && grant && f.give {
                let now = self.storage.get_mut().slot(main);
                self.give_one(main, &grant_ids, now);
            }
        }
        let it = self.items.get_mut();
        if it.dirty {
            it.write(disk.as_ref());
        }
    }

    fn items_apply(&mut self, seen: Seen, main: &MainThread, scripts: &mut dyn ScriptHost) {
        for (ev, mut v, tag) in seen.out {
            let mut settle = None;
            if ev == EventId::ItemsGranted
                && let crate::value::Value::Record(fields) = &mut v
            {
                let it = self.items.get_mut();
                let mine = (tag != 0).then(|| it.grants.iter().position(|g| g.tag == tag)).flatten();
                let (who, key) = match mine {
                    Some(i) => (
                        Some(it.grants[i].owner.clone()),
                        (!it.grants[i].key.is_empty()).then(|| it.grants[i].key.clone()),
                    ),
                    None => (it.recent.iter().find(|(t, _)| tag != 0 && *t == tag).map(|(_, m)| m.clone()), None),
                };
                for (k, val) in fields.iter_mut() {
                    if k == "mod" {
                        *val = who.clone().map_or(crate::value::Value::Null, crate::value::Value::String);
                    } else if k == "key" {
                        *val = key.clone().map_or(crate::value::Value::Null, crate::value::Value::String);
                    }
                }
                settle = mine;
            }
            scripts.fire(main, self, ev as u16, &v, None);
            // (after granted's listeners: both seen at this frame)
            if let Some(i) = settle
                && let Some(g) = self.items.get_mut().grants.get_mut(i)
            {
                g.settle(GrantResult::Given);
            }
        }
        let it = self.items.get_mut();
        for certain in seen.reloaded {
            let (mut back, mut kept) = (0, 0);
            for g in it.grants.iter_mut().filter(|g| g.state == GrantState::Given) {
                if !certain && it.frames - g.given_at < GIVEN_GRACE_FRAMES {
                    kept += 1;
                } else {
                    g.state = GrantState::Queued;
                    back += 1;
                }
            }
            if kept > 0 {
                host_sys::log::info(
                    "items: the flags changed as a load changes them, with no save loaded, just after a grant was given: the grants given since stay given",
                );
            }
            if back > 0 {
                host_sys::log::info(&format!(
                    "items: a save was loaded: {back} grant(s) of the mods given since the last save will be given again"
                ));
                it.dirty = true;
            }
        }
        for _ in 0..seen.saved {
            let mut i = it.grants.len();
            while i > 0 {
                i -= 1;
                if it.grants[i].state != GrantState::Given {
                    continue;
                }
                it.dirty = true;
                if it.grants[i].key.is_empty() {
                    if it.grants[i].tag != 0 {
                        if it.recent.len() == RECENT {
                            it.recent.remove(0);
                        }
                        let (t, o) = (it.grants[i].tag, it.grants[i].owner.clone());
                        it.recent.push((t, o));
                    }
                    it.remove(i);
                } else {
                    it.grants[i].state = GrantState::Saved;
                }
            }
        }
    }

    fn give_one(&mut self, main: &MainThread, granting: &[ModId], now: Option<i32>) {
        let it = self.items.get_mut();
        let frames = it.frames;
        let Some(i) = it.grants.iter().position(|g| {
            g.state == GrantState::Queued
                && g.retry <= frames
                && for_slot(g.slot, now)
                && granting.iter().any(|m| m.as_str() == g.owner)
        }) else {
            return;
        };
        if !game_core::items::ready() {
            return;
        }
        it.next_tag = it.next_tag.wrapping_add(1).max(1);
        let tag = it.next_tag;
        let g = &mut it.grants[i];
        g.tag = tag;
        match game_core::items::give(main, &g.item, g.count, tag) {
            Err(game_core::items::GiveError::NotNow) => (),
            Ok(game_core::items::Given::Full) => {
                g.retry = frames + FULL_RETRY_FRAMES;
                g.tag = 0;
                if !g.told_full {
                    g.told_full = true;
                    host_sys::log::info(&format!(
                        "items: no room for {} {} from {}: the grant waits and is tried again",
                        g.count, g.item, g.owner
                    ));
                }
            }
            Ok(game_core::items::Given::Taken(added)) => {
                g.state = GrantState::Given;
                g.given_at = frames;
                // (what the game added, not what the grant asked: a song known already adds none, so a stop takes
                // back none of what the player earned)
                let (owner, item, count) = (ModId::new(g.owner.as_str()), g.item.clone(), added.unsigned_abs());
                it.dirty = true;
                self.journal.get_mut().write(main, &owner, Write::ItemGiven { item, count });
            }
            Err(game_core::items::GiveError::Refused) => {
                host_sys::log::warn(&format!(
                    "items: the game would not take {} {} from {}: the grant is dropped",
                    g.count, g.item, g.owner
                ));
                g.settle(GrantResult::Dropped);
                it.remove(i);
                it.dirty = true;
            }
        }
    }

    /// A mod's grants as the queue keeps them, in order: each its item, count, key ("" none), state's letter (q
    /// queued, g given, s saved) and save slot. For a fake game's `game.grants` (`Longshot.exe mod test`).
    pub fn grants_of(&self, id: &str) -> Vec<(String, i32, String, char, Option<i32>)> {
        let items = self.items.borrow();
        let mine = items.grants.iter().filter(|g| g.owner == id);
        mine.map(|g| (g.item.clone(), g.count, g.key.clone(), g.state.char(), g.slot)).collect()
    }

    /// A stopped mod's Promises let go; its grants wait for its next start.
    pub(crate) fn items_gone(&self, id: &ModId) {
        for g in self.items.borrow_mut().grants.iter_mut().filter(|g| g.owner == id.as_str()) {
            g.promise = None;
        }
    }
}

fn not_an_item(item: &str) -> ApiError {
    let shown: String = item.chars().take(64).collect();
    ApiError::new(
        ErrorClass::UnknownName,
        format!("{shown:?} is not an item's name (the game's actor names: letters, digits and _, as Item_Bomb)"),
    )
}

impl Services {
    fn own_usable_name(&self, owner: &ModId, item: &str) -> ApiResult<String> {
        let (prefix, _) = item.split_once(':').ok_or_else(|| not_an_item(item))?;
        if !prefix.is_empty() && prefix != owner.as_str() {
            return Err(not_an_item(item));
        }
        self.content_resolve(owner, item)
            .filter(|n| n.starts_with("Item_") && game_core::items::name_ok(n) && n.len() < 64)
            .ok_or_else(|| not_an_item(item))
    }
}

impl ItemsApi for Services {
    fn register_usable(&self, cx: &mut CallCx<'_>, item: &str) -> ApiResult<()> {
        let name = self.own_usable_name(cx.mod_id, item)?;
        if game_core::equipment::register(cx.mod_id.as_str(), &name) {
            Ok(())
        } else {
            Err(ApiError::limit("usable item sites unavailable or registration full"))
        }
    }

    fn is_selected(&self, cx: &mut CallCx<'_>, item: &str) -> ApiResult<bool> {
        Ok(game_core::equipment::selected(cx.mod_id.as_str(), &self.own_usable_name(cx.mod_id, item)?))
    }

    fn set_usable_count(&self, cx: &mut CallCx<'_>, item: &str, count: i64) -> ApiResult<()> {
        if !(-1..=99).contains(&count) {
            return Err(ApiError::argument("count must be -1 through 99"));
        }
        let name = self.own_usable_name(cx.mod_id, item)?;
        if game_core::equipment::set_count(cx.mod_id.as_str(), &name, count as i32) {
            Ok(())
        } else {
            Err(not_an_item(item))
        }
    }

    fn grant(&self, cx: &mut CallCx<'_>, item: &str, options: &GrantOptions, promise: Promise) -> ApiResult<()> {
        let name = self.item_name(cx.mod_id, item);
        if !game_core::items::name_ok(&name) {
            return Err(not_an_item(&name));
        }
        let count = options.count.unwrap_or(1);
        if !(1..=999).contains(&count) {
            return Err(ApiError::argument(format!("count: 1 to 999, not {count}")));
        }
        let key = options.key.clone().unwrap_or_default();
        if (options.key.is_some() && key.is_empty()) || key.len() > KEY_MAX || key.contains('\0') {
            return Err(ApiError::argument(format!(
                "key: 1 to {KEY_MAX} bytes, without a NUL (leave it out for none)"
            )));
        }
        let slot = self.storage.borrow().slot(cx.main()?);
        let mut it = self.items.borrow_mut();
        it.load(self.disk.as_ref());
        let owner = cx.mod_id.as_str();
        if !key.is_empty() {
            if it.grants.iter().any(|g| g.owner == owner && g.key == key && knows(g.slot, slot)) {
                crate::bindings::resolve::items_grant(promise, GrantResult::Known);
                return Ok(());
            }
            if it.grants.iter().filter(|g| g.owner == owner && !g.key.is_empty()).count() >= KEYED_PER_MOD {
                host_sys::log::warn(&format!(
                    "items: {owner} has {KEYED_PER_MOD} grants with a key, the most a mod keeps: more are refused"
                ));
                return Err(ApiError::limit(format!(
                    "the mod has {KEYED_PER_MOD} grants with a key, the most it may keep"
                )));
            }
        }
        if it.grants.len() >= GRANTS_MAX {
            return Err(ApiError::limit(format!("the grants' queue is full ({GRANTS_MAX})")));
        }
        let mut g = Grant::new(owner, &name, i32::try_from(count).unwrap_or(1), &key, GrantState::Queued);
        g.slot = slot;
        g.promise = Some(promise);
        it.grants.push(g);
        it.dirty = true;
        Ok(())
    }

    fn pending(&self, cx: &mut CallCx<'_>) -> ApiResult<i64> {
        let now = self.storage.borrow().slot(cx.main()?);
        let mut it = self.items.borrow_mut();
        it.load(self.disk.as_ref());
        let mine = |g: &&Grant| g.state == GrantState::Queued && g.owner == cx.mod_id.as_str() && for_slot(g.slot, now);
        Ok(it.grants.iter().filter(mine).count() as i64)
    }

    fn held(&self, cx: &mut CallCx<'_>, item: &str) -> ApiResult<Option<i64>> {
        let name = self.item_name(cx.mod_id, item);
        if !game_core::items::name_ok(&name) {
            return Err(not_an_item(&name));
        }
        Ok(game_core::items::held(&name).map(i64::from))
    }

    fn remove(&self, cx: &mut CallCx<'_>, item: &str, options: &RemoveOptions) -> ApiResult<bool> {
        let main = cx.main()?;
        let name = self.item_name(cx.mod_id, item);
        if !game_core::items::name_ok(&name) {
            return Err(not_an_item(&name));
        }
        let count = options.count.unwrap_or(1);
        if !(1..=999).contains(&count) {
            return Err(ApiError::argument(format!("a remove's count is 1 to 999, not {count}")));
        }
        // (out of play, in an event, loading: nothing taken, false)
        if !game_core::items::ready() {
            return Ok(false);
        }
        let n = i32::try_from(count).unwrap_or(1);
        match game_core::items::take(main, &name, n) {
            Ok(taken) => {
                host_sys::log::info(&format!("items: {} took {taken} {name} (asked {count})", cx.mod_id));
                // (what was taken, not what was asked: a stop gives back only that; none taken, nothing kept)
                self.journal.borrow_mut().write(
                    main,
                    cx.mod_id,
                    Write::ItemTaken { item: name, count: taken.unsigned_abs() },
                );
                Ok(true)
            }
            Err(game_core::items::GiveError::NotNow) => Ok(false),
            Err(game_core::items::GiveError::Refused) => Err(ApiError::new(
                ErrorClass::UnknownName,
                format!("the game takes no {name:?} (no pouch content of that name, or this build cannot)"),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_escape_and_come_back() {
        let k = "quest 1/a b%";
        let e = key_escape(k);
        assert_eq!(e, "quest%201/a%20b%25");
        assert_eq!(key_unescape(&e).as_deref(), Some(k));
        assert_eq!(key_escape(""), "-");
        assert_eq!(key_unescape("-").as_deref(), Some(""));
        assert!(key_unescape("%zz").is_none());
    }

    #[test]
    fn a_line_reads_back_and_a_given_grant_is_queued_again() {
        let g = parse_line("g 3 me/mod Item_Bomb k1").unwrap();
        assert_eq!(g.state, GrantState::Queued);
        assert_eq!((g.count, g.owner.as_str(), g.item.as_str(), g.key.as_str()), (3, "me/mod", "Item_Bomb", "k1"));
        assert!(parse_line("x 3 me/mod Item_Bomb -").is_none());
        assert!(parse_line("q 1000 me/mod Item_Bomb -").is_none());
        let text = format(&[g]);
        assert!(text.lines().nth(1).is_some_and(|l| l == "q - 3 me/mod Item_Bomb k1"));
    }

    #[test]
    fn a_grants_slot_is_kept_in_its_line_and_gives_it_only_in_that_slot() {
        let g = parse_line("q 2 1 me/mod Item_Bomb -").unwrap();
        assert_eq!((g.slot, g.count), (Some(2), 1));
        assert!(format(&[g]).lines().nth(1).is_some_and(|l| l == "q 2 1 me/mod Item_Bomb -"));
        assert!(parse_line("q - 1 me/mod Item_Bomb -").unwrap().slot.is_none());
        assert!(parse_line("q x 1 me/mod Item_Bomb -").is_none());
        assert!(parse_line("q 100 1 me/mod Item_Bomb -").is_none(), "a slot out of range");
        assert!(for_slot(Some(1), Some(1)) && for_slot(None, Some(1)) && for_slot(None, None));
        assert!(!for_slot(Some(1), Some(0)) && !for_slot(Some(1), None));
    }

    #[test]
    fn a_grant_of_no_slot_takes_the_next_one_and_a_known_key_there_drops_it() {
        let mut it = ItemsService::default();
        let mut kept = Grant::new("me/mod", "Item_Bomb", 1, "k", GrantState::Saved);
        kept.slot = Some(0);
        it.grants.push(kept);
        it.grants.push(Grant::new("me/mod", "Item_Bomb", 1, "k", GrantState::Queued));
        it.grants.push(Grant::new("me/mod", "Item_Arrow", 1, "k2", GrantState::Queued));
        it.grants.push(Grant::new("me/mod", "Item_Arrow", 1, "", GrantState::Queued));
        it.bind(0);
        let got: Vec<_> = it.grants.iter().map(|g| (g.item.as_str(), g.key.as_str(), g.slot)).collect();
        assert_eq!(got, [("Item_Bomb", "k", Some(0)), ("Item_Arrow", "k2", Some(0)), ("Item_Arrow", "", Some(0))]);
        assert!(it.dirty);
    }

    fn rows(it: &ItemsService) -> Vec<(&str, char, Option<i32>)> {
        it.grants.iter().map(|g| (g.key.as_str(), g.state.char(), g.slot)).collect()
    }

    fn keyed(key: &str, state: GrantState, slot: Option<i32>) -> Grant {
        let mut g = Grant::new("me/mod", "Item_Bomb", 1, key, state);
        g.slot = slot;
        g
    }

    #[test]
    fn a_given_or_saved_grant_of_no_slot_takes_it_and_the_other_row_goes() {
        let mut it = ItemsService::default();
        it.grants.push(keyed("a", GrantState::Queued, Some(0)));
        it.grants.push(keyed("b", GrantState::Saved, Some(0)));
        it.grants.push(keyed("a", GrantState::Given, None));
        it.grants.push(keyed("b", GrantState::Saved, None));
        it.bind(0);
        assert_eq!(rows(&it), [("a", 'g', Some(0)), ("b", 's', Some(0))], "the given one kept, not dropped as known");
    }

    #[test]
    fn a_slot_deleted_or_made_anew_forgets_its_keys_and_hands_on_its_waiting_grants() {
        use crate::storage::SlotChange as C;
        for c in [C::Gone(1), C::New(1)] {
            let mut it = ItemsService::default();
            it.grants.push(keyed("old", GrantState::Saved, Some(1)));
            it.grants.push(keyed("q", GrantState::Queued, Some(1)));
            it.grants.push(keyed("g", GrantState::Given, Some(1)));
            it.grants.push(keyed("other", GrantState::Saved, Some(2)));
            it.grants.push(keyed("all", GrantState::Saved, Some(EVERY_SLOT)));
            it.slot_changed(c);
            assert_eq!(
                rows(&it),
                [("q", 'q', None), ("g", 'g', None), ("other", 's', Some(2)), ("all", 's', Some(EVERY_SLOT))]
            );
            // (the new playthrough is loaded: the old key sent again is given, not `known`)
            it.grants.push(keyed("old", GrantState::Queued, None));
            it.bind(1);
            assert!(it.grants.iter().any(|g| g.key == "old" && g.state == GrantState::Queued && g.slot == Some(1)));
        }
    }

    #[test]
    fn a_playthrough_saved_into_another_slot_takes_its_keys_there() {
        let mut it = ItemsService::default();
        it.grants.push(keyed("s", GrantState::Saved, Some(1)));
        it.grants.push(keyed("g", GrantState::Given, Some(1)));
        it.grants.push(keyed("q", GrantState::Queued, Some(1)));
        it.grants.push(keyed("was", GrantState::Saved, Some(2)));
        it.slot_changed(crate::storage::SlotChange::Copied { from: 1, to: 2 });
        assert_eq!(
            rows(&it),
            [("s", 's', Some(1)), ("g", 'q', Some(1)), ("q", 'q', Some(1)), ("s", 's', Some(2)), ("g", 'g', Some(2))]
        );
    }

    #[test]
    fn an_older_files_saved_keys_are_known_in_every_slot() {
        let g = parse_line("s 1 me/mod Item_Bomb k").unwrap();
        assert_eq!(g.slot, Some(EVERY_SLOT));
        assert!(format(&[g]).lines().nth(1).is_some_and(|l| l == "s * 1 me/mod Item_Bomb k"));
        assert_eq!(parse_line("s * 1 me/mod Item_Bomb k").unwrap().slot, Some(EVERY_SLOT));
        assert!(parse_line("q * 1 me/mod Item_Bomb k").is_none(), "only a saved key is known everywhere");
        assert_eq!(parse_line("q 1 me/mod Item_Bomb k").unwrap().slot, None);
        let mut it = ItemsService::default();
        it.grants.push(parse_line("s 1 me/mod Item_Bomb k").unwrap());
        for slot in [3, 0] {
            it.grants.push(keyed("k", GrantState::Queued, None));
            it.bind(slot);
            assert_eq!(rows(&it), [("k", 's', Some(EVERY_SLOT))], "known in slot {slot} too");
        }
    }

    #[test]
    fn nothing_is_given_after_a_load_until_storage_has_seen_its_slot() {
        let mut it = ItemsService { frames: 1, ..ItemsService::default() };
        assert!(it.may_give(5, false));
        it.frames = 2;
        assert!(!it.may_give(5, true), "the load seen before storage's note");
        it.frames = 3;
        assert!(!it.may_give(5, false));
        it.frames = 4;
        assert!(it.may_give(6, false), "storage saw it");
        it.frames = 5;
        assert!(it.may_give(7, true), "storage saw this one already");
        it.frames = 6;
        assert!(!it.may_give(7, true), "a reload with no load note");
        it.frames = 6 + RELOAD_WAIT_FRAMES;
        assert!(it.may_give(7, false), "not for ever");
    }

    #[test]
    fn a_grant_off_the_main_thread_is_refused() {
        use crate::call::{CallHost, Context, HeapCharge, HeapCounter, Settlements};
        use crate::value::{CallbackId, Value};
        struct Host(std::sync::Arc<Settlements>);
        impl CallHost for Host {
            fn promise(&mut self) -> Promise {
                self.0.promise(1)
            }
            fn call_now(&mut self, _cb: CallbackId) -> ApiResult<Value> {
                Err(ApiError::host("none"))
            }
            fn keep(&mut self, _cb: CallbackId) {}
            fn release(&mut self, _cb: CallbackId) {}
            fn charge(&mut self, bytes: usize) -> Option<HeapCharge> {
                HeapCharge::take(&HeapCounter::new(1 << 20), bytes)
            }
            fn fault(&mut self, _at: &str, _what: &str) {}
        }
        let s = Services::for_tests(std::sync::Arc::new(crate::disk::MemDisk::new()));
        let id = ModId::new("me/mod");
        let mut h = Host(std::sync::Arc::default());
        let p = h.promise();
        let mut cx = CallCx::elsewhere(Context::Worker, &id, &mut h);
        let opts = GrantOptions { count: None, key: Some("k".into()) };
        assert!(ItemsApi::grant(&s, &mut cx, "Item_Bomb", &opts, p).is_err());
        assert!(ItemsApi::pending(&s, &mut cx).is_err());
        assert!(s.items.borrow().grants.is_empty());
    }
}
