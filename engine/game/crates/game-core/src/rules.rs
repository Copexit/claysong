//! The mods' rules on the game's side: damage, actor life at spawn, and the scale rules (heals, falls, rupees).
//!
//! Each kind of rule is a table published whole for an inline data rule of the lifted code (the Modding API spec's
//! 8.2: a data rule, never a script call on a game thread). The script API's `claysong/rules` builds the tables from
//! the running mods' rules and sets them here at the acquire phase; the site's inline C, while a table is published,
//! calls the host function `longshot-game` exports for it (`hos_rules_life`, `hos_rules_spawn_max`, ...), which casts
//! the table back and calls [`life`], [`spawn_max`], [`spawn_life`] or [`scale`] here. The lifted C itself only tests
//! the table's pointer and hands it on: it reads none of its fields.
//!
//! **Damage** (the site rules.lifeHit, before the damage's compare-and-swap of an actor's life). A write that lowers a
//! life while "rules.life" is published reaches [`life`] with the actor's life component, the life loaded, the life the
//! game is about to write and the hit. How the rules combine, for one hit (the mods' doc, rules.md, says the same):
//!
//! 1. the rules that apply: those of the hit's side (damage taken: Hero's life is lowered; damage dealt: any other
//!    actor's), whose `where` all hold (the hit actor's type, the source's kind and type and owner, the hit's size
//!    before any rule);
//! 2. the hit multiplied by every `scale`, in the table's order (the mods' load order, then the order each mod added
//!    them), then rounded to the nearest quarter heart (halves away from zero);
//! 3. every `add` added;
//! 4. clamped: at least the largest `min`, at most the smallest `max` (the smallest max wins when they cross), and
//!    never below 0 (a rule never heals);
//! 5. the life written is the life loaded minus that hit, at least 0 and at most the actor's maximum.
//!
//! A write that does not lower the life (a heal, the same life) and a hit of 0 (the game lowering a life above its
//! maximum) are never changed. The Damage taken system mod, at the same write after the rule, scales the hit the rules
//! made, not the game's: [`hit`] gives it that hit.
//!
//! **Actor life at spawn** (rules.actorLife: the sites rules.lifeInitMax and rules.lifeInit, in the function that sets
//! a life component's maximum and life from the actor's data, at its creation and its reset). "rules.spawn" holds the
//! rules of [`Side::Spawn`]; [`spawn_max`] rules the maximum, [`spawn_life`] holds the life that follows to it. Hero's
//! component is synced with his save and never reaches either store; he is left out besides.
//!
//! **Scale rules** (rules.heals, rules.falls, rules.rupees): an amount the game works out, multiplied by every matching
//! rule's scale and rounded to the nearest whole one (halves up), at least 0; 0 and a negative amount (a remove) are
//! the game's.
//!
//! **The damage watch** (`actors.damaged`): while on, "rules.life" is published even with no rule, so each lowering
//! write reaches [`life`], which notes the hit after the rules in a ring (on the game's thread: no lock, no call);
//! [`damage_take`] hands the notes over at the acquire phase.
//!
//! What the damage path is, and how sure each part is: docs/dev/reference/actors.md.

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering, fence};
use std::cell::Cell;
use std::sync::{Mutex, PoisonError};

use game_sites::rules::{self as tables, TableId};
use game_sites::{MainCell, MainThread};

use crate::flags;
use crate::layout::rules as layout;
use crate::locations::Location;
use crate::mem::{self, Field};

// ---- the rules' types (the tables' entries) ----

/// Which writes a life rule is for.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Side {
    /// Damage taken: Hero's life is lowered.
    #[default]
    Taken = 0,
    /// Damage dealt: any other actor's life is lowered.
    Dealt = 1,
    /// An actor's maximum life as the game sets it up (rules.actorLife).
    Spawn = 2,
}

/// Who a hit came from, as the life component says (its "from Hero" bit).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SourceKind {
    /// Hero dealt it.
    #[default]
    Player = 0,
    /// Anything else dealt it.
    Other = 1,
}

impl SourceKind {
    /// Its number in the C's `GAME_RULE_FROM_*`, and the damage notes': -1 for unknown.
    #[must_use]
    pub fn code(kind: Option<Self>) -> i32 {
        kind.map_or(-1, |k| k as i32)
    }

    /// The kind of that number, `None` for anything but 0 and 1.
    #[must_use]
    pub fn from_code(code: i32) -> Option<Self> {
        match code {
            0 => Some(SourceKind::Player),
            1 => Some(SourceKind::Other),
            _ => None,
        }
    }
}

/// One life rule, as a mod set it: each part present or not (`has_*`). The C's `GameLifeRule`, field for field.
///
/// Amounts are quarter hearts. A hash is [`flags::hash`] of a name (an actor type's, a map's); a rule naming a part
/// that is unknown at the hit (a hash of 0) never applies.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LifeRule {
    /// Which writes it is for.
    pub side: Side,
    /// Whether [`scale`](Self::scale) is set.
    pub has_scale: bool,
    /// Whether [`add`](Self::add) is set.
    pub has_add: bool,
    /// Whether [`min`](Self::min) is set.
    pub has_min: bool,
    /// Whether [`max`](Self::max) is set.
    pub has_max: bool,
    /// Whether the rule names the hit actor's type ([`target_hash`](Self::target_hash)).
    pub has_target: bool,
    /// Whether the rule names who dealt the hit ([`source_kind`](Self::source_kind)).
    pub has_source_kind: bool,
    /// Whether [`damage_min`](Self::damage_min) is set.
    pub has_damage_min: bool,
    /// Whether [`damage_max`](Self::damage_max) is set.
    pub has_damage_max: bool,
    /// Who dealt the hit.
    pub source_kind: SourceKind,
    /// A last rule (`last`): applied to the hit the other rules made, after them (Damage taken's scale).
    pub last: bool,
    /// The hit multiplied by this: finite, 0 or more.
    pub scale: f64,
    /// Added to the hit.
    pub add: i32,
    /// The hit is at least this.
    pub min: i32,
    /// The hit is at most this.
    pub max: i32,
    /// The hit actor's type name, by hash.
    pub target_hash: u32,
    /// The hit before any rule is at least this ...
    pub damage_min: i32,
    /// ... and at most this (both included).
    pub damage_max: i32,
    /// Whether the rule names the hit's source's type ([`source_type_hash`](Self::source_type_hash)).
    pub has_source_type: bool,
    /// Whether the rule names the source's owner's type ([`source_owner_hash`](Self::source_owner_hash)).
    pub has_source_owner: bool,
    /// The source's type ([`HitSource::source_type`]), by hash.
    pub source_type_hash: u32,
    /// The source's owner's type ([`HitSource::owner_type`]), by hash.
    pub source_owner_hash: u32,
    /// [`Side::Spawn`] only: whether the rule names the map ([`map_hash`](Self::map_hash)).
    pub has_map: bool,
    /// [`Side::Spawn`] only: whether the rule names the actor's placement ([`placement`](Self::placement)).
    pub has_placement: bool,
    /// The map's name, by hash: the host's map ([`map_set`]).
    pub map_hash: u32,
    /// The actor's placement id ([`flags::actor_placement_id`]), not 0.
    pub placement: u64,
}

// (the C's layout, as tests/game_rules_test.c and the API's rules built it)
const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(size_of::<LifeRule>() == 80);
    assert!(offset_of!(LifeRule, source_kind) == 9);
    assert!(offset_of!(LifeRule, last) == 10);
    assert!(offset_of!(LifeRule, scale) == 16);
    assert!(offset_of!(LifeRule, add) == 24);
    assert!(offset_of!(LifeRule, target_hash) == 36);
    assert!(offset_of!(LifeRule, damage_max) == 44);
    assert!(offset_of!(LifeRule, has_source_type) == 48);
    assert!(offset_of!(LifeRule, source_type_hash) == 52);
    assert!(offset_of!(LifeRule, source_owner_hash) == 56);
    assert!(offset_of!(LifeRule, has_map) == 60);
    assert!(offset_of!(LifeRule, map_hash) == 64);
    assert!(offset_of!(LifeRule, placement) == 72);
};

