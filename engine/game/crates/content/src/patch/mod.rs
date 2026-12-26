//! Typed patches: what a mod's `patches/` folder (and the content stage) says to change in the game's BYML files, read
//! strictly and applied. Ported from `host/mod_patch.c/h`; docs/modding/files.md is the mod author's guide.
//!
//! A patch file is one JSON object (UTF-8, under [`MAX`] bytes):
//!
//! ```json
//! { "target": "Component/EnemyParam/Octorok.game__component__EnemyParam.bgyml",
//!   "ops": [ { "op": "set", "path": "Life", "value": 12 },
//!            { "op": "set", "path": "Speed", "value": 1.5, "type": "float" },
//!            { "op": "add", "path": "Drops/-", "value": { "Name": "Rupee", "Count": 1 } },
//!            { "op": "remove", "path": "Unused" } ] }
//! ```
//!
//! `"target"` is a BYML file: a RomFS path, or a path inside the packs. `"ops"` apply in their order. A path names a
//! node from the document's root, its parts between `/` (a leading `/` allowed; `~1` is a `/` and `~0` a `~` inside a
//! part, as in a JSON pointer): a dictionary's key, an array's index, a hash map's key as a number (`0x...` or decimal).
//!
//! - `set`: the node at the path takes the value. A scalar keeps its type unless `"type"` names one.
//! - `add`: the value is put in at the path: under a new key of a dictionary or hash map, or into an array before the
//!   index (`-`: at its end).
//! - `remove`: the node at the path is taken out.
//!
//! `"type"` names a value's type where it is not the node's or not plain from the JSON: bool, int (32-bit), uint,
//! float, int64, uint64, double, string, null. Without it a new value is: a JSON whole number an int (an int64 past 32
//! bits, a uint64 past that), another number a float, a string a string, true/false a bool, null a null, an array an
//! array, an object a dictionary. Other keys of the file or of an op are an error, except `"description"` and keys
//! starting with `$`.
//!
//! Five more kinds, each a file with its own key in place of `"ops"` (one kind a file):
//!
//! - `"rows"`: rows of a data table by its key column (`"column"`, `"__RowId"` when left out): `add` (from `"value"`, the
//!   whole row, or `"from"`, a copy of another row, then `"set"`: an object of path: value inside the row), `set`
//!   (`"path"` inside the row of `"key"`), `remove`.
//! - `"placements"`: actors placed in a map's file, by their 64-bit `"hash"` written `"0x..."`: `add` appends `"value"`
//!   with its Hash and Phive/Placement/ID set to the hash; `set` changes `"path"` inside the placement; `remove`. A
//!   `set` with `"rail"` (a rail's hash) in place of a path and value makes the placement follow that rail of the file:
//!   its `Rails` names the rail (in place of one of the same kind it named) and its `MoveRadius` reaches it. A `set`
//!   with `"connection"` (a placement's hash) links it to that placement of the file the same way: its `Links` leads there
//!   (in place of its connection to a placement of the same actor), and its `MoveRadius` reaches it.
//! - `"rails"`: a map's rails (the paths its actors follow), by their 64-bit `"hash"`: `add` appends `"value"` with its
//!   Hash set and every number of the game's type (a point's `Hash` a uint64, written `"0x..."` or as a number; its
//!   `Translate`, `Control0`, `Control1`, `Rotate` and distances floats); `set` changes `"path"` inside the rail;
//!   `remove`.
//! - `"texts"`: entries of a message file inside a text archive, by `"label"`: `"file"` names the member; `set` gives the
//!   label `"text"`, `remove` takes it out; `"create": true` makes the file when the archive lacks it. Applied by
//!   [`crate::text`], not here.
//! - `"flags"`: new flags in the game's flag list (only `add`): `"name"`, `"kind"` (bool, int, float, uint, enum, string,
//!   bool64), `"default"`, `"values"` (an enum's names), `"reset"`; a bool64 is a saved flag (`"saved": true`) named by
//!   its 64-bit key. See [`FlagKind`] and the C header's long comment, kept in docs/modding/files.md.
//!
//! - `"flow"`: new events in an event flow (`Event/EventFlow/<name>.bfevfl.zs`), by the flow's own event names:
//!   `action` (`"id"`, `"actor"`, `"action"`, `"params"`, `"next"`) and `branch` (`"id"`, `"before"`, `"flag"`,
//!   `"then"`). Applied by [`crate::evfl`], not here; flow patches never conflict.
//!
//! Each op of the keyed kinds has a path for conflicts and the log: the key (escaped as a JSON pointer's part), then the
//! op's own path inside the row or placement. So two mods setting one row's field to different values conflict as two
//! keys do.
//!
//! **JSON.** The file is checked by [`strict_json`] (the C's rules, limits and wording, by
//! [`strict_json::Rules::CONTENT`]), then read once more to keep how each number was written (the `value` module).
//! The C's reader refused a number written with 512 characters or more (taken here); a whole number past 64 bits, or `-0`, reads as
//! a float here where the C took it for a whole number (and then refused it as not fitting).

