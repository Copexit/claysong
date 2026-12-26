//! Event flow patches: a mod's changes to one of the game's event flows (BFEVFL: `Event/EventFlow/<name>.bfevfl.zs`),
//! named by the flow's own event names, applied by Claysong's own writer to the player's copy of the file (the merge,
//! as the other typed patches). Nothing of the game's file is in the mod. assets/modding/docs/files.md "Event flows"
//! has the format for authors; [`crate::patch`] reads the patch file (`"flow"`).
//!
//! The ops, in order, each on what the ones before it made:
//!
//! ```json
//! { "op": "action", "id": "Tune", "actor": "GameSystemActor", "action": "EventTriggerPlayAutoFixedTune",
//!   "params": { "IsLearningWarpMelodyDemo": false }, "next": "Event245" }
//! ```
//!
//! A new action event: an action of one of the flow's actors (an actor and action the flow already has), its params (a
//! bool, a whole number: an int, another number: a float, text: a string; none: no params), then `next` (an event, or
//! none: the end of the branch). Its name in the flow is `<mod>.<id>` (the mod's id, then the op's id).
//!
//! ```json
//! { "op": "branch", "id": "TuneIfSung", "before": "Event19", "flag": ":Sung", "then": "Tune" }
//! ```
//!
//! A check of a bool game flag put before an event: every event that went to `before` goes to the check instead (a
//! fork's join is left alone: the fork still waits on its own join), and an entry point that started at it starts at
//! the check. The flag set goes to `then`, clear to `before`. The flag is a game name, or a mod's content flag by its
//! id as the runtime takes a mod's content (`":Sung"` the patching mod's own, `"owner/name:Sung"` another's), named as
//! `content.flag` names it ([`crate::plan::word`] and the id). The check is a switch of the flow's `GameDataActor` on its
//! query `EventQueryIsGameDataBool`, as the game's own flows check a flag. That query answers 0 for a flag that is set
//! and 1 for one that is clear (the game's own checks: `IsGet.Item_Melody_*` sends case 0 to the lines for a song Hero
//! has), so the check's case 0 goes to `then` and its case 1 to `before`.
//!
//! An event is named by its name in the flow (`"Event19"`) or by an id an op of the same patch gave (`"Tune"`); an id is
//! looked for first. An op that does not apply (an event, actor, action or query the flow does not have, an id used
//! twice, a flag's `:id` that names no flag) is left out, the others are applied, and the log and the Mods tab say why.
//!
//! How the file is written: every byte of the game's file up to its relocation table is kept as it is. The events move
//! to a longer array after it (the old one left unused), the new events' params (each with its name dictionary, built
//! as Console's DIC tree so the game finds each param by its name), case arrays and texts follow, then a new relocation
//! table naming every pointer of the old one and the new ones. The flowchart's event count and pointer and the file's
//! header (its table's offset, its size) are the only bytes of the game's changed, with the indices the ops redirect.
//! The layouts read are the BFEVFL's (versions 0x300 and 0x400), as the evfl library (github.com/leoetlino/evfl)
//! documents them. Every read is bounded by the file's size: a malformed file is refused whole, never read past.
//! Ported from `host/mod_evfl.c`.

use crate::json::Json;
use crate::patch::value::Value;
use crate::patch::{OpFailure, PatchOp, PatchUse};

/// The largest flow read or written.
pub const MAX: usize = 64 << 20;
/// New events in one file, at most.
pub const NEW: usize = 4096;

// ---- the file's layout (BFEVFL)
const HDR_VERSION: usize = 0x08;
const HDR_RELT: usize = 0x18; // u32: the relocation table's offset
const HDR_SIZE: usize = 0x1c; // u32: the file's size
const HDR_FLOWCHARTS: usize = 0x20; // u16: 0 or 1
const HDR_FLOWCHART_PTR: usize = 0x28; // u64: where the flowchart's pointer is
const FC_COUNTS: usize = 0x10; // u16 x5: actors, actions, queries, events, entry points
const FC_EVENTS_N: usize = 0x16;
const FC_ACTORS: usize = 0x28;
const FC_EVENTS: usize = 0x30;
const FC_ENTRIES: usize = 0x40;
const ACTOR_SIZE: usize = 0x38; // name, sub name, argument name, actions, queries, params, 4 u16
const ACTOR_ACTIONS: usize = 0x18;
const ACTOR_QUERIES: usize = 0x20;
const ACTOR_NACTIONS: usize = 0x30;
const ACTOR_NQUERIES: usize = 0x32;
const ENTRY_SIZE: usize = 0x20;
const ENTRY_MAIN: usize = 0x1c; // u16: the entry point's first event
// an event: its name (a pointer), its type (u8 at +8), then its type's fields from +0xa
const EV_ACTION: u8 = 0;
const EV_SWITCH: u8 = 1;
const EV_FORK: u8 = 2;
const EV_JOIN: u8 = 3;
const EV_SUBFLOW: u8 = 4;
const EV_SUBFLOW_SWITCH: u8 = 5;
const EV_TYPE: usize = 0x08;
const EV_A: usize = 0x0a; // u16: next (action, join, subflow), the cases' count (switches), the forks' (fork)
const EV_B: usize = 0x0c; // u16: the actor (action, switch), the join (fork)
const EV_C: usize = 0x0e; // u16: the action or the query
const EV_PARAMS: usize = 0x10; // u64: params (action, switch, subflow, subflow switch), the forks' array (fork)
const EV_CASES: usize = 0x18; // u64: the cases (switch, subflow switch)
const NONE: u16 = 0xffff;
// a container item's types (ContainerDataType)
const CT_CONTAINER: u8 = 1;
const CT_INT: u8 = 2;
const CT_BOOL: u8 = 3;
const CT_FLOAT: u8 = 4;
const CT_STRING: u8 = 5;

fn r16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]]))
}
fn r32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]))
}
fn r64(b: &[u8], at: usize) -> u64 {
    u64::from(r32(b, at)) | u64::from(r32(b, at + 4)) << 32
}
fn w16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn w32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn w64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}
/// An offset or count the writer keeps under [`MAX`] (64 MiB), as the file's u32 fields.
fn u32_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}
/// The longest text an event flow holds: its length is a u16.
const TEXT_MAX: usize = u16::MAX as usize;

/// An event's index, under [`NONE`] ([`Work::op`] keeps the count below it).
fn u16_of(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(NONE)
}

// ---- a growing output: its bytes, held under MAX, and the pointers it holds (the relocation table's)

struct Out {
    b: Vec<u8>,
    ptrs: Vec<u32>,
    /// Texts written after the new data: each slot (a u64) that points to one, filled in at the end.
    texts: Vec<(usize, Vec<u8>)>,
}

/// The flow would grow past [`MAX`].
struct TooLarge;

impl Out {
    /// `n` zero bytes at the end: their offset.
    fn room(&mut self, n: usize) -> Result<usize, TooLarge> {
        if n > MAX || self.b.len() + n > MAX {
            return Err(TooLarge);
        }
        let at = self.b.len();
        self.b.resize(at + n, 0);
        Ok(at)
    }
    fn align(&mut self, a: usize) -> Result<(), TooLarge> {
        let r = self.b.len() % a;
        if r != 0 {
            self.room(a - r)?;
        }
        Ok(())
    }
    fn put(&mut self, d: &[u8]) -> Result<usize, TooLarge> {
        let at = self.room(d.len())?;
        self.b[at..at + d.len()].copy_from_slice(d);
        Ok(at)
    }
    fn ptr(&mut self, at: usize) {
        self.ptrs.push(u32_of(at));
    }
    fn text_at(&mut self, slot: usize, s: &[u8]) {
        self.texts.push((slot, s.to_vec()));
        self.ptr(slot);
    }
}

// ---- the DIC: Console's radix tree over the names (as evfl/dic.py builds it), each name a big-endian number

struct Node<'a> {
    s: &'a [u8],
    bit: i32,
    child: [usize; 2],
    parent: usize,
}

