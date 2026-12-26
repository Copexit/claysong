//! A mod's rules (`rules.toml` beside its `mod.toml`, or the same text set from its script): a fixed, minimal list
//! of templates over a site's arguments and fields, run natively at each hit (`game_sites::program`), each reading the
//! mod's published snapshot. No arithmetic between arguments, no variables, no jumps: a rule's cost is bounded when
//! it is read. docs/dev/reference/hooks.md#rules has the format; this reads its text, and `game_sites::program`
//! checks each rule against its site's arguments and the mod's snapshot.
//!
//! ```toml
//! format = 1
//!
//! [[rule]]
//! site  = "camera.lens"
//! when  = { arg = "angle", lt = 120 }
//! scale = "angle"
//! by    = "snapshot.fov"
//!
//! [[rule]]
//! site = "camera.lens"
//! when = [{ arg = "camera", ne = 0 }, { field = "[camera+0x28]+0x08:u64", ne = 0 }]
//! keep = { fields = ["[camera+0x28]+0x28:f32", "[camera+0x28]+0x38:f32"], by = "snapshot.size" }
//! ```
//!
//! - A **place** is an argument (by its name or its register: `"time"`, `"s0"`) or a field: a pointer argument
//!   plus an offset, read as a type (`"anim+0x08:u32"`), or through one pointer more in brackets
//!   (`"[anim+0x28]+0x38:f32"`): at most two pointers deep. A pointer read in brackets may have tag bits cleared
//!   (`"[node+0xe8]&~3:ptr"`).
//! - An **operand** is a number or a snapshot value (`"snapshot.speed"`, `"snapshot.heights[2]"`).
//! - Each rule does one thing: `set`, `scale`, `add`, `min`, `max`, `or` or `and` a place `by` an operand; `keep`
//!   fields scaled from the game's own value (restored when the mod stops); `capture` places and a bounded string;
//!   or `answer` (a serial site whose form reads its answer only).
//! - `when`: an AND of comparisons of places with operands (`eq`, `ne`, `lt`, `le`, `gt`, `ge`), at most four.

use toml::{Table, Value};

/// The rules' one format.
pub const FORMAT: i64 = 1;
/// A mod's rules file's name, beside its `mod.toml`.
pub const FILE: &str = "rules.toml";
/// Rules one mod declares at most.
pub const RULES_A_MOD: usize = 64;
/// Comparisons one `when` holds at most.
pub const WHEN_MAX: usize = 4;
/// Fields one `keep` holds at most.
pub const KEEP_FIELDS: usize = 4;
/// Values one capture holds at most (`game_sites::capture::VALUES`).
pub const CAPTURE_VALUES: usize = 4;
/// A captured string's most bytes (`game_sites::capture::TEXT`).
pub const TEXT_MAX: usize = 64;
/// Pointers a field goes through at most: its argument's, and one in brackets.
pub const DEPTH: usize = 2;
/// A rules text's most bytes.
pub const TEXT_BYTES: usize = 64 << 10;

/// What a change does to its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// The place becomes the operand.
    Set,
    /// The place times the operand (floats).
    Scale,
    /// The place plus the operand.
    Add,
    /// The smaller of the two.
    Min,
    /// The larger of the two.
    Max,
    /// Bitwise or (integers).
    Or,
    /// Bitwise and (integers).
    And,
}

impl Op {
    /// Every op, as a rule's key names it.
    pub const ALL: [(Op, &'static str); 7] = [
        (Op::Set, "set"),
        (Op::Scale, "scale"),
        (Op::Add, "add"),
        (Op::Min, "min"),
        (Op::Max, "max"),
        (Op::Or, "or"),
        (Op::And, "and"),
    ];

    /// Its key.
    #[must_use]
    pub fn name(self) -> &'static str {
        Op::ALL.iter().find(|(o, _)| *o == self).map_or("", |(_, n)| n)
    }
}

