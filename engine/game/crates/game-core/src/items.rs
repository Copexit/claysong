//! The game's items: what Hero takes and checks, and the one way the game side gives him an item. The mods'
//! `items` namespace and the Debug tab's Inventory page come here.
//!
//! What is known of the game's item path, and how (spike S2 of the Modding API plan): docs/dev/reference/items.md. In
//! short:
//!
//! - every item that reaches the pouch passes through the pouch's add: name, count and the game's own reason (a
//!   number, which [`Reason::of_game`] maps to Claysong's). Two hook sites watch it (items.pouchAdd at its entry,
//!   items.pouchAdded at its return, which says whether the add happened). They are reached on the game's threads:
//!   each add is recorded here and handed over at the next [`poll`];
//! - songs are not pouch contents: the game keeps them as `IsGet.<actor>` Bool flags, read here at each poll
//!   ([`crate::songs`] says which songs there are);
//! - a checked place (a chest opened, a heart taken) is a Bool64bitKey flag named by the placement's 64-bit id. The
//!   game's setter was not found, so the container is compared with its copy from the last poll: each flag that went
//!   from 0 to 1 is a check;
//! - a save loaded puts the flags back as that save had them: a lasting flag (one the game never resets by itself)
//!   going from 1 to 0, or the container itself replaced, says so ([`Sink::reloaded`]).
//!
//! Nothing here runs with nothing watching: no site is on and no flag is read until [`watch`] turns it on.
//!
//! The dungeon items (`Item_Dungeon_<Map|Compass|BossKey|SmallKey>_<dungeon>`) are no pouch contents either: the game
//! keeps them in its `DungeonInfo.<dungeon>` flags, which give, held and take read and write.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::cell::RefCell;
use std::sync::{Mutex, OnceLock, PoisonError};

use game_sites::chain::{self, Handler};
use game_sites::{MainCell, MainThread, SiteCx, SiteId};
use guest::GuestCtx;

use crate::call::{self, Caller, OwnThread};
use crate::flags::{self, FlagKind, GameData};
use crate::layout::flags as flag_layout;
use crate::layout::items as layout;
use crate::locations::Location;
use crate::mem;
use crate::rewards::guest_text;

// ---- the reasons ----

/// Why an item arrived, in Claysong's own words and order (the schema's `ItemReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    /// Picked up.
    PickedUp,
    /// Bought in a shop.
    Bought,
    /// Sold.
    Sold,
    /// Borrowed.
    Borrowed,
    /// Used.
    Used,
    /// Put back.
    PutBack,
    /// Broke.
    Broke,
    /// Given by an event.
    Event,
    /// Given by a script (the Debug tab's and the mods' gives).
    Script,
    /// Given by a sequence.
    Sequence,
    /// A museum's trade.
    MuseumTrade,
    /// A museum's return.
    MuseumReturn,
    /// A song learned: Claysong's own (a flag, not the pouch).
    Learned,
    /// A number the game gave that the table has not.
    Unknown,
}

/// The game's reason numbers (the number the pouch's add is given in w4), each mapped to Claysong's: keyed by the
/// game's number, listed in Claysong's order (docs/dev/reference/items.md says which source gives which).
const REASONS: [(u32, Reason); 12] = [
    (0, Reason::PickedUp),
    (5, Reason::Bought),
    (4, Reason::Sold),
    (6, Reason::Borrowed),
    (1, Reason::Used),
    (2, Reason::PutBack),
    (3, Reason::Broke),
    (7, Reason::Event),
    (9, Reason::Script),
    (8, Reason::Sequence),
    (10, Reason::MuseumTrade),
    (11, Reason::MuseumReturn),
];

impl Reason {
    /// The reason of the game's reason number, [`Reason::Unknown`] for one the table has not (`game_item_reason_of`).
    #[must_use]
    pub fn of_game(game: u32) -> Self {
        REASONS.iter().find(|(g, _)| *g == game).map_or(Reason::Unknown, |(_, r)| *r)
    }

    /// The game's number of the reason, `None` for [`Reason::Learned`] and [`Reason::Unknown`]
    /// (`game_item_reason_value`).
    #[must_use]
    pub fn game_value(self) -> Option<u32> {
        REASONS.iter().find(|(_, r)| *r == self).map(|(g, _)| *g)
    }

    /// Its number in the C's `GAME_ITEM_*` (the schema's order).
    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }
}

/// The reason of the game's reason number (`game_item_reason_of`).
#[must_use]
pub fn reason_of(game: u32) -> Reason {
    Reason::of_game(game)
}

/// The game's number of a reason (`game_item_reason_value`).
#[must_use]
pub fn reason_value(reason: Reason) -> Option<u32> {
    reason.game_value()
}

/// An item name as the game names its actors: 1 to 63 of `[A-Za-z0-9_]` (`game_item_name_ok`).
#[must_use]
pub fn name_ok(name: &str) -> bool {
    !name.is_empty() && name.len() < layout::ITEM_CAP && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

// ---- what the service reports ----

/// An item that reached Hero (the C's `GameItemGrant`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The actor's name ("Item_Bomb"), "" when unreadable.
    pub item: String,
    /// How many were added.
    pub count: i32,
    /// Why.
    pub reason: Reason,
    /// 0: the game's own; else the tag [`give`] was given.
    pub tag: u32,
}

/// A place checked (the C's `GameItemCheck`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// The map at the poll (`Sequence_CurrentBanc`), "" when unreadable.
    pub map: String,
    /// The placement's 64-bit id.
    pub id: u64,
    /// The game resets the flag by itself later (its entry's reset kind is not 0).
    pub resets: bool,
}

/// What a [`poll`] reports to, in this order: the save asked for, the checks, a reload, the adds.
pub trait Sink {
    /// A place was checked.
    fn checked(&mut self, check: &Check) {
        let _ = check;
    }

    /// An item reached Hero.
    fn granted(&mut self, grant: &Grant) {
        let _ = grant;
    }

    /// A save was loaded: the flags went back; checks were taken anew, none reported. `certain`: the game's
    /// save.load was reached; `false` when only the flags said so (a lasting flag back to 0, the container replaced,
    /// a song forgotten), which the game's own give of an item can do too.
    fn reloaded(&mut self, certain: bool) {
        let _ = certain;
    }

