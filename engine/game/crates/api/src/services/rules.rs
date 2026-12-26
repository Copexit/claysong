//! `claysong/rules` (rules.c): data rules (spec 8.2). A rule is a value the mod gives once; the service keeps every
//! running mod's rules and, at the frame's rules point after `update`, makes each changed kind into one table game-core
//! publishes, which the game applies on its own threads. No script runs where a rule applies.
//!
//! Kinds: the damage taken and dealt and the actors' life (one table), what placements and events give
//! (`rules.rewards`, under the claim `items.rewards`), skipped events, what shops ask (`rules.prices`, under the claim
//! `items.prices`), the heal, fall and rupee scales, and what bottles are filled with. A table is the running mods'
//! rules in load order, then the order each mod added them. While no rule of a kind was ever set nothing of it is
//! published (its sites cost one load); when its last rule goes its table is taken back.
//!
//! Every rule is a live effect in the journal: a stopped mod's are removed and the tables made again.

use std::rc::Rc;

use game_sites::MainThread;

use crate::bindings::{
    ActorLifeRule, BottleRule, DamageRule, DamageRulesApi, DamageRulesBinding, DamageSourceKind, HandleType, PriceRule,
    RewardRule, RulesActorLifeApi, RulesApi, RulesBottlesApi, RulesFallsApi, RulesHealsApi, RulesPricesApi,
    RulesRewardsApi, RulesRupeesApi, RulesSkipsApi, RupeeRule, ScaleRule, SkipRule,
};
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::journal::LiveKey;
use crate::value::Handle;

use game_core::rewards::{Bottle, Gift, ItemName, MapName, Price, Reward};
use game_core::rules::{LifeRule, ScaleKind, Side, SourceKind};

use super::Services;
use super::slots::Slots;

/// Life rules (damage taken, dealt, actor life), every mod's together.
pub const RULES_MAX: usize = 1024;
/// Life rules of one mod.
pub const RULES_PER_MOD: usize = 64;
/// The most a scale, an add, a min or a max of a life rule may be.
pub const RULE_LIMIT: i64 = 1000;
/// An actor type's name, at most this many bytes.
pub const TYPE_MAX: usize = 63;
/// Skipped events of one mod.
pub const SKIPS_PER_MOD: usize = 64;
/// Heal, fall and rupee rules, every mod's together.
pub const SCALES_MAX: usize = 256;
/// Of one mod.
pub const SCALES_PER_MOD: usize = 64;
/// Bottle rules of one mod.
pub const BOTTLES_PER_MOD: usize = 64;

const REWARD_CLAIM: &str = "items.rewards";
const PRICE_CLAIM: &str = "items.prices";

/// A rule's kind, which table it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Life,
    Reward,
    Skip,
    Price,
    Scale(ScaleKind),
    Bottle,
}

#[derive(Debug, Clone)]
enum Rule {
    Life(LifeRule),
    Reward(Reward),
    Gift(Gift),
    Skip(String),
    Price { price: Price, has_map: bool },
    Scale(ScaleKind, game_core::rules::ScaleRule),
    Bottle(Bottle),
}

impl Rule {
    fn kind(&self) -> Kind {
        match self {
            Rule::Life(_) => Kind::Life,
            Rule::Reward(_) | Rule::Gift(_) => Kind::Reward,
            Rule::Skip(_) => Kind::Skip,
            Rule::Price { .. } => Kind::Price,
            Rule::Scale(k, _) => Kind::Scale(*k),
            Rule::Bottle(_) => Kind::Bottle,
        }
    }

    fn needs_map(&self) -> bool {
        match self {
            Rule::Life(l) => l.has_map,
            Rule::Price { has_map, .. } => *has_map,
            _ => false,
        }
    }
}

struct Entry {
    rule: Rule,
    order: u64,
    live: LiveKey,
}

