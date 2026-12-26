//! The cheat VM, after Atmosphere's dmnt (`CheatVirtualMachine::Execute`): one run of a cheat's opcodes.
//!
//! - Each run starts with its 16 registers, its saved registers and its loops cleared; the 256 static registers (C3)
//!   stay from run to run, shared by every cheat, as dmnt keeps them (0x00 to 0x7F are read by cheats, 0x80 to 0xFF
//!   written by them).
//! - A run ends after [`OPS_PER_RUN`] opcodes, so a loop that never ends costs a bounded time.
//! - Memory: an address of the regions 0 (main) and 1 (the heap), or a register's. A read outside the game's memory
//!   (or of address 0, or in a region with no counterpart here) finds nothing: opcode 5 ends the run there (a broken
//!   pointer chain), a condition of opcode 1 is not met, and C0 compares the read as 0, as dmnt does. A write there is
//!   left out, as is one that would change nothing and one that touches the main module's code.

use crate::memory::{Memory, Region};
use crate::program::{LoadFrom, Op, Operand, Program, Reg, Rhs, SaveOp, StoreAt, Width};

/// The most opcodes one run of a cheat runs.
pub const OPS_PER_RUN: u32 = 1 << 20;

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    /// It ran to its last opcode.
    Done,
    /// It ran [`OPS_PER_RUN`] opcodes and was stopped.
    OutOfOps,
    /// Opcode 5 read outside the game's memory (at `address`, `None` in a region with no counterpart here) and the
    /// rest of the run was left out.
    ReadFault {
        /// The address read.
        address: Option<u64>,
    },
}

/// The VM: the static registers, kept across runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vm {
    statics: [u64; 256],
}

impl Default for Vm {
    fn default() -> Self {
        Self::new()
    }
}

/// The registers of one run.
struct Regs {
    r: [u64; 16],
    saved: [u64; 16],
    loop_top: [usize; 16],
}

impl Regs {
    fn get(&self, reg: Reg) -> u64 {
        self.r[usize::from(reg & 0xF)]
    }

    fn set(&mut self, reg: Reg, v: u64) {
        self.r[usize::from(reg & 0xF)] = v;
    }

    fn advance(&mut self, reg: Reg, width: Width) {
        let v = self.get(reg).wrapping_add(width.bytes() as u64);
        self.set(reg, v);
    }

    fn save_op(&mut self, op: SaveOp, dst: Reg, src: Reg) {
        let (d, s) = (usize::from(dst & 0xF), usize::from(src & 0xF));
        match op {
            SaveOp::Restore => self.r[d] = self.saved[s],
            SaveOp::Save => self.saved[d] = self.r[s],
            SaveOp::ClearSaved => self.saved[d] = 0,
            SaveOp::ClearRegister => self.r[d] = 0,
        }
    }
}

/// The address `offset` in the region numbered `id`, `None` for a region with no counterpart here.
fn in_region(mem: &impl Memory, id: u8, offset: u64) -> Option<u64> {
    Region::from_id(id).map(|region| mem.region_base(region).wrapping_add(offset))
}

/// The value of `width` at `address`, `None` when it is outside the game's memory (address 0 included).
fn read(mem: &impl Memory, address: Option<u64>, width: Width) -> Option<u64> {
    let address = address.filter(|&a| a != 0)?;
    address.checked_add(width.bytes() as u64)?;
    let mut buf = [0u8; 8];
    mem.read(address, &mut buf[..width.bytes()]).ok()?;
    Some(u64::from_le_bytes(buf))
}

/// `value`, cut to `width`, written at `address`: left out outside the game's memory, when it changes nothing, and in
/// the main module's code (any of its bytes).
fn write(mem: &mut impl Memory, address: Option<u64>, width: Width, value: u64) {
    let Some(now) = read(mem, address, width) else { return };
    let Some(address) = address else { return };
    let value = width.mask(value);
    if now == value {
        return;
    }
    let code = mem.main_code();
    let end = address.saturating_add(width.bytes() as u64);
    if address < code.end && end > code.start {
        return;
    }
    // (refused only if unmapped since the read: nothing to do either way)
    let _ = mem.write(address, &value.to_le_bytes()[..width.bytes()]);
}

