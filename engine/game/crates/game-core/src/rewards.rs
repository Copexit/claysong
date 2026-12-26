//! What placements, events, shops and bottles give, on the game's side: the mods' rules.rewards, rules.prices and
//! rules.bottles, each a table published whole for an inline data rule of the lifted code (the Modding API spec's 8.2:
//! a data rule, never a script call on a game thread). The site's inline C, while its table is published, calls the
//! host function `longshot-game` exports ([`drop`], [`gift`], [`gift_count`], [`price`], [`bottle`] here). The lifted C
//! reads none of a table's fields: only its pointer, which it hands on.
//!
//! **What a placement gives** (rewards.drop, rewards.dropOther; for randomizers: a chest's item, by the chest's
//! placement id). When the game creates an actor that drops something (a chest, a pot, an enemy), it reads the drop's
//! actor name from the actor's placement (its dynamic parameter `Drop__DropActor`, or `Drop__OverwriteDropActor`) into
//! the drop's record. The two callers of that reader are the sites, just after the call: a reward whose placement id is
//! the dropping actor's writes its item's name in place of the game's. So a reward is the item the drop is, its model
//! and what reaches the pouch; it applies to drops the game sets up after the table is published, which is when the
//! placement's actor is created (its map loaded, or the actor coming back in range). A placement whose id cannot be
//! read (no saved key: a drop the save does not keep) is never matched.
//!
//! **What an event gives** (rewards.gift in OneShotAddOrRemovePouchContent): the item an event action is about to give,
//! by its name, in a map (or any), from a giver's placement (or any), becomes another; rewards.giftCount, later in the
//! same action, gives the gift's count.
//!
//! **What a shop asks** (rules.price, rules.priceOther): after the price reader of a shopkeeper's offers' set-up, the
//! entry's price from the table, by its item, the host's map and the shopkeeper's placement. Whether the price set up
//! is the one shown and the one paid is a run's to confirm.
//!
//! **What a bottle is filled with** (rules.bottle in OneShotPushToEmptyBottle, before the pouch's fill): the content's
//! number from the table. A cow's milk is such a fill. Numbers are the pouch's own, asked of its name lookup for each
//! rule's two names when the table is made.
//!
//! docs/dev/reference/items.md has how each was found.

use core::sync::atomic::{AtomicU32, Ordering};
use std::cell::{Cell, LazyCell};

use game_sites::rules::{self as tables, TableId};

use crate::call::{self, Caller, OwnThread};
use crate::flags::{self, GameData};
use crate::layout::rewards as layout;
use crate::locations::Location;
use crate::mem;

// ---- names held in a fixed buffer, as the C's tables keep them ----

/// A name in a fixed buffer of `N` bytes, NUL-ended: at most `N - 1` bytes (a longer one is cut, as the C's copy
/// was). The tables' entries keep names so, in the C's layout.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FixedName<const N: usize>([u8; N]);

/// An item's name ("Item_Bomb").
pub type ItemName = FixedName<{ layout::ITEM_CAP }>;
/// A map's name.
pub type MapName = FixedName<{ layout::MAP_CAP }>;

impl<const N: usize> FixedName<N> {
    /// The empty name.
    pub const EMPTY: Self = Self([0; N]);

    /// The name `s`, cut to `N - 1` bytes.
    #[must_use]
    pub fn new(s: &str) -> Self {
        let mut b = [0u8; N];
        let n = s.len().min(N.saturating_sub(1));
        b[..n].copy_from_slice(&s.as_bytes()[..n]);
        Self(b)
    }

    /// Its bytes, up to its NUL.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        let n = self.0.iter().position(|&b| b == 0).unwrap_or(N);
        &self.0[..n]
    }

    /// The name as text ("" when it is not UTF-8: the game's names are ASCII).
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.bytes()).unwrap_or("")
    }

    /// Whether it is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        N == 0 || self.0[0] == 0
    }
}

impl<const N: usize> Default for FixedName<N> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<const N: usize> core::fmt::Debug for FixedName<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", String::from_utf8_lossy(self.bytes()))
    }
}