/// A comparison of `when`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    /// Equal.
    Eq,
    /// Not equal.
    Ne,
    /// Less than.
    Lt,
    /// Less or equal.
    Le,
    /// Greater than.
    Gt,
    /// Greater or equal.
    Ge,
}

impl Cmp {
    const ALL: [(Cmp, &'static str); 6] =
        [(Cmp::Eq, "eq"), (Cmp::Ne, "ne"), (Cmp::Lt, "lt"), (Cmp::Le, "le"), (Cmp::Gt, "gt"), (Cmp::Ge, "ge")];
}

/// A place as written: an argument (its name or register), or a field through it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// An argument of the site: its name (`"time"`) or its register (`"s0"`).
    Arg(String),
    /// A field: the pointer argument `root`, then `offsets` (one more than the pointers read in brackets), read as `ty`.
    Field {
        /// The pointer argument it starts from, by name or register.
        root: String,
        /// Its offsets: `[0x28, 0x38]` for `"[anim+0x28]+0x38"`.
        offsets: Vec<u64>,
        /// The field's type (`f32`, `u32`, ...; `ptr` a 64-bit pointer).
        ty: crate::ArgType,
        /// Bits cleared from the pointer read in brackets (`"[node+0xe8]&~3:ptr"`: a tagged pointer's tag), 0 for
        /// none.
        clear: u64,
    },
}

impl Place {
    /// Whether it reads memory through a pointer (a field: the unsafe tier).
    #[must_use]
    pub fn is_field(&self) -> bool {
        matches!(self, Place::Field { .. })
    }
}

/// An operand as written.
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    /// A number (`true` and `false` are 1 and 0).
    Num(f64),
    /// A snapshot value: its field's name and element.
    Snapshot {
        /// The field's name.
        name: String,
        /// The element (0 for a value).
        index: usize,
    },
}

/// One comparison of `when`.
#[derive(Debug, Clone, PartialEq)]
pub struct Compare {
    /// What it reads.
    pub place: Place,
    /// How it compares.
    pub cmp: Cmp,
    /// With what.
    pub with: Operand,
}

/// What a capture keeps (`game_sites::capture::Kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureKind {
    /// The newest record.
    Last,
    /// How many hits.
    Count,
    /// A short ring of records.
    Ring,
}

/// A bounded string a capture reads: a pointer to its first character, its most bytes, its encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextAt {
    /// The pointer: an argument or a field of type `ptr`.
    pub at: Place,
    /// Its most bytes read (at most [`TEXT_MAX`]); it ends at a zero character before that.
    pub max: usize,
    /// UTF-16 (the game's messages); else UTF-8.
    pub utf16: bool,
}

/// What a rule does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// `<op> = place`, `by = operand`.
    Change {
        /// The op.
        op: Op,
        /// The place changed.
        place: Place,
        /// The operand.
        by: Operand,
    },
    /// Fields scaled from the game's own value; given back when the mod stops.
    Keep {
        /// The fields (floats).
        fields: Vec<Place>,
        /// The factor.
        by: Operand,
    },
    /// Places and a bounded string into the site's capture of this name.
    Capture {
        /// The capture's name, which the script reads it by.
        name: String,
        /// What it keeps.
        kind: CaptureKind,
        /// The values.
        values: Vec<Place>,
        /// The string.
        text: Option<TextAt>,
    },
    /// The site's answer (a serial site whose form reads one).
    Answer(Operand),
}

/// One rule as written.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleDef {
    /// The site's name.
    pub site: String,
    /// Its comparisons, all of which must hold.
    pub when: Vec<Compare>,
    /// What it does.
    pub action: Action,
}

