//! AINB, the game's behaviour-tree files (`.ainb`, version 0x408): read with bounds, shown as JSON, and changed in
//! place, for the content stage's trees (`content.tree`, the pack builder) and a removal's check of what an actor's own
//! trees use. Ported from `host/mod_ainb.c` (the behaviour-tree calls of the mod API's Phase 5: untested C).
//!
//! The bytes may come from a mod's pack, so nothing in them is trusted. The format, as read on a developer's PC from
//! every AINB of the game (docs/dev/reference/behaviour-trees.md):
//!
//! - the header, 0x74 bytes: `"AIB "`, u32 0x408, the file's name (a string), the counts of commands, nodes, queries,
//!   attachments and outputs, then the sections' offsets: +0x20 the blackboard, +0x24 the string pool (which runs to
//!   the end of the file), +0x2C the immediate parameters, +0x34 the inputs and outputs, and +0x60 the category's name;
//! - the commands (0x18 bytes each, at 0x74): name, GUID, root node (u16 at +0x14);
//! - the nodes (0x3C bytes each, after them): u16 type (0 a class of the game's code, named; others the built-ins), u16
//!   index, u16 attachments, u8 flags, a byte, the name, its murmur3, a word, the body's offset (+0x14), ..., a GUID;
//! - a node's body (0xA4 bytes and its connection entries' offsets): 6 (first, count) pairs of immediate parameters by type
//!   (int, bool, float, string, vec3, user-defined), 12 pairs of inputs and outputs (the inputs then the outputs of
//!   each type in turn, from +0x30), 10 (u8 count, u8 first) connection groups by connection type (at +0x90; type 2: its children),
//!   then the connection entries' offsets (from +0xA4), each entry a u32 node and a u32 name (or index) and more words;
//! - an immediate parameter: name, flags, value (12 bytes; a vec3 20); an input: name, s16 source node, s16 source
//!   output, flags, value (16 bytes; a vec3 24; a user-defined one 20). Flags 0x80000000 | i: bound to blackboard
//!   entry i; 0xC2000000 | i: an expression's result;
//! - the blackboard: 7 slots (string, int, -, float, bool, vec3, pointer) of (u16 count, u16 first, u16 value offset,
//!   u16), then 8 bytes an entry (u32 name and bits, notes), then the defaults (4 bytes each, a vec3 12);
//! - the strings: NUL-terminated, each once; a new one goes at the end, where nothing after it moves.
//!
//! A change keeps the file's layout: a value is written where it is, a new string appended to the pool, so a file read
//! and written with no change is the same bytes. New nodes (a tree's `"add"`) go through the whole-file model instead
//! ([`model`], [`add`]): appended after the tree's own so no index moves, each checked against the player's game's
//! schema; the changes are then made in place over that file, and may name the new nodes by their ids.

pub mod add;
pub mod model;
pub mod title;

use strict_json::JsonError;

use crate::bin::{cstr_at, lossy, u16_at, u32_at};
use crate::json::{self, Json};

/// The one version read.
pub const VERSION: u32 = 0x408;
/// The largest file read, in bytes.
pub const MAX: usize = 16 << 20;
/// Bytes of new strings one file may gain from its changes, at most.
pub const GROW: usize = 1 << 20;

const HEADER: usize = 0x74;
/// The JSON view's text, at most (a crafted file's tables can name one long string many times).
const JSON_MAX: usize = 64 << 20;
/// Entries a walk of the file's tables (the JSON view, the bones) looks at, at most: each node's counts are up to
/// 65535 a table, so a crafted file could ask for billions.
const VISITS_MAX: usize = 1 << 22;
/// Bones named, at most.
const BONES_MAX: usize = 4096;
const COMMAND: usize = 0x18;
const NODE: usize = 0x3C;
const BODY: usize = 0xA4;
const TYPES: usize = 6;
const CONNECTION_TYPES: usize = 10;
const SLOTS: usize = 7;

/// The immediate parameters' and inputs' types, by their place.
const PTYPE: [&str; TYPES] = ["int", "bool", "float", "string", "vec3", "userdefined"];
const IMM_SIZE: [usize; TYPES] = [12, 12, 12, 12, 20, 12];
const IN_SIZE: [usize; TYPES] = [16, 16, 16, 16, 24, 20];
const OUT_SIZE: [usize; TYPES] = [4, 4, 4, 4, 4, 8];
/// The blackboard's slots: their names, the bytes of a default, and the parameter type a default is written as.
const SLOT_NAME: [&str; SLOTS] = ["string", "int", "", "float", "bool", "vec3", "userdefined"];
const SLOT_SIZE: [usize; SLOTS] = [4, 4, 4, 4, 4, 12, 0];
const SLOT_TYPE: [Option<usize>; SLOTS] = [Some(3), Some(0), None, Some(2), Some(1), Some(4), None];

/// The parameter type of a user-defined value (a pointer), whose value is not data.
const USER_DEFINED: usize = 5;

/// Why a tree could not be read, changed or made. Each message is the C's.
#[derive(Debug, thiserror::Error)]
pub enum AinbError {
    /// Shorter than a header, or not `"AIB "`.
    #[error("not an AINB file")]
    NotAinb,
    /// Larger than [`MAX`].
    #[error("too large, or out of memory")]
    TooLarge,
    /// A version other than 0x408.
    #[error("a version this does not read (0x408 only)")]
    Version,
    /// The commands or nodes past the file's end (or more than 4096 commands, 65535 nodes).
    #[error("its commands or nodes run past its end")]
    PastEnd,
    /// The string pool's offset past the end, or the file not ending with a NUL.
    #[error("its string pool is not at its end")]
    PoolNotAtEnd,
    /// A node whose index field is not its place.
    #[error("a node's index is not its place")]
    NodeIndex,
    /// A node's body outside the file.
    #[error("a node's body is outside the file")]
    NodeBody,
    /// A node's name not a string of the pool.
    #[error("a node's name is not a string of the pool")]
    NodeName,
    /// The file's own name not a string of the pool.
    #[error("its name is not a string of the pool")]
    FileName,
    /// A change whose `"op"` is none of the five.
    #[error("a change's \"op\" is param, input, blackboard, connection or root")]
    BadOp,
    /// A change names a node the tree does not have, or names it wrongly (the message says which).
    #[error("{0}")]
    Node(String),
    /// A change names a command the tree does not have.
    #[error("{0}")]
    Command(String),
    /// A change names a parameter, input or blackboard entry the node or tree does not have, or none.
    #[error("{0}")]
    Name(String),
    /// A value that is not of the parameter's type, or missing.
    #[error("{0}")]
    Value(String),
    /// A parameter whose value is not what the tree uses: bound to the blackboard or an expression, fed by another
    /// node, or a user-defined value (a pointer).
    #[error("{0}")]
    NotData(String),
    /// A connection change that cannot be made (out of the node's children, to itself, outside the file).
    #[error("{0}")]
    Connection(String),
    /// The file would gain more than [`GROW`] bytes of new strings.
    #[error("{what}: the file would grow too much")]
    Grow {
        /// What was being written.
        what: String,
    },
    /// A content stage's tree: its spec is not JSON.
    #[error("its changes are not JSON: {0}")]
    SpecNotJson(JsonError),
    /// A content stage's tree: its spec has no `"from"` or `"name"`, or a `"patch"` or `"add"` that is no list.
    #[error("not a tree's changes")]
    NotTreeChanges,
    /// A content stage's tree: the pack does not hold its `"from"` member exactly once.
    #[error("the pack has no {0} to copy")]
    NoMember(String),
    /// A content stage's tree: one of its changes failed.
    #[error("patch[{index}]: {error}")]
    Patch {
        /// The change's place in `"patch"`.
        index: usize,
        /// Why.
        error: Box<AinbError>,
    },
    /// A content stage's tree: its new nodes could not be added or checked.
    #[error(transparent)]
    Add(#[from] add::AddError),
}

impl AinbError {
    /// A stable code for the kind of error, which never changes meaning (a new nodes' error has its own).
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            AinbError::NotAinb => "ainb.not_ainb",
            AinbError::TooLarge => "ainb.too_large",
            AinbError::Version => "ainb.version",
            AinbError::PastEnd => "ainb.past_end",
            AinbError::PoolNotAtEnd => "ainb.pool_not_at_end",
            AinbError::NodeIndex => "ainb.node_index",
            AinbError::NodeBody => "ainb.node_body",
            AinbError::NodeName => "ainb.node_name",
            AinbError::FileName => "ainb.file_name",
            AinbError::BadOp => "ainb.bad_op",
            AinbError::Node(_) => "ainb.node",
            AinbError::Command(_) => "ainb.command",
            AinbError::Name(_) => "ainb.name",
            AinbError::Value(_) => "ainb.value",
            AinbError::NotData(_) => "ainb.not_data",
            AinbError::Connection(_) => "ainb.connection",
            AinbError::Grow { .. } => "ainb.grow",
            AinbError::SpecNotJson(_) => "ainb.spec_not_json",
            AinbError::NotTreeChanges => "ainb.not_tree_changes",
            AinbError::NoMember(_) => "ainb.no_member",
            AinbError::Patch { .. } => "ainb.patch",
            AinbError::Add(e) => e.code(),
        }
    }
}

