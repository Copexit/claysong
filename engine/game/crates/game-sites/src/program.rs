//! Rules at a site: a mod's rules (site-table's [`rules`](site_table::rules), as written) checked against the site's
//! arguments and the mod's snapshot ([`compile`]), and one native interpreter a site that runs every running mod's
//! rules there, in load order ([`Program`]), as one connection of the site's chain.
//!
//! A hit runs each rule whose `when` holds, in order:
//!
//! - a **change** (`set`, `scale`, `add`, `min`, `max`, `or`, `and`) reads its place (an argument's register, or a
//!   field through at most two pointers), applies the operand (a constant or a snapshot value) and writes it back
//!   when it changed. Floats are worked in the place's precision (an f32's product or sum, correctly rounded); integers
//!   wrap at the place's width;
//! - a **keep** multiplies a factor into each of its fields' engine tables ([`KeepTable`], one a field of a site,
//!   shared by every mod's rules on it, so several mods' factors compose); once every rule has run, each table that
//!   was touched sets its field to the game's own value times the product. A field never scaled is left alone at a
//!   product of 1; one scaled before gets the game's value back. When no rule keeps a field any more, its table gives
//!   every field it still holds the game's value back ([`KeepTable::restore`]);
//! - a **capture** puts places and a bounded string into the rule's [`capture::Buffer`], which the script reads at
//!   its next frame;
//! - an **answer** (a serial site whose form reads its answer) becomes the site's answer, over the rest of the chain's.
//!
//! A place that cannot be read (a null or unmapped pointer) makes its comparison false and its rule do nothing.
//! Each rule's [`Tier`] is what it reaches: a field, a pointer argument changed or a site of the mod's own is
//! `hooks.unsafe`; a change or an answer at the game's site `hooks.change`; a capture of arguments `hooks.observe`.

use std::sync::{Arc, Mutex, PoisonError};

use guest::GuestCtx;
pub use site_table::ArgType;
use site_table::rules::{Action, CaptureKind, Cmp, Op, Operand, Place, RuleDef};
use site_table::snapshot::{Layout, SnapType};
use site_table::{Arg, RegClass};

use crate::capture::{self, Buffer};
use crate::snapshot::{self, SnapshotId};
use crate::{SiteCx, SiteId};

/// Distinct kept fields one site's program holds at most.
pub const KEEPS: usize = 16;
/// Fields one keep table remembers (the oldest stepped makes room for a new one).
pub const KEPT: usize = 64;
/// Rules one site's program runs at most (every mod's together).
pub const RULES_A_SITE: usize = 64;

/// The hooks tier a rule needs, by what it reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// Captures of a core site's arguments.
    Observe,
    /// Changes and answers at a core site's arguments.
    Change,
    /// Fields through pointers, pointer arguments changed, a mod's own sites.
    Unsafe,
}

impl Tier {
    /// Its permission's name.
    #[must_use]
    pub fn permission(self) -> &'static str {
        match self {
            Tier::Observe => "hooks.observe",
            Tier::Change => "hooks.change",
            Tier::Unsafe => "hooks.unsafe",
        }
    }
}

/// Where a value is read and written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Loc {
    /// A register of the site's arguments.
    Reg { class: RegClass, n: u8, ty: ArgType },
    /// A field: X register `root` plus `offsets[0]`, through one pointer more (`deref`, `clear`'s bits cleared from
    /// it) plus `offsets[1]`.
    Field { root: u8, offsets: [u64; 2], deref: bool, clear: u64, ty: ArgType },
}

impl Loc {
    fn ty(self) -> ArgType {
        match self {
            Loc::Reg { ty, .. } | Loc::Field { ty, .. } => ty,
        }
    }
}

/// An operand.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Val {
    Num(f64),
    Snap { word: usize, ty: SnapType },
}

#[derive(Debug, Clone, Copy)]
struct Cond {
    loc: Loc,
    cmp: Cmp,
    with: Val,
}

enum Act {
    Change { op: Op, loc: Loc, by: Val },
    Keep { fields: Vec<(Loc, Arc<KeepTable>)>, by: Val },
    Capture { buffer: Arc<Buffer>, values: Vec<Loc>, text: Option<(Loc, usize, bool)> },
    Answer(Val),
}