/// A mod's rules read, or the first fault: which rule (from 1) and what.
pub fn parse(text: &str) -> Result<Vec<RuleDef>, String> {
    if text.len() > TEXT_BYTES {
        return Err(format!("{} bytes, past the {TEXT_BYTES} a rules text holds", text.len()));
    }
    let root: Table = text.parse().map_err(|e: toml::de::Error| format!("not TOML: {}", e.message()))?;
    match root.get("format").and_then(Value::as_integer) {
        Some(FORMAT) => {}
        Some(n) => return Err(format!("format = {n}: this Claysong reads format = {FORMAT}")),
        None => return Err(format!("format = {FORMAT} first")),
    }
    if let Some(k) = root.keys().find(|k| *k != "format" && *k != "rule") {
        return Err(format!("{k}: a rules text holds format and [[rule]]s"));
    }
    let rows = match root.get("rule") {
        None => return Ok(Vec::new()),
        Some(Value::Array(a)) => a,
        Some(_) => return Err("rule: [[rule]] tables".into()),
    };
    if rows.len() > RULES_A_MOD {
        return Err(format!("{} rules, at most {RULES_A_MOD} a mod", rows.len()));
    }
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let r = r.as_table().ok_or_else(|| format!("rule {}: a table", i + 1))?;
            rule(r).map_err(|e| {
                let site = r.get("site").and_then(Value::as_str).map(|s| format!(" (site {s})")).unwrap_or_default();
                format!("rule {}{site}: {e}", i + 1)
            })
        })
        .collect()
}

const ACTIONS: [&str; 10] = ["set", "scale", "add", "min", "max", "or", "and", "keep", "capture", "answer"];

fn rule(r: &Table) -> Result<RuleDef, String> {
    let site = r.get("site").and_then(Value::as_str).ok_or("site: the site's name")?;
    if !crate::is_name(site) {
        return Err(format!("site {site:?}: dot-separated words (camera.lens)"));
    }
    let actions: Vec<&str> = ACTIONS.iter().copied().filter(|a| r.contains_key(*a)).collect();
    let [action] = actions[..] else {
        return Err(format!("one of {} (it has {})", ACTIONS.join(", "), actions.len()));
    };
    let mut allowed = vec!["site", "when", action];
    if Op::ALL.iter().any(|(_, n)| *n == action) {
        allowed.push("by");
    }
    if let Some(k) = r.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("{k}: not a key of a {action} rule ({})", allowed.join(", ")));
    }
    let when = match r.get("when") {
        None => Vec::new(),
        Some(Value::Table(t)) => vec![compare(t)?],
        Some(Value::Array(a)) => {
            if a.len() > WHEN_MAX {
                return Err(format!("when: at most {WHEN_MAX} comparisons"));
            }
            a.iter()
                .map(|c| c.as_table().ok_or_else(|| "when: a comparison is a table".to_string()).and_then(compare))
                .collect::<Result<_, _>>()?
        }
        Some(_) => return Err("when: a comparison, or an array of them".into()),
    };
    let value = r.get(action).ok_or("the rule's action")?;
    let action = match action {
        "keep" => {
            let k = value.as_table().ok_or("keep: { fields = [...], by = ... }")?;
            if let Some(x) = k.keys().find(|x| *x != "fields" && *x != "by") {
                return Err(format!("keep.{x}: keep holds fields and by"));
            }
            let fields = k.get("fields").and_then(Value::as_array).ok_or("keep.fields: an array of fields")?;
            if fields.is_empty() || fields.len() > KEEP_FIELDS {
                return Err(format!("keep.fields: 1 to {KEEP_FIELDS} fields"));
            }
            let fields = fields.iter().map(place_value).collect::<Result<Vec<_>, _>>()?;
            if let Some(f) = fields.iter().find(|f| !f.is_field()) {
                return Err(format!("keep.fields: {f:?} is an argument: keep scales fields (an argument is scaled)"));
            }
            Action::Keep { fields, by: operand(k.get("by").ok_or("keep.by: the factor")?)? }
        }
        "capture" => capture(value.as_table().ok_or("capture: a table")?)?,
        "answer" => Action::Answer(operand(value)?),
        op => {
            let op = Op::ALL.iter().find(|(_, n)| *n == op).map(|(o, _)| *o).unwrap_or(Op::Set);
            let place = place_value(value)?;
            Action::Change { op, place, by: operand(r.get("by").ok_or("by: the operand")?)? }
        }
    };
    Ok(RuleDef { site: site.to_owned(), when, action })
}