/// From `from` (after a condition not met, or an else reached while running), the opcode to go on at: after the
/// matching else (when `else_ok`) or end. Conditions inside open blocks of their own, as dmnt's
/// `SkipConditionalBlock`; an else inside one of them is passed over.
fn skip(ops: &[Op], from: usize, else_ok: bool) -> usize {
    let mut depth = 0u32;
    let mut i = from;
    while let Some(op) = ops.get(i) {
        i += 1;
        if op.opens_block() {
            depth += 1;
        } else if *op == Op::Else {
            if depth == 0 && else_ok {
                return i;
            }
        } else if *op == Op::End {
            if depth == 0 {
                return i;
            }
            depth -= 1;
        }
    }
    ops.len()
}

impl Vm {
    /// A VM with its static registers at 0.
    #[must_use]
    pub const fn new() -> Self {
        Self { statics: [0; 256] }
    }

    /// Static register `index`.
    #[must_use]
    pub const fn static_register(&self, index: u8) -> u64 {
        self.statics[index as usize]
    }

    /// Sets static register `index` (the ones below 0x80 are what cheats read: their inputs).
    pub const fn set_static_register(&mut self, index: u8, value: u64) {
        self.statics[index as usize] = value;
    }

    /// One run of `program` over `mem`, with `buttons` held.
    pub fn run(&mut self, program: &Program, mem: &mut impl Memory, buttons: u64) -> RunEnd {
        let ops = program.ops();
        let mut regs = Regs { r: [0; 16], saved: [0; 16], loop_top: [0; 16] };
        let mut budget = OPS_PER_RUN;
        let mut i = 0;
        while let Some(&op) = ops.get(i) {
            if budget == 0 {
                return RunEnd::OutOfOps;
            }
            budget -= 1;
            i = match op {
                Op::Store { width, region, reg, offset, value } => {
                    let address = in_region(mem, region, offset.wrapping_add(regs.get(reg)));
                    write(mem, address, width, value);
                    i + 1
                }
                Op::IfMemory { width, region, cond, offset, value } => {
                    match read(mem, in_region(mem, region, offset), width) {
                        Some(v) if cond.holds(v, value) => i + 1,
                        _ => skip(ops, i + 1, true),
                    }
                }
                Op::End => i + 1,
                Op::Else => skip(ops, i + 1, false),
                Op::LoopStart { reg, iters } => {
                    regs.set(reg, u64::from(iters));
                    regs.loop_top[usize::from(reg & 0xF)] = i + 1;
                    i + 1
                }
                Op::LoopEnd { reg } => {
                    // (a counter already at 0 ends the loop: dmnt would wrap it and turn 2^64 times)
                    let left = regs.get(reg).saturating_sub(1);
                    regs.set(reg, left);
                    if left == 0 { i + 1 } else { regs.loop_top[usize::from(reg & 0xF)] }
                }
                Op::LoadImm { reg, value } => {
                    regs.set(reg, value);
                    i + 1
                }
                Op::LoadMem { width, reg, from, offset } => {
                    let address = match from {
                        LoadFrom::Region(id) => in_region(mem, id, offset),
                        LoadFrom::Register => Some(regs.get(reg).wrapping_add(offset)),
                    };
                    let Some(v) = read(mem, address, width) else {
                        return RunEnd::ReadFault { address };
                    };
                    regs.set(reg, v);
                    i + 1
                }
                Op::StoreImm { width, reg, offset_reg, increment, value } => {
                    let address = regs.get(reg).wrapping_add(offset_reg.map_or(0, |o| regs.get(o)));
                    write(mem, Some(address), width, value);
                    if increment {
                        regs.advance(reg, width);
                    }
                    i + 1
                }
                Op::ArithImm { width, reg, op, value } => {
                    regs.set(reg, width.mask(op.apply(regs.get(reg), u64::from(value))));
                    i + 1
                }
                Op::IfButtons { mask } => {
                    if buttons & u64::from(mask) == u64::from(mask) {
                        i + 1
                    } else {
                        skip(ops, i + 1, true)
                    }
                }
                Op::Arith { width, op, dst, src, rhs } => {
                    let b = match rhs {
                        Rhs::Register(s) => regs.get(s),
                        Rhs::Value(v) => v,
                    };
                    regs.set(dst, width.mask(op.apply(regs.get(src), b)));
                    i + 1
                }
                Op::StoreReg { width, src, addr_reg, increment, at } => {
                    let r = regs.get(addr_reg);
                    let address = match at {
                        StoreAt::Reg => Some(r),
                        StoreAt::RegPlusReg(o) => Some(r.wrapping_add(regs.get(o))),
                        StoreAt::RegPlusImm(a) => Some(r.wrapping_add(a)),
                        StoreAt::RegionPlusReg(m) => in_region(mem, m, r),
                        StoreAt::RegionPlusImm(m, a) => in_region(mem, m, a),
                        StoreAt::RegionPlusRegPlusImm(m, a) => in_region(mem, m, r.wrapping_add(a)),
                    };
                    write(mem, address, width, regs.get(src));
                    if increment {
                        regs.advance(addr_reg, width);
                    }
                    i + 1
                }
                Op::IfRegister { width, cond, reg, rhs } => {
                    let a = width.mask(regs.get(reg));
                    let b = match rhs {
                        Operand::Value(v) => Some(v),
                        Operand::Register(x) => Some(width.mask(regs.get(x))),
                        Operand::RegionImm(m, off) => read(mem, in_region(mem, m, off), width),
                        Operand::RegionReg(m, x) => read(mem, in_region(mem, m, regs.get(x)), width),
                        Operand::RegImm(x, off) => read(mem, Some(regs.get(x).wrapping_add(off)), width),
                        Operand::RegReg(x, y) => read(mem, Some(regs.get(x).wrapping_add(regs.get(y))), width),
                    };
                    if cond.holds(a, b.unwrap_or(0)) { i + 1 } else { skip(ops, i + 1, true) }
                }
                Op::SaveRestore { dst, src, op } => {
                    regs.save_op(op, dst, src);
                    i + 1
                }
                Op::SaveRestoreMask { op, mask } => {
                    for k in (0..16u8).filter(|k| (mask >> k) & 1 != 0) {
                        regs.save_op(op, k, k);
                    }
                    i + 1
                }
                Op::Static { index, reg } => {
                    if index < 0x80 {
                        regs.set(reg, self.statics[usize::from(index)]);
                    } else {
                        self.statics[usize::from(index)] = regs.get(reg);
                    }
                    i + 1
                }
            };
        }
        RunEnd::Done
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;
    use std::ops::Range;

    use super::*;
    use crate::memory::Unmapped;

    pub(crate) const MAIN: u64 = 0x8000_0000;
    pub(crate) const HEAP: u64 = 0x1_0000_0000;
    pub(crate) const CODE_LEN: u64 = 0x100;
    /// (a low range that is mapped: what a region with no base here must never reach)
    pub(crate) const LOW: u64 = 0x1000;

    /// The game's memory for the tests: main (its code the first 0x100 bytes, 0x100 bytes mapped before it, as a
    /// module's header), the heap and a low range, each 0x1000 bytes, zeros until written.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub(crate) bytes: HashMap<u64, u8>,
        pub(crate) writes: usize,
    }

