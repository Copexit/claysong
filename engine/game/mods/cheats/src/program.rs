//! A cheat's words decoded into opcodes, as Atmosphere's dmnt decodes them (`CheatVirtualMachine::DecodeNextOpcode`),
//! and what makes a cheat one the VM cannot run.
//!
//! The opcodes, by their first word's top nibble (`T` a width in bytes, `M` a region, `R`, `S` and `r` registers, `A`
//! address bits, `V` value words):
//!
//! | | Format | Does |
//! |---|---|---|
//! | 0 | `0TMR00AA AAAAAAAA V..` | store V at region M + A + register R |
//! | 1 | `1TMC00AA AAAAAAAA V..` | if (region M + A) cond C V |
//! | 2 | `20000000`, `21000000` | end a block, else |
//! | 3 | `300R0000 VVVVVVVV`, `310R0000` | loop V times on register R, the loop's end |
//! | 4 | `400R0000 VVVVVVVV VVVVVVVV` | register R = V |
//! | 5 | `5TMRI0AA AAAAAAAA` | register R = the value at (I ? register R : region M) + A |
//! | 6 | `6T0RIor0 VVVVVVVV VVVVVVVV` | store V at register R (+ register r when o); I: R += T |
//! | 7 | `7T0RC000 VVVVVVVV` | register R = R op C V |
//! | 8 | `8kkkkkkk` | if the buttons k are held |
//! | 9 | `9TCRS0s0`, `9TCRS100 V..` | register R = register S op C (register s, or V) |
//! | A | `ATSRIOxa (aaaaaaaa)` | store register S at an address of type O; I: R += T |
//! | C0 | `C0TcSX..` | if register S cond c an operand of type X |
//! | C1 | `C10D0Sx0` | save, restore or clear one register |
//! | C2 | `C2x0XXXX` | save, restore or clear the registers of a mask |
//! | C3 | `C3000XXx` | static register XX to or from register x |

/// Why a cheat cannot run here: the note the Mods tab shows beside it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unsupported {
    /// The cheat ends in the middle of an opcode.
    #[error("opcode {0:08X} is cut short")]
    CutShort(u32),
    /// The cheat stores into the main module's code, which is compiled here and never read from memory.
    #[error("it changes the game's code (make it an ExeFS patch instead)")]
    WritesCode,
    /// An opcode the VM does not run (C4, the `F..` extensions, B, D and E, or an operand type past the last).
    #[error("opcode {0:08X} is not supported")]
    Opcode(u32),
    /// An opcode whose width is not 1, 2, 4 or 8 bytes.
    #[error("opcode {0:08X} has a bad width")]
    BadWidth(u32),
}

impl Unsupported {
    /// A stable code for the reason, never changed in meaning.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::CutShort(_) => "cheats.cut_short",
            Self::WritesCode => "cheats.writes_code",
            Self::Opcode(_) => "cheats.opcode",
            Self::BadWidth(_) => "cheats.bad_width",
        }
    }
}

/// An operand's width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    /// One byte.
    B1,
    /// Two bytes.
    B2,
    /// Four bytes.
    B4,
    /// Eight bytes.
    B8,
}

impl Width {
    const fn from_nibble(n: u32) -> Option<Self> {
        match n {
            1 => Some(Self::B1),
            2 => Some(Self::B2),
            4 => Some(Self::B4),
            8 => Some(Self::B8),
            _ => None,
        }
    }

    /// The width in bytes.
    #[must_use]
    pub const fn bytes(self) -> usize {
        match self {
            Self::B1 => 1,
            Self::B2 => 2,
            Self::B4 => 4,
            Self::B8 => 8,
        }
    }

    /// `v` cut to the width.
    #[must_use]
    pub const fn mask(self, v: u64) -> u64 {
        match self {
            Self::B1 => v & 0xFF,
            Self::B2 => v & 0xFFFF,
            Self::B4 => v & 0xFFFF_FFFF,
            Self::B8 => v,
        }
    }
}

/// A comparison of a condition's two sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cond {
    /// 1: greater.
    Gt,
    /// 2: greater or equal.
    Ge,
    /// 3: less.
    Lt,
    /// 4: less or equal.
    Le,
    /// 5: equal.
    Eq,
    /// 6: not equal.
    Ne,
    /// Any other number: never met (its block is always skipped).
    Never,
}