/// The guest's NUL-ended text at `at`, at most `max` bytes, read a byte at a time with bounded reads: what was read
/// before an unreadable byte or the NUL ("" when there is none).
pub(crate) fn guest_text(at: u64, max: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while out.len() < max {
        let Some(a) = at.checked_add(out.len() as u64) else { break };
        match mem::read::<u8>(a, 0) {
            None | Some(0) => break,
            Some(b) => out.push(b),
        }
    }
    out
}

/// Why a table was not published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RewardsError {
    /// The host has no such table (`game/sites/sites.toml` has no `[[table]]` of that name).
    #[error("the host has no rule table {0}")]
    NoTable(&'static str),
    /// Not now: no guest thread to ask the game on, or the pouch is not there yet. Ask again at a later frame.
    #[error("the game cannot be asked yet (no guest thread, or no pouch)")]
    NotNow,
}

impl RewardsError {
    /// A stable number for the error: 1 no table, 2 not now.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            RewardsError::NoTable(_) => 1,
            RewardsError::NotNow => 2,
        }
    }
}

fn table_id(name: &'static str) -> Result<TableId, RewardsError> {
    TableId::by_name(name).ok_or(RewardsError::NoTable(name))
}

/// The placement id of the actor the node's owner is ([[[node + 8] + 8] + 0x1f0]), 0 for none (no owner, or one with
/// no saved key). Bounded reads.
fn owner_placement(node: u64) -> u64 {
    let owner = layout::NODE_CONNECTION
        .read_ptr(node)
        .and_then(|n1| layout::NODE_CONNECTION.read_ptr(n1))
        .and_then(|n2| layout::NODE_OWNER.read(n2));
    owner.and_then(flags::actor_placement_id).unwrap_or(0)
}

// ---- what a placement gives (rewards.drop) ----

/// One reward: the item a placement's drop is instead. The C's `GameReward`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reward {
    /// The placement id.
    pub id: u64,
    /// The item it gives, by its actor's name ("Item_Bomb").
    pub item: ItemName,
}

const _: () = {
    assert!(core::mem::size_of::<Reward>() == 72);
    assert!(core::mem::offset_of!(Reward, item) == 8);
};

/// The rewards' table ("rewards.drop"): sorted by id, one an id (the site's binary search).
#[repr(C)]
#[derive(Debug)]
pub struct RewardTable {
    /// The C's header (count, padding), kept for its layout: the slice has its own count.
    _n: u32,
    _pad: u32,
    rewards: Box<[Reward]>,
}

const _: () = assert!(core::mem::offset_of!(RewardTable, rewards) == 8);

impl RewardTable {
    /// The table of these rewards (at most [`layout::REWARDS_MAX`]): sorted by id, a later reward for the same id
    /// winning, those of id 0 left out; `None` when none is left.
    #[must_use]
    pub fn new(rewards: &[Reward]) -> Option<Self> {
        let mut all: Vec<Reward> = rewards.iter().take(layout::REWARDS_MAX).copied().collect();
        // (a stable sort: among the same id, the order given, so the last is the later rule)
        all.sort_by_key(|r| r.id);
        let mut kept: Vec<Reward> = Vec::with_capacity(all.len());
        for r in all.into_iter().filter(|r| r.id != 0) {
            match kept.last_mut() {
                Some(last) if last.id == r.id => *last = r,
                _ => kept.push(r),
            }
        }
        (!kept.is_empty()).then(|| Self { _n: kept.len() as u32, _pad: 0, rewards: kept.into_boxed_slice() })
    }

    /// Its rewards, by id.
    #[must_use]
    pub fn rewards(&self) -> &[Reward] {
        &self.rewards
    }
}

static GIVEN: AtomicU32 = AtomicU32::new(0);

/// Whether this build has the drop reader the sites are after (`game_rewards_features`).
#[must_use]
pub fn features() -> bool {
    Location::rewards_dropRead.func().is_some()
}

/// Drops rewarded since the start (`game_rewards_given`: the tests', and the log's).
#[must_use]
pub fn given() -> u32 {
    GIVEN.load(Ordering::Relaxed)
}

