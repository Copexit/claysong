//! Applying patches to a BYML document: the keys' ops by path, a table's rows, a map's placements and rails and the
//! flag list's new entries (`host/mod_patch.c`'s `mod_patch_apply` and the `apply_*` functions). A texts patch's ops
//! apply to a text archive instead ([`crate::text`]): here each fails. Every reason is the C's (the rails' are new).

use super::parse::{POINT_NUMBERS, POINT_VECTORS, hash_text, split_path};
use super::value::{Num, Value};
use super::{Applied, FLAG_TEXT, FlagKind, OpFailure, OpKind, Patch, PatchKind, PatchOp, PatchUse, flag_hash};
use crate::byml::{Dict, Document, Node, kind};

/// Why one op did not apply.
type Why = &'static str;

const NOT_IN: Why = "its path is not in the document";
const THROUGH: Why = "its path goes through a value that is not a container";
const WRONG: Why = "the value is not of the node's type (or the one \"type\" names)";
const NO_ROW: Why = "the table has no row of that key";
const NO_PLACEMENT: Why = "the file has no placement of that hash";
const NO_RAIL: Why = "the file has no rail of that hash";

/// The ops of `uses` applied to `doc`, in order. An op that does not apply (its path is not there, a value that does
/// not fit) is left out, and said in [`Applied::failures`].
pub fn apply(doc: &mut Document, uses: &[PatchUse<'_>]) -> Applied {
    let mut out = Applied::default();
    for (u, used) in uses.iter().enumerate() {
        for (k, op) in used.patch.ops.iter().enumerate() {
            match apply_op(doc, used.patch, op) {
                Ok(()) => out.applied += 1,
                Err(why) => out.failures.push(OpFailure { patch: u, op: k, why: why.to_owned() }),
            }
        }
    }
    out
}

fn apply_op(doc: &mut Document, p: &Patch, op: &PatchOp) -> Result<(), Why> {
    match p.kind {
        PatchKind::Rows => apply_row(doc, p, op),
        PatchKind::Placements => apply_place(doc, op),
        PatchKind::Texts => Err("a text's op applies to a text archive, not to BYML"),
        PatchKind::Flow => Err("a flow's op applies to an event flow, not to BYML"),
        PatchKind::Flags => apply_flag(doc, op),
        PatchKind::Rails => apply_rail(doc, op),
        PatchKind::Keys => {
            let root = doc.root.as_mut().ok_or("the document is empty")?;
            apply_at(root, op.op, &op.parts, op.raw.as_ref(), op.value_type)
        }
    }
}

// ---- paths

/// An array's index: digits (no leading 0), at most 9 of them, at most `end`.
fn index_of(part: &str, end: usize) -> Option<usize> {
    let b = part.as_bytes();
    if b.is_empty() || b.len() > 9 || !b.iter().all(u8::is_ascii_digit) || (b[0] == b'0' && b.len() > 1) {
        return None;
    }
    part.parse::<usize>().ok().filter(|&v| v <= end)
}

/// A hash map's key: `0x` and hex digits, or decimal digits.
///
/// (The C read it with `strtoull`, which took a number past 64 bits as 2^64 - 1 and skipped leading tabs and line
/// breaks; such a part names no key here.)
fn hash_of(part: &str) -> Option<u64> {
    if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        if hex.is_empty() || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        return u64::from_str_radix(hex, 16).ok();
    }
    if part.is_empty() || !part.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

/// The place of `c`'s child named by `part`.
fn child_at(c: &Node, part: &str) -> Option<usize> {
    match c {
        Node::Dict(d) => d.position(part),
        Node::Array(v) => v.len().checked_sub(1).and_then(|end| index_of(part, end)),
        Node::Hash32(h) | Node::Hash64(h) => hash_of(part).and_then(|k| h.position(k)),
        _ => None,
    }
}

// ---- values

/// The type a new value takes from its JSON.
fn infer(v: &Value) -> u8 {
    match v {
        Value::Null => kind::NULL,
        Value::Bool(_) => kind::BOOL,
        Value::Str(_) => kind::STRING,
        Value::Arr(_) => kind::ARRAY,
        Value::Obj(_) => kind::DICT,
        Value::Num(Num { int: None, .. }) => kind::FLOAT,
        Value::Num(Num { int: Some((neg, mag)), .. }) => {
            if (*neg && *mag <= 0x8000_0000) || (!*neg && *mag <= 0x7FFF_FFFF) {
                kind::INT
            } else if (*neg && *mag <= 0x8000_0000_0000_0000) || (!*neg && *mag <= 0x7FFF_FFFF_FFFF_FFFF) {
                kind::INT64
            } else {
                kind::UINT64
            }
        }
    }
}

/// A whole number within `[-neg_max, pos_max]`, as its two's complement bits. A number written as a fraction counts
/// by its value (12.0, 1e3).
fn integer(n: &Num, neg_max: u64, pos_max: u64) -> Option<u64> {
    let (neg, mag) = match n.int {
        Some(x) => x,
        None => {
            let a = n.value.abs();
            if a >= 18_446_744_073_709_551_616.0 || a.fract() != 0.0 {
                return None;
            }
            (n.value < 0.0, a as u64)
        }
    };
    if (neg && mag > neg_max) || (!neg && mag > pos_max) {
        return None;
    }
    Some(if neg { mag.wrapping_neg() } else { mag })
}

/// A JSON value as a node of type `ty`.
fn convert(v: &Value, ty: u8) -> Result<Node, Why> {
    Ok(match (ty, v) {
        (kind::NULL, Value::Null) => Node::Null,
        (kind::BOOL, Value::Bool(b)) => Node::Bool(*b),
        (kind::INT | kind::UINT | kind::INT64 | kind::UINT64, Value::Num(n)) => {
            let (neg_max, pos_max) = match ty {
                kind::INT => (0x8000_0000, 0x7FFF_FFFF),
                kind::UINT => (0, 0xFFFF_FFFF),
                kind::INT64 => (0x8000_0000_0000_0000, 0x7FFF_FFFF_FFFF_FFFF),
                _ => (0, u64::MAX),
            };
            let bits = integer(n, neg_max, pos_max).ok_or("the number does not fit the value's type")?;
            match ty {
                kind::INT => Node::Int(bits as u32 as i32),
                kind::UINT => Node::UInt(bits as u32),
                kind::INT64 => Node::Int64(bits as i64),
                _ => Node::UInt64(bits),
            }
        }
        (kind::FLOAT, Value::Num(n)) => {
            if n.value.abs() > f64::from(f32::MAX) {
                return Err("the number does not fit a float");
            }
            Node::Float(n.value as f32)
        }
        (kind::DOUBLE, Value::Num(n)) => Node::Double(n.value),
        (kind::STRING, Value::Str(s)) => Node::string(s),
        (kind::ARRAY, Value::Arr(items)) => {
            Node::Array(items.iter().map(|x| convert(x, infer(x))).collect::<Result<_, _>>()?)
        }
        (kind::DICT, Value::Obj(members)) => {
            let mut d = Dict::new();
            for (k, x) in members {
                d.insert(k.as_bytes(), convert(x, infer(x))?);
            }
            Node::Dict(d)
        }
        _ => return Err(WRONG),
    })
}

/// A keys op at `root`: `kind` of `parts` with `value`, of type `ty` when `"type"` named one.
fn apply_at(root: &mut Node, op: OpKind, parts: &[String], value: Option<&Value>, ty: Option<u8>) -> Result<(), Why> {
    let Some((last, through)) = parts.split_last() else { return Err(NOT_IN) };
    let mut parent = root;
    for part in through {
        let at = child_at(parent, part).ok_or(NOT_IN)?;
        parent = parent.child_mut(at).ok_or(NOT_IN)?;
        if !parent.is_container() {
            return Err(THROUGH);
        }
    }
    if !parent.is_container() {
        return Err(THROUGH);
    }
    let at = child_at(parent, last);
    match op {
        OpKind::Remove => {
            parent.remove_at(at.ok_or(NOT_IN)?);
            Ok(())
        }
        OpKind::Set => {
            let at = at.ok_or("its path is not in the document (add makes a new key)")?;
            let value = value.ok_or(WRONG)?;
            let slot = parent.child_mut(at).ok_or(NOT_IN)?;
            // (a scalar keeps its type, unless "type" names one or the value is a container)
            let ty = ty.unwrap_or_else(|| {
                if !slot.is_container() && !matches!(value, Value::Arr(_) | Value::Obj(_)) {
                    slot.kind()
                } else {
                    infer(value)
                }
            });
            *slot = convert(value, ty)?;
            Ok(())
        }
        OpKind::Add => {
            let value = value.ok_or(WRONG)?;
            enum Place {
                Key,
                Index(Option<usize>),
                Hash(u64),
            }
            let place = match parent {
                Node::Dict(_) => {
                    if at.is_some() {
                        return Err("its key is in the document already (set changes it)");
                    }
                    Place::Key
                }
                Node::Array(v) => {
                    if last == "-" {
                        Place::Index(None)
                    } else {
                        Place::Index(Some(
                            index_of(last, v.len()).ok_or("its index is not one of the array's, nor \"-\"")?,
                        ))
                    }
                }
                Node::Hash32(_) | Node::Hash64(_) => {
                    let h = hash_of(last).ok_or("its key is not a hash this map takes")?;
                    if matches!(parent, Node::Hash32(_)) && h > 0xFFFF_FFFF {
                        return Err("its key is not a hash this map takes");
                    }
                    if at.is_some() {
                        return Err("its key is in the document already (set changes it)");
                    }
                    Place::Hash(h)
                }
                _ => return Err("its parent is not a container"),
            };
            let now = convert(value, ty.unwrap_or_else(|| infer(value)))?;
            match (parent, place) {
                (Node::Dict(d), Place::Key) => {
                    d.insert(last.as_bytes(), now);
                }
                (Node::Array(v), Place::Index(i)) => v.insert(i.unwrap_or(v.len()), now),
                (Node::Hash32(h) | Node::Hash64(h), Place::Hash(k)) => {
                    h.insert(k, now);
                }
                _ => return Err("its parent is not a container"),
            }
            Ok(())
        }
    }
}

// ---- rows: the root an array of dictionaries, sorted by the key column

fn row_key<'n>(row: &'n Node, column: &str) -> Option<&'n [u8]> {
    row.get(column)?.as_bytes()
}