/// A rule checked against its site and its mod's snapshot: what a hit runs.
pub struct Compiled {
    site: SiteId,
    snap: Option<SnapshotId>,
    when: Vec<Cond>,
    act: Act,
    tier: Tier,
}

impl core::fmt::Debug for Compiled {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Compiled").field("site", &self.site.name()).field("tier", &self.tier).finish_non_exhaustive()
    }
}

/// A rule's capture, for the script that reads it: its name, its buffer and its values' types.
#[derive(Clone)]
pub struct CaptureInfo {
    /// The name the script reads it by.
    pub name: String,
    /// Its buffer.
    pub buffer: Arc<Buffer>,
    /// Each value's type (its record holds the bits).
    pub types: Vec<ArgType>,
    /// Whether it holds a string.
    pub text: bool,
}

impl Compiled {
    /// Its site.
    #[must_use]
    pub fn site(&self) -> SiteId {
        self.site
    }

    /// The hooks tier it needs.
    #[must_use]
    pub fn tier(&self) -> Tier {
        self.tier
    }

    /// Its capture, for a capture rule.
    #[must_use]
    pub fn capture(&self, name: &str) -> Option<CaptureInfo> {
        let Act::Capture { buffer, values, text } = &self.act else { return None };
        Some(CaptureInfo {
            name: name.to_owned(),
            buffer: Arc::clone(buffer),
            types: values.iter().map(|l| l.ty()).collect(),
            text: text.is_some(),
        })
    }

    /// The keep tables it multiplies into.
    fn keeps(&self) -> impl Iterator<Item = &Arc<KeepTable>> {
        let fields = match &self.act {
            Act::Keep { fields, .. } => &fields[..],
            _ => &[],
        };
        fields.iter().map(|(_, t)| t)
    }
}

/// The site's arguments, as its row in the site tables names them.
fn site_args(site: SiteId) -> Result<Vec<Arg>, String> {
    let form = site.form().ok_or_else(|| format!("the site {} has no row in this Claysong's tables", site.name()))?;
    form.args.split_whitespace().map(Arg::parse).collect()
}

fn find_arg<'a>(args: &'a [Arg], name: &str) -> Option<&'a Arg> {
    args.iter().find(|a| a.name.as_deref() == Some(name) || format!("{}{}", a.class.letter(), a.reg) == name)
}

fn loc(args: &[Arg], p: &Place) -> Result<Loc, String> {
    match p {
        Place::Arg(name) => {
            let a = find_arg(args, name).ok_or_else(|| format!("{name}: not one of the site's arguments"))?;
            Ok(Loc::Reg { class: a.class, n: a.reg, ty: a.ty })
        }
        Place::Field { root, offsets, ty, clear } => {
            let a = find_arg(args, root).ok_or_else(|| format!("{root}: not one of the site's arguments"))?;
            if a.class != RegClass::X || !matches!(a.ty, ArgType::Ptr | ArgType::U64) {
                return Err(format!("{root}: a field starts from a pointer argument (an x register's ptr)"));
            }
            let (o, deref) = match offsets[..] {
                [o0] => ([o0, 0], false),
                [o0, o1] => ([o0, o1], true),
                _ => return Err("a field is at most two pointers deep".into()),
            };
            Ok(Loc::Field { root: a.reg, offsets: o, deref, clear: *clear, ty: *ty })
        }
    }
}

fn float(ty: ArgType) -> bool {
    matches!(ty, ArgType::F32 | ArgType::F64)
}

fn val(layout: &Layout, o: &Operand, for_ty: ArgType) -> Result<Val, String> {
    match o {
        Operand::Num(v) => {
            if !float(for_ty) && v.fract() != 0.0 {
                return Err(format!("{v}: a whole number for a {} place", for_ty.name()));
            }
            Ok(Val::Num(*v))
        }
        Operand::Snapshot { name, index } => {
            let f =
                layout.field(name).ok_or_else(|| format!("snapshot.{name}: the mod's snapshot has no such field"))?;
            if *index >= f.len || (!f.table && *index > 0) {
                return Err(format!("snapshot.{name}[{index}]: past its {} values", f.len));
            }
            if float(for_ty) != (f.ty == SnapType::F32) {
                return Err(format!(
                    "snapshot.{name} is {}, the place {}: a float for a float, a whole number for the rest",
                    f.ty.name(),
                    for_ty.name()
                ));
            }
            Ok(Val::Snap { word: f.at + index, ty: f.ty })
        }
    }
}