/// Bit `b` of a name, counted from the lowest; none below 0 (python's `b & 0xffffffff`).
fn bit_of(s: &[u8], b: i32) -> usize {
    let Ok(b) = usize::try_from(b) else { return 0 };
    if b / 8 >= s.len() {
        return 0;
    }
    usize::from((s[s.len() - 1 - b / 8] >> (b % 8)) & 1)
}
fn bit_length(s: &[u8]) -> i32 {
    for (i, &c) in s.iter().enumerate() {
        if c != 0 {
            for k in (0..8).rev() {
                if c >> k & 1 == 1 {
                    return i32::try_from((s.len() - 1 - i) * 8).unwrap_or(i32::MAX) + k + 1;
                }
            }
        }
    }
    0
}
fn mismatch(a: &[u8], b: &[u8]) -> i32 {
    let n = bit_length(a).max(bit_length(b));
    (0..n).find(|&i| bit_of(a, i) != bit_of(b, i)).unwrap_or(-1)
}
fn first_1bit(s: &[u8]) -> i32 {
    (0..bit_length(s)).find(|&i| bit_of(s, i) == 1).unwrap_or(0)
}

/// The tree over a container's names, at most [`TREE`] nodes (its root, then one a name).
const TREE: usize = 64;

struct Tree<'a> {
    v: Vec<Node<'a>>,
}

impl<'a> Tree<'a> {
    fn new() -> Tree<'a> {
        Tree { v: vec![Node { s: b"", bit: -1, child: [0, 0], parent: 0 }] }
    }
    /// `Tree.search`.
    fn search(&self, s: &[u8], prev: bool) -> usize {
        if self.v[0].child[0] == 0 {
            return 0;
        }
        let mut node = self.v[0].child[0];
        let mut p;
        loop {
            p = node;
            node = self.v[node].child[bit_of(s, self.v[node].bit)];
            if self.v[node].bit <= self.v[p].bit {
                break;
            }
        }
        if prev { p } else { node }
    }
    /// `Tree.insert`: the three cases as the library has them. False when it is full or holds the name.
    fn insert(&mut self, s: &'a [u8]) -> bool {
        if self.v.len() >= TREE {
            return false;
        }
        let mut cur = self.search(s, true);
        let bit = mismatch(self.v[cur].s, s);
        if bit < 0 {
            return false; // (a name twice)
        }
        while bit < self.v[self.v[cur].parent].bit {
            cur = self.v[cur].parent;
        }
        let me = self.v.len();
        let mut d = Node { s, bit: 0, child: [me, me], parent: 0 };
        let sb = bit_of(s, bit);
        if bit < self.v[cur].bit {
            d.bit = bit;
            d.parent = self.v[cur].parent;
            d.child[sb ^ 1] = cur;
            let par = self.v[cur].parent;
            let pb = bit_of(s, self.v[par].bit);
            self.v[par].child[pb] = me;
            self.v[cur].parent = me;
        } else if bit > self.v[cur].bit {
            d.bit = bit;
            d.parent = cur;
            d.child[sb ^ 1] = if bit_of(self.v[cur].s, bit) == sb ^ 1 { cur } else { 0 };
            let cb = bit_of(s, self.v[cur].bit);
            self.v[cur].child[cb] = me;
        } else {
            let mut nb = first_1bit(s);
            let other = self.v[cur].child[sb];
            if other != 0 {
                nb = mismatch(self.v[other].s, s);
            }
            d.bit = nb;
            d.parent = cur;
            d.child[bit_of(s, nb) ^ 1] = other;
            self.v[cur].child[sb] = me;
        }
        self.v.push(d);
        true
    }
}

// ---- the flow as read

struct Flow<'a> {
    b: &'a [u8],
    es: usize,
    fc: usize,
    events: usize,
    actors: usize,
    entries: usize,
    nevents: usize,
    nactors: usize,
    nentries: usize,
    relt: usize,
}

impl Flow<'_> {
    /// Whether `n` bytes at `at` are inside the file.
    fn holds(&self, at: u64, n: u64) -> bool {
        at <= self.b.len() as u64 && n <= self.b.len() as u64 - at
    }
    /// A pascal string at a pointer: its text, `None` when it is not one inside the file.
    fn pstr(&self, at: u64) -> Option<&[u8]> {
        if !self.holds(at, 3) {
            return None;
        }
        let at = usize::try_from(at).ok()?;
        let l = usize::from(r16(self.b, at));
        if !self.holds((at + 2) as u64, (l + 1) as u64) || self.b[at + 2 + l] != 0 {
            return None;
        }
        Some(&self.b[at + 2..at + 2 + l])
    }
}

fn flow_read(b: &[u8]) -> Result<Flow<'_>, String> {
    if b.len() < 0x48 || &b[..8] != b"BFEVFL\0\0" {
        return Err("not an event flow (BFEVFL)".to_owned());
    }
    let version = r16(b, HDR_VERSION);
    if version != 0x300 && version != 0x400 {
        return Err(format!("an event flow of version {version:#x} (0x300 and 0x400 are read)"));
    }
    if r16(b, 0xc) != 0xfeff {
        return Err("an event flow of the other byte order".to_owned());
    }
    let mut f = Flow {
        b,
        es: if version >= 0x400 { 0x30 } else { 0x28 },
        fc: 0,
        events: 0,
        actors: 0,
        entries: 0,
        nevents: 0,
        nactors: 0,
        nentries: 0,
        relt: r32(b, HDR_RELT) as usize,
    };
    let fcp = r64(b, HDR_FLOWCHART_PTR);
    if r16(b, HDR_FLOWCHARTS) != 1 || !f.holds(fcp, 8) {
        return Err("an event flow with no flowchart".to_owned());
    }
    let fc = r64(b, usize::try_from(fcp).unwrap_or(usize::MAX));
    if !f.holds(fc, 0x48) || &b[fc as usize..fc as usize + 4] != b"EVFL" {
        return Err("an event flow whose flowchart is not one".to_owned());
    }
    f.fc = fc as usize;
    f.nactors = usize::from(r16(b, f.fc + FC_COUNTS));
    f.nevents = usize::from(r16(b, f.fc + FC_EVENTS_N));
    f.nentries = usize::from(r16(b, f.fc + 0x18));
    let (actors, events, entries) = (r64(b, f.fc + FC_ACTORS), r64(b, f.fc + FC_EVENTS), r64(b, f.fc + FC_ENTRIES));
    if (f.nactors > 0 && !f.holds(actors, (f.nactors * ACTOR_SIZE) as u64))
        || !f.holds(events, (f.nevents * f.es) as u64)
        || (f.nentries > 0 && !f.holds(entries, (f.nentries * ENTRY_SIZE) as u64))
    {
        return Err("an event flow whose actors, events or entry points are not inside it".to_owned());
    }
    // (inside the file: each fits a usize)
    (f.actors, f.events, f.entries) = (actors as usize, events as usize, entries as usize);
    if !f.relt.is_multiple_of(8) || !f.holds(f.relt as u64, 16) || &b[f.relt..f.relt + 4] != b"RELT" {
        return Err("an event flow whose relocation table is not one".to_owned());
    }
    // (the writer keeps the bytes before the relocation table and writes into the flowchart and the events: what it
    // writes or moves must be before the table)
    let before = |at: usize, n: usize| at.checked_add(n).is_some_and(|end| end <= f.relt);
    if !before(f.fc, 0x48)
        || !before(f.actors, f.nactors * ACTOR_SIZE)
        || !before(f.events, f.nevents * f.es)
        || !before(f.entries, f.nentries * ENTRY_SIZE)
    {
        return Err(
            "an event flow whose flowchart, actors, events or entry points are not before its relocation table"
                .to_owned(),
        );
    }
    Ok(f)
}

/// Whether `b` is an event flow by its header (`BFEVFL`): the flow patches' file, and none of the others'.
#[must_use]
pub fn is_flow(b: &[u8]) -> bool {
    b.starts_with(b"BFEVFL\0\0")
}