/// Who dealt a hit, read at the damage's write: the actor that hit (the life component's last attacker: a projectile,
/// or the attacker for a blow) and its owner (the projectile's creator: its Shootable component's hero, else its own
/// creator connection; the source itself when it has neither). Addresses with their serials (so a list names the actor only
/// while it is the same one), and their types' hashes; 0 each where unread. The C's `GameHitSource`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct HitSource {
    /// The actor that hit.
    pub source: u64,
    /// Its owner.
    pub owner: u64,
    /// The source's serial ([`layout::ACTOR_SERIAL`]).
    pub source_serial: u32,
    /// The owner's serial.
    pub owner_serial: u32,
    /// The source's type, by hash.
    pub source_type: u32,
    /// The owner's type, by hash.
    pub owner_type: u32,
}

const _: () = assert!(core::mem::size_of::<HitSource>() == 32);

/// One hit, as the rules see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Hit {
    /// The hit actor is Hero (the rules of [`Side::Taken`] apply; else [`Side::Dealt`]'s).
    pub player: bool,
    /// The hit actor's type, by hash; 0 unknown (a rule naming a target never applies then).
    pub target_type: u32,
    /// Who dealt it, `None` unknown (a rule naming a source kind never applies then).
    pub from: Option<SourceKind>,
    /// Who dealt it, read (a type of 0: unknown, and a rule naming that part never applies).
    pub source: HitSource,
    /// The hit, before any rule.
    pub hit: u32,
}

/// One scale rule. The C's `GameScaleRule`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScaleRule {
    /// The amount multiplied by this: finite, 0 or more.
    pub scale: f64,
    /// Whether the rule names a key ([`key`](Self::key); rules.rupees' `where.reason`).
    pub has_key: bool,
    /// The game's reason number the amount must come with.
    pub key: u32,
}

const _: () = {
    assert!(core::mem::size_of::<ScaleRule>() == 16);
    assert!(core::mem::offset_of!(ScaleRule, key) == 12);
};

/// What a scale rule multiplies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScaleKind {
    /// A pickup's heal (its unit amount times the count), before it is stored for the heal (rules.heal).
    Heal,
    /// A fall's damage just loaded, before it is stored in the damage it deals (rules.fall).
    Fall,
    /// The rupees the pouch's add is about to add to the wallet, keyed by its reason (rules.rupees).
    Rupees,
}

impl ScaleKind {
    /// Every kind, in the C's `GAME_SCALE_*` order.
    pub const ALL: [ScaleKind; 3] = [ScaleKind::Heal, ScaleKind::Fall, ScaleKind::Rupees];

    /// The table its site reads.
    #[must_use]
    pub const fn table_name(self) -> &'static str {
        match self {
            ScaleKind::Heal => "rules.heals",
            ScaleKind::Fall => "rules.falls",
            ScaleKind::Rupees => "rules.rupees",
        }
    }

    /// The function its site is in (build e0f3ccfa; the rupees' is the pouch's add).
    #[must_use]
    pub const fn location(self) -> Location {
        match self {
            ScaleKind::Heal => Location::rules_healPickup,
            ScaleKind::Fall => Location::rules_fallDamage,
            ScaleKind::Rupees => Location::items_pouchAdd,
        }
    }

    /// Whether this build has its site's function.
    #[must_use]
    pub fn in_build(self) -> bool {
        self.location().func().is_some()
    }
}

/// Why a rule table was not published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RulesError {
    /// The host has no such table (`game/sites/sites.toml` has no `[[table]]` of that name).
    #[error("the host has no rule table {0}")]
    NoTable(&'static str),
}

impl RulesError {
    /// A stable number for the error: 1 no table.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            RulesError::NoTable(_) => 1,
        }
    }
}

// ---- the published tables ----
//
// The lifted C reads only the table's pointer (null: off) and hands it to the host function; each table here keeps
// the C's header, field for field, as its first fields (asserted), and its rules behind the header in one boxed slice
// (the C's flexible array cannot be had without unsafe: a `#[repr(C)]` header and a run-time count in one allocation).
// No C reads past the header; the host functions are Rust, over these types.

/// The damage rules' table ("rules.life"): the rules of [`Side::Taken`] and [`Side::Dealt`], and the watch's flag.
#[repr(C)]
#[derive(Debug)]
pub struct LifeTable {
    /// The C's header: the rules' count, kept for its layout (the slice has its own).
    _n: u32,
    /// How many rules of each side, so a hit of the other side looks no further.
    taken: u32,
    dealt: u32,
    /// The damage watch is on: every lowering write is noted.
    record: u32,
    /// The rules naming a source: only then (or while recording) is the hit's source read.
    sourced: u32,
    rules: Box<[LifeRule]>,
}

const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(LifeTable, _n) == 0);
    assert!(offset_of!(LifeTable, taken) == 4);
    assert!(offset_of!(LifeTable, dealt) == 8);
    assert!(offset_of!(LifeTable, record) == 12);
    assert!(offset_of!(LifeTable, sourced) == 16);
    assert!(offset_of!(LifeTable, rules) == 24);
};

impl LifeTable {
    /// The table of these rules' damage rules (the spawn rules are left out) and the watch's flag; `None` when it
    /// would have no rule and no watch (nothing to publish).
    #[must_use]
    pub fn new(rules: &[LifeRule], record: bool) -> Option<Self> {
        let rules: Box<[LifeRule]> = rules.iter().filter(|r| r.side != Side::Spawn).copied().collect();
        if rules.is_empty() && !record {
            return None;
        }
        let count = |f: &dyn Fn(&LifeRule) -> bool| rules.iter().filter(|r| f(r)).count() as u32;
        Some(Self {
            _n: rules.len() as u32,
            taken: count(&|r| r.side == Side::Taken),
            dealt: count(&|r| r.side == Side::Dealt),
            record: u32::from(record),
            sourced: count(&|r| r.has_source_type || r.has_source_owner),
            rules,
        })
    }

    /// Its rules, in the order they apply.
    #[must_use]
    pub fn rules(&self) -> &[LifeRule] {
        &self.rules
    }

    /// Whether the damage watch is on.
    #[must_use]
    pub fn records(&self) -> bool {
        self.record != 0
    }
}

/// The spawn rules' table ("rules.spawn"): the rules of [`Side::Spawn`].
#[repr(C)]
#[derive(Debug)]
pub struct SpawnTable {
    /// The C's header: the rules' count, kept for its layout (the slice has its own).
    _n: u32,
    /// The rules naming a placement: only then is the actor's placement id read.
    placed: u32,
    rules: Box<[LifeRule]>,
}

const _: () = {
    assert!(core::mem::offset_of!(SpawnTable, placed) == 4);
    assert!(core::mem::offset_of!(SpawnTable, rules) == 8);
};

impl SpawnTable {
    /// The table of these rules' spawn rules, `None` when there are none.
    #[must_use]
    pub fn new(rules: &[LifeRule]) -> Option<Self> {
        let rules: Box<[LifeRule]> = rules.iter().filter(|r| r.side == Side::Spawn).copied().collect();
        if rules.is_empty() {
            return None;
        }
        let placed = rules.iter().filter(|r| r.has_placement).count() as u32;
        Some(Self { _n: rules.len() as u32, placed, rules })
    }

    /// Its rules.
    #[must_use]
    pub fn rules(&self) -> &[LifeRule] {
        &self.rules
    }
}

/// A scale rules' table ("rules.heals", "rules.falls", "rules.rupees").
#[repr(C)]
#[derive(Debug)]
pub struct ScaleTable {
    /// The C's header (count, padding), kept for its layout: the slice has its own count.
    _n: u32,
    _pad: u32,
    rules: Box<[ScaleRule]>,
}

const _: () = assert!(core::mem::offset_of!(ScaleTable, rules) == 8);