/// The engine's keep tables, one a field of a site (its site, register, offsets and type), shared by every rule that
/// keeps it, so its game values outlive a mod's reload.
type KeepKey = (usize, u8, [u64; 2], bool, u64);
static KEEP_TABLES: Mutex<Vec<(KeepKey, Arc<KeepTable>)>> = Mutex::new(Vec::new());

fn keep_table(site: SiteId, l: Loc) -> Option<Arc<KeepTable>> {
    let Loc::Field { root, offsets, deref, clear, .. } = l else { return None };
    let key = (site.0, root, offsets, deref, clear);
    let mut all = KEEP_TABLES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, t)) = all.iter().find(|(k, _)| *k == key) {
        return Some(Arc::clone(t));
    }
    let t = Arc::new(KeepTable::new());
    all.push((key, Arc::clone(&t)));
    Some(t)
}

/// Every keep table the engine has, for the hooks service to give back the ones no program uses any more.
#[must_use]
pub fn keep_tables() -> Vec<Arc<KeepTable>> {
    KEEP_TABLES.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|(_, t)| Arc::clone(t)).collect()
}

/// A rule of mod `owner` checked against its site and the mod's snapshot (`layout`, published in `snap`): what a hit
/// runs, or what is wrong, in words for the mod's author.
pub fn compile(owner: &str, rule: &RuleDef, layout: &Layout, snap: Option<SnapshotId>) -> Result<Compiled, String> {
    let site = SiteId::by_name(&rule.site).ok_or_else(|| format!("this Claysong has no hook site {}", rule.site))?;
    if site.is_outcome() {
        return Err(format!(
            "the site {} changes the game's outcome on a worker thread: only its engine callback runs there",
            site.name()
        ));
    }
    let form = site.form().ok_or_else(|| format!("the site {} has no row in this Claysong's tables", site.name()))?;
    let args = site_args(site)?;
    let site_owner = site.owner();
    let own = !site_owner.is_empty() && site_owner != site_table::CORE;
    if own && site_owner != owner {
        return Err(format!("the site {} is {site_owner}'s: a mod uses the game's sites and its own", site.name()));
    }
    let mut tier = if own { Tier::Unsafe } else { Tier::Observe };
    let mut reach = |l: Loc, changes: bool| {
        let t = match l {
            Loc::Field { .. } => Tier::Unsafe,
            Loc::Reg { ty: ArgType::Ptr, .. } if changes => Tier::Unsafe,
            Loc::Reg { .. } if changes => Tier::Change,
            Loc::Reg { .. } => Tier::Observe,
        };
        tier = tier.max(t);
    };
    let mut when = Vec::new();
    for c in &rule.when {
        let l = loc(&args, &c.place)?;
        reach(l, false);
        when.push(Cond { loc: l, cmp: c.cmp, with: val(layout, &c.with, l.ty())? });
    }
    let act = match &rule.action {
        Action::Change { op, place, by } => {
            let l = loc(&args, place)?;
            let fl = float(l.ty());
            if (*op == Op::Scale && !fl) || (matches!(op, Op::Or | Op::And) && fl) {
                return Err(format!(
                    "{}: {} is for {}",
                    l.ty().name(),
                    op.name(),
                    if fl { "whole numbers" } else { "floats" }
                ));
            }
            if l.ty() == ArgType::Bool && *op != Op::Set {
                return Err("a bool is set, not worked on".into());
            }
            reach(l, true);
            Act::Change { op: *op, loc: l, by: val(layout, by, l.ty())? }
        }
        Action::Keep { fields, by } => {
            let mut out = Vec::new();
            for f in fields {
                let l = loc(&args, f)?;
                if l.ty() != ArgType::F32 {
                    return Err(format!("keep: {}: keep scales f32 fields", l.ty().name()));
                }
                reach(l, true);
                out.push((l, keep_table(site, l).ok_or("keep: its places are fields")?));
            }
            Act::Keep { fields: out, by: val(layout, by, ArgType::F32)? }
        }
        Action::Capture { kind, values, text, .. } => {
            let mut v = Vec::new();
            for p in values {
                let l = loc(&args, p)?;
                reach(l, false);
                v.push(l);
            }
            let text = match text {
                None => None,
                Some(t) => {
                    let l = loc(&args, &t.at)?;
                    if !matches!(l.ty(), ArgType::Ptr | ArgType::U64) {
                        return Err("capture.text.at: a pointer (ptr) to its first character".into());
                    }
                    // (a string is read through its pointer: a field, whatever holds the pointer)
                    tier = tier.max(Tier::Unsafe);
                    Some((l, t.max, t.utf16))
                }
            };
            let kind = match kind {
                CaptureKind::Last => capture::Kind::Last,
                CaptureKind::Count => capture::Kind::Count,
                CaptureKind::Ring => capture::Kind::Ring,
            };
            Act::Capture { buffer: Arc::new(Buffer::new(kind)), values: v, text }
        }
        Action::Answer(o) => {
            if !form.serial || !form.reads_answer() {
                return Err(format!(
                    "the site {} does not take an answer: answer is for a serial site whose form reads one (an entry \
                     that can return, a branch, an allow, a jump)",
                    site.name()
                ));
            }
            tier = tier.max(Tier::Change);
            Act::Answer(val(layout, o, ArgType::I32)?)
        }
    };
    let needs_snap = when.iter().any(|c| matches!(c.with, Val::Snap { .. }))
        || match &act {
            Act::Change { by, .. } | Act::Keep { by, .. } | Act::Answer(by) => matches!(by, Val::Snap { .. }),
            Act::Capture { .. } => false,
        };
    if needs_snap && snap.is_none() {
        return Err("it reads the snapshot, and the mod has none published (\"snapshot\" in mod.toml)".into());
    }
    Ok(Compiled { site, snap, when, act, tier })
}