    /// The game was asked to save since the last poll (and did not drop the request).
    fn saved(&mut self) {}
}

/// What this build provides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Features {
    /// Checks: the Bool64bitKey container (the game's flags).
    pub checked: bool,
    /// Items reaching the inventory: the pouch's add is in this build.
    pub granted: bool,
    /// [`give`]: OneShotAddOrRemovePouchContent.
    pub give: bool,
    /// [`held`]: the pouch's count.
    pub held: bool,
}

/// What this build provides (`game_items_features`).
#[must_use]
pub fn features() -> Features {
    Features {
        checked: true,
        granted: Location::items_pouchAdd.func().is_some(),
        give: Location::items_addOrRemove.func().is_some(),
        held: Location::items_pouchCount.func().is_some(),
    }
}

/// Why a give or a take did not happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GiveError {
    /// Not now: the pouch or the flags are not ready, or no guest thread. Try at a later frame.
    #[error("the game cannot take or give an item now")]
    NotNow,
    /// Refused: no such item, a count out of 1 to 999, or this build cannot.
    #[error("no such item, or this build cannot give it")]
    Refused,
}

impl GiveError {
    /// A stable number for the error: 1 not now, 2 refused.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            GiveError::NotNow => 1,
            GiveError::Refused => 2,
        }
    }
}

/// What a give did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Given {
    /// The game took it: how many it added (0 when he had it already: a song known, a dungeon item held, a small
    /// key count at its most). What the undo journal keeps, so that a stop takes back only what the grant added.
    Taken(i32),
    /// The action ran and nothing was added: the pouch has no room for it (seen only while the service watches, its
    /// add site on).
    Full,
}

// ---- the songs ----

/// The songs the player's game has, and their `IsGet.<actor>` flags' hashes.
#[derive(Debug, Clone, Default)]
pub struct Songs {
    names: Vec<String>,
    flags: Vec<u32>,
}

impl Songs {
    /// The songs of these names (at most [`crate::layout::songs::SONGS_MAX`]).
    #[must_use]
    pub fn new(mut names: Vec<String>) -> Self {
        names.truncate(crate::layout::songs::SONGS_MAX);
        let flags = names.iter().map(|n| flags::hash(format!("IsGet.{n}").as_bytes())).collect();
        Self { names, flags }
    }

    /// The song of that name's index.
    #[must_use]
    pub fn of(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }

    /// How many there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// The songs, read from the player's RomFS at their first use, once it is ready.
fn songs() -> &'static Songs {
    static SONGS: OnceLock<Songs> = OnceLock::new();
    static NONE: Songs = Songs { names: Vec::new(), flags: Vec::new() };
    if let Some(s) = SONGS.get() {
        return s;
    }
    if !host_sys::romfs::ready() {
        return &NONE;
    }
    SONGS.get_or_init(|| Songs::new(crate::songs::names()))
}

// ---- the dungeon items ----

/// A dungeon item's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DungeonKind {
    /// The map (a Bool).
    Map,
    /// The compass (a Bool).
    Compass,
    /// The boss key (a Bool).
    BossKey,
    /// Small keys: the counts held now and got ever (Ints).
    SmallKey,
}

/// Each kind's word in the item's name, and its member's flag in `DungeonInfo.<dungeon>`.
const DUNGEON_KINDS: [(DungeonKind, &str, &str); 4] = [
    (DungeonKind::Map, "Map", "IsGetMap"),
    (DungeonKind::Compass, "Compass", "IsGetCompass"),
    (DungeonKind::BossKey, "BossKey", "IsGetBossKey"),
    (DungeonKind::SmallKey, "SmallKey", "SmallKeyNum"),
];

/// A dungeon item: its kind, its member's flag, and (small keys) the count ever got's flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Dungeon {
    kind: DungeonKind,
    flag: u32,
    total: u32,
}

/// `Item_Dungeon_<kind>_<dungeon>`: the item's flags (the queries QueryDungeonIsGetMap and the like read them for the
/// current scene's dungeon; the event actions OneShotDungeonGet* set them). Which dungeons there are is the player's
/// game's: a name whose flag the game has not is no item of its (the give, the take and the count find no flag).
fn dungeon(name: &str) -> Option<Dungeon> {
    let rest = name.strip_prefix("Item_Dungeon_")?;
    for (kind, word, member) in DUNGEON_KINDS {
        let Some(d) = rest.strip_prefix(word).and_then(|r| r.strip_prefix('_')) else { continue };
        // (the dungeon's name: a word of letters and digits)
        if !(1..=40).contains(&d.len()) || !d.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let flag = flags::hash(format!("DungeonInfo.{d}.{member}").as_bytes());
        let total = flags::hash(format!("DungeonInfo.{d}.SmallKeyTotalNum").as_bytes());
        return Some(Dungeon { kind, flag, total });
    }
    None
}

/// Whether the name is a dungeon item (`game_items_dungeon_item`).
#[must_use]
pub fn dungeon_item(name: &str) -> bool {
    dungeon(name).is_some()
}

// ---- what the sites record (on the game's threads) ----

/// The adds since the last poll, in their order: the sites push under the lock (no call), the poll takes them all.
struct Recorded {
    grants: Vec<Grant>,
    /// Adds past [`layout::RECORDED_MAX`] since the last poll.
    dropped: u32,
}

static RECORDED: Mutex<Recorded> = Mutex::new(Recorded { grants: Vec::new(), dropped: 0 });
static WATCHING: AtomicBool = AtomicBool::new(false);
/// save.load reached, and save requests let through (counters, any thread).
static LOADS: AtomicU32 = AtomicU32::new(0);
static SAVES: AtomicU32 = AtomicU32::new(0);

fn record(g: Grant) {
    let mut r = RECORDED.lock().unwrap_or_else(PoisonError::into_inner);
    if r.grants.len() < layout::RECORDED_MAX {
        r.grants.push(g);
    } else {
        r.dropped += 1;
    }
}

/// Each thread's adds under way (the add calls itself for a wallet's or a quiver's growth): the entry pushes, the
/// return pops.
#[derive(Default)]
struct Adds {
    open: Vec<Grant>,
    depth: usize,
    /// [`give`]'s tag while it calls the game on this thread.
    tag: u32,
    /// An add of that tag happened (the pouch took it; a full one takes nothing).
    added: bool,
}

