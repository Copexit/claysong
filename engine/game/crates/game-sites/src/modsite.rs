//! The mods' own hook sites: the unsafe tier's slots.
//!
//! The engine's sites each have a flag and a slot of their own, named for the lifted code. A mod's site cannot: the
//! game side is built before any mod is known. So a mod's site is a numbered slot of one pool, which the build places
//! as the site `modsite.s<k>` (the builder's `sites::modsites`): the lift emits at it what it emits at any site,
//!
//! ```c
//! if (hos_site_on_modsite_s<k>) hos_site_fn_modsite_s<k>(c);   // an event or a filter: the slot's trampoline,
//!                                                             // which calls hos_modsite_call(c, k)
//! hos_modsite_value_<k>                                       // read by a data rule's code (mul_f32, scale_f32)
//! ```
//!
//! with `k` the slot the build gave it (the game folder's `mod_sites.txt` says which mod's site each is). Those
//! symbols are made by `build.rs`, one set a slot. A dormant slot costs a byte load and a predicted branch. The call reads the site's arguments from the registers as the
//! slot's definition says, hands them to the one handler (the mod API's hooks service), and writes back what a filter
//! changed: registers only, never memory. The handler is called on whatever thread reached the site; it decides what
//! may run there.

#![allow(non_upper_case_globals)]

use core::ffi::c_int;
use std::sync::atomic::{AtomicPtr, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, RwLock};

use guest::GuestCtx;
use host_sys::Ctx;

/// Slots in the pool (the lifted code declares its arrays with this size).
pub const SLOTS: usize = 256;
/// Arguments one slot reads at most.
pub const ARGS: usize = 8;

// (each slot's flag, trampoline and value, and the tables ON and VALUE of them)
include!(concat!(env!("OUT_DIR"), "/modsite_gen.rs"));

/// An argument's type, as a site's `args` names it (`"x19:ptr:anim"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ArgType {
    /// A guest pointer.
    Ptr = 0,
    /// 64 bits, unsigned.
    U64,
    /// 64 bits, signed.
    I64,
    /// 32 bits, unsigned.
    U32,
    /// 32 bits, signed.
    I32,
    /// 16 bits, unsigned.
    U16,
    /// 16 bits, signed.
    I16,
    /// 8 bits, unsigned.
    U8,
    /// 8 bits, signed.
    I8,
    /// A byte that is 0 or not.
    Bool,
    /// A float (an `s` register).
    F32,
    /// A double (a `d` register).
    F64,
}

impl ArgType {
    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => ArgType::Ptr,
            1 => ArgType::U64,
            2 => ArgType::I64,
            3 => ArgType::U32,
            4 => ArgType::I32,
            5 => ArgType::U16,
            6 => ArgType::I16,
            7 => ArgType::U8,
            8 => ArgType::I8,
            9 => ArgType::Bool,
            10 => ArgType::F32,
            11 => ArgType::F64,
            _ => return None,
        })
    }

    /// The value as this type reads it from a register's 64 bits (a signed type sign-extended, a float's bits in
    /// the low bytes).
    #[must_use]
    pub fn read(self, reg: u64) -> u64 {
        match self {
            ArgType::U32 | ArgType::F32 => u64::from(reg as u32),
            ArgType::I32 => i64::from(reg as u32 as i32) as u64,
            ArgType::U16 => u64::from(reg as u16),
            ArgType::I16 => i64::from(reg as u16 as i16) as u64,
            ArgType::U8 => u64::from(reg as u8),
            ArgType::I8 => i64::from(reg as u8 as i8) as u64,
            ArgType::Bool => u64::from(reg as u8 != 0),
            ArgType::Ptr | ArgType::U64 | ArgType::I64 | ArgType::F64 => reg,
        }
    }

    /// The 64 bits a register holds after `value` is written back to it (a `w` or `s` write clears the upper bits).
    #[must_use]
    pub fn write(self, value: u64) -> u64 {
        match self {
            ArgType::Ptr | ArgType::U64 | ArgType::I64 | ArgType::F64 => value,
            ArgType::U16 | ArgType::I16 => u64::from(value as u16),
            ArgType::U8 | ArgType::I8 => u64::from(value as u8),
            ArgType::Bool => u64::from(value != 0),
            ArgType::U32 | ArgType::I32 | ArgType::F32 => u64::from(value as u32),
        }
    }
}

/// One argument of a slot: its register (`x`, `w`, `s` or `d` and a number) and its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arg {
    /// `b'x'`, `b'w'`, `b's'` or `b'd'`.
    pub reg: u8,
    /// The register's number.
    pub n: u8,
    /// Its type.
    pub ty: ArgType,
}

impl Arg {
    fn pack(self) -> u32 {
        u32::from(self.reg) | u32::from(self.n) << 8 | u32::from(self.ty as u8) << 16 | 1 << 24
    }

