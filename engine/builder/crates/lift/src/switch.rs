//! A function the mods' switches change, lifted once for each state of them (the Modding API spec's 8.4: switching a
//! code mod needs no build).
//!
//! A mod's ExeFS patches that write the game's code are built in behind a switch, on or off, and the image holds them
//! as with every switch on (`game_files::switches`). The function as the plan has it is that state. Every other state
//! of the switches that change its code is one more [`Version`], lifted as `f_<entry>__s<state>` (bit `i` of the state
//! set: the function's `i`th switch on), and the function itself starts with a test of its switches' bytes,
//! `hos_patch_on[k]` (the game sets them at its start): all on, it goes on as lifted; else it tail calls the version
//! for their state ([`dispatch`]). A function that no switch changes is lifted once, as before.

use mir::{BlockId, BlockOrigin, Dest, Edge, Function, Global, Op, Pred, Term, Type, Value};
use std::collections::BTreeMap;

/// The host's array of the switches' bytes: 1 while a switch's mod is on at this start, by switch number.
pub const FLAGS: &str = "hos_patch_on";

/// A function as another state of the mods' switches has it: its instructions found again over that state's code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    /// The function's entry.
    pub entry: u64,
    /// The state: bit `i` set when the function's `i`th switch is on (never every bit: that state is the function).
    pub state: u32,
    /// Its instructions and labels.
    pub function: cfg::plan::Function,
    /// The jump tables of its BRs.
    pub jump_tables: BTreeMap<u64, Vec<u64>>,
    /// Its instructions' words where they are not the image's.
    pub words: BTreeMap<u64, u32>,
}

/// The state of every one of `n` switches on.
pub fn all_on(n: usize) -> u32 {
    if n >= 32 { u32::MAX } else { (1u32 << n) - 1 }
}

/// The state of `switches` (their numbers, in the order of the state's bits) as an `i32`, read in block `b` (the IR's
/// values live in the block that makes them).
fn state_in(f: &mut Function, b: BlockId, switches: &[u8]) -> Value {
    let mut state = f.push(b, Op::Const { ty: Type::I32, value: 0 });
    for (i, &k) in switches.iter().enumerate() {
        let byte = f.push(b, Op::HostLoad { global: Global::element(FLAGS, u32::from(k)), ty: Type::I8 });
        let zero = f.push(b, Op::Const { ty: Type::I8, value: 0 });
        let on = f.push(b, Op::Cmp(Pred::Ne, byte, zero));
        let wide = f.push(b, Op::Cast(mir::Cast::Zext, Type::I32, on));
        let shift = f.push(b, Op::Const { ty: Type::I32, value: i as u128 });
        let bit = f.push(b, Op::Bin(mir::BinOp::Shl, wide, shift));
        state = f.push(b, Op::Bin(mir::BinOp::Or, state, bit));
    }
    state
}

/// `f` (the function lifted with every switch on) made to start with the test of its `switches` (their numbers, in
/// the order of the states' bits): every one on, on to `f`'s own start; else a tail call of the version for their
/// state, one of `states` (every state but all on, in order). A body under a wrapper is given the test as a function
/// is.
pub fn dispatch(f: &mut Function, switches: &[u8], states: &[u32]) {
    let entry = f.entry;
    let own = f.start;
    let mut b = f.add_block_of(entry, BlockOrigin::Edit);
    f.start = b;
    let mut want = all_on(switches.len());
    let mut to = Dest::Block(own);
    for &s in states {
        let state = state_in(f, b, switches);
        let k = f.push(b, Op::Const { ty: Type::I32, value: u128::from(want) });
        let is = f.push(b, Op::Cmp(Pred::Eq, state, k));
        let next = f.add_block_of(entry, BlockOrigin::Edit);
        let otherwise = Edge::new(Dest::Block(next), false);
        f.terminate(b, Term::Branch { cond: is, then: Edge::new(to, false), otherwise });
        (b, want, to) = (next, s, Dest::Version { entry, state: s });
    }
    // (the last state: the only one left)
    f.terminate(b, Term::Jump(Edge::new(to, false)));
}