mod apply;
mod parse;
pub(crate) mod value;

pub use apply::apply;

use crate::json::Json;

/// Bytes of a patch file: it must be shorter than this.
pub const MAX: usize = 1 << 20;
/// Ops in one file, at most.
pub const OPS: usize = 10000;
/// Arrays and objects inside each other, at most.
pub const DEPTH: usize = 64;
/// Parts of one path, at most.
pub const PARTS: usize = 64;
/// A row's key, a label or a flag's name: shorter than this many bytes.
pub const KEY_MAX: usize = 256;
/// An enum flag's names, at most.
pub const FLAG_VALUES: usize = 512;
/// A string flag's bytes, its NUL included: its text is shorter.
pub const FLAG_TEXT: usize = 64;

/// What an op does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    /// The node at the path takes the value.
    Set,
    /// The value is put in at the path.
    Add,
    /// The node at the path is taken out.
    Remove,
}

/// Which kind of patch a file is: the key its ops are under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchKind {
    /// `"ops"`: parameter keys by path.
    Keys,
    /// `"rows"`: a table's rows by key.
    Rows,
    /// `"placements"`: a map's placements by hash.
    Placements,
    /// `"texts"`: a message file's labels.
    Texts,
    /// `"flags"`: new entries of the game's flag list.
    Flags,
    /// `"rails"`: a map's rails by hash.
    Rails,
    /// `"flow"`: new events in an event flow, by its events' names ([`crate::evfl`]).
    Flow,
}

impl PatchKind {
    /// The file's key of the kind ("ops", "rows" ...).
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            PatchKind::Keys => "ops",
            PatchKind::Rows => "rows",
            PatchKind::Placements => "placements",
            PatchKind::Texts => "texts",
            PatchKind::Flags => "flags",
            PatchKind::Rails => "rails",
            PatchKind::Flow => "flow",
        }
    }
}

/// A flag's kind, each the list of the game's flag list it goes into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagKind {
    /// `Bool`.
    Bool,
    /// `Int`.
    Int,
    /// `Float`.
    Float,
    /// `UInt`.
    UInt,
    /// `Enum`.
    Enum,
    /// `String64`.
    String,
    /// `Bool64bitKey`: a saved flag, named by its 64-bit key.
    Bool64,
}

impl FlagKind {
    const ALL: [FlagKind; 7] = [
        FlagKind::Bool,
        FlagKind::Int,
        FlagKind::Float,
        FlagKind::UInt,
        FlagKind::Enum,
        FlagKind::String,
        FlagKind::Bool64,
    ];