/// One site's rules, every running mod's in load order: one connection of the site's chain.
pub struct Program {
    site: SiteId,
    rules: Vec<Arc<Compiled>>,
    /// The distinct keep tables, and for each rule the places of its keeps in this list.
    keeps: Vec<(Loc, Arc<KeepTable>)>,
    keep_at: Vec<Vec<usize>>,
}

impl Program {
    /// The program of these rules, all of `site`'s, in the order they run. `Err` when they keep more than
    /// [`KEEPS`] fields or are more than [`RULES_A_SITE`].
    pub fn new(site: SiteId, rules: Vec<Arc<Compiled>>) -> Result<Program, String> {
        if rules.len() > RULES_A_SITE {
            return Err(format!("{} rules at the site {}, at most {RULES_A_SITE}", rules.len(), site.name()));
        }
        let mut keeps: Vec<(Loc, Arc<KeepTable>)> = Vec::new();
        let mut keep_at = Vec::new();
        for r in &rules {
            debug_assert_eq!(r.site, site);
            let mut at = Vec::new();
            if let Act::Keep { fields, .. } = &r.act {
                for (l, t) in fields {
                    let k = match keeps.iter().position(|(_, x)| Arc::ptr_eq(x, t)) {
                        Some(k) => k,
                        None => {
                            keeps.push((*l, Arc::clone(t)));
                            keeps.len() - 1
                        }
                    };
                    at.push(k);
                }
            }
            keep_at.push(at);
        }
        if keeps.len() > KEEPS {
            return Err(format!("{} fields kept at the site {}, at most {KEEPS}", keeps.len(), site.name()));
        }
        Ok(Program { site, rules, keeps, keep_at })
    }

    /// Its site.
    #[must_use]
    pub fn site(&self) -> SiteId {
        self.site
    }

    /// The keep tables it uses.
    pub fn keep_tables(&self) -> impl Iterator<Item = &Arc<KeepTable>> {
        self.rules.iter().flat_map(|r| r.keeps())
    }

    /// A hit: every rule run in order on the guest's registers, then the rest of the chain. The site's answer is the
    /// last answer rule's that ran, else the rest's.
    pub fn run(&self, cx: &mut SiteCx<'_, '_>) -> i32 {
        let answer = self.apply(cx.guest());
        let rest = cx.next();
        answer.unwrap_or(rest)
    }