/// The rewards from now on (none: the sites go back to one load) (`game_rewards_set`). Copied and sorted by id; a
/// later rule for the same id wins. Any thread; the table replaced is freed once no site can still hold it.
pub fn set(rewards: &[Reward]) -> Result<(), RewardsError> {
    let id = table_id("rewards.drop")?;
    tables::publish(id, RewardTable::new(rewards).map(Box::new));
    Ok(())
}

/// (the sites' inline C, just after the drop's name was read, while "rewards.drop" is published: `hos_rewards_drop`)
/// Writes the reward's item in place of the drop's name when the dropping actor's placement has one. `drop` is the
/// drop's record; `info` the reader's second argument. A buffer too small for the name keeps the game's drop: never a
/// cut name.
pub fn drop(table: &RewardTable, drop: u64, info: u64) {
    if table.rewards.is_empty() || info == 0 {
        return;
    }
    let Some(actor) = layout::DROP_INFO_ACTOR.read(info) else { return };
    let Some(id) = flags::actor_placement_id(actor).filter(|&id| id != 0) else { return };
    let Ok(i) = table.rewards.binary_search_by_key(&id, |r| r.id) else { return };
    let name = table.rewards[i].item.bytes();
    if name.is_empty() {
        return;
    }
    let Some(buf) = layout::DROP_NAME.read_ptr(drop) else { return };
    let Some(cap) = layout::DROP_NAME_CAP.read(drop) else { return };
    if cap < 1 || name.len() + 1 > cap as usize {
        return;
    }
    if write_name(buf, name) {
        GIVEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Writes a name and its NUL at `at`, and marks the bytes written.
fn write_name(at: u64, name: &[u8]) -> bool {
    let mut b = Vec::with_capacity(name.len() + 1);
    b.extend_from_slice(name);
    b.push(0);
    mem::write_bytes(at, 0, &b)
}

// ---- what events give (rewards.gift, rewards.giftCount) ----

/// One gift: what an event gives instead of an item. The C's `GameGift`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Gift {
    /// The giver's placement id, 0 any.
    pub giver: u64,
    /// The map (`state().map`'s name), empty any.
    pub map: MapName,
    /// The item the game would give.
    pub gives: ItemName,
    /// What it gives instead.
    pub item: ItemName,
    /// How many, 1 to [`layout::GIFT_COUNT_MAX`]; 0 the event's own.
    pub count: i32,
}

const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(size_of::<Gift>() == 208);
    assert!(offset_of!(Gift, map) == 8);
    assert!(offset_of!(Gift, gives) == 72);
    assert!(offset_of!(Gift, item) == 136);
    assert!(offset_of!(Gift, count) == 200);
};

/// The gifts' table ("rewards.gift"), in the order given: the site looks for the best match.
#[repr(C)]
#[derive(Debug)]
pub struct GiftTable {
    /// The C's header (count, padding), kept for its layout: the slice has its own count.
    _n: u32,
    _pad: u32,
    gifts: Box<[Gift]>,
}

const _: () = assert!(core::mem::offset_of!(GiftTable, gifts) == 8);

impl GiftTable {
    /// The table of these gifts (at most [`layout::GIFTS_MAX`]), `None` when there are none.
    #[must_use]
    pub fn new(gifts: &[Gift]) -> Option<Self> {
        let gifts: Box<[Gift]> = gifts.iter().take(layout::GIFTS_MAX).copied().collect();
        (!gifts.is_empty()).then_some(Self { _n: gifts.len() as u32, _pad: 0, gifts })
    }

    /// Its gifts.
    #[must_use]
    pub fn gifts(&self) -> &[Gift] {
        &self.gifts
    }