fn row_find(table: &[Node], column: &str, key: &str) -> Option<usize> {
    table.iter().position(|r| row_key(r, column) == Some(key.as_bytes()))
}

fn apply_row(doc: &mut Document, p: &Patch, op: &PatchOp) -> Result<(), Why> {
    let table = doc.root.as_mut().and_then(Node::as_array_mut).ok_or("the file is not a table (an array of rows)")?;
    let column = p.column.as_deref().unwrap_or("__RowId");
    let key = op.key.as_deref().unwrap_or_default();
    let at = row_find(table, column, key);
    match op.op {
        OpKind::Remove => {
            table.remove(at.ok_or(NO_ROW)?);
            return Ok(());
        }
        OpKind::Set => {
            let at = at.ok_or(NO_ROW)?;
            if op.parts.len() == 2 && op.parts[1] == column {
                return Err("a row's key is not set (add a row of the new key)");
            }
            return apply_at(&mut table[at], OpKind::Set, &op.parts[1..], op.raw.as_ref(), op.value_type);
        }
        OpKind::Add => {}
    }
    if at.is_some() {
        return Err("the table has a row of that key already (set changes it)");
    }
    let mut row = if let Some(from) = &op.from {
        let src = row_find(table, column, from).ok_or("the table has no row of the key it copies")?;
        let mut row = table[src].clone();
        // (a copied row's ActorName that names the row it copies names the new one)
        if let Some(name) = row.get_mut("ActorName")
            && name.as_bytes() == Some(from.as_bytes())
        {
            *name = Node::string(key);
        }
        // (each path of "set": set where the row has it, else added; no "set": the copy as it is)
        if let Some(Value::Obj(set)) = &op.raw {
            for (path, v) in set {
                let parts = split_path(path).map_err(|_| "out of memory")?;
                if apply_at(&mut row, OpKind::Set, &parts, Some(v), None).is_err() {
                    apply_at(&mut row, OpKind::Add, &parts, Some(v), None)?;
                }
            }
        }
        row
    } else {
        convert(op.raw.as_ref().ok_or(WRONG)?, kind::DICT)?
    };
    // (its key column: the op's key)
    if let Some(d) = row.as_dict_mut() {
        d.set(column.as_bytes(), Node::string(key));
    }
    // (its sorted place: before the first row whose key is after it)
    let place =
        table.iter().position(|r| row_key(r, column).is_some_and(|k| k > key.as_bytes())).unwrap_or(table.len());
    table.insert(place, row);
    Ok(())
}

// ---- placements: the root a dictionary whose Actors is an array of dictionaries, each with its Hash

fn place_hash(a: &Node) -> Option<u64> {
    match a.get("Hash")? {
        Node::UInt64(h) => Some(*h),
        Node::Int64(h) => Some(*h as u64),
        Node::UInt(h) => Some(u64::from(*h)),
        // (the C kept an int's 32 bits, not sign-extended)
        Node::Int(h) => Some(u64::from(*h as u32)),
        _ => None,
    }
}

/// The keys whose arrays of numbers are always floats: a JSON whole number given there is still a float.
const FLOAT_ARRAYS: [&str; 3] = ["Translate", "Rotate", "Scale"];

/// The ints and int64s of the array at `key` made floats.
fn floats(a: &mut Node, key: &str) {
    let Some(Node::Array(v)) = a.get_mut(key) else { return };
    for x in v {
        match *x {
            Node::Int(i) => *x = Node::Float(i as f32),
            Node::Int64(i) => *x = Node::Float(i as f32),
            _ => {}
        }
    }
}

/// A dictionary of `d`'s key, made when it has none; `Err` when it is something else.
fn sub_dict<'d>(d: &'d mut Dict, key: &str, why: Why) -> Result<&'d mut Dict, Why> {
    if d.get(key).is_none() {
        d.insert(key.as_bytes(), Node::Dict(Dict::new()));
    }
    d.get_mut(key).and_then(Node::as_dict_mut).ok_or(why)
}