    impl Fake {
        fn mapped(address: u64, n: usize) -> bool {
            let ranges: [Range<u64>; 3] = [MAIN - 0x100..MAIN + 0x1000, HEAP..HEAP + 0x1000, LOW..LOW + 0x1000];
            let Some(end) = address.checked_add(n as u64) else { return false };
            ranges.iter().any(|r| address >= r.start && end <= r.end)
        }

        pub(crate) fn get(&self, address: u64, n: usize) -> u64 {
            let mut buf = [0u8; 8];
            self.read(address, &mut buf[..n]).expect("mapped");
            u64::from_le_bytes(buf)
        }

        pub(crate) fn put(&mut self, address: u64, n: usize, v: u64) {
            for (k, b) in v.to_le_bytes()[..n].iter().enumerate() {
                self.bytes.insert(address + k as u64, *b);
            }
        }
    }

    impl Memory for Fake {
        fn read(&self, address: u64, buf: &mut [u8]) -> Result<(), Unmapped> {
            if !Self::mapped(address, buf.len()) {
                return Err(Unmapped);
            }
            for (k, b) in buf.iter_mut().enumerate() {
                *b = self.bytes.get(&(address + k as u64)).copied().unwrap_or(0);
            }
            Ok(())
        }

        fn write(&mut self, address: u64, bytes: &[u8]) -> Result<(), Unmapped> {
            if !Self::mapped(address, bytes.len()) {
                return Err(Unmapped);
            }
            for (k, b) in bytes.iter().enumerate() {
                self.bytes.insert(address + k as u64, *b);
            }
            self.writes += 1;
            Ok(())
        }