impl ScaleTable {
    /// The table of these rules (at most [`layout::SCALE_RULES_MAX`]), `None` when there are none.
    #[must_use]
    pub fn new(rules: &[ScaleRule]) -> Option<Self> {
        let rules: Box<[ScaleRule]> = rules.iter().take(layout::SCALE_RULES_MAX).copied().collect();
        (!rules.is_empty()).then_some(Self { _n: rules.len() as u32, _pad: 0, rules })
    }

    /// Its rules.
    #[must_use]
    pub fn rules(&self) -> &[ScaleRule] {
        &self.rules
    }
}

// ---- what this build provides ----

/// What this build provides for the life rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Features {
    /// The damage path the rules' sites are at (the life component's apply).
    pub damage: bool,
    /// The life's set-up the spawn rules' sites are at.
    pub spawn: bool,
}

/// What this build provides for the life rules (`game_rules_features`).
#[must_use]
pub fn features() -> Features {
    Features { damage: Location::rules_lifeApply.func().is_some(), spawn: Location::rules_lifeInit.func().is_some() }
}

/// What this build provides for the scale rules, by kind (`game_rules_scale_features`).
#[must_use]
pub fn scale_features() -> Vec<ScaleKind> {
    ScaleKind::ALL.into_iter().filter(|k| k.in_build()).collect()
}

// ---- the arithmetic, pure ----

/// A ruled amount made whole: `x` (held to 0 .. [`layout::RULED_MAX`]) rounded to the nearest, halves up, plus `add`,
/// then at least `lo` and at most `hi` (after the min: the smallest max wins when the two cross).
fn whole(mut x: f64, add: i64, lo: Option<i64>, hi: Option<i64>) -> i64 {
    // (scales are finite and 0 or more, so x is too; held before it is a whole number all the same)
    if x.is_nan() || x < 0.0 {
        x = 0.0;
    }
    let mut q = (x.min(layout::RULED_MAX) + 0.5).floor() as i64 + add;
    if let Some(lo) = lo {
        q = q.max(lo);
    }
    if let Some(hi) = hi {
        q = q.min(hi);
    }
    q
}

/// Whether a rule's hash matches what was read (0: unknown, which matches nothing).
fn named(want: u32, have: u32) -> bool {
    have != 0 && have == want
}

/// What the matching rules add up to: the product of the scales, the sum of the adds, the largest min, the smallest
/// max; `None` when none matches.
#[derive(Default)]
struct Sum {
    any: bool,
    x: f64,
    add: i64,
    lo: Option<i64>,
    hi: Option<i64>,
}

impl Sum {
    fn take(&mut self, r: &LifeRule) {
        self.any = true;
        if r.has_scale {
            self.x *= r.scale;
        }
        if r.has_add {
            self.add += i64::from(r.add);
        }
        if r.has_min && self.lo.is_none_or(|lo| i64::from(r.min) > lo) {
            self.lo = Some(i64::from(r.min));
        }
        if r.has_max && self.hi.is_none_or(|hi| i64::from(r.max) < hi) {
            self.hi = Some(i64::from(r.max));
        }
    }

    fn whole(&self) -> Option<i64> {
        self.any.then(|| whole(self.x, self.add, self.lo, self.hi))
    }
}

/// Whether rule `r` applies to the hit `h` (its side, its `where`; the hit's size before any rule).
fn applies(r: &LifeRule, h: &Hit) -> bool {
    let side = if h.player { Side::Taken } else { Side::Dealt };
    let hit = i64::from(h.hit);
    r.side == side
        && !(r.has_target && !named(r.target_hash, h.target_type))
        && !(r.has_source_kind && h.from != Some(r.source_kind))
        && !(r.has_source_type && !named(r.source_type_hash, h.source.source_type))
        && !(r.has_source_owner && !named(r.source_owner_hash, h.source.owner_type))
        && !(r.has_damage_min && hit < i64::from(r.damage_min))
        && !(r.has_damage_max && hit > i64::from(r.damage_max))
}

/// Steps 1 to 4 for one hit: the hit the rules make of it (0 or more, in quarter hearts), `None` when no rule
/// applies (or the hit is 0) (`game_rules_hit`). The last rules (`last`) then take the hit the others made (the
/// game's when none applied) through the same steps: Damage taken's scale after the mods' rules.
#[must_use]
pub fn apply_hit(rules: &[LifeRule], h: &Hit) -> Option<i64> {
    if h.hit == 0 || rules.is_empty() {
        return None;
    }
    let mut sum = Sum { x: f64::from(h.hit), ..Sum::default() };
    for r in rules.iter().filter(|r| !r.last && applies(r, h)) {
        sum.take(r);
    }
    // (a rule never heals)
    let first = sum.whole().map(|q| q.max(0));
    apply_last(rules, h, first.unwrap_or_else(|| i64::from(h.hit))).or(first)
}

/// The last rules (`last`) that apply to `h`, over `hit` (the hit the other rules made): the hit they make of it, 0
/// or more, `None` when none applies (or `hit` is 0: a rule never makes a hit of nothing).
#[must_use]
pub fn apply_last(rules: &[LifeRule], h: &Hit, hit: i64) -> Option<i64> {
    if hit <= 0 {
        return None;
    }
    #[allow(clippy::cast_precision_loss, reason = "a hit in quarter hearts, held to RULED_MAX by whole()")]
    let mut sum = Sum { x: hit as f64, ..Sum::default() };
    for r in rules.iter().filter(|r| r.last && applies(r, h)) {
        sum.take(r);
    }
    sum.whole().map(|q| q.max(0))
}

/// All five steps: the life to write for a write of `next` over `old` (`game_rules_life_apply`). `cap` is the actor's
/// maximum life, `None` when unknown. A write that does not lower the life, and a hit of 0, are left as they are.
#[must_use]
pub fn apply_life(rules: &[LifeRule], h: &Hit, old: u32, next: u32, cap: Option<u32>) -> u32 {
    // (not a lowering: a heal, or the same life; or a hit of 0: the game lowering a life above its maximum)
    if next >= old || h.hit == 0 {
        return next;
    }
    let Some(q) = apply_hit(rules, h) else { return next };
    let mut life = (i64::from(old) - q).max(0);
    if let Some(cap) = cap {
        life = life.min(i64::from(cap));
    }
    life as u32
}

/// The maximum the spawn rules make of `max` (`game_rules_spawn_max`): at least 1, at most `i32::MAX`; `None` when no
/// rule applies. `target_type` is the actor's type, `map` the map's hash and `placement` the actor's placement id, each
/// 0 when unknown (a rule naming it never applies then).
#[must_use]
pub fn apply_spawn_max(rules: &[LifeRule], target_type: u32, map: u32, placement: u64, max: u32) -> Option<u32> {
    let mut sum = Sum { x: f64::from(max), ..Sum::default() };
    for r in rules {
        if r.side != Side::Spawn
            || (r.has_target && !named(r.target_hash, target_type))
            || (r.has_map && !named(r.map_hash, map))
            || (r.has_placement && (placement == 0 || r.placement != placement))
        {
            continue;
        }
        sum.take(r);
    }
    // (an actor with health keeps some: a defeat is the game's)
    sum.whole().map(|q| q.clamp(1, i64::from(i32::MAX)) as u32)
}

/// The amount the scale rules make of `value` (`game_rules_scale`): `key` the site's (0 when it has none). `value`
/// itself when none applies, and for 0 or a negative amount (a remove: the game's).
#[must_use]
pub fn apply_scale(rules: &[ScaleRule], key: u32, value: u32) -> u32 {
    if value.cast_signed() <= 0 {
        return value;
    }
    let mut any = false;
    let mut x = f64::from(value);
    for r in rules.iter().filter(|r| !r.has_key || r.key == key) {
        any = true;
        x *= r.scale;
    }
    if !any {
        return value;
    }
    if x.is_nan() || x < 0.0 {
        x = 0.0;
    }
    (x.min(f64::from(i32::MAX)) + 0.5).floor() as u32
}

// ---- the host's map (rules.actorLife's where.map; rules.prices') ----

