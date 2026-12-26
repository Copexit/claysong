//! A mod's screen effect as SPIR-V, checked against the effect template before anything else sees it (ported from
//! `gpu/vk/fx_spirv.h`'s `fx_spirv_check` and `fx_spirv_source`, which the renderer keeps and runs again on the same
//! bytes before it makes a pipeline). The gfx service calls [`check`] through `PostSink::check` when a mod asks for an
//! effect, so the mod gets the reason as an `ArgumentError`.
//!
//! The template, as SPIR-V (what `glslangValidator -V -g -S frag --target-env vulkan1.0` makes of the GLSL in
//! `docs/modding/gfx.md`):
//!
//! - SPIR-V 1.0 to 1.5, one entry point: a fragment shader named main, OriginUpperLeft, Logical GLSL450 memory;
//! - capabilities Shader (and Matrix, ImageQuery, DerivativeControl), no extension, GLSL.std.450 alone;
//! - resources: at most [`INPUTS_MAX`] combined image samplers, each a 2D float image at set 0, bindings 0 to 3, one
//!   each (binding 0 the picture; an output effect's pass reads its other inputs at 1 to 3, and a screen effect of
//!   `gfx.effect` has binding 0 alone, which the gfx service holds it to: [`ShaderInfo::inputs`]); at most one
//!   input, a vec2 at location 0 (uv), and gl_FragCoord; exactly one output, a vec4 at location 0; at most one push
//!   constant block of float and vec2/3/4 members (the params), in 128 bytes. Private and function variables. Nothing
//!   else;
//! - instructions: arithmetic, logic, conversions, composites, derivatives, sampling and querying the picture,
//!   function calls (no recursion), structured control flow. No image write, atomic, barrier, discard or pointer cast;
//! - loops: each a counted loop as glslang makes `for (int i = A; i < B; i += C)`, at most [`LOOP_TURNS`] turns each,
//!   and as many in all through nested loops and calls; its counter is changed only by the loop's own step.
//!
//! The messages are the C's, word for word: mods' authors and the tests read them. Both checks run the same cases
//! (`tests/data/spirv_cases.json`, made by `tests/spirv_cases.py`) and must say the same of each.

use crate::services::host::{ShaderInfo, ShaderParam};

/// Words of SPIR-V a shader may have, at most (256 KB).
pub const MAX_WORDS: usize = 1 << 16;
/// Ids a module may name, at most.
pub const MAX_IDS: u32 = 1 << 18;
/// Samplers a shader reads, at most (an output effect's pass: its inputs, bindings 0 to 3).
pub const INPUTS_MAX: usize = 4;
/// Params a shader takes, at most.
pub const PARAMS_MAX: usize = 16;
/// Bytes of a param's name, with its NUL.
pub const PARAM_NAME: usize = 64;
/// The push constant block, at most (Vulkan's least `maxPushConstantsSize`).
pub const PARAM_BYTES: u32 = 128;
/// Turns of one loop, and of loops inside each other (calls counted).
pub const LOOP_TURNS: u64 = 1024;
/// Functions a module may have, at most.
pub const FUNCTIONS_MAX: usize = 256;

mod op {
    pub const NOP: u32 = 0;
    pub const UNDEF: u32 = 1;
    pub const SOURCE_CONTINUED: u32 = 2;
    pub const SOURCE: u32 = 3;
    pub const SOURCE_EXTENSION: u32 = 4;
    pub const NAME: u32 = 5;
    pub const MEMBER_NAME: u32 = 6;
    pub const STRING: u32 = 7;
    pub const LINE: u32 = 8;
    pub const EXTENSION: u32 = 10;
    pub const EXT_INST_IMPORT: u32 = 11;
    pub const EXT_INST: u32 = 12;
    pub const MEMORY_MODEL: u32 = 14;
    pub const ENTRY_POINT: u32 = 15;
    pub const EXECUTION_MODE: u32 = 16;
    pub const CAPABILITY: u32 = 17;
    pub const TYPE_VOID: u32 = 19;
    pub const TYPE_BOOL: u32 = 20;
    pub const TYPE_INT: u32 = 21;
    pub const TYPE_FLOAT: u32 = 22;
    pub const TYPE_VECTOR: u32 = 23;
    pub const TYPE_MATRIX: u32 = 24;
    pub const TYPE_IMAGE: u32 = 25;
    pub const TYPE_SAMPLED_IMAGE: u32 = 27;
    pub const TYPE_ARRAY: u32 = 28;
    pub const TYPE_STRUCT: u32 = 30;
    pub const TYPE_POINTER: u32 = 32;
    pub const TYPE_FUNCTION: u32 = 33;
    pub const CONSTANT_TRUE: u32 = 41;
    pub const CONSTANT_FALSE: u32 = 42;
    pub const CONSTANT: u32 = 43;
    pub const CONSTANT_COMPOSITE: u32 = 44;
    pub const CONSTANT_NULL: u32 = 46;
    pub const FUNCTION: u32 = 54;
    pub const FUNCTION_PARAMETER: u32 = 55;
    pub const FUNCTION_END: u32 = 56;
    pub const FUNCTION_CALL: u32 = 57;
    pub const VARIABLE: u32 = 59;
    pub const LOAD: u32 = 61;
    pub const STORE: u32 = 62;
    pub const ACCESS_CHAIN: u32 = 65;
    pub const IN_BOUNDS_ACCESS_CHAIN: u32 = 66;
    pub const DECORATE: u32 = 71;
    pub const MEMBER_DECORATE: u32 = 72;
    pub const IADD: u32 = 128;
    pub const ISUB: u32 = 130;
    pub const PHI: u32 = 245;
    pub const LOOP_MERGE: u32 = 246;
    pub const SELECTION_MERGE: u32 = 247;
    pub const LABEL: u32 = 248;
    pub const BRANCH: u32 = 249;
    pub const BRANCH_CONDITIONAL: u32 = 250;
    pub const SWITCH: u32 = 251;
    pub const RETURN: u32 = 253;
    pub const RETURN_VALUE: u32 = 254;
    pub const UNREACHABLE: u32 = 255;
    pub const NO_LINE: u32 = 317;
    pub const MODULE_PROCESSED: u32 = 330;
}

mod sc {
    pub const UNIFORM_CONSTANT: u8 = 0;
    pub const INPUT: u8 = 1;
    pub const OUTPUT: u8 = 3;
    pub const PRIVATE: u8 = 6;
    pub const FUNCTION: u8 = 7;
    pub const PUSH_CONSTANT: u8 = 9;
}