    /// The rules run on `g`: their answer, if one answered.
    pub fn apply(&self, g: &mut GuestCtx<'_>) -> Option<i32> {
        let mut factors = [1.0f32; KEEPS];
        let mut touched = 0u32;
        let mut answer = None;
        for (i, r) in self.rules.iter().enumerate() {
            let words = |w: usize| r.snap.map_or(0, |s| snapshot::word(s, w));
            let operand = |v: Val| -> Num {
                match v {
                    Val::Num(x) => Num::F(x),
                    Val::Snap { word, ty } => match ty {
                        SnapType::F32 => Num::F(f64::from(f32::from_bits(words(word) as u32))),
                        t => Num::I(t.number(words(word)) as i128),
                    },
                }
            };
            if !r.when.iter().all(|c| read(g, c.loc).is_some_and(|v| holds(v, c.cmp, operand(c.with)))) {
                continue;
            }
            match &r.act {
                Act::Change { op, loc, by } => {
                    let Some(now) = read(g, *loc) else { continue };
                    let new = change(*op, now, operand(*by));
                    let bits = to_bits(loc.ty(), new);
                    if bits != to_bits(loc.ty(), now) {
                        write(g, *loc, bits);
                    }
                }
                Act::Keep { by, .. } => {
                    let f = operand(*by).as_f64() as f32;
                    for &k in &self.keep_at[i] {
                        factors[k] *= f;
                        touched |= 1 << k;
                    }
                }
                Act::Capture { buffer, values, text } => {
                    let mut v = [0u64; capture::VALUES];
                    let n = values.len().min(capture::VALUES);
                    for (slot, l) in v.iter_mut().zip(values) {
                        *slot = read(g, *l).map_or(0, |x| to_bits(l.ty(), x));
                    }
                    let mut buf = [0u8; capture::TEXT];
                    let t = text.map_or(0, |(l, max, utf16)| {
                        read(g, l).map_or(0, |p| read_text(to_bits(l.ty(), p), max, utf16, &mut buf))
                    });
                    buffer.put(&v[..n], &buf[..t]);
                }
                Act::Answer(v) => answer = Some(operand(*v).as_f64() as i32),
            }
        }
        for (k, (l, table)) in self.keeps.iter().enumerate() {
            if touched & (1 << k) != 0
                && let Some(addr) = field_addr(g, *l)
            {
                table.apply(addr, factors[k]);
            }
        }
        answer
    }
}

/// A value as a rule works it: a float, or a whole number.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Num {
    F(f64),
    I(i128),
}

impl Num {
    fn as_f64(self) -> f64 {
        match self {
            Num::F(x) => x,
            Num::I(i) => i as f64,
        }
    }

    fn as_int(self) -> i128 {
        match self {
            Num::F(x) => x as i128,
            Num::I(i) => i,
        }
    }
}

fn holds(v: Num, cmp: Cmp, w: Num) -> bool {
    let o = match (v, w) {
        (Num::I(a), Num::I(b)) => a.partial_cmp(&b),
        (Num::I(a), Num::F(b)) if b.fract() == 0.0 && b.abs() < 1e30 => a.partial_cmp(&(b as i128)),
        (a, b) => a.as_f64().partial_cmp(&b.as_f64()),
    };
    let Some(o) = o else { return cmp == Cmp::Ne };
    match cmp {
        Cmp::Eq => o.is_eq(),
        Cmp::Ne => o.is_ne(),
        Cmp::Lt => o.is_lt(),
        Cmp::Le => o.is_le(),
        Cmp::Gt => o.is_gt(),
        Cmp::Ge => o.is_ge(),
    }
}

fn change(op: Op, v: Num, by: Num) -> Num {
    match v {
        Num::F(x) => {
            let b = by.as_f64();
            Num::F(match op {
                Op::Set => b,
                Op::Scale => x * b,
                Op::Add => x + b,
                Op::Min => x.min(b),
                Op::Max => x.max(b),
                Op::Or | Op::And => x,
            })
        }
        Num::I(i) => {
            let b = by.as_int();
            Num::I(match op {
                Op::Set => b,
                Op::Scale => i,
                Op::Add => i.wrapping_add(b),
                Op::Min => i.min(b),
                Op::Max => i.max(b),
                Op::Or => i | b,
                Op::And => i & b,
            })
        }
    }
}

