//! AINB 0x408 as a model: a whole behaviour tree read into its sections and written back with every offset computed
//! again, for a tree that gains nodes (content.tree's "add", [`super::add`]). The in-place reader of the parent module
//! stays what a tree's value changes go through; this is the layout a file that grows needs. Ported from
//! `host/mod_ainb_model.c` (Phase 5's behaviour-tree calls: ported from C that never ran in the game).
//!
//! **Strict.** Every byte of the file belongs to exactly one part (no hole, none read twice), every section where the
//! format's order puts it, the counts the header gives the ones the file has (its query count the nodes with flag bit
//! 0), every node's index its place, every connection entry inside its node's body. A file of the game read and written with
//! no change is the same bytes. The order the writer puts the sections in, back to back (an empty one at the next one's
//! offset):
//!
//! header, commands, nodes, blackboard, node bodies, attachment index, attachments (16-byte entries, then their 100-byte
//! bodies), immediate parameters (a table of 6 offsets, the 6 arrays), inputs and outputs (12 offsets, the 12 arrays),
//! multi-inputs, resident updates (one absolute pointer per connection of type 3, then the entries), preconditions,
//! expressions ("EXB ", absent when none), modules, entry strings, file hash, child replacement, a 0 word, enum
//! resolve, the string pool (to the file's end).
//!
//! **What moves when the file grows.** What holds an absolute offset: the header's section offsets, each node's body
//! offset, each body's connection-entry offsets, the immediate and io tables, each attachment's body offset and the resident
//! section's pointers. The model keeps the connection-entry offsets and the resident pointers relative (to their body and
//! their section), and the writer makes them absolute again. Everything else is an index (of a node, a parameter, a
//! blackboard entry) or a string's offset in the pool, which a node added at the end and a string appended to the pool
//! leave as they are.
//!
//! Nothing in a file is trusted: a file of a mod's pack is read with bounds, and refused (with where) when it is not one
//! this writes back the same.

use crate::bin::{cstr_at, put_u32, u16_at, u32_at};

/// The header's size.
pub const HEADER: usize = 0x74;
/// One command's size.
pub const COMMAND: usize = 0x18;
/// One node record's size.
pub const NODE: usize = 0x3C;
/// The fixed part of a node's body, before its connection-entry offsets.
pub const BODY: usize = 0xA4;
/// Nodes a tree may have, at most.
pub const NODES_MAX: usize = 0x7FFE;
/// The format version read and written.
pub const VERSION: u32 = 0x408;
/// Bytes of a file, at most (read or written).
pub const MAX: usize = 16 << 20;

/// The header's words, by their place in [`Model::h`] (the file's +0x08 + 4 * place).
pub mod h {
    /// The file's own name (a string's offset).
    pub const FILE: usize = 0;
    /// The commands' count.
    pub const NCMD: usize = 1;
    /// The nodes' count.
    pub const NNODE: usize = 2;
    /// The query nodes' count (nodes with flag bit 0).
    pub const NQUERY: usize = 3;
    /// The attachments' count.
    pub const NATTACH: usize = 4;
    /// The outputs' count.
    pub const NOUT: usize = 5;
    /// The blackboard's offset.
    pub const BB: usize = 6;
    /// The string pool's offset.
    pub const POOL: usize = 7;
    /// The enum resolve's offset.
    pub const ENUM: usize = 8;
    /// The immediate parameters' table offset.
    pub const IMM: usize = 9;
    /// The resident updates' offset.
    pub const RESIDENT: usize = 10;
    /// The inputs' and outputs' table offset.
    pub const IO: usize = 11;
    /// The multi-inputs' offset.
    pub const MULTI: usize = 12;
    /// The attachments' offset.
    pub const ATTACH: usize = 13;
    /// The attachment index's offset.
    pub const ATTIDX: usize = 14;
    /// The expressions' offset (0: none).
    pub const EXB: usize = 15;
    /// The child replacement's offset.
    pub const REPL: usize = 16;
    /// The preconditions' offset.
    pub const QUERY: usize = 17;
    /// The word at +0x50 (the resident section's offset again).
    pub const X50: usize = 18;
    /// The word at +0x54.
    pub const X54: usize = 19;
    /// The word at +0x58.
    pub const X58: usize = 20;
    /// The module list's offset.
    pub const MODULE: usize = 21;
    /// The category's name (a string's offset).
    pub const CAT: usize = 22;
    /// The category's number.
    pub const CATNUM: usize = 23;
    /// The entry strings' offset.
    pub const ACTION: usize = 24;
    /// The section at +0x6C (one 0 word).
    pub const X6C: usize = 25;
    /// The file hash's offset.
    pub const HASH: usize = 26;
}