/// A behaviour tree read, to show and change in place.
#[derive(Debug, Clone)]
pub struct Ainb {
    /// The file, as it is now (its changes made).
    b: Vec<u8>,
    pool: usize,
    nodes_at: usize,
    ncmd: u32,
    nnodes: u32,
    /// Bytes of new strings appended so far.
    grown: usize,
    /// Each command's root as read: what `{"command": n}` names, whatever a change does to it.
    roots: Vec<u16>,
    /// The nodes a change named (a tree that gained nodes checks the others are as they were).
    touched: Vec<bool>,
    /// Whether a change wrote a blackboard default.
    bb_changed: bool,
    /// A tree that gained nodes: their ids, which name nodes `id_base + k`.
    ids: Vec<String>,
    id_base: u32,
}

/// The first `max` bytes of `s`, cut back to a character's start (the C's `%.80s`).
fn cut(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

impl Ainb {
    /// A tree read from its bytes (copied: the file is the tree's).
    pub fn read(data: &[u8]) -> Result<Ainb, AinbError> {
        if data.len() < HEADER || !data.starts_with(b"AIB ") {
            return Err(AinbError::NotAinb);
        }
        if data.len() > MAX {
            return Err(AinbError::TooLarge);
        }
        let mut a = Ainb {
            b: data.to_vec(),
            pool: 0,
            nodes_at: 0,
            ncmd: 0,
            nnodes: 0,
            grown: 0,
            roots: Vec::new(),
            touched: Vec::new(),
            bb_changed: false,
            ids: Vec::new(),
            id_base: 0,
        };
        if a.u32(4) != VERSION {
            return Err(AinbError::Version);
        }
        a.ncmd = a.u32(0x0C);
        a.nnodes = a.u32(0x10);
        a.pool = a.u32(0x24) as usize;
        if a.ncmd > 4096 || a.nnodes > 65535 {
            return Err(AinbError::PastEnd);
        }
        a.nodes_at = HEADER + COMMAND * a.ncmd as usize;
        if !a.fits(a.nodes_at, NODE * a.nnodes as usize) {
            return Err(AinbError::PastEnd);
        }
        if a.pool >= a.b.len() || a.b.last() != Some(&0) {
            return Err(AinbError::PoolNotAtEnd);
        }
        for i in 0..a.nnodes {
            let nd = a.node_at(i);
            if u32::from(a.u16(nd + 2)) != i {
                return Err(AinbError::NodeIndex);
            }
            if a.body_of(i).is_none() {
                return Err(AinbError::NodeBody);
            }
            if a.str_at(a.u32(nd + 8)).is_none() {
                return Err(AinbError::NodeName);
            }
        }
        if a.str_at(a.u32(8)).is_none() {
            return Err(AinbError::FileName);
        }
        a.roots = (0..a.ncmd as usize).map(|c| a.u16(HEADER + COMMAND * c + 0x14)).collect();
        a.touched = vec![false; a.nnodes as usize];
        Ok(a)
    }

    /// How many nodes.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nnodes as usize
    }

    /// Node `i`'s name ("" for a built-in), `None` past the last or for a name that is not UTF-8.
    #[must_use]
    pub fn node_name(&self, i: usize) -> Option<&str> {
        std::str::from_utf8(self.node_name_bytes(i)?).ok()
    }

    /// Node `i`'s name as the file has it, `None` past the last.
    #[must_use]
    pub fn node_name_bytes(&self, i: usize) -> Option<&[u8]> {
        let i = u32::try_from(i).ok().filter(|&i| i < self.nnodes)?;
        self.str_at(self.u32(self.node_at(i) + 8))
    }

    /// Node `i`'s type (0 a class of the game's code; others the built-ins), `None` past the last.
    #[must_use]
    pub fn node_type(&self, i: usize) -> Option<u16> {
        let i = u32::try_from(i).ok().filter(|&i| i < self.nnodes)?;
        Some(self.u16(self.node_at(i)))
    }

    /// The file as it is now, its changes made.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.b
    }

    /// The file as it is now, given up.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.b
    }

    // ---- reads that give 0 past the end, as the C's did (a section's offsets are checked where they are used)

    fn fits(&self, o: usize, len: usize) -> bool {
        o <= self.b.len() && len <= self.b.len() - o
    }
    fn u32(&self, o: usize) -> u32 {
        u32_at(&self.b, o).unwrap_or(0)
    }
    fn u16(&self, o: usize) -> u16 {
        u16_at(&self.b, o).unwrap_or(0)
    }
    fn byte(&self, o: usize) -> u8 {
        self.b.get(o).copied().unwrap_or(0)
    }
    fn f32(&self, o: usize) -> f32 {
        f32::from_bits(self.u32(o))
    }
    fn put32(&mut self, o: usize, v: u32) {
        if self.fits(o, 4) {
            crate::bin::put_u32(&mut self.b, o, v);
        }
    }

    /// The string at pool offset `off`, `None` when it is not one.
    fn str_at(&self, off: u32) -> Option<&[u8]> {
        let at = self.pool + off as usize;
        if at >= self.b.len() {
            return None;
        }
        cstr_at(&self.b, at)
    }
    /// The string at `off` as text for the JSON view ("" when it is not one; a byte that is not UTF-8 as U+FFFD).
    fn text_at(&self, off: u32) -> String {
        self.str_at(off).map(lossy).unwrap_or_default()
    }

    fn node_at(&self, i: u32) -> usize {
        self.nodes_at + NODE * i as usize
    }
    fn body_of(&self, i: u32) -> Option<usize> {
        let b = self.u32(self.node_at(i) + 0x14) as usize;
        self.fits(b, BODY).then_some(b)
    }
    fn command_at(c: usize) -> usize {
        HEADER + COMMAND * c
    }

    /// Node `i`'s (first, count) of the body's pair at `at` (a count over 65535 is taken as none).
    fn pair(&self, i: u32, at: usize) -> (usize, usize) {
        let Some(b) = self.body_of(i) else { return (0, 0) };
        let (first, count) = (self.u32(b + at), self.u32(b + at + 4));
        (first as usize, if count > 65535 { 0 } else { count as usize })
    }
    /// The `k`-th immediate parameter of type `t`, `None` outside the file.
    fn imm_entry(&self, t: usize, k: usize) -> Option<usize> {
        let table = u32_at(&self.b, self.u32(0x2C) as usize + 4 * t)? as usize;
        let at = table + IMM_SIZE[t] * k;
        (at != 0 && self.fits(at, IMM_SIZE[t])).then_some(at)
    }
    /// The `k`-th entry of io array `j` (2t: the inputs of type t, 2t + 1 its outputs), `None` outside the file.
    fn io_entry(&self, j: usize, k: usize) -> Option<usize> {
        let size = if j & 1 == 1 { OUT_SIZE[j / 2] } else { IN_SIZE[j / 2] };
        let table = u32_at(&self.b, self.u32(0x34) as usize + 4 * j)? as usize;
        let at = table + size * k;
        (at != 0 && self.fits(at, size)).then_some(at)
    }
    /// The blackboard: its offset, and how many entries all its slots hold.
    fn blackboard(&self) -> (usize, usize) {
        let g = self.u32(0x20) as usize;
        let total = (0..SLOTS).map(|s| usize::from(self.u16(g + 8 * s))).sum();
        (g, total)
    }

    /// A string found in the pool, or appended to its end (the pool is the file's last section, so nothing moves):
    /// its offset, `None` when the file has gained [`GROW`] bytes already.
    fn string_of(&mut self, s: &[u8]) -> Option<u32> {
        let mut at = self.pool;
        while at < self.b.len() {
            let len = self.b[at..].iter().position(|&c| c == 0).unwrap_or(self.b.len() - at);
            if &self.b[at..at + len] == s {
                return Some((at - self.pool) as u32);
            }
            at += len + 1;
        }
        if self.grown + s.len() + 1 > GROW {
            return None;
        }
        let at = self.b.len();
        self.b.extend_from_slice(s);
        self.b.push(0);
        self.grown += s.len() + 1;
        Some((at - self.pool) as u32)
    }

    /// The file's own name (header +0x08) set to `name`, a new string: a copied tree is told from its source.
    pub fn rename(&mut self, name: &str) -> Result<(), AinbError> {
        let s = self.string_of(name.as_bytes()).ok_or_else(|| AinbError::Grow { what: "its name".to_owned() })?;
        self.put32(8, s);
        Ok(())
    }

    // ---- the JSON view

    /// The file as JSON: `{"version", "name", "category", "commands": [{"name", "root"}], "nodes": [{"index",
    /// "type", "name", "flags", "params": [{"type", "name", "flags", "value"}], "inputs": [{"type", "name", "from",
    /// "output", "flags", "value"}], "outputs": [{"type", "name"}], "links": [{"type", "to", "name"}]}],
    /// "blackboard": [{"type", "name", "value"}]}`: what a mod's tree changes name. Laid out as the C wrote it
    /// (its spaces and line breaks), floats to 9 significant digits, NaN and the infinities `null`. `None` when it
    /// would pass [`JSON_MAX`] bytes or [`VISITS_MAX`] entries (a crafted file's).
    #[must_use]
    pub fn to_json(&self) -> Option<String> {
        let mut o = String::new();
        let mut visits = 0usize;
        o.push_str(&format!("{{\"version\": {}, \"name\": ", self.u32(4)));
        put_str(&mut o, &self.text_at(self.u32(8)));
        o.push_str(", \"category\": ");
        put_str(&mut o, &self.text_at(self.u32(0x60)));
        o.push_str(", \"commands\": [");
        for c in 0..self.ncmd as usize {
            if !walk_on(&mut visits, &o) {
                return None;
            }
            let at = Self::command_at(c);
            o.push_str(if c > 0 { ", {\"name\": " } else { "{\"name\": " });
            put_str(&mut o, &self.text_at(self.u32(at)));
            o.push_str(&format!(", \"root\": {}}}", self.u16(at + 0x14)));
        }
        o.push_str("],\n \"nodes\": [");
        for i in 0..self.nnodes {
            if !self.node_json(&mut o, i, &mut visits) {
                return None;
            }
        }
        o.push_str("],\n \"blackboard\": [");
        let (g, total) = self.blackboard();
        let mut any = false;
        for s in 0..SLOTS {
            let (count, first, voff) = (
                usize::from(self.u16(g + 8 * s)),
                usize::from(self.u16(g + 8 * s + 2)),
                usize::from(self.u16(g + 8 * s + 4)),
            );
            for k in 0..count {
                if !walk_on(&mut visits, &o) {
                    return None;
                }
                o.push_str(if any { ",\n  {\"type\": \"" } else { "\n  {\"type\": \"" });
                any = true;
                o.push_str(SLOT_NAME[s]);
                o.push_str("\", \"name\": ");
                put_str(&mut o, &self.text_at(self.u32(g + 0x38 + 8 * (first + k)) & 0x3F_FFFF));
                if SLOT_SIZE[s] != 0 {
                    o.push_str(", \"value\": ");
                    self.put_value(&mut o, SLOT_TYPE[s], g + 0x38 + 8 * total + voff + SLOT_SIZE[s] * k);
                }
                o.push('}');
            }
        }
        o.push_str("]}\n");
        Some(o)
    }

    /// Node `i` as JSON into `o`: `false` when the walk passed its bounds ([`walk_on`]).
    fn node_json(&self, o: &mut String, i: u32, visits: &mut usize) -> bool {
        let nd = self.node_at(i);
        o.push_str(&format!(
            "{}\n  {{\"index\": {i}, \"type\": {}, \"name\": ",
            if i > 0 { "," } else { "" },
            self.u16(nd)
        ));
        put_str(o, &self.text_at(self.u32(nd + 8)));
        o.push_str(&format!(", \"flags\": {}, \"params\": [", self.byte(nd + 6)));
        let mut any = false;
        for (t, ptype) in PTYPE.iter().enumerate() {
            let (first, count) = self.pair(i, 8 * t);
            for k in 0..count {
                if !walk_on(visits, o) {
                    return false;
                }
                let Some(e) = self.imm_entry(t, first + k) else { continue };
                o.push_str(if any { ", " } else { "" });
                any = true;
                o.push_str(&format!("{{\"type\": \"{}\", \"name\": ", ptype));
                put_str(o, &self.text_at(self.u32(e)));
                if t == USER_DEFINED {
                    o.push_str(", \"class\": ");
                    put_str(o, &self.text_at(self.u32(e + 4)));
                    o.push_str(&format!(", \"flags\": {}}}", self.u32(e + 8)));
                } else {
                    o.push_str(&format!(", \"flags\": {}, \"value\": ", self.u32(e + 4)));
                    self.put_value(o, Some(t), e + 8);
                    o.push('}');
                }
            }
        }
        o.push_str("], \"inputs\": [");
        any = false;
        for (t, ptype) in PTYPE.iter().enumerate() {
            let (first, count) = self.pair(i, 0x30 + 16 * t);
            for k in 0..count {
                if !walk_on(visits, o) {
                    return false;
                }
                let Some(e) = self.io_entry(2 * t, first + k) else { continue };
                let src = if t == USER_DEFINED { e + 8 } else { e + 4 };
                o.push_str(if any { ", " } else { "" });
                any = true;
                o.push_str(&format!("{{\"type\": \"{}\", \"name\": ", ptype));
                put_str(o, &self.text_at(self.u32(e)));
                o.push_str(&format!(
                    ", \"from\": {}, \"output\": {}, \"flags\": {}",
                    self.u16(src) as i16,
                    self.u16(src + 2) as i16,
                    self.u32(src + 4)
                ));
                if t != USER_DEFINED {
                    o.push_str(", \"value\": ");
                    self.put_value(o, Some(t), e + 12);
                }
                o.push('}');
            }
        }
        o.push_str("], \"outputs\": [");
        any = false;
        for (t, ptype) in PTYPE.iter().enumerate() {
            let (first, count) = self.pair(i, 0x30 + 16 * t + 8);
            for k in 0..count {
                if !walk_on(visits, o) {
                    return false;
                }
                let Some(e) = self.io_entry(2 * t + 1, first + k) else { continue };
                o.push_str(if any { ", " } else { "" });
                any = true;
                o.push_str(&format!("{{\"type\": \"{}\", \"name\": ", ptype));
                put_str(o, &self.text_at(self.u32(e) & 0x7FFF_FFFF));
                o.push('}');
            }
        }
        o.push_str("], \"links\": [");
        any = false;
        if let Some(body) = self.body_of(i) {
            for lt in 0..CONNECTION_TYPES {
                let (count, first) =
                    (usize::from(self.byte(body + 0x90 + 2 * lt)), usize::from(self.byte(body + 0x91 + 2 * lt)));
                for k in 0..count {
                    if !walk_on(visits, o) {
                        return false;
                    }
                    let Some(e) = self.connection_entry(body, first + k) else { continue };
                    o.push_str(if any { ", " } else { "" });
                    any = true;
                    o.push_str(&format!("{{\"type\": {lt}, \"to\": {}", self.u32(e)));
                    if lt != 3 {
                        o.push_str(", \"name\": ");
                        put_str(o, &self.text_at(self.u32(e + 4)));
                    }
                    o.push('}');
                }
            }
        }
        o.push_str("]}");
        true
    }

    /// The offset of the body's `k`-th connection entry, `None` when its offset or the entry is outside the file.
    fn connection_entry(&self, body: usize, k: usize) -> Option<usize> {
        let e = u32_at(&self.b, body + BODY + 4 * k)? as usize;
        self.fits(e, 8).then_some(e)
    }

    /// A value of parameter type `t` at `at` as JSON (`None`, or a user-defined value: `null`).
    fn put_value(&self, o: &mut String, t: Option<usize>, at: usize) {
        match t {
            Some(0) => o.push_str(&(self.u32(at) as i32).to_string()),
            Some(1) => o.push_str(if self.u32(at) != 0 { "true" } else { "false" }),
            Some(2) => put_float(o, self.f32(at)),
            Some(3) => put_str(o, &self.text_at(self.u32(at))),
            Some(4) => {
                o.push('[');
                for i in 0..3 {
                    if i > 0 {
                        o.push_str(", ");
                    }
                    put_float(o, self.f32(at + 4 * i));
                }
                o.push(']');
            }
            _ => o.push_str("null"),
        }
    }

    // ---- what the tree names

    /// The bones the tree names (what its attach and bind nodes, its bone queries and trackers take): each string
    /// parameter or input whose name holds "Bone" (BoneName, AttachBoneName, BindBoneName, TrackBoneName) and that has
    /// a value of its own (not bound to the blackboard or an expression; an input no node feeds), not empty, without
    /// '/' or '.', shorter than 128 bytes. A bone more than once as it is. A bone a blackboard entry or another node
    /// gives is not known here.
    #[must_use]
    pub fn bones(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut visits = 0usize;
        for i in 0..self.nnodes {
            for input in [false, true] {
                let (first, count) = self.pair(i, if input { 0x30 + 16 * 3 } else { 8 * 3 });
                for k in 0..count {
                    // (a crafted file's counts: at most VISITS_MAX entries looked at, BONES_MAX bones named)
                    visits += 1;
                    if visits > VISITS_MAX || out.len() >= BONES_MAX {
                        return out;
                    }
                    let e = if input { self.io_entry(2 * 3, first + k) } else { self.imm_entry(3, first + k) };
                    let Some(e) = e else { continue };
                    let Some(name) = self.str_at(self.u32(e)) else { continue };
                    if !name.windows(4).any(|w| w == b"Bone") {
                        continue;
                    }
                    if self.u32(if input { e + 8 } else { e + 4 }) & 0x8000_0000 != 0 {
                        continue; // (bound: the blackboard's or an expression's)
                    }
                    if input && self.u16(e + 4) as i16 != -1 {
                        continue; // (fed by another node)
                    }
                    let Some(v) = self.str_at(self.u32(if input { e + 12 } else { e + 8 })) else { continue };
                    if v.is_empty() || v.contains(&b'/') || v.contains(&b'.') || v.len() >= 128 {
                        continue;
                    }
                    out.push(lossy(v));
                }
            }
        }
        out
    }

    // ---- changes

    /// One change (`content.tree`'s patch), its op as a JSON object:
    ///
    /// - `{"op": "param", "node": <node>, "name": <parameter>, "value": <number, bool, string or [x, y, z]>}`;
    /// - `{"op": "input", ...the same...}`: an input's own value, used while it is not connected;
    /// - `{"op": "blackboard", "name": <entry>, "value": ...}`: its default;
    /// - `{"op": "connection", "node": <node>, "connection": <which of its children, 0...>, "to": <node>}`;
    /// - `{"op": "root", "command": <index or name>, "to": <node>}`: the node a command starts at.
    ///
    /// A node is its index, its name (one node of that name), a new node's id (a tree that gained nodes) or
    /// `{"command": n}` (the node command n starts at in the file read). A value takes the parameter's type (an int a
    /// whole number, a bool true or false, a vec3 [x, y, z]); a parameter bound to the blackboard or an expression,
    /// an input fed by another node and a user-defined value are refused (its source, not its value, is what the tree
    /// uses).
    pub fn change(&mut self, op: &Json) -> Result<(), AinbError> {
        match op.get("op").and_then(Json::as_str) {
            Some("param") => self.change_param(op, false),
            Some("input") => self.change_param(op, true),
            Some("blackboard") => self.change_blackboard(op),
            Some("connection") => self.change_connection(op),
            Some("root") => self.change_root(op),
            _ => Err(AinbError::BadOp),
        }
    }

    /// A command by its index or its name.
    fn command_ref(&self, v: Option<&Json>) -> Option<usize> {
        match v? {
            Json::Number(n) => whole_below(*n, self.ncmd),
            Json::String(s) => (0..self.ncmd as usize)
                .find(|&c| self.str_at(self.u32(Self::command_at(c))).is_some_and(|nm| nm == s.as_bytes())),
            _ => None,
        }
    }

    /// A node by its index or its name (one node of that name), a new node's id, or `{"command": n}`.
    fn node_ref(&self, v: Option<&Json>, what: &str) -> Result<u32, AinbError> {
        match v {
            Some(Json::Number(n)) => whole_below(*n, self.nnodes).map(|i| i as u32).ok_or_else(|| {
                AinbError::Node(format!("{what}: the tree has no node {n:.0} (it has {})", self.nnodes))
            }),
            Some(o @ Json::Object(_)) => {
                let one = o.as_object().is_some_and(|m| m.len() == 1);
                let Some(c) = self.command_ref(o.get("command")).filter(|_| one) else {
                    return Err(AinbError::Command(format!(
                        "{what}: {{\"command\": ...}} names one of the tree's {} commands, by its index or name",
                        self.ncmd
                    )));
                };
                let root = self.roots[c];
                if u32::from(root) >= self.nnodes {
                    return Err(AinbError::Command(format!("{what}: command {c} starts at no node")));
                }
                Ok(u32::from(root))
            }
            Some(Json::String(s)) if !s.is_empty() => {
                if let Some(k) = self.ids.iter().position(|id| id == s) {
                    return Ok(self.id_base + k as u32);
                }
                let mut at = None;
                for i in 0..self.nnodes {
                    if self.node_name_bytes(i as usize) != Some(s.as_bytes()) {
                        continue;
                    }
                    if at.is_some() {
                        return Err(AinbError::Node(format!(
                            "{what}: the tree has several nodes {s}: name one by its index"
                        )));
                    }
                    at = Some(i);
                }
                at.ok_or_else(|| AinbError::Node(format!("{what}: the tree has no node {}", cut(s, 80))))
            }
            _ => Err(AinbError::Node(format!("{what}: a node is its index or its name"))),
        }
    }

    fn change_param(&mut self, o: &Json, input: bool) -> Result<(), AinbError> {
        let what = if input { "input" } else { "param" };
        let i = self.node_ref(o.get("node"), what)?;
        let Some(name) = o.get("name").and_then(Json::as_str) else {
            return Err(AinbError::Name(format!("{what}: \"name\" is the parameter's name")));
        };
        for t in 0..TYPES {
            let (first, count) = self.pair(i, if input { 0x30 + 16 * t } else { 8 * t });
            for k in 0..count {
                let e = if input { self.io_entry(2 * t, first + k) } else { self.imm_entry(t, first + k) };
                let Some(e) = e else { continue };
                if self.str_at(self.u32(e)) != Some(name.as_bytes()) {
                    continue;
                }
                let w = format!("node {i}'s {what} {name}");
                if t == USER_DEFINED {
                    return Err(AinbError::NotData(format!(
                        "{w} is a user-defined value (a pointer): its value is not data"
                    )));
                }
                let flags = self.u32(if input { e + 8 } else { e + 4 });
                if flags & 0x8000_0000 != 0 {
                    let source = if flags >> 24 == 0xC2 { "an expression's result" } else { "bound to the blackboard" };
                    return Err(AinbError::NotData(format!("{w} is {source}: change its source, not its value")));
                }
                let from = self.u16(e + 4) as i16;
                if input && from != -1 {
                    return Err(AinbError::NotData(format!(
                        "{w} is fed by another node ({from}): its value is not used"
                    )));
                }
                self.touched[i as usize] = true;
                return self.write_value(t, if input { e + 12 } else { e + 8 }, o.get("value"), &w);
            }
        }
        Err(AinbError::Name(format!(
            "{what}: node {i} has no {} {}",
            if input { "input" } else { "parameter" },
            cut(name, 80)
        )))
    }

    fn change_blackboard(&mut self, o: &Json) -> Result<(), AinbError> {
        let Some(name) = o.get("name").and_then(Json::as_str) else {
            return Err(AinbError::Name("blackboard: \"name\" is the entry's name".to_owned()));
        };
        let (g, total) = self.blackboard();
        for s in 0..SLOTS {
            let (count, first, voff) = (
                usize::from(self.u16(g + 8 * s)),
                usize::from(self.u16(g + 8 * s + 2)),
                usize::from(self.u16(g + 8 * s + 4)),
            );
            for k in 0..count {
                if self.str_at(self.u32(g + 0x38 + 8 * (first + k)) & 0x3F_FFFF) != Some(name.as_bytes()) {
                    continue;
                }
                let w = format!("the blackboard's {name}");
                let Some(t) = SLOT_TYPE[s] else {
                    return Err(AinbError::NotData(format!("{w} has no default (a pointer)")));
                };
                let at = g + 0x38 + 8 * total + voff + SLOT_SIZE[s] * k;
                if !self.fits(at, SLOT_SIZE[s]) || at >= self.pool {
                    return Err(AinbError::Value(format!("{w}'s default is outside the file")));
                }
                self.bb_changed = true;
                return self.write_value(t, at, o.get("value"), &w);
            }
        }
        Err(AinbError::Name(format!("blackboard: the tree has no entry {}", cut(name, 80))))
    }

    fn change_connection(&mut self, o: &Json) -> Result<(), AinbError> {
        let i = self.node_ref(o.get("node"), "connection")?;
        let to = self.node_ref(o.get("to"), "connection's \"to\"")?;
        if to == i {
            return Err(AinbError::Connection(format!("connection: node {i} would lead to itself")));
        }
        // (connection type 2: its children)
        let body = self.body_of(i);
        let (count, first) =
            body.map_or((0, 0), |b| (usize::from(self.byte(b + 0x94)), usize::from(self.byte(b + 0x95))));
        let Some(l) = o.get("connection").and_then(Json::as_f64).and_then(|n| whole_below(n, count as u32)) else {
            return Err(AinbError::Connection(format!(
                "connection: node {i} has {count} children: \"connection\" is 0 to {}",
                count as i64 - 1
            )));
        };
        let e = body.and_then(|b| self.connection_entry(b, first + l)).filter(|&e| e < self.pool);
        let Some(e) = e else {
            return Err(AinbError::Connection(format!("connection: node {i}'s connection is outside the file")));
        };
        self.put32(e, to);
        self.touched[i as usize] = true;
        Ok(())
    }

    fn change_root(&mut self, o: &Json) -> Result<(), AinbError> {
        let Some(c) = self.command_ref(o.get("command")) else {
            return Err(AinbError::Command(format!(
                "root: \"command\" is one of the tree's {} commands, by its index or name",
                self.ncmd
            )));
        };
        let to = self.node_ref(o.get("to"), "root's \"to\"")?;
        let at = Self::command_at(c) + 0x14;
        self.b[at..at + 2].copy_from_slice(&(to as u16).to_le_bytes());
        Ok(())
    }

    /// `v` written at `o` as parameter type `t`.
    fn write_value(&mut self, t: usize, o: usize, v: Option<&Json>, what: &str) -> Result<(), AinbError> {
        let Some(v) = v else {
            return Err(AinbError::Value(format!("{what} has no \"value\"")));
        };
        match t {
            0 => {
                let n = v.as_f64().filter(|&n| n == f64::from(n as i32));
                let Some(n) = n else {
                    return Err(AinbError::Value(format!("{what} is an int: a whole number of 32 bits")));
                };
                self.put32(o, n as i32 as u32);
            }
            1 => {
                let Some(b) = v.as_bool() else {
                    return Err(AinbError::Value(format!("{what} is a bool: true or false")));
                };
                self.put32(o, u32::from(b));
            }
            2 => {
                let Some(n) = v.as_f64().filter(|n| (-3.4e38..=3.4e38).contains(n)) else {
                    return Err(AinbError::Value(format!("{what} is a float: a number")));
                };
                self.put32(o, (n as f32).to_bits());
            }
            3 => {
                let Some(s) = v.as_str().filter(|s| s.len() <= 1023) else {
                    return Err(AinbError::Value(format!("{what} is a string (at most 1023 bytes)")));
                };
                let off = self.string_of(s.as_bytes()).ok_or_else(|| AinbError::Grow { what: what.to_owned() })?;
                self.put32(o, off);
            }
            4 => {
                let Some(xyz) = v.as_array().filter(|a| a.len() == 3) else {
                    return Err(AinbError::Value(format!("{what} is a vec3: [x, y, z]")));
                };
                // (all three checked before any is written: the C wrote the first ones before refusing a later one)
                let Some(xyz) = xyz.iter().map(Json::as_f64).collect::<Option<Vec<f64>>>() else {
                    return Err(AinbError::Value(format!("{what} is a vec3: [x, y, z] of numbers")));
                };
                for (k, n) in xyz.into_iter().enumerate() {
                    self.put32(o + 4 * k, (n as f32).to_bits());
                }
            }
            _ => {
                return Err(AinbError::NotData(format!(
                    "{what} is a user-defined value (a pointer): its value is not data"
                )));
            }
        }
        Ok(())
    }
}