        fn region_base(&self, region: Region) -> u64 {
            match region {
                Region::Main => MAIN,
                Region::Heap => HEAP,
            }
        }

        fn main_code(&self) -> Range<u64> {
            MAIN..MAIN + CODE_LEN
        }
    }

    fn program(words: &[u32]) -> Program {
        Program::decode(words, CODE_LEN).expect("decodes")
    }

    fn run(words: &[u32], mem: &mut Fake) -> RunEnd {
        Vm::new().run(&program(words), mem, 0)
    }

    /// (store register 1, 8 bytes, at heap + `offset`: A8120410 with S=1, R=2, O=4 region+imm, M=1)
    const fn store_r1(offset: u32) -> [u32; 2] {
        [0xA812_0410, offset]
    }

    #[test]
    fn opcode_0_stores_at_a_region_and_a_register() {
        let mut mem = Fake::default();
        assert_eq!(run(&[0x0410_0000, 0x10, 0x1234_5678], &mut mem), RunEnd::Done);
        assert_eq!(mem.get(HEAP + 0x10, 4), 0x1234_5678);
        run(&[0x0810_0000, 0x20, 0xAABB_CCDD, 0x1122_3344], &mut mem);
        assert_eq!(mem.get(HEAP + 0x20, 8), 0xAABB_CCDD_1122_3344);
        run(&[0x0110_0000, 0x30, 0x0000_01FF], &mut mem);
        assert_eq!(mem.get(HEAP + 0x30, 2), 0xFF);
        // (+ register 3, loaded first)
        run(&[0x4003_0000, 0, 0x8, 0x0213_0000, 0x40, 0xBEEF], &mut mem);
        assert_eq!(mem.get(HEAP + 0x48, 2), 0xBEEF);
        // (main's data, past its code)
        run(&[0x0400_0000, 0x200, 7], &mut mem);
        assert_eq!(mem.get(MAIN + 0x200, 4), 7);
    }

    #[test]
    fn opcode_1_runs_its_block_when_met_else_its_else() {
        let mut mem = Fake::default();
        mem.put(HEAP + 0x10, 4, 5);
        // (if heap+0x10 == 5 { heap+0x20 = 1 } else { heap+0x20 = 2 })
        let body = |cond: u32| {
            [cond, 0x10, 5, 0x0410_0000, 0x20, 1, 0x2100_0000, 0x0410_0000, 0x20, 2, 0x2000_0000, 0x0410_0000, 0x24, 3]
        };
        run(&body(0x1415_0000), &mut mem);
        assert_eq!(mem.get(HEAP + 0x20, 4), 1);
        run(&body(0x1416_0000), &mut mem);
        assert_eq!(mem.get(HEAP + 0x20, 4), 2);
        assert_eq!(mem.get(HEAP + 0x24, 4), 3, "after the block either way");
        // (the value is cut to the width, as dmnt: 0x105 at one byte is 5)
        mem.put(HEAP + 0x10, 1, 5);
        run(&[0x1115_0000, 0x10, 0x105, 0x0410_0000, 0x28, 9, 0x2000_0000], &mut mem);
        assert_eq!(mem.get(HEAP + 0x28, 4), 9);
    }

    #[test]
    fn nested_blocks_skip_whole() {
        let mut mem = Fake::default();
        // (if buttons 1 { if buttons 2 { a } else { b } c } d: with no buttons only d)
        let words = [
            0x8000_0001,
            0x8000_0002,
            0x0410_0000,
            0x10,
            1,
            0x2100_0000,
            0x0410_0000,
            0x14,
            1,
            0x2000_0000,
            0x0410_0000,
            0x18,
            1,
            0x2000_0000,
            0x0410_0000,
            0x1C,
            1,
        ];
        Vm::new().run(&program(&words), &mut mem, 0);
        assert_eq!((mem.get(HEAP + 0x10, 4), mem.get(HEAP + 0x14, 4), mem.get(HEAP + 0x18, 4)), (0, 0, 0));
        assert_eq!(mem.get(HEAP + 0x1C, 4), 1);
        let mut mem = Fake::default();
        Vm::new().run(&program(&words), &mut mem, 1);
        assert_eq!((mem.get(HEAP + 0x10, 4), mem.get(HEAP + 0x14, 4), mem.get(HEAP + 0x18, 4)), (0, 1, 1));
    }