/// The rules of every running mod, and which kinds' tables to make again.
pub(crate) struct RulesService {
    rules: Slots<Entry>,
    added: u64,
    dirty: Vec<Kind>,
    published: Vec<Kind>,
    gifts_published: bool,
    map_published: bool,
    /// The last map read out of a load: the one a load leaves.
    map_before: Option<String>,
    rewards_told: u32,
}

impl Default for RulesService {
    fn default() -> Self {
        let cap = RULES_MAX
            + game_core::layout::rewards::REWARDS_MAX
            + game_core::layout::skips::SKIPS_MAX
            + game_core::layout::rewards::PRICES_MAX
            + SCALES_MAX
            + game_core::layout::rewards::BOTTLES_MAX;
        Self {
            rules: Slots::new(HandleType::Rule, cap),
            added: 0,
            dirty: Vec::new(),
            published: Vec::new(),
            gifts_published: false,
            map_published: false,
            map_before: None,
            rewards_told: 0,
        }
    }
}

impl RulesService {
    fn count(&self, owner: &ModId, kind: Kind) -> usize {
        self.rules.iter().filter(|(_, o, e)| *o == owner && e.rule.kind() == kind).count()
    }

    fn count_all(&self, kind: Kind) -> usize {
        self.rules.iter().filter(|(_, _, e)| e.rule.kind() == kind).count()
    }

    fn mark(&mut self, kind: Kind) {
        if !self.dirty.contains(&kind) {
            self.dirty.push(kind);
        }
    }
}