    /// The best gift for an item given by name: one with a giver wins over one with a map only, which wins over one
    /// with neither; among equals the later. `giver` and `map` are asked only when a gift names one.
    fn best(&self, name: &[u8], giver: impl FnOnce() -> u64, map: impl FnOnce() -> Vec<u8>) -> Option<&Gift> {
        let giver = LazyCell::new(giver);
        let map = LazyCell::new(map);
        let mut best: Option<(&Gift, u8)> = None;
        for g in self.gifts.iter().filter(|g| g.gives.bytes() == name) {
            if g.giver != 0 && *giver != g.giver {
                continue;
            }
            if !g.map.is_empty() && map.as_slice() != g.map.bytes() {
                continue;
            }
            let rank = (if g.giver != 0 { 2 } else { 0 }) + u8::from(!g.map.is_empty());
            if best.is_none_or(|(_, r)| rank >= r) {
                best = Some((g, rank));
            }
        }
        best.map(|(g, _)| g)
    }
}

static GIFTS_GIVEN: AtomicU32 = AtomicU32::new(0);

thread_local! {
    // (the count of the gift rewards.gift just wrote on this thread, for the action's add that follows: its frame)
    static GIFT_COUNT: Cell<Option<(u64, i32)>> = const { Cell::new(None) };
}

/// The gifts from now on (none: the site costs one load) (`game_gifts_set`). Any thread.
pub fn gifts_set(gifts: &[Gift]) -> Result<(), RewardsError> {
    let id = table_id("rewards.gift")?;
    tables::publish(id, GiftTable::new(gifts).map(Box::new));
    Ok(())
}

/// Gives changed since the start (`game_gifts_given`: the tests', and the log's).
#[must_use]
pub fn gifts_given() -> u32 {
    GIFTS_GIVEN.load(Ordering::Relaxed)
}

/// The map the gifts compare: the game's current map, cut as the C's 64-byte buffer was.
fn current_map() -> Vec<u8> {
    let mut m = GameData::current().and_then(crate::state::map).unwrap_or_default().into_bytes();
    m.truncate(layout::MAP_CAP - 1);
    m
}

/// (rewards.gift's inline C, while "rewards.gift" is published: `hos_rewards_gift`) `frame` is the action's x29,
/// `node` its x19: the item the action is about to give, in the frame's own name buffer, becomes the best gift's.
pub fn gift(table: &GiftTable, frame: u64, node: u64) {
    GIFT_COUNT.set(None);
    if table.gifts.is_empty() || frame < layout::GIFT_NAME_BELOW {
        return;
    }
    let Some(text) = mem::read_ptr(frame - layout::GIFT_NAME_BELOW, 0) else { return };
    let Some(cap) = mem::read::<i32>(frame - layout::GIFT_CAP_BELOW, 0) else { return };
    if !(2..=layout::GIFT_CAP_MAX).contains(&cap) {
        return;
    }
    // (the buffer is the frame's own, just after its capacity: a text anywhere else is not written)
    if text <= frame - layout::GIFT_CAP_BELOW || text.checked_add(cap as u64).is_none_or(|end| end > frame) {
        return;
    }
    let name = guest_text(text, layout::ITEM_CAP - 1);
    if name.is_empty() {
        return;
    }
    let Some(best) = table.best(&name, || owner_placement(node), current_map) else { return };
    let item = best.item.bytes();
    // (a name too long for the buffer: the game's own, never a cut name)
    if item.is_empty() || item.len() + 1 > cap as usize {
        return;
    }
    if !write_name(text, item) {
        return;
    }
    GIFTS_GIVEN.fetch_add(1, Ordering::Relaxed);
    if best.count > 0 {
        GIFT_COUNT.set(Some((frame, best.count)));
    }
}

/// (rewards.giftCount's inline C, while "rewards.gift" is published: `hos_rewards_gift_count`; the table is not
/// read) The count of the gift [`gift`] just wrote for this frame on this thread when it has one, else the game's
/// `count`; read once. A remove (a count below 1) is the game's.
#[must_use]
pub fn gift_count(frame: u64, count: u32) -> u32 {
    match GIFT_COUNT.take() {
        Some((f, c)) if f == frame && count.cast_signed() >= 1 => c as u32,
        _ => count,
    }
}

// ---- what a shop asks (rules.prices) ----