/// The host's map's name, by hash; 0 none known.
static MAP: AtomicU32 = AtomicU32::new(0);

/// The host's map for the rules that name one, by its name as `state().map` gives it ("": none known, and a rule
/// with a map applies nowhere) (`game_rules_map_set`). The main thread, at the frame's serial point; the sites load
/// its hash.
pub fn map_set(map: &str) {
    let h = if map.is_empty() { 0 } else { flags::hash(map.as_bytes()) };
    MAP.store(h, Ordering::Relaxed);
}

/// The host's map's hash, 0 none known (`game_rules_map`). One relaxed load: any thread.
#[must_use]
pub fn map() -> u32 {
    MAP.load(Ordering::Relaxed)
}

/// The map the rules match (`game_rules_map_pick`), from what the host read at the serial point: out of a load, the
/// current map. During one (`loading`), the map being loaded: the reserved map when there is one (the change's target,
/// the same map for a reload), else the current map when it is no longer the one the load left (`before`: the last
/// map read out of a load); else only the old map is known, and map rules are off until the load ends (""). Pure.
#[must_use]
pub fn map_pick(loading: bool, reserved: &str, current: &str, before: Option<&str>) -> String {
    let m = if !loading {
        current
    } else if !reserved.is_empty() {
        reserved
    } else if !current.is_empty() && before != Some(current) {
        // (the flag moved on already)
        current
    } else {
        ""
    };
    m.to_owned()
}

// ---- setting the life rules ----

/// What the life rules' setter keeps between calls (any thread may set; the API sets on the main thread).
struct LifeState {
    /// The rules last set, kept so that the damage watch can publish them again with its flag.
    kept: Vec<LifeRule>,
    /// The damage watch is on.
    recording: bool,
    /// A spawn table is published.
    spawn_published: bool,
}

static LIFE: Mutex<LifeState> = Mutex::new(LifeState { kept: Vec::new(), recording: false, spawn_published: false });
/// A "rules.life" table is published ([`hit`]'s check, the C's load of the table's symbol).
static LIFE_ON: AtomicBool = AtomicBool::new(false);
/// The damage watch is on (a copy of [`LifeState::recording`], for a lock-free read).
static RECORDING: AtomicBool = AtomicBool::new(false);

fn table_id(name: &'static str) -> Result<TableId, RulesError> {
    TableId::by_name(name).ok_or(RulesError::NoTable(name))
}

/// Publishes the damage table of these rules and the watch's flag; no rule and no watch: none.
fn publish_life(id: TableId, rules: &[LifeRule], record: bool) {
    let t = LifeTable::new(rules, record);
    let on = t.is_some();
    tables::publish(id, t.map(Box::new));
    LIFE_ON.store(on, Ordering::Relaxed);
}

/// The life rules from now on, in the order they apply (none: the sites go back to costing one load)
/// (`game_rules_life_set`). Those of [`Side::Spawn`] go to "rules.spawn", the others to "rules.life". Copied: the
/// caller keeps its own. Any thread; the table replaced is freed once no site can still hold it.
pub fn life_set(rules: &[LifeRule]) -> Result<(), RulesError> {
    let life = table_id("rules.life")?;
    let spawn = table_id("rules.spawn")?;
    let mut st = LIFE.lock().unwrap_or_else(PoisonError::into_inner);
    publish_life(life, rules, st.recording);
    match SpawnTable::new(rules) {
        Some(t) => {
            tables::publish(spawn, Some(Box::new(t)));
            st.spawn_published = true;
        }
        None if st.spawn_published => {
            tables::publish::<SpawnTable>(spawn, None);
            st.spawn_published = false;
        }
        None => {}
    }
    st.kept = rules.to_vec();
    Ok(())
}

// ---- the scale rules ----

/// The scale rules of `kind` from now on, in the order they apply (none: the site costs one load)
/// (`game_rules_scale_set`). Copied, at most [`layout::SCALE_RULES_MAX`]. Any thread.
pub fn scale_set(kind: ScaleKind, rules: &[ScaleRule]) -> Result<(), RulesError> {
    let id = table_id(kind.table_name())?;
    tables::publish(id, ScaleTable::new(rules).map(Box::new));
    Ok(())
}

/// (the scale sites' inline C, while a table is published: `hos_rules_scale`) The amount to keep.
#[must_use]
pub fn scale(table: &ScaleTable, key: u32, value: u32) -> u32 {
    apply_scale(&table.rules, key, value)
}

// ---- reading the hit actor and who hit it ----

/// An actor's type: the name the game names it by, and its hash ([`flags::hash`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ActorType {
    /// Its hash: what rules name it by.
    pub hash: u32,
    /// Its name ("Player", "Enemy_Bokoblin").
    pub name: String,
}

/// A name of letters, digits and `_` (an actor's type or file), ended within `buf`: anything else is not a name, as a
/// freed or torn record's bytes would be.
fn type_name(buf: &[u8]) -> Option<ActorType> {
    let len = buf.iter().position(|&b| b == 0)?;
    let name = &buf[..len];
    if name.is_empty() || !name.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    Some(ActorType { hash: flags::hash(name), name: String::from_utf8_lossy(name).into_owned() })
}

/// The type of an actor's life component: its resource's name (`game_life_type`), `None` when it cannot be read.
/// Bounded reads: any thread.
#[must_use]
pub fn life_type(component: u64) -> Option<ActorType> {
    let resource = layout::LIFE_RESOURCE.read_ptr(component)?;
    let mut buf = [0u8; layout::TYPE_NAME_CAP];
    if !mem::read_bytes(resource, layout::RESOURCE_NAME_AT, &mut buf) {
        return None;
    }
    type_name(&buf)
}

/// An actor's type (`game_actor_type`): its life component's name, else (no life component) its actor file's name,
/// as the actor list's type is then. `None` unread. Bounded reads: any thread.
#[must_use]
pub fn actor_type(actor: u64) -> Option<ActorType> {
    let life = layout::ACTOR_COMPONENTS.read_ptr(actor).and_then(|c| layout::COMPONENTS_LIFE.read_ptr(c));
    if let Some(t) = life.and_then(life_type) {
        return Some(t);
    }
    let file = layout::ACTOR_FILE.read_ptr(actor)?;
    let mut buf = [0u8; layout::TYPE_NAME_CAP];
    if !mem::read_bytes(file, 0, &mut buf) {
        return None;
    }
    type_name(&buf)
}

/// The actor an actor hero names now (`game_hero_actor`): `None` when it is empty, stale, being deleted or
/// unreadable. The game's own lock-free test, in bounded reads: any thread.
#[must_use]
pub fn hero_actor(hero: u64) -> Option<u64> {
    let id = layout::CONNECTION_ID.read(hero)?;
    if id == u32::MAX {
        return None;
    }
    let handle = layout::CONNECTION_HANDLE.read_ptr(hero)?;
    if layout::HANDLE_ID.read(handle)? != id {
        return None;
    }
    let actor = layout::HANDLE_ACTOR.read_ptr(handle)?;
    let state = layout::ACTOR_STATE.read(actor)?;
    (!layout::ACTOR_DELETING.contains(&state)).then_some(actor)
}

/// The actor the hero `off` bytes into the record at `base` names.
fn connection_at(base: u64, off: u64) -> Option<u64> {
    base.checked_add(off).and_then(hero_actor)
}

/// Who dealt the hit at a life component's damage's write (`game_hit_source`): all 0 when it cannot be read.
#[must_use]
pub fn hit_source(component: u64) -> HitSource {
    let mut out = HitSource::default();
    if component == 0 {
        return out;
    }
    let Some(a) = connection_at(component, layout::LIFE_ATTACKER_AT) else { return out };
    out.source = a;
    out.source_type = actor_type(a).map_or(0, |t| t.hash);
    out.source_serial = layout::ACTOR_SERIAL.read(a).unwrap_or(0);
    // (its owner: the Shootable component's creator, else the actor's own creator connection, else itself: a blow)
    let owner = layout::ACTOR_COMPONENTS
        .read_ptr(a)
        .and_then(|c| layout::COMPONENTS_SHOOTABLE.read_ptr(c))
        .and_then(|s| connection_at(s, layout::SHOOTABLE_CREATOR_AT))
        .or_else(|| connection_at(a, layout::ACTOR_CREATOR_AT))
        .unwrap_or(a);
    out.owner = owner;
    out.owner_type = if owner == a { out.source_type } else { actor_type(owner).map_or(0, |t| t.hash) };
    out.owner_serial = layout::ACTOR_SERIAL.read(owner).unwrap_or(0);
    out
}