    /// The list of the flag list it goes into ("Bool", "String64", "Bool64bitKey" ...).
    #[must_use]
    pub fn list(self) -> &'static str {
        match self {
            FlagKind::Bool => "Bool",
            FlagKind::Int => "Int",
            FlagKind::Float => "Float",
            FlagKind::UInt => "UInt",
            FlagKind::Enum => "Enum",
            FlagKind::String => "String64",
            FlagKind::Bool64 => "Bool64bitKey",
        }
    }
    /// Its name as a patch writes it ("bool", "string", "bool64" ...).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            FlagKind::Bool => "bool",
            FlagKind::Int => "int",
            FlagKind::Float => "float",
            FlagKind::UInt => "uint",
            FlagKind::Enum => "enum",
            FlagKind::String => "string",
            FlagKind::Bool64 => "bool64",
        }
    }
    /// The kind of a name as a patch writes it.
    #[must_use]
    pub fn from_name(name: &str) -> Option<FlagKind> {
        FlagKind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// One op of a patch.
#[derive(Debug, Clone)]
pub struct PatchOp {
    /// What it does.
    pub op: OpKind,
    /// Its path as written (for a keyed kind: the key escaped, then its path inside), for the log and conflicts.
    pub path: String,
    /// The path's parts, unescaped (a keyed kind's first part is its key).
    pub parts: Vec<String>,
    /// Its value: a set's or add's; a row add's `"set"` object when it copies; a texts set's text; a flag op's whole
    /// object. `None` for a remove.
    pub value: Option<Json>,
    /// The BYML type ([`crate::byml::kind`]) its `"type"` names.
    pub value_type: Option<u8>,
    /// A flag op's kind.
    pub flag: Option<FlagKind>,
    /// A row's key, the placement's or rail's hash as `"0x"` and 16 hex digits, a text's label, a flag's name; `None`
    /// for keys.
    pub key: Option<String>,
    /// A placement's or rail's hash; a flag's: its name's hash, or a bool64's key.
    pub hash: u64,
    /// A placements set's `"rail"`: the rail of the file the placement follows from now on.
    pub rail: Option<u64>,
    /// A placements set's `"connection"`: the placement of the file this one is linked to from now on.
    pub connection: Option<u64>,
    /// A row add's row copied.
    pub from: Option<String>,
    /// The value with its numbers as written, what applying reads.
    pub(crate) raw: Option<value::Value>,
}

impl PatchOp {
    /// A texts op made directly, as [`Patch::parse`] makes one from `{"op": "set", "label": .., "text": ..}` (a set)
    /// or `{"op": "remove", "label": ..}`: for code that applies a text without a patch file, and for tests. The label
    /// is not checked here; [`crate::text::apply`] checks the text as it applies.
    #[must_use]
    pub fn text(op: OpKind, label: &str, text: Option<&str>) -> PatchOp {
        PatchOp {
            op,
            path: label.replace('~', "~0").replace('/', "~1"),
            parts: vec![label.to_owned()],
            value: text.map(|t| Json::String(t.to_owned())),
            value_type: None,
            flag: None,
            key: Some(label.to_owned()),
            hash: 0,
            rail: None,
            connection: None,
            from: None,
            raw: None,
        }
    }
}

/// A patch file read.
#[derive(Debug, Clone)]
pub struct Patch {
    /// The file it changes.
    pub target: String,
    /// Its ops, in order.
    pub ops: Vec<PatchOp>,
    /// Its kind.
    pub kind: PatchKind,
    /// A rows patch's key column.
    pub column: Option<String>,
    /// A texts patch's message file inside the archive.
    pub file: Option<String>,
    /// A texts patch's `"create"`: the message file made when the archive lacks it.
    pub create: bool,
    /// A texts patch's `"replace"`: its sets change only labels the file has (a label it lacks is an op that does not
    /// apply, not a label added). A mod's game language's texts are these (docs/modding/i18n.md#game-languages).
    pub replace: bool,
}

/// Why a patch file is refused. Each message is the C's: where (a line of the file, or the op's number), then what.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatchError {
    /// The file is [`MAX`] bytes or more.
    #[error("line 1: the file is over {max} bytes")]
    TooLarge {
        /// The limit.
        max: usize,
    },
    /// The text is not JSON by [`strict_json::Rules::CONTENT`].
    #[error("line {line}: {message}")]
    Json {
        /// Where.
        line: usize,
        /// What is wrong.
        message: String,
    },
    /// The file's object is not a patch (a key, the target, the ops' array...).
    #[error("line {line}: {why}")]
    File {
        /// The file's last line, where the C's reader stood.
        line: usize,
        /// What is wrong.
        why: String,
    },
    /// One op is wrong.
    #[error("op {op}: {why}")]
    Op {
        /// Its number, from 1.
        op: usize,
        /// What is wrong.
        why: String,
    },
}