fn apply_place(doc: &mut Document, op: &PatchOp) -> Result<(), Why> {
    let root = doc
        .root
        .as_mut()
        .and_then(Node::as_dict_mut)
        .ok_or("the file is not a map's placements (a dictionary of Actors)")?;
    if let Some(rail) = op.rail {
        return follow(root, op.hash, rail);
    }
    if let Some(to) = op.connection {
        return connection(root, op.hash, to);
    }
    if root.get("Actors").is_none() && op.op == OpKind::Add {
        // (a file with no actors yet)
        root.insert("Actors", Node::Array(Vec::new()));
    }
    let actors = root.get_mut("Actors").and_then(Node::as_array_mut).ok_or("the file has no Actors array")?;
    let found = actors.iter().position(|a| a.as_dict().is_some() && place_hash(a) == Some(op.hash));
    match op.op {
        OpKind::Remove => {
            actors.remove(found.ok_or(NO_PLACEMENT)?);
            Ok(())
        }
        OpKind::Set => {
            let at = found.ok_or(NO_PLACEMENT)?;
            if op.parts.get(1).is_some_and(|p| p == "Hash") {
                return Err("a placement's hash is not set (add one of the new hash)");
            }
            let a = &mut actors[at];
            apply_at(a, OpKind::Set, &op.parts[1..], op.raw.as_ref(), op.value_type)?;
            if op.parts.len() == 2 && FLOAT_ARRAYS.contains(&op.parts[1].as_str()) {
                floats(a, &op.parts[1]);
            }
            Ok(())
        }
        OpKind::Add => {
            if found.is_some() {
                return Err("the file has a placement of that hash already");
            }
            let mut a = convert(op.raw.as_ref().ok_or(WRONG)?, kind::DICT)?;
            for key in FLOAT_ARRAYS {
                floats(&mut a, key);
            }
            let d = a.as_dict_mut().ok_or(WRONG)?;
            // (the game's SRTHash is a uint: a JSON whole number reads as an int, or past 2^31 as an int64)
            if let Some(srt) = d.get_mut("SRTHash") {
                match *srt {
                    Node::Int(v) => *srt = Node::UInt(v as u32),
                    Node::Int64(v) if u32::try_from(v).is_ok() => *srt = Node::UInt(v as u32),
                    _ => {}
                }
            }
            d.set("Hash", Node::UInt64(op.hash));
            let phive = sub_dict(d, "Phive", "its Phive is not a dictionary")?;
            let placement = sub_dict(phive, "Placement", "its Phive/Placement is not a dictionary")?;
            placement.set("ID", Node::UInt64(op.hash));
            actors.push(a);
            Ok(())
        }
    }
}

// ---- rails: the root's Rails an array of dictionaries, each with its Hash and its Points

/// A whole number or a float of `d`'s key made a float (the game's distances and radii are floats).
fn float_at(d: &mut Dict, key: &str) {
    match d.get(key) {
        Some(&Node::Int(i)) => d.set(key.as_bytes(), Node::Float(i as f32)),
        Some(&Node::Int64(i)) => d.set(key.as_bytes(), Node::Float(i as f32)),
        _ => {}
    }
}

/// A rail's numbers made the game's types: each point's Hash a uint64 (written `"0x..."` or as a number), its
/// vectors and distances floats, its `Dynamic`'s WaitFrame a float.
fn rail_types(rail: &mut Node) {
    let Some(Node::Array(points)) = rail.get_mut("Points") else { return };
    for p in points {
        for key in POINT_VECTORS {
            floats(p, key);
        }
        let Some(d) = p.as_dict_mut() else { continue };
        let hash = match d.get("Hash") {
            Some(Node::String(s)) => std::str::from_utf8(s).ok().and_then(hash_text),
            Some(&Node::Int(v)) => Some(u64::from(v as u32)),
            Some(&Node::UInt(v)) => Some(u64::from(v)),
            Some(&Node::Int64(v)) => Some(v as u64),
            _ => None,
        };
        if let Some(h) = hash {
            d.set("Hash", Node::UInt64(h));
        }
        for key in POINT_NUMBERS {
            float_at(d, key);
        }
        if let Some(dynamic) = d.get_mut("Dynamic").and_then(Node::as_dict_mut) {
            float_at(dynamic, "WaitFrame");
        }
    }
}

fn apply_rail(doc: &mut Document, op: &PatchOp) -> Result<(), Why> {
    let root =
        doc.root.as_mut().and_then(Node::as_dict_mut).ok_or("the file is not a map's (a dictionary with its Rails)")?;
    if root.get("Rails").is_none() && op.op == OpKind::Add {
        // (a map with no rails yet)
        root.insert("Rails", Node::Array(Vec::new()));
    }
    let rails = root.get_mut("Rails").and_then(Node::as_array_mut).ok_or("the file has no Rails array")?;
    let found = rails.iter().position(|r| r.as_dict().is_some() && place_hash(r) == Some(op.hash));
    match op.op {
        OpKind::Remove => {
            rails.remove(found.ok_or(NO_RAIL)?);
            Ok(())
        }
        OpKind::Set => {
            let at = found.ok_or(NO_RAIL)?;
            if op.parts.get(1).is_some_and(|p| p == "Hash") {
                return Err("a rail's hash is not set (add one of the new hash)");
            }
            let r = &mut rails[at];
            apply_at(r, OpKind::Set, &op.parts[1..], op.raw.as_ref(), op.value_type)?;
            rail_types(r);
            Ok(())
        }
        OpKind::Add => {
            if found.is_some() {
                return Err("the file has a rail of that hash already");
            }
            let mut r = convert(op.raw.as_ref().ok_or(WRONG)?, kind::DICT)?;
            rail_types(&mut r);
            r.as_dict_mut().ok_or(WRONG)?.set("Hash", Node::UInt64(op.hash));
            rails.push(r);
            Ok(())
        }
    }
}

/// Three numbers of a node's key.
fn vec3(n: &Node, key: &str) -> Option<[f64; 3]> {
    let v = n.get(key)?.as_array()?;
    if v.len() != 3 {
        return None;
    }
    Some([v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?])
}

/// Steps a span of a rail is sampled at, for how far the rail reaches.
const REACH_STEPS: usize = 16;

/// Places along a rail: each span the cubic from a point by its `Control1` and the next point's `Control0` (a point
/// without one: the point itself, a straight end), a closed rail's last span back to its first point.
fn rail_samples(rail: &Node) -> Vec<[f64; 3]> {
    let Some(points) = rail.get("Points").and_then(Node::as_array) else { return Vec::new() };
    let at: Vec<[f64; 3]> = points.iter().filter_map(|p| vec3(p, "Translate")).collect();
    if at.len() != points.len() || at.is_empty() {
        return at;
    }
    let closed = matches!(rail.get("IsClosed"), Some(Node::Bool(true)));
    let spans = if closed { at.len() } else { at.len() - 1 };
    let mut out = at.clone();
    for i in 0..spans {
        let j = (i + 1) % at.len();
        let (p0, p3) = (at[i], at[j]);
        let p1 = vec3(&points[i], "Control1").unwrap_or(p0);
        let p2 = vec3(&points[j], "Control0").unwrap_or(p3);
        for s in 1..REACH_STEPS {
            let t = s as f64 / REACH_STEPS as f64;
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * t * u * u, 3.0 * t * t * u, t * t * t);
            out.push(std::array::from_fn(|k| a * p0[k] + b * p1[k] + c * p2[k] + d * p3[k]));
        }
    }
    out
}