thread_local! {
    static ADDS: RefCell<Adds> = RefCell::new(Adds::default());
}

/// items.pouchAdd, the add's entry: x1 the name's string, w3 the count, w4 the game's reason.
fn site_add(g: &mut GuestCtx<'_>) {
    let text = mem::read::<u64>(g.x(1), 0).unwrap_or(0);
    let item = String::from_utf8_lossy(&guest_text(text, layout::ITEM_CAP - 1)).into_owned();
    let count = g.w(3) as i32;
    let reason = Reason::of_game(g.w(4));
    ADDS.with_borrow_mut(|a| {
        let d = a.depth;
        a.depth += 1;
        // (deeper than the game goes: counted, not recorded)
        if d < layout::ADD_DEPTH {
            a.open.truncate(d);
            a.open.push(Grant { item, count, reason, tag: a.tag });
        }
    });
}

/// items.pouchAdded, the add's return: w0 bit 0 whether it added.
fn site_added(g: &mut GuestCtx<'_>) {
    let added = g.x(0) & 1 != 0;
    let done = ADDS.with_borrow_mut(|a| {
        // (the site was turned on during this add: its entry was not seen)
        if a.depth == 0 {
            return None;
        }
        a.depth -= 1;
        let open = a.open.get(a.depth)?.clone();
        if added && a.tag != 0 && open.tag == a.tag {
            a.added = true;
        }
        Some(open)
    });
    if let Some(open) = done
        && added
        && WATCHING.load(Ordering::Relaxed)
        && open.count > 0
        && !open.item.is_empty()
    {
        record(open);
    }
}

/// The items.pouchAdd site's callback (on while the items are watched).
pub(crate) fn on_items_pouch_add(cx: &mut SiteCx<'_, '_>) -> i32 {
    site_add(cx.guest());
    0
}

/// The items.pouchAdded site's callback (on while the items are watched).
pub(crate) fn on_items_pouch_added(cx: &mut SiteCx<'_, '_>) -> i32 {
    site_added(cx.guest());
    0
}

/// The save.load site's callback (on while the items are watched): the game's flags are about to be the save's.
pub(crate) fn on_save_load(_cx: &mut SiteCx<'_, '_>) -> i32 {
    LOADS.fetch_add(1, Ordering::Release);
    0
}

/// The save trace's note of a save request it let through (`game_items_note_save`: the save.request site's callback
/// calls it). Any thread.
pub fn note_save() {
    if WATCHING.load(Ordering::Relaxed) {
        SAVES.fetch_add(1, Ordering::Release);
    }
}

// ---- the checks: the Bool64bitKey container compared with its copy ----

/// What one pass of a [`Scan`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanOutcome {
    /// The first pass: the copy taken, nothing reported.
    First,
    /// A reload: the copy taken anew, nothing reported (a lasting entry back to 0, another container, another count,
    /// another id in a place, or more than [`layout::SCAN_MAX`] checks at once).
    Reloaded,
    /// Compared: each entry that went from 0 to 1 was reported.
    Compared,
}

/// The Bool64bitKey container as the last poll saw it.
#[derive(Debug, Default)]
pub struct Scan {
    /// The container's entries' guest address, and their bytes as last copied (16 each: the id at +0, the value at
    /// +12, the reset kind at +15).
    last: Option<(u64, Vec<u8>)>,
}

impl Scan {
    /// A scan with no copy yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { last: None }
    }

    /// Drops the copy: the next pass is a first.
    pub fn drop_copy(&mut self) {
        self.last = None;
    }

    /// How many entries went from 0 to 1 against the copy, `None` when it is a reload.
    fn ups(copy: &[u8], now: &[u8]) -> Option<u32> {
        let stride = flag_layout::BOOL64_STRIDE as usize;
        let value = flag_layout::BOOL64_VALUE as usize;
        let mut ups = 0;
        for (a, b) in copy.chunks_exact(stride).zip(now.chunks_exact(stride)) {
            // (another id in the place: the container was written anew)
            if a[..8] != b[..8] && !Self::fake_filled(&a[..8]) {
                return None;
            }
            let (was, is) = (a[value] != 0, b[value] != 0);
            // (a lasting flag back to 0: only a save loaded does that)
            if was && !is && b[layout::BOOL64_RESETS] == 0 {
                return None;
            }
            ups += u32::from(!was && is);
        }
        Some(ups)
    }

    /// Whether an entry's id was empty and the fake game filled it. The game's container holds every place from the
    /// save's load; the fake game (`modtool mod test`) adds a place's entry when a test first checks it, so an empty
    /// id taking one is not a container written anew there. Never true in the game's build.
    fn fake_filled(was_id: &[u8]) -> bool {
        cfg!(feature = "fake") && was_id.iter().all(|&b| b == 0)
    }

    /// Each entry that went from 0 to 1, to `checked`.
    fn report(copy: &[u8], now: &[u8], map: &str, checked: &mut dyn FnMut(Check)) {
        let stride = flag_layout::BOOL64_STRIDE as usize;
        let value = flag_layout::BOOL64_VALUE as usize;
        for (a, b) in copy.chunks_exact(stride).zip(now.chunks_exact(stride)) {
            if a[value] != 0 || b[value] == 0 {
                continue;
            }
            let mut id = [0u8; 8];
            id.copy_from_slice(&b[..8]);
            checked(Check { map: map.to_owned(), id: u64::from_le_bytes(id), resets: b[layout::BOOL64_RESETS] != 0 });
        }
    }

    /// One pass over the entries now at `now` (the container's guest address `entries`) against the copy, each
    /// 0 to 1 to `checked` (with `map`) (`game_items_scan`). The copy is `now` afterwards.
    pub fn pass(&mut self, entries: u64, now: &[u8], map: &str, checked: &mut dyn FnMut(Check)) -> ScanOutcome {
        let outcome = match &self.last {
            None => ScanOutcome::First,
            // (another container, or another size: a save's)
            Some((at, copy)) if *at != entries || copy.len() != now.len() => ScanOutcome::Reloaded,
            Some((_, copy)) => match Self::ups(copy, now) {
                // (a save loaded on top of one with fewer done: not the player's doing)
                None => ScanOutcome::Reloaded,
                Some(ups) if ups > layout::SCAN_MAX => ScanOutcome::Reloaded,
                Some(ups) => {
                    if ups > 0 {
                        Self::report(copy, now, map, checked);
                    }
                    ScanOutcome::Compared
                }
            },
        };
        self.last = Some((entries, now.to_vec()));
        outcome
    }
}