    #[test]
    fn opcode_3_loops_and_opcode_7_adds() {
        let mut mem = Fake::default();
        // (r1 += 1 five times; then r1 at heap+0x40)
        let mut words = vec![0x3000_0000, 5, 0x7801_0000, 1, 0x3100_0000];
        words.extend(store_r1(0x40));
        run(&words, &mut mem);
        assert_eq!(mem.get(HEAP + 0x40, 8), 5);
        // (a loop of 0 turns runs its body once: dmnt would turn 2^64 times)
        let mut words = vec![0x3000_0000, 0, 0x7801_0000, 1, 0x3100_0000];
        words.extend(store_r1(0x48));
        run(&words, &mut mem);
        assert_eq!(mem.get(HEAP + 0x48, 8), 1);
    }

    #[test]
    fn opcode_4_loads_a_value() {
        let mut mem = Fake::default();
        let mut words = vec![0x4001_0000, 0x1122_3344, 0x5566_7788];
        words.extend(store_r1(0x10));
        run(&words, &mut mem);
        assert_eq!(mem.get(HEAP + 0x10, 8), 0x1122_3344_5566_7788);
    }

    #[test]
    fn opcode_5_follows_a_pointer_chain() {
        let mut mem = Fake::default();
        mem.put(HEAP + 0x10, 8, HEAP + 0x100);
        mem.put(HEAP + 0x108, 4, 0xCAFE);
        // (r1 = [heap+0x10]; r1 = [r1 + 8]; heap+0x40 = r1)
        let mut words = vec![0x5811_0000, 0x10, 0x5401_1000, 8];
        words.extend(store_r1(0x40));
        assert_eq!(run(&words, &mut mem), RunEnd::Done);
        assert_eq!(mem.get(HEAP + 0x40, 8), 0xCAFE);
    }

    #[test]
    fn opcode_6_stores_at_a_register_and_moves_it_on() {
        let mut mem = Fake::default();
        // (r1 = heap+0x100; [r1] = BEEF, r1 += 4; [r1] = CAFE; r2 = 8; [r1 + r2] = 1)
        let words = [
            0x4001_0000,
            1,
            0x100,
            0x6401_1000,
            0,
            0xBEEF,
            0x6401_0000,
            0,
            0xCAFE,
            0x4002_0000,
            0,
            8,
            0x6401_0120,
            0,
            1,
        ];
        run(&words, &mut mem);
        assert_eq!(mem.get(HEAP + 0x100, 4), 0xBEEF);
        assert_eq!(mem.get(HEAP + 0x104, 4), 0xCAFE);
        assert_eq!(mem.get(HEAP + 0x10C, 4), 1);
    }

    #[test]
    fn opcode_7_cuts_to_its_width() {
        let mut mem = Fake::default();
        // (r1 = 1; r1 += 0xFF at one byte: 0)
        let mut words = vec![0x4001_0000, 0, 1, 0x7101_0000, 0xFF];
        words.extend(store_r1(0x10));
        mem.put(HEAP + 0x10, 8, 0x55);
        run(&words, &mut mem);
        assert_eq!(mem.get(HEAP + 0x10, 8), 0);
    }

    #[test]
    fn opcode_8_needs_every_button_of_its_mask() {
        let words = [0x8000_0011, 0x0410_0000, 0x10, 1, 0x2000_0000];
        let p = program(&words);
        for (held, want) in [(0x11, 1), (0x31, 1), (0x10, 0), (0, 0)] {
            let mut mem = Fake::default();
            Vm::new().run(&p, &mut mem, held);
            assert_eq!(mem.get(HEAP + 0x10, 4), want, "held {held:#x}");
        }
    }

    #[test]
    fn opcode_9_works_on_registers_and_values() {
        let mut mem = Fake::default();
        // (r2 = 6; r1 = 1; r1 = r2 + r1 (7); r1 = r1 * 3 (21))
        let mut words = vec![0x4002_0000, 0, 6, 0x4001_0000, 0, 1, 0x9801_2010, 0x9821_1100, 0, 3];
        words.extend(store_r1(0x10));
        run(&words, &mut mem);
        assert_eq!(mem.get(HEAP + 0x10, 8), 21);
    }