/// The relocation table's pointers, sorted; `None` when it is not one.
fn relt_read(f: &Flow<'_>) -> Option<Vec<u32>> {
    let t = f.relt;
    let nsections = r32(f.b, t + 8) as usize;
    if nsections > 64 || !f.holds((t + 16) as u64, (nsections * 24) as u64) {
        return None;
    }
    let entries = t + 16 + nsections * 24;
    let mut out = Vec::new();
    for k in 0..nsections {
        let s = t + 16 + k * 24;
        let (base, first, count) = (u64::from(r32(f.b, s + 8)), r32(f.b, s + 16) as usize, r32(f.b, s + 20) as usize);
        if !f.holds((entries + first * 8) as u64, (count * 8) as u64) {
            return None;
        }
        for e in 0..count {
            let x = entries + (first + e) * 8;
            let (at, bits) = (u64::from(r32(f.b, x)), r32(f.b, x + 4));
            for i in 0..32 {
                if bits >> i & 1 == 1 {
                    // (a pointer of the data, before the table: the writer keeps those bytes alone)
                    let p = base + at + 8 * i;
                    if p + 8 > t as u64 {
                        return None;
                    }
                    out.push(u32::try_from(p).ok()?);
                }
            }
        }
    }
    out.sort_unstable();
    Some(out)
}

// ---- the ops

/// A param's value, as the op's JSON wrote it.
#[derive(Debug, Clone)]
enum Param {
    Bool(bool),
    Int(i32),
    Float(f32),
    Str(String),
}

enum Kind {
    /// A new action event: its next event.
    Action { next: u16, params: Vec<(String, Param)> },
    /// A check of a flag: case 0 (set) and 1 (clear), and the flag's game name.
    Branch { then: u16, before: u16, flag: String },
}

struct New {
    /// `<mod>.<id>`.
    name: String,
    id: String,
    actor: u16,
    verb: u16,
    kind: Kind,
}

struct Work<'a> {
    f: Flow<'a>,
    /// The game's events, copied: their links redirected here.
    ev: Vec<u8>,
    /// A copy of the game's file up to its relocation table: the old switches' cases, the forks, the entry points are
    /// changed in it.
    file: Vec<u8>,
    nw: Vec<New>,
    /// The patching mod's id: its new events' names, and the owner of a flag named `":id"`.
    prefix: &'a str,
}

/// A flag named as the mod names its content (`":Sung"` the patching mod's own, `"<mod>:Sung"` another's): its game
/// name, as `content.flag` makes it; `None` when it names none. A name without a `:` is a game name, as it is.
fn flag_name(prefix: &str, flag: &str) -> Option<String> {
    let Some((owner, id)) = flag.split_once(':') else { return Some(flag.to_owned()) };
    let owner = if owner.is_empty() { prefix } else { owner };
    (!owner.is_empty() && crate::plan::id_ok(id)).then(|| format!("{}.{id}", crate::plan::word(owner)))
}

/// An op's string member.
fn op_str<'o>(op: &'o Json, key: &str) -> Option<&'o str> {
    op.get(key).and_then(Json::as_str)
}

impl Work<'_> {
    fn actor_find(&self, name: &str) -> Option<usize> {
        (0..self.f.nactors)
            .find(|&i| self.f.pstr(r64(self.f.b, self.f.actors + i * ACTOR_SIZE)) == Some(name.as_bytes()))
    }
    /// The index of `name` in the actor's actions (queries: true) list.
    fn verb_find(&self, actor: usize, queries: bool, name: &str) -> Option<usize> {
        let a = self.f.actors + actor * ACTOR_SIZE;
        let list = r64(self.f.b, a + if queries { ACTOR_QUERIES } else { ACTOR_ACTIONS });
        let n = usize::from(r16(self.f.b, a + if queries { ACTOR_NQUERIES } else { ACTOR_NACTIONS }));
        if n > 0 && !self.f.holds(list, (n * 8) as u64) {
            return None;
        }
        let list = usize::try_from(list).ok()?;
        (0..n).find(|&i| self.f.pstr(r64(self.f.b, list + i * 8)) == Some(name.as_bytes()))
    }
    /// An event by an id of this patch's ops (first) or its name in the flow: its index.
    fn event_find(&self, name: &str) -> Option<usize> {
        if let Some(i) = self.nw.iter().position(|x| x.id == name) {
            return Some(self.f.nevents + i);
        }
        (0..self.f.nevents).find(|&i| self.f.pstr(r64(&self.ev, i * self.f.es)) == Some(name.as_bytes()))
    }

    /// Every reference to event `from` now names `to`: the events' nexts, the switches' cases, the forks' branches
    /// (never a fork's join) and the entry points' first events; `skip`: the event that must keep its own (the new
    /// check).
    fn redirect(&mut self, from: u16, to: u16, skip: usize) {
        let swap = |b: &mut [u8], at: usize| {
            if at + 2 <= b.len() && r16(b, at) == from {
                w16(b, at, to);
            }
        };
        let (es, relt) = (self.f.es, self.f.relt);
        for i in 0..self.f.nevents {
            let e = i * es;
            match self.ev[e + EV_TYPE] {
                EV_ACTION | EV_JOIN | EV_SUBFLOW => swap(&mut self.ev, e + EV_A),
                EV_SWITCH | EV_SUBFLOW_SWITCH => {
                    let (cases, n) = (r64(&self.ev, e + EV_CASES), u64::from(r16(&self.ev, e + EV_A)));
                    if cases + n * 8 <= relt as u64 {
                        for k in 0..n as usize {
                            swap(&mut self.file, cases as usize + k * 8 + 4);
                        }
                    }
                }
                EV_FORK => {
                    let (forks, n) = (r64(&self.ev, e + EV_PARAMS), u64::from(r16(&self.ev, e + EV_A)));
                    if forks + n * 2 <= relt as u64 {
                        for k in 0..n as usize {
                            swap(&mut self.file, forks as usize + k * 2);
                        }
                    }
                }
                _ => {}
            }
        }
        let first = self.f.nevents;
        for (i, x) in self.nw.iter_mut().enumerate() {
            if first + i == skip {
                continue;
            }
            match &mut x.kind {
                Kind::Action { next, .. } if *next == from => *next = to,
                Kind::Branch { then, before, .. } => {
                    for c in [then, before] {
                        if *c == from {
                            *c = to;
                        }
                    }
                }
                Kind::Action { .. } => {}
            }
        }
        for i in 0..self.f.nentries {
            swap(&mut self.file, self.f.entries + i * ENTRY_SIZE + ENTRY_MAIN);
        }
    }

    /// One op on the work, or why it does not apply.
    fn op(&mut self, op: &PatchOp) -> Result<(), String> {
        let (Some(j), Some(id)) = (op.value.as_ref(), op.key.as_deref()) else {
            return Err("an op is checked as the file is read: this one was not".to_owned());
        };
        let kind = op_str(j, "op").unwrap_or("");
        if self.nw.len() >= NEW || self.f.nevents + self.nw.len() >= usize::from(NONE) - 1 {
            return Err("the flow has as many events as it can".to_owned());
        }
        if self.nw.iter().any(|x| x.id == id) {
            return Err(format!("the id \"{}\" is this patch's already", cut(id, 40)));
        }
        let name = format!("{}.{id}", self.prefix);
        if name.len() >= 160 {
            return Err("the new event's name would be over 159 bytes".to_owned());
        }
        if self.event_find(&name).is_some() {
            return Err(format!("the flow has an event named \"{}\" already", cut(&name, 80)));
        }
        let me = self.f.nevents + self.nw.len();
        if kind == "action" {
            let (actor, action) = (op_str(j, "actor").unwrap_or(""), op_str(j, "action").unwrap_or(""));
            let a = self.actor_find(actor).ok_or_else(|| format!("the flow has no actor \"{}\"", cut(actor, 60)))?;
            let v = self
                .verb_find(a, false, action)
                .ok_or_else(|| format!("the flow's {} has no action \"{}\"", cut(actor, 60), cut(action, 80)))?;
            let next = match op_str(j, "next") {
                Some(n) => u16_of(
                    self.event_find(n).ok_or_else(|| format!("the flow has no event \"{}\" (next)", cut(n, 80)))?,
                ),
                None => NONE,
            };
            let params = params_of(op);
            let long = |t: &str| t.len() > TEXT_MAX;
            if let Some((k, _)) = params.iter().find(|(k, v)| long(k) || matches!(v, Param::Str(s) if long(s))) {
                return Err(format!(
                    "the param \"{}\" is over {TEXT_MAX} bytes, the longest text an event flow holds",
                    cut(k, 40)
                ));
            }
            self.nw.push(New {
                name,
                id: id.to_owned(),
                actor: u16_of(a),
                verb: u16_of(v),
                kind: Kind::Action { next, params },
            });
            return Ok(());
        }
        let (before, then, flag) =
            (op_str(j, "before").unwrap_or(""), op_str(j, "then").unwrap_or(""), op_str(j, "flag").unwrap_or(""));
        let no_check =
            || "the flow's actors do not check a flag (no GameDataActor with EventQueryIsGameDataBool)".to_owned();
        let a = self.actor_find("GameDataActor").ok_or_else(no_check)?;
        let v = self.verb_find(a, true, "EventQueryIsGameDataBool").ok_or_else(no_check)?;
        let b =
            self.event_find(before).ok_or_else(|| format!("the flow has no event \"{}\" (before)", cut(before, 80)))?;
        let t = self.event_find(then).ok_or_else(|| format!("the flow has no event \"{}\" (then)", cut(then, 80)))?;
        let flag = flag_name(self.prefix, flag).filter(|n| n.len() < 256).ok_or_else(|| {
            format!("\"{}\" names no content flag (\":id\", the mod's own; \"<mod>:id\", another's)", cut(flag, 80))
        })?;
        self.nw.push(New {
            name,
            id: id.to_owned(),
            actor: u16_of(a),
            verb: u16_of(v),
            kind: Kind::Branch { then: u16_of(t), before: u16_of(b), flag },
        });
        self.redirect(u16_of(b), u16_of(me), me);
        Ok(())
    }
}