/// An actor type's name: a word of letters, digits and _, as the game names its actors.
fn word_ok(s: &str, cap: usize) -> bool {
    !s.is_empty() && s.len() <= cap && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// A location as `items.checked` names it (`map/id`), or its id alone: the id, `None` when it is not one (or is 0).
#[must_use]
pub fn location_id(s: &str) -> Option<u64> {
    let (map, id) = s.rsplit_once('/').unwrap_or(("", s));
    if id.len() != 16 || !(map.is_empty() || word_ok(map, 64)) || s.contains("//") {
        return None;
    }
    u64::from_str_radix(id, 16).ok().filter(|&v| v != 0)
}

/// A placement's id as `read.placements` and `items.checked` give it: 16 hex digits, a `0x` before them or a `map/`
/// taken.
#[must_use]
pub fn placement_id(s: &str) -> Option<u64> {
    let s = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    location_id(s)
}

fn item_ok(s: &str) -> bool {
    !s.is_empty() && s.len() < game_core::layout::rewards::ITEM_CAP && game_core::items::name_ok(s)
}

fn arg(m: impl Into<String>) -> ApiError {
    ApiError::argument(m)
}

/// The scale, add, min and max of a life rule checked into `g`; `lo`: the least min and max.
fn life_amounts(
    g: &mut LifeRule,
    scale: Option<f64>,
    add: Option<i64>,
    min: Option<i64>,
    max: Option<i64>,
    lo: i64,
) -> ApiResult<()> {
    if let Some(s) = scale {
        if !(0.0..=RULE_LIMIT as f64).contains(&s) {
            return Err(arg(format!("a rule's scale is 0 to {RULE_LIMIT}, not {s}")));
        }
        g.has_scale = true;
        g.scale = s;
    }
    if let Some(a) = add {
        if !(-RULE_LIMIT..=RULE_LIMIT).contains(&a) {
            return Err(arg(format!("a rule's add is -{RULE_LIMIT} to {RULE_LIMIT}, not {a}")));
        }
        g.has_add = true;
        g.add = a as i32;
    }
    if let Some(m) = min {
        if !(lo..=RULE_LIMIT).contains(&m) {
            return Err(arg(format!("a rule's min is {lo} to {RULE_LIMIT}, not {m}")));
        }
        g.has_min = true;
        g.min = m as i32;
    }
    if let Some(m) = max {
        if !(lo..=RULE_LIMIT).contains(&m) {
            return Err(arg(format!("a rule's max is {lo} to {RULE_LIMIT}, not {m}")));
        }
        g.has_max = true;
        g.max = m as i32;
    }
    Ok(())
}

/// The event of the game's event table whose name hashes to `hex` (hex digits), `None` when no event has it.
fn event_of_hash(hex: &str) -> Option<String> {
    game_core::songs::event_of_hash(u32::from_str_radix(hex, 16).ok()?)
}

fn hash(s: &str) -> u32 {
    game_core::flags::hash(s.as_bytes())
}

impl Services {
    /// A rule kept for the calling mod: its handle. `per_mod`: the most of this kind a mod holds (`None`: no limit
    /// of its own), `all`: the most of every mod's.
    fn rule_add(
        &self,
        cx: &CallCx<'_>,
        rule: Rule,
        per_mod: Option<(usize, &str)>,
        all: (usize, &str),
        claim: Option<&str>,
    ) -> ApiResult<Handle> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        let kind = rule.kind();
        let first = {
            let r = self.rules.borrow();
            let mine = r.count(&id, kind);
            if let Some((n, why)) = per_mod
                && mine >= n
            {
                return Err(ApiError::limit(why.to_owned()));
            }
            if r.count_all(kind) >= all.0 {
                return Err(ApiError::limit(all.1.to_owned()));
            }
            mine == 0
        };
        // (the mod's first of a claimed kind: the claim, once)
        if first && let Some(c) = claim {
            self.claims.borrow_mut().take(main, id.as_str(), c)?;
        }
        let h = {
            let mut r = self.rules.borrow_mut();
            r.added += 1;
            let order = r.added;
            let h = r.rules.insert(&id, Entry { rule, order, live: LiveKey::default() });
            if h.is_some() {
                r.mark(kind);
            }
            h
        };
        let Some(h) = h else {
            if first && let Some(c) = claim {
                self.claims.borrow_mut().release(main, id.as_str(), c);
            }
            return Err(ApiError::limit("no room for another rule now"));
        };
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("a rule ({kind:?})"), move |s, main| {
            s.rule_drop(main, &owner, h);
        });
        if let Some(e) = self.rules.borrow_mut().rules.get_mut(&id, h) {
            e.live = live;
        }
        Ok(h)
    }

    /// A rule taken out: its live key; the kind's claim given back with its last.
    fn rule_drop(&self, main: &MainThread, id: &ModId, h: Handle) -> Option<LiveKey> {
        let (kind, live, last) = {
            let mut r = self.rules.borrow_mut();
            let e = r.rules.remove(id, h)?;
            let kind = e.rule.kind();
            r.mark(kind);
            (kind, e.live, r.count(id, kind) == 0)
        };
        let claim = match kind {
            Kind::Reward => Some(REWARD_CLAIM),
            Kind::Price => Some(PRICE_CLAIM),
            _ => None,
        };
        if last && let Some(c) = claim {
            self.claims.borrow_mut().release(main, id.as_str(), c);
        }
        Some(live)
    }

    /// The rules of a kind, running mods in load order, each mod's in the order added.
    fn rules_of(&self, kind: Kind) -> Vec<Rule> {
        let order = Rc::clone(&self.load_order.borrow());
        let r = self.rules.borrow();
        let mut out = Vec::new();
        for id in order.iter() {
            let mut mine: Vec<&Entry> =
                r.rules.iter().filter(|(_, o, e)| *o == id && e.rule.kind() == kind).map(|(_, _, e)| e).collect();
            mine.sort_by_key(|e| e.order);
            out.extend(mine.into_iter().map(|e| e.rule.clone()));
        }
        out
    }

    /// The rules' frame, after `update`: each changed kind's table made and published; the host's map for the rules
    /// that name one.
    pub(crate) fn rules_step(&mut self, _main: &MainThread) {
        {
            let r = self.rules.get_mut();
            if r.published.contains(&Kind::Reward) && game_core::rewards::given() != r.rewards_told {
                r.rewards_told = game_core::rewards::given();
                host_sys::log::info(&format!("script runtime: {} placements' drops rewarded so far", r.rewards_told));
            }
        }
        let dirty = std::mem::take(&mut self.rules.get_mut().dirty);
        let mut again = Vec::new();
        for kind in dirty {
            let rules = self.rules_of(kind);
            let r = self.rules.get_mut();
            if rules.is_empty() && !r.published.contains(&kind) {
                continue;
            }
            let ok = match kind {
                Kind::Life => {
                    let t: Vec<LifeRule> =
                        rules.iter().filter_map(|x| if let Rule::Life(l) = x { Some(*l) } else { None }).collect();
                    game_core::rules::life_set(&t).is_ok()
                }
                Kind::Reward => {
                    let drops: Vec<Reward> =
                        rules.iter().filter_map(|x| if let Rule::Reward(d) = x { Some(*d) } else { None }).collect();
                    let gifts: Vec<Gift> =
                        rules.iter().filter_map(|x| if let Rule::Gift(g) = x { Some(*g) } else { None }).collect();
                    // (the gifts' table only once a gift was ever added: a mod of drops alone publishes none)
                    let gifts_ok = if gifts.is_empty() && !r.gifts_published {
                        true
                    } else {
                        game_core::rewards::gifts_set(&gifts).is_ok()
                    };
                    if gifts_ok {
                        r.gifts_published = !gifts.is_empty();
                    }
                    game_core::rewards::set(&drops).is_ok() && gifts_ok
                }
                Kind::Skip => {
                    let mut names: Vec<String> = Vec::new();
                    for x in &rules {
                        if let Rule::Skip(n) = x
                            && !names.contains(n)
                        {
                            names.push(n.clone());
                        }
                    }
                    game_core::skips::set(&names).is_ok()
                }
                Kind::Price => {
                    let t: Vec<Price> = rules
                        .iter()
                        .filter_map(|x| if let Rule::Price { price, .. } = x { Some(*price) } else { None })
                        .collect();
                    game_core::rewards::prices_set(&t).is_ok()
                }
                Kind::Scale(k) => {
                    let t: Vec<game_core::rules::ScaleRule> =
                        rules.iter().filter_map(|x| if let Rule::Scale(_, s) = x { Some(*s) } else { None }).collect();
                    game_core::rules::scale_set(k, &t).is_ok()
                }
                Kind::Bottle => {
                    let t: Vec<Bottle> =
                        rules.iter().filter_map(|x| if let Rule::Bottle(b) = x { Some(*b) } else { None }).collect();
                    game_core::rewards::bottles_set(&t).is_ok()
                }
            };
            if ok {
                r.published.retain(|k| *k != kind);
                if !rules.is_empty() {
                    r.published.push(kind);
                }
            } else {
                // (not now, or out of memory: tried again next frame)
                again.push(kind);
            }
        }
        for k in again {
            self.rules.get_mut().mark(k);
        }
        let need = {
            let r = self.rules.get_mut();
            r.rules.iter().any(|(_, _, e)| e.rule.needs_map())
        };
        self.rules_map(need);
    }

    /// The host's map for the rules that name one: out of a load the current map, during one the map being loaded
    /// when the game has it, else none until the load ends; "" when no such rule runs.
    fn rules_map(&mut self, need: bool) {
        let r = self.rules.get_mut();
        if !need && !r.map_published {
            return;
        }
        let mut map = String::new();
        if need && let Some(mgr) = game_core::flags::GameData::current() {
            let current = game_core::state::map(mgr).unwrap_or_default();
            let loading = game_core::state::loading(mgr) == Some(true);
            let reserved =
                if loading { game_core::state::reserved_map(mgr).unwrap_or_default() } else { String::new() };
            if !loading {
                r.map_before = Some(current.clone());
            }
            map = game_core::rules::map_pick(loading, &reserved, &current, r.map_before.as_deref());
        }
        game_core::rules::map_set(&map);
        r.map_published = need;
    }
}

