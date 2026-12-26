//! The site table `build.rs` makes from the site tables (`game/sites/sites.toml`, the built-in mods'): every site's
//! symbols, values and tables.
#![allow(non_upper_case_globals)]

use core::ffi::{c_int, c_void};
use core::sync::atomic::{AtomicPtr, AtomicU8, AtomicU16, AtomicU32, AtomicU64};

use host_sys::Ctx;

/// A site's form, as its table entry gives it (`at`): where the hook is and what its answer means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// At the function's entry; with `can_return`, a non-zero answer returns at once.
    Entry,
    /// At the function's return.
    Return,
    /// After an instruction.
    After,
    /// Before an instruction.
    Before,
    /// In place of a call: the callback does the call's work (it calls the game's function itself).
    Replace,
    /// At a branch: a non-zero answer takes it.
    Branch,
    /// At a condition: a non-zero answer allows what follows.
    Allow,
    /// A jump: a non-zero answer jumps.
    Jump,
}

/// What the site table says of a site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiteForm {
    /// Its form.
    pub form: Form,
    /// Whether it is reached on the serial thread only (the game's main thread), never a worker.
    pub serial: bool,
    /// Whether an entry site returns when the answer is not 0.
    pub can_return: bool,
    /// Its arguments as the table writes them: `"x19:ptr:anim w9:u32:letters s0:f32:time"`.
    pub args: &'static str,
}

impl SiteForm {
    /// Whether the hook reads the site's answer (an entry that can return, a branch, an allow or a jump; a replace
    /// site's callback does the instruction's work, so its answer is the work's).
    #[must_use]
    pub fn reads_answer(&self) -> bool {
        (self.form == Form::Entry && self.can_return) || matches!(self.form, Form::Branch | Form::Allow | Form::Jump)
    }
}

/// The C type of a hook's slot: what the lifted code calls.
pub type CSiteFn = unsafe extern "C" fn(*mut Ctx) -> c_int;

/// One site: its name, its two symbols, its two trampolines and what the table says of it.
pub(crate) struct SiteDef {
    pub name: &'static str,
    pub on: &'static AtomicU8,
    pub slot: &'static AtomicPtr<()>,
    pub dispatch: CSiteFn,
    pub plain: CSiteFn,
    pub outcome: bool,
    /// Who defines it: `"core"`, a built-in mod's id (`"system/text"`), or `""` for a site no table of this checkout
    /// has.
    pub owner: &'static str,
    pub form: Option<SiteForm>,
}

/// A value's storage, by its width.
#[derive(Clone, Copy)]
pub(crate) enum ValueCell {
    #[allow(dead_code, reason = "no value of the tables is 8 bits now; the generator makes one when a value is")]
    U8(&'static AtomicU8),
    #[allow(dead_code, reason = "no value of the tables is 16 bits now; the generator makes one when a value is")]
    U16(&'static AtomicU16),
    U32(&'static AtomicU32),
    U64(&'static AtomicU64),
}

/// One value of a data rule.
pub(crate) struct ValueDef {
    pub name: &'static str,
    pub cell: fn() -> ValueCell,
}

/// One table of a data rule.
pub(crate) struct TableDef {
    pub name: &'static str,
    pub at: &'static AtomicPtr<c_void>,
    pub readers: &'static AtomicU32,
}

include!(concat!(env!("OUT_DIR"), "/sites_gen.rs"));