// ---- the poll (the acquire phase) ----

/// The poll's own state (the main thread's).
struct PollState {
    scan: Scan,
    buf: Vec<u8>,
    /// Each song's flag at the last poll, `None` not known yet.
    song_was: [Option<bool>; crate::layout::songs::SONGS_MAX],
    /// A song a mod gave through the game's own setter ([`give`]): its grant's tag, reported by the poll when the
    /// flag is seen set (the setter applies at the game's next update); 0 none.
    song_tag: [u32; crate::layout::songs::SONGS_MAX],
    /// A song a mod took away ([`take`]): its flag going back to 0 is the mod's doing, not a load.
    song_taken: [bool; crate::layout::songs::SONGS_MAX],
    loads_seen: u32,
    load_active: bool,
    saves_seen: u32,
}

impl PollState {
    // A request can stay active across consecutive frame polls. Count its first
    // poll once, otherwise replaying the first inventory grant starves the queue.
    fn began_load(&mut self, calls: u32) -> bool {
        let active = calls != self.loads_seen;
        let began = active && !self.load_active;
        self.loads_seen = calls;
        self.load_active = active;
        began
    }

    const fn new() -> Self {
        Self {
            scan: Scan::new(),
            buf: Vec::new(),
            song_was: [None; crate::layout::songs::SONGS_MAX],
            song_tag: [0; crate::layout::songs::SONGS_MAX],
            song_taken: [false; crate::layout::songs::SONGS_MAX],
            loads_seen: 0,
            load_active: false,
            saves_seen: 0,
        }
    }
}

static POLL: MainCell<PollState> = MainCell::new(PollState::new());

/// The three non-engine sites the watch owns, found once: `None` for one this host lacks.
fn sites() -> &'static [(Option<SiteId>, game_sites::SiteFn); 3] {
    static SITES: OnceLock<[(Option<SiteId>, game_sites::SiteFn); 3]> = OnceLock::new();
    SITES.get_or_init(|| {
        [
            (SiteId::by_name("items.pouchAdd"), on_items_pouch_add as game_sites::SiteFn),
            (SiteId::by_name("items.pouchAdded"), on_items_pouch_added),
            (SiteId::by_name("save.load"), on_save_load),
        ]
    })
}

/// The watch on or off (`game_items_watch`). On: the sites on, the flags compared from the next poll (its first takes
/// the copy and reports nothing). Off: the sites off and the copies dropped.
pub fn watch(main: &MainThread, on: bool) {
    if on == WATCHING.load(Ordering::Relaxed) {
        return;
    }
    let mut p = POLL.borrow(main);
    if on {
        p.loads_seen = LOADS.load(Ordering::Acquire);
        p.load_active = false;
        p.saves_seen = SAVES.load(Ordering::Acquire);
        p.song_was = [None; crate::layout::songs::SONGS_MAX];
        p.song_tag = [0; crate::layout::songs::SONGS_MAX];
        p.song_taken = [false; crate::layout::songs::SONGS_MAX];
        WATCHING.store(true, Ordering::Release);
    }
    for (site, f) in sites() {
        // (a site this host lacks: that part of the watch is off)
        if let Some(site) = *site {
            let _ = chain::set_owner(site, on.then_some(Handler::Fn(*f)));
        }
    }
    if !on {
        WATCHING.store(false, Ordering::Release);
        p.scan.drop_copy();
        p.buf = Vec::new();
    }
}

/// Whether the items are watched (`game_items_watching`).
#[must_use]
pub fn watching() -> bool {
    WATCHING.load(Ordering::Acquire)
}

/// The container now, into `buf`: its entries' guest address, `None` when there is none (no save loaded).
fn bool64_now(mgr: GameData, buf: &mut Vec<u8>) -> Option<u64> {
    let n = mem::read::<u32>(mgr.addr(), flag_layout::BOOL64_AT)?;
    let entries = mem::read::<u64>(mgr.addr(), flag_layout::BOOL64_AT + 8)?;
    if n == 0 || n > flag_layout::BOOL64_MAX {
        return None;
    }
    buf.resize(n as usize * flag_layout::BOOL64_STRIDE as usize, 0);
    mem::read_bytes(entries, 0, buf).then_some(entries)
}

/// What one poll found, delivered once the poll's state is let go (so a sink may give or take items).
#[derive(Default)]
struct Report {
    saved: bool,
    checks: Vec<Check>,
    reloaded: Option<bool>,
    grants: Vec<Grant>,
    lost: u32,
}

/// At the acquire phase: the save asked for, the checks, a reload and the adds since the last poll, in their order, to
/// `sink` (`game_items_poll`). Nothing when not watching.
pub fn poll(main: &MainThread, sink: &mut impl Sink) {
    if !WATCHING.load(Ordering::Acquire) {
        return;
    }
    let r = poll_report(main, songs());
    if r.saved {
        sink.saved();
    }
    for c in &r.checks {
        sink.checked(c);
    }
    if let Some(certain) = r.reloaded {
        sink.reloaded(certain);
    }
    if r.lost > 0 {
        host_sys::log::info(&format!(
            "items: {} item adds in one frame past the {} kept: not reported",
            r.lost,
            layout::RECORDED_MAX
        ));
    }
    for g in &r.grants {
        sink.granted(g);
    }
}