mod dec {
    pub const BLOCK: u32 = 2;
    pub const BUILTIN: u32 = 11;
    pub const LOCATION: u32 = 30;
    pub const BINDING: u32 = 33;
    pub const SET: u32 = 34;
    pub const OFFSET: u32 = 35;
}

/// The instructions a shader may hold besides those handled one by one in [`check`].
fn plain_op(o: u32) -> bool {
    matches!(o, op::NOP | op::UNDEF | op::SOURCE_EXTENSION | op::NO_LINE | op::MODULE_PROCESSED)
        || (77..=84).contains(&o) // vector and composite
        || o == 86 // OpSampledImage
        || matches!(o, 87 | 88 | 91 | 92) // OpImageSample(Proj)(Implicit|Explicit)Lod
        || matches!(o, 95 | 96) // OpImageFetch, OpImageGather
        || o == 100 // OpImage
        || (103..=106).contains(&o) // image queries
        || (109..=116).contains(&o) // conversions
        || o == 124 // OpBitcast
        || (126..=152).contains(&o) // arithmetic
        || (154..=191).contains(&o) // relational and logical, OpSelect
        || (194..=205).contains(&o) // bits
        || (207..=215).contains(&o) // derivatives
        || matches!(o, op::PHI | op::SELECTION_MERGE | op::RETURN | op::RETURN_VALUE | op::UNREACHABLE)
}

#[derive(Debug, Clone, Default)]
struct Id {
    /// The instruction that made the id (0: none yet).
    op: u32,
    /// A pointer type's or a variable's storage class.
    sc: u8,
    /// A variable outside every function.
    global: bool,
    a: u32,
    b: u32,
    /// A label's block in its function.
    block: Option<usize>,
    /// A function's index; for a variable or a label, the function it is in.
    func: Option<usize>,
    /// +1 each: 0 not decorated.
    location: u32,
    binding: u32,
    set: u32,
    builtin: u32,
    is_block: bool,
    /// A value's result type (a variable's: its pointer type).
    ty: u32,
}

#[derive(Debug, Clone, Default)]
struct Block {
    label: u32,
    first: usize,
    end: usize,
    term_op: u32,
    term: usize,
    merge: u32,
    cont: u32,
    turns: u64,
}

#[derive(Debug, Clone, Default)]
struct Func {
    nblocks: usize,
    block0: usize,
    /// 0 not costed, 1 being costed, 2 costed.
    state: u8,
    cost: u64,
}

struct Fxs<'a> {
    w: &'a [u32],
    ids: Vec<Id>,
    blocks: Vec<Block>,
    funcs: Vec<Func>,
}

type R<T> = Result<T, String>;

const SHAPE: &str = "a loop is to be a for loop counted with constants, `for (int i = A; i < B; i += C)`";

/// A literal string at word `w` of an instruction ending at `end`: its text (NUL-terminated inside the words).
fn string_at(words: &[u32], w: usize, end: usize) -> Option<String> {
    if w >= end || end > words.len() {
        return None;
    }
    let bytes: Vec<u8> = words[w..end].iter().flat_map(|x| x.to_ne_bytes()).collect();
    let z = bytes.iter().position(|&b| b == 0)?;
    Some(String::from_utf8_lossy(&bytes[..z]).into_owned())
}

