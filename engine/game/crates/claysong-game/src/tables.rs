//! The functions the lifted code's inline sites call while a mod's table is published (the `[[table]]`s of
//! `game/sites/sites.toml`): each is handed the table pointer the site loaded, casts it back to the `game-core` table it was
//! published as, and calls `game-core`'s safe function. A null table (none published) leaves the game's own value.
//!
//! The C names and arguments are the ones the inline sites were written against (host/game/rules.h, rewards.h,
//! actors.h, queries.h on the mod API's branch).

use core::ffi::c_void;

use game_core::actors::{LightTable, WriteTable};
use game_core::anim::{OpTable, RateTable};
use game_core::attach::BindTable;
use game_core::pose::{HoldTable, PoseTable};
use game_core::queries::AnswerTable;
use game_core::rewards::{BottleTable, GiftTable, PriceTable, RewardTable};
use game_core::rules::{LifeTable, ScaleTable, SpawnTable};
use guest::{Ctx, GuestCtx};

/// The table a site handed over, as the `T` it was published as; `None` for a null one.
///
/// # Safety
///
/// `table` is null or the pointer `game-core` published for this site's table, of type `T`; the publisher keeps it alive
/// while any site can still hold it (readers are counted, retired tables reclaimed after them: `game-sites`).
unsafe fn table<'a, T>(table: *const c_void) -> Option<&'a T> {
    // SAFETY: as the caller promises.
    unsafe { table.cast::<T>().as_ref() }
}

/// `rules.lifeHit`: the life to write (`next` as the game had it unless a damage rule applies).
///
/// # Safety
///
/// `t` is null or the [`LifeTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_rules_life(
    _c: *mut Ctx,
    t: *const c_void,
    target: u64,
    life: u64,
    old: u32,
    next: u32,
    hit: u32,
) -> u32 {
    // SAFETY: the site hands the published rules.life table.
    match unsafe { table::<LifeTable>(t) } {
        Some(t) => game_core::rules::life(t, target, life, old, next, hit),
        None => next,
    }
}

/// The hit after the rules, for Damage taken's scale.
#[unsafe(no_mangle)]
pub extern "C" fn hos_rules_hit(target: u64, old: u32, hit: u32) -> u32 {
    game_core::rules::hit(target, old, hit)
}

/// `rules.lifeInitMax`: the maximum life to store.
///
/// # Safety
///
/// `t` is null or the [`SpawnTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_rules_spawn_max(
    _c: *mut Ctx,
    t: *const c_void,
    target: u64,
    cell: u64,
    value: u32,
) -> u32 {
    // SAFETY: the site hands the published rules.spawn table.
    match unsafe { table::<SpawnTable>(t) } {
        Some(t) => game_core::rules::spawn_max(t, target, cell, value),
        None => value,
    }
}

/// `rules.lifeInit`: the life to store (the table is not read: the maximum's site noted the answer).
#[unsafe(no_mangle)]
pub extern "C" fn hos_rules_spawn_life(_c: *mut Ctx, _t: *const c_void, target: u64, cell: u64, value: u32) -> u32 {
    game_core::rules::spawn_life(target, cell, value)
}

/// `rules.heal`, `rules.fall`, `rules.rupees`: the amount to keep.
///
/// # Safety
///
/// `t` is null or the [`ScaleTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_rules_scale(_c: *mut Ctx, t: *const c_void, key: u32, value: u32) -> u32 {
    // SAFETY: the site hands its kind's published scale table.
    match unsafe { table::<ScaleTable>(t) } {
        Some(t) => game_core::rules::scale(t, key, value),
        None => value,
    }
}

/// `rules.price`, `rules.priceOther`: the price a shop asks.
///
/// # Safety
///
/// `t` is null or the [`PriceTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_rules_price(
    _c: *mut Ctx,
    t: *const c_void,
    node: u64,
    shop: u64,
    at: u64,
    price: u32,
) -> u32 {
    // SAFETY: the site hands the published rules.prices table.
    match unsafe { table::<PriceTable>(t) } {
        Some(t) => game_core::rewards::price(t, node, shop, at, price),
        None => price,
    }
}

/// `rules.bottle`: the content to fill a bottle with.
///
/// # Safety
///
/// `t` is null or the [`BottleTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_rules_bottle(_c: *mut Ctx, t: *const c_void, content: u32) -> u32 {
    // SAFETY: the site hands the published rules.bottles table.
    match unsafe { table::<BottleTable>(t) } {
        Some(t) => game_core::rewards::bottle(t, content),
        None => content,
    }
}

/// `rewards.drop`, `rewards.dropOther`: what a placement gives, written over the drop's name.
///
/// # Safety
///
/// `t` is null or the [`RewardTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_rewards_drop(_c: *mut Ctx, t: *const c_void, drop: u64, info: u64) {
    // SAFETY: the site hands the published rewards.drop table.
    if let Some(t) = unsafe { table::<RewardTable>(t) } {
        game_core::rewards::drop(t, drop, info);
    }
}

