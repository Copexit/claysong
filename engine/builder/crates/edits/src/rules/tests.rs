//! The rules over a table, lowered: each one's code at a made-up site with the C era's registers (nothing of the
//! game's), written into a function that verifies, and read back from its IR.

use super::*;
use crate::code::{Emit, Target, emit};
use crate::site::{self, SiteCode};
use mir::{BlockId, Cast, Edge, Function, HostArg, Op, Term, Value};
use sites::Point;

const ENTRY: u64 = 0x8000_0000;
const PC: u64 = 0x8000_0010;

/// A function builder with no guest instruction of its own: a rule's code is all it gets.
struct Bare(Function);

impl Emit for Bare {
    type Error = std::convert::Infallible;
    fn func(&mut self) -> &mut Function {
        &mut self.0
    }
    fn guest_block(&self) -> u64 {
        PC
    }
    fn edge(&mut self, to: Target) -> Edge {
        unreachable!("a rule goes nowhere: {to:?}")
    }
    fn insn(&mut self, _: BlockId) -> Result<(), Self::Error> {
        unreachable!("a rule keeps no instruction")
    }
}

fn placed(rule: Rule, value: &str, args: &[&str]) -> Placed {
    let name = format!("t.{}", rule.name());
    Placed {
        ident: sites::ident(&name),
        name,
        entry: ENTRY,
        point: Point::Before { pc: PC },
        hook: Hook::Rule { rule, value: value.into(), symbol: format!("hos_{}_table", sites::ident(value)) },
        args: args.iter().map(|a| sites::Arg::parse(a).unwrap()).collect(),
        holders: vec![ENTRY],
    }
}

/// The site's code, written into a function that verifies.
fn lowered(p: &Placed) -> Function {
    let SiteCode::Before(pc, code) = site::code(p, |_| false) else { panic!("{}: not before its instruction", p.name) };
    assert_eq!(pc, PC);
    let mut e = Bare(Function::new(ENTRY));
    let start = e.0.start;
    let Ok(end) = emit(&mut e, start, &code);
    e.0.terminate(end.expect("a rule's code goes on after it"), Term::Return);
    e.0.verify().unwrap_or_else(|err| panic!("{}: {err:?}\n{}", p.name, e.0));
    e.0
}

/// Each block's values and their ops, in the blocks' order.
fn blocks(f: &Function) -> Vec<Vec<(Value, &Op)>> {
    f.blocks().map(|(_, b)| b.insts.iter().map(|&v| (v, &f.inst(v).op)).collect()).collect()
}

/// What an argument after the context and the table is: `xN`, `wN` (X`N`'s low 32 bits) or `0` (a `uint32_t`).
fn what(f: &Function, v: Value) -> String {
    match &f.inst(v).op {
        Op::Get(mir::Loc::X(n)) => format!("x{n}"),
        Op::Cast(Cast::Trunc, mir::Type::I32, x) => match f.inst(*x).op {
            Op::Get(mir::Loc::X(n)) => format!("w{n}"),
            ref other => panic!("a truncation of {other}"),
        },
        Op::Const { ty: mir::Type::I32, value: 0 } => "0".into(),
        other => panic!("an argument {other}"),
    }
}

/// A rule over a table, as the C era's table has it at its first site: its value, its arguments, the game side's
/// function, that function's arguments after the context and the table, and the W register it answers.
struct Case {
    rule: Rule,
    value: &'static str,
    args: &'static [&'static str],
    function: &'static str,
    passes: &'static [&'static str],
    answers: Option<u8>,
}