    fn unpack(v: u32) -> Option<Self> {
        if v >> 24 == 0 {
            return None;
        }
        Some(Arg { reg: v as u8, n: (v >> 8) as u8, ty: ArgType::from_u8((v >> 16) as u8)? })
    }

    fn integer(self) -> bool {
        self.reg == b'x' || self.reg == b'w'
    }

    /// Its value in a guest context, as its type reads it.
    #[must_use]
    pub fn read_from(self, g: &GuestCtx<'_>) -> u64 {
        let reg = if self.integer() { g.x(usize::from(self.n)) } else { g.vreg_u64(usize::from(self.n)) };
        self.ty.read(reg)
    }

    /// Writes `v` back into its register (a vector register's other bits cleared, as an `s` or `d` write does).
    pub fn write_to(self, g: &mut GuestCtx<'_>, v: u64) {
        let w = self.ty.write(v);
        if self.integer() {
            g.set_x(usize::from(self.n), w);
        } else {
            g.set_vreg_u64(usize::from(self.n), w);
        }
    }
}

/// Why a slot's definition was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DefineError {
    /// The slot is past the pool.
    #[error("mod site slot {0} is past the pool's {SLOTS}")]
    Slot(u32),
    /// More arguments than a slot reads.
    #[error("a mod site reads at most {ARGS} arguments")]
    TooManyArguments,
    /// A register that is not `x`/`w` 0 to 30 or `s`/`d` 0 to 31.
    #[error("argument {0}'s register is not x0-x30, w0-w30, s0-s31 or d0-d31")]
    Register(usize),
}

/// One visit of a slot: its arguments' values as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Visit {
    /// The slot.
    pub slot: u32,
    /// How many arguments.
    pub nargs: usize,
    /// Their values (a float's bits in the low bytes).
    pub v: [u64; ARGS],
}

/// What a handler answers: the site's answer (read by the forms that ask one), and whether `visit.v` holds values to
/// write back into the registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Answer {
    /// The site's answer.
    pub answer: i32,
    /// Write the visit's values back.
    pub write_back: bool,
}