/// `n` as an index below `count`: a whole number from 0, `None` else.
fn whole_below(n: f64, count: u32) -> Option<usize> {
    (n >= 0.0 && n < f64::from(count) && n == n.trunc()).then_some(n as usize)
}

/// A string as JSON, as the C wrote it: `"` and `\` escaped, a control character as `\u00XX`, the rest as it is.
/// One more entry of a walk of the tables: `false` once it is past [`VISITS_MAX`] entries or [`JSON_MAX`] bytes.
fn walk_on(visits: &mut usize, o: &str) -> bool {
    *visits += 1;
    *visits <= VISITS_MAX && o.len() <= JSON_MAX
}

fn put_str(o: &mut String, s: &str) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                o.push('\\');
                o.push(c);
            }
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
}

/// A float as JSON: 9 significant digits (the same float read back), NaN and the infinities `null`.
fn put_float(o: &mut String, f: f32) {
    if f.is_finite() {
        o.push_str(&format_g(f64::from(f), 9));
    } else {
        o.push_str("null");
    }
}

/// `x` as C's `printf("%.<precision>g")` writes it: scientific when its exponent is below -4 or at least the
/// precision, else fixed; trailing zeros (and a trailing '.') dropped; an exponent of at least two digits.
fn format_g(x: f64, precision: usize) -> String {
    let p = precision.max(1);
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".to_owned() } else { "0".to_owned() };
    }
    let sci = format!("{:.*e}", p - 1, x);
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let strip = |s: &str| -> String {
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s.to_owned() }
    };
    if exp < -4 || exp >= p as i32 {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", strip(mantissa), exp.unsigned_abs())
    } else {
        strip(&format!("{:.*}", (p as i32 - 1 - exp) as usize, x))
    }
}