    #[test]
    fn opcode_a_stores_a_register_at_each_address_type() {
        let mut mem = Fake::default();
        // (r1 = 0xAB, r2 = heap+0x100, r3 = 0x10)
        let set = [0x4001_0000, 0, 0xAB, 0x4002_0000, 1, 0x100, 0x4003_0000, 0, 0x10];
        let cases: [(&[u32], u64); 6] = [
            (&[0xA112_0000], HEAP + 0x100),
            (&[0xA112_0130], HEAP + 0x110),
            (&[0xA112_0200, 0x20], HEAP + 0x120),
            (&[0xA113_0310], HEAP + 0x10),
            (&[0xA112_0410, 0x30], HEAP + 0x30),
            (&[0xA113_0510, 0x30], HEAP + 0x40),
        ];
        for (store, at) in cases {
            let mut words = set.to_vec();
            words.extend_from_slice(store);
            run(&words, &mut mem);
            assert_eq!(mem.get(at, 1), 0xAB, "{store:08X?}");
        }
        // (I: R moves on by the width)
        let mut words = set.to_vec();
        words.extend_from_slice(&[0xA412_1000, 0xA412_1000]);
        run(&words, &mut mem);
        assert_eq!(mem.get(HEAP + 0x104, 4), 0xAB);
    }

    #[test]
    fn opcode_c0_compares_a_register() {
        let mut mem = Fake::default();
        mem.put(HEAP + 0x10, 4, 7);
        let check = |cmp: &[u32], mem: &mut Fake| {
            let mut words = vec![0x4000_0000, 0, 7, 0x4001_0000, 0, 0x10];
            words.extend_from_slice(cmp);
            // (the store's offset register is r2, which is 0: r0 holds 7)
            words.extend_from_slice(&[0x0412_0000, 0x80, 1, 0x2000_0000]);
            mem.put(HEAP + 0x80, 4, 0);
            run(&words, mem);
            mem.get(HEAP + 0x80, 4)
        };
        // (r0 == 7; r0 == [heap+0x10]; r0 == [heap + r1]; r0 == r0; r0 != 7)
        assert_eq!(check(&[0xC045_0400, 7], &mut mem), 1);
        assert_eq!(check(&[0xC045_0010, 0x10], &mut mem), 1);
        assert_eq!(check(&[0xC045_0111], &mut mem), 1);
        assert_eq!(check(&[0xC045_0500], &mut mem), 1);
        assert_eq!(check(&[0xC046_0400, 7], &mut mem), 0);
        // (a read that finds nothing compares as 0: r0 > nothing holds)
        assert_eq!(check(&[0xC041_0010, 0x5000], &mut mem), 1);
    }

    #[test]
    fn opcodes_c1_and_c2_save_and_restore() {
        let mut mem = Fake::default();
        // (r1 = 5; saved[2] = r1; r1 = 0 (C1 x3); r1 = saved[2]; heap+0x10 = r1)
        let mut words = vec![0x4001_0000, 0, 5, 0xC102_0110, 0xC101_0030, 0xC101_0200];
        words.extend(store_r1(0x10));
        run(&words, &mut mem);
        assert_eq!(mem.get(HEAP + 0x10, 8), 5);
        // (C2: save r1 and r2, clear them, restore r1 only)
        let mut words = vec![0x4001_0000, 0, 9, 0xC210_0006, 0xC230_0006, 0xC200_0002];
        words.extend(store_r1(0x18));
        run(&words, &mut mem);
        assert_eq!(mem.get(HEAP + 0x18, 8), 9);
    }

    #[test]
    fn opcode_c3_keeps_static_registers_across_runs() {
        let mut mem = Fake::default();
        let mut vm = Vm::new();
        vm.run(&program(&[0x4001_0000, 0, 42, 0xC300_0801]), &mut mem, 0);
        assert_eq!(vm.static_register(0x80), 42);
        vm.set_static_register(0x05, 77);
        let mut words = vec![0xC300_0051];
        words.extend(store_r1(0x10));
        vm.run(&program(&words), &mut mem, 0);
        assert_eq!(mem.get(HEAP + 0x10, 8), 77);
    }