/// The size of one immediate parameter entry, by type (int, bool, float, string, vec3, user-defined).
pub(crate) const IMM_SIZE: [usize; 6] = [12, 12, 12, 12, 20, 12];
/// The size of one input entry, by type.
pub(crate) const IN_SIZE: [usize; 6] = [16, 16, 16, 16, 24, 20];
/// The size of one output entry, by type.
pub(crate) const OUT_SIZE: [usize; 6] = [4, 4, 4, 4, 4, 8];
/// The size of one blackboard default, by slot (string, int, -, float, bool, vec3, pointer).
const SLOT_SIZE: [usize; 7] = [4, 4, 4, 4, 4, 12, 0];

/// Why a file is not one the model reads, or could not be written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    /// No "AIB " and version 0x408, or shorter than a header.
    #[error("not an AINB 0x408 file")]
    NotAinb,
    /// Over [`MAX`] bytes (read, or written).
    #[error("too large")]
    TooLarge,
    /// A part is not where the format puts it: what, and the file offset where it was found wrong.
    #[error("{what} (at 0x{at:x})")]
    Broken {
        /// What is wrong, in the C's words.
        what: &'static str,
        /// The file offset.
        at: usize,
    },
}

impl ModelError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            ModelError::NotAinb => "ainb_model.not_ainb",
            ModelError::TooLarge => "ainb_model.too_large",
            ModelError::Broken { .. } => "ainb_model.broken",
        }
    }
}

/// One node: its record, its body and how many connection entries the body ends with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// The node's record; its body offset (+0x14) as read (the writer sets it).
    pub rec: [u8; NODE],
    /// Its body; the connection entries' offsets (+0xA4...) relative to the body's start.
    pub body: Vec<u8>,
    /// Its connection entries (the sum of its 10 groups' counts).
    pub nlinks: usize,
}

/// A whole tree, section by section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// The header's words from +0x08 ([`h`]).
    pub h: [u32; 27],
    /// The commands.
    pub cmds: Vec<u8>,
    /// The blackboard.
    pub bb: Vec<u8>,
    /// The attachment index.
    pub attidx: Vec<u8>,
    /// The immediate parameters' six arrays, by type.
    pub imm: [Vec<u8>; 6],
    /// The inputs' and outputs' twelve arrays (in and out of each type in turn).
    pub io: [Vec<u8>; 12],
    /// The multi-inputs.
    pub multi: Vec<u8>,
    /// The resident updates: their pointers first (relative to the section's start), then the entries.
    pub resident: Vec<u8>,
    /// The preconditions.
    pub query: Vec<u8>,
    /// The expressions, `None` when the file has none.
    pub exb: Option<Vec<u8>>,
    /// The module list.
    pub module: Vec<u8>,
    /// The entry strings.
    pub action: Vec<u8>,
    /// The file hash.
    pub hash: Vec<u8>,
    /// The child replacement table.
    pub repl: Vec<u8>,
    /// The section at +0x6C.
    pub x6c: Vec<u8>,
    /// The enum resolve.
    pub enumr: Vec<u8>,
    /// The string pool.
    pub pool: Vec<u8>,
    /// The resident section's pointers (links of type 3).
    pub nres: usize,
    /// The nodes, by index.
    pub nodes: Vec<Node>,
    /// Each attachment: its 16-byte entry, then its 100-byte body.
    pub atts: Vec<[u8; 116]>,
}

/// The reader: each part taken once, the first wrong one remembered.
struct Rd<'a> {
    b: &'a [u8],
    seen: Vec<bool>,
    bad: Option<(&'static str, usize)>,
}

impl Rd<'_> {
    fn fits(&self, o: usize, len: usize) -> bool {
        o <= self.b.len() && len <= self.b.len() - o
    }
    fn u32(&self, o: usize) -> u32 {
        u32_at(self.b, o).unwrap_or(0)
    }
    fn u16(&self, o: usize) -> u16 {
        u16_at(self.b, o).unwrap_or(0)
    }
    fn fail(&mut self, what: &'static str, at: usize) {
        if self.bad.is_none() {
            self.bad = Some((what, at));
        }
    }
    /// Bytes `[o, o + len)` taken for `what`: `false` when outside the file or taken before.
    fn take(&mut self, o: usize, len: usize, what: &'static str) -> bool {
        if self.bad.is_some() {
            return false;
        }
        if !self.fits(o, len) {
            self.bad = Some((what, o));
            return false;
        }
        if let Some(i) = (o..o + len).find(|&i| self.seen[i]) {
            self.bad = Some((what, i));
            return false;
        }
        self.seen[o..o + len].fill(true);
        true
    }
    /// The bytes `[o, o + len)` taken and copied, empty when they could not be taken.
    fn blob(&mut self, o: usize, len: usize, what: &'static str) -> Vec<u8> {
        if self.take(o, len, what) { self.b[o..o + len].to_vec() } else { Vec::new() }
    }
}