fn poll_report(main: &MainThread, songs: &Songs) -> Report {
    let mut out = Report::default();
    let mgr = GameData::current();
    let mut guard = POLL.borrow(main);
    let p = &mut *guard;
    let mut reloaded = false;
    let mut certain = false;
    let l = LOADS.load(Ordering::Acquire);
    if p.began_load(l) {
        reloaded = true;
        certain = true;
    }
    let sv = SAVES.load(Ordering::Acquire);
    if sv != p.saves_seen {
        p.saves_seen = sv;
        out.saved = true;
    }

    // the checks: with no save loaded (no container) the copy stays as it was, so the next save's is a reload
    let map = mgr.and_then(crate::state::map).unwrap_or_default();
    if let Some(entries) = mgr.and_then(|m| bool64_now(m, &mut p.buf)) {
        if reloaded {
            // (save.load said so: the copy taken anew, nothing reported)
            p.scan.drop_copy();
            p.scan.pass(entries, &p.buf, &map, &mut |_| {});
        } else if p.scan.pass(entries, &p.buf, &map, &mut |c| out.checks.push(c)) == ScanOutcome::Reloaded {
            reloaded = true;
        }
    }

    // the songs
    let now: Vec<Option<bool>> = songs.flags.iter().map(|&f| mgr.and_then(|m| m.bool(f))).collect();
    for (i, &is) in now.iter().enumerate() {
        if is == Some(false) && p.song_was[i] == Some(true) {
            if p.song_taken[i] {
                // (a mod took it: take)
                p.song_taken[i] = false;
            } else {
                // (a song is never forgotten but by a load)
                reloaded = true;
            }
        }
    }
    for (i, &is) in now.iter().enumerate() {
        if !reloaded && is == Some(true) && p.song_was[i] == Some(false) {
            record(Grant { item: songs.names[i].clone(), count: 1, reason: Reason::Learned, tag: p.song_tag[i] });
            p.song_tag[i] = 0;
        }
        if reloaded {
            // (a load before the setter applied: the grant's queue gives it again)
            p.song_tag[i] = 0;
        }
        if is.is_some() {
            p.song_was[i] = is;
        }
    }
    drop(guard);
    out.reloaded = reloaded.then_some(certain);

    // the adds, in their order
    let mut rec = RECORDED.lock().unwrap_or_else(PoisonError::into_inner);
    out.grants = core::mem::take(&mut rec.grants);
    out.lost = core::mem::take(&mut rec.dropped);
    out
}

// ---- giving ----

/// Whether the game can take an item now: a save loaded, Hero in play, no event, nothing loading
/// (`game_items_ready`).
#[must_use]
pub fn ready() -> bool {
    // (a field not read counts as not so, as the C's state record had it: 0)
    crate::state::read()
        .is_some_and(|s| s.mode == crate::state::Mode::Play && s.event != Some(true) && s.loading != Some(true))
}

/// A guest pointer's slot's value, `None` when unreadable or 0: the game's singletons, read through their slots.
fn slot(at: Location) -> Option<u64> {
    mem::read_ptr(at.addr(), 0)
}

/// The pouch's add or remove by name, with the reason Script (`game_items_pouch_change`: the Debug tab's Inventory
/// page's too): `delta` > 0 adds, < 0 removes. The event's status ([`layout::STATUS_DONE`] done, 3 refused), or
/// `None` when the pouch is not ready or the call could not be made.
pub fn pouch_change(caller: &mut impl Caller, name: &str, delta: i32) -> Option<i32> {
    let pouch = slot(Location::items_pouch);
    let state = slot(Location::items_pouchState);
    if Location::items_addOrRemove.func().is_none()
        || !pouch.is_some_and(|p| mem::read_ptr(p, 0).is_some())
        || !state.is_some_and(|s| mem::read_ptr(s, 0).is_some())
        || slot(Location::items_actorDb).is_none()
        || slot(Location::items_actorInfo).is_none()
        || delta == 0
        || name.len() >= layout::POUCH_NAME_MAX
    {
        return None;
    }
    // OneShotAddOrRemovePouchContent reads the event's parameters through pointers: they go below the caller's stack
    let event = caller.stack_pointer()?.checked_sub(layout::EVENT_FRAME)? & !0xf;
    let mut ev = [0u8; layout::EVENT_FRAME as usize];
    let at = |o: u64| o as usize;
    ev[at(layout::EVENT_NAME)..at(layout::EVENT_NAME) + name.len()].copy_from_slice(name.as_bytes());
    for (where_, to) in layout::EVENT_POINTERS {
        ev[at(where_)..at(where_) + 8].copy_from_slice(&(event + to).to_le_bytes());
    }
    // (the reason: the game's own text "Script")
    let reason = at(layout::EVENT_REASON.offset());
    ev[reason..reason + 8].copy_from_slice(&Location::items_reasonScript.addr().to_le_bytes());
    let d = at(layout::EVENT_DELTA.offset());
    ev[d..d + 4].copy_from_slice(&(delta as u32).to_le_bytes());
    if !mem::write_bytes(event, 0, &ev) {
        return None;
    }
    call::items::add_or_remove(caller, event).ok()?;
    // (two bits: 0 to 3)
    layout::EVENT_STATUS.read(event).map(|s| (s >> layout::EVENT_STATUS_SHIFT) as i32)
}

/// The pouch manager's count of a content by name (`game_items_pouch_count`), `None` when the pouch is not ready or
/// the call could not be made.
pub fn pouch_count(caller: &mut impl Caller, name: &str) -> Option<i32> {
    let manager = slot(Location::items_pouchManager)?;
    if Location::items_pouchCount.func().is_none() || name.len() >= layout::POUCH_NAME_MAX {
        return None;
    }
    let frame = caller.stack_pointer()?.checked_sub(layout::COUNT_FRAME)? & !0xf;
    let mut f = vec![0u8; layout::COUNT_FRAME as usize];
    f[..8].copy_from_slice(&(frame + layout::COUNT_NAME).to_le_bytes());
    let n = layout::COUNT_NAME as usize;
    f[n..n + name.len()].copy_from_slice(name.as_bytes());
    if !mem::write_bytes(frame, 0, &f) {
        return None;
    }
    call::items::pouch_count(caller, frame, manager).ok()
}

/// How many of the item Hero holds now (`game_items_held`): a pouch content's count, 1 or 0 for a song or a dungeon
/// Bool, a dungeon's small keys held; `None` when not known (no save loaded, this build cannot, or not a guest
/// thread). The acquire phase or a guest thread (it calls the game).
#[must_use]
pub fn held(name: &str) -> Option<i32> {
    held_of(songs(), name)
}

fn held_of(songs: &Songs, name: &str) -> Option<i32> {
    if !name_ok(name) {
        return None;
    }
    if let Some(d) = dungeon(name) {
        let mgr = GameData::current()?;
        return match d.kind {
            DungeonKind::SmallKey => mgr.number(FlagKind::Int, d.flag).map(|n| n as i32),
            _ => mgr.bool(d.flag).map(i32::from),
        };
    }
    if let Some(i) = songs.of(name) {
        return GameData::current()?.bool(songs.flags[i]).map(i32::from);
    }
    pouch_count(&mut OwnThread, name)
}