    #[test]
    fn registers_start_at_zero_each_run() {
        let mut mem = Fake::default();
        let mut vm = Vm::new();
        vm.run(&program(&[0x4001_0000, 0, 5]), &mut mem, 0);
        let mut words = vec![0x0410_0000, 0x20, 1];
        words.extend(store_r1(0x10));
        mem.put(HEAP + 0x10, 8, 9);
        vm.run(&program(&words), &mut mem, 0);
        assert_eq!(mem.get(HEAP + 0x10, 8), 0);
    }

    #[test]
    fn a_run_stops_after_its_opcodes() {
        let mut mem = Fake::default();
        // (a loop of 2^32 - 1 turns: two opcodes a turn, far past the limit)
        let words = [0x3000_0000, 0xFFFF_FFFF, 0x7801_0000, 1, 0x3100_0000];
        assert_eq!(run(&words, &mut mem), RunEnd::OutOfOps);
        // (1 + 2n opcodes: one under the limit runs whole, one over does not)
        let n = (OPS_PER_RUN - 1) / 2;
        let words = [0x3000_0000, n, 0x7801_0000, 1, 0x3100_0000];
        assert_eq!(run(&words, &mut mem), RunEnd::Done);
        let words = [0x3000_0000, n + 1, 0x7801_0000, 1, 0x3100_0000];
        assert_eq!(run(&words, &mut mem), RunEnd::OutOfOps);
    }

    #[test]
    fn a_read_outside_ends_the_run_at_opcode_5() {
        let mut mem = Fake::default();
        let words = [0x5411_0000, 0x2000, 0x0410_0000, 0x10, 1];
        assert_eq!(run(&words, &mut mem), RunEnd::ReadFault { address: Some(HEAP + 0x2000) });
        assert_eq!(mem.writes, 0);
        // (address 0 and a pointer chain that ends at 0)
        assert_eq!(run(&[0x5401_1000, 0], &mut mem), RunEnd::ReadFault { address: Some(0) });
        // (region 2, the alias region: none here, even where its offset is a mapped address)
        mem.put(LOW + 0x10, 4, 3);
        assert_eq!(run(&[0x5421_0000, 0x1010], &mut mem), RunEnd::ReadFault { address: None });
    }

    #[test]
    fn a_read_outside_fails_a_condition() {
        let mut mem = Fake::default();
        run(&[0x1412_0000, 0x5000, 0, 0x0410_0000, 0x10, 1, 0x2000_0000, 0x0410_0000, 0x14, 1], &mut mem);
        assert_eq!(mem.get(HEAP + 0x10, 4), 0);
        assert_eq!(mem.get(HEAP + 0x14, 4), 1);
    }

    #[test]
    fn writes_outside_the_code_or_the_memory_are_left_out() {
        let mut mem = Fake::default();
        // (outside the heap; at a register's address 0; then one that lands)
        let words = [0x0410_0000, 0x2000, 1, 0x6400_0000, 0, 1, 0x0410_0000, 0x10, 1];
        assert_eq!(run(&words, &mut mem), RunEnd::Done);
        assert_eq!(mem.writes, 1);
        assert_eq!(mem.get(HEAP + 0x10, 4), 1);
        // (unchanged: no write)
        run(&[0x0410_0000, 0x10, 1], &mut mem);
        assert_eq!(mem.writes, 1);
    }

    #[test]
    fn no_write_reaches_the_code() {
        // (8 bytes at r1: in the code; across the code's start; just before it; past it)
        for (address, lands) in [(MAIN + 0xFC, false), (MAIN - 4, false), (MAIN - 8, true), (MAIN + 0x100, true)] {
            let mut mem = Fake::default();
            let words = [0x4001_0000, (address >> 32) as u32, address as u32, 0x6801_0000, 0, 1];
            run(&words, &mut mem);
            assert_eq!(mem.writes, usize::from(lands), "{address:#x}");
        }
    }

    #[test]
    fn a_region_with_no_counterpart_is_never_written() {
        let mut mem = Fake::default();
        // (region 2 + 0x1010 and region 3 + 0x1010: added to base 0, a mapped address here)
        run(&[0x0420_0000, 0x1010, 1, 0x0430_0000, 0x1010, 1], &mut mem);
        assert_eq!(mem.writes, 0);
        assert_eq!(mem.get(LOW + 0x10, 4), 0);
    }
}