impl Model {
    /// A file read whole, by the rules above.
    pub fn read(data: &[u8]) -> Result<Model, ModelError> {
        let n = data.len();
        if n < HEADER || !data.starts_with(b"AIB ") || u32_at(data, 4) != Some(VERSION) {
            return Err(ModelError::NotAinb);
        }
        if n > MAX {
            return Err(ModelError::TooLarge);
        }
        let mut r = Rd { b: data, seen: vec![false; n], bad: None };
        r.take(0, HEADER, "the header");
        let mut hw = [0u32; 27];
        for (k, w) in hw.iter_mut().enumerate() {
            *w = r.u32(8 + 4 * k);
        }
        let hv = |k: usize| hw[k] as usize;
        let mut m = Model {
            h: hw,
            cmds: Vec::new(),
            bb: Vec::new(),
            attidx: Vec::new(),
            imm: Default::default(),
            io: Default::default(),
            multi: Vec::new(),
            resident: Vec::new(),
            query: Vec::new(),
            exb: None,
            module: Vec::new(),
            action: Vec::new(),
            hash: Vec::new(),
            repl: Vec::new(),
            x6c: Vec::new(),
            enumr: Vec::new(),
            pool: Vec::new(),
            nres: 0,
            nodes: Vec::new(),
            atts: Vec::new(),
        };
        // The sections' starts: each runs to the next one (the format's order).
        let mut starts: Vec<usize> = [
            h::BB,
            h::POOL,
            h::ENUM,
            h::IMM,
            h::RESIDENT,
            h::IO,
            h::MULTI,
            h::ATTACH,
            h::ATTIDX,
            h::EXB,
            h::REPL,
            h::QUERY,
            h::X50,
            h::MODULE,
            h::ACTION,
            h::X6C,
            h::HASH,
        ]
        .iter()
        .filter(|&&k| hw[k] != 0)
        .map(|&k| hv(k))
        .collect();
        starts.push(n);
        starts.sort_unstable();
        let end_of = |o: usize| starts.iter().copied().find(|&s| s > o).unwrap_or(o);

        if hw[h::NCMD] > 4096 || hv(h::NNODE) > NODES_MAX || hw[h::NATTACH] > 65535 {
            r.fail("its counts are past the format's", 0x0C);
        }
        if r.bad.is_none() && hw[h::X50] != hw[h::RESIDENT] {
            r.fail("its +0x50 is not its resident section's", 0x58);
        }

        // The commands and the nodes.
        m.cmds = r.blob(HEADER, COMMAND * hv(h::NCMD), "the commands");
        let nodes_at = HEADER + COMMAND * hv(h::NCMD);
        let nnodes = if r.bad.is_some() { 0 } else { hv(h::NNODE) };
        let mut bodies: Vec<(usize, usize)> = Vec::new();
        let (mut nquery, mut natt_idx) = (0u32, 0usize);
        if r.bad.is_none() && r.take(nodes_at, NODE * nnodes, "the nodes") {
            for i in 0..nnodes {
                let at = nodes_at + NODE * i;
                let mut rec = [0u8; NODE];
                rec.copy_from_slice(&data[at..at + NODE]);
                if usize::from(u16::from_le_bytes([rec[2], rec[3]])) != i {
                    r.fail("a node's index is not its place", at);
                    break;
                }
                nquery += u32::from(rec[6] & 1);
                natt_idx += usize::from(u16::from_le_bytes([rec[4], rec[5]]));
                bodies.push((u32_at(&rec, 0x14).unwrap_or(0) as usize, i));
                m.nodes.push(Node { rec, body: Vec::new(), nlinks: 0 });
            }
        }
        if r.bad.is_none() && nquery != hw[h::NQUERY] {
            r.fail("its query count is not its nodes with flag bit 0", 0x14);
        }

        // The blackboard: its 7 slots' counts, its entries, their defaults, then its file references.
        if r.bad.is_none() {
            let g = hv(h::BB);
            let (mut total, mut values, mut files) = (0usize, 0usize, 0usize);
            for (s, size) in SLOT_SIZE.iter().enumerate() {
                let c = usize::from(r.u16(g + 8 * s));
                total += c;
                values += c * size;
            }
            for k in 0..total {
                let nm = r.u32(g + 0x38 + 8 * k);
                if nm & 0x8000_0000 != 0 {
                    files = files.max(((nm >> 24) & 0x7F) as usize + 1);
                }
            }
            m.bb = r.blob(g, 0x38 + 8 * total + values + 16 * files, "the blackboard");
        }

        // The bodies: each runs to the next one, the last to the first section after them.
        let after = [hv(h::ATTIDX), hv(h::ATTACH), hv(h::IMM)].into_iter().filter(|&c| c != 0).min().unwrap_or(0);
        if r.bad.is_none() {
            bodies.sort_by_key(|&(at, _)| at);
        }
        for s in 0..bodies.len() {
            if r.bad.is_some() {
                break;
            }
            let (st, node) = bodies[s];
            let en = bodies.get(s + 1).map_or(after, |b| b.0);
            if en < st + BODY {
                r.fail("a node's body is too short", st);
                break;
            }
            let body = r.blob(st, en - st, "a node's body");
            if r.bad.is_some() {
                break;
            }
            let tot: usize = (0..10).map(|t| usize::from(body[0x90 + 2 * t])).sum();
            let mut body = body;
            let mut prev = BODY + 4 * tot;
            if prev > body.len() {
                r.fail("a node's connection table runs past its body", st);
            }
            for k in 0..tot {
                if r.bad.is_some() {
                    break;
                }
                let at = u32_at(&body, BODY + 4 * k).unwrap_or(0) as usize;
                if at < st || at - st != prev || at - st + 8 > body.len() {
                    r.fail("a node's connection entries are not in order inside its body", st);
                    break;
                }
                let next = if k + 1 < tot {
                    (u32_at(&body, BODY + 4 * (k + 1)).unwrap_or(0) as usize).wrapping_sub(st)
                } else {
                    body.len()
                };
                if next < prev + 8 || next > body.len() {
                    r.fail("a node's connection entries are not in order inside its body", st);
                    break;
                }
                put_u32(&mut body, BODY + 4 * k, (at - st) as u32);
                prev = next;
            }
            if r.bad.is_none() && prev != body.len() {
                r.fail("a node's body has bytes after its links", st);
            }
            // (links of type 3: each has a pointer in the resident section)
            m.nres += usize::from(body[0x90 + 6]);
            let nd = &mut m.nodes[node];
            nd.nlinks = tot;
            nd.body = body;
        }

        // The attachments.
        m.attidx = r.blob(hv(h::ATTIDX), 4 * natt_idx, "the attachment index");
        let natts = hv(h::NATTACH);
        for k in 0..natts {
            if r.bad.is_some() {
                break;
            }
            let e = hv(h::ATTACH) + 16 * k;
            if !r.take(e, 16, "an attachment") {
                break;
            }
            let mut att = [0u8; 116];
            att[..16].copy_from_slice(&data[e..e + 16]);
            let p = r.u32(e + 4) as usize;
            if !r.take(p, 100, "an attachment's body") {
                break;
            }
            att[16..].copy_from_slice(&data[p..p + 100]);
            m.atts.push(att);
        }

        // The immediate parameters, the inputs and the outputs: a table of offsets, then whole entries.
        if r.bad.is_none() && r.take(hv(h::IMM), 24, "the immediate table") {
            for (t, &size) in IMM_SIZE.iter().enumerate() {
                if r.bad.is_some() {
                    break;
                }
                let a = r.u32(hv(h::IMM) + 4 * t) as usize;
                let e = if t < 5 { r.u32(hv(h::IMM) + 4 * (t + 1)) as usize } else { hv(h::IO) };
                if e < a || !(e - a).is_multiple_of(size) {
                    r.fail("an immediate array is not whole entries", a);
                } else {
                    m.imm[t] = r.blob(a, e - a, "an immediate array");
                }
            }
        }
        if r.bad.is_none() && r.take(hv(h::IO), 48, "the io table") {
            for j in 0..12 {
                if r.bad.is_some() {
                    break;
                }
                let a = r.u32(hv(h::IO) + 4 * j) as usize;
                let e = if j < 11 { r.u32(hv(h::IO) + 4 * (j + 1)) as usize } else { hv(h::MULTI) };
                let sz = if j & 1 == 1 { OUT_SIZE[j / 2] } else { IN_SIZE[j / 2] };
                if e < a || !(e - a).is_multiple_of(sz) {
                    r.fail("an io array is not whole entries", a);
                } else {
                    m.io[j] = r.blob(a, e - a, "an io array");
                }
            }
        }

        // The sections after them, each to the next one the format puts after it.
        if r.bad.is_none() {
            let (mu, re, qu) = (hv(h::MULTI), hv(h::RESIDENT), hv(h::QUERY));
            let mend = if mu == re { mu } else { end_of(mu) };
            if mend >= mu {
                m.multi = r.blob(mu, mend - mu, "the multi-inputs");
            }
            let rend = if re < qu { qu } else { re };
            m.resident = r.blob(re, rend - re, "the resident updates");
            if r.bad.is_none() && 4 * m.nres > m.resident.len() {
                r.fail("its resident pointers run past their section", re);
            }
            for k in 0..m.nres {
                if r.bad.is_some() {
                    break;
                }
                let p = u32_at(&m.resident, 4 * k).unwrap_or(0) as usize;
                if p < re || p >= rend {
                    r.fail("a resident pointer is outside its section", re + 4 * k);
                } else {
                    put_u32(&mut m.resident, 4 * k, (p - re) as u32);
                }
            }
            let (ex, mo) = (hv(h::EXB), hv(h::MODULE));
            let qend = if ex != 0 { ex } else { mo };
            if r.bad.is_none() && (qend < qu || (qend - qu) % 4 != 0) {
                r.fail("its preconditions are not whole entries", qu);
            }
            m.query = r.blob(qu, qend.wrapping_sub(qu), "the preconditions");
            if ex != 0 {
                if r.bad.is_none() && mo < ex {
                    r.fail("its expressions are not before its modules", ex);
                }
                m.exb = Some(r.blob(ex, mo.wrapping_sub(ex), "the expressions"));
            }
            let len = 4 + 12 * (r.u32(mo) & 0xFFFF) as usize;
            m.module = r.blob(mo, len, "the module list");
            let ac = hv(h::ACTION);
            let len = 4 + 12 * (r.u32(ac) & 0xFFFF) as usize;
            m.action = r.blob(ac, len, "the entry strings");
            m.hash = r.blob(hv(h::HASH), 8, "the file hash");
            let (rp, x6, en) = (hv(h::REPL), hv(h::X6C), hv(h::ENUM));
            if r.bad.is_none() && (x6 < rp || en < x6) {
                r.fail("its child replacement is not before its enum resolve", rp);
            }
            m.repl = r.blob(rp, x6.wrapping_sub(rp), "the child replacement");
            m.x6c = r.blob(x6, en.wrapping_sub(x6), "the word at +0x6C");
            let len = 4 + 12 * (r.u32(en) & 0xFFFF) as usize;
            m.enumr = r.blob(en, len, "the enum resolve");
            let po = hv(h::POOL);
            if r.bad.is_none() && (po >= n || data[n - 1] != 0) {
                r.fail("its string pool is not at its end", po);
            }
            m.pool = r.blob(po, n.wrapping_sub(po), "the string pool");
        }
        if r.bad.is_none()
            && let Some(i) = r.seen.iter().position(|&s| !s)
        {
            r.fail("a part the format has no place for", i);
        }
        if r.bad.is_none() && m.nodes.iter().any(|nd| m.str_bytes(u32_at(&nd.rec, 8).unwrap_or(0)).is_none()) {
            // (the C named no place for this one: its offset stayed 0)
            r.fail("a node's name is not a string of the pool", 0);
        }
        match r.bad {
            Some((what, at)) => Err(ModelError::Broken { what, at }),
            None => Ok(m),
        }
    }