/// The placement `actor` follows the rail `rail` of the same file: its `Rails` names the rail, in place of the rail of
/// the same kind (`Gyaml`) it named, and its `MoveRadius` reaches the farthest place of the rail from where it is
/// placed (the game's own placements': the radius is no smaller than it was).
fn follow(root: &mut Dict, actor: u64, rail: u64) -> Result<(), Why> {
    let rails = root.get("Rails").and_then(Node::as_array).ok_or(NO_RAIL)?;
    let target = rails.iter().find(|r| r.as_dict().is_some() && place_hash(r) == Some(rail)).ok_or(NO_RAIL)?;
    let kind_of = |r: &Node| r.get("Gyaml").and_then(Node::as_bytes).map(<[u8]>::to_vec);
    let kind = kind_of(target);
    // (the rails of the same kind: one of them named by the placement is the one replaced)
    let same: Vec<u64> = rails.iter().filter(|r| kind_of(r) == kind).filter_map(place_hash).collect();
    let samples = rail_samples(target);
    let actors = root.get_mut("Actors").and_then(Node::as_array_mut).ok_or("the file has no Actors array")?;
    let a = actors.iter_mut().find(|a| a.as_dict().is_some() && place_hash(a) == Some(actor)).ok_or(NO_PLACEMENT)?;
    let home = vec3(a, "Translate");
    let d = a.as_dict_mut().ok_or(NO_PLACEMENT)?;
    if d.get("Rails").is_none() {
        d.insert("Rails", Node::Array(Vec::new()));
    }
    let refs = d.get_mut("Rails").and_then(Node::as_array_mut).ok_or("the placement's Rails is not an array")?;
    match refs.iter_mut().find(|r| dst(r).is_some_and(|h| same.contains(&h))) {
        Some(r) => {
            if let Some(r) = r.as_dict_mut() {
                r.set("Dst", Node::UInt64(rail));
            }
        }
        None => refs.push(entry(vec![
            ("Dst", Node::UInt64(rail)),
            ("Gyaml", Node::string("Reference")),
            ("Name", Node::string("Reference")),
        ])),
    }
    reach(d, home, &samples);
    Ok(())
}

/// A placement's `MoveRadius` made to reach `places` from where it is placed (`home`), never smaller than it was.
fn reach(d: &mut Dict, home: Option<[f64; 3]>, places: &[[f64; 3]]) {
    let Some(home) = home else { return };
    let far = places
        .iter()
        .map(|p| (0..3).map(|k| (p[k] - home[k]) * (p[k] - home[k])).sum::<f64>().sqrt())
        .fold(0.0f64, f64::max);
    let had = d.get("MoveRadius").and_then(Node::as_f64).unwrap_or(0.0);
    d.set("MoveRadius", Node::Float(far.max(had) as f32));
}

/// A reference's `Dst`.
fn dst(r: &Node) -> Option<u64> {
    match r.get("Dst") {
        Some(&Node::UInt64(h)) => Some(h),
        Some(&Node::Int64(h)) => Some(h as u64),
        _ => None,
    }
}

/// The placement `actor` is linked to the placement `to` of the same file (a character to the place one of its
/// schedule's actions goes to): its `Links` leads there, in place of its connection to a placement of the same actor
/// (`Gyaml`: a character has one anchor of each kind), and its `MoveRadius` reaches it.
fn connection(root: &mut Dict, actor: u64, to: u64) -> Result<(), Why> {
    let actors = root.get_mut("Actors").and_then(Node::as_array_mut).ok_or("the file has no Actors array")?;
    let kind_of = |a: &Node| a.get("Gyaml").and_then(Node::as_bytes).map(<[u8]>::to_vec);
    let target = actors
        .iter()
        .find(|a| a.as_dict().is_some() && place_hash(a) == Some(to))
        .ok_or("the file has no placement of the hash it links to")?;
    let (kind, there) = (kind_of(target), vec3(target, "Translate"));
    let same: Vec<u64> = actors.iter().filter(|a| kind_of(a) == kind).filter_map(place_hash).collect();
    let a = actors.iter_mut().find(|a| a.as_dict().is_some() && place_hash(a) == Some(actor)).ok_or(NO_PLACEMENT)?;
    let home = vec3(a, "Translate");
    let d = a.as_dict_mut().ok_or(NO_PLACEMENT)?;
    if d.get("Links").is_none() {
        d.insert("Links", Node::Array(Vec::new()));
    }
    let links = d.get_mut("Links").and_then(Node::as_array_mut).ok_or("the placement's Links is not an array")?;
    match links.iter_mut().find(|l| dst(l).is_some_and(|h| same.contains(&h))) {
        Some(l) => {
            if let Some(l) = l.as_dict_mut() {
                l.set("Dst", Node::UInt64(to));
            }
        }
        None => links.push(entry(vec![
            ("Dst", Node::UInt64(to)),
            ("Gyaml", Node::string("Reference")),
            ("Name", Node::string("Reference")),
            ("Src", Node::UInt64(actor)),
        ])),
    }
    reach(d, home, there.as_slice());
    Ok(())
}

// ---- flags: the root a dictionary of Data (a list of entries for each kind) and MetaData

/// MetaData's `key` grown by `add` (an int or uint, as the game's file has it; absent or another type: left).
fn grow(meta: Option<&mut Node>, key: &str, add: u32) {
    match meta.and_then(|m| m.get_mut(key)) {
        Some(Node::Int(v)) => *v = (*v as u32).wrapping_add(add) as i32,
        Some(Node::UInt(v)) => *v = v.wrapping_add(add),
        _ => {}
    }
}

/// MetaData's list `key`'s `i`-th int grown by `add` (absent, short or another type: left).
fn grow_at(meta: Option<&mut Node>, key: &str, i: i32, add: u32) {
    let Ok(i) = usize::try_from(i) else { return };
    match meta.and_then(|m| m.get_mut(key)).and_then(|l| l.as_array_mut()).and_then(|l| l.get_mut(i)) {
        Some(Node::Int(v)) => *v = (*v as u32).wrapping_add(add) as i32,
        Some(Node::UInt(v)) => *v = v.wrapping_add(add),
        _ => {}
    }
}

/// An op object's `"reset"`, as the int the entry keeps.
fn reset_of(o: Option<&Value>) -> i32 {
    o.and_then(|o| o.get("reset")).and_then(Value::as_f64).map_or(0, |r| r as i64 as u32 as i32)
}

/// An array of `data`'s key, made when it has none.
fn list_of<'d>(data: &'d mut Dict, key: &str, why: Why) -> Result<&'d mut Vec<Node>, Why> {
    if data.get(key).is_none() {
        // (a list the file does not have yet)
        data.insert(key.as_bytes(), Node::Array(Vec::new()));
    }
    data.get_mut(key).and_then(Node::as_array_mut).ok_or(why)
}

fn entry(fields: Vec<(&str, Node)>) -> Node {
    let mut e = Dict::new();
    for (k, v) in fields {
        e.insert(k.as_bytes(), v);
    }
    Node::Dict(e)
}