impl Cond {
    const fn from_nibble(n: u32) -> Self {
        match n {
            1 => Self::Gt,
            2 => Self::Ge,
            3 => Self::Lt,
            4 => Self::Le,
            5 => Self::Eq,
            6 => Self::Ne,
            _ => Self::Never,
        }
    }

    /// Whether `a` compares so with `b`.
    #[must_use]
    pub const fn holds(self, a: u64, b: u64) -> bool {
        match self {
            Self::Gt => a > b,
            Self::Ge => a >= b,
            Self::Lt => a < b,
            Self::Le => a <= b,
            Self::Eq => a == b,
            Self::Ne => a != b,
            Self::Never => false,
        }
    }
}

/// An arithmetic operation (opcodes 7 and 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arith {
    /// 0: `a + b`.
    Add,
    /// 1: `a - b`.
    Sub,
    /// 2: `a * b`.
    Mul,
    /// 3: `a << b` (0 from 64 on).
    Shl,
    /// 4: `a >> b` (0 from 64 on).
    Shr,
    /// 5: `a & b`.
    And,
    /// 6: `a | b`.
    Or,
    /// 7: `!a`.
    Not,
    /// 8: `a ^ b`.
    Xor,
    /// 9, and the numbers past it: `a`, a move.
    Move,
}

impl Arith {
    const fn from_nibble(n: u32) -> Self {
        match n {
            0 => Self::Add,
            1 => Self::Sub,
            2 => Self::Mul,
            3 => Self::Shl,
            4 => Self::Shr,
            5 => Self::And,
            6 => Self::Or,
            7 => Self::Not,
            8 => Self::Xor,
            _ => Self::Move,
        }
    }

    /// The operation on `a` and `b`, wrapping at 64 bits.
    #[must_use]
    pub const fn apply(self, a: u64, b: u64) -> u64 {
        match self {
            Self::Add => a.wrapping_add(b),
            Self::Sub => a.wrapping_sub(b),
            Self::Mul => a.wrapping_mul(b),
            Self::Shl => {
                if b < 64 {
                    a << b
                } else {
                    0
                }
            }
            Self::Shr => {
                if b < 64 {
                    a >> b
                } else {
                    0
                }
            }
            Self::And => a & b,
            Self::Or => a | b,
            Self::Not => !a,
            Self::Xor => a ^ b,
            Self::Move => a,
        }
    }
}

/// A register's number, 0 to 15.
pub type Reg = u8;

/// Where opcode 5 loads from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadFrom {
    /// Region M (by its number) + A.
    Region(u8),
    /// The register loaded into + A: a pointer chain.
    Register,
}

/// Where opcode A stores (its type O).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreAt {
    /// 0: register R.
    Reg,
    /// 1: register R + register r.
    RegPlusReg(Reg),
    /// 2: register R + a.
    RegPlusImm(u64),
    /// 3: region M (by its number) + register R.
    RegionPlusReg(u8),
    /// 4: region M + a.
    RegionPlusImm(u8, u64),
    /// 5: region M + register R + a.
    RegionPlusRegPlusImm(u8, u64),
}

/// What opcode C0 compares its register with (its operand type X).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operand {
    /// 0: the value at region M + a.
    RegionImm(u8, u64),
    /// 1: the value at region M + register r.
    RegionReg(u8, Reg),
    /// 2: the value at register R + a.
    RegImm(Reg, u64),
    /// 3: the value at register R + register r.
    RegReg(Reg, Reg),
    /// 4: a value, cut to the width.
    Value(u64),
    /// 5: another register.
    Register(Reg),
}

/// The right side of opcode 9.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rhs {
    /// A register.
    Register(Reg),
    /// A value, cut to the width.
    Value(u64),
}

/// What opcodes C1 and C2 do with a register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOp {
    /// 0, and the numbers past 3: the register = the saved one (dmnt restores for those too).
    Restore,
    /// 1: the saved register = the register.
    Save,
    /// 2: the saved register = 0.
    ClearSaved,
    /// 3: the register = 0.
    ClearRegister,
}