fn compare(t: &Table) -> Result<Compare, String> {
    let place = match (t.get("arg"), t.get("field")) {
        (Some(a), None) => {
            let p = place_value(a)?;
            if p.is_field() {
                return Err("when: arg names an argument (a field is field = ...)".into());
            }
            p
        }
        (None, Some(f)) => {
            let p = place_value(f)?;
            if !p.is_field() {
                return Err("when: field is a field (an argument is arg = ...)".into());
            }
            p
        }
        _ => return Err("when: a comparison reads one arg or one field".into()),
    };
    let cmps: Vec<(Cmp, &Value)> = Cmp::ALL.iter().filter_map(|(c, n)| t.get(*n).map(|v| (*c, v))).collect();
    let [(cmp, with)] = cmps[..] else { return Err("when: one of eq, ne, lt, le, gt, ge".into()) };
    if t.len() != 2 {
        return Err("when: a comparison holds its arg or field and one of eq, ne, lt, le, gt, ge".into());
    }
    Ok(Compare { place, cmp, with: operand(with)? })
}

fn capture(c: &Table) -> Result<Action, String> {
    const KEYS: [&str; 4] = ["name", "kind", "values", "text"];
    if let Some(k) = c.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!("capture.{k}: capture holds {}", KEYS.join(", ")));
    }
    let name = c.get("name").and_then(Value::as_str).ok_or("capture.name: what the script reads it by")?;
    if !crate::snapshot::name_ok(name) {
        return Err(format!("capture.name {name:?}: a lower-case letter then letters and digits"));
    }
    let kind = match c.get("kind").map(|v| v.as_str()) {
        None | Some(Some("last")) => CaptureKind::Last,
        Some(Some("count")) => CaptureKind::Count,
        Some(Some("ring")) => CaptureKind::Ring,
        Some(_) => return Err("capture.kind: last, count or ring".into()),
    };
    let values = match c.get("values") {
        None => Vec::new(),
        Some(Value::Array(a)) if a.len() <= CAPTURE_VALUES => a.iter().map(place_value).collect::<Result<_, _>>()?,
        Some(_) => return Err(format!("capture.values: at most {CAPTURE_VALUES} places")),
    };
    let text = match c.get("text") {
        None => None,
        Some(Value::Table(t)) => {
            if let Some(k) = t.keys().find(|k| !["at", "max", "utf16"].contains(&k.as_str())) {
                return Err(format!("capture.text.{k}: text holds at, max and utf16"));
            }
            let at = place_value(t.get("at").ok_or("capture.text.at: the pointer to its first character")?)?;
            let max = match t.get("max") {
                None => TEXT_MAX,
                Some(Value::Integer(n)) if (1..=TEXT_MAX as i64).contains(n) => *n as usize,
                Some(_) => return Err(format!("capture.text.max: 1 to {TEXT_MAX} bytes")),
            };
            let utf16 = match t.get("utf16") {
                None => false,
                Some(Value::Boolean(b)) => *b,
                Some(_) => return Err("capture.text.utf16: true or false".into()),
            };
            Some(TextAt { at, max, utf16 })
        }
        Some(_) => return Err("capture.text: { at = ..., max = ..., utf16 = ... }".into()),
    };
    if kind != CaptureKind::Count && values.is_empty() && text.is_none() {
        return Err("capture: values or text (or kind = \"count\")".into());
    }
    Ok(Action::Capture { name: name.to_owned(), kind, values, text })
}

fn place_value(v: &Value) -> Result<Place, String> {
    place(v.as_str().ok_or("a place is text: an argument (\"time\", \"s0\") or a field (\"anim+0x8:u32\")")?)
}