/// A saved bool64 flag: a Bool64bitKey entry by its 64-bit key, put in at its sorted place (the list is sorted by
/// key; the save writes the keys set of that file, 8 bytes each, in the room SaveDataSize keeps for every entry of the
/// list: docs/dev/reference/content.md#new-flags-in-the-games-list).
fn apply_flag64(root: &mut Dict, op: &PatchOp) -> Result<(), Why> {
    if op.hash == 0 {
        return Err("its key is 0, which the game takes for no flag");
    }
    let data = root.get_mut("Data").and_then(Node::as_dict_mut).ok_or(NOT_FLAGS)?;
    let list = list_of(data, "Bool64bitKey", "the file's Bool64bitKey list is not an array")?;
    let (mut place, mut sfi) = (list.len(), None::<i32>);
    let mut prev = 0u64;
    for (i, e) in list.iter().enumerate() {
        let k = match e.get("Hash") {
            Some(Node::UInt64(k)) => *k,
            Some(Node::Int64(k)) => *k as u64,
            _ => return Err("the file's Bool64bitKey list has an entry without its 64-bit Hash"),
        };
        if i > 0 && k <= prev {
            return Err("the file's Bool64bitKey list is not sorted by key");
        }
        if k == op.hash {
            return Err("the list has a flag of that key already");
        }
        if k > op.hash && place == list.len() {
            place = i;
        }
        prev = k;
        if sfi.is_none()
            && let Some(Node::Int(f)) = e.get("SaveFileIndex")
        {
            sfi = Some(*f);
        }
    }
    let sfi = sfi.unwrap_or(0);
    let e = entry(vec![
        ("Hash", Node::UInt64(op.hash)),
        ("ResetTypeValue", Node::Int(reset_of(op.raw.as_ref()))),
        ("SaveFileIndex", Node::Int(sfi)),
    ]);
    list.insert(place, e);
    // (no offset moves: the keys are the file's data, after SaveDataOffsetPos)
    let mut meta = root.get_mut("MetaData");
    grow_at(meta.as_deref_mut(), "SaveDataSize", sfi, 8);
    grow(meta, "AllDataSaveSize", 8);
    Ok(())
}

const NOT_FLAGS: Why = "the file is not a flag list (a dictionary whose Data has the lists)";

/// An entry's 32-bit Hash (Bool64bitKey's are 64 bits, and are not looked at).
fn entry_hash(e: &Node) -> Option<u32> {
    match e.get("Hash")? {
        Node::UInt(h) => Some(*h),
        Node::Int(h) => Some(*h as u32),
        _ => None,
    }
}