/// `rewards.gift`: what an event gives.
///
/// # Safety
///
/// `t` is null or the [`GiftTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_rewards_gift(_c: *mut Ctx, t: *const c_void, frame: u64, node: u64) {
    // SAFETY: the site hands the published rewards.gift table.
    if let Some(t) = unsafe { table::<GiftTable>(t) } {
        game_core::rewards::gift(t, frame, node);
    }
}

/// `rewards.giftCount`: the count of the gift `rewards.gift` wrote for this frame (the table is not read).
#[unsafe(no_mangle)]
pub extern "C" fn hos_rewards_gift_count(_c: *mut Ctx, _t: *const c_void, frame: u64, count: u32) -> u32 {
    game_core::rewards::gift_count(frame, count)
}

/// `actors.write`: the mods' pending writes to this actor, made the game's own way on this thread.
///
/// # Safety
///
/// `t` is null or the [`WriteTable`] `game-core` published for this site, kept alive while the site can hold it; `c`
/// is null or the calling site's own live context.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_actor_writes(c: *mut Ctx, t: *const c_void, actor: u64) {
    // SAFETY: the site hands the published actors.writes table, and its own live context.
    let (Some(t), Some(mut g)) = (unsafe { table::<WriteTable>(t) }, unsafe { GuestCtx::from_raw(c) }) else { return };
    game_core::actors::site_writes(&mut g, t, actor);
}

/// `actors.bind`: the mods' attachments asked for this actor, at the entry of its frame.
///
/// # Safety
///
/// `t` is null or the [`BindTable`] `game-core` published for this site, kept alive while the site can hold it; `c`
/// is null or the calling site's own live context.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_actor_binds(c: *mut Ctx, t: *const c_void, actor: u64) {
    // SAFETY: the site hands the published actors.binds table, and its own live context.
    let (Some(t), Some(mut g)) = (unsafe { table::<BindTable>(t) }, unsafe { GuestCtx::from_raw(c) }) else { return };
    game_core::attach::site_binds(&mut g, t, actor);
}

/// `actors.animate`: the mods' animation plays and variables asked for this actor, made the game's own way on this thread.
///
/// # Safety
///
/// `t` is null or the [`OpTable`] `game-core` published for this site, kept alive while the site can hold it; `c` is
/// null or the calling site's own live context.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_actor_animate(c: *mut Ctx, t: *const c_void, actor: u64) {
    // SAFETY: the site hands the published actors.animOps table, and its own live context.
    let (Some(t), Some(mut g)) = (unsafe { table::<OpTable>(t) }, unsafe { GuestCtx::from_raw(c) }) else { return };
    game_core::anim::site_animate(&mut g, t, actor);
}

/// `actors.animAdvance`: the mods' held slot speeds written in the controller's slots before it advances them.
///
/// # Safety
///
/// `t` is null or the [`RateTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_anim_advance(_c: *mut Ctx, t: *const c_void, controller: u64) {
    // SAFETY: the site hands the published actors.animRates table.
    if let Some(t) = unsafe { table::<RateTable>(t) } {
        game_core::anim::site_advance(t, controller);
    }
}

/// `actors.hold`: a held actor's update skipped this frame, right after the game rebuilt its frame flags.
///
/// # Safety
///
/// `t` is null or the [`HoldTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_actor_hold(_c: *mut Ctx, t: *const c_void, actor: u64) {
    // SAFETY: the site hands the published actors.holds table.
    if let Some(t) = unsafe { table::<HoldTable>(t) } {
        game_core::pose::site_hold(t, actor);
    }
}

/// `actors.pose`: the mods' poses written in a skeleton's local transforms, before it makes its world matrices.
///
/// # Safety
///
/// `t` is null or the [`PoseTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_actor_pose(_c: *mut Ctx, t: *const c_void, skeleton: u64) {
    // SAFETY: the site hands the published actors.poses table.
    if let Some(t) = unsafe { table::<PoseTable>(t) } {
        game_core::pose::site_pose(t, skeleton);
    }
}

/// `actors.light`: a lit bomb's answer to QueryShootableGetState.
///
/// # Safety
///
/// `t` is null or the [`LightTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_actor_lights(_c: *mut Ctx, t: *const c_void, slot: u64, state: u32) -> u32 {
    // SAFETY: the site hands the published actors.lights table.
    match unsafe { table::<LightTable>(t) } {
        Some(t) => game_core::actors::site_lights(t, slot, state),
        None => state,
    }
}

/// `actors.answers.*`: a mod's answer to a behaviour-tree query, at the query's store.
///
/// # Safety
///
/// `t` is null or the [`AnswerTable`] `game-core` published for this site, kept alive while the site can hold it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_query_answer(_c: *mut Ctx, t: *const c_void, node: u64, answer: u32) -> u32 {
    // SAFETY: the site hands its query's published answers table.
    match unsafe { table::<AnswerTable>(t) } {
        Some(t) => game_core::queries::site_answer(t, node, answer),
        None => answer,
    }
}