/// A value's bits as its type holds them (a float rounded to its precision; a whole number wrapped to its width).
fn to_bits(ty: ArgType, v: Num) -> u64 {
    match ty {
        ArgType::F32 => u64::from((v.as_f64() as f32).to_bits()),
        ArgType::F64 => v.as_f64().to_bits(),
        ArgType::Bool => u64::from(v.as_int() != 0),
        ArgType::U8 | ArgType::I8 => u64::from(v.as_int() as u8),
        ArgType::U16 | ArgType::I16 => u64::from(v.as_int() as u16),
        ArgType::U32 | ArgType::I32 => u64::from(v.as_int() as u32),
        ArgType::Ptr | ArgType::U64 | ArgType::I64 => v.as_int() as u64,
    }
}

/// Bits read at a type as a value (signed types sign-extended).
fn from_bits(ty: ArgType, b: u64) -> Num {
    match ty {
        ArgType::F32 => Num::F(f64::from(f32::from_bits(b as u32))),
        ArgType::F64 => Num::F(f64::from_bits(b)),
        ArgType::Bool => Num::I(i128::from(b as u8 != 0)),
        ArgType::U8 => Num::I(i128::from(b as u8)),
        ArgType::I8 => Num::I(i128::from(b as u8 as i8)),
        ArgType::U16 => Num::I(i128::from(b as u16)),
        ArgType::I16 => Num::I(i128::from(b as u16 as i16)),
        ArgType::U32 => Num::I(i128::from(b as u32)),
        ArgType::I32 => Num::I(i128::from(b as u32 as i32)),
        ArgType::Ptr | ArgType::U64 => Num::I(i128::from(b)),
        ArgType::I64 => Num::I(i128::from(b as i64)),
    }
}

fn size(ty: ArgType) -> usize {
    match ty {
        ArgType::U8 | ArgType::I8 | ArgType::Bool => 1,
        ArgType::U16 | ArgType::I16 => 2,
        ArgType::U32 | ArgType::I32 | ArgType::F32 => 4,
        ArgType::Ptr | ArgType::U64 | ArgType::I64 | ArgType::F64 => 8,
    }
}

fn read_u64(addr: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    guest::read_bytes(addr, &mut b).ok()?;
    Some(u64::from_le_bytes(b))
}

/// A field's address: its pointer argument plus its offset, through one pointer more when it has one. `None` for a
/// null pointer on the way, or one that cannot be read.
fn field_addr(g: &GuestCtx<'_>, l: Loc) -> Option<u64> {
    let Loc::Field { root, offsets, deref, clear, .. } = l else { return None };
    let base = g.x(usize::from(root));
    if base == 0 {
        return None;
    }
    let a = base.checked_add(offsets[0])?;
    if !deref {
        return Some(a);
    }
    let p = read_u64(a).map(|p| p & !clear).filter(|&p| p != 0)?;
    p.checked_add(offsets[1])
}

fn read(g: &GuestCtx<'_>, l: Loc) -> Option<Num> {
    match l {
        Loc::Reg { class, n, ty } => {
            let n = usize::from(n);
            let bits = match class {
                RegClass::X | RegClass::W => g.x(n),
                RegClass::S | RegClass::D => g.vreg_u64(n),
            };
            Some(from_bits(ty, bits))
        }
        Loc::Field { ty, .. } => {
            let a = field_addr(g, l)?;
            let mut b = [0u8; 8];
            guest::read_bytes(a, &mut b[..size(ty)]).ok()?;
            Some(from_bits(ty, u64::from_le_bytes(b)))
        }
    }
}

/// Writes a field's value: an aligned 4- or 8-byte one in one store, as the game's own (a reader on another thread sees
/// the old value or the new one); the others byte by byte. `false` when it may not be written.
fn write_field(a: u64, ty: ArgType, bits: u64) -> bool {
    let n = size(ty);
    match n {
        4 if a.is_multiple_of(4) => guest::GuestPtr::<u32>::new(a).write(bits as u32).is_ok(),
        8 if a.is_multiple_of(8) => guest::GuestPtr::<u64>::new(a).write(bits).is_ok(),
        _ => guest::write_bytes(a, &bits.to_le_bytes()[..n]).is_ok(),
    }
}