/// Whether a life component of that type name is Hero's: his component's class, and its resource named "Player".
fn is_player(component: u64, name: &str) -> bool {
    let vtable = Location::rules_lifeVtable.addr();
    name == layout::PLAYER_NAME && vtable != 0 && layout::VTABLE.read(component) == Some(vtable)
}

// ---- the damage site (rules.lifeHit) ----

/// The last hit the rules made on this thread, for the Damage taken guard that follows at the same write ([`hit`]).
#[derive(Debug, Clone, Copy)]
struct Ruled {
    target: u64,
    old: u32,
    raw: u32,
    ruled: u32,
}

thread_local! {
    // (one a thread: a hook and its guard run on the thread that runs the write, with no call between them)
    static LAST: Cell<Option<Ruled>> = const { Cell::new(None) };
    // (the maximum the spawn rules made on this thread, for the life's store that follows in the same call)
    static SPAWNED: Cell<Option<(u64, u32)>> = const { Cell::new(None) };
    // (the last hit noted on this thread, and the take it was noted in: a failed compare-and-swap's second pass of
    // one hit is noted once)
    static NOTED: Cell<Option<(u64, u32, u64)>> = const { Cell::new(None) };
}

/// (the site rules.lifeHit's inline C, for a write that lowers a life while "rules.life" is published:
/// `hos_rules_life`) The life to write: `next` as the game had it, unless a rule applies. `target` is the life
/// component; `life` the address the game writes, which must be the component's life (the compare-and-swap writes
/// other fields too). An actor whose type cannot be read (a record mid-change) is left as the game had it: never
/// taken for another actor.
#[must_use]
pub fn life(table: &LifeTable, target: u64, life: u64, old: u32, next: u32, hit: u32) -> u32 {
    LAST.set(None);
    if next >= old || hit == 0 {
        return next;
    }
    let Some(at) = layout::LIFE_CURRENT.read_ptr(target) else { return next };
    if at.checked_add(layout::PARAM_VALUE_AT) != Some(life) {
        return next;
    }
    let from =
        layout::LIFE_FROM_PLAYER.read(target).map(|f| if f & 1 != 0 { SourceKind::Player } else { SourceKind::Other });
    // (who hit: read only when a rule names it or the hits are watched; a few bounded reads more at a lowering write)
    let source = if table.sourced != 0 || table.record != 0 { hit_source(target) } else { HitSource::default() };
    let mut out = next;
    let mut ruled = hit;
    if let Some(ty) = life_type(target) {
        let player = is_player(target, &ty.name);
        if (if player { table.taken } else { table.dealt }) != 0 {
            let cap = layout::LIFE_MAX
                .read_ptr(target)
                .and_then(|p| layout::PARAM_VALUE.read(p))
                .and_then(|m| u32::try_from(m).ok());
            let h = Hit { player, target_type: ty.hash, from, source, hit };
            // (no rule matched: the game's life, and Damage taken scales the game's hit)
            if let Some(q) = apply_hit(&table.rules, &h) {
                // (the ruled hit itself, whole even when lethal, for Damage taken's guard that follows)
                ruled = u32::try_from(q).unwrap_or(u32::MAX);
                LAST.set(Some(Ruled { target, old, raw: hit, ruled }));
                out = apply_life(&table.rules, &h, old, next, cap);
            }
        }
    }
    // (actors.damaged: an actor whose type cannot be read is noted all the same; the list names it, or leaves it out)
    if table.record != 0 {
        note_damage(Damage { target, old, life: out, hit: ruled, from, source });
    }
    out
}

/// (player.lifeWrite, the game's other write of a life, `add w12, w11, w10`: the core's engine callback) The life to
/// write there: `next` as the game had it, unless Hero's last rules (`last`, Damage taken's scale) apply to the hit
/// the write takes off (`old - next`). Only a write that lowers Hero's own life is changed, as at [`life`]; the other
/// rules are the damage's write's alone (`rules.lifeHit`), as they always were.
#[must_use]
pub fn life_last(table: &LifeTable, target: u64, life: u64, old: u32, next: u32) -> u32 {
    if next >= old || table.taken == 0 {
        return next;
    }
    let Some(at) = layout::LIFE_CURRENT.read_ptr(target) else { return next };
    if at.checked_add(layout::PARAM_VALUE_AT) != Some(life) {
        return next;
    }
    let Some(ty) = life_type(target) else { return next };
    if !is_player(target, &ty.name) {
        return next;
    }
    let hit = old - next;
    let h = Hit { player: true, target_type: ty.hash, from: None, source: HitSource::default(), hit };
    let Some(q) = apply_last(&table.rules, &h, i64::from(hit)) else { return next };
    let cap =
        layout::LIFE_MAX.read_ptr(target).and_then(|p| layout::PARAM_VALUE.read(p)).and_then(|m| u32::try_from(m).ok());
    let mut out = (i64::from(old) - q).max(0);
    if let Some(cap) = cap {
        out = out.min(i64::from(cap));
    }
    u32::try_from(out).unwrap_or(next)
}

/// The hit Damage taken scales, at the same write after the rule (`hos_rules_hit`): the one the rules made of this
/// write's hit, when they ran for this component, this life and this hit on this thread just before (and a table is
/// published), else the game's `hit`. Read once: the record is spent.
#[must_use]
pub fn hit(target: u64, old: u32, hit: u32) -> u32 {
    match LAST.take() {
        Some(r) if r.target == target && r.old == old && r.raw == hit && LIFE_ON.load(Ordering::Relaxed) => r.ruled,
        _ => hit,
    }
}

// ---- the spawn sites (rules.lifeInitMax, rules.lifeInit) ----

/// The type of the component whose cell this is (the cell must be the component's own: `at` its pointer field), never
/// Hero's.
fn spawn_type(target: u64, cell: u64, at: Field<u64>) -> Option<u32> {
    if at.read_ptr(target)? != cell {
        return None;
    }
    let ty = life_type(target)?;
    (!is_player(target, &ty.name)).then_some(ty.hash)
}

/// (rules.lifeInitMax's inline C, while "rules.spawn" is published: `hos_rules_spawn_max`) The maximum to store:
/// `target` the life component, `cell` the parameter written, `value` the game's.
#[must_use]
pub fn spawn_max(table: &SpawnTable, target: u64, cell: u64, value: u32) -> u32 {
    SPAWNED.set(None);
    // (no maximum of its own: left as the game has it)
    if table.rules.is_empty() || value.cast_signed() < 1 {
        return value;
    }
    let Some(ty) = spawn_type(target, cell, layout::LIFE_MAX) else { return value };
    // (the actor's placement id: only while a rule names one; a component whose actor cannot be read has none)
    let placement = if table.placed != 0 {
        layout::LIFE_ACTOR.read_ptr(target).and_then(flags::actor_placement_id).unwrap_or(0)
    } else {
        0
    };
    let Some(q) = apply_spawn_max(&table.rules, ty, map(), placement, value) else { return value };
    SPAWNED.set(Some((target, q)));
    q
}

/// (rules.lifeInit's inline C, while "rules.spawn" is published: `hos_rules_spawn_life`; the table is not read) The
/// life to store: held to the maximum [`spawn_max`] just made on this thread for this component, when the life is above
/// it. The default path loads the life from the maximum the rule just stored (equal: left); a life of the placement's
/// own at or below it, and a life of 0, are the game's.
#[must_use]
pub fn spawn_life(target: u64, cell: u64, value: u32) -> u32 {
    match SPAWNED.take() {
        Some((t, ruled))
            if t == target
                && value.cast_signed() > ruled.cast_signed()
                && spawn_type(target, cell, layout::LIFE_CURRENT).is_some() =>
        {
            ruled
        }
        _ => value,
    }
}