/// A place's text read: an argument by name or register, or a field (`"[anim+0x28]+0x38:f32"`).
pub fn place(s: &str) -> Result<Place, String> {
    let bad = || {
        format!(
            "{:?}: an argument (time, s0) or a field: a pointer argument, + an offset, : a type (anim+0x8:u32), with \
             one pointer more in brackets at most ([anim+0x28]+0x38:f32)",
            s.chars().take(64).collect::<String>()
        )
    };
    let Some((path, ty)) = s.rsplit_once(':') else {
        return if word(s) { Ok(Place::Arg(s.to_owned())) } else { Err(bad()) };
    };
    let ty = crate::table::ArgType::by_name(ty).ok_or_else(bad)?;
    // (an inner bracket first: "[root+o1]+o2"; else "root+o1")
    let offsets = if let Some(rest) = path.strip_prefix('[') {
        let (inner, outer) = rest.split_once(']').ok_or_else(bad)?;
        if inner.contains('[') {
            return Err(format!("{}: at most {DEPTH} pointers deep (one in brackets)", bad()));
        }
        let (root, o1) = root_offset(inner).ok_or_else(bad)?;
        // (a tag cleared from the pointer read: "]&~3", before its offset)
        let (clear, outer) = match outer.strip_prefix("&~") {
            None => (0, outer),
            Some(m) => {
                let end = m.find('+').unwrap_or(m.len());
                (offset(&m[..end]).ok_or_else(bad)?, &m[end..])
            }
        };
        let o2 = if outer.is_empty() { 0 } else { offset(outer.strip_prefix('+').ok_or_else(bad)?).ok_or_else(bad)? };
        (root, vec![o1, o2], clear)
    } else {
        let (root, o) = root_offset(path).ok_or_else(bad)?;
        (root, vec![o], 0)
    };
    let (root, mut offsets, clear) = offsets;
    offsets.shrink_to_fit();
    Ok(Place::Field { root, offsets, ty, clear })
}

fn word(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase()) && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric())
}

fn root_offset(s: &str) -> Option<(String, u64)> {
    match s.split_once('+') {
        None => word(s).then(|| (s.to_owned(), 0)),
        Some((r, o)) if word(r) => Some((r.to_owned(), offset(o)?)),
        Some(_) => None,
    }
}

fn offset(s: &str) -> Option<u64> {
    let v = match s.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16).ok()?,
        None => s.parse().ok()?,
    };
    (v < 1 << 20).then_some(v)
}