impl SaveOp {
    const fn from_nibble(n: u32) -> Self {
        match n {
            1 => Self::Save,
            2 => Self::ClearSaved,
            3 => Self::ClearRegister,
            _ => Self::Restore,
        }
    }
}

/// One decoded opcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// 0: store `value` at region `region` + `offset` + register `reg`.
    Store {
        /// The store's width.
        width: Width,
        /// The region's number.
        region: u8,
        /// The register added to the address.
        reg: Reg,
        /// The address in the region.
        offset: u64,
        /// The value.
        value: u64,
    },
    /// 1: if the value at region `region` + `offset` compares `cond` with `value`.
    IfMemory {
        /// The read's width.
        width: Width,
        /// The region's number.
        region: u8,
        /// The comparison.
        cond: Cond,
        /// The address in the region.
        offset: u64,
        /// The value, cut to the width.
        value: u64,
    },
    /// 2 (`20000000`, or any 2 but `21`): a block's end.
    End,
    /// 2 (`21000000`): else.
    Else,
    /// 3 (`300R0000`): a loop of `iters` turns, counted in register `reg`.
    LoopStart {
        /// The loop's register.
        reg: Reg,
        /// Its turns.
        iters: u32,
    },
    /// 3 (`310R0000`): the end of the loop on register `reg`.
    LoopEnd {
        /// The loop's register.
        reg: Reg,
    },
    /// 4: register `reg` = `value`.
    LoadImm {
        /// The register.
        reg: Reg,
        /// The value.
        value: u64,
    },
    /// 5: register `reg` = the value at `from` + `offset`.
    LoadMem {
        /// The read's width.
        width: Width,
        /// The register loaded.
        reg: Reg,
        /// What the address is relative to.
        from: LoadFrom,
        /// The address's offset.
        offset: u64,
    },
    /// 6: store `value` at register `reg` (+ register `offset_reg`); with `increment`, `reg` += the width.
    StoreImm {
        /// The store's width.
        width: Width,
        /// The address's register.
        reg: Reg,
        /// A register added to the address.
        offset_reg: Option<Reg>,
        /// The address's register moves on by the width after the store.
        increment: bool,
        /// The value.
        value: u64,
    },
    /// 7: register `reg` = `reg` `op` `value`, cut to the width.
    ArithImm {
        /// The result's width.
        width: Width,
        /// The register.
        reg: Reg,
        /// The operation.
        op: Arith,
        /// The value.
        value: u32,
    },
    /// 8: if every button of `mask` is held.
    IfButtons {
        /// The buttons (28 bits).
        mask: u32,
    },
    /// 9: register `dst` = register `src` `op` `rhs`, cut to the width.
    Arith {
        /// The result's width.
        width: Width,
        /// The operation.
        op: Arith,
        /// The register set.
        dst: Reg,
        /// The left side.
        src: Reg,
        /// The right side.
        rhs: Rhs,
    },
    /// A: store register `src` at `at`; with `increment`, register `addr_reg` += the width.
    StoreReg {
        /// The store's width.
        width: Width,
        /// The register stored.
        src: Reg,
        /// The address's register (R).
        addr_reg: Reg,
        /// R moves on by the width after the store.
        increment: bool,
        /// The address.
        at: StoreAt,
    },
    /// C0: if register `reg`, cut to the width, compares `cond` with `rhs` (a read that finds nothing compares as 0).
    IfRegister {
        /// The comparison's width.
        width: Width,
        /// The comparison.
        cond: Cond,
        /// The register compared.
        reg: Reg,
        /// What it is compared with.
        rhs: Operand,
    },
    /// C1: `op` on register `dst` and saved register `src` (see [`SaveOp`]: save is saved `dst` = register `src`).
    SaveRestore {
        /// The register (or saved register) set.
        dst: Reg,
        /// The one read.
        src: Reg,
        /// What is done.
        op: SaveOp,
    },
    /// C2: `op` on each register of `mask`, as C1 with both the same register.
    SaveRestoreMask {
        /// What is done.
        op: SaveOp,
        /// The registers, bit `k` for register `k`.
        mask: u16,
    },
    /// C3: static register `index` (below 0x80) into register `reg`, or register `reg` into it (from 0x80).
    Static {
        /// The static register.
        index: u8,
        /// The register.
        reg: Reg,
    },
}