const CASES: &[Case] = &[
    Case {
        rule: Rule::LifeRulesHit,
        value: "rules.life",
        args: &["x19:ptr:target", "x13:ptr:life", "w11:u32:old", "w12:u32:next", "w9:u32:hit"],
        function: "hos_rules_life",
        passes: &["x19", "x13", "w11", "w12", "w9"],
        answers: Some(12),
    },
    Case {
        rule: Rule::SpawnRulesMax,
        value: "rules.spawn",
        args: &["x19:ptr:target", "x9:ptr:cell", "w8:u32:value"],
        function: "hos_rules_spawn_max",
        passes: &["x19", "x9", "w8"],
        answers: Some(8),
    },
    Case {
        rule: Rule::SpawnRulesLife,
        value: "rules.spawn",
        args: &["x19:ptr:target", "x9:ptr:cell", "w8:u32:value"],
        function: "hos_rules_spawn_life",
        passes: &["x19", "x9", "w8"],
        answers: Some(8),
    },
    Case {
        rule: Rule::ActorWrites,
        value: "actors.writes",
        args: &["x0:ptr:actor"],
        function: "hos_actor_writes",
        passes: &["x0"],
        answers: None,
    },
    Case {
        rule: Rule::ActorBinds,
        value: "actors.binds",
        args: &["x0:ptr:actor"],
        function: "hos_actor_binds",
        passes: &["x0"],
        answers: None,
    },
    Case {
        rule: Rule::ActorHold,
        value: "actors.holds",
        args: &["x19:ptr:actor"],
        function: "hos_actor_hold",
        passes: &["x19"],
        answers: None,
    },
    Case {
        rule: Rule::SkeletonPose,
        value: "actors.poses",
        args: &["x0:ptr:skeleton"],
        function: "hos_actor_pose",
        passes: &["x0"],
        answers: None,
    },
    Case {
        rule: Rule::ActorAnimate,
        value: "actors.animOps",
        args: &["x0:ptr:actor"],
        function: "hos_actor_animate",
        passes: &["x0"],
        answers: None,
    },
    Case {
        rule: Rule::AnimAdvance,
        value: "actors.animRates",
        args: &["x0:ptr:controller"],
        function: "hos_anim_advance",
        passes: &["x0"],
        answers: None,
    },
    Case {
        rule: Rule::QueryAnswer,
        value: "actors.answers.isDead",
        args: &["x0:ptr:node", "w21:u32:answer"],
        function: "hos_query_answer",
        passes: &["x0", "w21"],
        answers: Some(21),
    },
    Case {
        rule: Rule::ActorLights,
        value: "actors.lights",
        args: &["x0:ptr:slot", "w19:u32:state"],
        function: "hos_actor_lights",
        passes: &["x0", "w19"],
        answers: Some(19),
    },
    Case {
        rule: Rule::RewardRulesDrop,
        value: "rewards.drop",
        args: &["x24:ptr:drop", "x22:ptr:info"],
        function: "hos_rewards_drop",
        passes: &["x24", "x22"],
        answers: None,
    },
    Case {
        rule: Rule::RewardRulesGift,
        value: "rewards.gift",
        args: &["x29:ptr:frame", "x19:ptr:node"],
        function: "hos_rewards_gift",
        passes: &["x29", "x19"],
        answers: None,
    },
    Case {
        rule: Rule::RewardRulesCount,
        value: "rewards.gift",
        args: &["x29:ptr:frame", "w3:u32:count"],
        function: "hos_rewards_gift_count",
        passes: &["x29", "w3"],
        answers: Some(3),
    },
    Case {
        rule: Rule::PriceRules,
        value: "rules.prices",
        args: &["x21:ptr:node", "x22:ptr:shop", "x25:u64:at", "w0:u32:price"],
        function: "hos_rules_price",
        passes: &["x21", "x22", "x25", "w0"],
        answers: Some(0),
    },
    Case {
        rule: Rule::ScaleRules,
        value: "rules.heals",
        args: &["w8:u32:value"],
        function: "hos_rules_scale",
        passes: &["0", "w8"],
        answers: Some(8),
    },
    Case {
        rule: Rule::ScaleRulesBy,
        value: "rules.rupees",
        args: &["w28:u32:value", "w24:u32:key"],
        function: "hos_rules_scale",
        passes: &["w24", "w28"],
        answers: Some(28),
    },
    Case {
        rule: Rule::BottleRules,
        value: "rules.bottles",
        args: &["w2:u32:content"],
        function: "hos_rules_bottle",
        passes: &["w2"],
        answers: Some(2),
    },
];

#[test]
fn every_rule_over_a_table_has_a_case() {
    let mut want: Vec<&str> = Rule::ALL.iter().filter(|r| r.reads_table()).map(|r| r.name()).collect();
    let mut have: Vec<&str> = CASES.iter().map(|c| c.rule.name()).collect();
    want.sort_unstable();
    have.sort_unstable();
    assert_eq!(have, want);
}