fn operand(v: &Value) -> Result<Operand, String> {
    match v {
        Value::Integer(n) => Ok(Operand::Num(*n as f64)),
        Value::Float(f) if f.is_finite() => Ok(Operand::Num(*f)),
        Value::Boolean(b) => Ok(Operand::Num(f64::from(u8::from(*b)))),
        Value::String(s) => {
            let bad = || format!("{s:?}: a number, or a snapshot value (snapshot.speed, snapshot.heights[2])");
            let rest = s.strip_prefix("snapshot.").ok_or_else(bad)?;
            let (name, index) = match rest.split_once('[') {
                None => (rest, 0),
                Some((n, i)) => (n, i.strip_suffix(']').and_then(|i| i.parse().ok()).ok_or_else(bad)?),
            };
            if !crate::snapshot::name_ok(name) {
                return Err(bad());
            }
            Ok(Operand::Snapshot { name: name.to_owned(), index })
        }
        _ => Err("an operand: a finite number, true or false, or a snapshot value".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ArgType;

    #[test]
    fn places_are_arguments_or_fields_two_pointers_deep_at_most() {
        assert_eq!(place("time"), Ok(Place::Arg("time".into())));
        assert_eq!(place("s0"), Ok(Place::Arg("s0".into())));
        assert_eq!(
            place("anim+0x8:u32"),
            Ok(Place::Field { root: "anim".into(), offsets: vec![8], ty: ArgType::U32, clear: 0 })
        );
        assert_eq!(
            place("[anim+0x28]+0x38:f32"),
            Ok(Place::Field { root: "anim".into(), offsets: vec![0x28, 0x38], ty: ArgType::F32, clear: 0 })
        );
        assert_eq!(
            place("[x19]:u64"),
            Ok(Place::Field { root: "x19".into(), offsets: vec![0, 0], ty: ArgType::U64, clear: 0 })
        );
        assert_eq!(
            place("[wait+0xe8]&~3:ptr"),
            Ok(Place::Field { root: "wait".into(), offsets: vec![0xe8, 0], ty: ArgType::Ptr, clear: 3 }),
            "a tagged pointer (a menu screen's name)"
        );
        assert_eq!(
            place("[wait+0xe8]&~0x3+0x10:u32"),
            Ok(Place::Field { root: "wait".into(), offsets: vec![0xe8, 0x10], ty: ArgType::U32, clear: 3 })
        );
        assert!(place("wait+0xe8&~3:ptr").is_err(), "a tag is cleared from a pointer read in brackets");
        assert!(place("[[anim+8]+8]+8:u32").is_err(), "three deep");
        assert!(place("anim+0x8").is_err(), "a field has a type");
        assert!(place("anim+0x8:f16").is_err());
        assert!(place("Anim").is_err());
        assert!(place("anim+0x1000000:u32").is_err(), "an offset under 1 MB");
    }

    #[test]
    fn rules_of_each_template_are_read() {
        let rules = parse(
            r#"format = 1
[[rule]]
site = "camera.lens"
when = { arg = "angle", lt = 120 }
scale = "angle"
by = "snapshot.fov"

[[rule]]
site = "camera.lens"
when = [{ arg = "camera", ne = 0 }, { field = "[camera+0x28]+0x08:u64", ne = 0 }]
keep = { fields = ["[camera+0x28]+0x28:f32", "[camera+0x28]+0x38:f32"], by = "snapshot.size" }

[[rule]]
site = "title.name"
capture = { name = "title", text = { at = "name", max = 32, utf16 = true } }
"#,
        )
        .unwrap();
        assert_eq!(rules.len(), 3);
        assert_eq!(rules[0].when.len(), 1);
        assert!(
            matches!(&rules[0].action, Action::Change { op: Op::Scale, place: Place::Arg(a), by: Operand::Snapshot { name, .. } } if a == "angle" && name == "fov")
        );
        assert!(matches!(&rules[1].action, Action::Keep { fields, .. } if fields.len() == 2));
        assert!(matches!(
            &rules[2].action,
            Action::Capture { kind: CaptureKind::Last, text: Some(TextAt { max: 32, utf16: true, .. }), .. }
        ));
    }

    #[test]
    fn a_rule_does_one_thing_with_its_own_keys() {
        let one = |body: &str| parse(&format!("format = 1\n[[rule]]\nsite = \"a.b\"\n{body}\n"));
        assert!(one("set = \"x\"\nby = 1").is_ok());
        assert!(one("set = \"x\"\nscale = \"y\"\nby = 1").unwrap_err().contains("one of"));
        assert!(one("set = \"x\"").unwrap_err().contains("by"));
        assert!(one("answer = 1\nby = 2").unwrap_err().contains("not a key"));
        assert!(one("keep = { fields = [\"x\"], by = 2 }").unwrap_err().contains("argument"));
        assert!(one("capture = { name = \"c\" }").unwrap_err().contains("values or text"));
        assert!(one("capture = { name = \"c\", kind = \"count\" }").is_ok());
        assert!(one("set = \"x\"\nby = \"speed\"").is_err(), "a snapshot value is snapshot.<name>");
        assert!(one("set = \"x\"\nby = 1\nwhen = { arg = \"y\", ne = 0, eq = 1 }").is_err());
        assert!(parse("[[rule]]\nsite = \"a.b\"\nset = \"x\"\nby = 1\n").unwrap_err().contains("format"));
        assert!(parse("format = 2\n").unwrap_err().contains("format = 1"));
        assert_eq!(parse("format = 1\n"), Ok(Vec::new()));
    }
}