/// An action op's params, in their order, each by how the JSON wrote it.
fn params_of(op: &PatchOp) -> Vec<(String, Param)> {
    let Some(Value::Obj(m)) = op.raw.as_ref().and_then(|r| r.get("params")) else { return Vec::new() };
    m.iter()
        .map(|(k, v)| {
            let p = match v {
                Value::Bool(b) => Param::Bool(*b),
                // (checked as the file is read: a whole number fits 32 bits)
                Value::Num(n) if n.int.is_some() => Param::Int(n.value as i32),
                #[allow(clippy::cast_possible_truncation)]
                Value::Num(n) => Param::Float(n.value as f32),
                Value::Str(s) => Param::Str(s.clone()),
                _ => Param::Str(String::new()),
            };
            (k.clone(), p)
        })
        .collect()
}

fn cut(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let mut e = n;
    while !s.is_char_boundary(e) {
        e -= 1;
    }
    &s[..e]
}

// ---- writing

/// A container of params (`Container._do_write`), its pointers and texts registered: an action's params in their
/// order, or a branch's `GameDataName` (the flag) and `Index` (-1).
fn write_container(o: &mut Out, params: &[(String, Param)]) -> Result<usize, TooLarge> {
    let n = params.len();
    o.align(8)?;
    let at = o.room(8 + 8 + n * 8)?;
    o.b[at] = CT_CONTAINER;
    w16(&mut o.b, at + 2, u16_of(n));
    o.ptr(at + 8);
    for i in 0..n {
        o.ptr(at + 16 + i * 8);
    }
    // the DIC
    let mut tree = Tree::new();
    for (k, _) in params {
        tree.insert(k.as_bytes());
    }
    let dic = o.put(b"DIC ")?;
    o.room(4)?;
    w32(&mut o.b, dic + 4, u32_of(tree.v.len() - 1));
    w64(&mut o.b, at + 8, dic as u64);
    for d in &tree.v {
        let e = o.room(16)?;
        w32(&mut o.b, e, d.bit as u32);
        w16(&mut o.b, e + 4, u16_of(d.child[0]));
        w16(&mut o.b, e + 6, u16_of(d.child[1]));
        o.text_at(e + 8, d.s);
    }
    // the items
    for (i, (_, v)) in params.iter().enumerate() {
        o.align(8)?;
        let item = o.room(16)?;
        w64(&mut o.b, at + 16 + i * 8, item as u64);
        w16(&mut o.b, item + 2, 1);
        match v {
            Param::Bool(b) => {
                o.b[item] = CT_BOOL;
                let x = o.room(4)?;
                w32(&mut o.b, x, if *b { 0x8000_0001 } else { 0 });
            }
            Param::Int(n) => {
                o.b[item] = CT_INT;
                let x = o.room(4)?;
                w32(&mut o.b, x, n.cast_unsigned());
            }
            Param::Float(f) => {
                o.b[item] = CT_FLOAT;
                let x = o.room(4)?;
                w32(&mut o.b, x, f.to_bits());
            }
            Param::Str(s) => {
                // (a container's string follows its pointer, not in the string pool: Container._write_item)
                o.b[item] = CT_STRING;
                let slot = o.room(8)?;
                let str_at = o.room(2 + s.len() + 1)?;
                w64(&mut o.b, slot, str_at as u64);
                o.ptr(slot);
                w16(&mut o.b, str_at, u16_of(s.len()));
                o.b[str_at + 2..str_at + 2 + s.len()].copy_from_slice(s.as_bytes());
            }
        }
    }
    Ok(at)
}

/// The flow written again with the work's new events: every byte of the game's file before its relocation table, the
/// events' longer array, the new data, a new table.
fn write(w: &Work<'_>, old: &[u32]) -> Result<Vec<u8>, TooLarge> {
    let f = &w.f;
    let mut o = Out { b: Vec::new(), ptrs: Vec::new(), texts: Vec::new() };
    // the game's bytes up to the relocation table, then the events' longer array
    o.put(&w.file)?;
    o.align(8)?;
    let total = f.nevents + w.nw.len();
    let events = o.room(total * f.es)?;
    o.b[events..events + f.nevents * f.es].copy_from_slice(&w.ev[..f.nevents * f.es]);
    w64(&mut o.b, f.fc + FC_EVENTS, events as u64);
    w16(&mut o.b, f.fc + FC_EVENTS_N, u16_of(total));
    // every pointer of the old table, and each of the moved events' that it named, at its new place
    o.ptrs.extend_from_slice(old);
    for i in 0..f.nevents {
        for s in (0..f.es).step_by(8).filter(|s| s + 8 <= f.es) {
            if old.binary_search(&u32_of(f.events + i * f.es + s)).is_ok() {
                o.ptr(events + i * f.es + s);
            }
        }
    }
    // the new events, and their params, cases and names
    for (i, x) in w.nw.iter().enumerate() {
        let e = events + (f.nevents + i) * f.es;
        o.text_at(e, x.name.as_bytes());
        o.b[e + EV_TYPE] = if matches!(x.kind, Kind::Action { .. }) { EV_ACTION } else { EV_SWITCH };
        w16(&mut o.b, e + EV_B, x.actor);
        w16(&mut o.b, e + EV_C, x.verb);
        match &x.kind {
            Kind::Action { next, params } => {
                w16(&mut o.b, e + EV_A, *next);
                if !params.is_empty() {
                    let c = write_container(&mut o, params)?;
                    w64(&mut o.b, e + EV_PARAMS, c as u64);
                    o.ptr(e + EV_PARAMS);
                }
            }
            Kind::Branch { then, before, flag } => {
                w16(&mut o.b, e + EV_A, 2);
                let c = write_container(
                    &mut o,
                    &[("GameDataName".to_owned(), Param::Str(flag.clone())), ("Index".to_owned(), Param::Int(-1))],
                )?;
                w64(&mut o.b, e + EV_PARAMS, c as u64);
                o.ptr(e + EV_PARAMS);
                o.align(8)?;
                let cases = o.room(16)?;
                // (EventQueryIsGameDataBool answers 0 for a flag that is set and 1 for one that is clear: the game's own
                // checks say so, IsGet.Item_Melody_* sending case 0 to the lines for a song Hero has)
                w32(&mut o.b, cases, 0);
                w16(&mut o.b, cases + 4, *then);
                w32(&mut o.b, cases + 8, 1);
                w16(&mut o.b, cases + 12, *before);
                w64(&mut o.b, e + EV_CASES, cases as u64);
                o.ptr(e + EV_CASES);
            }
        }
    }
    // the texts, as pascal strings (each pointer at its length)
    for (slot, s) in std::mem::take(&mut o.texts) {
        o.align(2)?;
        let at = o.room(2 + s.len() + 1)?;
        w16(&mut o.b, at, u16_of(s.len()));
        o.b[at + 2..at + 2 + s.len()].copy_from_slice(&s);
        w64(&mut o.b, slot, at as u64);
    }
    // the relocation table: one section over the data, each entry up to 32 pointers in a row (WriteStream's)
    o.align(8)?;
    let (data_end, relt) = (o.b.len(), o.b.len());
    let mut ptrs = std::mem::take(&mut o.ptrs);
    ptrs.sort_unstable();
    ptrs.dedup(); // (a pointer named twice: once)
    o.put(b"RELT")?;
    o.room(12 + 24)?;
    w32(&mut o.b, relt + 4, u32_of(relt));
    w32(&mut o.b, relt + 8, 1);
    w32(&mut o.b, relt + 16 + 12, u32_of(data_end));
    // (each pointer not taken yet starts an entry, which takes the ones of the next 32 slots of 8 bytes)
    let mut taken = vec![false; ptrs.len()];
    let mut entries = 0u32;
    for i in 0..ptrs.len() {
        if taken[i] {
            continue;
        }
        let base = ptrs[i];
        let mut bits = 0u32;
        for j in i..ptrs.len() {
            if ptrs[j] >= base + 32 * 8 {
                break;
            }
            if !taken[j] && (ptrs[j] - base).is_multiple_of(8) {
                bits |= 1 << ((ptrs[j] - base) / 8);
                taken[j] = true;
            }
        }
        let x = o.room(8)?;
        w32(&mut o.b, x, base);
        w32(&mut o.b, x + 4, bits);
        entries += 1;
    }
    w32(&mut o.b, relt + 16 + 20, entries);
    w32(&mut o.b, HDR_RELT, u32_of(relt));
    let n = u32_of(o.b.len());
    w32(&mut o.b, HDR_SIZE, n);
    Ok(o.b)
}