/// One price: what a shop asks for an offer. The C's `GamePrice`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Price {
    /// The item offered, empty any.
    pub item: ItemName,
    /// The map's hash ([`flags::hash`] of `state().map`'s name), 0 any.
    pub map: u32,
    /// 0 to [`layout::PRICE_MAX`] rupees.
    pub price: u32,
    /// The shopkeeper's placement id, 0 any.
    pub giver: u64,
}

const _: () = {
    assert!(core::mem::size_of::<Price>() == 80);
    assert!(core::mem::offset_of!(Price, price) == 68);
    assert!(core::mem::offset_of!(Price, giver) == 72);
};

/// The prices' table ("rules.prices"), in the order given: the site looks for the best match.
#[repr(C)]
#[derive(Debug)]
pub struct PriceTable {
    /// The C's header (count, padding), kept for its layout: the slice has its own count.
    _n: u32,
    _pad: u32,
    prices: Box<[Price]>,
}

const _: () = assert!(core::mem::offset_of!(PriceTable, prices) == 8);

impl PriceTable {
    /// The table of these prices (at most [`layout::PRICES_MAX`], each at most [`layout::PRICE_MAX`]), `None` when
    /// there are none.
    #[must_use]
    pub fn new(prices: &[Price]) -> Option<Self> {
        let prices: Box<[Price]> = prices
            .iter()
            .take(layout::PRICES_MAX)
            .map(|p| Price { price: p.price.min(layout::PRICE_MAX), ..*p })
            .collect();
        (!prices.is_empty()).then_some(Self { _n: prices.len() as u32, _pad: 0, prices })
    }

    /// Its prices.
    #[must_use]
    pub fn prices(&self) -> &[Price] {
        &self.prices
    }
}

static PRICES_GIVEN: AtomicU32 = AtomicU32::new(0);

/// The prices from now on (none: the sites cost one load) (`game_prices_set`). Any thread.
pub fn prices_set(prices: &[Price]) -> Result<(), RewardsError> {
    let id = table_id("rules.prices")?;
    tables::publish(id, PriceTable::new(prices).map(Box::new));
    Ok(())
}

/// Prices changed since the start (`game_prices_given`: the tests', and the log's).
#[must_use]
pub fn prices_given() -> u32 {
    PRICES_GIVEN.load(Ordering::Relaxed)
}

/// Whether this build has the price's reader the sites follow (`game_prices_features`).
#[must_use]
pub fn prices_features() -> bool {
    Location::rules_priceRead.func().is_some()
}

/// The price the table makes of an offer (`game_price_of`): `item` its name (empty: unread), `map` the host's (0
/// unknown), `giver` the owner's placement id (0 none); `None` when none matches. One naming the giver wins over one
/// naming the item, over one naming the map only; among equals the later. Pure.
#[must_use]
pub fn price_of(prices: &[Price], item: &[u8], map: u32, giver: u64) -> Option<u32> {
    let mut best: Option<(u32, u8)> = None;
    for p in prices {
        if (!p.item.is_empty() && (item.is_empty() || p.item.bytes() != item))
            || (p.map != 0 && (map == 0 || p.map != map))
            || (p.giver != 0 && (giver == 0 || p.giver != giver))
        {
            continue;
        }
        let rank = (if p.giver != 0 { 4 } else { 0 }) + (if p.item.is_empty() { 0 } else { 2 }) + u8::from(p.map != 0);
        if best.is_none_or(|(_, r)| rank >= r) {
            best = Some((p.price, rank));
        }
    }
    best.map(|(p, _)| p)
}