impl RulesApi for Services {
    fn remove(&self, cx: &mut CallCx<'_>, rule: Handle) -> ApiResult<bool> {
        let main = cx.main()?;
        match self.rule_drop(main, cx.mod_id, rule) {
            Some(live) => {
                self.live_end(live);
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

impl DamageRulesApi for Services {
    fn add(&self, cx: &mut CallCx<'_>, binding: DamageRulesBinding, rule: &DamageRule) -> ApiResult<Handle> {
        let mut g = LifeRule {
            side: if binding == DamageRulesBinding::RulesDamageTaken { Side::Taken } else { Side::Dealt },
            last: rule.last.unwrap_or(false),
            ..LifeRule::default()
        };
        life_amounts(&mut g, rule.scale, rule.add, rule.min, rule.max, 0)?;
        if let Some(w) = &rule.r#where {
            if let Some(t) = &w.target {
                if !word_ok(t, TYPE_MAX) {
                    return Err(arg(format!(
                        "a rule's where.target is an actor's type, a word of up to {TYPE_MAX} letters, digits and _ (as `Enemy_Octorok`)"
                    )));
                }
                g.has_target = true;
                g.target_hash = hash(t);
            }
            if let Some(k) = w.source_kind {
                g.has_source_kind = true;
                g.source_kind = if k == DamageSourceKind::Player { SourceKind::Player } else { SourceKind::Other };
            }
            if let Some(s) = &w.source {
                if s.r#type.as_deref().is_some_and(|t| !word_ok(t, TYPE_MAX))
                    || s.owner.as_deref().is_some_and(|t| !word_ok(t, TYPE_MAX))
                {
                    return Err(arg(format!(
                        "a rule's where.source.type and .owner are actors' types, words of up to {TYPE_MAX} letters, digits and _ (as `Enemy_Octorok`)"
                    )));
                }
                if let Some(t) = &s.r#type {
                    g.has_source_type = true;
                    g.source_type_hash = hash(t);
                }
                if let Some(o) = &s.owner {
                    g.has_source_owner = true;
                    g.source_owner_hash = hash(o);
                }
            }
            if let Some(d) = &w.damage {
                let bad = |v: Option<i64>| v.is_some_and(|v| !(0..=i64::from(i32::MAX)).contains(&v));
                if bad(d.min) || bad(d.max) {
                    return Err(arg("a rule's where.damage is a range of hits from 0, in quarter hearts"));
                }
                if let Some(m) = d.min {
                    g.has_damage_min = true;
                    g.damage_min = m as i32;
                }
                if let Some(m) = d.max {
                    g.has_damage_max = true;
                    g.damage_max = m as i32;
                }
            }
        }
        self.life_rule_add(cx, g)
    }
}

impl Services {
    fn life_rule_add(&self, cx: &CallCx<'_>, g: LifeRule) -> ApiResult<Handle> {
        let per = format!("a mod may have {RULES_PER_MOD} rules at once (remove one first)");
        let all = format!("the mods together have {RULES_MAX} rules: no more can be added now");
        self.rule_add(cx, Rule::Life(g), Some((RULES_PER_MOD, &per)), (RULES_MAX, &all), None)
    }

    fn scale_add(
        &self,
        cx: &CallCx<'_>,
        kind: ScaleKind,
        scale: f64,
        limit: f64,
        key: Option<u32>,
    ) -> ApiResult<Handle> {
        if !(0.0..=limit).contains(&scale) {
            return Err(arg(format!("a rule's scale is 0 to {limit}, not {scale}")));
        }
        let rule = game_core::rules::ScaleRule { scale, has_key: key.is_some(), key: key.unwrap_or(0) };
        let per = format!("a mod may have {SCALES_PER_MOD} heal, fall and rupee rules at once (remove one first)");
        // (the three kinds share one pool: counted together)
        let id = cx.mod_id;
        let all_kinds = ScaleKind::ALL.map(Kind::Scale);
        {
            let r = self.rules.borrow();
            let mine: usize = all_kinds.iter().map(|k| r.count(id, *k)).sum();
            let all: usize = all_kinds.iter().map(|k| r.count_all(*k)).sum();
            if mine >= SCALES_PER_MOD {
                return Err(ApiError::limit(per));
            }
            if all >= SCALES_MAX {
                return Err(ApiError::limit(format!(
                    "no room for another heal, fall or rupee rule now ({SCALES_MAX} at most)"
                )));
            }
        }
        self.rule_add(cx, Rule::Scale(kind, rule), None, (usize::MAX, ""), None)
    }
}

impl RulesActorLifeApi for Services {
    fn add(&self, cx: &mut CallCx<'_>, rule: &ActorLifeRule) -> ApiResult<Handle> {
        let mut g = LifeRule { side: Side::Spawn, ..LifeRule::default() };
        life_amounts(&mut g, rule.scale, rule.add, rule.min, rule.max, 1)?;
        if let Some(w) = &rule.r#where {
            if let Some(t) = &w.target {
                if !word_ok(t, TYPE_MAX) {
                    return Err(arg(format!(
                        "a rule's where.target is an actor's type, a word of up to {TYPE_MAX} letters, digits and _ (as `Enemy_Octorok`)"
                    )));
                }
                g.has_target = true;
                g.target_hash = hash(t);
            }
            if let Some(m) = &w.map {
                if !word_ok(m, 63) {
                    return Err(arg("an actor-life rule's where.map is a map's name (as state().map gives it)"));
                }
                g.has_map = true;
                g.map_hash = hash(m);
            }
            if let Some(p) = &w.placement {
                g.placement = placement_id(p).ok_or_else(|| {
                    arg("an actor-life rule's where.placement is a placement's id (16 hex digits, not all 0)")
                })?;
                g.has_placement = true;
            }
        }
        self.life_rule_add(cx, g)
    }
}

impl RulesRewardsApi for Services {
    fn add(&self, cx: &mut CallCx<'_>, rule: &RewardRule) -> ApiResult<Handle> {
        let shape = || arg("a reward is { where: { location } or { gives, map?, giver? }, give: { item } }");
        let w = rule.r#where.as_ref().ok_or_else(shape)?;
        let give = rule.give.as_ref().ok_or_else(shape)?;
        let item = give.item.as_deref().ok_or_else(shape)?;
        let gift = w.gives.is_some();
        if w.location.is_some() == gift || (!gift && (w.map.is_some() || w.giver.is_some())) {
            return Err(shape());
        }
        if !item_ok(item) {
            return Err(arg(format!(
                "a reward's give.item is an item by its actor's name (as Item_Bomb), up to {} bytes",
                game_core::layout::rewards::ITEM_CAP - 1
            )));
        }
        let r = if gift {
            let gives = w.gives.as_deref().unwrap_or_default();
            if !item_ok(gives) {
                return Err(arg("a reward's where.gives is an item by its actor's name (as Item_Melody_SariaSong)"));
            }
            let mut g = Gift {
                giver: 0,
                map: MapName::EMPTY,
                gives: ItemName::new(gives),
                item: ItemName::new(item),
                count: 0,
            };
            if let Some(m) = &w.map {
                if !word_ok(m, game_core::layout::rewards::MAP_CAP - 1) {
                    return Err(arg("a reward's where.map is a map's name (as state().map gives it)"));
                }
                g.map = MapName::new(m);
            }
            if let Some(gv) = &w.giver {
                g.giver = location_id(gv)
                    .ok_or_else(|| arg("a reward's where.giver is a placement's id (16 hex digits, not all 0)"))?;
            }
            if let Some(c) = give.count {
                let max = game_core::layout::rewards::GIFT_COUNT_MAX;
                if !(1..=i64::from(max)).contains(&c) {
                    return Err(arg(format!("a reward's give.count is 1 to {max}, not {c}")));
                }
                g.count = c as i32;
            }
            Rule::Gift(g)
        } else {
            if give.count.is_some() {
                return Err(arg(
                    "a reward's give.count is for an event's give (where.gives) only: a placement gives one of its item, so give a bundle item for more",
                ));
            }
            let id = w.location.as_deref().and_then(location_id).ok_or_else(|| {
                arg("a reward's where.location is a place as items.checked names it (map/id: the id 16 hex digits, not all 0), or its id alone")
            })?;
            Rule::Reward(Reward { id, item: ItemName::new(item) })
        };
        let max = game_core::layout::rewards::REWARDS_MAX;
        let per = format!("a mod may have {max} rewards at once (remove one first)");
        self.rule_add(cx, r, Some((max, &per)), (max, "no room for another reward now"), Some(REWARD_CLAIM))
    }
}

impl RulesSkipsApi for Services {
    fn add(&self, cx: &mut CallCx<'_>, rule: &SkipRule) -> ApiResult<Handle> {
        let cap = game_core::layout::skips::NAME_CAP;
        let e = rule.event.as_deref().unwrap_or_default();
        // (`#` and 8 hex digits: the event of that name hash in the game's event table, a name a mod need not spell;
        // one the table lacks stays as given, a skip no event's name matches)
        let by_hash = e.strip_prefix('#').filter(|h| h.len() == 8 && h.bytes().all(|c| c.is_ascii_hexdigit()));
        if by_hash.is_none() && !word_ok(e, cap - 1) {
            return Err(arg(format!(
                "a skip is {{ event }}: the event's name, 1 to {} letters, digits and _ (or # and its name's hash, 8 hex digits)",
                cap - 1
            )));
        }
        let named = by_hash.map_or_else(
            || e.to_owned(),
            |hex| {
                event_of_hash(hex).unwrap_or_else(|| {
                    host_sys::log::warn(&format!("rules.skips: no event of the game's event table has the hash {e}"));
                    e.to_owned()
                })
            },
        );
        let per = format!("a mod may skip {SKIPS_PER_MOD} events at once (remove one first)");
        let all = format!(
            "no room for another skip now ({} skips at most, every mod's)",
            game_core::layout::skips::SKIPS_MAX
        );
        self.rule_add(
            cx,
            Rule::Skip(named),
            Some((SKIPS_PER_MOD, &per)),
            (game_core::layout::skips::SKIPS_MAX, &all),
            None,
        )
    }
}

impl RulesPricesApi for Services {
    fn add(&self, cx: &mut CallCx<'_>, rule: &PriceRule) -> ApiResult<Handle> {
        let shape = || arg("a price is { where: { item?, map?, giver? } (one of them at least), price }");
        let w = rule.r#where.as_ref().ok_or_else(shape)?;
        let price = rule.price.ok_or_else(shape)?;
        if w.item.is_none() && w.map.is_none() && w.giver.is_none() {
            return Err(shape());
        }
        let max = game_core::layout::rewards::PRICE_MAX;
        if !(0..=i64::from(max)).contains(&price) {
            return Err(arg(format!("a price is 0 to {max} rupees, not {price}")));
        }
        let mut p = Price { item: ItemName::EMPTY, map: 0, price: price as u32, giver: 0 };
        if let Some(i) = &w.item {
            if !item_ok(i) {
                return Err(arg("a price's where.item is an item by its actor's name (as Item_Shield_GreatTree)"));
            }
            p.item = ItemName::new(i);
        }
        if let Some(m) = &w.map {
            if !word_ok(m, 63) {
                return Err(arg("a price's where.map is a map's name (as state().map gives it)"));
            }
            p.map = hash(m);
        }
        if let Some(g) = &w.giver {
            p.giver = placement_id(g)
                .ok_or_else(|| arg("a price's where.giver is a placement's id (16 hex digits, not all 0)"))?;
        }
        let n = game_core::layout::rewards::PRICES_MAX;
        let per = format!("a mod may have {n} prices at once (remove one first)");
        self.rule_add(
            cx,
            Rule::Price { price: p, has_map: w.map.is_some() },
            Some((n, &per)),
            (n, "no room for another price now"),
            Some(PRICE_CLAIM),
        )
    }
}

impl RulesHealsApi for Services {
    fn add(&self, cx: &mut CallCx<'_>, rule: &ScaleRule) -> ApiResult<Handle> {
        let s = rule.scale.ok_or_else(|| arg("a heal rule is { scale }"))?;
        self.scale_add(cx, ScaleKind::Heal, s, 100.0, None)
    }
}

impl RulesFallsApi for Services {
    fn add(&self, cx: &mut CallCx<'_>, rule: &ScaleRule) -> ApiResult<Handle> {
        let s = rule.scale.ok_or_else(|| arg("a fall rule is { scale }"))?;
        self.scale_add(cx, ScaleKind::Fall, s, 100.0, None)
    }
}

impl RulesRupeesApi for Services {
    fn add(&self, cx: &mut CallCx<'_>, rule: &RupeeRule) -> ApiResult<Handle> {
        let s = rule.scale.ok_or_else(|| arg("a rupee rule is { scale, where?: { reason? } }"))?;
        let key = match rule.r#where.as_ref().and_then(|w| w.reason) {
            None => None,
            // (the game's number of the reason: the site compares the pouch's add's own)
            Some(r) => Some(super::items::reason_game_value(r).ok_or_else(|| {
                arg("a rupee rule's where.reason is a reason the pouch's add gives (not learned or unknown)")
            })?),
        };
        self.scale_add(cx, ScaleKind::Rupees, s, 10.0, key)
    }
}