impl Fxs<'_> {
    fn id(&self, id: u32) -> Option<&Id> {
        (id != 0).then(|| self.ids.get(id as usize)).flatten()
    }

    /// Whether `id` names a type made before (`OpTypeVoid` to `OpTypeFunction`).
    fn is_type(&self, id: u32) -> bool {
        self.id(id).is_some_and(|t| (op::TYPE_VOID..=op::TYPE_FUNCTION).contains(&t.op))
    }

    /// The storage class of the memory a pointer value points into (a variable's own, else its pointer type's), `None`
    /// when it is no pointer.
    fn pointer_sc(&self, id: u32) -> Option<u8> {
        let p = self.id(id)?;
        if p.op == op::VARIABLE {
            return Some(p.sc);
        }
        self.id(p.ty).filter(|t| t.op == op::TYPE_POINTER).map(|t| t.sc)
    }

    fn opw(&self, w: usize) -> u32 {
        self.w[w] & 0xFFFF
    }

    fn lenw(&self, w: usize) -> usize {
        (self.w[w] >> 16) as usize
    }

    /// An int constant's value as a signed 64-bit number, and whether its type is signed.
    fn int_const(&self, id: u32) -> Option<(i64, bool)> {
        let c = self.id(id)?;
        if c.op != op::CONSTANT {
            return None;
        }
        let t = self.id(c.a)?;
        if t.op != op::TYPE_INT || t.a != 32 {
            return None;
        }
        let signed = t.b != 0;
        Some((if signed { i64::from(c.b as i32) } else { i64::from(c.b) }, signed))
    }

    /// The component count when `type` is a 32-bit float or a vector of 2 to 4 of them.
    fn float_vec(&self, ty: u32) -> Option<u32> {
        let t = self.id(ty)?;
        if t.op == op::TYPE_FLOAT {
            return (t.a == 32).then_some(1);
        }
        if t.op != op::TYPE_VECTOR {
            return None;
        }
        let c = self.id(t.a)?;
        (c.op == op::TYPE_FLOAT && c.a == 32 && (2..=4).contains(&t.b)).then_some(t.b)
    }

    /// The block of label `id` in function `f`.
    fn block_of(&self, f: usize, id: u32) -> Option<usize> {
        let l = self.id(id)?;
        if l.op != op::LABEL || l.func != Some(f) {
            return None;
        }
        l.block
    }

    fn blk(&self, f: usize, b: usize) -> &Block {
        &self.blocks[self.funcs[f].block0 + b]
    }

    /// The turns of the loop headed by block `h` of function `f` (the counted loop's shape, see the top).
    #[allow(clippy::too_many_lines)]
    fn loop_turns(&self, f: usize, h: usize) -> R<u64> {
        let w = self.w;
        let hb = self.blk(f, h).clone();
        let mut t = h;
        if hb.term_op == op::BRANCH {
            t = self
                .block_of(f, w[hb.term + 1])
                .ok_or_else(|| format!("{SHAPE}: its header branches out of the function"))?;
        }
        let tb = self.blk(f, t).clone();
        if tb.term_op != op::BRANCH_CONDITIONAL {
            return Err(format!("{SHAPE} (no test of its counter where it starts)"));
        }
        let (cond, go, out) = (w[tb.term + 1], w[tb.term + 2], w[tb.term + 3]);
        if out != hb.merge || go == hb.merge {
            return Err(format!("{SHAPE} (its test does not leave it when false)"));
        }
        // (the test: a comparison in T of a load of the counter with a constant)
        let mut at = 0;
        let mut q = tb.first;
        while q < tb.term {
            let o = self.opw(q);
            if (170..=179).contains(&o) && self.lenw(q) == 5 && w[q + 2] == cond {
                at = q;
            }
            q += self.lenw(q);
        }
        if at == 0 {
            return Err(format!("{SHAPE} (its test is not a comparison of whole numbers)"));
        }
        let mut cmp = self.opw(at);
        let (mut x, mut y) = (w[at + 3], w[at + 4]);
        let mut flipped = false;
        let (mut bound, _) = match self.int_const(y) {
            Some(v) => v,
            None => {
                core::mem::swap(&mut x, &mut y);
                flipped = true;
                self.int_const(y).ok_or_else(|| format!("{SHAPE} (its bound is not a constant)"))?
            }
        };
        // (x: a load of a function variable, in T)
        let mut var = 0;
        let mut q = tb.first;
        while q < tb.term {
            if self.opw(q) == op::LOAD && self.lenw(q) >= 4 && w[q + 2] == x {
                var = w[q + 3];
            }
            q += self.lenw(q);
        }
        match self.id(var) {
            Some(v) if v.op == op::VARIABLE && !v.global && v.sc == sc::FUNCTION => {}
            _ => return Err(format!("{SHAPE} (its test does not read a counter of the function's own)")),
        }
        if flipped {
            const SWAP: [u32; 10] = [170, 171, 176, 177, 178, 179, 172, 173, 174, 175];
            cmp = SWAP[(cmp - 170) as usize];
        }
        // (every use of the counter in the function: loads and stores alone, never its pointer passed on)
        let (mut init, mut step) = (0i64, 0i64);
        let (mut have_init, mut have_step) = (false, false);
        let (m, c) = match (self.block_of(f, hb.merge), self.block_of(f, hb.cont)) {
            (Some(m), Some(c)) if m > h && c > h && c < m => (m, c),
            _ => return Err(format!("{SHAPE} (its blocks are out of order)")),
        };
        for b in 0..self.funcs[f].nblocks {
            let bb = self.blk(f, b);
            let mut last_store = 0;
            let mut q = bb.first;
            while q < bb.end {
                let (o, len) = (self.opw(q), self.lenw(q));
                if (o == op::ACCESS_CHAIN || o == op::IN_BOUNDS_ACCESS_CHAIN) && len >= 4 && w[q + 3] == var {
                    return Err(format!("{SHAPE} (its counter is used through a pointer)"));
                }
                if o == op::FUNCTION_CALL && (4..len).any(|k| w[q + k] == var) {
                    return Err(format!("{SHAPE} (its counter is passed to a function)"));
                }
                if o == op::STORE && w[q + 1] == var {
                    last_store = w[q + 2];
                    if b >= h && b < m && b != c {
                        return Err(format!("{SHAPE} (its counter is changed inside it)"));
                    }
                    if b == c {
                        if have_step {
                            return Err(format!("{SHAPE} (its counter is stepped twice)"));
                        }
                        // (the step: a load of the counter in C, plus or minus a constant)
                        let (mut sop, mut l, mut r) = (0, 0, 0);
                        let mut p = bb.first;
                        while p < q {
                            let po = self.opw(p);
                            if (po == op::IADD || po == op::ISUB) && self.lenw(p) >= 5 && w[p + 2] == last_store {
                                (sop, l, r) = (po, w[p + 3], w[p + 4]);
                            }
                            p += self.lenw(p);
                        }
                        let (k, loaded) =
                            if sop == op::IADD && self.int_const(r).is_none() && self.int_const(l).is_some() {
                                (self.int_const(l).map_or(0, |v| v.0), r)
                            } else if sop != 0 && self.int_const(r).is_some() {
                                (self.int_const(r).map_or(0, |v| v.0), l)
                            } else {
                                (0, 0)
                            };
                        let mut from_var = false;
                        let mut p = bb.first;
                        while loaded != 0 && p < q {
                            if self.opw(p) == op::LOAD && self.lenw(p) >= 4 && w[p + 2] == loaded && w[p + 3] == var {
                                from_var = true;
                            }
                            p += self.lenw(p);
                        }
                        if !from_var || k == 0 {
                            return Err(format!("{SHAPE} (its counter's step is not a constant added or taken)"));
                        }
                        step = if sop == op::IADD { k } else { -k };
                        have_step = true;
                    }
                }
                q += len;
            }
            // (the start: the block before the header: it branches to it, and is not the continue block)
            if b != c && bb.term_op == op::BRANCH && w[bb.term + 1] == hb.label {
                if have_init || last_store == 0 {
                    return Err(format!("{SHAPE} (its counter is not set just before it)"));
                }
                init = self
                    .int_const(last_store)
                    .ok_or_else(|| format!("{SHAPE} (its counter does not start at a constant)"))?
                    .0;
                have_init = true;
            }
        }
        if !have_init || !have_step {
            return Err(format!("{SHAPE} (its counter's start or step is missing)"));
        }
        loop_count(cmp, init, &mut bound, step)
    }

    /// The most turns through function `fi`'s loops inside each other, its calls' own counted at the call.
    fn cost(&mut self, fi: usize) -> R<u64> {
        match self.funcs[fi].state {
            2 => return Ok(self.funcs[fi].cost),
            1 => return Err("a function calls itself (directly or through others): recursion is not allowed".into()),
            _ => {}
        }
        self.funcs[fi].state = 1;
        let mut most = 1u64;
        for b in 0..self.funcs[fi].nblocks {
            // (the loops b is inside: each header h before it whose merge is after it)
            let mut mult = 1u64;
            for h in 0..=b {
                let hb = self.blk(fi, h);
                if hb.merge == 0 {
                    continue;
                }
                let (merge, turns) = (hb.merge, hb.turns);
                if self.block_of(fi, merge).is_some_and(|m| b < m) {
                    mult = mult.saturating_mul(turns);
                }
                if mult > LOOP_TURNS {
                    break;
                }
            }
            let mut inner = 1u64;
            let bb = self.blk(fi, b).clone();
            let mut w = bb.first;
            while w < bb.end {
                if self.opw(w) == op::FUNCTION_CALL && self.lenw(w) >= 4 {
                    let callee = self.id(self.w[w + 3]).filter(|c| c.op == op::FUNCTION).and_then(|c| c.func);
                    let Some(callee) = callee else { return Err("a call of something that is not a function".into()) };
                    inner = inner.max(self.cost(callee)?);
                }
                w += self.lenw(w);
            }
            most = most.max(mult.saturating_mul(inner));
            if most > LOOP_TURNS {
                return Err(format!("loops inside each other (calls counted) turn {most} times: at most 1024 in all"));
            }
        }
        self.funcs[fi].state = 2;
        self.funcs[fi].cost = most;
        Ok(most)
    }
}