    /// The file of the model, every offset and count computed; [`ModelError::TooLarge`] over [`MAX`] bytes.
    pub fn write(&self) -> Result<Vec<u8>, ModelError> {
        let mut o = Out { p: Vec::new() };
        let mut hw = self.h;
        o.grow(HEADER)?;
        o.put(&self.cmds)?;
        let nodes_at = o.grow(NODE * self.nodes.len())?;
        hw[h::BB] = o.put(&self.bb)? as u32;
        let mut nquery = 0u32;
        for (i, nd) in self.nodes.iter().enumerate() {
            let st = o.put(&nd.body)?;
            for k in 0..nd.nlinks {
                let rel = u32_at(&nd.body, BODY + 4 * k).unwrap_or(0);
                put_u32(&mut o.p, st + BODY + 4 * k, st as u32 + rel);
            }
            let rec = nodes_at + NODE * i;
            o.p[rec..rec + NODE].copy_from_slice(&nd.rec);
            put_u32(&mut o.p, rec + 0x14, st as u32);
            nquery += u32::from(nd.rec[6] & 1);
        }
        hw[h::NNODE] = self.nodes.len() as u32;
        hw[h::NQUERY] = nquery;
        hw[h::NATTACH] = self.atts.len() as u32;
        hw[h::ATTIDX] = o.put(&self.attidx)? as u32;
        let attach = o.grow(16 * self.atts.len())?;
        hw[h::ATTACH] = attach as u32;
        for (k, att) in self.atts.iter().enumerate() {
            let b = o.grow(100)?;
            o.p[b..b + 100].copy_from_slice(&att[16..]);
            let e = attach + 16 * k;
            o.p[e..e + 16].copy_from_slice(&att[..16]);
            put_u32(&mut o.p, e + 4, b as u32);
        }
        let imm = o.grow(24)?;
        hw[h::IMM] = imm as u32;
        for (t, arr) in self.imm.iter().enumerate() {
            let a = o.put(arr)?;
            put_u32(&mut o.p, imm + 4 * t, a as u32);
        }
        let io = o.grow(48)?;
        hw[h::IO] = io as u32;
        for (j, arr) in self.io.iter().enumerate() {
            let a = o.put(arr)?;
            put_u32(&mut o.p, io + 4 * j, a as u32);
        }
        hw[h::MULTI] = o.put(&self.multi)? as u32;
        let re = o.put(&self.resident)?;
        hw[h::RESIDENT] = re as u32;
        hw[h::X50] = re as u32;
        for k in 0..self.nres {
            let at = re + 4 * k;
            let rel = u32_at(&o.p, at).unwrap_or(0);
            put_u32(&mut o.p, at, rel + re as u32);
        }
        hw[h::QUERY] = o.put(&self.query)? as u32;
        hw[h::EXB] = match &self.exb {
            Some(exb) => o.put(exb)? as u32,
            None => 0,
        };
        hw[h::MODULE] = o.put(&self.module)? as u32;
        hw[h::ACTION] = o.put(&self.action)? as u32;
        hw[h::HASH] = o.put(&self.hash)? as u32;
        hw[h::REPL] = o.put(&self.repl)? as u32;
        hw[h::X6C] = o.put(&self.x6c)? as u32;
        hw[h::ENUM] = o.put(&self.enumr)? as u32;
        hw[h::POOL] = o.put(&self.pool)? as u32;
        o.p[..4].copy_from_slice(b"AIB ");
        put_u32(&mut o.p, 4, VERSION);
        for (k, w) in hw.iter().enumerate() {
            put_u32(&mut o.p, 8 + 4 * k, *w);
        }
        Ok(o.p)
    }