impl PatchError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            PatchError::TooLarge { .. } => "patch.too_large",
            PatchError::Json { .. } => "patch.json",
            PatchError::File { .. } => "patch.file",
            PatchError::Op { .. } => "patch.op",
        }
    }
}

impl Patch {
    /// A patch file read: its target, kind and ops, every rule checked.
    pub fn parse(text: &[u8]) -> Result<Patch, PatchError> {
        parse::parse(text)
    }

    /// The last op whose path is `path`, or one inside it, or one it is inside (by their text, `/` between parts):
    /// its index. What a conflict's path is, for which patch's value is used in the end.
    #[must_use]
    pub fn touches(&self, path: &str) -> Option<usize> {
        self.ops.iter().rposition(|o| path_over(&o.path, path) || path_over(path, &o.path))
    }
}

/// `a` is `b`, or one of `b`'s parents (by text).
fn path_over(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim_start_matches('/'), b.trim_start_matches('/'));
    b.strip_prefix(a).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// A patch file read and let go: `Ok` when it is one.
pub fn check(text: &[u8]) -> Result<(), PatchError> {
    Patch::parse(text).map(|_| ())
}

/// The saved flags (kind bool64) of a patch file: how many, 0 when it is not one.
#[must_use]
pub fn saved_flags(text: &[u8]) -> usize {
    match Patch::parse(text) {
        Ok(p) if p.kind == PatchKind::Flags => p.ops.iter().filter(|o| o.flag == Some(FlagKind::Bool64)).count(),
        _ => 0,
    }
}

/// A target's patch in the layers' order (the mod lowest in the list last: its ops win).
#[derive(Debug, Clone, Copy)]
pub struct PatchUse<'a> {
    /// The patch.
    pub patch: &'a Patch,
    /// Its mod's layer.
    pub layer: i32,
}

/// An op that did not apply.
#[derive(Debug, Clone, PartialEq)]
pub struct OpFailure {
    /// Its patch: the index into the uses given.
    pub patch: usize,
    /// Its index among the patch's ops.
    pub op: usize,
    /// Why, in the C's words.
    pub why: String,
}

/// What applying the uses did.
#[derive(Debug, Default)]
pub struct Applied {
    /// The ops applied.
    pub applied: usize,
    /// The ops that did not apply, in order.
    pub failures: Vec<OpFailure>,
}

/// A conflict between two uses: an op of a later use that writes where an op of an earlier use of another layer
/// wrote (the same path, or one inside the other) to another effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// The shorter of the two ops' paths.
    pub path: String,
    /// The earlier use (whose write is lost).
    pub loser: usize,
    /// The later use (whose write wins).
    pub winner: usize,
}

/// Ops compared at most, over all pairs: patches larger than that are not compared further.
const CONFLICT_CHECKS: u64 = 4_000_000;