impl RulesBottlesApi for Services {
    fn add(&self, cx: &mut CallCx<'_>, rule: &BottleRule) -> ApiResult<Handle> {
        let shape = || arg("a bottle rule is { where: { gives }, give: { item } }: contents by their pouch names");
        let gives = rule.r#where.as_ref().and_then(|w| w.gives.as_deref()).ok_or_else(shape)?;
        let item = rule.give.as_ref().and_then(|g| g.item.as_deref()).ok_or_else(shape)?;
        if !item_ok(gives) || !item_ok(item) {
            return Err(shape());
        }
        let per = format!("a mod may have {BOTTLES_PER_MOD} bottle rules at once (remove one first)");
        let max = game_core::layout::rewards::BOTTLES_MAX;
        self.rule_add(
            cx,
            Rule::Bottle(Bottle { gives: ItemName::new(gives), item: ItemName::new(item) }),
            Some((BOTTLES_PER_MOD, &per)),
            (max, "no room for another bottle rule now"),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_and_placements_read_as_the_game_names_them() {
        assert_eq!(location_id("Field_Overworld/00000000000000ff"), Some(0xff));
        assert_eq!(location_id("00000000000000ff"), Some(0xff));
        assert_eq!(location_id("0000000000000000"), None);
        assert_eq!(location_id("bad map/00000000000000ff"), None);
        assert_eq!(placement_id("0x00000000000000Ab"), Some(0xab));
        assert_eq!(placement_id("12"), None);
    }

    #[test]
    fn life_amounts_are_held_to_their_limits() {
        let mut g = LifeRule::default();
        assert!(life_amounts(&mut g, Some(2.0), Some(-3), Some(0), Some(10), 0).is_ok());
        assert!(g.has_scale && g.add == -3 && g.max == 10);
        assert!(life_amounts(&mut g, Some(1001.0), None, None, None, 0).is_err());
        assert!(life_amounts(&mut g, None, None, Some(0), None, 1).is_err(), "an actor's life is at least 1");
    }
}