    /// The string at pool offset `off`, as bytes, `None` when it is not one (no NUL before the pool's end).
    #[must_use]
    pub fn str_bytes(&self, off: u32) -> Option<&[u8]> {
        let off = off as usize;
        if off >= self.pool.len() {
            return None;
        }
        cstr_at(&self.pool, off)
    }

    /// The string at pool offset `off` as text, `None` when it is not one or not UTF-8.
    #[must_use]
    pub fn str(&self, off: u32) -> Option<&str> {
        std::str::from_utf8(self.str_bytes(off)?).ok()
    }

    /// `s`'s offset in the pool: the first string of the pool that is `s`, or `s` appended at the pool's end (where
    /// nothing moves).
    pub fn string(&mut self, s: &str) -> u32 {
        let s = s.as_bytes();
        let mut at = 0;
        while at < self.pool.len() {
            let len = self.pool[at..].iter().position(|&c| c == 0).unwrap_or(self.pool.len() - at);
            if &self.pool[at..at + len] == s {
                return at as u32;
            }
            at += len + 1;
        }
        let at = self.pool.len();
        self.pool.extend_from_slice(s);
        self.pool.push(0);
        at as u32
    }

    /// A node appended (its record and body copied; its index set to its place): its index, `None` when the tree has
    /// [`NODES_MAX`] nodes already.
    pub fn append(&mut self, rec: &[u8; NODE], body: &[u8], nlinks: usize) -> Option<usize> {
        let index = self.nodes.len();
        if index >= NODES_MAX {
            return None;
        }
        let mut rec = *rec;
        rec[2..4].copy_from_slice(&(index as u16).to_le_bytes());
        self.nodes.push(Node { rec, body: body.to_vec(), nlinks });
        Some(index)
    }