/// The conflicts among `uses`, once a path and pair. Two adds at an array's end (`-`) both apply and are no conflict;
/// the same set twice is none. Read from the ops alone, so it needs no document.
#[must_use]
pub fn conflicts(uses: &[PatchUse<'_>]) -> Vec<Conflict> {
    let mut out: Vec<Conflict> = Vec::new();
    let mut checks = 0u64;
    for j in 1..uses.len() {
        for i in 0..j {
            if uses[i].layer == uses[j].layer {
                continue;
            }
            let (a, b) = (uses[i].patch, uses[j].patch);
            // (flow patches never conflict: each mod's new events are its own, named after it)
            if a.kind == PatchKind::Flow
                || a.kind != b.kind
                || matches!((&a.file, &b.file), (Some(x), Some(y)) if x != y)
            {
                continue;
            }
            for oa in &a.ops {
                for ob in &b.ops {
                    checks += 1;
                    if checks > CONFLICT_CHECKS {
                        return out;
                    }
                    if !prefix_of(oa, ob) && !prefix_of(ob, oa) {
                        continue;
                    }
                    // (two appends to one array: both apply)
                    if oa.op == OpKind::Add && ob.op == OpKind::Add && oa.parts.len() == ob.parts.len() && appends(oa) {
                        continue;
                    }
                    if same_effect(oa, ob) {
                        continue;
                    }
                    let path = if oa.parts.len() <= ob.parts.len() { &oa.path } else { &ob.path };
                    if out.iter().any(|c| c.loser == i && c.winner == j && &c.path == path) {
                        continue;
                    }
                    out.push(Conflict { path: path.clone(), loser: i, winner: j });
                }
            }
        }
    }
    out
}

/// `a`'s path is `b`'s or one of its parents.
fn prefix_of(a: &PatchOp, b: &PatchOp) -> bool {
    a.parts.len() <= b.parts.len() && a.parts.iter().zip(&b.parts).all(|(x, y)| x == y)
}

/// An add at an array's end (a keys op whose last part is `-`).
fn appends(o: &PatchOp) -> bool {
    o.op == OpKind::Add && o.key.is_none() && o.parts.last().is_some_and(|p| p == "-")
}

fn same_effect(a: &PatchOp, b: &PatchOp) -> bool {
    if a.parts.len() != b.parts.len() || !prefix_of(a, b) || a.op != b.op {
        return false;
    }
    if a.op == OpKind::Remove || appends(a) {
        return true;
    }
    a.from == b.from && a.value_type == b.value_type && a.flag == b.flag && a.raw == b.raw
}

/// A relative change of a number, as the content stage's components give one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Relative {
    /// `{"$add": x}`: the value plus x.
    Add(f64),
    /// `{"$mul": x}`: the value times x.
    Mul(f64),
}

/// `j` as a relative change (`{"$add": x}` or `{"$mul": x}`, a number), `None` when it is not one.
#[must_use]
pub fn relative(j: &Json) -> Option<Relative> {
    let [(key, Json::Number(x))] = j.as_object()? else { return None };
    match key.as_str() {
        "$add" => Some(Relative::Add(*x)),
        "$mul" => Some(Relative::Mul(*x)),
        _ => None,
    }
}

/// The hash the game names a flag by: MurmurHash3 x86 32, seed 0, of the name's bytes.
#[must_use]
pub fn flag_hash(name: &[u8]) -> u32 {
    const C1: u32 = 0xcc9e_2d51;
    const C2: u32 = 0x1b87_3593;
    let mix = |k: u32| k.wrapping_mul(C1).rotate_left(15).wrapping_mul(C2);
    let mut h = 0u32;
    let (chunks, tail) = name.as_chunks::<4>();
    for &c in chunks {
        h ^= mix(u32::from_le_bytes(c));
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xe654_6b64);
    }
    if !tail.is_empty() {
        let k = tail.iter().rev().fold(0u32, |k, &b| k << 8 | u32::from(b));
        h ^= mix(k);
    }
    h ^= name.len() as u32;
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

/// A row's key, a label or a name checked: no control character, 1 to `cap - 1` bytes.
#[must_use]
pub fn name_ok(s: &str, cap: usize) -> bool {
    !s.is_empty() && s.len() < cap && !s.bytes().any(|c| c < 0x20 || c == 0x7F)
}

