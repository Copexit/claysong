//! The data rules over a table (the `[[table]]`s of game/sites/sites.toml): the mods' damage, actor-life, scale,
//! reward, price and bottle rules, the actors' queued writes, binds, holds, poses and animations, the query answers and the lit bombs
//! (docs/dev/reference/hooks.md#inline-data-rules). Each is the C era's template (nx2/hooks.py's `LIFE_RULES`,
//! `TABLE_CALL` and `TABLE_ANSWER`) as statements: one relaxed load of the table's pointer while no table is
//! published; while one is, the table's reader count around a call of the game side's function for it
//! (game/crates/longshot-game's tables.rs), handed the context, the table and the rule's registers.
//!
//! The count is entered and left as `hos_table_enter` and `hos_table_leave` do (game-sites' `rules`): a sequentially
//! consistent add of 1, then a sequentially consistent load of the pointer; after the call, a release add of -1.

use crate::code::{Arg, Cond, Expr, Stmt};
use mir::{Callee, Global, Loc, Order, Pred, Rmw, Type};
use sites::{Hook, Placed, RegClass, Rule};

/// One argument of the game side's function, after the context and the table.
#[derive(Clone, Copy)]
enum Param {
    /// An X register's whole value (a `uint64_t`), by its argument's name.
    X(&'static str),
    /// A W register's value (`(uint32_t)c->x[n]`), by its argument's name.
    W(&'static str),
    /// A `uint32_t` 0 (`scale_rules`' kind: the table is one kind's already).
    Zero,
}

/// A rule's template: the game side's function, its arguments, and the W argument its answer is written to (none:
/// the function answers nothing, `TABLE_CALL`).
struct Template {
    function: &'static str,
    params: &'static [Param],
    answer: Option<&'static str>,
}

fn template(rule: Rule) -> Template {
    use Param::{W, X, Zero};
    let (function, params, answer): (_, &'static [Param], _) = match rule {
        Rule::LifeRulesHit => {
            ("hos_rules_life", &[X("target"), X("life"), W("old"), W("next"), W("hit")], Some("next"))
        }
        Rule::ActorWrites => ("hos_actor_writes", &[X("actor")], None),
        Rule::ActorBinds => ("hos_actor_binds", &[X("actor")], None),
        Rule::ActorHold => ("hos_actor_hold", &[X("actor")], None),
        Rule::SkeletonPose => ("hos_actor_pose", &[X("skeleton")], None),
        Rule::ActorAnimate => ("hos_actor_animate", &[X("actor")], None),
        Rule::AnimAdvance => ("hos_anim_advance", &[X("controller")], None),
        Rule::ActorLights => ("hos_actor_lights", &[X("slot"), W("state")], Some("state")),
        Rule::SpawnRulesMax => ("hos_rules_spawn_max", &[X("target"), X("cell"), W("value")], Some("value")),
        Rule::SpawnRulesLife => ("hos_rules_spawn_life", &[X("target"), X("cell"), W("value")], Some("value")),
        Rule::QueryAnswer => ("hos_query_answer", &[X("node"), W("answer")], Some("answer")),
        Rule::RewardRulesDrop => ("hos_rewards_drop", &[X("drop"), X("info")], None),
        Rule::RewardRulesGift => ("hos_rewards_gift", &[X("frame"), X("node")], None),
        Rule::RewardRulesCount => ("hos_rewards_gift_count", &[X("frame"), W("count")], Some("count")),
        Rule::PriceRules => ("hos_rules_price", &[X("node"), X("shop"), X("at"), W("price")], Some("price")),
        Rule::ScaleRules => ("hos_rules_scale", &[Zero, W("value")], Some("value")),
        Rule::ScaleRulesBy => ("hos_rules_scale", &[W("key"), W("value")], Some("value")),
        Rule::BottleRules => ("hos_rules_bottle", &[W("content")], Some("content")),
        Rule::MulF32 | Rule::ScaleF32 | Rule::NoteU64 => unreachable!("{}: a rule over a value", rule.name()),
    };
    Template { function, params, answer }
}

/// The register of the rule's argument of this name and class.
fn reg(p: &Placed, name: &str, class: RegClass) -> u8 {
    p.args
        .iter()
        .find(|a| a.name.as_deref() == Some(name) && a.class == class)
        .map(|a| a.reg)
        .unwrap_or_else(|| panic!("{}: the table's check gives a rule its arguments ({name})", p.name))
}

/// W`n`'s value: X`n`'s low 32 bits.
fn w(n: u8) -> Expr {
    Expr::x(n).trunc(Type::I32)
}

/// The code of a rule over a table at a placed site: `symbol` the table's pointer (its `[[table]]`'s symbol).
pub(crate) fn code(p: &Placed, rule: Rule, symbol: &str) -> Vec<Stmt> {
    let Hook::Rule { value, .. } = &p.hook else { unreachable!("{}: a rule's code for a callback site", p.name) };
    let Template { function, params, answer } = template(rule);
    let table = Global::new(symbol);
    let readers = Global::new(sites::table_readers(value));

    // (off: the pointer's relaxed load and a branch; the life rule tests first that the write lowers the life, as the
    // game writes every actor's life each frame, most frames unchanged)
    let mut gate = Cond::test(Pred::Ne, Expr::GlobalAtomic(table.clone(), Type::I64, Order::Relaxed), Expr::k64(0));
    if rule == Rule::LifeRulesHit {
        let lower = Cond::test(Pred::Ult, w(reg(p, "next", RegClass::W)), w(reg(p, "old", RegClass::W)));
        gate = lower.and(gate);
    }

    // (the table the count protects, loaded once: its value is used in this block alone, so the call is made with it
    // whatever it is, and a null table (unpublished since the first load) is the game side's to answer as off: its
    // functions answer the game's value and do nothing for one; the register keeps its value then all the same)
    let t = Expr::Var(0);
    let mut args = vec![Arg::Ctx, Arg::Value(t.clone())];
    args.extend(params.iter().map(|a| {
        Arg::Value(match *a {
            Param::X(name) => Expr::x(reg(p, name, RegClass::X)),
            Param::W(name) => w(reg(p, name, RegClass::W)),
            Param::Zero => Expr::k32(0),
        })
    }));
    let callee = Callee::Named(function.into());
    let work = match answer {
        // (`c->x[out] = (uint64_t)fn(...)`: the answer's 32 bits, zero-extended)
        Some(out) => {
            let n = reg(p, out, RegClass::W);
            let answered = Expr::Call(callee, args, Type::I32).zext(Type::I64);
            Stmt::Set(Loc::X(n), t.cmp(Pred::Ne, Expr::k64(0)).select(answered, Expr::x(n)))
        }
        None => Stmt::Call(callee, args, None),
    };
    let on = vec![
        Stmt::GlobalRmw(readers.clone(), Rmw::Add, Expr::k32(1), Order::SeqCst),
        Stmt::Let(0, Expr::GlobalAtomic(table, Type::I64, Order::SeqCst)),
        work,
        Stmt::GlobalRmw(readers, Rmw::Add, Expr::k32(u32::MAX), Order::Release),
    ];
    vec![Stmt::If(gate, on, vec![])]
}

#[cfg(test)]
mod tests;