/// The handler of every mod site, called on the thread that reached it.
pub type ModsiteHandler = Arc<dyn Fn(&mut Visit, &mut GuestCtx<'_>) -> Answer + Send + Sync>;

static DEFS: [[AtomicU32; ARGS]; SLOTS] = [const { [const { AtomicU32::new(0) }; ARGS] }; SLOTS];
static NARGS: [AtomicU8; SLOTS] = [const { AtomicU8::new(0) }; SLOTS];
static HANDLER: RwLock<Option<ModsiteHandler>> = RwLock::new(None);

/// Defines a slot's arguments, before it is turned on (main thread).
pub fn define(slot: u32, args: &[Arg]) -> Result<(), DefineError> {
    let s = slot as usize;
    if s >= SLOTS {
        return Err(DefineError::Slot(slot));
    }
    if args.len() > ARGS {
        return Err(DefineError::TooManyArguments);
    }
    for (i, a) in args.iter().enumerate() {
        let ok = match a.reg {
            b'x' | b'w' => a.n <= 30,
            b's' | b'd' => a.n <= 31,
            _ => false,
        };
        if !ok {
            return Err(DefineError::Register(i));
        }
    }
    for (i, cell) in DEFS[s].iter().enumerate() {
        cell.store(args.get(i).map_or(0, |a| a.pack()), Ordering::Release);
    }
    NARGS[s].store(args.len() as u8, Ordering::Release);
    Ok(())
}

/// The handler of every slot (`None`: none, every slot answers 0).
pub fn set_handler(h: Option<ModsiteHandler>) {
    *HANDLER.write().unwrap_or_else(std::sync::PoisonError::into_inner) = h;
}

/// Turns a slot on or off (its flag: one store).
pub fn enable(slot: u32, on: bool) {
    if let Some(f) = ON.get(slot as usize) {
        f.store(u8::from(on), Ordering::Release);
    }
}

/// A data rule's factor (0: off), one atomic store of the float's bits.
pub fn set_value(slot: u32, v: f32) {
    if let Some(c) = VALUE.get(slot as usize) {
        c.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// (a fake game's, the feature `fake`) Whether a slot is on now.
#[cfg(feature = "fake")]
#[must_use]
pub fn fake_on(slot: u32) -> bool {
    ON.get(slot as usize).is_some_and(|f| f.load(Ordering::Acquire) != 0)
}

/// (a fake game's) A data rule's factor now (0: off).
#[cfg(feature = "fake")]
#[must_use]
pub fn fake_value(slot: u32) -> f32 {
    VALUE.get(slot as usize).map_or(0.0, |c| f32::from_bits(c.load(Ordering::Relaxed)))
}

/// (a fake game's) The game reaching slot `slot` with the registers `c`: its call, as the lifted hook makes it.
#[cfg(feature = "fake")]
pub fn fake_call(c: &mut Ctx, slot: u32) -> c_int {
    // SAFETY: a context the caller holds, for this call.
    unsafe { hos_modsite_call(c, slot) }
}

/// (a fake game's) Every slot off, its factor 0 and its arguments none, for a new game: the pool is process-wide.
#[cfg(feature = "fake")]
pub fn fake_reset() {
    for f in ON {
        f.store(0, Ordering::Release);
    }
    for v in VALUE {
        v.store(0, Ordering::Relaxed);
    }
    for n in &NARGS {
        n.store(0, Ordering::Release);
    }
    set_handler(None);
}

fn args_of(slot: usize) -> ([Option<Arg>; ARGS], usize) {
    let n = usize::from(NARGS[slot].load(Ordering::Acquire)).min(ARGS);
    let mut out = [None; ARGS];
    for (i, o) in out.iter_mut().enumerate().take(n) {
        *o = Arg::unpack(DEFS[slot][i].load(Ordering::Acquire));
    }
    (out, n)
}

/// The lifted hook's call, one function for every slot.
///
/// # Safety
///
/// `c` must be the context the lifted code handed the hook now running on this thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_modsite_call(c: *mut Ctx, slot: u32) -> c_int {
    let s = slot as usize;
    if s >= SLOTS {
        return 0;
    }
    let Some(handler) = HANDLER.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone() else { return 0 };
    // SAFETY: the caller's contract.
    let Some(mut g) = (unsafe { GuestCtx::from_raw(c) }) else { return 0 };
    let (args, n) = args_of(s);
    let mut visit = Visit { slot, nargs: n, v: [0; ARGS] };
    for (i, a) in args.iter().enumerate().take(n) {
        visit.v[i] = a.map_or(0, |a| a.read_from(&g));
    }
    let timed = crate::stats::begin(crate::stats::Counted::Slot(s));
    let answer = handler(&mut visit, &mut g);
    crate::stats::end(crate::stats::Counted::Slot(s), timed);
    if answer.write_back {
        for (i, a) in args.iter().enumerate().take(n) {
            if let Some(a) = a {
                a.write_to(&mut g, visit.v[i]);
            }
        }
    }
    answer.answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_read_and_written_at_their_type() {
        assert_eq!(ArgType::I32.read(0xffff_ffff), u64::MAX, "sign-extended");
        assert_eq!(ArgType::U16.read(0x1_2345), 0x2345);
        assert_eq!(ArgType::Bool.read(0x100), 0, "only the low byte");
        assert_eq!(ArgType::U32.write(0x1_0000_0002), 2, "a w write clears the upper half");
        assert_eq!(ArgType::F64.write(u64::MAX), u64::MAX);
    }

    #[test]
    fn a_slot_is_called_with_its_arguments_and_writes_back() {
        define(200, &[Arg { reg: b'w', n: 1, ty: ArgType::U32 }, Arg { reg: b's', n: 0, ty: ArgType::F32 }]).unwrap();
        set_handler(Some(Arc::new(|v: &mut Visit, _g: &mut GuestCtx<'_>| {
            if v.slot != 200 {
                return Answer::default();
            }
            v.v[0] += 1;
            v.v[1] = u64::from(2.0f32.to_bits());
            Answer { answer: 7, write_back: true }
        })));
        let mut raw = Ctx::zeroed();
        raw.x[1] = 0xdead_0000_0004;
        raw.vreg[0] = [u64::from(1.0f32.to_bits()), 99];
        // SAFETY: a context of ours.
        let r = unsafe { hos_modsite_call(&raw mut raw, 200) };
        assert_eq!(r, 7);
        assert_eq!(raw.x[1], 5, "read as a u32, written back as a w write");
        assert_eq!(raw.vreg[0], [u64::from(2.0f32.to_bits()), 0]);
        // (the slot's trampoline, which the lifted hook calls, is the same call)
        let tramp = hos_site_fn_modsite_s200.load(Ordering::Relaxed);
        // SAFETY: the generated trampoline, of this type.
        let f = unsafe { std::mem::transmute::<*mut (), unsafe extern "C" fn(*mut Ctx) -> c_int>(tramp) };
        // SAFETY: a context of ours.
        assert_eq!(unsafe { f(&raw mut raw) }, 7);
        assert_eq!(define(256, &[]), Err(DefineError::Slot(256)));
    }

    #[test]
    fn each_slots_symbols_are_the_ones_the_build_places() {
        assert_eq!(ON.len(), SLOTS);
        enable(7, true);
        assert_eq!(hos_site_on_modsite_s7.load(Ordering::Relaxed), 1);
        enable(7, false);
        set_value(255, 0.5);
        assert_eq!(hos_modsite_value_255.load(Ordering::Relaxed), 0.5f32.to_bits());
        set_value(255, 0.0);
        assert!(!hos_site_fn_modsite_s201.load(Ordering::Relaxed).is_null());
        assert_eq!(define(1, &[Arg { reg: b'x', n: 31, ty: ArgType::Ptr }]), Err(DefineError::Register(0)));
    }
}