/// A name of letters, digits and `_` from `buf`, ended within it and not empty.
fn item_text(buf: &[u8]) -> Option<Vec<u8>> {
    let len = buf.iter().position(|&b| b == 0)?;
    let name = &buf[..len];
    (!name.is_empty() && name.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_')).then(|| name.to_vec())
}

/// An offer's item, the name at the entry's +0: a pointer to its text, else the text itself; empty when unread.
fn entry_item(entry: u64) -> Vec<u8> {
    let mut buf = [0u8; layout::ITEM_CAP];
    if let Some(text) = mem::read_ptr(entry, 0)
        && mem::read_bytes(text, 0, &mut buf)
        && let Some(name) = item_text(&buf)
    {
        return name;
    }
    if mem::read_bytes(entry, 0, &mut buf) { item_text(&buf).unwrap_or_default() } else { Vec::new() }
}

/// (rules.price's and rules.priceOther's inline C, while "rules.prices" is published: `hos_rules_price`) The price to
/// keep: `node` the walk's node (x21), `shop` the Shop component (x22), `at` the entry's offset in the walk, `price`
/// the game's.
#[must_use]
pub fn price(table: &PriceTable, node: u64, shop: u64, at: u64, price: u32) -> u32 {
    if table.prices.is_empty() || shop == 0 || !at.is_multiple_of(layout::SHOP_ENTRY_SIZE) {
        return price;
    }
    // (not an entry of this shop's: the game's)
    let Some(count) = layout::SHOP_COUNT.read(shop) else { return price };
    if count > layout::SHOP_ENTRIES_MAX || at / layout::SHOP_ENTRY_SIZE >= u64::from(count) {
        return price;
    }
    let Some(entries) = layout::SHOP_ENTRIES.read_ptr(shop) else { return price };
    let item = entries.checked_add(at).map(entry_item).unwrap_or_default();
    // (the shopkeeper's placement id: only for a rule naming one)
    let giver = if table.prices.iter().any(|p| p.giver != 0) { owner_placement(node) } else { 0 };
    let Some(q) = price_of(&table.prices, &item, crate::rules::map(), giver) else { return price };
    PRICES_GIVEN.fetch_add(1, Ordering::Relaxed);
    q
}

// ---- what a bottle is filled with (rules.bottles) ----

/// One fill rule, by names. The C's `GameBottle`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bottle {
    /// The content the game would fill a bottle with.
    pub gives: ItemName,
    /// The content it fills it with instead.
    pub item: ItemName,
}

const _: () = assert!(core::mem::size_of::<Bottle>() == 128);

/// One fill, by the contents' numbers.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fill {
    /// The content the game would fill with.
    pub from: u32,
    /// The content it fills with instead.
    pub to: u32,
}

/// The bottles' table ("rules.bottles"): one fill a content, the later rule's.
#[repr(C)]
#[derive(Debug)]
pub struct BottleTable {
    /// The C's header (count, padding), kept for its layout: the slice has its own count.
    _n: u32,
    _pad: u32,
    fills: Box<[Fill]>,
}

const _: () = assert!(core::mem::offset_of!(BottleTable, fills) == 8);

impl BottleTable {
    /// The table of these fills (a later fill of the same content wins), `None` when there are none.
    #[must_use]
    pub fn new(fills: &[Fill]) -> Option<Self> {
        let mut kept: Vec<Fill> = Vec::new();
        for f in fills {
            match kept.iter_mut().find(|k| k.from == f.from) {
                Some(k) => k.to = f.to,
                None => kept.push(*f),
            }
        }
        (!kept.is_empty()).then(|| Self { _n: kept.len() as u32, _pad: 0, fills: kept.into_boxed_slice() })
    }

    /// Its fills.
    #[must_use]
    pub fn fills(&self) -> &[Fill] {
        &self.fills
    }
}

/// Whether this build has the action and the pouch's lookup (`game_bottles_features`).
#[must_use]
pub fn bottles_features() -> bool {
    Location::rules_bottlePush.func().is_some() && Location::rules_bottleContent.func().is_some()
}

/// A content's number by its name (`game_bottle_content`): the pouch's lookup, called on `caller`'s guest thread
/// with the name record below its stack. `None` when the pouch is not there yet, the name is not one, or the call
/// could not be made.
pub fn bottle_content(caller: &mut impl Caller, name: &str) -> Option<u32> {
    if name.is_empty() || name.len() >= layout::ITEM_CAP || Location::rules_bottleContent.func().is_none() {
        return None;
    }
    let pouch = mem::read_ptr(Location::items_pouch.addr(), 0)?;
    // (the name record below the caller's stack: its first word the text's address, then its capacity; the text after)
    let frame = caller.stack_pointer()?.checked_sub(layout::NAME_RECORD_FRAME)? & !0xf;
    let mut rec = [0u8; layout::NAME_RECORD_FRAME as usize];
    let text = frame + layout::NAME_RECORD_TEXT;
    rec[..8].copy_from_slice(&text.to_le_bytes());
    let cap = layout::NAME_RECORD_CAP as usize;
    rec[cap..cap + 4].copy_from_slice(&(layout::ITEM_CAP as i32).to_le_bytes());
    let t = layout::NAME_RECORD_TEXT as usize;
    rec[t..t + name.len()].copy_from_slice(name.as_bytes());
    if !mem::write_bytes(frame, 0, &rec) {
        return None;
    }
    let r = call::rewards::bottle_content(caller, frame, pouch).ok()?;
    u32::try_from(r).ok()
}