    /// How many links of type `lt` (2: its children) node `node` has: 0 for no such node or type.
    #[must_use]
    pub fn connection_count(&self, node: usize, lt: usize) -> usize {
        match self.nodes.get(node) {
            Some(nd) if lt < 10 => usize::from(nd.body.get(0x90 + 2 * lt).copied().unwrap_or(0)),
            _ => 0,
        }
    }

    /// The `k`-th connection of type `lt` of node `node`: its entry's bytes in the body (node, name or index, extra words),
    /// `None` past the group's count or when the group's first entry (as the file gives it) is past the node's links.
    #[must_use]
    pub fn connection(&self, node: usize, lt: usize, k: usize) -> Option<&[u8]> {
        if k >= self.connection_count(node, lt) {
            return None;
        }
        let nd = &self.nodes[node];
        let at = usize::from(*nd.body.get(0x91 + 2 * lt)?) + k;
        if at >= nd.nlinks {
            return None;
        }
        let o = u32_at(&nd.body, BODY + 4 * at)? as usize;
        let e = if at + 1 < nd.nlinks { u32_at(&nd.body, BODY + 4 * (at + 1))? as usize } else { nd.body.len() };
        nd.body.get(o..e)
    }

    /// Node `i`'s immediate (`which` < 6: of type `which`) or io (6 + j: array j) entries as a range of their array,
    /// with the array; `None` when outside it.
    fn range_of(&self, i: usize, which: usize) -> Option<&[u8]> {
        let nd = &self.nodes[i];
        let pair = if which < 6 { 8 * which } else { 0x30 + 8 * (which - 6) };
        let (first, count) = (u32_at(&nd.body, pair)? as usize, u32_at(&nd.body, pair + 4)? as usize);
        let (sz, arr) = if which < 6 {
            (IMM_SIZE[which], &self.imm[which])
        } else {
            let j = which - 6;
            (if j & 1 == 1 { OUT_SIZE[j / 2] } else { IN_SIZE[j / 2] }, &self.io[j])
        };
        if count > 65535 || first * sz > arr.len() || count * sz > arr.len() - first * sz {
            return None;
        }
        Some(&arr[first * sz..(first + count) * sz])
    }

