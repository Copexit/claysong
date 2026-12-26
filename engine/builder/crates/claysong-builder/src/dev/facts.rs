//! `longshot-builder dev facts --image <dir> --out <dir>`: what the lift's discovery knows of each function, written
//! as tab-separated files for the reverse-engineering index (`scripts/re.py index`, which loads them into SQLite;
//! docs/dev/reference/reverse-engineering.md). `longshot-builder dev disasm --image <dir> <from>[-<to> | :<count>] ...`:
//! the instructions in those ranges, decoded, each branch with its target.
//!
//! Both read the game's image: what they write is made from the game and stays on the PC (the caller's folder, under
//! the development folder, never the repository).
//!
//! The files (addresses hex without `0x`, counts decimal):
//!
//! | File | A line |
//! |---|---|
//! | `functions.tsv` | `entry  instructions  labels  module  runs` (runs `a-b,c-d`, the end not included) |
//! | `calls.tsv` | `caller  pc  kind  target  slot`: kind `bl`, `tail` (a `b` out of the function), `vcall` (a `blr` whose register was loaded `ldr xN, [xM, #slot]` in the four instructions before), `icall` (another `blr`); target the callee past PLT stubs (0 for `vcall` and `icall`) |
//! | `refs.tsv` | `function  pc  kind  target`: kind `addr` (`adrp` + `add`, or `adr`), `load` and `store` (`adrp` + a load or store at an offset, or a literal load) |
//! | `consts.tsv` | `function  pc  kind  value`: kind `mov` (`movz`/`movn` and each `movk` after, the register's value so far), `imm` (an `add`/`sub`/`cmp` or logical immediate), `fimm` (`fmov` of an immediate: its float's bits, 32 or 64), `data4`, `data8` (the 4 or 8 bytes a `load` ref reads) |
//! | `strings.tsv` | `addr  text` (text a JSON string): each `addr` or `load` target that holds a NUL-terminated string of printable text |
//! | `pointers.tsv` | `addr  function  table  slot`: each 8-byte word of a module's data that holds a function's entry; `table` the first of its run of such words, `slot` its byte offset in the run (a vtable's slot, from its address point) |
//! | `symbols.tsv` | `addr  name`: the image's exports and the host's functions at guest addresses |
//! | `stores.tsv` | `function  pc  slots`: each store to guest memory not through SP, and how many of the lift's stores it makes (2 for a pair, -1 for a SIMD structure store: not known here); the write-watch's hits name a block and the nth store in it, which these find (`scripts/re.py watch show`) |

use a64::{Addr, BranchRegOp, FpType, Insn, LsKind, MoveOp};
use cfg::plan::Plan;
use image::Image;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// How many lines each file got.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub functions: usize,
    pub calls: usize,
    pub refs: usize,
    pub consts: usize,
    pub strings: usize,
    pub pointers: usize,
    pub symbols: usize,
}

/// The rows of calls.tsv, refs.tsv and consts.tsv, as they are found.
#[derive(Default)]
struct Rows {
    calls: String,
    refs: String,
    consts: String,
    stores: String,
    c: Counts,
}

impl Rows {
    fn call(&mut self, f: u64, pc: u64, kind: &str, target: u64, slot: i64) {
        let _ = writeln!(self.calls, "{f:x}\t{pc:x}\t{kind}\t{target:x}\t{slot:x}");
        self.c.calls += 1;
    }
    fn reference(&mut self, f: u64, pc: u64, kind: &str, target: u64) {
        let _ = writeln!(self.refs, "{f:x}\t{pc:x}\t{kind}\t{target:x}");
        self.c.refs += 1;
    }
    fn constant(&mut self, f: u64, pc: u64, kind: &str, value: u64) {
        let _ = writeln!(self.consts, "{f:x}\t{pc:x}\t{kind}\t{value:x}");
        self.c.consts += 1;
    }
}

/// The longest string kept (longer ones are cut).
const STRING_MAX: usize = 200;