fn apply_flag(doc: &mut Document, op: &PatchOp) -> Result<(), Why> {
    let root = doc.root.as_mut().and_then(Node::as_dict_mut).ok_or(NOT_FLAGS)?;
    if root.get("Data").and_then(Node::as_dict).is_none() {
        return Err(NOT_FLAGS);
    }
    let flag = op.flag.ok_or(NOT_FLAGS)?;
    if flag == FlagKind::Bool64 {
        return apply_flag64(root, op);
    }
    if op.hash == 0 {
        return Err("its name's hash is 0, which the game takes for no flag");
    }
    let data = root.get_mut("Data").and_then(Node::as_dict_mut).ok_or(NOT_FLAGS)?;
    // (every list's: the game looks an unknown hash of a save up in the next list too)
    for (name, list) in data.iter() {
        let Node::Array(entries) = list else { continue };
        if entries.iter().any(|e| entry_hash(e) == Some(op.hash as u32)) {
            return Err(if name == flag.list().as_bytes() {
                "the list has a flag of that name's hash already"
            } else {
                "the list has a flag of another kind of that name's hash"
            });
        }
    }
    let list = list_of(data, flag.list(), "the file's list of that kind is not an array")?;
    let o = op.raw.as_ref();
    let dflt = o.and_then(|o| o.get("default"));
    let mut fields: Vec<(&str, Node)> = Vec::new();
    let def = match flag {
        FlagKind::Bool => Node::Bool(matches!(dflt, Some(Value::Bool(true)))),
        FlagKind::Int | FlagKind::UInt | FlagKind::Float | FlagKind::String => {
            let ty = match flag {
                FlagKind::Int => kind::INT,
                FlagKind::UInt => kind::UINT,
                FlagKind::Float => kind::FLOAT,
                _ => kind::STRING,
            };
            match dflt {
                Some(d) => convert(d, ty)?,
                None => Node::empty(ty).ok_or(WRONG)?,
            }
        }
        FlagKind::Enum | FlagKind::Bool64 => {
            // (RawValues the names, Values their hashes as uint64s, DefaultValue the default's hash as a uint)
            let names: Vec<&str> = match o.and_then(|o| o.get("values")) {
                Some(Value::Arr(v)) => v.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            let d = dflt.and_then(Value::as_str).or_else(|| names.first().copied()).ok_or(WRONG)?;
            fields.push(("RawValues", Node::Array(names.iter().map(|n| Node::string(n)).collect())));
            fields.push((
                "Values",
                Node::Array(names.iter().map(|n| Node::UInt64(u64::from(flag_hash(n.as_bytes())))).collect()),
            ));
            Node::UInt(flag_hash(d.as_bytes()))
        }
    };
    fields.push(("DefaultValue", def));
    fields.push(("Hash", Node::UInt(op.hash as u32)));
    fields.push(("ResetTypeValue", Node::Int(reset_of(o))));
    fields.push(("SaveFileIndex", Node::Int(-1)));
    list.push(entry(fields));
    // (MetaData: every entry of these kinds has an 8-byte pair in the all-data layout, a string its 64 bytes beside it)
    let mut meta = root.get_mut("MetaData");
    grow(meta.as_deref_mut(), "AllDataSaveOffset", 8);
    grow(meta, "AllDataSaveSize", if flag == FlagKind::String { 8 + FLAG_TEXT as u32 } else { 8 });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byml::HashMap;

    fn hash32(entries: Vec<(u64, Node)>) -> Node {
        Node::Hash32(HashMap::from_entries(entries).unwrap())
    }

    fn doc(root: Node) -> Document {
        Document { big_endian: false, version: 7, root: Some(root) }
    }
    fn dict(fields: Vec<(&str, Node)>) -> Node {
        entry(fields)
    }
    fn run(d: &mut Document, patch: &str) -> Applied {
        let p = Patch::parse(patch.as_bytes()).unwrap();
        apply(d, &[PatchUse { patch: &p, layer: 1 }])
    }
    fn whys(a: &Applied) -> Vec<&str> {
        a.failures.iter().map(|f| f.why.as_str()).collect()
    }

    #[test]
    fn keys_set_add_remove() {
        let mut d = doc(dict(vec![
            ("Life", Node::Int(3)),
            ("Speed", Node::Float(1.0)),
            ("Drops", Node::Array(vec![Node::Int(1)])),
            ("Unused", Node::Null),
            ("Map", hash32(vec![(5, Node::Int(0))])),
        ]));
        let a = run(
            &mut d,
            r#"{"target": "t.bgyml", "ops": [
              {"op": "set", "path": "Life", "value": 12},
              {"op": "set", "path": "Speed", "value": 2},
              {"op": "add", "path": "Drops/-", "value": {"Name": "Rupee", "Count": 1}},
              {"op": "add", "path": "Drops/0", "value": 1.5},
              {"op": "remove", "path": "Unused"},
              {"op": "add", "path": "Map/0x7", "value": 9},
              {"op": "add", "path": "Big", "value": 5000000000},
              {"op": "set", "path": "Life", "value": 1, "type": "uint"},
              {"op": "set", "path": "Nope", "value": 1},
              {"op": "add", "path": "Life", "value": 1},
              {"op": "set", "path": "Life/x", "value": 1},
              {"op": "set", "path": "Speed", "value": "fast"},
              {"op": "add", "path": "Map/5", "value": 1}]}"#,
        );
        assert_eq!(a.applied, 8);
        assert_eq!(
            whys(&a),
            [
                "its path is not in the document (add makes a new key)",
                "its key is in the document already (set changes it)",
                "its path goes through a value that is not a container",
                "the value is not of the node's type (or the one \"type\" names)",
                "its key is in the document already (set changes it)",
            ]
        );
        assert_eq!(a.failures[0].op, 8);
        let r = d.root.as_ref().unwrap();
        assert_eq!(r.get("Life"), Some(&Node::UInt(1)));
        assert_eq!(r.get("Speed"), Some(&Node::Float(2.0)), "a scalar keeps its type");
        let drops = r.get("Drops").unwrap().as_array().unwrap();
        assert_eq!(drops[0], Node::Float(1.5));
        assert_eq!(drops[2].get("Count"), Some(&Node::Int(1)));
        assert!(r.get("Unused").is_none());
        assert_eq!(r.get("Map").unwrap().as_hash_map().unwrap().get(7), Some(&Node::Int(9)));
        assert_eq!(r.get("Big"), Some(&Node::Int64(5_000_000_000)));
    }

    #[test]
    fn numbers_fit_or_fail() {
        let mut d = doc(dict(vec![("I", Node::Int(0)), ("U", Node::UInt(0)), ("F", Node::Float(0.0))]));
        let a = run(
            &mut d,
            r#"{"target": "t", "ops": [
              {"op": "set", "path": "I", "value": 2147483648},
              {"op": "set", "path": "U", "value": -1},
              {"op": "set", "path": "F", "value": 1e300},
              {"op": "set", "path": "I", "value": 12.0},
              {"op": "set", "path": "U", "value": 1.5}]}"#,
        );
        assert_eq!(
            whys(&a),
            [
                "the number does not fit the value's type",
                "the number does not fit the value's type",
                "the number does not fit a float",
                "the number does not fit the value's type",
            ]
        );
        assert_eq!(d.root.unwrap().get("I"), Some(&Node::Int(12)));
    }

    #[test]
    fn rows_add_copy_set_remove() {
        let row = |k: &str, life: i32| {
            dict(vec![("__RowId", Node::string(k)), ("ActorName", Node::string(k)), ("Life", Node::Int(life))])
        };
        let mut d = doc(Node::Array(vec![row("Obj_A", 1), row("Obj_C", 3), row("Obj_D", 4)]));
        let a = run(
            &mut d,
            r#"{"target": "RSDB/X.rstbl.byml", "rows": [
              {"op": "add", "key": "Obj_B", "from": "Obj_A", "set": {"Life": 9, "Extra": 1.5}},
              {"op": "set", "key": "Obj_C", "path": "Life", "value": 30},
              {"op": "remove", "key": "Obj_D"},
              {"op": "add", "key": "Obj_Z", "value": {"Life": 26}},
              {"op": "add", "key": "Obj_A", "value": {}},
              {"op": "set", "key": "Obj_C", "path": "__RowId", "value": "x"},
              {"op": "add", "key": "Obj_Q", "from": "Obj_None"}]}"#,
        );
        assert_eq!(a.applied, 4);
        assert_eq!(
            whys(&a),
            [
                "the table has a row of that key already (set changes it)",
                "a row's key is not set (add a row of the new key)",
                "the table has no row of the key it copies",
            ]
        );
        let t = d.root.unwrap();
        let t = t.as_array().unwrap();
        let keys: Vec<_> = t.iter().map(|r| r.get("__RowId").unwrap().text().unwrap().to_owned()).collect();
        assert_eq!(keys, ["Obj_A", "Obj_B", "Obj_C", "Obj_Z"]);
        assert_eq!(t[1].get("ActorName"), Some(&Node::string("Obj_B")));
        assert_eq!(t[1].get("Life"), Some(&Node::Int(9)));
        assert_eq!(t[1].get("Extra"), Some(&Node::Float(1.5)));
        assert_eq!(t[2].get("Life"), Some(&Node::Int(30)));
    }

    #[test]
    fn placements_add_set_remove() {
        let actor = dict(vec![
            ("Gyaml", Node::string("Obj_A")),
            ("Hash", Node::UInt64(0x11)),
            ("Links", Node::Array(vec![Node::Int(1)])),
            ("Rotate", Node::Array(vec![Node::Float(0.0); 3])),
        ]);
        let mut d = doc(dict(vec![("Actors", Node::Array(vec![actor]))]));
        let a = run(
            &mut d,
            r#"{"target": "Banc/m.bcett.byml", "placements": [
              {"op": "add", "hash": "0x22", "value": {"Gyaml": "Obj_B", "Translate": [1, 2.5, 3], "SRTHash": 7}},
              {"op": "add", "hash": "0x23", "value": {"Gyaml": "Obj_C", "Translate": [0, 0, 0], "SRTHash": 3000000000}},
              {"op": "set", "hash": "0x11", "path": "Rotate", "value": [0, 1, 0]},
              {"op": "set", "hash": "0x11", "path": "Links", "value": [2]},
              {"op": "add", "hash": "0x11", "value": {}},
              {"op": "set", "hash": "0x11", "path": "Hash", "value": 1},
              {"op": "remove", "hash": "0x33"}]}"#,
        );
        assert_eq!(a.applied, 4);
        assert_eq!(
            whys(&a),
            [
                "the file has a placement of that hash already",
                "a placement's hash is not set (add one of the new hash)",
                "the file has no placement of that hash",
            ]
        );
        let big = &d.root.as_ref().unwrap().get("Actors").unwrap().as_array().unwrap()[2];
        assert_eq!(big.get("SRTHash"), Some(&Node::UInt(3_000_000_000)), "a hash past 2^31 is a uint too");
        let r = d.root.unwrap();
        let actors = r.get("Actors").unwrap().as_array().unwrap();
        let first = &actors[0];
        assert_eq!(first.get("Rotate").unwrap().as_array().unwrap()[1], Node::Float(1.0));
        assert_eq!(first.get("Links").unwrap().as_array().unwrap()[0], Node::Int(2), "only TRS arrays are floats");
        let new = &actors[1];
        assert_eq!(new.get("Hash"), Some(&Node::UInt64(0x22)));
        assert_eq!(new.get("SRTHash"), Some(&Node::UInt(7)));
        assert_eq!(new.get("Translate").unwrap().as_array().unwrap()[0], Node::Float(1.0));
        assert_eq!(new.get("Phive").unwrap().get("Placement").unwrap().get("ID"), Some(&Node::UInt64(0x22)));
    }

    #[test]
    fn a_placements_file_without_actors_gets_them() {
        let mut d = doc(dict(vec![]));
        let a = run(&mut d, r#"{"target": "m", "placements": [{"op": "add", "hash": "0x1", "value": {}}]}"#);
        assert_eq!(a.applied, 1);
        let mut d = doc(dict(vec![]));
        let a = run(&mut d, r#"{"target": "m", "placements": [{"op": "remove", "hash": "0x1"}]}"#);
        assert_eq!(whys(&a), ["the file has no Actors array"]);
    }

    fn guide(hash: u64, x: f32) -> Node {
        let point = |h: u64, x: f32, z: f32| {
            dict(vec![
                ("Hash", Node::UInt64(h)),
                ("Translate", Node::Array(vec![Node::Float(x), Node::Float(0.0), Node::Float(z)])),
            ])
        };
        dict(vec![
            ("Gyaml", Node::string("Guide")),
            ("Hash", Node::UInt64(hash)),
            ("IsClosed", Node::Bool(true)),
            ("Points", Node::Array(vec![point(hash + 1, x, 0.0), point(hash + 2, x, 4.0)])),
        ])
    }

    #[test]
    fn rails_add_set_remove_with_the_games_types() {
        let mut d = doc(dict(vec![("Rails", Node::Array(vec![guide(0x10, 1.0)]))]));
        let a = run(
            &mut d,
            r#"{"target": "Banc/m_Static.bcett.byml", "rails": [
              {"op": "add", "hash": "0x20", "value": {"Gyaml": "Guide", "Name": "Guide", "IsClosed": true, "Points": [
                {"Gyaml": "Guide", "Hash": "0x21", "Translate": [1, 2, 3], "NextDistance": 5, "PrevDistance": 4.5},
                {"Gyaml": "Guide", "Hash": 34, "Translate": [6, 2, 3], "Control0": [5, 2, 3], "Control1": [7, 2, 3],
                 "Dynamic": {"WaitFrame": 60, "WaitASKeyName": "Act_Think_Wait"}}]}},
              {"op": "set", "hash": "0x10", "path": "IsClosed", "value": false},
              {"op": "add", "hash": "0x10", "value": {"Points": [{"Hash": 1, "Translate": [0, 0, 0]},
                {"Hash": 2, "Translate": [1, 0, 0]}]}},
              {"op": "set", "hash": "0x10", "path": "Hash", "value": 1},
              {"op": "remove", "hash": "0x30"}]}"#,
        );
        assert_eq!(a.applied, 2);
        assert_eq!(
            whys(&a),
            [
                "the file has a rail of that hash already",
                "a rail's hash is not set (add one of the new hash)",
                "the file has no rail of that hash",
            ]
        );
        let r = d.root.unwrap();
        let rails = r.get("Rails").unwrap().as_array().unwrap();
        assert_eq!(rails[0].get("IsClosed"), Some(&Node::Bool(false)));
        let new = &rails[1];
        assert_eq!(new.get("Hash"), Some(&Node::UInt64(0x20)));
        let points = new.get("Points").unwrap().as_array().unwrap();
        assert_eq!(points[0].get("Hash"), Some(&Node::UInt64(0x21)), "a hash written as text");
        assert_eq!(points[1].get("Hash"), Some(&Node::UInt64(34)), "a hash written as a number");
        assert_eq!(points[0].get("Translate").unwrap().as_array().unwrap()[0], Node::Float(1.0));
        assert_eq!(points[0].get("NextDistance"), Some(&Node::Float(5.0)));
        assert_eq!(points[0].get("PrevDistance"), Some(&Node::Float(4.5)));
        assert_eq!(points[1].get("Control1").unwrap().as_array().unwrap()[0], Node::Float(7.0));
        assert_eq!(points[1].get("Dynamic").unwrap().get("WaitFrame"), Some(&Node::Float(60.0)));
    }

    #[test]
    fn a_map_without_rails_gets_them() {
        let mut d = doc(dict(vec![]));
        let a = run(
            &mut d,
            r#"{"target": "m", "rails": [{"op": "add", "hash": "0x1", "value": {"Points": [
              {"Hash": 2, "Translate": [0, 0, 0]}, {"Hash": 3, "Translate": [1, 0, 0]}]}}]}"#,
        );
        assert_eq!(a.applied, 1);
        let mut d = doc(dict(vec![]));
        let a = run(&mut d, r#"{"target": "m", "rails": [{"op": "remove", "hash": "0x1"}]}"#);
        assert_eq!(whys(&a), ["the file has no Rails array"]);
    }

    #[test]
    fn a_placement_follows_a_rail() {
        let other = dict(vec![("Gyaml", Node::string("SoundControl")), ("Hash", Node::UInt64(0x50))]);
        let reference = |h: u64| {
            dict(vec![
                ("Dst", Node::UInt64(h)),
                ("Gyaml", Node::string("Reference")),
                ("Name", Node::string("Reference")),
            ])
        };
        let at = |x: f32| Node::Array(vec![Node::Float(x), Node::Float(0.0), Node::Float(0.0)]);
        // one that names a rail of another kind and a Guide already, one that names none
        let walker = dict(vec![
            ("Hash", Node::UInt64(0x1)),
            ("MoveRadius", Node::Float(2.0)),
            ("Rails", Node::Array(vec![reference(0x50), reference(0x10)])),
            ("Translate", at(0.0)),
        ]);
        let stander =
            dict(vec![("Hash", Node::UInt64(0x2)), ("MoveRadius", Node::Float(50.0)), ("Translate", at(0.0))]);
        let mut d = doc(dict(vec![
            ("Actors", Node::Array(vec![walker, stander])),
            ("Rails", Node::Array(vec![guide(0x10, 1.0), other, guide(0x20, 3.0)])),
        ]));
        let a = run(
            &mut d,
            r#"{"target": "m", "placements": [
              {"op": "set", "hash": "0x1", "rail": "0x20"},
              {"op": "set", "hash": "0x2", "rail": "0x20"},
              {"op": "set", "hash": "0x2", "rail": "0x99"},
              {"op": "set", "hash": "0x3", "rail": "0x20"}]}"#,
        );
        assert_eq!(a.applied, 2);
        assert_eq!(whys(&a), ["the file has no rail of that hash", "the file has no placement of that hash"]);
        let r = d.root.unwrap();
        let actors = r.get("Actors").unwrap().as_array().unwrap();
        let refs = actors[0].get("Rails").unwrap().as_array().unwrap();
        assert_eq!(refs.len(), 2, "the Guide it named is the one replaced");
        assert_eq!(refs[0].get("Dst"), Some(&Node::UInt64(0x50)));
        assert_eq!(refs[1].get("Dst"), Some(&Node::UInt64(0x20)));
        // (the rail's far point is at (3, 0, 4): 5 away)
        assert_eq!(actors[0].get("MoveRadius"), Some(&Node::Float(5.0)));
        let refs = actors[1].get("Rails").unwrap().as_array().unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].get("Dst"), Some(&Node::UInt64(0x20)));
        assert_eq!(refs[0].get("Gyaml"), Some(&Node::string("Reference")));
        assert_eq!(refs[0].get("Name"), Some(&Node::string("Reference")));
        assert_eq!(actors[1].get("MoveRadius"), Some(&Node::Float(50.0)), "a radius is never made smaller");
    }

    #[test]
    fn a_placement_is_linked_to_another() {
        let at = |x: f32| Node::Array(vec![Node::Float(x), Node::Float(0.0), Node::Float(0.0)]);
        let anchor = |h: u64, kind: &str, x: f32| {
            dict(vec![("Gyaml", Node::string(kind)), ("Hash", Node::UInt64(h)), ("Translate", at(x))])
        };
        let old = dict(vec![
            ("Dst", Node::UInt64(0x10)),
            ("Gyaml", Node::string("Reference")),
            ("Name", Node::string("Reference")),
            ("Src", Node::UInt64(0x1)),
        ]);
        let villager = dict(vec![
            ("Gyaml", Node::string("Npc_Villager")),
            ("Hash", Node::UInt64(0x1)),
            ("Links", Node::Array(vec![old])),
            ("MoveRadius", Node::Float(1.0)),
            ("Translate", at(0.0)),
        ]);
        let mut d = doc(dict(vec![(
            "Actors",
            Node::Array(vec![
                villager,
                anchor(0x10, "AnchorAction1", 2.0),
                anchor(0x20, "AnchorAction1", 6.0),
                anchor(0x30, "AnchorAction2", 3.0),
            ]),
        )]));
        let a = run(
            &mut d,
            r#"{"target": "m", "placements": [
              {"op": "set", "hash": "0x1", "connection": "0x20"},
              {"op": "set", "hash": "0x1", "connection": "0x30"},
              {"op": "set", "hash": "0x1", "connection": "0x99"},
              {"op": "set", "hash": "0x9", "connection": "0x20"}]}"#,
        );
        assert_eq!(a.applied, 2);
        assert_eq!(
            whys(&a),
            ["the file has no placement of the hash it links to", "the file has no placement of that hash"]
        );
        let r = d.root.unwrap();
        let villager = &r.get("Actors").unwrap().as_array().unwrap()[0];
        let links = villager.get("Links").unwrap().as_array().unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].get("Dst"), Some(&Node::UInt64(0x20)), "its anchor of that kind is the one replaced");
        assert_eq!(links[1].get("Dst"), Some(&Node::UInt64(0x30)));
        assert_eq!(links[1].get("Src"), Some(&Node::UInt64(0x1)));
        assert_eq!(links[1].get("Name"), Some(&Node::string("Reference")));
        assert_eq!(villager.get("MoveRadius"), Some(&Node::Float(6.0)));
    }

    fn flag_list() -> Document {
        let bool_entry =
            dict(vec![("Hash", Node::UInt(flag_hash(b"Game.Taken"))), ("DefaultValue", Node::Bool(false))]);
        let key = |k: u64, f: i32| dict(vec![("Hash", Node::UInt64(k)), ("SaveFileIndex", Node::Int(f))]);
        doc(dict(vec![
            (
                "Data",
                dict(vec![
                    ("Bool", Node::Array(vec![bool_entry])),
                    ("Bool64bitKey", Node::Array(vec![key(0x10, 2), key(0x30, 2)])),
                ]),
            ),
            (
                "MetaData",
                dict(vec![
                    ("AllDataSaveOffset", Node::Int(100)),
                    ("AllDataSaveSize", Node::Int(1000)),
                    ("SaveDataSize", Node::Array(vec![Node::Int(0), Node::Int(0), Node::Int(64)])),
                ]),
            ),
        ]))
    }

    #[test]
    fn flags_of_every_kind() {
        let mut d = flag_list();
        let a = run(
            &mut d,
            r#"{"target": "GameData/GameDataList.Product.1.byml.zs", "flags": [
              {"op": "add", "name": "M1.On", "kind": "bool", "default": true},
              {"op": "add", "name": "M1.Count", "kind": "int", "default": -2, "reset": 3},
              {"op": "add", "name": "M1.Text", "kind": "string"},
              {"op": "add", "name": "M1.Mode", "kind": "enum", "values": ["A", "B"]},
              {"op": "add", "name": "0x0000000000000020", "kind": "bool64", "saved": true},
              {"op": "add", "name": "Game.Taken", "kind": "int"},
              {"op": "add", "name": "0x0000000000000010", "kind": "bool64", "saved": true}]}"#,
        );
        assert_eq!(
            whys(&a),
            ["the list has a flag of another kind of that name's hash", "the list has a flag of that key already"]
        );
        let r = d.root.unwrap();
        let data = r.get("Data").unwrap();
        let int = &data.get("Int").unwrap().as_array().unwrap()[0];
        assert_eq!(int.get("DefaultValue"), Some(&Node::Int(-2)));
        assert_eq!(int.get("ResetTypeValue"), Some(&Node::Int(3)));
        assert_eq!(int.get("SaveFileIndex"), Some(&Node::Int(-1)));
        assert_eq!(int.get("Hash"), Some(&Node::UInt(flag_hash(b"M1.Count"))));
        let s = &data.get("String64").unwrap().as_array().unwrap()[0];
        assert_eq!(s.get("DefaultValue"), Some(&Node::string("")));
        let e = &data.get("Enum").unwrap().as_array().unwrap()[0];
        assert_eq!(e.get("DefaultValue"), Some(&Node::UInt(flag_hash(b"A"))));
        assert_eq!(e.get("RawValues").unwrap().len(), 2);
        let keys = data.get("Bool64bitKey").unwrap().as_array().unwrap();
        assert_eq!(keys[1].get("Hash"), Some(&Node::UInt64(0x20)), "put in at its sorted place");
        assert_eq!(keys[1].get("SaveFileIndex"), Some(&Node::Int(2)));
        let meta = r.get("MetaData").unwrap();
        // (four session flags: 8 bytes each, the string 64 more; the bool64: 8)
        assert_eq!(meta.get("AllDataSaveOffset"), Some(&Node::Int(100 + 4 * 8)));
        assert_eq!(meta.get("AllDataSaveSize"), Some(&Node::Int(1000 + 4 * 8 + 64 + 8)));
        assert_eq!(meta.get("SaveDataSize").unwrap().as_array().unwrap()[2], Node::Int(72));
    }

    #[test]
    fn texts_ops_fail_on_byml() {
        let mut d = doc(dict(vec![]));
        let a = run(&mut d, r#"{"target": "t", "file": "a.msbt", "texts": [{"op": "remove", "label": "L"}]}"#);
        assert_eq!(whys(&a), ["a text's op applies to a text archive, not to BYML"]);
    }

    #[test]
    fn paths_by_index_and_hash() {
        assert_eq!(index_of("0", 0), Some(0));
        assert_eq!(index_of("01", 5), None);
        assert_eq!(index_of("6", 5), None);
        assert_eq!(hash_of("0x1F"), Some(0x1F));
        assert_eq!(hash_of("31"), Some(31));
        assert_eq!(hash_of("+3"), None);
        assert_eq!(hash_of("0x"), None);
        assert_eq!(hash_of("0x1ffffffffffffffff"), None);
    }
}