    /// Whether node `a` of `x` and node `b` of `y` are the same: the record (its body offset aside), the body, and the
    /// immediate parameters, inputs and outputs it names, byte for byte.
    #[must_use]
    pub fn same_node(x: &Model, a: usize, y: &Model, b: usize) -> bool {
        let (Some(p), Some(q)) = (x.nodes.get(a), y.nodes.get(b)) else { return false };
        if p.rec[..0x14] != q.rec[..0x14] || p.rec[0x18..] != q.rec[0x18..] || p.body != q.body {
            return false;
        }
        (0..18).all(|w| x.range_of(a, w) == y.range_of(b, w))
    }
}

/// The writer's buffer.
struct Out {
    p: Vec<u8>,
}

impl Out {
    /// `len` zero bytes at the end: their offset.
    fn grow(&mut self, len: usize) -> Result<usize, ModelError> {
        let at = self.p.len();
        if at + len > MAX {
            return Err(ModelError::TooLarge);
        }
        self.p.resize(at + len, 0);
        Ok(at)
    }
    /// `b` at the end: its offset.
    fn put(&mut self, b: &[u8]) -> Result<usize, ModelError> {
        let at = self.grow(b.len())?;
        self.p[at..].copy_from_slice(b);
        Ok(at)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small tree's model built by hand: category "AI", file name "Test", one command starting at node 0, and
    /// `names.len()` nodes of type 0 named so, the first with one child connection to the second (when there is one) and
    /// one float immediate parameter "Time" (1.0). The pool's first string is "" (as the game's are).
    pub(crate) fn sample(names: &[&str]) -> Model {
        let mut m = Model {
            h: [0; 27],
            cmds: vec![0; COMMAND],
            bb: vec![0; 0x38],
            attidx: Vec::new(),
            imm: Default::default(),
            io: Default::default(),
            multi: Vec::new(),
            resident: Vec::new(),
            query: Vec::new(),
            exb: None,
            module: vec![0; 4],
            action: vec![0; 4],
            hash: vec![0; 8],
            repl: vec![0; 4],
            x6c: vec![0; 4],
            enumr: vec![0; 4],
            pool: vec![0],
            nres: 0,
            nodes: Vec::new(),
            atts: Vec::new(),
        };
        m.h[h::NCMD] = 1;
        m.h[h::FILE] = m.string("Test");
        m.h[h::CAT] = m.string("AI");
        let cmd = m.string("Execute");
        put_u32(&mut m.cmds, 0, cmd);
        let time = m.string("Time");
        let mut entry = vec![0u8; 12];
        put_u32(&mut entry, 0, time);
        put_u32(&mut entry, 8, 1.0f32.to_bits());
        m.imm[2] = entry;
        for (i, name) in names.iter().enumerate() {
            let mut rec = [0u8; NODE];
            let nm = m.string(name);
            put_u32(&mut rec, 8, nm);
            let mut body = vec![0u8; BODY];
            let mut nlinks = 0;
            if i == 0 {
                put_u32(&mut body, 16, 0);
                put_u32(&mut body, 20, 1);
                if names.len() > 1 {
                    body[0x94] = 1;
                    for t in 3..10 {
                        body[0x91 + 2 * t] = 1;
                    }
                    let slot = m.string("Next");
                    body.extend_from_slice(&((BODY + 4) as u32).to_le_bytes());
                    body.extend_from_slice(&1u32.to_le_bytes());
                    body.extend_from_slice(&slot.to_le_bytes());
                    nlinks = 1;
                }
            }
            m.append(&rec, &body, nlinks);
        }
        m
    }

    #[test]
    fn writes_and_reads_back_the_same_bytes() {
        let m = sample(&["Root", "Wait"]);
        let bytes = m.write().unwrap();
        let back = Model::read(&bytes).unwrap();
        assert_eq!(back.write().unwrap(), bytes, "a file read and written with no change is the same bytes");
        // (the connection offsets are relative in the model, as they were built)
        assert!(back.nodes.iter().zip(&m.nodes).all(|(x, y)| x.body == y.body && x.nlinks == y.nlinks));
        assert_eq!(back.pool, m.pool);
        assert_eq!(back.h[h::NNODE], 2);
        assert_eq!(back.str(back.h[h::CAT]), Some("AI"));
        assert_eq!(back.connection_count(0, 2), 1);
        assert_eq!(u32_at(back.connection(0, 2, 0).unwrap(), 0), Some(1));
        assert_eq!(back.connection(0, 2, 1), None);
        assert_eq!(back.connection_count(1, 2), 0);
    }

    #[test]
    fn refuses_what_is_not_its_layout() {
        assert_eq!(Model::read(b"AIB "), Err(ModelError::NotAinb));
        let bytes = sample(&["Root"]).write().unwrap();
        let mut query = bytes.clone();
        query[8 + 4 * h::NQUERY] = 1;
        assert_eq!(
            Model::read(&query),
            Err(ModelError::Broken { what: "its query count is not its nodes with flag bit 0", at: 0x14 })
        );
        let mut index = bytes.clone();
        let rec = HEADER + COMMAND;
        index[rec + 2] = 5;
        assert_eq!(Model::read(&index), Err(ModelError::Broken { what: "a node's index is not its place", at: rec }));
        let mut x50 = bytes;
        x50[8 + 4 * h::X50] ^= 1;
        assert!(matches!(Model::read(&x50), Err(ModelError::Broken { at: 0x58, .. })));
    }

    #[test]
    fn strings_are_found_or_appended() {
        let mut m = sample(&["Root"]);
        let n = m.pool.len();
        assert_eq!(m.string("AI"), m.h[h::CAT]);
        assert_eq!(m.pool.len(), n);
        let at = m.string("New");
        assert_eq!(at as usize, n);
        assert_eq!(m.str(at), Some("New"));
        assert_eq!(m.str(u32::MAX), None);
    }

    #[test]
    fn same_node_compares_what_a_node_names() {
        let a = sample(&["Root", "Wait"]);
        let mut b = a.clone();
        assert!(Model::same_node(&a, 0, &b, 0));
        put_u32(&mut b.imm[2], 8, 2.0f32.to_bits());
        assert!(!Model::same_node(&a, 0, &b, 0), "its parameter's value changed");
        assert!(Model::same_node(&a, 1, &b, 1), "the other names no parameter");
        assert!(!Model::same_node(&a, 0, &b, 5));
    }
}