impl Op {
    /// The opcode opens a conditional block (1, 8 and C0), as dmnt's `begin_conditional_block`.
    #[must_use]
    pub const fn opens_block(&self) -> bool {
        matches!(self, Self::IfMemory { .. } | Self::IfButtons { .. } | Self::IfRegister { .. })
    }
}

const fn nib(f: u32, shift: u32) -> u32 {
    (f >> shift) & 0xF
}

const fn reg(f: u32, shift: u32) -> Reg {
    nib(f, shift) as Reg
}

const fn imm64(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | lo as u64
}

/// The words of the opcode at the start of `w`, as dmnt reads them; 0 when `w` ends before it does.
fn op_len(w: &[u32]) -> usize {
    let f = w[0];
    let width = nib(f, 24);
    let n = match f >> 28 {
        0 | 1 => {
            if width == 8 {
                4
            } else {
                3
            }
        }
        3 => {
            if width == 0 {
                2
            } else {
                1
            }
        }
        4 | 6 => 3,
        5 | 7 => 2,
        9 => {
            if nib(f, 8) == 0 {
                1
            } else if width == 8 {
                3
            } else {
                2
            }
        }
        0xA => {
            if matches!(nib(f, 8), 2 | 4 | 5) {
                2
            } else {
                1
            }
        }
        // (C0: an address word for operand types 0 and 2, the value (two words at width 8) for 4; C1 to C3 one word)
        0xC if width == 0 => match nib(f, 8) {
            4 if nib(f, 20) == 8 => 3,
            0 | 2 | 4 => 2,
            _ => 1,
        },
        _ => 1,
    };
    if n <= w.len() { n } else { 0 }
}

fn width_of(f: u32, nibble: u32) -> Result<Width, Unsupported> {
    Width::from_nibble(nibble).ok_or(Unsupported::BadWidth(f))
}