/// A counted loop's turns from its comparison (an `OpS/ULess...` code, 171 `!=`), its start, its bound and its step:
/// costed as 1 when it never turns (its test runs once).
fn loop_count(cmp: u32, mut init: i64, bound: &mut i64, step: i64) -> R<u64> {
    let unsigned = matches!(cmp, 172 | 174 | 176 | 178);
    if unsigned {
        init = i64::from(init as u32);
        *bound = i64::from(*bound as u32);
    } else {
        init = i64::from(init as i32);
        *bound = i64::from(*bound as i32);
    }
    let bound = *bound;
    let turns: i64 = match cmp {
        176 | 177 if step > 0 => {
            if init < bound {
                (bound - init + step - 1) / step
            } else {
                0
            }
        }
        178 | 179 if step > 0 => {
            if init <= bound {
                (bound - init) / step + 1
            } else {
                0
            }
        }
        172 | 173 if step < 0 => {
            if init > bound {
                (init - bound - step - 1) / -step
            } else {
                0
            }
        }
        174 | 175 if step < 0 => {
            if init >= bound {
                (init - bound) / -step + 1
            } else {
                0
            }
        }
        171 if (step == 1 && init <= bound) || (step == -1 && init >= bound) => (bound - init).abs(),
        _ => -1,
    };
    if turns < 0 {
        return Err(format!("{SHAPE} (its counter steps away from its bound)"));
    }
    // (the counter's last value stays a 32-bit number: no wrap-around on the way. Checked: the step is any 32-bit
    // constant of the mod's)
    let last = turns.checked_mul(step).and_then(|x| x.checked_add(init));
    let wraps = last.is_none_or(|last| {
        if unsigned {
            !(0..=0xFFFF_FFFF).contains(&last)
        } else {
            !(i64::from(i32::MIN)..=i64::from(i32::MAX)).contains(&last)
        }
    });
    if wraps {
        return Err(format!("{SHAPE} (its counter would wrap around)"));
    }
    if turns as u64 > LOOP_TURNS {
        return Err(format!("a loop turns {turns} times: at most 1024"));
    }
    Ok((turns as u64).max(1))
}