/// A small key count `n` moved by `delta`, clamped to what the game holds: the new count and how many changed.
fn small_keys_moved(n: i64, delta: i32) -> (i64, i32) {
    let now = (n + i64::from(delta)).clamp(0, layout::SMALL_KEYS_MAX);
    (now, (now - n).unsigned_abs().min(i32::MAX as u64) as i32)
}

/// How many a pouch change moved, from the counts held before and after (`None`: not known). Unknown, a give counts
/// what it asked for when the game reported an add (`asked`), and a take counts none: an undo then gives nothing back
/// rather than items the player never had.
fn pouch_moved(before: Option<i32>, after: Option<i32>, asked: i32) -> i32 {
    match (before, after) {
        (Some(b), Some(a)) => (a - b).abs(),
        _ => asked,
    }
}

/// A dungeon item given (by the game's flag setters) or taken: how many changed.
fn dungeon_change(d: Dungeon, name: &str, delta: i32, tag: u32) -> Result<i32, GiveError> {
    let mgr = GameData::current().ok_or(GiveError::NotNow)?;
    let given;
    let ok = if d.kind == DungeonKind::SmallKey {
        // (the count held, never below 0; a give adds to the count ever got too, as OneShotDungeonGetSmallKey)
        let n = mgr.number(FlagKind::Int, d.flag).ok_or(GiveError::NotNow)?;
        let now;
        (now, given) = small_keys_moved(n, delta);
        let ok = mgr.set_int(d.flag, now as i32).is_ok();
        // (what the clamp let in: the count ever got, and the grant reported, count only that)
        if ok
            && given > 0
            && let Some(t) = mgr.number(FlagKind::Int, d.total)
        {
            let _ = mgr.set_int(d.total, t.saturating_add(i64::from(given)).min(i64::from(i32::MAX)) as i32);
        }
        ok
    } else {
        let had = mgr.bool(d.flag).ok_or(GiveError::NotNow)?;
        given = i32::from(had != (delta > 0));
        given == 0 || mgr.set_bool_queued(&mut OwnThread, d.flag, delta > 0).is_ok()
    };
    if !ok {
        return Err(GiveError::NotNow);
    }
    if delta > 0 {
        // (reported to the next poll as the pouch's adds are: the grant's tag)
        if given > 0 {
            record(Grant { item: name.to_owned(), count: given, reason: Reason::Script, tag });
        }
    }
    Ok(given)
}

/// Whether the pouch's add is under way on this thread (its entry seen, not its return): a listener of
/// items.pouchAdd (a mod's, in place) that gives or takes. The game's add would then run inside itself, and the outer
/// add's tag be the inner one's, so a pouch content is not given or taken there (not now: the next frame can); a song
/// or a dungeon item, which are flags, still is.
fn adding_here() -> bool {
    ADDS.with_borrow(|a| a.depth > 0)
}

/// Gives Hero `count` of the item named (`game_items_give`; the acquire phase, [`ready`]): a pouch content through
/// the event action OneShotAddOrRemovePouchContent with the reason Script (as the Debug tab's Inventory page has
/// always added one), a song by its `IsGet` flag, a dungeon item by its flags. The add is reported to the next poll's
/// sink with `tag` (0 for none).
pub fn give(main: &MainThread, name: &str, count: i32, tag: u32) -> Result<Given, GiveError> {
    give_of(main, songs(), name, count, tag)
}

fn give_of(main: &MainThread, songs: &Songs, name: &str, count: i32, tag: u32) -> Result<Given, GiveError> {
    if !name_ok(name) || !(1..=layout::COUNT_MAX).contains(&count) {
        return Err(GiveError::Refused);
    }
    if let Some(d) = dungeon(name) {
        return dungeon_change(d, name, count, tag).map(Given::Taken);
    }
    if let Some(i) = songs.of(name) {
        let mgr = GameData::current().ok_or(GiveError::NotNow)?;
        let known = mgr.bool(songs.flags[i]).ok_or(GiveError::NotNow)?;
        let mut p = POLL.borrow(main);
        // (known already, or given and not applied yet: nothing more is reported)
        if known || p.song_tag[i] != 0 {
            return Ok(Given::Taken(0));
        }
        // the game's own Bool setter, which queues the live value and the save's copy for its next update (writing
        // the live byte alone would be lost at the next load: the save's copy would not have it). The poll reports it
        // with the tag when it sees the flag set
        mgr.set_bool_queued(&mut OwnThread, songs.flags[i], true).map_err(|_| GiveError::NotNow)?;
        p.song_tag[i] = if tag == 0 { 1 } else { tag };
        return Ok(Given::Taken(1));
    }
    if adding_here() {
        return Err(GiveError::NotNow);
    }
    if !features().give {
        return Err(GiveError::Refused);
    }
    let mut own = OwnThread;
    if own.stack_pointer().is_none() {
        return Err(GiveError::NotNow);
    }
    let before = pouch_count(&mut own, name);
    // (the add the action makes on this thread is reported with the tag)
    ADDS.with_borrow_mut(|a| {
        a.tag = tag;
        a.added = false;
    });
    let status = pouch_change(&mut own, name, count);
    let added = ADDS.with_borrow_mut(|a| {
        a.tag = 0;
        core::mem::take(&mut a.added)
    });
    // status 2: the action finished, whether or not the pouch had room (a full pouch takes nothing, as for the game's
    // own events: only the add that happened is reported); 3: it refused (the name is no pouch content); none: not
    // ready. With the add site on (the service watched) a finish with no add of its tag is a full pouch
    match status {
        None => Err(GiveError::NotNow),
        Some(layout::STATUS_DONE) if added || !WATCHING.load(Ordering::Relaxed) => {
            Ok(Given::Taken(pouch_moved(before, pouch_count(&mut own, name), count)))
        }
        Some(layout::STATUS_DONE) => Ok(Given::Full),
        Some(_) => Err(GiveError::Refused),
    }
}

/// Takes `count` of the item from Hero (`game_items_take`; the acquire phase, [`ready`]): a pouch content through the
/// same action with a negative count (it takes what he has, down to none), a song by clearing its `IsGet` flag
/// (marked, so the poll does not read it as a load). `Ok` with how many were taken: 0 when there was nothing to take.
pub fn take(main: &MainThread, name: &str, count: i32) -> Result<i32, GiveError> {
    take_of(main, songs(), name, count)
}