/// One opcode (`w`, exactly its words) decoded; `code_len`: the size of the main module's code.
fn decode_one(w: &[u32], code_len: u64) -> Result<Op, Unsupported> {
    let f = w[0];
    let word = |i: usize| w.get(i).copied().unwrap_or(0);
    let rel = imm64(f & 0xFF, word(1));
    let op = match f >> 28 {
        0 => {
            // (a store into main's code: compiled ahead of time, never read from memory)
            if nib(f, 20) == 0 && rel < code_len {
                return Err(Unsupported::WritesCode);
            }
            let width = width_of(f, nib(f, 24))?;
            let value = if width == Width::B8 { imm64(word(2), word(3)) } else { u64::from(word(2)) };
            Op::Store { width, region: nib(f, 20) as u8, reg: reg(f, 16), offset: rel, value }
        }
        1 => {
            let width = width_of(f, nib(f, 24))?;
            // (cut to the width as dmnt's GetNextVmInt reads it)
            let value = if width == Width::B8 { imm64(word(2), word(3)) } else { width.mask(u64::from(word(2))) };
            Op::IfMemory { width, region: nib(f, 20) as u8, cond: Cond::from_nibble(nib(f, 16)), offset: rel, value }
        }
        2 => {
            if nib(f, 24) == 1 {
                Op::Else
            } else {
                Op::End
            }
        }
        3 => {
            if nib(f, 24) == 0 {
                Op::LoopStart { reg: reg(f, 16), iters: word(1) }
            } else {
                Op::LoopEnd { reg: reg(f, 16) }
            }
        }
        4 => Op::LoadImm { reg: reg(f, 16), value: imm64(word(1), word(2)) },
        5 => {
            let from = match nib(f, 12) {
                0 => LoadFrom::Region(nib(f, 20) as u8),
                1 => LoadFrom::Register,
                _ => return Err(Unsupported::Opcode(f)),
            };
            Op::LoadMem { width: width_of(f, nib(f, 24))?, reg: reg(f, 16), from, offset: rel }
        }
        6 => Op::StoreImm {
            width: width_of(f, nib(f, 24))?,
            reg: reg(f, 16),
            offset_reg: (nib(f, 8) != 0).then_some(reg(f, 4)),
            increment: nib(f, 12) != 0,
            value: imm64(word(1), word(2)),
        },
        7 => Op::ArithImm {
            width: width_of(f, nib(f, 24))?,
            reg: reg(f, 16),
            op: Arith::from_nibble(nib(f, 12)),
            value: word(1),
        },
        8 => Op::IfButtons { mask: f & 0x0FFF_FFFF },
        9 => {
            let width = width_of(f, nib(f, 24))?;
            let rhs = if nib(f, 8) == 0 {
                Rhs::Register(reg(f, 4))
            } else if width == Width::B8 {
                Rhs::Value(imm64(word(1), word(2)))
            } else {
                // (cut to the width, as dmnt's GetNextVmInt)
                Rhs::Value(width.mask(u64::from(word(1))))
            };
            Op::Arith { width, op: Arith::from_nibble(nib(f, 20)), dst: reg(f, 16), src: reg(f, 12), rhs }
        }
        0xA => {
            let m = nib(f, 4) as u8;
            let imm = imm64(f & 0xF, word(1));
            let at = match nib(f, 8) {
                0 => StoreAt::Reg,
                1 => StoreAt::RegPlusReg(m),
                2 => StoreAt::RegPlusImm(imm),
                3 => StoreAt::RegionPlusReg(m),
                4 => StoreAt::RegionPlusImm(m, imm),
                5 => StoreAt::RegionPlusRegPlusImm(m, imm),
                _ => return Err(Unsupported::Opcode(f)),
            };
            Op::StoreReg {
                width: width_of(f, nib(f, 24))?,
                src: reg(f, 20),
                addr_reg: reg(f, 16),
                increment: nib(f, 12) != 0,
                at,
            }
        }
        0xC => match f >> 24 {
            0xC0 => {
                let (a4, a0) = (nib(f, 4) as u8, nib(f, 0) as u8);
                let width_nibble = nib(f, 20);
                let addr = imm64(f & 0xF, word(1));
                let rhs = match nib(f, 8) {
                    0 => Operand::RegionImm(a4, addr),
                    1 => Operand::RegionReg(a4, a0),
                    2 => Operand::RegImm(a4, addr),
                    3 => Operand::RegReg(a4, a0),
                    4 => Operand::Value(if width_nibble == 8 {
                        imm64(word(1), word(2))
                    } else {
                        width_of(f, width_nibble)?.mask(u64::from(word(1)))
                    }),
                    5 => Operand::Register(a4),
                    _ => return Err(Unsupported::Opcode(f)),
                };
                Op::IfRegister {
                    width: width_of(f, width_nibble)?,
                    cond: Cond::from_nibble(nib(f, 16)),
                    reg: reg(f, 12),
                    rhs,
                }
            }
            0xC1 => Op::SaveRestore { dst: reg(f, 16), src: reg(f, 8), op: SaveOp::from_nibble(nib(f, 4)) },
            0xC2 => Op::SaveRestoreMask { op: SaveOp::from_nibble(nib(f, 20)), mask: (f & 0xFFFF) as u16 },
            0xC3 => Op::Static { index: ((f >> 4) & 0xFF) as u8, reg: reg(f, 0) },
            _ => return Err(Unsupported::Opcode(f)),
        },
        _ => return Err(Unsupported::Opcode(f)),
    };
    Ok(op)
}

/// A cheat's opcodes, decoded and checked: every one is one the VM runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Program {
    ops: Vec<Op>,
}