/// A content stage's tree: `spec` (`{"tree": 1, "name", "from", "add": [...], "patch": [...]}`, the stage's
/// `trees/<name>.json`) applied to its `"from"` member of the pack (a decompressed SARC), named `"name"`. Its new
/// nodes first ([`add::add`], against `schema`: the player's game's, `modcache/ainb-schema.txt`; `None` when none was
/// made, which refuses an `"add"`), then its changes, which may name the new nodes by their ids, then, when it gained
/// nodes, [`add::check`]. The file, or why (`"add[1] (wait): ..."`, `"patch[0]: ..."`).
pub fn tree(pack: &[u8], spec: &[u8], schema: Option<&[u8]>) -> Result<Vec<u8>, AinbError> {
    let s = json::parse(spec).map_err(AinbError::SpecNotJson)?;
    let from = s.get("from").and_then(Json::as_str);
    let name = s.get("name").and_then(Json::as_str);
    let patch = s.get("patch");
    let add = s.get("add");
    let (Some(from), Some(name)) = (from, name) else {
        return Err(AinbError::NotTreeChanges);
    };
    if patch.is_some_and(|p| p.as_array().is_none()) || add.is_some_and(|a| a.as_array().is_none()) {
        return Err(AinbError::NotTreeChanges);
    }
    let src = match crate::sarc::find(pack, from.as_bytes()) {
        Ok(found) if found.len() == 1 => found[0],
        _ => return Err(AinbError::NoMember(from.to_owned())),
    };
    // (new nodes first, appended: no node of the tree moves)
    let adding = add.filter(|a| a.as_array().is_some_and(|v| !v.is_empty()));
    let grown = match adding {
        Some(list) => Some(add::add(src, list, schema.unwrap_or(&[]))?),
        None => None,
    };
    let mut a = Ainb::read(grown.as_deref().unwrap_or(src))?;
    let new_nodes = adding.and_then(Json::as_array).unwrap_or(&[]);
    if !new_nodes.is_empty() {
        a.ids = new_nodes.iter().map(|d| d.get("id").and_then(Json::as_str).unwrap_or("").to_owned()).collect();
        a.id_base = a.nnodes.saturating_sub(new_nodes.len() as u32);
    }
    a.rename(name)?;
    for (index, c) in patch.and_then(Json::as_array).unwrap_or(&[]).iter().enumerate() {
        a.change(c).map_err(|e| AinbError::Patch { index, error: Box::new(e) })?;
    }
    if !new_nodes.is_empty() {
        add::check(src, &a.b, new_nodes.len(), &a.touched, a.bb_changed)?;
    }
    Ok(a.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny tree, built by hand, laid out as the game's are:
    ///
    /// - command "Root", starting at node 0;
    /// - node 0 "Seq": an int parameter Count = 3, a string parameter BoneName = "Head", a float input Speed = 1.5
    ///   that no node feeds, and one child (connection type 2) to node 1;
    /// - node 1 "Leaf": a string input AttachBoneName = "Hand" fed by node 0;
    /// - the blackboard: an int Hp = 7 and a float Rate = 0.5.
    struct Builder {
        b: Vec<u8>,
        pool: Vec<u8>,
    }

    impl Builder {
        fn s(&mut self, text: &str) -> u32 {
            let mut at = 0;
            while at < self.pool.len() {
                let len = self.pool[at..].iter().position(|&c| c == 0).unwrap();
                if &self.pool[at..at + len] == text.as_bytes() {
                    return at as u32;
                }
                at += len + 1;
            }
            let at = self.pool.len();
            self.pool.extend_from_slice(text.as_bytes());
            self.pool.push(0);
            at as u32
        }
        fn w32(&mut self, at: usize, v: u32) {
            self.b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        fn w16(&mut self, at: usize, v: u16) {
            self.b[at..at + 2].copy_from_slice(&v.to_le_bytes());
        }
    }

    const CMD: usize = 0x74;
    const NODES: usize = 0x8C;
    const BB: usize = 0x104;
    const BODY0: usize = 0x154;
    const BODY1: usize = 0x1FC;
    const CONNECTION: usize = 0x2A0;
    const IMM: usize = 0x2A8;
    const IO: usize = 0x2D8;
    const POOL: usize = 0x328;

    fn sample() -> Vec<u8> {
        let mut t = Builder { b: vec![0; POOL], pool: Vec::new() };
        t.b[..4].copy_from_slice(b"AIB ");
        t.w32(4, VERSION);
        let file = t.s("Test");
        t.w32(8, file);
        t.w32(0x0C, 1);
        t.w32(0x10, 2);
        t.w32(0x20, BB as u32);
        t.w32(0x24, POOL as u32);
        t.w32(0x2C, IMM as u32);
        t.w32(0x34, IO as u32);
        let cat = t.s("AI");
        t.w32(0x60, cat);
        // the command
        let root = t.s("Root");
        t.w32(CMD, root);
        t.w16(CMD + 0x14, 0);
        // the nodes
        for (i, (name, body)) in [("Seq", BODY0), ("Leaf", BODY1)].into_iter().enumerate() {
            let nd = NODES + 0x3C * i;
            let n = t.s(name);
            t.w16(nd + 2, i as u16);
            t.w32(nd + 8, n);
            t.w32(nd + 0x14, body as u32);
        }
        // the blackboard: slot 1 (int) one entry from 0, values at 0; slot 3 (float) one entry from 1, values at 4
        t.w16(BB + 8, 1);
        t.w16(BB + 8 + 2, 0);
        t.w16(BB + 8 + 4, 0);
        t.w16(BB + 24, 1);
        t.w16(BB + 24 + 2, 1);
        t.w16(BB + 24 + 4, 4);
        let (hp, rate) = (t.s("Hp"), t.s("Rate"));
        t.w32(BB + 0x38, hp);
        t.w32(BB + 0x38 + 8, rate);
        t.w32(BB + 0x38 + 16, 7);
        t.w32(BB + 0x38 + 20, 0.5f32.to_bits());
        // node 0's body: imm int (0, 1), imm string (0, 1), float input (0, 1), one child connection
        t.w32(BODY0 + 4, 1);
        t.w32(BODY0 + 24 + 4, 1);
        t.w32(BODY0 + 0x30 + 32 + 4, 1);
        t.b[BODY0 + 0x94] = 1;
        t.b[BODY0 + 0x95] = 0;
        t.w32(BODY0 + BODY, CONNECTION as u32);
        let child = t.s("Child");
        t.w32(CONNECTION, 1);
        t.w32(CONNECTION + 4, child);
        // node 1's body: string input (0, 1)
        t.w32(BODY1 + 0x30 + 48 + 4, 1);
        // the immediate parameters: an int array at IMM + 24, a string array after it, the others empty after both
        let (imm_int, imm_str, imm_end) = (IMM + 24, IMM + 36, IMM + 48);
        for k in 0..TYPES {
            let at = match k {
                0 => imm_int,
                3 => imm_str,
                _ => imm_end,
            };
            t.w32(IMM + 4 * k, at as u32);
        }
        let (count, bone, head) = (t.s("Count"), t.s("BoneName"), t.s("Head"));
        t.w32(imm_int, count);
        t.w32(imm_int + 8, 3);
        t.w32(imm_str, bone);
        t.w32(imm_str + 8, head);
        // the inputs and outputs: a float input array at IO + 48, a string input array after it
        let (in_float, in_str, io_end) = (IO + 48, IO + 64, IO + 80);
        assert_eq!(io_end, POOL);
        for j in 0..12 {
            let at = match j {
                4 => in_float,
                6 => in_str,
                _ => io_end,
            };
            t.w32(IO + 4 * j, at as u32);
        }
        let (speed, attach, hand) = (t.s("Speed"), t.s("AttachBoneName"), t.s("Hand"));
        t.w32(in_float, speed);
        t.w16(in_float + 4, 0xFFFF);
        t.w16(in_float + 6, 0xFFFF);
        t.w32(in_float + 12, 1.5f32.to_bits());
        t.w32(in_str, attach);
        t.w16(in_str + 4, 0);
        t.w32(in_str + 12, hand);
        let mut out = t.b;
        out.extend_from_slice(&t.pool);
        out
    }

    fn op(text: &str) -> Json {
        json::parse(text.as_bytes()).unwrap()
    }

    #[test]
    fn reads_the_sample() {
        let a = Ainb::read(&sample()).unwrap();
        assert_eq!(a.node_count(), 2);
        assert_eq!(a.node_name(0), Some("Seq"));
        assert_eq!(a.node_name(1), Some("Leaf"));
        assert_eq!(a.node_name(2), None);
        assert_eq!(a.node_type(0), Some(0));
        assert_eq!(a.bytes(), sample().as_slice(), "read with no change: the same bytes");
    }

    #[test]
    fn refuses_what_is_not_a_tree() {
        assert!(matches!(Ainb::read(b"AIB "), Err(AinbError::NotAinb)));
        let mut v = sample();
        v[4] = 9;
        assert!(matches!(Ainb::read(&v), Err(AinbError::Version)));
        let mut v = sample();
        v.pop();
        v.push(b'x');
        assert!(matches!(Ainb::read(&v), Err(AinbError::PoolNotAtEnd)));
        let mut v = sample();
        v[NODES + 2] = 5;
        assert!(matches!(Ainb::read(&v), Err(AinbError::NodeIndex)));
        let mut v = sample();
        v[NODES + 0x14..NODES + 0x18].copy_from_slice(&0xFFFF_0000u32.to_le_bytes());
        assert!(matches!(Ainb::read(&v), Err(AinbError::NodeBody)));
    }

    #[test]
    fn shows_the_tree_as_json() {
        let j = Ainb::read(&sample()).unwrap().to_json().unwrap();
        assert!(
            j.starts_with(
                r#"{"version": 1032, "name": "Test", "category": "AI", "commands": [{"name": "Root", "root": 0}],"#
            ),
            "{j}"
        );
        assert!(j.contains(r#"{"type": "int", "name": "Count", "flags": 0, "value": 3}, {"type": "string", "name": "BoneName", "flags": 0, "value": "Head"}"#), "{j}");
        assert!(
            j.contains(
                r#""inputs": [{"type": "float", "name": "Speed", "from": -1, "output": -1, "flags": 0, "value": 1.5}]"#
            ),
            "{j}"
        );
        assert!(j.contains(r#""links": [{"type": 2, "to": 1, "name": "Child"}]"#), "{j}");
        assert!(j.contains("\n  {\"type\": \"int\", \"name\": \"Hp\", \"value\": 7},\n  {\"type\": \"float\", \"name\": \"Rate\", \"value\": 0.5}]}\n"), "{j}");
        assert!(json::parse(j.as_bytes()).is_ok(), "the view is JSON");
    }

    #[test]
    fn changes_a_parameter_by_name_and_index() {
        let mut a = Ainb::read(&sample()).unwrap();
        a.change(&op(r#"{"op": "param", "node": "Seq", "name": "Count", "value": 9}"#)).unwrap();
        assert!(a.to_json().unwrap().contains(r#""name": "Count", "flags": 0, "value": 9}"#));
        a.change(&op(r#"{"op": "param", "node": 0, "name": "BoneName", "value": "Spine"}"#)).unwrap();
        assert!(a.bytes().len() > sample().len(), "a new string is appended to the pool");
        assert_eq!(a.bones(), ["Spine"]);
        a.change(&op(r#"{"op": "input", "node": {"command": "Root"}, "name": "Speed", "value": 2.25}"#)).unwrap();
        assert!(a.to_json().unwrap().contains(r#""value": 2.25}"#));
    }

    #[test]
    fn refuses_changes_with_the_c_s_reasons() {
        let mut a = Ainb::read(&sample()).unwrap();
        let why = |a: &mut Ainb, t: &str| a.change(&op(t)).unwrap_err().to_string();
        assert_eq!(
            why(&mut a, r#"{"op": "param", "node": 0, "name": "Count", "value": 1.5}"#),
            "node 0's param Count is an int: a whole number of 32 bits"
        );
        assert_eq!(
            why(&mut a, r#"{"op": "param", "node": 7, "name": "Count", "value": 1}"#),
            "param: the tree has no node 7 (it has 2)"
        );
        assert_eq!(
            why(&mut a, r#"{"op": "param", "node": "Nope", "name": "Count", "value": 1}"#),
            "param: the tree has no node Nope"
        );
        assert_eq!(
            why(&mut a, r#"{"op": "param", "node": 0, "name": "Nope", "value": 1}"#),
            "param: node 0 has no parameter Nope"
        );
        assert_eq!(
            why(&mut a, r#"{"op": "input", "node": 1, "name": "AttachBoneName", "value": "x"}"#),
            "node 1's input AttachBoneName is fed by another node (0): its value is not used"
        );
        assert_eq!(
            why(&mut a, r#"{"op": "param", "node": 0, "name": "Count"}"#),
            "node 0's param Count has no \"value\""
        );
        assert_eq!(
            why(&mut a, r#"{"op": "connection", "node": 0, "connection": 0, "to": 0}"#),
            "connection: node 0 would lead to itself"
        );
        assert_eq!(
            why(&mut a, r#"{"op": "connection", "node": 1, "connection": 0, "to": 0}"#),
            "connection: node 1 has 0 children: \"connection\" is 0 to -1"
        );
        assert_eq!(
            why(&mut a, r#"{"op": "root", "command": 3, "to": 0}"#),
            "root: \"command\" is one of the tree's 1 commands, by its index or name"
        );
        assert_eq!(
            why(&mut a, r#"{"op": "blackboard", "name": "Hp", "value": true}"#),
            "the blackboard's Hp is an int: a whole number of 32 bits"
        );
        assert_eq!(why(&mut a, r#"{"op": "nope"}"#), "a change's \"op\" is param, input, blackboard, connection or root");
        assert_eq!(a.bytes(), sample().as_slice(), "nothing refused was written");
    }

    #[test]
    fn changes_links_roots_and_the_blackboard() {
        let mut a = Ainb::read(&sample()).unwrap();
        a.change(&op(r#"{"op": "root", "command": "Root", "to": "Leaf"}"#)).unwrap();
        assert!(a.to_json().unwrap().contains(r#"{"name": "Root", "root": 1}"#));
        // ({"command": n} names the root the file was read with)
        a.change(&op(r#"{"op": "connection", "node": {"command": 0}, "connection": 0, "to": "Leaf"}"#)).unwrap();
        a.change(&op(r#"{"op": "blackboard", "name": "Rate", "value": 0.25}"#)).unwrap();
        assert!(a.to_json().unwrap().contains(r#""name": "Rate", "value": 0.25}"#));
        assert!(a.bb_changed);
        assert_eq!(a.touched, [true, false]);
    }

    #[test]
    fn names_the_bones_it_has_values_for() {
        // (BoneName's own value; AttachBoneName is fed by node 0, so its value is not used)
        assert_eq!(Ainb::read(&sample()).unwrap().bones(), ["Head"]);
    }

    #[test]
    fn renames_the_file() {
        let mut a = Ainb::read(&sample()).unwrap();
        a.rename("Copy").unwrap();
        let back = Ainb::read(a.bytes()).unwrap();
        assert!(back.to_json().unwrap().starts_with(r#"{"version": 1032, "name": "Copy","#));
    }

    #[test]
    fn a_content_stage_tree_without_new_nodes() {
        let tree_bytes = sample();
        let pack = crate::sarc::build(&[("AI/x.ainb", tree_bytes.as_slice())]).unwrap();
        let spec = br#"{"tree": 1, "name": "New", "from": "AI/x.ainb",
            "patch": [{"op": "param", "node": "Seq", "name": "Count", "value": 5}]}"#;
        let out = tree(&pack, spec, None).unwrap();
        let j = Ainb::read(&out).unwrap().to_json().unwrap();
        assert!(j.starts_with(r#"{"version": 1032, "name": "New","#));
        assert!(j.contains(r#""name": "Count", "flags": 0, "value": 5}"#));

        let bad = br#"{"tree": 1, "name": "New", "from": "AI/x.ainb", "patch": [{"op": "param", "node": 9, "name": "Count", "value": 5}]}"#;
        assert_eq!(
            tree(&pack, bad, None).unwrap_err().to_string(),
            "patch[0]: param: the tree has no node 9 (it has 2)"
        );
        let missing = br#"{"tree": 1, "name": "New", "from": "AI/y.ainb"}"#;
        assert!(matches!(tree(&pack, missing, None), Err(AinbError::NoMember(m)) if m == "AI/y.ainb"));
        assert!(matches!(tree(&pack, br#"{"tree": 1, "from": "AI/x.ainb"}"#, None), Err(AinbError::NotTreeChanges)));
        assert!(matches!(tree(&pack, b"{", None), Err(AinbError::SpecNotJson(_))));
    }

    #[test]
    fn floats_as_c_writes_them() {
        assert_eq!(format_g(1.5, 9), "1.5");
        assert_eq!(format_g(0.1f32.into(), 9), "0.100000001");
        assert_eq!(format_g(1e10, 9), "1e+10");
        assert_eq!(format_g(123_456_789.0, 9), "123456789");
        assert_eq!(format_g(0.000_01, 9), "1e-05");
        assert_eq!(format_g(-0.0, 9), "-0");
        assert_eq!(format_g(3.0, 9), "3");
    }
}