/// One patch's ops applied to the flow in `bytes` (decompressed), its new events named after `prefix` (its mod's id):
/// the new file and the number of ops applied, or why the flow was not written (it cannot be read, no op applies, it
/// would be too large). Each op that does not apply is told to `failed` with its index.
fn apply_one(
    bytes: &[u8],
    ops: &[PatchOp],
    prefix: &str,
    failed: &mut dyn FnMut(usize, String),
) -> Result<(Vec<u8>, usize), String> {
    if bytes.len() > MAX {
        return Err(format!("an event flow over {MAX} bytes"));
    }
    let f = flow_read(bytes)?;
    let old = relt_read(&f).ok_or_else(|| {
        "an event flow whose relocation table cannot be read, or names a pointer past the data".to_owned()
    })?;
    let ev = bytes[f.events..f.events + f.nevents * f.es].to_vec();
    let file = bytes[..f.relt].to_vec();
    let mut w = Work { f, ev, file, nw: Vec::new(), prefix };
    let mut done = 0;
    for (i, op) in ops.iter().enumerate() {
        match w.op(op) {
            Ok(()) => done += 1,
            Err(why) => failed(i, why),
        }
    }
    if done == 0 {
        return Err("no op applies".to_owned());
    }
    let made = write(&w, &old).map_err(|TooLarge| format!("the flow would be over {MAX} bytes"))?;
    Ok((made, done))
}

/// What applying a target's flow patches came to.
#[derive(Debug, Default)]
pub struct Applied {
    /// The flow written again, `None` when nothing applied.
    pub flow: Option<Vec<u8>>,
    /// How many ops applied.
    pub applied: usize,
    /// Each op that did not apply, and why (a patch that did not apply at all: its first op, with why).
    pub failures: Vec<OpFailure>,
}