/// A short name for a target in the log and the Mods tab: its file name up to its first `.` ("Octorok").
#[must_use]
pub fn short_name(target: &str) -> String {
    let leaf = target.rsplit('/').next().unwrap_or(target);
    match leaf.find('.') {
        Some(0) | None => leaf.to_owned(),
        Some(n) => leaf[..n].to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_flags_as_the_game() {
        assert_eq!(flag_hash(b"PlayerStatus.Life"), 0x31ab_5580);
        assert_eq!(flag_hash(b""), 0);
    }

    #[test]
    fn names_and_short_names() {
        assert!(name_ok("Obj_New", KEY_MAX));
        assert!(!name_ok("", KEY_MAX));
        assert!(!name_ok("a\tb", KEY_MAX));
        assert!(!name_ok(&"x".repeat(KEY_MAX), KEY_MAX));
        assert_eq!(short_name("Component/EnemyParam/Octorok.game__component__EnemyParam.bgyml"), "Octorok");
        assert_eq!(short_name("a/.hidden"), ".hidden");
        assert_eq!(FlagKind::from_name("string").map(FlagKind::list), Some("String64"));
        assert_eq!(FlagKind::from_name("bool64").map(FlagKind::list), Some("Bool64bitKey"));
        assert_eq!(FlagKind::from_name("Bool"), None);
    }

    #[test]
    fn relative_changes() {
        let j = |s: &str| crate::json::parse(s.as_bytes()).unwrap();
        assert_eq!(relative(&j(r#"{"$add": 2}"#)), Some(Relative::Add(2.0)));
        assert_eq!(relative(&j(r#"{"$mul": 0.5}"#)), Some(Relative::Mul(0.5)));
        assert_eq!(relative(&j(r#"{"$mul": "x"}"#)), None);
        assert_eq!(relative(&j(r#"{"$add": 1, "$mul": 2}"#)), None);
        assert_eq!(relative(&j("3")), None);
    }

    fn patch(text: &str) -> Patch {
        Patch::parse(text.as_bytes()).unwrap()
    }

    #[test]
    fn touches_finds_the_last_op_over_a_path() {
        let p = patch(
            r#"{"target": "a.byml", "ops": [{"op": "set", "path": "A/B", "value": 1}, {"op": "set", "path": "/C", "value": 2}]}"#,
        );
        assert_eq!(p.touches("A"), Some(0));
        assert_eq!(p.touches("A/B/C"), Some(0));
        assert_eq!(p.touches("C"), Some(1));
        assert_eq!(p.touches("AB"), None);
    }

    #[test]
    fn conflicts_between_layers() {
        let a = patch(
            r#"{"target": "t.byml", "ops": [{"op": "set", "path": "Life", "value": 1},
            {"op": "add", "path": "Drops/-", "value": 1}, {"op": "set", "path": "Same", "value": 3}]}"#,
        );
        let b = patch(
            r#"{"target": "t.byml", "ops": [{"op": "set", "path": "Life", "value": 2},
            {"op": "add", "path": "Drops/-", "value": 2}, {"op": "set", "path": "Same", "value": 3},
            {"op": "set", "path": "Life/X", "value": 4}]}"#,
        );
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        assert_eq!(conflicts(&uses), [Conflict { path: "Life".to_owned(), loser: 0, winner: 1 }]);
        let one_layer = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 1 }];
        assert!(conflicts(&one_layer).is_empty());
        // (1 and 1.0 are not the same value: one makes an int, the other a float)
        let c = patch(r#"{"target": "t.byml", "ops": [{"op": "set", "path": "Same", "value": 3.0}]}"#);
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &c, layer: 2 }];
        assert_eq!(conflicts(&uses).len(), 1);
    }

    #[test]
    fn saved_flags_counts_bool64s() {
        let t = br#"{"target": "GameData/GameDataList.Product.1.byml.zs", "flags": [
            {"op": "add", "name": "0x1a2b3c4d5e6f7081", "kind": "bool64", "saved": true},
            {"op": "add", "name": "M1.X", "kind": "bool"}]}"#;
        assert_eq!(saved_flags(t), 1);
        assert_eq!(saved_flags(b"{"), 0);
        assert!(check(t).is_ok());
    }
}