#[test]
fn each_rule_calls_its_function_inside_the_table_s_reader_count() {
    for c in CASES {
        let p = placed(c.rule, c.value, c.args);
        let f = lowered(&p);
        let name = c.rule.name();
        let table = format!("hos_{}_table", sites::ident(c.value));
        let readers = format!("hos_table_readers_{}", sites::ident(c.value));
        let bs = blocks(&f);

        // (off: the pointer's relaxed load, the only host access before the branch to the counted code)
        let relaxed: Vec<usize> = (0..bs.len())
            .filter(|&i| {
                bs[i].iter().any(|(_, op)| {
                    matches!(op, Op::HostAtomicLoad { global, ty: mir::Type::I64, order: mir::Order::Relaxed }
                        if global.symbol == table)
                })
            })
            .collect();
        assert_eq!(relaxed.len(), 1, "{name}: one relaxed load of the pointer\n{f}");

        // (on: the count's add, the pointer's load, the call and the count's release, in that order in one block)
        let on: Vec<&Vec<(Value, &Op)>> =
            bs.iter().filter(|b| b.iter().any(|(_, op)| matches!(op, Op::HostRmw { .. }))).collect();
        assert_eq!(on.len(), 1, "{name}: the count is entered and left in one block\n{f}");
        let on = on[0];
        let host: Vec<&(Value, &Op)> = on
            .iter()
            .filter(|(_, op)| {
                matches!(op, Op::HostRmw { .. } | Op::HostAtomicLoad { .. } | Op::HostCall { .. } | Op::HostLoad { .. })
            })
            .collect();
        assert_eq!(host.len(), 4, "{name}: the add, the load, the call, the release\n{f}");
        let enter = matches!(host[0].1, Op::HostRmw { global, op: Rmw::Add, value, order: Order::SeqCst }
            if global.symbol == readers && matches!(f.inst(*value).op, Op::Const { ty: mir::Type::I32, value: 1 }));
        assert!(enter, "{name}: the count entered, sequentially consistent\n{f}");
        let (t, load) = *host[1];
        assert!(
            matches!(load, Op::HostAtomicLoad { global, ty: mir::Type::I64, order: Order::SeqCst } if global.symbol == table),
            "{name}: the pointer loaded once more, sequentially consistent\n{f}"
        );
        let (called, Op::HostCall { callee: Callee::Named(function), args, ret }) = *host[2] else {
            panic!("{name}: the call third\n{f}")
        };
        assert_eq!(function, c.function, "{name}");
        assert_eq!(args[..2], [HostArg::Ctx, HostArg::Value(t)], "{name}: the context and the counted load's table");
        let passes: Vec<String> = args[2..]
            .iter()
            .map(|a| match a {
                HostArg::Value(v) => what(&f, *v),
                other => panic!("{name}: an argument {other:?}"),
            })
            .collect();
        assert_eq!(passes, c.passes, "{name}");
        let leave = matches!(host[3].1, Op::HostRmw { global, op: Rmw::Add, value, order: Order::Release }
            if global.symbol == readers
                && matches!(f.inst(*value).op, Op::Const { ty: mir::Type::I32, value: 0xffff_ffff }));
        assert!(leave, "{name}: the count left, a release\n{f}");

        // (an answer: its 32 bits zero-extended into its X register while the table was there, else the register kept)
        let sets: Vec<(u8, Value)> = f
            .blocks()
            .flat_map(|(_, b)| b.insts.iter().map(|&v| &f.inst(v).op))
            .filter_map(|op| match op {
                Op::Set(mir::Loc::X(n), x) => Some((*n, *x)),
                _ => None,
            })
            .collect();
        match c.answers {
            None => {
                assert_eq!(*ret, None, "{name}: answers nothing");
                assert!(sets.is_empty(), "{name}: sets no register\n{f}");
            }
            Some(n) => {
                assert_eq!(*ret, Some(mir::Type::I32), "{name}: a uint32_t");
                let [(out, x)] = sets[..] else { panic!("{name}: one register set\n{f}") };
                assert_eq!(out, n, "{name}");
                let Op::Select(cond, answered, kept) = f.inst(x).op else { panic!("{name}: a select\n{f}") };
                assert!(
                    matches!(f.inst(cond).op, Op::Cmp(Pred::Ne, a, _) if a == t),
                    "{name}: the answer while the table is not null\n{f}"
                );
                assert!(
                    matches!(f.inst(answered).op, Op::Cast(Cast::Zext, mir::Type::I64, a) if a == called),
                    "{name}: the answer zero-extended\n{f}"
                );
                assert!(matches!(f.inst(kept).op, Op::Get(mir::Loc::X(k)) if k == n), "{name}: else the register\n{f}");
            }
        }
    }
}

#[test]
fn the_life_rule_looks_at_the_table_only_for_a_write_that_lowers_the_life() {
    let c = &CASES[0];
    assert_eq!(c.rule, Rule::LifeRulesHit);
    let f = lowered(&placed(c.rule, c.value, c.args));
    let bs = blocks(&f);
    // (the first block: next < old, unsigned, on the W registers, and no host access before it)
    let first = &bs[0];
    assert!(
        !first.iter().any(|(_, op)| matches!(op, Op::HostAtomicLoad { .. } | Op::HostLoad { .. })),
        "the write's test comes first\n{f}"
    );
    let cmp = first.iter().find_map(|(_, op)| match op {
        Op::Cmp(p, a, b) => Some((*p, what(&f, *a), what(&f, *b))),
        _ => None,
    });
    assert_eq!(cmp, Some((Pred::Ult, "w12".into(), "w11".into())), "{f}");
}

#[test]
fn a_rule_over_a_value_has_no_reader_count() {
    // (the rules of a `[[value]]` stay as they were: one load of the value, no count)
    let mut p = placed(Rule::NoteU64, "frame.stepObject", &["x3:u64:what"]);
    p.hook = Hook::Rule { rule: Rule::NoteU64, value: "frame.stepObject".into(), symbol: "hos_step_probe".into() };
    let f = lowered(&p);
    assert!(!f.to_string().contains("hos_table_readers"), "{f}");
}