/// The event flow `bytes` (a decompressed BFEVFL) with the flow patches of `uses` applied in their order, each on what
/// the ones before it made; `mod_id` gives each use's mod's id (by its layer): its new events' names and the owner of a
/// flag named `":id"`.
#[must_use]
pub fn apply(bytes: &[u8], uses: &[PatchUse<'_>], mod_id: &dyn Fn(i32) -> String) -> Applied {
    let mut out = Applied::default();
    let mut cur: Option<Vec<u8>> = None;
    for (u, used) in uses.iter().enumerate() {
        let prefix = mod_id(used.layer);
        let mut failures = Vec::new();
        let base = cur.as_deref().unwrap_or(bytes);
        match apply_one(base, &used.patch.ops, &prefix, &mut |op, why| failures.push(OpFailure { patch: u, op, why })) {
            Ok((made, done)) => {
                cur = Some(made);
                out.applied += done;
                out.failures.extend(failures);
            }
            Err(why) => {
                out.failures.extend(failures);
                if !out.failures.iter().any(|f| f.patch == u) {
                    out.failures.push(OpFailure { patch: u, op: 0, why });
                }
            }
        }
    }
    out.flow = cur;
    out
}

#[cfg(test)]
pub(crate) mod tests {
    //! A made-up event flow (BFEVFL 0x400: two actors, a fork and its join, a switch, an entry point; nothing of the
    //! game), written here as the evfl library lays one out, gets patches through [`apply`]; the result is read back
    //! by a reader of this module's own, which finds each param by its name as the game does (Console's DIC lookup).

    use super::*;
    use crate::patch::{Patch, conflicts};
    use std::collections::{BTreeMap, BTreeSet};

    const ES: usize = 0x30;

    // ---- the made-up flow
    struct Writer {
        b: Vec<u8>,
        ptrs: BTreeSet<usize>,
    }
    impl Writer {
        fn alloc(&mut self, n: usize, align: usize) -> usize {
            while !self.b.len().is_multiple_of(align) {
                self.b.push(0);
            }
            let at = self.b.len();
            self.b.resize(at + n, 0);
            at
        }
        fn ptr(&mut self, slot: usize, target: usize) {
            w64(&mut self.b, slot, target as u64);
            self.ptrs.insert(slot);
        }
        fn string(&mut self, s: &str) -> usize {
            let at = self.alloc(2 + s.len() + 1, 2);
            w16(&mut self.b, at, u16_of(s.len()));
            self.b[at + 2..at + 2 + s.len()].copy_from_slice(s.as_bytes());
            at
        }
    }

    const ACTORS: [(&str, &[&str], &[&str]); 2] = [
        ("EventSystemActor", &["EventWait"], &[]),
        ("GameDataActor", &["EventTriggerSetGameDataBool"], &["EventQueryIsGameDataBool"]),
    ];
    /// (name, what): an action (actor, action, next), a fork (branches, join), a join (next), a switch (actor, query,
    /// cases).
    enum Ev {
        Action(u16, u16, u16),
        Fork(&'static [u16], u16),
        Join(u16),
        Switch(u16, u16, &'static [(u32, u16)]),
    }
    const EVENTS: [(&str, Ev); 8] = [
        ("Start", Ev::Action(0, 0, 1)),
        ("Fork", Ev::Fork(&[2, 3], 4)),
        ("A", Ev::Action(0, 0, NONE)),
        ("B", Ev::Action(0, 0, NONE)),
        ("Join", Ev::Join(5)),
        ("Choice", Ev::Switch(1, 0, &[(0, 6), (1, 7)])),
        ("End0", Ev::Action(0, 0, NONE)),
        ("End1", Ev::Action(0, 0, NONE)),
    ];

    /// The made-up flow (`Event/EventFlow/MadeUp.bfevfl.zs`'s bytes in a test).
    pub(crate) fn made_up_flow() -> Vec<u8> {
        let mut w = Writer { b: Vec::new(), ptrs: BTreeSet::new() };
        let h = w.alloc(0x48, 8);
        w.b[0..8].copy_from_slice(b"BFEVFL\0\0");
        w16(&mut w.b, 8, 0x400);
        w16(&mut w.b, 0xc, 0xfeff);
        w.b[0xe] = 3;
        w16(&mut w.b, 0x20, 1);
        let arr = w.alloc(8, 8);
        w.ptr(h + 0x28, arr);
        let fc = w.alloc(0x48, 8);
        w.ptr(arr, fc);
        w.b[fc..fc + 4].copy_from_slice(b"EVFL");
        let nact: usize = ACTORS.iter().map(|a| a.1.len()).sum();
        let nq: usize = ACTORS.iter().map(|a| a.2.len()).sum();
        for (k, v) in [ACTORS.len(), nact, nq, EVENTS.len(), 1].into_iter().enumerate() {
            w16(&mut w.b, fc + 0x10 + 2 * k, u16_of(v));
        }
        let actors = w.alloc(0x38 * ACTORS.len(), 8);
        let events = w.alloc(ES * EVENTS.len(), 8);
        let entries = w.alloc(0x20, 8);
        w.ptr(fc + 0x28, actors);
        w.ptr(fc + 0x30, events);
        w.ptr(fc + 0x40, entries);
        w16(&mut w.b, entries + 0x1c, 0); // (the entry point starts at Start)
        let mut strings: Vec<(usize, &str)> = vec![(fc + 0x20, "MadeUp")];
        for (i, (name, actions, queries)) in ACTORS.iter().enumerate() {
            let a = actors + i * 0x38;
            strings.extend([(a, *name), (a + 8, ""), (a + 0x10, "")]);
            for (off, names) in [(0x18, *actions), (0x20, *queries)] {
                if !names.is_empty() {
                    let lst = w.alloc(8 * names.len(), 8);
                    w.ptr(a + off, lst);
                    strings.extend(names.iter().enumerate().map(|(k, n)| (lst + 8 * k, *n)));
                }
            }
            w16(&mut w.b, a + 0x30, u16_of(actions.len()));
            w16(&mut w.b, a + 0x32, u16_of(queries.len()));
            w16(&mut w.b, a + 0x34, NONE);
            w16(&mut w.b, a + 0x36, 1);
        }
        for (i, (name, ev)) in EVENTS.iter().enumerate() {
            let e = events + i * ES;
            strings.push((e, name));
            match ev {
                Ev::Action(actor, action, next) => {
                    w.b[e + 8] = 0;
                    w16(&mut w.b, e + 0xa, *next);
                    w16(&mut w.b, e + 0xc, *actor);
                    w16(&mut w.b, e + 0xe, *action);
                }
                Ev::Switch(actor, query, cases) => {
                    w.b[e + 8] = 1;
                    w16(&mut w.b, e + 0xa, u16_of(cases.len()));
                    w16(&mut w.b, e + 0xc, *actor);
                    w16(&mut w.b, e + 0xe, *query);
                    let c = w.alloc(8 * cases.len(), 8);
                    for (k, (v, to)) in cases.iter().enumerate() {
                        w32(&mut w.b, c + 8 * k, *v);
                        w16(&mut w.b, c + 8 * k + 4, *to);
                    }
                    w.ptr(e + 0x18, c);
                }
                Ev::Fork(branches, join) => {
                    w.b[e + 8] = 2;
                    w16(&mut w.b, e + 0xa, u16_of(branches.len()));
                    w16(&mut w.b, e + 0xc, *join);
                    let f = w.alloc(2 * branches.len(), 8);
                    for (k, to) in branches.iter().enumerate() {
                        w16(&mut w.b, f + 2 * k, *to);
                    }
                    w.ptr(e + 0x10, f);
                }
                Ev::Join(next) => {
                    w.b[e + 8] = 3;
                    w16(&mut w.b, e + 0xa, *next);
                }
            }
        }
        let pool = w.alloc(0, 8);
        w32(&mut w.b, fc + 4, u32_of(pool - fc));
        for (slot, text) in strings {
            let at = w.string(text);
            w.ptr(slot, at);
        }
        let data_end = w.b.len();
        let relt = w.alloc(16 + 24, 8);
        w.b[relt..relt + 4].copy_from_slice(b"RELT");
        w32(&mut w.b, relt + 4, u32_of(relt));
        w32(&mut w.b, relt + 8, 1);
        let ptrs: Vec<usize> = w.ptrs.iter().copied().collect();
        let mut left: BTreeSet<usize> = w.ptrs.clone();
        let mut n = 0;
        for p in ptrs {
            if !left.contains(&p) {
                continue;
            }
            let mut bits = 0u32;
            for i in 0..32 {
                if left.remove(&(p + 8 * i)) {
                    bits |= 1 << i;
                }
            }
            let x = w.alloc(8, 8);
            w32(&mut w.b, x, u32_of(p));
            w32(&mut w.b, x + 4, bits);
            n += 1;
        }
        w32(&mut w.b, relt + 16 + 12, u32_of(data_end));
        w32(&mut w.b, relt + 16 + 20, n);
        w32(&mut w.b, 0x18, u32_of(relt));
        let len = u32_of(w.b.len());
        w32(&mut w.b, 0x1c, len);
        w.b
    }

    // ---- the reader
    fn relt(b: &[u8]) -> (usize, BTreeSet<usize>) {
        let at = r32(b, 0x18) as usize;
        assert_eq!(&b[at..at + 4], b"RELT", "the relocation table is where the header says");
        let ns = r32(b, at + 8) as usize;
        let ents = at + 16 + 24 * ns;
        let mut out = BTreeSet::new();
        for k in 0..ns {
            let s = at + 16 + 24 * k;
            let (base, first, count) = (r32(b, s + 8) as usize, r32(b, s + 16) as usize, r32(b, s + 20) as usize);
            for e in 0..count {
                let (off, bits) = (r32(b, ents + 8 * (first + e)) as usize, r32(b, ents + 8 * (first + e) + 4));
                out.extend((0..32).filter(|i| bits >> i & 1 == 1).map(|i| base + off + 8 * i));
            }
        }
        (at, out)
    }
    fn pstr(b: &[u8], at: usize) -> String {
        let n = usize::from(r16(b, at));
        assert_eq!(b[at + 2 + n], 0, "a text ends with a NUL");
        String::from_utf8(b[at + 2..at + 2 + n].to_vec()).unwrap()
    }
    fn dic_bit(key: &str, b: i32) -> bool {
        let k = key.as_bytes();
        let Ok(b) = usize::try_from(b) else { return false };
        b >> 3 < k.len() && (k[k.len() - 1 - (b >> 3)] >> (b & 7)) & 1 == 1
    }
    /// Console's lookup: from the root, down the tree by the key's bits while the bit index grows.
    fn dic_find(b: &[u8], dic: usize, key: &str) -> Option<usize> {
        let entry = |i: usize| {
            let e = dic + 8 + 16 * i;
            (
                r32(b, e).cast_signed(),
                usize::from(r16(b, e + 4)),
                usize::from(r16(b, e + 6)),
                pstr(b, r64(b, e + 8) as usize),
            )
        };
        let mut prev = entry(0).0;
        let mut idx = entry(0).1;
        let mut node = entry(idx);
        while prev < node.0 {
            prev = node.0;
            idx = if dic_bit(key, node.0) { node.2 } else { node.1 };
            node = entry(idx);
        }
        (node.3 == key).then_some(idx)
    }
    #[derive(Debug, Clone, PartialEq)]
    enum P {
        I(i32),
        B(bool),
        F(f32),
        S(String),
    }
    fn params(b: &[u8], at: usize) -> BTreeMap<String, P> {
        assert_eq!(b[at], 1, "params are a container");
        let n = usize::from(r16(b, at + 2));
        let dic = r64(b, at + 8) as usize;
        let names: Vec<String> = (1..=n).map(|i| pstr(b, r64(b, dic + 8 + 16 * i + 8) as usize)).collect();
        let mut out = BTreeMap::new();
        for name in names {
            let i = dic_find(b, dic, &name).unwrap_or_else(|| panic!("the param {name} is found by its name"));
            assert!(i >= 1);
            let item = r64(b, at + 16 + 8 * (i - 1)) as usize;
            let v = match b[item] {
                2 => P::I(r32(b, item + 16).cast_signed()),
                3 => P::B(r32(b, item + 16) != 0),
                4 => P::F(f32::from_bits(r32(b, item + 16))),
                _ => P::S(pstr(b, r64(b, item + 16) as usize)),
            };
            out.insert(name, v);
        }
        out
    }
    #[derive(Debug)]
    struct E {
        name: String,
        kind: u8,
        actor: u16,
        verb: u16,
        next: u16,
        params: Option<BTreeMap<String, P>>,
        cases: BTreeMap<u32, u16>,
        forks: Vec<u16>,
        join: u16,
    }
    fn events(b: &[u8]) -> (Vec<E>, u16) {
        let fc = r64(b, r64(b, 0x28) as usize) as usize;
        let n = usize::from(r16(b, fc + 0x16));
        let base = r64(b, fc + 0x30) as usize;
        let entries = r64(b, fc + 0x40) as usize;
        let mut out = Vec::new();
        for i in 0..n {
            let e = base + i * ES;
            let kind = b[e + 8];
            let (a, x, y) = (r16(b, e + 0xa), r16(b, e + 0xc), r16(b, e + 0xe));
            let p = r64(b, e + 0x10) as usize;
            let mut ev = E {
                name: pstr(b, r64(b, e) as usize),
                kind,
                actor: x,
                verb: y,
                next: NONE,
                params: None,
                cases: BTreeMap::new(),
                forks: Vec::new(),
                join: NONE,
            };
            match kind {
                0 => {
                    ev.next = a;
                    ev.params = (p != 0).then(|| params(b, p));
                }
                1 => {
                    ev.params = (p != 0).then(|| params(b, p));
                    let c = r64(b, e + 0x18) as usize;
                    ev.cases = (0..usize::from(a)).map(|k| (r32(b, c + 8 * k), r16(b, c + 8 * k + 4))).collect();
                }
                2 => {
                    ev.forks = (0..usize::from(a)).map(|k| r16(b, p + 2 * k)).collect();
                    ev.join = x;
                }
                _ => ev.next = a,
            }
            out.push(ev);
        }
        (out, r16(b, entries + 0x1c))
    }

    // ---- the patches
    const TARGET: &str = "Event/EventFlow/MadeUp.bfevfl.zs";
    fn patch(flow: &str) -> Patch {
        Patch::parse(format!(r#"{{"target": "{TARGET}", "flow": [{flow}]}}"#).as_bytes()).expect("a flow patch")
    }
    const PATCH_A: &str = r#"
        {"op": "action", "id": "Extra", "actor": "EventSystemActor", "action": "EventWait",
         "params": {"Frames": 30, "IsWaitEnd": true, "Rate": 1.5, "Note": "hi"}, "next": "End1"},
        {"op": "branch", "id": "CheckStart", "before": "Start", "flag": "Test.Flag", "then": "Extra"},
        {"op": "branch", "id": "CheckStart2", "before": "Start", "flag": "Test.Other", "then": "End0"},
        {"op": "branch", "id": "CheckA", "before": "A", "flag": "Test.Flag", "then": "B"},
        {"op": "branch", "id": "CheckJoin", "before": "Join", "flag": "Test.Flag", "then": "End1"},
        {"op": "branch", "id": "CheckEnd0", "before": "End0", "flag": "Test.Flag", "then": "Extra"},
        {"op": "action", "id": "Bad", "actor": "NoSuchActor", "action": "EventWait"},
        {"op": "action", "id": "Bad2", "actor": "EventSystemActor", "action": "NoSuchAction"},
        {"op": "branch", "id": "Bad3", "before": "Nope", "flag": "Test.Flag", "then": "End1"},
        {"op": "action", "id": "Extra", "actor": "EventSystemActor", "action": "EventWait"}"#;
    const PATCH_B: &str = r#"
        {"op": "action", "id": "Extra", "actor": "GameDataActor", "action": "EventTriggerSetGameDataBool",
         "params": {"GameDataName": "B.Flag", "Index": -1, "Value": true}},
        {"op": "branch", "id": "Check", "before": "Start", "flag": "B.Flag", "then": "Extra"}"#;

    fn names(layer: i32) -> String {
        ["", "modA", "modB", "local/sing"][usize::try_from(layer).unwrap()].to_owned()
    }

    #[test]
    fn actions_and_checks_two_mods_in_order_their_params_by_name_and_the_files_pointers() {
        let flow = made_up_flow();
        let (a, b) = (patch(PATCH_A), patch(PATCH_B));
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        let out = apply(&flow, &uses, &names);
        assert_eq!(out.applied, 6 + 2, "the six ops of the first that apply, both of the second");
        let why: Vec<(usize, usize, &str)> = out.failures.iter().map(|f| (f.patch, f.op, f.why.as_str())).collect();
        assert_eq!(why.len(), 4, "{why:?}");
        for (k, (op, text)) in [
            (6, "no actor \"NoSuchActor\""),
            (7, "has no action \"NoSuchAction\""),
            (8, "no event \"Nope\""),
            (9, "the id \"Extra\" is this patch's already"),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(why[k].0 == 0 && why[k].1 == op && why[k].2.contains(text), "op {op} left out: {text} ({why:?})");
        }
        assert!(conflicts(&uses).is_empty(), "flow patches are no conflict");
        let made = out.flow.expect("a flow written");

        let (ev, main) = events(&made);
        let by: BTreeMap<&str, u16> = ev.iter().enumerate().map(|(i, e)| (e.name.as_str(), u16_of(i))).collect();
        let e = |n: &str| &ev[usize::from(by[n])];
        assert_eq!(ev.len(), EVENTS.len() + 6 + 2);
        let x = e("modA.Extra");
        assert_eq!((x.kind, x.actor, x.verb, x.next), (0, 0, 0, by["End1"]), "the new action");
        let want: BTreeMap<String, P> = [
            ("Frames".to_owned(), P::I(30)),
            ("IsWaitEnd".to_owned(), P::B(true)),
            ("Rate".to_owned(), P::F(1.5)),
            ("Note".to_owned(), P::S("hi".to_owned())),
        ]
        .into();
        assert_eq!(x.params.as_ref(), Some(&want), "its params, each found by its name");
        let (c1, c2) = (e("modA.CheckStart"), e("modA.CheckStart2"));
        assert_eq!(main, by["modA.CheckStart"], "the entry point starts at the first check before Start");
        let check: BTreeMap<String, P> =
            [("GameDataName".to_owned(), P::S("Test.Flag".to_owned())), ("Index".to_owned(), P::I(-1))].into();
        assert_eq!((c1.kind, c1.actor, c1.verb), (1, 1, 0), "GameDataActor's EventQueryIsGameDataBool");
        assert_eq!(c1.params.as_ref(), Some(&check));
        // (EventQueryIsGameDataBool answers 0 for a flag that is set, 1 for one that is clear: a check's case 0 is "then")
        assert_eq!(c1.cases, [(0, by["modA.Extra"]), (1, by["modA.CheckStart2"])].into());
        assert_eq!(c2.cases[&1], by["modB.Check"], "the second mod's check is behind the first mod's");
        assert_eq!(e("modB.Check").cases, [(0, by["modB.Extra"]), (1, by["Start"])].into());
        assert_eq!(c2.cases[&0], by["modA.CheckEnd0"], "a check added before End0 later takes a new check's case too");
        assert_eq!(e("Choice").cases, [(0, by["modA.CheckEnd0"]), (1, by["End1"])].into(), "a switch's case");
        assert_eq!(e("Fork").forks, vec![by["modA.CheckA"], by["B"]], "a fork's branch to A goes to its check");
        assert_eq!(e("Fork").join, by["Join"], "a fork's join is never redirected");
        assert_eq!(e("Start").next, by["Fork"], "the game's own events keep their own next");
        let set: BTreeMap<String, P> = [
            ("GameDataName".to_owned(), P::S("B.Flag".to_owned())),
            ("Index".to_owned(), P::I(-1)),
            ("Value".to_owned(), P::B(true)),
        ]
        .into();
        assert_eq!((e("modB.Extra").params.as_ref(), e("modB.Extra").next), (Some(&set), NONE), "its own id first");

        // the file: the made-up flow's bytes kept but where the ops write, its pointers kept and the new ones added
        let (old_at, old_ptrs) = relt(&flow);
        let (new_at, new_ptrs) = relt(&made);
        assert_eq!(r32(&made, 0x1c) as usize, made.len(), "the header's size is the file's");
        assert!(old_ptrs.is_subset(&new_ptrs), "every old pointer kept");
        assert!(new_ptrs.iter().all(|p| p + 8 <= new_at), "none outside the data");
        let fc = r64(&flow, r64(&flow, 0x28) as usize) as usize;
        let mut allowed: BTreeSet<usize> =
            (0x18..0x20).chain(fc + 0x16..fc + 0x18).chain(fc + 0x30..fc + 0x38).collect();
        let entries = r64(&flow, fc + 0x40) as usize;
        let evs = r64(&flow, fc + 0x30) as usize;
        let (cases, forks) = (r64(&flow, evs + 5 * ES + 0x18) as usize, r64(&flow, evs + ES + 0x10) as usize);
        allowed.extend([entries + 0x1c, entries + 0x1d, cases + 4, cases + 5, forks, forks + 1]);
        let changed: Vec<usize> = (0..old_at).filter(|&i| flow[i] != made[i] && !allowed.contains(&i)).collect();
        assert!(
            changed.is_empty(),
            "only the header, the count, the events' pointer and the indices change: {changed:x?}"
        );
        let base = r64(&made, fc + 0x30) as usize;
        for (i, x) in ev.iter().enumerate() {
            let at = base + i * ES;
            assert!(new_ptrs.contains(&at), "the event {}'s name is relocated", x.name);
            if x.kind == 1 {
                assert!(new_ptrs.contains(&(at + 0x18)), "a switch's cases are relocated");
            }
            if x.params.is_some() {
                assert!(new_ptrs.contains(&(at + 0x10)), "the event {}'s params are relocated", x.name);
            }
        }
    }

    #[test]
    fn a_flag_by_a_mods_id_the_patching_mods_own_or_anothers() {
        let p = patch(
            r#"{"op": "branch", "id": "Own", "before": "A", "flag": ":Sung", "then": "B"},
               {"op": "branch", "id": "Other", "before": "End1", "flag": "other/mod:Seen", "then": "B"},
               {"op": "branch", "id": "Bad1", "before": "B", "flag": ":9Sung", "then": "End1"},
               {"op": "branch", "id": "Bad2", "before": "B", "flag": ":", "then": "End1"},
               {"op": "branch", "id": "Bad3", "before": "B", "flag": "a:b:c", "then": "End1"}"#,
        );
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 3 }], &names);
        assert_eq!(out.applied, 2, "{:?}", out.failures);
        assert_eq!(out.failures.iter().map(|f| f.op).collect::<Vec<_>>(), vec![2, 3, 4]);
        assert!(out.failures.iter().all(|f| f.why.contains("names no content flag")), "{:?}", out.failures);
        let (ev, _) = events(&out.flow.unwrap());
        let flag =
            |n: &str| match ev.iter().find(|e| e.name == n).and_then(|e| e.params.as_ref()).map(|p| &p["GameDataName"])
            {
                Some(P::S(s)) => s.clone(),
                other => panic!("{other:?}"),
            };
        assert_eq!(
            flag("local/sing.Own"),
            format!("{}.Sung", crate::plan::word("local/sing")),
            "the patching mod's own"
        );
        assert_eq!(flag("local/sing.Other"), format!("{}.Seen", crate::plan::word("other/mod")), "another mod's");
    }

    #[test]
    fn patch_files_that_are_not_ones_and_a_file_that_is_not_an_event_flow() {
        for (text, why) in [
            (r#"{"op": "insert", "id": "X"}"#, "\"action\""),
            (r#"{"op": "action", "id": "1x", "actor": "A", "action": "B"}"#, "\"id\""),
            (
                r#"{"op": "branch", "id": "X", "before": "A", "flag": "F", "then": "B", "actor": "A"}"#,
                "has no \"actor\"",
            ),
            (r#"{"op": "action", "id": "X", "actor": "A", "action": "B", "params": {"P": {}}}"#, "\"P\""),
        ] {
            let e = Patch::parse(format!(r#"{{"target": "{TARGET}", "flow": [{text}]}}"#).as_bytes()).unwrap_err();
            assert!(e.to_string().contains(why), "{text}: {e}");
        }
        let both = Patch::parse(format!(r#"{{"target": "{TARGET}", "flow": [], "ops": []}}"#).as_bytes()).unwrap_err();
        assert!(both.to_string().contains("one kind of ops"), "{both}");
        let p = patch(PATCH_B);
        let mut not_flow = b"not an event flow at all".to_vec();
        not_flow.resize(104, 0);
        let out = apply(&not_flow, &[PatchUse { patch: &p, layer: 2 }], &names);
        assert!(out.flow.is_none() && out.failures[0].why.contains("not an event flow"), "{:?}", out.failures);
    }

    /// The made-up flow's flowchart, relocation table and one action op of a patch, for the malformed flows below.
    fn tune() -> Patch {
        patch(r#"{"op": "action", "id": "Tune", "actor": "EventSystemActor", "action": "EventWait", "next": "End1"}"#)
    }

    #[test]
    fn a_flow_whose_flowchart_or_pointers_are_past_its_relocation_table_is_refused() {
        // (the writer keeps the bytes before the relocation table and writes into the flowchart: a flow, a mod's own
        // file in the place of the game's, whose flowchart is after the table is refused, not written past its end)
        let p = tune();
        let mut f = made_up_flow();
        let slot = r64(&f, 0x28) as usize;
        let fc = r64(&f, slot) as usize;
        let at = f.len().next_multiple_of(8);
        f.resize(at, 0);
        let copy = f[fc..fc + 0x48].to_vec();
        f.extend_from_slice(&copy);
        w64(&mut f, slot, at as u64);
        let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.flow.is_none(), "not written");
        assert!(out.failures[0].why.contains("before its relocation table"), "{:?}", out.failures);
        // (a pointer the table names past the data: refused too)
        let mut f = made_up_flow();
        let t = r32(&f, HDR_RELT) as usize;
        let n = r32(&f, t + 8) as usize;
        let first = r32(&f, t + 16 + 16) as usize;
        let e = t + 16 + n * 24 + first * 8;
        let base = r32(&f, t + 16 + 8);
        w32(&mut f, e, u32_of(t) - base);
        w32(&mut f, e + 4, 1);
        let out = apply(&f, &[PatchUse { patch: &p, layer: 1 }], &names);
        assert!(out.flow.is_none(), "not written");
        assert!(out.failures[0].why.contains("relocation table"), "{:?}", out.failures);
        // (the made-up flow itself, as it is: written)
        assert!(apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names).flow.is_some());
    }

    #[test]
    fn a_text_param_longer_than_a_flow_holds_is_refused() {
        // (a flow's text is a 16-bit length and its bytes: 65535 bytes at most)
        let op = |n: usize| {
            format!(
                r#"{{"op": "action", "id": "T{n}", "actor": "EventSystemActor", "action": "EventWait", "params": {{"Note": "{}"}}}}"#,
                "x".repeat(n)
            )
        };
        let p = patch(&format!("{}, {}", op(65535), op(65536)));
        let out = apply(&made_up_flow(), &[PatchUse { patch: &p, layer: 1 }], &names);
        assert_eq!(out.applied, 1, "the longest it holds applies: {:?}", out.failures);
        assert_eq!(out.failures.len(), 1);
        assert!(out.failures[0].op == 1 && out.failures[0].why.contains("65535"), "{:?}", out.failures);
        let (ev, _) = events(&out.flow.unwrap());
        match ev.iter().find(|e| e.name == "modA.T65535").and_then(|e| e.params.as_ref()).map(|p| &p["Note"]) {
            Some(P::S(s)) => assert_eq!(s.len(), 65535, "written whole, its length its own"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_output_past_the_largest_flow_is_refused() {
        let mut o = Out { b: Vec::new(), ptrs: Vec::new(), texts: Vec::new() };
        assert!(o.room(100).is_ok());
        assert!(o.room(MAX).is_err(), "a growth past the largest flow is refused");
        assert_eq!(o.b.len(), 100, "and the output is as it was");
    }

    #[test]
    fn the_dic_finds_every_name_of_many() {
        let keys: Vec<String> = (0..32).map(|i| format!("Param{i}")).collect();
        let ps: Vec<(String, Param)> =
            keys.iter().enumerate().map(|(i, k)| (k.clone(), Param::Int(i32::try_from(i).unwrap()))).collect();
        let mut o = Out { b: vec![0; 8], ptrs: Vec::new(), texts: Vec::new() };
        let at = write_container(&mut o, &ps).ok().unwrap();
        for (slot, s) in std::mem::take(&mut o.texts) {
            let t = o.room(2 + s.len() + 1).ok().unwrap();
            w16(&mut o.b, t, u16_of(s.len()));
            o.b[t + 2..t + 2 + s.len()].copy_from_slice(&s);
            w64(&mut o.b, slot, t as u64);
        }
        let got = params(&o.b, at);
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(got[k], P::I(i32::try_from(i).unwrap()), "{k} by its name");
        }
    }
}