/// The fills from now on (none: the site costs one load) (`game_bottles_set`), each name resolved to its number on
/// the calling guest thread (a later rule for the same content wins; one whose names do not resolve is left out, and
/// said in the log). [`RewardsError::NotNow`] when there is no guest thread or no pouch yet: ask again next frame.
pub fn bottles_set(bottles: &[Bottle]) -> Result<(), RewardsError> {
    let id = table_id("rules.bottles")?;
    if bottles.is_empty() {
        tables::publish::<BottleTable>(id, None);
        return Ok(());
    }
    let mut own = OwnThread;
    if own.stack_pointer().is_none() || mem::read_ptr(Location::items_pouch.addr(), 0).is_none() {
        return Err(RewardsError::NotNow);
    }
    let mut fills = Vec::new();
    for b in bottles.iter().take(layout::BOTTLES_MAX) {
        match (bottle_content(&mut own, b.gives.as_str()), bottle_content(&mut own, b.item.as_str())) {
            (Some(from), Some(to)) => fills.push(Fill { from, to }),
            _ => host_sys::log::info(&format!(
                "rules: a bottle's {} or {} is no content the pouch knows: left out",
                b.gives.as_str(),
                b.item.as_str()
            )),
        }
    }
    tables::publish(id, BottleTable::new(&fills).map(Box::new));
    Ok(())
}