/// Checks a module against the template: its params and the GLSL source it keeps, or why it is refused (one line for
/// the mod's author).
#[allow(clippy::too_many_lines)]
pub fn check(words: &[u32]) -> Result<ShaderInfo, String> {
    let nwords = words.len();
    if nwords < 5 || words[0] != 0x0723_0203 {
        return Err("not SPIR-V".into());
    }
    if nwords > MAX_WORDS {
        return Err(format!("the shader is {nwords} words of SPIR-V: at most 65536"));
    }
    let (major, minor) = ((words[1] >> 16) & 0xFF, (words[1] >> 8) & 0xFF);
    if major != 1 || minor > 5 {
        return Err(format!("SPIR-V 1.0 to 1.5 is taken, not this version ({})", words[1]));
    }
    if words[3] == 0 || words[3] > MAX_IDS || words[4] != 0 {
        return Err("a damaged SPIR-V header".into());
    }
    let bound = words[3];
    let mut s = Fxs { w: words, ids: vec![Id::default(); bound as usize], blocks: Vec::new(), funcs: Vec::new() };
    let (mut entries, mut models, mut outputs, mut images, mut pushes) = (0, 0, 0, 0, 0);
    let (mut entry_fn, mut push_struct) = (0u32, 0u32);
    let mut in_func: Option<usize> = None;
    let mut in_block: Option<usize> = None;
    let mut loops = 0;
    // (the decorations and names come before the types they name: kept by word offset, read once the types are known)
    let mut names_at: Vec<usize> = Vec::new();
    let mut w = 5;
    while w < nwords {
        let (o, len) = (words[w] & 0xFFFF, (words[w] >> 16) as usize);
        if len == 0 || w + len > nwords {
            return Err("a damaged instruction".into());
        }
        let end = w + len;
        let need = |k: usize| if len < k { Err(format!("a damaged instruction (opcode {o})")) } else { Ok(()) };
        let result = |s: &mut Fxs<'_>, at: usize| -> R<usize> {
            need(at + 1)?;
            let id = words[w + at] as usize;
            if id == 0 || id >= s.ids.len() || s.ids[id].op != 0 {
                return Err("a damaged result id".into());
            }
            s.ids[id].op = o;
            // (a value's result type, before it: a type)
            if at == 2 {
                if !s.is_type(words[w + 1]) {
                    return Err("an instruction's result type is not a type".into());
                }
                s.ids[id].ty = words[w + 1];
            }
            Ok(id)
        };
        match o {
            op::CAPABILITY => {
                need(2)?;
                let c = words[w + 1];
                if c > 1 && c != 50 && c != 51 {
                    return Err(format!(
                        "the shader asks for a capability the template does not have ({c}): only Shader, Matrix, ImageQuery and DerivativeControl"
                    ));
                }
            }
            op::EXTENSION => {
                return Err(format!(
                    "the shader asks for an extension ({}): none is taken",
                    string_at(words, w + 1, end).unwrap_or_default()
                ));
            }
            op::EXT_INST_IMPORT => {
                let id = result(&mut s, 1)?;
                let name = string_at(words, w + 2, end);
                if name.as_deref() != Some("GLSL.std.450") {
                    return Err(format!(
                        "the shader imports {}: only GLSL.std.450 is taken",
                        name.as_deref().unwrap_or("?")
                    ));
                }
                s.ids[id].a = 1;
            }
            op::EXT_INST => {
                need(5)?;
                result(&mut s, 2)?;
                let set_ok = s.id(words[w + 3]).is_some_and(|i| i.op == op::EXT_INST_IMPORT && i.a != 0);
                let f = words[w + 4];
                if !set_ok {
                    return Err("an unknown extended instruction".into());
                }
                // (Modf and Frexp write through a pointer, the InterpolateAt ones read an input through one)
                if f == 35 || f == 51 || (76..=78).contains(&f) {
                    return Err(format!(
                        "the shader uses modf, frexp or interpolateAt (GLSL.std.450 {f}): use modf's and frexp's other forms, without an out parameter"
                    ));
                }
                if in_func.is_none() {
                    return Err("an instruction outside a function".into());
                }
            }
            op::MEMORY_MODEL => {
                need(3)?;
                if words[w + 1] != 0 || words[w + 2] != 1 {
                    return Err("the memory model is to be Logical GLSL450".into());
                }
                models += 1;
            }
            op::ENTRY_POINT => {
                need(4)?;
                if words[w + 1] != 4 || string_at(words, w + 3, end).as_deref() != Some("main") {
                    return Err("the shader's entry point is to be a fragment shader's main".into());
                }
                entries += 1;
                entry_fn = words[w + 2];
            }
            op::EXECUTION_MODE => {
                need(3)?;
                if words[w + 2] != 7 {
                    return Err(format!(
                        "the shader asks for an execution mode the template does not have ({}): only origin_upper_left, which glslang gives every fragment shader",
                        words[w + 2]
                    ));
                }
            }
            op::SOURCE | op::SOURCE_CONTINUED | op::NAME | op::LINE => {}
            op::STRING => {
                result(&mut s, 1)?;
            }
            op::MEMBER_NAME => {
                need(4)?;
                names_at.push(w);
            }
            op::DECORATE => {
                need(3)?;
                let d = words[w + 2];
                let id = words[w + 1] as usize;
                if id == 0 || id >= s.ids.len() {
                    return Err("a decoration of no id".into());
                }
                // (kept +1, 0 for none: a mod's 0xFFFFFFFF has no such number, and is refused)
                let value = || {
                    words[w + 3]
                        .checked_add(1)
                        .ok_or_else(|| format!("a decoration's value is too large ({})", words[w + 3]))
                };
                let t = &mut s.ids[id];
                match d {
                    dec::BLOCK => t.is_block = true,
                    dec::LOCATION if len >= 4 => t.location = value()?,
                    dec::BINDING if len >= 4 => t.binding = value()?,
                    dec::SET if len >= 4 => t.set = value()?,
                    dec::BUILTIN if len >= 4 => t.builtin = value()?,
                    1 | 3 => {
                        return Err(
                            "the shader has a specialization constant or a buffer: neither is in the template".into()
                        );
                    }
                    _ => {}
                }
            }
            op::MEMBER_DECORATE => {
                need(4)?;
                if words[w + 3] == dec::OFFSET && len >= 5 {
                    names_at.push(w);
                } else if words[w + 3] == dec::BUILTIN {
                    return Err(
                        "the shader declares a built-in block (gl_PerVertex): a fragment shader has none".into()
                    );
                }
            }
            op::TYPE_VOID | op::TYPE_BOOL => {
                result(&mut s, 1)?;
            }
            op::TYPE_FUNCTION => {
                result(&mut s, 1)?;
                need(3)?;
                if !(2..len).all(|k| s.is_type(words[w + k])) {
                    return Err("a damaged type".into());
                }
            }
            op::TYPE_INT | op::TYPE_FLOAT => {
                let id = result(&mut s, 1)?;
                need(3)?;
                if words[w + 2] != 32 {
                    return Err(format!("numbers are 32 bits in the template, not {}", words[w + 2]));
                }
                s.ids[id].a = 32;
                s.ids[id].b = if o == op::TYPE_INT && len >= 4 { words[w + 3] } else { 0 };
            }
            op::TYPE_VECTOR | op::TYPE_MATRIX | op::TYPE_ARRAY => {
                let id = result(&mut s, 1)?;
                need(4)?;
                if !s.is_type(words[w + 2]) {
                    return Err("a damaged type".into());
                }
                s.ids[id].a = words[w + 2];
                s.ids[id].b = words[w + 3];
            }
            op::TYPE_IMAGE => {
                result(&mut s, 1)?;
                need(9)?;
                let sampled_float = s.id(words[w + 2]).is_some_and(|i| i.op == op::TYPE_FLOAT);
                if !sampled_float
                    || words[w + 3] != 1
                    || words[w + 4] == 1
                    || words[w + 5] != 0
                    || words[w + 6] != 0
                    || words[w + 7] != 1
                    || words[w + 8] != 0
                {
                    return Err("the shader declares an image that is not the picture (a float sampler2D)".into());
                }
            }
            op::TYPE_SAMPLED_IMAGE => {
                result(&mut s, 1)?;
                need(3)?;
                if !s.id(words[w + 2]).is_some_and(|i| i.op == op::TYPE_IMAGE) {
                    return Err("a damaged sampler type".into());
                }
            }
            op::TYPE_STRUCT => {
                let id = result(&mut s, 1)?;
                if !(2..len).all(|k| s.is_type(words[w + k])) {
                    return Err("a damaged type".into());
                }
                // (its word offset: its members)
                s.ids[id].a = u32::try_from(w).unwrap_or(0);
            }
            op::TYPE_POINTER => {
                let id = result(&mut s, 1)?;
                need(4)?;
                let c = words[w + 2];
                let Ok(c8) = u8::try_from(c) else {
                    return Err(format!(
                        "the shader declares memory of a kind the template does not have (storage class {c}): no buffers, storage images or shared memory"
                    ));
                };
                if !matches!(
                    c8,
                    sc::UNIFORM_CONSTANT | sc::INPUT | sc::OUTPUT | sc::PRIVATE | sc::FUNCTION | sc::PUSH_CONSTANT
                ) {
                    return Err(format!(
                        "the shader declares memory of a kind the template does not have (storage class {c}): no buffers, storage images or shared memory"
                    ));
                }
                if !s.is_type(words[w + 3]) {
                    return Err("a damaged type".into());
                }
                s.ids[id].sc = c8;
                s.ids[id].a = words[w + 3];
            }
            op::CONSTANT_TRUE | op::CONSTANT_FALSE | op::CONSTANT_NULL | op::CONSTANT_COMPOSITE => {
                result(&mut s, 2)?;
            }
            op::CONSTANT => {
                let id = result(&mut s, 2)?;
                need(4)?;
                s.ids[id].a = words[w + 1];
                s.ids[id].b = words[w + 3];
            }
            op::VARIABLE => {
                let id = result(&mut s, 2)?;
                need(4)?;
                let c = words[w + 3];
                let pt = s.id(words[w + 1]).cloned();
                let Some(pt) = pt.filter(|p| p.op == op::TYPE_POINTER && u32::from(p.sc) == c) else {
                    return Err("a damaged variable".into());
                };
                let c8 = pt.sc;
                {
                    let v = &mut s.ids[id];
                    v.sc = c8;
                    v.a = pt.a;
                    v.global = in_func.is_none();
                    v.func = in_func;
                }
                if in_func.is_some() && c8 != sc::FUNCTION {
                    return Err("a damaged function variable".into());
                }
                if in_func.is_none() && c8 == sc::FUNCTION {
                    return Err("a damaged global variable".into());
                }
                if len > 4 && !matches!(c8, sc::PRIVATE | sc::FUNCTION | sc::OUTPUT) {
                    return Err("a damaged variable".into());
                }
                match c8 {
                    sc::UNIFORM_CONSTANT => images += 1,
                    sc::OUTPUT => outputs += 1,
                    sc::PUSH_CONSTANT => {
                        pushes += 1;
                        push_struct = pt.a;
                    }
                    _ => {}
                }
            }
            op::FUNCTION => {
                let id = result(&mut s, 2)?;
                need(5)?;
                if in_func.is_some() || s.funcs.len() >= FUNCTIONS_MAX {
                    return Err("too many functions, or one inside another".into());
                }
                let fi = s.funcs.len();
                s.funcs.push(Func { block0: s.blocks.len(), ..Func::default() });
                s.ids[id].func = Some(fi);
                in_func = Some(fi);
                in_block = None;
            }
            op::FUNCTION_PARAMETER => {
                result(&mut s, 2)?;
                if in_func.is_none() || in_block.is_some() {
                    return Err("a damaged function parameter".into());
                }
            }
            op::FUNCTION_END => {
                let (Some(fi), None) = (in_func, in_block) else { return Err("a function ends inside a block".into()) };
                s.funcs[fi].nblocks = s.blocks.len() - s.funcs[fi].block0;
                in_func = None;
            }
            op::LABEL => {
                let id = result(&mut s, 1)?;
                let (Some(fi), None) = (in_func, in_block) else {
                    return Err("a block outside a function, or inside another".into());
                };
                let bi = s.blocks.len();
                s.blocks.push(Block { label: words[w + 1], first: end, ..Block::default() });
                s.ids[id].block = Some(bi - s.funcs[fi].block0);
                s.ids[id].func = Some(fi);
                in_block = Some(bi);
            }
            op::LOOP_MERGE => {
                need(4)?;
                let Some(bi) = in_block else { return Err("a loop outside a block".into()) };
                s.blocks[bi].merge = words[w + 1];
                s.blocks[bi].cont = words[w + 2];
                loops += 1;
            }
            op::BRANCH | op::BRANCH_CONDITIONAL | op::SWITCH | op::RETURN | op::RETURN_VALUE | op::UNREACHABLE => {
                need(match o {
                    op::BRANCH => 2,
                    op::BRANCH_CONDITIONAL => 4,
                    op::SWITCH => 3,
                    _ => 1,
                })?;
                let Some(bi) = in_block else { return Err("a branch outside a block".into()) };
                s.blocks[bi].term_op = o;
                s.blocks[bi].term = w;
                s.blocks[bi].end = end;
                in_block = None;
            }
            op::FUNCTION_CALL | op::LOAD | op::STORE | op::ACCESS_CHAIN | op::IN_BOUNDS_ACCESS_CHAIN => {
                if in_block.is_none() {
                    return Err("an instruction outside a block".into());
                }
                if o == op::STORE {
                    need(3)?;
                    // (a store into the push block, the picture or an input, through a variable or a pointer into one:
                    // not writable)
                    match s.pointer_sc(words[w + 1]) {
                        Some(sc::PUSH_CONSTANT | sc::UNIFORM_CONSTANT | sc::INPUT) => {
                            return Err("the shader writes to its params, its picture or its input".into());
                        }
                        None => return Err("a damaged store".into()),
                        Some(_) => {}
                    }
                } else {
                    result(&mut s, 2)?;
                    if o == op::ACCESS_CHAIN || o == op::IN_BOUNDS_ACCESS_CHAIN {
                        // (a chain into the memory its base points into, as its type says)
                        need(4)?;
                        let t = s.id(words[w + 1]).filter(|t| t.op == op::TYPE_POINTER).map(|t| t.sc);
                        if t.is_none() || s.pointer_sc(words[w + 3]) != t {
                            return Err("a damaged access chain".into());
                        }
                    }
                }
            }
            _ => {
                if !plain_op(o) {
                    let what = match o {
                        252 | 4416 | 5380 => "discard",
                        99 => "an image store",
                        227..=242 => "an atomic",
                        224 | 225 => "a barrier",
                        63 | 64 => "a memory copy",
                        48..=52 => "a specialization constant",
                        _ => "an instruction",
                    };
                    return Err(format!("the shader uses {what} the template does not have (opcode {o})"));
                }
                if !matches!(
                    o,
                    op::NOP
                        | op::SOURCE_EXTENSION
                        | op::NO_LINE
                        | op::MODULE_PROCESSED
                        | op::SELECTION_MERGE
                        | op::RETURN
                        | op::RETURN_VALUE
                        | op::UNREACHABLE
                ) {
                    result(&mut s, 2)?;
                    if o != op::UNDEF && in_block.is_none() {
                        return Err("an instruction outside a block".into());
                    }
                    // (a pointer is made by a variable, an access chain or a parameter alone: one copied or chosen
                    // would carry a write past the checks of the memory it points into)
                    if s.id(words[w + 1]).is_some_and(|t| t.op == op::TYPE_POINTER) {
                        return Err(format!(
                            "the shader copies or chooses a pointer (opcode {o}): not in the template"
                        ));
                    }
                }
            }
        }
        w = end;
    }
    if in_func.is_some() {
        return Err("the last function has no end".into());
    }
    if entries != 1 || models != 1 {
        return Err("the shader is to have one entry point, a fragment shader's main".into());
    }
    let entry = s
        .id(entry_fn)
        .filter(|e| e.op == op::FUNCTION)
        .and_then(|e| e.func)
        .ok_or("the entry point is not a function")?;
    // ---- the resources ----
    if outputs != 1 {
        return Err("the shader is to have one output, `layout(location = 0) out vec4 color`".into());
    }
    if images > INPUTS_MAX {
        return Err(format!("the shader declares more than 4 inputs ({images} samplers)"));
    }
    let mut inputs = 0u32;
    if pushes > 1 {
        return Err("the shader declares more than one params block".into());
    }
    for v in s.ids.iter().skip(1) {
        if v.op != op::VARIABLE || !v.global {
            continue;
        }
        match v.sc {
            sc::UNIFORM_CONSTANT => {
                let bit = v.binding.checked_sub(1).filter(|b| *b < INPUTS_MAX as u32).map(|b| 1u32 << b);
                if !s.id(v.a).is_some_and(|t| t.op == op::TYPE_SAMPLED_IMAGE)
                    || v.set != 1
                    || bit.is_none_or(|b| inputs & b != 0)
                {
                    return Err("the picture is `layout(set = 0, binding = 0) uniform sampler2D scene`, one sampler, no \
                                array (an output effect's pass reads its other inputs at bindings 1 to 3, one sampler each)"
                        .into());
                }
                inputs |= bit.unwrap_or(0);
            }
            sc::OUTPUT => {
                if v.location != 1 || v.builtin != 0 || s.float_vec(v.a) != Some(4) {
                    return Err("the output is `layout(location = 0) out vec4 color`".into());
                }
            }
            sc::INPUT => {
                // (gl_FragCoord)
                if v.builtin == 15 + 1 && s.float_vec(v.a) == Some(4) {
                    continue;
                }
                if v.location != 1 || v.builtin != 0 || s.float_vec(v.a) != Some(2) {
                    return Err("the inputs are `layout(location = 0) in vec2 uv` and gl_FragCoord".into());
                }
            }
            _ => {}
        }
    }
    // ---- the params: the push block's members ----
    let mut params: Vec<ShaderParam> = Vec::new();
    let mut block_bytes = 0usize;
    if pushes > 0 {
        let t = s
            .id(push_struct)
            .filter(|t| t.op == op::TYPE_STRUCT && t.is_block)
            .ok_or("the params are a `layout(push_constant) uniform` block")?;
        let at = t.a as usize;
        let nm = (words[at] >> 16).saturating_sub(2) as usize;
        if nm > PARAMS_MAX {
            return Err("the params block has more than 16 members".into());
        }
        let mut names: Vec<Option<String>> = vec![None; nm];
        let mut offsets: Vec<Option<u32>> = vec![None; nm];
        for &nw in &names_at {
            let m = words[nw + 2] as usize;
            if words[nw + 1] != push_struct || m >= nm {
                continue;
            }
            if words[nw] & 0xFFFF == op::MEMBER_NAME {
                names[m] = string_at(words, nw + 3, nw + (words[nw] >> 16) as usize);
            } else {
                offsets[m] = Some(words[nw + 4]);
            }
        }
        for m in 0..nm {
            let n = s
                .float_vec(words[at + 2 + m])
                .ok_or_else(|| format!("the params are floats and vec2, vec3 or vec4 (member {m} is not)"))?;
            let name = names[m]
                .clone()
                .filter(|n| !n.is_empty() && n.len() < PARAM_NAME)
                .ok_or("a member of the params block has no name: compile with glslang's -g (docs/modding/gfx.md)")?;
            if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return Err(format!("a param's name is letters, digits and _ ({name})"));
            }
            if params.iter().any(|p| p.name == name) {
                return Err(format!("two params are named {name}"));
            }
            // (in u64: a mod's offset is any u32)
            let end = |o: u32| u64::from(o) + 4 * u64::from(n);
            let off = offsets[m]
                .filter(|&o| o % 4 == 0 && end(o) <= u64::from(PARAM_BYTES))
                .ok_or_else(|| format!("the params block passes 128 bytes, or a member has no offset ({name})"))?;
            block_bytes = block_bytes.max(end(off) as usize);
            params.push(ShaderParam { name, offset: off as usize, components: n as usize });
        }
    }
    // ---- control flow: back edges only from a loop's continue block, every loop counted, no recursion ----
    for fi in 0..s.funcs.len() {
        for b in 0..s.funcs[fi].nblocks {
            let bb = s.blk(fi, b).clone();
            if bb.end == 0 {
                return Err("a block has no end".into());
            }
            let len = (words[bb.term] >> 16) as usize;
            let mut targets: Vec<u32> = Vec::new();
            match bb.term_op {
                op::BRANCH => targets.push(words[bb.term + 1]),
                op::BRANCH_CONDITIONAL => targets.extend([words[bb.term + 2], words[bb.term + 3]]),
                op::SWITCH => {
                    if (len - 3) / 2 + 1 > 256 {
                        return Err("a switch of more than 255 cases".into());
                    }
                    targets.push(words[bb.term + 2]);
                    targets.extend((4..len).step_by(2).map(|k| words[bb.term + k]));
                }
                _ => {}
            }
            for t in targets {
                let to = s.block_of(fi, t).ok_or("a branch out of its function")?;
                if to > b {
                    continue;
                }
                let hb = s.blk(fi, to);
                if hb.merge == 0 || hb.cont != bb.label || bb.term_op != op::BRANCH {
                    return Err(
                        "the shader branches back other than to a loop's start from its end (a goto, or a loop glslang did not make)".into()
                    );
                }
            }
        }
        for b in 0..s.funcs[fi].nblocks {
            if s.blk(fi, b).merge == 0 {
                continue;
            }
            let turns = s.loop_turns(fi, b)?;
            let at = s.funcs[fi].block0 + b;
            s.blocks[at].turns = turns;
        }
    }
    s.cost(entry)?;
    // (the other functions too: one never called costs nothing, but a cycle of calls is refused wherever it is)
    for fi in 0..s.funcs.len() {
        s.cost(fi)?;
    }
    let _ = loops;
    Ok(ShaderInfo { params, block_bytes, inputs, source: source(words) })
}