// ---- actors.damaged: the hits the site saw, noted on the game's threads, taken at the acquire phase ----
//
// A ring of RING notes, each written by the thread that reached the write as a sequence lock: its sequence odd while
// it is written, 2 * (its ticket + 1) once whole. The taker reads a note's sequence, its fields, its sequence again:
// the same and the ticket's, it is whole; older, not written yet (read at the next take); newer, written over by a
// note RING later (lost, counted). No lock and no wait on either side.

/// One hit as the site saw it (the C's `GameDamage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Damage {
    /// The actor's life component.
    pub target: u64,
    /// The life before the hit.
    pub old: u32,
    /// The life written after the rules (before Damage taken, for Hero).
    pub life: u32,
    /// The hit after the rules: the whole hit, even past the life left.
    pub hit: u32,
    /// Who dealt it, `None` unknown.
    pub from: Option<SourceKind>,
    /// Who dealt it, read.
    pub source: HitSource,
}

const RING: u64 = 256;

/// One note of the ring: every field an atomic, so the taker's reads race the writer's only as the sequence allows.
struct Note {
    seq: AtomicU64,
    target: AtomicU64,
    old: AtomicU32,
    life: AtomicU32,
    hit: AtomicU32,
    from: AtomicI32,
    source: AtomicU64,
    owner: AtomicU64,
    source_serial: AtomicU32,
    owner_serial: AtomicU32,
    source_type: AtomicU32,
    owner_type: AtomicU32,
}

impl Note {
    const fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            target: AtomicU64::new(0),
            old: AtomicU32::new(0),
            life: AtomicU32::new(0),
            hit: AtomicU32::new(0),
            from: AtomicI32::new(0),
            source: AtomicU64::new(0),
            owner: AtomicU64::new(0),
            source_serial: AtomicU32::new(0),
            owner_serial: AtomicU32::new(0),
            source_type: AtomicU32::new(0),
            owner_type: AtomicU32::new(0),
        }
    }

    fn store(&self, d: &Damage) {
        let r = Ordering::Relaxed;
        self.target.store(d.target, r);
        self.old.store(d.old, r);
        self.life.store(d.life, r);
        self.hit.store(d.hit, r);
        self.from.store(SourceKind::code(d.from), r);
        self.source.store(d.source.source, r);
        self.owner.store(d.source.owner, r);
        self.source_serial.store(d.source.source_serial, r);
        self.owner_serial.store(d.source.owner_serial, r);
        self.source_type.store(d.source.source_type, r);
        self.owner_type.store(d.source.owner_type, r);
    }

    fn load(&self) -> Damage {
        let r = Ordering::Relaxed;
        Damage {
            target: self.target.load(r),
            old: self.old.load(r),
            life: self.life.load(r),
            hit: self.hit.load(r),
            from: SourceKind::from_code(self.from.load(r)),
            source: HitSource {
                source: self.source.load(r),
                owner: self.owner.load(r),
                source_serial: self.source_serial.load(r),
                owner_serial: self.owner_serial.load(r),
                source_type: self.source_type.load(r),
                owner_type: self.owner_type.load(r),
            },
        }
    }
}

static NOTES: [Note; RING as usize] = [const { Note::new() }; RING as usize];
/// The next ticket: any thread.
static HEAD: AtomicU64 = AtomicU64::new(0);
/// One more each take: a failed swap's second pass of one hit is noted once a take.
static EPOCH: AtomicU64 = AtomicU64::new(0);

/// The taker's side of the ring (the main thread's).
struct Taker {
    /// The next ticket to take.
    tail: u64,
    /// Notes lost since the start.
    lost: u32,
}

static TAKER: MainCell<Taker> = MainCell::new(Taker { tail: 0, lost: 0 });

fn note_damage(d: Damage) {
    // (a failed compare-and-swap goes through the site again with the same hit: noted once a take, per thread)
    let epoch = EPOCH.load(Ordering::Relaxed);
    if NOTED.get() == Some((d.target, d.hit, epoch)) {
        return;
    }
    NOTED.set(Some((d.target, d.hit, epoch)));
    let t = HEAD.fetch_add(1, Ordering::Relaxed);
    let n = &NOTES[(t % RING) as usize];
    n.seq.store(2 * t + 1, Ordering::Relaxed);
    fence(Ordering::Release);
    n.store(&d);
    n.seq.store(2 * t + 2, Ordering::Release);
}

/// The damage watch on or off (`game_rules_damage_watch`). On, the table is published even with no rule, so each
/// lowering write is noted; off (no mod listens), the table is the rules' alone. Main thread.
pub fn damage_watch(main: &MainThread, on: bool) -> Result<(), RulesError> {
    let id = table_id("rules.life")?;
    let mut st = LIFE.lock().unwrap_or_else(PoisonError::into_inner);
    if on == st.recording {
        return Ok(());
    }
    if on {
        // (nothing from before the watch)
        TAKER.borrow(main).tail = HEAD.load(Ordering::Acquire);
    }
    publish_life(id, &st.kept, on);
    st.recording = on;
    RECORDING.store(on, Ordering::Relaxed);
    Ok(())
}

/// Whether the damage watch is on (`game_rules_damage_watching`).
#[must_use]
pub fn damage_watching() -> bool {
    RECORDING.load(Ordering::Relaxed)
}

/// The hits noted since the last take, in the order they were noted, at most `cap` (the rest at the next take)
/// (`game_rules_damage_take`). Past 256 notes between two takes the oldest are lost ([`damage_lost`] counts them).
/// Main thread, the acquire phase.
#[must_use]
pub fn damage_take(main: &MainThread, cap: usize) -> Vec<Damage> {
    let mut tk = TAKER.borrow(main);
    let mut out = Vec::new();
    let head = HEAD.load(Ordering::Acquire);
    if head - tk.tail > RING {
        // (more than the ring holds since the last take: the oldest are gone)
        tk.lost = tk.lost.wrapping_add((head - tk.tail - RING) as u32);
        tk.tail = head - RING;
    }
    while tk.tail < head && out.len() < cap {
        let t = tk.tail;
        let n = &NOTES[(t % RING) as usize];
        let s1 = n.seq.load(Ordering::Acquire);
        if s1 < 2 * t + 2 {
            // (being written, or not yet: the next take reads it)
            break;
        }
        let d = n.load();
        fence(Ordering::Acquire);
        let s2 = n.seq.load(Ordering::Relaxed);
        tk.tail += 1;
        if s1 != 2 * t + 2 || s2 != s1 {
            // (written over by a later note)
            tk.lost = tk.lost.wrapping_add(1);
            continue;
        }
        out.push(d);
    }
    EPOCH.fetch_add(1, Ordering::Relaxed);
    out
}