/// The files, in `out`.
pub fn write(image: &Image, plan: &Plan, out: &Path) -> std::io::Result<Counts> {
    std::fs::create_dir_all(out)?;
    let mut r = Rows::default();
    let mut functions = String::new();
    let mut targets: Vec<u64> = Vec::new();
    for (&entry, f) in &plan.functions {
        let module =
            image.modules().iter().find(|m| (m.base..m.base + m.size).contains(&entry)).map_or("", |m| &m.name);
        let runs: Vec<String> = f.runs.iter().map(|r| format!("{:x}-{:x}", r.start, r.end)).collect();
        let _ = writeln!(functions, "{entry:x}\t{}\t{}\t{module}\t{}", f.len(), f.labels.len(), runs.join(","));
        r.c.functions += 1;
        let pcs: Vec<u64> = f.pcs().collect();
        // (the registers an adrp or a mov sequence set, as far as the straight code shows them)
        let mut pages: HashMap<u8, u64> = HashMap::new();
        let mut movs: HashMap<u8, u64> = HashMap::new();
        for (i, &pc) in pcs.iter().enumerate() {
            let Some(insn) = image.insn(pc).and_then(a64::decode) else {
                pages.clear();
                movs.clear();
                continue;
            };
            let mut set: Option<u8> = None;
            if let Some(slots) = store_slots(&insn) {
                let _ = writeln!(r.stores, "{entry:x}\t{pc:x}\t{slots}");
            }
            match insn {
                Insn::B { connection, offset } => {
                    let t = pc.wrapping_add_signed(offset);
                    if connection {
                        r.call(entry, pc, "bl", plan.callee(t), 0);
                    } else if !f.contains(t) {
                        r.call(entry, pc, "tail", plan.callee(t), 0);
                    }
                }
                Insn::BranchReg { op: BranchRegOp::Blr, rn, .. } => {
                    let slot = vslot(image, &pcs[i.saturating_sub(4)..i], rn.0);
                    match slot {
                        Some(s) => r.call(entry, pc, "vcall", 0, s),
                        None => r.call(entry, pc, "icall", 0, 0),
                    }
                }
                Insn::Adr { page, rd, .. } => {
                    let t = insn.adr_target(pc).unwrap_or(0);
                    if page {
                        pages.insert(rd.0, t);
                        set = Some(rd.0);
                    } else {
                        r.reference(entry, pc, "addr", t);
                        targets.push(t);
                    }
                }
                Insn::AddSubImm { sf: true, sub: false, setflags: false, rd, rn, imm12, shift12 }
                    if pages.contains_key(&rn.0) =>
                {
                    let t = pages[&rn.0].wrapping_add(u64::from(imm12) << if shift12 { 12 } else { 0 });
                    r.reference(entry, pc, "addr", t);
                    targets.push(t);
                    if rd.0 == rn.0 {
                        pages.remove(&rn.0);
                    }
                }
                Insn::AddSubImm { imm12, shift12, .. } => {
                    r.constant(entry, pc, "imm", u64::from(imm12) << if shift12 { 12 } else { 0 });
                }
                Insn::LogicalImm { imm, .. } => r.constant(entry, pc, "imm", imm),
                Insn::LoadStore { kind, size, addr, .. } => {
                    let at = match addr {
                        Addr::Offset { rn, imm } => pages.get(&rn.0).map(|p| p.wrapping_add_signed(imm)),
                        Addr::Literal { imm } => Some(pc.wrapping_add_signed(imm)),
                        _ => None,
                    };
                    if let Some(t) = at {
                        let store = matches!(kind, LsKind::Store | LsKind::StoreFp);
                        if !matches!(kind, LsKind::Prefetch) {
                            r.reference(entry, pc, if store { "store" } else { "load" }, t);
                        }
                        if !store {
                            targets.push(t);
                            match size.bytes() {
                                4 => {
                                    if let Some(v) = image.word(t) {
                                        r.constant(entry, pc, "data4", u64::from(v));
                                    }
                                }
                                8 => {
                                    if let Some(v) = image.u64(t) {
                                        r.constant(entry, pc, "data8", v);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Insn::MoveWide { sf, op, rd, imm16, hw } => {
                    let shift = u32::from(hw) * 16;
                    let mask = if sf { u64::MAX } else { u64::from(u32::MAX) };
                    let v = match op {
                        MoveOp::Movz => Some(u64::from(imm16) << shift),
                        MoveOp::Movn => Some(!(u64::from(imm16) << shift) & mask),
                        MoveOp::Movk => {
                            movs.get(&rd.0).map(|&old| (old & !(0xffff_u64 << shift)) | (u64::from(imm16) << shift))
                        }
                    };
                    if let Some(v) = v {
                        r.constant(entry, pc, "mov", v & mask);
                        movs.insert(rd.0, v & mask);
                        set = Some(rd.0);
                    }
                }
                Insn::FpImm { ty, imm8, .. } => {
                    let v = fp_imm(imm8);
                    let bits = match ty {
                        FpType::D => v.to_bits(),
                        _ => u64::from((v as f32).to_bits()),
                    };
                    r.constant(entry, pc, "fimm", bits);
                }
                _ => {}
            }
            for map in [&mut pages, &mut movs] {
                map.retain(|&r, _| Some(r) == set || !insn.writes(r));
            }
        }
    }
    let file = |name: &str, text: &str| std::fs::write(out.join(name), text);
    file("functions.tsv", &functions)?;
    file("calls.tsv", &r.calls)?;
    file("refs.tsv", &r.refs)?;
    file("consts.tsv", &r.consts)?;
    file("stores.tsv", &r.stores)?;
    let mut c = r.c;
    drop(functions);

    targets.sort_unstable();
    targets.dedup();
    let mut strings = String::new();
    for t in targets {
        if image.in_code(t) {
            continue;
        }
        if let Some(s) = c_string(image, t) {
            let _ = writeln!(strings, "{t:x}\t{}", json_string(&s));
            c.strings += 1;
        }
    }
    file("strings.tsv", &strings)?;

    let mut pointers = std::io::BufWriter::new(std::fs::File::create(out.join("pointers.tsv"))?);
    for m in image.modules() {
        for s in &m.segments {
            if s.name == ".text" {
                continue;
            }
            let (mut table, mut prev) = (0u64, u64::MAX);
            let start = s.addr.next_multiple_of(8);
            for a in (start..s.addr + s.size).step_by(8) {
                let Some(v) = image.u64(a) else { break };
                if !plan.functions.contains_key(&v) {
                    continue;
                }
                if prev.wrapping_add(8) != a {
                    table = a;
                }
                prev = a;
                writeln!(pointers, "{a:x}\t{v:x}\t{table:x}\t{:x}", a - table)?;
                c.pointers += 1;
            }
        }
    }
    pointers.flush()?;

    let mut symbols = String::new();
    let mut names: BTreeMap<u64, Vec<&str>> = BTreeMap::new();
    for (name, &a) in image.exports() {
        names.entry(a).or_default().push(name);
    }
    for (&a, name) in &plan.hooks {
        names.entry(a).or_default().push(name);
    }
    for (a, list) in names {
        for name in list {
            let _ = writeln!(symbols, "{a:x}\t{name}");
            c.symbols += 1;
        }
    }
    file("symbols.tsv", &symbols)?;
    Ok(c)
}

/// How many of the lift's guest stores (`Op::Store` not through SP: those the write-watch tests) the instruction
/// makes: a store or a store-release one, a pair two; a SIMD structure store -1 (some number); None for no store, a
/// store through SP, or an exclusive or atomic one (the lift's own ops, not watched).
fn store_slots(insn: &Insn) -> Option<i32> {
    let base = |a: &Addr| match *a {
        Addr::Offset { rn, .. }
        | Addr::PreIndex { rn, .. }
        | Addr::PostIndex { rn, .. }
        | Addr::RegOffset { rn, .. } => Some(rn.0),
        Addr::Literal { .. } => None,
    };
    let (slots, rn) = match insn {
        Insn::LoadStore { kind: LsKind::Store | LsKind::StoreFp, addr, .. } => (1, base(addr)?),
        Insn::Pair { kind: a64::PairKind::Store | a64::PairKind::StoreFp, addr, .. } => (2, base(addr)?),
        // (a release store is the lift's guest store whatever its base: it always marks)
        Insn::Ordered { load: false, .. } => return Some(1),
        // (DC ZVA: eight 8-byte stores of zero)
        Insn::Sys { l: false, op1: 3, crn: 7, crm: 4, op2: 1, .. } => return Some(8),
        Insn::SimdLdSt { load: false, rn, .. } => (-1, rn.0),
        _ => return None,
    };
    (rn != 31).then_some(slots)
}

/// The slot of a `blr x<reg>` whose register the nearest write before it (in `before`, the instructions before the
/// call, oldest first) loaded `ldr x<reg>, [xM, #slot]`.
fn vslot(image: &Image, before: &[u64], reg: u8) -> Option<i64> {
    for &pc in before.iter().rev() {
        let insn = image.insn(pc).and_then(a64::decode)?;
        if !insn.writes(reg) {
            continue;
        }
        return match insn {
            Insn::LoadStore { kind: LsKind::Load, size, rt, addr: Addr::Offset { imm, .. }, .. }
                if rt.0 == reg && size.bytes() == 8 =>
            {
                Some(imm)
            }
            _ => None,
        };
    }
    None
}

/// An `fmov`'s 8-bit immediate as its value (VFPExpandImm): ±(1 + m/16) × 2^e, e from -3 to 4.
pub fn fp_imm(imm8: u8) -> f64 {
    let sign = if imm8 & 0x80 != 0 { -1.0 } else { 1.0 };
    let e = i32::from(((imm8 >> 4) & 7) ^ 4) - 3;
    sign * (1.0 + f64::from(imm8 & 15) / 16.0) * 2f64.powi(e)
}

/// The NUL-terminated string at `addr`, when it is at least 2 bytes of printable text (or tabs and line ends) and
/// ends within [`STRING_MAX`] bytes (else cut there).
fn c_string(image: &Image, addr: u64) -> Option<String> {
    let mut bytes = Vec::new();
    for i in 0..STRING_MAX as u64 {
        let b = *image.read(addr + i, 1)?.first()?;
        if b == 0 {
            break;
        }
        bytes.push(b);
    }
    let text = String::from_utf8(bytes).ok()?;
    let printable = text.chars().all(|ch| !ch.is_control() || matches!(ch, '\t' | '\n' | '\r'));
    (text.chars().count() >= 2 && printable).then_some(text)
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// The image and its discovery, as the lift has them.
fn discovered(dir: &Path) -> Result<(Image, Plan), String> {
    let image = Image::load(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let inputs = cfg::entries::inputs(&image).map_err(|e| format!("the image's modules: {e}"))?;
    let mut d = cfg::Discovery::new(&image, inputs);
    d.run();
    let plan = d.plan(&dir.join("image.bin"));
    Ok((image, plan))
}

/// `dev facts`; `args` are those after it.
pub fn run(args: &[String]) -> ExitCode {
    let (mut image, mut out) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--image" => &mut image,
            "--out" => &mut out,
            other => return usage(&format!("unknown argument {other:?}")),
        };
        match it.next() {
            Some(v) => *slot = Some(PathBuf::from(v)),
            None => return usage(&format!("{a} needs a folder")),
        }
    }
    let (Some(image), Some(out)) = (image, out) else { return usage("--image and --out are each needed") };
    let result =
        discovered(&image).and_then(|(i, p)| write(&i, &p, &out).map_err(|e| format!("{}: {e}", out.display())));
    match result {
        Ok(c) => {
            crate::output::stdout(format_args!(
                "facts: {} functions, {} calls, {} refs, {} constants, {} strings, {} pointers, {} symbols in {}",
                c.functions,
                c.calls,
                c.refs,
                c.consts,
                c.strings,
                c.pointers,
                c.symbols,
                out.display()
            ));
            ExitCode::SUCCESS
        }
        Err(e) => {
            crate::output::error(format_args!("longshot-builder dev facts: {e}"));
            ExitCode::FAILURE
        }
    }
}

fn usage(why: &str) -> ExitCode {
    crate::output::error(format_args!(
        "longshot-builder dev facts: {why}\nusage: longshot-builder dev facts --image <dir> --out <dir>"
    ));
    ExitCode::from(2)
}

/// A range's instructions, a line each: `<pc>  <word>  <instruction>[  -> <target>]`.
pub fn disasm(image: &Image, from: u64, to: u64) -> String {
    let mut out = String::new();
    let mut pc = from;
    while pc < to {
        let Some(w) = image.insn(pc) else {
            let _ = writeln!(out, "{pc:x}  ........  (not in the image's code)");
            pc += 4;
            continue;
        };
        let text = a64::decode(w).map_or_else(|| "(unallocated)".to_string(), |i| i.to_string());
        let _ = write!(out, "{pc:x}  {w:08x}  {text}");
        let kind = a64::Kind::of(w, pc);
        if let Some(t) = kind.target().or(match kind {
            a64::Kind::Bl(t) => Some(t),
            _ => None,
        }) {
            let _ = write!(out, "  -> {t:x}");
        }
        out.push('\n');
        pc += 4;
    }
    out
}

/// `<from>-<to>` (the end not included) or `<from>:<count>` (instructions), hex with or without `0x`.
fn range(s: &str) -> Option<(u64, u64)> {
    let hex = |v: &str| u64::from_str_radix(v.trim_start_matches("0x"), 16).ok();
    if let Some((a, b)) = s.split_once('-') {
        return Some((hex(a)?, hex(b)?));
    }
    if let Some((a, n)) = s.split_once(':') {
        let a = hex(a)?;
        return Some((a, a + 4 * n.parse::<u64>().ok()?));
    }
    let a = hex(s)?;
    Some((a, a + 4))
}

/// `dev disasm`; `args` are those after it.
pub fn run_disasm(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: longshot-builder dev disasm --image <dir> <from>[-<to> | :<count>] ...";
    let (mut image, mut ranges) = (None, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--image" {
            image = it.next().map(PathBuf::from);
        } else if let Some(r) = range(a) {
            ranges.push(r);
        } else {
            crate::output::error(format_args!("longshot-builder dev disasm: not a range: {a:?}\n{USAGE}"));
            return ExitCode::from(2);
        }
    }
    let Some(dir) = image else {
        crate::output::error(format_args!("longshot-builder dev disasm: --image is needed\n{USAGE}"));
        return ExitCode::from(2);
    };
    let image = match Image::load(&dir) {
        Ok(i) => i,
        Err(e) => {
            crate::output::error(format_args!("longshot-builder dev disasm: {}: {e}", dir.display()));
            return ExitCode::FAILURE;
        }
    };
    for (from, to) in ranges {
        crate::output::stdout(format_args!("{}", disasm(&image, from, to).trim_end()));
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests;