impl Program {
    /// The opcodes of `words`, or why the VM cannot run them. `code_len` is the size of the main module's code (its
    /// code's end less its base): a store of opcode 0 into region 0 below it is a write into the game's code.
    pub fn decode(words: &[u32], code_len: u64) -> Result<Self, Unsupported> {
        let mut ops = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let len = op_len(&words[i..]);
            if len == 0 {
                return Err(Unsupported::CutShort(words[i]));
            }
            ops.push(decode_one(&words[i..i + len], code_len)?);
            i += len;
        }
        Ok(Self { ops })
    }

    /// The opcodes, in order.
    #[must_use]
    pub fn ops(&self) -> &[Op] {
        &self.ops
    }

    /// A heading: no opcodes, or only one, a block's end or else (a section's title in the list, with no switch).
    #[must_use]
    pub fn is_heading(&self) -> bool {
        match self.ops.as_slice() {
            [] => true,
            [only] => matches!(only, Op::End | Op::Else),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: u64 = 0x100;

    fn one(words: &[u32]) -> Op {
        let p = Program::decode(words, CODE).expect("decodes");
        assert_eq!(p.ops().len(), 1, "{words:08X?}");
        p.ops()[0]
    }

    #[test]
    fn each_opcode_decodes() {
        assert_eq!(
            one(&[0x0811_0012, 0x3456_7890, 0xAABB_CCDD, 0x1122_3344]),
            Op::Store { width: Width::B8, region: 1, reg: 1, offset: 0x12_3456_7890, value: 0xAABB_CCDD_1122_3344 }
        );
        assert_eq!(
            one(&[0x1215_0000, 0x10, 0x0001_FFFF]),
            Op::IfMemory { width: Width::B2, region: 1, cond: Cond::Eq, offset: 0x10, value: 0xFFFF }
        );
        assert_eq!(one(&[0x2000_0000]), Op::End);
        assert_eq!(one(&[0x2100_0000]), Op::Else);
        assert_eq!(one(&[0x2200_0000]), Op::End);
        assert_eq!(one(&[0x3003_0000, 7]), Op::LoopStart { reg: 3, iters: 7 });
        assert_eq!(one(&[0x3103_0000]), Op::LoopEnd { reg: 3 });
        assert_eq!(one(&[0x4002_0000, 1, 2]), Op::LoadImm { reg: 2, value: 0x1_0000_0002 });
        assert_eq!(
            one(&[0x5813_0000, 0x10]),
            Op::LoadMem { width: Width::B8, reg: 3, from: LoadFrom::Region(1), offset: 0x10 }
        );
        assert_eq!(
            one(&[0x5403_1000, 8]),
            Op::LoadMem { width: Width::B4, reg: 3, from: LoadFrom::Register, offset: 8 }
        );
        assert_eq!(
            one(&[0x6401_1120, 0, 0xBEEF]),
            Op::StoreImm { width: Width::B4, reg: 1, offset_reg: Some(2), increment: true, value: 0xBEEF }
        );
        assert_eq!(one(&[0x7801_3000, 4]), Op::ArithImm { width: Width::B8, reg: 1, op: Arith::Shl, value: 4 });
        assert_eq!(one(&[0x8000_0010]), Op::IfButtons { mask: 0x10 });
        assert_eq!(
            one(&[0x9801_2010]),
            Op::Arith { width: Width::B8, op: Arith::Add, dst: 1, src: 2, rhs: Rhs::Register(1) }
        );
        assert_eq!(
            one(&[0x9121_2100, 0x1FF]),
            Op::Arith { width: Width::B1, op: Arith::Mul, dst: 1, src: 2, rhs: Rhs::Value(0xFF) }
        );
        assert_eq!(
            one(&[0xA812_0410, 0x40]),
            Op::StoreReg {
                width: Width::B8,
                src: 1,
                addr_reg: 2,
                increment: false,
                at: StoreAt::RegionPlusImm(1, 0x40)
            }
        );
        assert_eq!(
            one(&[0xC045_1010, 0x10]),
            Op::IfRegister { width: Width::B4, cond: Cond::Eq, reg: 1, rhs: Operand::RegionImm(1, 0x10) }
        );
        assert_eq!(
            one(&[0xC085_0400, 1, 2]),
            Op::IfRegister { width: Width::B8, cond: Cond::Eq, reg: 0, rhs: Operand::Value(0x1_0000_0002) }
        );
        assert_eq!(one(&[0xC102_0110]), Op::SaveRestore { dst: 2, src: 1, op: SaveOp::Save });
        assert_eq!(one(&[0xC230_0006]), Op::SaveRestoreMask { op: SaveOp::ClearRegister, mask: 6 });
        assert_eq!(one(&[0xC300_0801]), Op::Static { index: 0x80, reg: 1 });
    }

    #[test]
    fn opcodes_follow_one_another_by_their_lengths() {
        // (an operand word of 20000000 is the 1's value, not an end)
        let p = Program::decode(&[0x1410_0000, 0x10, 0x2000_0000, 0x2000_0000], CODE).expect("decodes");
        assert_eq!(p.ops().len(), 2);
        assert_eq!(p.ops()[1], Op::End);
    }

    #[test]
    fn what_the_vm_does_not_run() {
        assert_eq!(Program::decode(&[0x0410_0000, 0x10], CODE), Err(Unsupported::CutShort(0x0410_0000)));
        assert_eq!(Program::decode(&[0xC400_0000, 0, 0], CODE), Err(Unsupported::Opcode(0xC400_0000)));
        assert_eq!(Program::decode(&[0xF000_0000], CODE), Err(Unsupported::Opcode(0xF000_0000)));
        assert_eq!(Program::decode(&[0xB000_0000], CODE), Err(Unsupported::Opcode(0xB000_0000)));
        assert_eq!(Program::decode(&[0x5410_2000, 0], CODE), Err(Unsupported::Opcode(0x5410_2000)));
        assert_eq!(Program::decode(&[0xA410_0600, 0], CODE), Err(Unsupported::Opcode(0xA410_0600)));
        assert_eq!(Program::decode(&[0xC040_0600], CODE), Err(Unsupported::Opcode(0xC040_0600)));
        assert_eq!(Program::decode(&[0x0310_0000, 0, 0], CODE), Err(Unsupported::BadWidth(0x0310_0000)));
        assert_eq!(Program::decode(&[0x7301_0000, 0], CODE), Err(Unsupported::BadWidth(0x7301_0000)));
        assert_eq!(Program::decode(&[0xC035_0400, 0], CODE), Err(Unsupported::BadWidth(0xC035_0400)));
    }

    #[test]
    fn a_store_into_the_code_is_not_supported() {
        assert_eq!(Program::decode(&[0x0400_0000, 0xFC, 0], CODE), Err(Unsupported::WritesCode));
        // (main's data, past the code, and the heap at any offset are fine)
        assert!(Program::decode(&[0x0400_0000, 0x100, 0], CODE).is_ok());
        assert!(Program::decode(&[0x0410_0000, 0x10, 0], CODE).is_ok());
    }

    #[test]
    fn headings() {
        assert!(Program::decode(&[], CODE).expect("decodes").is_heading());
        assert!(Program::decode(&[0x2000_0000], CODE).expect("decodes").is_heading());
        assert!(!Program::decode(&[0x2000_0000, 0x2000_0000], CODE).expect("decodes").is_heading());
        assert!(!Program::decode(&[0x8000_0010], CODE).expect("decodes").is_heading());
    }

    #[test]
    fn arithmetic_and_comparisons() {
        assert_eq!(Arith::Add.apply(u64::MAX, 2), 1);
        assert_eq!(Arith::Sub.apply(0, 1), u64::MAX);
        assert_eq!(Arith::Mul.apply(3, 5), 15);
        assert_eq!(Arith::Shl.apply(1, 4), 16);
        assert_eq!(Arith::Shl.apply(1, 64), 0);
        assert_eq!(Arith::Shr.apply(16, 4), 1);
        assert_eq!(Arith::Shr.apply(16, 70), 0);
        assert_eq!(Arith::And.apply(0b1100, 0b1010), 0b1000);
        assert_eq!(Arith::Or.apply(0b1100, 0b1010), 0b1110);
        assert_eq!(Arith::Not.apply(0, 7), u64::MAX);
        assert_eq!(Arith::Xor.apply(0b1100, 0b1010), 0b0110);
        assert_eq!(Arith::Move.apply(9, 7), 9);
        assert_eq!(Arith::from_nibble(0xF), Arith::Move);
        assert!(Cond::Gt.holds(2, 1) && !Cond::Gt.holds(1, 1));
        assert!(Cond::Ge.holds(1, 1) && Cond::Lt.holds(0, 1) && Cond::Le.holds(1, 1));
        assert!(Cond::Eq.holds(4, 4) && Cond::Ne.holds(4, 5));
        assert!(!Cond::Never.holds(4, 4));
        assert_eq!(Width::B2.mask(0x1_2345), 0x2345);
    }
}