/// The GLSL source a module made with glslang's `-g` keeps (`OpSource` and its `OpSourceContinued`), after the lines
/// glslang adds before it (up to and with its first `#line 1`); `None` when it keeps none.
#[must_use]
pub fn source(words: &[u32]) -> Option<String> {
    let mut out: Vec<u8> = Vec::new();
    let mut found = false;
    let mut w = 5;
    while w < words.len() {
        let (o, len) = (words[w] & 0xFFFF, (words[w] >> 16) as usize);
        if len == 0 || w + len > words.len() {
            return None;
        }
        let text = if o == op::SOURCE && len > 4 {
            found = true;
            w + 4
        } else if o == op::SOURCE_CONTINUED && found && len > 1 {
            w + 1
        } else {
            0
        };
        if text != 0 {
            let bytes: Vec<u8> = words[text..w + len].iter().flat_map(|x| x.to_ne_bytes()).collect();
            let k = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            out.extend_from_slice(&bytes[..k]);
        }
        // (the debug section is over)
        if o == op::FUNCTION {
            break;
        }
        w += len;
    }
    if !found {
        return None;
    }
    let mut s = String::from_utf8_lossy(&out).into_owned();
    if let Some(at) = s.find("#line 1\n") {
        s.drain(..at + 8);
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Vec<u32> {
        vec![0x0723_0203, 0x0001_0000, 0, 100, 0]
    }

    /// The least module the template takes: a fragment main that returns, `out vec4` at location 0 (word 25 its
    /// location), a params block of one float `a` at byte `offset` (word 30).
    fn least(offset: u32) -> Vec<u32> {
        let mut m = header();
        let word = |t: &[u8; 4]| u32::from_ne_bytes(*t);
        m.extend([(2 << 16) | op::CAPABILITY, 1]);
        m.extend([(3 << 16) | op::MEMORY_MODEL, 0, 1]);
        m.extend([(5 << 16) | op::ENTRY_POINT, 4, 10, word(b"main"), 0]);
        m.extend([(3 << 16) | op::EXECUTION_MODE, 10, 7]);
        m.extend([(4 << 16) | op::MEMBER_NAME, 7, 0, word(b"a\0\0\0")]);
        m.extend([(4 << 16) | op::DECORATE, 6, dec::LOCATION, 0]);
        m.extend([(5 << 16) | op::MEMBER_DECORATE, 7, 0, dec::OFFSET, offset]);
        m.extend([(3 << 16) | op::DECORATE, 7, dec::BLOCK]);
        m.extend([(2 << 16) | op::TYPE_VOID, 1]);
        m.extend([(3 << 16) | op::TYPE_FUNCTION, 2, 1]);
        m.extend([(3 << 16) | op::TYPE_FLOAT, 3, 32]);
        m.extend([(4 << 16) | op::TYPE_VECTOR, 4, 3, 4]);
        m.extend([(4 << 16) | op::TYPE_POINTER, 5, u32::from(sc::OUTPUT), 4]);
        m.extend([(4 << 16) | op::VARIABLE, 5, 6, u32::from(sc::OUTPUT)]);
        m.extend([(3 << 16) | op::TYPE_STRUCT, 7, 3]);
        m.extend([(4 << 16) | op::TYPE_POINTER, 8, u32::from(sc::PUSH_CONSTANT), 7]);
        m.extend([(4 << 16) | op::VARIABLE, 8, 9, u32::from(sc::PUSH_CONSTANT)]);
        m.extend([(5 << 16) | op::FUNCTION, 1, 10, 0, 2]);
        m.extend([(2 << 16) | op::LABEL, 11]);
        m.extend([(1 << 16) | op::RETURN, (1 << 16) | op::FUNCTION_END]);
        assert_eq!((m[25], m[30]), (0, offset));
        m
    }

    #[test]
    fn a_mods_large_decorations_and_offsets_are_refused() {
        let info = check(&least(4)).expect("the least module");
        assert_eq!((info.params.len(), info.params[0].offset, info.block_bytes), (1, 4, 8));
        // (the C wrapped these silently; overflow checks make a plain + abort the game)
        assert!(check(&least(0xFFFF_FFFC)).unwrap_err().contains("passes 128 bytes"));
        let mut m = least(0);
        m[25] = u32::MAX;
        assert!(check(&m).is_err());
    }

    /// The cases both checks share (tests/spirv_cases.py writes them; tests/test_gfx_effects.py runs the renderer's C on
    /// the same file): each taken, or refused in the same words.
    #[test]
    fn the_shared_cases_are_judged_as_the_renderers_check_judges_them() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../../../tests/data/spirv_cases.json")).expect("the cases");
        let cases = cases.as_array().expect("a list");
        assert!(cases.len() >= 10);
        for c in cases {
            let name = c["name"].as_str().unwrap();
            let want = c["expect"].as_str().unwrap();
            let words: Vec<u32> =
                c["words"].as_array().unwrap().iter().map(|w| u32::try_from(w.as_u64().unwrap()).unwrap()).collect();
            match check(&words) {
                Ok(_) => assert_eq!(want, "ok", "{name}: taken"),
                Err(why) => assert_eq!(why, want, "{name}"),
            }
        }
    }

    #[test]
    fn not_spirv_and_bad_versions_are_refused() {
        assert_eq!(check(&[1, 2, 3]).unwrap_err(), "not SPIR-V");
        let mut h = header();
        h[1] = 0x0001_0600;
        assert!(check(&h).unwrap_err().starts_with("SPIR-V 1.0 to 1.5 is taken"));
    }

    #[test]
    fn an_extension_is_refused_by_its_name() {
        let mut m = header();
        // OpExtension "SPV_x"
        let name = b"SPV_x\0\0\0";
        m.push((3 << 16) | op::EXTENSION);
        m.push(u32::from_ne_bytes(name[0..4].try_into().unwrap()));
        m.push(u32::from_ne_bytes(name[4..8].try_into().unwrap()));
        assert_eq!(check(&m).unwrap_err(), "the shader asks for an extension (SPV_x): none is taken");
    }

    #[test]
    fn counted_loops_count_their_turns() {
        let mut b = 10;
        assert_eq!(loop_count(177, 0, &mut b, 1), Ok(10), "i < 10");
        let mut b = 10;
        assert_eq!(loop_count(179, 0, &mut b, 2), Ok(6), "i <= 10, += 2");
        let mut b = 0;
        assert_eq!(loop_count(173, 5, &mut b, -1), Ok(5), "i > 0, --");
        let mut b = 0;
        assert_eq!(loop_count(177, 5, &mut b, 1), Ok(1), "never turns: costed once");
        let mut b = 2000;
        assert!(loop_count(177, 0, &mut b, 1).unwrap_err().contains("at most 1024"));
        let mut b = 10;
        assert!(loop_count(177, 0, &mut b, -1).unwrap_err().contains("steps away"));
    }

    #[test]
    fn the_source_after_glslangs_prelude() {
        let mut m = header();
        let text = b"// pre\n#line 1\nvoid main(){}\0";
        let mut bytes = text.to_vec();
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        let n = bytes.len() / 4;
        m.push(((4 + n as u32) << 16) | op::SOURCE);
        m.extend([2, 450, 0]);
        m.extend(bytes.chunks(4).map(|c| u32::from_ne_bytes(c.try_into().unwrap())));
        assert_eq!(source(&m).as_deref(), Some("void main(){}"));
        assert_eq!(source(&header()), None);
    }
}