fn write(g: &mut GuestCtx<'_>, l: Loc, bits: u64) {
    match l {
        Loc::Reg { class, n, .. } => {
            let n = usize::from(n);
            match class {
                RegClass::X => g.set_x(n, bits),
                // (a w write zeroes the upper half; an s or d write the rest of the vector register)
                RegClass::W => g.set_w(n, bits as u32),
                RegClass::S => g.set_vreg_u64(n, bits & 0xffff_ffff),
                RegClass::D => g.set_vreg_u64(n, bits),
            }
        }
        Loc::Field { ty, .. } => {
            if let Some(a) = field_addr(g, l) {
                // (a write the window refuses leaves the game's value)
                let _ = write_field(a, ty, bits);
            }
        }
    }
}

/// A bounded string at `addr` into `out` (UTF-8; UTF-16 converted), ending at a zero character, at most `max`
/// bytes and never a cut character: its length. 0 when nothing can be read.
fn read_text(addr: u64, max: usize, utf16: bool, out: &mut [u8; capture::TEXT]) -> usize {
    let max = max.min(capture::TEXT);
    if addr == 0 {
        return 0;
    }
    let mut raw = [0u8; 2 * capture::TEXT];
    let want = if utf16 { 2 * max } else { max };
    // (what can be read of it: the whole, else up to the end of its page)
    let page_left = (0x1000 - (addr & 0xfff)) as usize;
    let got = if guest::read_bytes(addr, &mut raw[..want]).is_ok() {
        want
    } else if page_left < want && guest::read_bytes(addr, &mut raw[..page_left]).is_ok() {
        page_left
    } else {
        return 0;
    };
    let mut n = 0;
    if utf16 {
        let units = raw[..got].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&u| u != 0);
        for ch in char::decode_utf16(units) {
            let ch = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
            if n + ch.len_utf8() > max {
                break;
            }
            n += ch.encode_utf8(&mut out[n..]).len();
        }
    } else {
        let end = raw[..got].iter().position(|&b| b == 0).unwrap_or(got);
        let s = &raw[..end];
        // (cut at a character's start, so a valid UTF-8 text stays valid)
        let mut cut = s.len().min(max);
        while cut > 0 && cut < s.len() && (s[cut] & 0xc0) == 0x80 {
            cut -= 1;
        }
        out[..cut].copy_from_slice(&s[..cut]);
        n = cut;
    }
    n
}

/// One argument of a site as a handler's draft names it: its name and its register.
#[derive(Debug, Clone)]
pub struct ArgSlot {
    /// Its name (`args` in the site's row).
    pub name: String,
    loc: Loc,
}

/// A site's named arguments, as its row in the site tables gives them.
pub fn arg_slots(site: SiteId) -> Result<Vec<ArgSlot>, String> {
    let args = site_args(site)?;
    args.iter()
        .filter_map(|a| a.name.clone().map(|n| (n, a)))
        .map(|(name, a)| Ok(ArgSlot { name, loc: Loc::Reg { class: a.class, n: a.reg, ty: a.ty } }))
        .collect()
}

impl ArgSlot {
    /// Its type.
    #[must_use]
    pub fn ty(&self) -> ArgType {
        self.loc.ty()
    }

    /// Its value now, as a number (a 64-bit integer's past 2^53 rounded).
    #[must_use]
    pub fn get(&self, g: &GuestCtx<'_>) -> f64 {
        read(g, self.loc).map_or(0.0, Num::as_f64)
    }

    /// Its register made `v`'s value at its type (written only when it changed). `false` when its type cannot hold
    /// `v` (a fraction for a whole number, past a 64-bit pointer's 53 exact bits, not finite).
    pub fn set(&self, g: &mut GuestCtx<'_>, v: f64) -> bool {
        let Some(n) = number_at(self.ty(), v) else { return false };
        let bits = to_bits(self.ty(), n);
        if read(g, self.loc).map(|now| to_bits(self.ty(), now)) != Some(bits) {
            write(g, self.loc, bits);
        }
        true
    }
}