/// (rules.bottle's inline C, while "rules.bottles" is published: `hos_rules_bottle`) The content to fill with: the
/// table's for `content`, else `content`.
#[must_use]
pub fn bottle(table: &BottleTable, content: u32) -> u32 {
    table.fills.iter().find(|f| f.from == content).map_or(content, |f| f.to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    #[test]
    fn a_fixed_name_is_cut_and_ended() {
        let n = FixedName::<4>::new("abcdef");
        assert_eq!(n.bytes(), b"abc");
        assert_eq!(n.as_str(), "abc");
        assert!(FixedName::<4>::new("").is_empty());
        assert_eq!(ItemName::new("Item_Bomb").as_str(), "Item_Bomb");
    }

    #[test]
    fn rewards_are_sorted_by_id_and_the_later_wins() {
        let r = |id, item| Reward { id, item: ItemName::new(item) };
        let t = RewardTable::new(&[r(5, "A"), r(2, "B"), r(5, "C"), r(0, "D")]).expect("two ids");
        let ids: Vec<_> = t.rewards().iter().map(|r| (r.id, r.item.as_str())).collect();
        assert_eq!(ids, [(2, "B"), (5, "C")]);
        assert!(RewardTable::new(&[r(0, "A")]).is_none(), "only id 0: nothing");
    }

    #[test]
    fn the_best_gift_names_the_giver_then_the_map() {
        let g = |giver, map: &str, item: &str| Gift {
            giver,
            map: MapName::new(map),
            gives: ItemName::new("Item_A"),
            item: ItemName::new(item),
            count: 0,
        };
        let t =
            GiftTable::new(&[g(0, "", "any"), g(0, "M", "map"), g(7, "", "giver"), g(0, "", "any2")]).expect("gifts");
        let pick = |giver: u64, map: &str| t.best(b"Item_A", || giver, || map.as_bytes().to_vec()).map(|g| g.item);
        assert_eq!(pick(7, "M").map(|i| i.as_str().to_owned()), Some("giver".into()));
        assert_eq!(pick(0, "M").map(|i| i.as_str().to_owned()), Some("map".into()));
        assert_eq!(pick(0, "X").map(|i| i.as_str().to_owned()), Some("any2".into()), "among equals the later");
        assert!(t.best(b"Item_B", || 0, Vec::new).is_none());
    }

    #[test]
    fn a_price_naming_the_giver_wins() {
        let p = |item: &str, map, price, giver| Price { item: ItemName::new(item), map, price, giver };
        let prices = [p("", 0, 1, 0), p("Item_A", 0, 2, 0), p("", 9, 3, 0), p("", 0, 4, 5)];
        assert_eq!(price_of(&prices, b"Item_A", 9, 5), Some(4));
        assert_eq!(price_of(&prices, b"Item_A", 9, 0), Some(2));
        assert_eq!(price_of(&prices, b"Item_B", 9, 0), Some(3));
        assert_eq!(price_of(&prices, b"", 0, 0), Some(1));
        assert_eq!(price_of(&prices[1..2], b"", 0, 0), None, "an item rule with the item unread");
        let t = PriceTable::new(&[p("", 0, 5000, 0)]).expect("a price");
        assert_eq!(t.prices()[0].price, layout::PRICE_MAX);
    }

    #[test]
    fn a_later_fill_of_the_same_content_wins() {
        let t = BottleTable::new(&[Fill { from: 1, to: 2 }, Fill { from: 3, to: 4 }, Fill { from: 1, to: 5 }])
            .expect("fills");
        assert_eq!(bottle(&t, 1), 5);
        assert_eq!(bottle(&t, 3), 4);
        assert_eq!(bottle(&t, 9), 9);
    }

    const BASE: u64 = 0x8900_0000;

    #[test]
    fn a_gift_writes_only_into_the_frames_own_buffer() {
        fake::reset();
        crate::locations::fake::reset();
        fake::map(BASE, 0x1000);
        let frame = BASE + 0x800;
        let text = frame - 0x80;
        fake::write_u64(frame - layout::GIFT_NAME_BELOW, text);
        fake::write_u32(frame - layout::GIFT_CAP_BELOW, 32);
        fake::write(text, b"Item_A\0");
        let t = GiftTable::new(&[Gift {
            gives: ItemName::new("Item_A"),
            item: ItemName::new("Item_B"),
            count: 3,
            ..Gift::default()
        }])
        .expect("a gift");
        gift(&t, frame, 0);
        assert_eq!(fake::read(text, 7), b"Item_B\0");
        assert_eq!(gift_count(frame, 1), 3);
        assert_eq!(gift_count(frame, 1), 1, "read once");
        // (a buffer outside the frame is not written)
        fake::write(text, b"Item_A\0");
        fake::write_u64(frame - layout::GIFT_NAME_BELOW, BASE);
        fake::write(BASE, b"Item_A\0");
        gift(&t, frame, 0);
        assert_eq!(fake::read(BASE, 7), b"Item_A\0");
    }

    #[test]
    fn a_price_is_ruled_only_for_an_entry_of_the_shop() {
        fake::reset();
        crate::locations::fake::reset();
        fake::map(BASE, 0x1000);
        let (shop, entries) = (BASE, BASE + 0x100);
        fake::write_u32(shop + layout::SHOP_COUNT.offset(), 2);
        fake::write_u64(shop + layout::SHOP_ENTRIES.offset(), entries);
        fake::write(entries + layout::SHOP_ENTRY_SIZE, b"Item_A\0");
        let t =
            PriceTable::new(&[Price { item: ItemName::new("Item_A"), price: 7, ..Price::default() }]).expect("a price");
        assert_eq!(price(&t, 0, shop, layout::SHOP_ENTRY_SIZE, 50), 7, "the entry's text inline");
        assert_eq!(price(&t, 0, shop, 0, 50), 50, "another item");
        assert_eq!(price(&t, 0, shop, 2 * layout::SHOP_ENTRY_SIZE, 50), 50, "past the count");
        assert_eq!(price(&t, 0, shop, 3, 50), 50, "not an entry's offset");
    }
}