fn take_of(main: &MainThread, songs: &Songs, name: &str, count: i32) -> Result<i32, GiveError> {
    if !name_ok(name) || !(1..=layout::COUNT_MAX).contains(&count) {
        return Err(GiveError::Refused);
    }
    if let Some(d) = dungeon(name) {
        return dungeon_change(d, name, -count, 0);
    }
    if let Some(i) = songs.of(name) {
        let mgr = GameData::current().ok_or(GiveError::NotNow)?;
        // (he does not know it: nothing to take)
        if !mgr.bool(songs.flags[i]).ok_or(GiveError::NotNow)? {
            return Ok(0);
        }
        // the game's own Bool setter, as a grant's (the save's copy follows); the poll sees the flag go to 0 as this
        let mut p = POLL.borrow(main);
        p.song_taken[i] = true;
        if mgr.set_bool_queued(&mut OwnThread, songs.flags[i], false).is_err() {
            p.song_taken[i] = false;
            return Err(GiveError::NotNow);
        }
        return Ok(1);
    }
    if adding_here() {
        return Err(GiveError::NotNow);
    }
    if !features().give {
        return Err(GiveError::Refused);
    }
    let before = pouch_count(&mut OwnThread, name);
    match pouch_change(&mut OwnThread, name, -count) {
        None => Err(GiveError::NotNow),
        Some(layout::STATUS_DONE) => Ok(pouch_moved(before, pouch_count(&mut OwnThread, name), 0)),
        Some(_) => Err(GiveError::Refused),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::fake as locations;
    use host_sys::call::CallResult;
    use host_sys::fake;

    #[test]
    fn a_continuous_load_request_replays_grants_once() {
        let mut p = PollState::new();
        assert!(!p.began_load(0));
        assert!(p.began_load(1));
        assert!(!p.began_load(3));
        assert!(!p.began_load(4));
        assert!(!p.began_load(4));
        assert!(p.began_load(5));
    }

    #[test]
    fn reasons_map_both_ways() {
        assert_eq!(Reason::of_game(9), Reason::Script);
        assert_eq!(Reason::of_game(99), Reason::Unknown);
        assert_eq!(Reason::Bought.game_value(), Some(5));
        assert_eq!(Reason::Learned.game_value(), None);
        for (g, r) in REASONS {
            assert_eq!(Reason::of_game(g), r);
        }
        assert_eq!(Reason::Unknown.index(), 13, "the schema's order");
    }

    #[test]
    fn item_names_are_actor_names() {
        assert!(name_ok("Item_Bomb"));
        assert!(!name_ok(""));
        assert!(!name_ok("Item Bomb"));
        assert!(!name_ok(&"a".repeat(64)));
        assert!(name_ok(&"a".repeat(63)));
    }

    #[test]
    fn dungeon_items_name_their_flags() {
        let d = dungeon("Item_Dungeon_SmallKey_ForestTemple").expect("a small key");
        assert_eq!(d.kind, DungeonKind::SmallKey);
        assert_eq!(d.flag, flags::hash(b"DungeonInfo.ForestTemple.SmallKeyNum"));
        assert_eq!(d.total, flags::hash(b"DungeonInfo.ForestTemple.SmallKeyTotalNum"));
        assert_eq!(dungeon("Item_Dungeon_Map_X").map(|d| d.flag), Some(flags::hash(b"DungeonInfo.X.IsGetMap")));
        assert!(dungeon("Item_Dungeon_Map_").is_none());
        assert!(dungeon("Item_Dungeon_Map_Bad_Name").is_none());
        assert!(dungeon("Item_Dungeon_Sword_X").is_none());
        assert!(!dungeon_item("Item_Bomb"));
    }

    fn entry(id: u64, value: u8, resets: u8) -> [u8; 16] {
        let mut e = [0u8; 16];
        e[..8].copy_from_slice(&id.to_le_bytes());
        e[12] = value;
        e[15] = resets;
        e
    }

    fn container(entries: &[[u8; 16]]) -> Vec<u8> {
        entries.concat()
    }

    #[test]
    fn a_scan_reports_each_flag_set_and_takes_a_lasting_flag_cleared_as_a_load() {
        let mut s = Scan::new();
        let mut seen = Vec::new();
        let mut note = |c: Check| seen.push((c.id, c.resets, c.map));
        let a = container(&[entry(1, 0, 0), entry(2, 0, 1), entry(3, 1, 0)]);
        assert_eq!(s.pass(0x9000, &a, "M", &mut note), ScanOutcome::First);
        let b = container(&[entry(1, 1, 0), entry(2, 1, 1), entry(3, 1, 0)]);
        assert_eq!(s.pass(0x9000, &b, "M", &mut note), ScanOutcome::Compared);
        let c = container(&[entry(1, 1, 0), entry(2, 0, 1), entry(3, 1, 0)]);
        assert_eq!(s.pass(0x9000, &c, "M", &mut note), ScanOutcome::Compared, "a resettable flag cleared");
        let d = container(&[entry(1, 0, 0), entry(2, 0, 1), entry(3, 1, 0)]);
        assert_eq!(s.pass(0x9000, &d, "M", &mut note), ScanOutcome::Reloaded, "a lasting flag cleared");
        assert_eq!(s.pass(0x9100, &d, "M", &mut note), ScanOutcome::Reloaded, "another container");
        let e = container(&[entry(9, 0, 0), entry(2, 0, 1), entry(3, 1, 0)]);
        assert_eq!(s.pass(0x9100, &e, "M", &mut note), ScanOutcome::Reloaded, "another id in a place");
        assert_eq!(seen, [(1, false, "M".to_owned()), (2, true, "M".to_owned())]);
    }

    #[test]
    fn more_checks_at_once_than_the_player_makes_is_a_load() {
        let mut s = Scan::new();
        let none: Vec<_> = (1..=65).map(|i| entry(i, 0, 0)).collect();
        let all: Vec<_> = (1..=65).map(|i| entry(i, 1, 0)).collect();
        let mut n = 0;
        s.pass(0x9000, &container(&none), "", &mut |_| n += 1);
        assert_eq!(s.pass(0x9000, &container(&all), "", &mut |_| n += 1), ScanOutcome::Reloaded);
        assert_eq!(n, 0);
    }

    #[test]
    fn a_give_or_take_inside_the_pouchs_own_add_is_not_now() {
        // (Q5: a mod's listener of items.pouchAdd calling items.remove or items.give: the game's add would run inside
        // itself and the outer add's tag be lost; it is refused before the game is called)
        let main = MainThread::for_tests();
        let none = Songs { names: Vec::new(), flags: Vec::new() };
        let mut raw = guest::Ctx::zeroed();
        let mut g = GuestCtx::new(&mut raw);
        site_add(&mut g);
        assert_eq!(take_of(&main, &none, "Item_Bomb", 1), Err(GiveError::NotNow));
        assert!(matches!(give_of(&main, &none, "Item_Bomb", 1, 3), Err(GiveError::NotNow)));
        assert_eq!(ADDS.with_borrow(|a| (a.depth, a.tag)), (1, 0), "the add under way untouched");
        site_added(&mut g);
        assert!(!adding_here(), "its return seen: gives and takes go to the game again");
        ADDS.with_borrow_mut(|a| *a = Adds::default());
    }

    #[test]
    fn an_add_is_matched_to_its_return_on_its_thread() {
        let mut raw = guest::Ctx::zeroed();
        let mut g = GuestCtx::new(&mut raw);
        ADDS.with_borrow_mut(|a| a.tag = 7);
        site_add(&mut g);
        site_add(&mut g);
        g.set_x(0, 0);
        site_added(&mut g);
        assert!(!ADDS.with_borrow(|a| a.added), "the inner add did not add");
        g.set_x(0, 1);
        site_added(&mut g);
        assert!(ADDS.with_borrow(|a| a.added), "the outer one did");
        site_added(&mut g);
        assert_eq!(ADDS.with_borrow(|a| a.depth), 0, "a return with no entry seen is left");
        ADDS.with_borrow_mut(|a| *a = Adds::default());
    }

    const STACK: u64 = 0x8b00_0000;

    #[test]
    fn the_pouch_change_builds_its_event_below_the_stack() {
        fake::reset();
        locations::reset();
        fake::map(STACK, 0x2000);
        let (pouch_slot, pouch, state_slot, state, db, info) =
            (STACK + 0x1000, STACK + 0x1100, STACK + 0x1008, STACK + 0x1200, STACK + 0x1010, STACK + 0x1018);
        fake::write_u64(pouch_slot, pouch);
        fake::write_u64(pouch, 1);
        fake::write_u64(state_slot, state);
        fake::write_u64(state, 1);
        fake::write_u64(db, 1);
        fake::write_u64(info, 1);
        locations::set(Location::items_pouch, pouch_slot);
        locations::set(Location::items_pouchState, state_slot);
        locations::set(Location::items_actorDb, db);
        locations::set(Location::items_actorInfo, info);
        locations::set(Location::items_reasonScript, 0x8c00_0000);
        fake::add_function(0x8d00_0000, |_| CallResult::default());
        locations::set(Location::items_addOrRemove, 0x8d00_0000);
        let mut raw = guest::Ctx::zeroed();
        raw.x[31] = STACK + 0xf08;
        let mut g = GuestCtx::new(&mut raw);
        assert_eq!(pouch_change(&mut g, "Item_Bomb", 3), Some(0));
        let event = (STACK + 0xf08 - 0xe0) & !0xf;
        assert_eq!(fake::read(event + 0x80, 10), b"Item_Bomb\0");
        assert_eq!(fake::read(event + 0x20, 8), (event + 0x60).to_le_bytes());
        assert_eq!(fake::read(event + 0x60, 8), (event + 0x80).to_le_bytes());
        assert_eq!(fake::read(event + 0x68, 8), 0x8c00_0000u64.to_le_bytes());
        assert_eq!(fake::read(event + 0x70, 4), 3u32.to_le_bytes());
        assert_eq!(pouch_change(&mut g, "Item_Bomb", 0), None, "nothing to change");
        fake::write_u64(state, 0);
        assert_eq!(pouch_change(&mut g, "Item_Bomb", 3), None, "the pouch's state is not made yet");
    }

    #[test]
    fn a_give_is_checked_before_anything_is_asked() {
        locations::reset();
        let main = MainThread::for_tests();
        let none = Songs::default();
        assert_eq!(give_of(&main, &none, "Item Bomb", 1, 0), Err(GiveError::Refused));
        assert_eq!(give_of(&main, &none, "Item_Bomb", 0, 0), Err(GiveError::Refused));
        assert_eq!(give_of(&main, &none, "Item_Bomb", 1000, 0), Err(GiveError::Refused));
        assert_eq!(give_of(&main, &none, "Item_Bomb", 1, 0), Err(GiveError::Refused), "this build cannot");
        assert_eq!(take_of(&main, &none, "Item_Bomb", 1), Err(GiveError::Refused));
        assert_eq!(held_of(&none, "Item Bomb"), None);
    }

    #[test]
    fn what_a_give_or_take_moved_is_what_changed_not_what_was_asked() {
        assert_eq!(small_keys_moved(0, -999), (0, 0), "nothing to take");
        assert_eq!(small_keys_moved(2, -999), (0, 2));
        assert_eq!(small_keys_moved(layout::SMALL_KEYS_MAX - 1, 5), (layout::SMALL_KEYS_MAX, 1), "the clamp");
        assert_eq!(pouch_moved(Some(0), Some(0), 0), 0, "a take with none held");
        assert_eq!(pouch_moved(Some(7), Some(10), 5), 3, "a pouch with room for 3");
        assert_eq!(pouch_moved(Some(30), Some(0), 0), 30);
        assert_eq!(pouch_moved(None, Some(3), 0), 0, "a take not known counts none");
        assert_eq!(pouch_moved(None, None, 5), 5, "a give reported added counts what it asked");
    }

    #[test]
    fn songs_are_named_by_their_flags() {
        let s = Songs::new(vec!["Item_Melody_A".into(), "Item_Melody_B".into()]);
        assert_eq!(s.of("Item_Melody_B"), Some(1));
        assert_eq!(s.flags[0], flags::hash(b"IsGet.Item_Melody_A"));
        assert_eq!(s.len(), 2);
    }
}