/// `v` as a value of `ty`, `None` when it cannot hold it.
fn number_at(ty: ArgType, v: f64) -> Option<Num> {
    if !v.is_finite() {
        return None;
    }
    if float(ty) {
        return Some(Num::F(v));
    }
    (v.fract() == 0.0 && v.abs() < 9.007_199_254_740_992e15).then_some(Num::I(v as i128))
}

/// The value of type `ty` at guest address `addr`, `None` when it cannot be read.
#[must_use]
pub fn field_get(addr: u64, ty: ArgType) -> Option<f64> {
    let mut b = [0u8; 8];
    guest::read_bytes(addr, &mut b[..size(ty)]).ok()?;
    Some(from_bits(ty, u64::from_le_bytes(b)).as_f64())
}

/// `v` written at guest address `addr` at type `ty`: `false` when the type cannot hold it or the address may not be
/// written.
pub fn field_set(addr: u64, ty: ArgType, v: f64) -> bool {
    number_at(ty, v).is_some_and(|n| write_field(addr, ty, to_bits(ty, n)))
}

/// One field a keep table remembers: its address, the game's own value, the value written last, when it was last
/// stepped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Kept {
    addr: u64,
    game: u32,
    written: u32,
    seen: u32,
}

#[derive(Debug)]
struct Kepts {
    kept: [Kept; KEPT],
    tick: u32,
}

/// The engine's table of one kept field of a site: the game's own value of each field it was applied to (an f32),
/// so the value written is always the game's own times the factor, and is given back when nothing keeps the field
/// any more. Only the fields being stepped now matter, so a new field takes the place of the one stepped longest ago.
#[derive(Debug)]
pub struct KeepTable {
    inner: Mutex<Kepts>,
}

impl Default for KeepTable {
    fn default() -> Self {
        Self::new()
    }
}

impl KeepTable {
    /// Nothing remembered.
    #[must_use]
    pub fn new() -> Self {
        KeepTable { inner: Mutex::new(Kepts { kept: [Kept::default(); KEPT], tick: 0 }) }
    }

    /// The field at `addr` made the game's own value times `factor`. At a factor of 1 a field never scaled is left
    /// alone, and one scaled before gets the game's value back.
    pub fn apply(&self, addr: u64, factor: f32) {
        let Some(now) = guest::GuestPtr::<u32>::new(addr).read().ok().or_else(|| {
            let mut b = [0u8; 4];
            guest::read_bytes(addr, &mut b).ok().map(|()| u32::from_le_bytes(b))
        }) else {
            return;
        };
        let v = {
            let mut k = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            k.tick = k.tick.wrapping_add(1);
            let tick = k.tick;
            let mut oldest = 0usize;
            let mut found = None;
            for (i, f) in k.kept.iter().enumerate() {
                if f.addr == addr {
                    found = Some(i);
                    break;
                }
                if f.seen < k.kept[oldest].seen {
                    oldest = i;
                }
            }
            let i = match found {
                Some(i) => i,
                #[allow(clippy::float_cmp, reason = "a factor of exactly 1 is the game's own")]
                None if factor == 1.0 => return,
                None => {
                    k.kept[oldest] = Kept { addr, game: now, written: now, seen: 0 };
                    oldest
                }
            };
            let f = &mut k.kept[i];
            f.seen = tick;
            if now != f.written {
                f.game = now;
            }
            f.written = (f32::from_bits(f.game) * factor).to_bits();
            f.written
        };
        if v != now {
            // (a write the window refuses leaves the game's: the next hit tries again)
            let _ = write_field(addr, ArgType::F32, u64::from(v));
        }
    }

    /// Every field still holding the value written last given the game's own value back; nothing remembered after.
    pub fn restore(&self) {
        let kept = {
            let mut k = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let kept = k.kept;
            *k = Kepts { kept: [Kept::default(); KEPT], tick: 0 };
            kept
        };
        for f in kept {
            if f.addr != 0 && f.written != f.game && guest::GuestPtr::<u32>::new(f.addr).read().ok() == Some(f.written)
            {
                let _ = write_field(f.addr, ArgType::F32, u64::from(f.game));
            }
        }
    }

    /// Whether it remembers any field.
    #[must_use]
    pub fn holds_any(&self) -> bool {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner).kept.iter().any(|f| f.addr != 0)
    }
}

#[cfg(test)]
mod tests;