/// Notes lost since the start (`game_rules_damage_lost`).
#[must_use]
pub fn damage_lost(main: &MainThread) -> u32 {
    TAKER.borrow(main).lost
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::fake as locations;
    use host_sys::fake;

    fn rule(side: Side) -> LifeRule {
        LifeRule { side, ..LifeRule::default() }
    }

    fn taken(hit: u32) -> Hit {
        Hit { player: true, target_type: 7, from: Some(SourceKind::Other), hit, ..Hit::default() }
    }

    #[test]
    fn a_scale_rounds_to_the_nearest_quarter_halves_up() {
        let r = [LifeRule { has_scale: true, scale: 0.5, ..rule(Side::Taken) }];
        assert_eq!(apply_hit(&r, &taken(3)), Some(2), "1.5 rounds up");
        assert_eq!(apply_hit(&r, &taken(5)), Some(3), "2.5 rounds up");
        assert_eq!(apply_hit(&r, &taken(0)), None, "a hit of 0 is never ruled");
        let dealt = Hit { player: false, ..taken(4) };
        assert_eq!(apply_hit(&r, &dealt), None, "another side's rule");
    }

    #[test]
    fn last_rules_take_the_hit_the_others_made() {
        let half = LifeRule { has_scale: true, scale: 0.5, last: true, ..rule(Side::Taken) };
        let plus = LifeRule { has_add: true, add: 1, ..rule(Side::Taken) };
        assert_eq!(apply_hit(&[half], &taken(3)), Some(2), "alone: the game's hit, halves up");
        assert_eq!(apply_hit(&[half, plus], &taken(3)), Some(2), "after the others: (3 + 1) / 2, in any order");
        assert_eq!(apply_hit(&[plus, half], &taken(3)), Some(2));
        let zero = LifeRule { has_add: true, add: -10, ..rule(Side::Taken) };
        assert_eq!(apply_hit(&[zero, half], &taken(3)), Some(0), "a hit the others made nothing stays nothing");
        let dealt = Hit { player: false, ..taken(4) };
        assert_eq!(apply_hit(&[half], &dealt), None, "Hero's side only");
        assert_eq!(apply_last(&[plus], &taken(4), 4), None, "only last rules");
    }

    /// The last rule at each scale Damage taken gives (0.5, 2, 4) against the native mod's `scaled_life` it replaces
    /// (its `scaled_life`, kept below), on the same written hits at both of the game's writes: every life to 20 hearts, every hit
    /// to 25 hearts, alone and after another mod's rules.
    #[test]
    fn the_last_rule_gives_the_native_damage_taken() {
        // (the native mod's scale, kept here as the reference, unprotected)
        #[derive(Debug, Clone, Copy)]
        enum DamageScale {
            Half,
            Double,
            Quadruple,
        }
        fn scaled_life(old: u32, next: u32, hit: u32, scale: DamageScale, _protect: bool) -> u32 {
            if next >= old || hit == 0 {
                return next;
            }
            let hit = u64::from(hit);
            let damage = match scale {
                DamageScale::Half => hit.div_ceil(2),
                DamageScale::Double => hit * 2,
                DamageScale::Quadruple => hit * 4,
            };
            u32::try_from(damage).ok().filter(|&d| d < old).map_or(0, |d| old - d)
        }
        let others: [&[LifeRule]; 3] = [
            &[],
            &[LifeRule { has_add: true, add: 1, ..rule(Side::Taken) }],
            &[
                LifeRule { has_scale: true, scale: 0.5, ..rule(Side::Taken) },
                LifeRule { has_max: true, max: 6, ..rule(Side::Taken) },
            ],
        ];
        let mut hits = 0;
        for (choice, k) in [(DamageScale::Half, 0.5), (DamageScale::Double, 2.0), (DamageScale::Quadruple, 4.0)] {
            let last = LifeRule { has_scale: true, scale: k, last: true, ..rule(Side::Taken) };
            for other in others {
                let mut rules = other.to_vec();
                rules.push(last);
                for old in 0..=80u32 {
                    for hit in 0..=100u32 {
                        let next = old.saturating_sub(hit);
                        let h = taken(hit);
                        // (the damage's write: the other rules made the life first, old less their hit, and the
                        // native mod scaled the hit they made, rules::hit)
                        let ruled = apply_hit(other, &h).map_or(hit, |q| u32::try_from(q).unwrap());
                        let native = scaled_life(old, old.saturating_sub(ruled), ruled, choice, false);
                        assert_eq!(apply_life(&rules, &h, old, next, None), native, "{choice:?} {old} {hit} {other:?}");
                        // (the other write: no other rule there, the hit what the write takes off)
                        let wrote = apply_last(&[last], &h, i64::from(old.saturating_sub(next)))
                            .map_or(next, |q| u32::try_from((i64::from(old) - q).max(0)).unwrap());
                        let wrote = if next >= old { next } else { wrote };
                        let native = scaled_life(old, next, old - next.min(old), choice, false);
                        assert_eq!(wrote, native, "{choice:?} {old} {hit} at the write");
                        hits += 2;
                    }
                }
            }
        }
        assert_eq!(hits, 3 * 3 * 81 * 101 * 2);
    }

    #[test]
    fn adds_mins_and_maxes_combine_and_never_heal() {
        let r = [
            LifeRule { has_add: true, add: -10, ..rule(Side::Taken) },
            LifeRule { has_min: true, min: 2, ..rule(Side::Taken) },
            LifeRule { has_min: true, min: 3, ..rule(Side::Taken) },
            LifeRule { has_max: true, max: 1, ..rule(Side::Taken) },
        ];
        assert_eq!(apply_hit(&r, &taken(4)), Some(1), "the smallest max wins when it crosses the largest min");
        let heal = [LifeRule { has_add: true, add: -10, ..rule(Side::Taken) }];
        assert_eq!(apply_hit(&heal, &taken(4)), Some(0), "a rule never heals");
    }

    #[test]
    fn a_rule_naming_what_is_unknown_never_applies() {
        let r = [LifeRule { has_target: true, target_hash: 7, has_add: true, add: 1, ..rule(Side::Taken) }];
        assert_eq!(apply_hit(&r, &taken(4)), Some(5));
        assert_eq!(apply_hit(&r, &Hit { target_type: 0, ..taken(4) }), None);
        let by = [LifeRule { has_source_kind: true, source_kind: SourceKind::Other, ..rule(Side::Taken) }];
        assert_eq!(apply_hit(&by, &Hit { from: None, ..taken(4) }), None);
        let typed = [LifeRule { has_source_type: true, source_type_hash: 0, ..rule(Side::Taken) }];
        assert_eq!(apply_hit(&typed, &taken(4)), None, "a source type of 0 is unknown, even to a rule naming 0");
        let small = [LifeRule { has_damage_max: true, damage_max: 3, ..rule(Side::Taken) }];
        assert_eq!(apply_hit(&small, &taken(4)), None);
        assert_eq!(apply_hit(&small, &taken(3)), Some(3));
    }

    #[test]
    fn the_life_written_is_held_to_zero_and_the_maximum() {
        let r = [LifeRule { has_add: true, add: 100, ..rule(Side::Taken) }];
        assert_eq!(apply_life(&r, &taken(4), 12, 8, Some(12)), 0);
        let half = [LifeRule { has_scale: true, scale: 0.0, ..rule(Side::Taken) }];
        assert_eq!(apply_life(&half, &taken(4), 20, 16, Some(12)), 12, "held to the maximum");
        assert_eq!(apply_life(&half, &taken(4), 12, 12, None), 12, "not a lowering");
        assert_eq!(apply_life(&[], &taken(4), 12, 8, None), 8, "no rule: the game's");
    }

    #[test]
    fn a_spawn_maximum_keeps_some_health() {
        let r = [LifeRule { has_scale: true, scale: 0.0, ..rule(Side::Spawn) }];
        assert_eq!(apply_spawn_max(&r, 7, 0, 0, 40), Some(1));
        let big = [LifeRule { has_scale: true, scale: 1e30, ..rule(Side::Spawn) }];
        assert_eq!(apply_spawn_max(&big, 7, 0, 0, 40), Some(i32::MAX as u32));
        let placed = [LifeRule { has_placement: true, placement: 9, ..rule(Side::Spawn) }];
        assert_eq!(apply_spawn_max(&placed, 7, 0, 0, 40), None, "no placement id known");
        assert_eq!(apply_spawn_max(&placed, 7, 0, 9, 40), Some(40));
        let mapped = [LifeRule { has_map: true, map_hash: 5, ..rule(Side::Spawn) }];
        assert_eq!(apply_spawn_max(&mapped, 7, 0, 0, 40), None, "no map known");
        assert_eq!(apply_spawn_max(&[rule(Side::Taken)], 7, 0, 0, 40), None, "not a spawn rule");
    }

    #[test]
    fn scale_rules_round_halves_up_and_leave_removes() {
        let r = [ScaleRule { scale: 1.5, ..ScaleRule::default() }];
        assert_eq!(apply_scale(&r, 0, 3), 5, "4.5 rounds up");
        assert_eq!(apply_scale(&r, 0, 0), 0);
        assert_eq!(apply_scale(&r, 0, (-4i32) as u32), (-4i32) as u32, "a remove is the game's");
        let keyed = [ScaleRule { scale: 2.0, has_key: true, key: 9 }];
        assert_eq!(apply_scale(&keyed, 8, 3), 3, "another reason");
        assert_eq!(apply_scale(&keyed, 9, 3), 6);
        let t = ScaleTable::new(&keyed).expect("one rule");
        assert_eq!(scale(&t, 9, 3), 6);
        assert!(ScaleTable::new(&[]).is_none());
    }

    #[test]
    fn the_map_picked_follows_a_load() {
        assert_eq!(map_pick(false, "B", "A", Some("A")), "A");
        assert_eq!(map_pick(true, "B", "A", Some("A")), "B", "the change's target");
        assert_eq!(map_pick(true, "", "C", Some("A")), "C", "the flag moved on already");
        assert_eq!(map_pick(true, "", "A", Some("A")), "", "only the old map is known");
        assert_eq!(map_pick(true, "", "A", None), "A");
    }

    #[test]
    fn tables_split_the_sides_and_count_them() {
        let rules = [
            rule(Side::Taken),
            LifeRule { has_source_owner: true, ..rule(Side::Dealt) },
            LifeRule { has_placement: true, placement: 3, ..rule(Side::Spawn) },
        ];
        let t = LifeTable::new(&rules, false).expect("two damage rules");
        assert_eq!((t._n, t.taken, t.dealt, t.sourced, t.record), (2, 1, 1, 1, 0));
        let s = SpawnTable::new(&rules).expect("one spawn rule");
        assert_eq!((s._n, s.placed), (1, 1));
        assert!(LifeTable::new(&rules[2..], false).is_none(), "spawn rules only, no watch: no damage table");
        assert!(LifeTable::new(&[], true).is_some(), "the watch alone publishes one");
    }

    const BASE: u64 = 0x8800_0000;

    /// A life component at BASE with its life parameter and its resource named `name`.
    fn component(name: &str, life: i32, max: i32) -> u64 {
        fake::map(BASE, 0x4000);
        let (c, param, maxp, res) = (BASE, BASE + 0x2000, BASE + 0x2100, BASE + 0x2200);
        fake::write_u64(c + layout::LIFE_CURRENT.offset(), param);
        fake::write_u64(c + layout::LIFE_MAX.offset(), maxp);
        fake::write_u32(param + 8, life as u32);
        fake::write_u32(maxp + 8, max as u32);
        fake::write_u64(c + layout::LIFE_RESOURCE.offset(), res);
        let mut n = name.as_bytes().to_vec();
        n.push(0);
        fake::write(res + layout::RESOURCE_NAME_AT, &n);
        c
    }

    #[test]
    fn the_site_rules_a_lowering_write_of_the_components_life() {
        fake::reset();
        locations::reset();
        let c = component("Enemy_Test", 20, 20);
        let life_at = BASE + 0x2000 + 8;
        let r = [LifeRule { has_scale: true, scale: 2.0, ..rule(Side::Dealt) }];
        let t = LifeTable::new(&r, false).expect("a rule");
        assert_eq!(life(&t, c, life_at, 20, 16, 4), 12, "the hit doubled");
        assert_eq!(life(&t, c, life_at + 4, 20, 16, 4), 16, "another field of the swap");
        assert_eq!(life(&t, c, life_at, 16, 20, 4), 20, "a heal");
        let taken_only = LifeTable::new(&[LifeRule { has_scale: true, scale: 2.0, ..rule(Side::Taken) }], false);
        assert_eq!(life(&taken_only.expect("a rule"), c, life_at, 20, 16, 4), 16, "not Hero: no taken rule applies");
        let tname = life_type(c).expect("its type");
        assert_eq!(tname.name, "Enemy_Test");
        assert_eq!(tname.hash, flags::hash(b"Enemy_Test"));
    }

    #[test]
    fn a_torn_name_is_no_type() {
        assert_eq!(type_name(b"Ok_1\0junk"), Some(ActorType { hash: flags::hash(b"Ok_1"), name: "Ok_1".into() }));
        assert_eq!(type_name(b"bad name\0"), None);
        assert_eq!(type_name(b"\0"), None);
        assert_eq!(type_name(b"NoEnd"), None);
    }

    #[test]
    fn a_hero_names_its_actor_only_while_it_is_the_same_and_alive() {
        fake::reset();
        fake::map(BASE, 0x4000);
        let (hero, handle, actor) = (BASE, BASE + 0x100, BASE + 0x200);
        fake::write_u64(hero + layout::CONNECTION_HANDLE.offset(), handle);
        fake::write_u32(hero + layout::CONNECTION_ID.offset(), 5);
        fake::write_u32(handle + layout::HANDLE_ID.offset(), 5);
        fake::write_u64(handle + layout::HANDLE_ACTOR.offset(), actor);
        assert_eq!(hero_actor(hero), Some(actor));
        fake::write_u32(actor + layout::ACTOR_STATE.offset(), 9);
        assert_eq!(hero_actor(hero), None, "being deleted");
        fake::write_u32(actor + layout::ACTOR_STATE.offset(), 2);
        fake::write_u32(handle + layout::HANDLE_ID.offset(), 6);
        assert_eq!(hero_actor(hero), None, "the handle is another actor's now");
        fake::write_u32(hero + layout::CONNECTION_ID.offset(), u32::MAX);
        assert_eq!(hero_actor(hero), None, "empty");
    }

    #[test]
    fn the_spawn_sites_rule_the_maximum_then_hold_the_life_to_it() {
        fake::reset();
        locations::reset();
        let c = component("Enemy_Test", 30, 40);
        let (param, maxp) = (BASE + 0x2000, BASE + 0x2100);
        let t = SpawnTable::new(&[LifeRule { has_scale: true, scale: 0.5, ..rule(Side::Spawn) }]).expect("a rule");
        assert_eq!(spawn_max(&t, c, maxp, 40), 20);
        assert_eq!(spawn_life(c, param, 30), 20, "a life above the new maximum is held to it");
        assert_eq!(spawn_life(c, param, 30), 30, "read once");
        assert_eq!(spawn_max(&t, c, param, 40), 40, "not the component's maximum's cell");
        assert_eq!(spawn_max(&t, c, maxp, 0), 0, "no maximum of its own");
    }

    // (the one test that publishes "rules.life" and uses the damage ring: game-sites' tables and the ring are shared
    // by every test thread)
    #[test]
    fn the_damage_table_hands_its_hit_to_damage_taken_and_notes_it() {
        fake::reset();
        locations::reset();
        let main = MainThread::for_tests();
        let c = component("Enemy_Test", 20, 20);
        let life_at = BASE + 0x2000 + 8;
        let r = [LifeRule { has_add: true, add: 2, ..rule(Side::Dealt) }];
        life_set(&r).expect("the host has rules.life");
        damage_watch(&main, true).expect("the host has rules.life");
        assert!(damage_watching());
        let t = LifeTable::new(&r, true).expect("a rule");
        assert_eq!(life(&t, c, life_at, 20, 16, 4), 14);
        assert_eq!(hit(c, 20, 4), 6, "the ruled hit");
        assert_eq!(hit(c, 20, 4), 4, "read once");
        assert_eq!(life(&t, c, life_at, 20, 16, 4), 14, "the same hit again: a failed swap's second pass");
        let notes = damage_take(&main, 16);
        assert_eq!(notes.len(), 1, "noted once");
        assert_eq!((notes[0].target, notes[0].old, notes[0].life, notes[0].hit), (c, 20, 14, 6));
        assert_eq!(notes[0].from, Some(SourceKind::Other));
        damage_watch(&main, false).expect("the host has rules.life");
        life_set(&[]).expect("the host has rules.life");
        assert_eq!(hit(c, 20, 4), 4, "no table");
    }
}
