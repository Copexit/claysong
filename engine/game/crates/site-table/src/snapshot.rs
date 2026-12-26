//! A mod's snapshot's layout: the values and small tables its `mod.toml` declares (`"snapshot"`), by name and type,
//! each element one 64-bit word. Read by the manifest's reader, the rules' reader ([`crate::rules`]) and the game's
//! cells (`game_sites::snapshot`), which hold the words.

/// Words one snapshot holds at most (its values and its tables' elements together).
pub const WORDS: usize = 256;
/// Fields one layout declares at most.
pub const FIELDS: usize = 64;
/// Elements one table field holds at most (`"f32[64]"`).
pub const TABLE_LEN: usize = 64;
/// A field's name's most bytes.
pub const NAME_MAX: usize = 32;

/// A snapshot value's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapType {
    /// A float: its bits.
    F32,
    /// A 32-bit signed number, sign-extended.
    I32,
    /// A 32-bit unsigned number.
    U32,
    /// 0 or 1.
    Bool,
}

named_enum::named_enum!(SnapType { F32 => "f32", I32 => "i32", U32 => "u32", Bool => "bool" });

impl SnapType {
    /// The word a number is kept as, `None` when this type does not hold it (out of range, or not whole for an
    /// integer, or not finite for a float).
    #[must_use]
    pub fn word(self, v: f64) -> Option<u64> {
        match self {
            SnapType::F32 => (v.is_finite() && v.abs() <= f64::from(f32::MAX)).then(|| u64::from((v as f32).to_bits())),
            SnapType::I32 => (v.fract() == 0.0 && v >= f64::from(i32::MIN) && v <= f64::from(i32::MAX))
                .then(|| i64::from(v as i32) as u64),
            SnapType::U32 => (v.fract() == 0.0 && v >= 0.0 && v <= f64::from(u32::MAX)).then(|| u64::from(v as u32)),
            SnapType::Bool => None,
        }
    }

    /// A word of this type as a number.
    #[must_use]
    pub fn number(self, w: u64) -> f64 {
        match self {
            SnapType::F32 => f64::from(f32::from_bits(w as u32)),
            SnapType::I32 => f64::from(w as u32 as i32),
            SnapType::U32 => f64::from(w as u32),
            SnapType::Bool => f64::from(u8::from(w != 0)),
        }
    }
}

/// One declared field: its name, type, how many elements (1 for a value) and its first word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Its name (`"speed"`).
    pub name: String,
    /// Its elements' type.
    pub ty: SnapType,
    /// How many elements: 1 for a value, the table's length for `"f32[8]"`.
    pub len: usize,
    /// Its table form was declared (`"f32[1]"` is a table of one).
    pub table: bool,
    /// Its first word.
    pub at: usize,
}

/// A snapshot's layout, as its `mod.toml` declares it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Layout {
    fields: Vec<Field>,
    words: usize,
}

impl Layout {
    /// The layout of these `(name, type)` pairs, in order (`("speed", "f32")`, `("heights", "f32[8]")`), or what is
    /// wrong with the first pair that is not one.
    pub fn parse<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Layout, String> {
        let mut l = Layout::default();
        for (name, ty) in pairs {
            if l.fields.len() >= FIELDS {
                return Err(format!("at most {FIELDS} fields"));
            }
            if !name_ok(name) {
                return Err(format!(
                    "{:?}: a field's name is a lower-case letter then letters and digits, at most {NAME_MAX} bytes",
                    name.chars().take(40).collect::<String>()
                ));
            }
            if l.field(name).is_some() {
                return Err(format!("{name}: declared twice"));
            }
            let (base, len, table) = match ty.split_once('[') {
                None => (ty, 1, false),
                Some((b, rest)) => {
                    let n = rest
                        .strip_suffix(']')
                        .and_then(|n| n.parse::<usize>().ok())
                        .filter(|n| (1..=TABLE_LEN).contains(n));
                    let Some(n) = n else {
                        return Err(format!("{name}: a table is <type>[1 to {TABLE_LEN}] (\"f32[8]\")"));
                    };
                    (b, n, true)
                }
            };
            let Some(t) = SnapType::by_name(base) else {
                return Err(format!(
                    "{name}: {:?} is not f32, i32, u32 or bool (or a table of one)",
                    ty.chars().take(24).collect::<String>()
                ));
            };
            if l.words + len > WORDS {
                return Err(format!("{name}: a snapshot holds at most {WORDS} values, tables' elements included"));
            }
            l.fields.push(Field { name: name.to_owned(), ty: t, len, table, at: l.words });
            l.words += len;
        }
        Ok(l)
    }

    /// The field of that name.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Its fields, in order.
    #[must_use]
    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    /// How many words its snapshot holds.
    #[must_use]
    pub fn words(&self) -> usize {
        self.words
    }

    /// Nothing declared.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

/// Whether `s` is a snapshot field's name: a lower-case letter, then ASCII letters and digits, at most
/// [`NAME_MAX`] bytes.
#[must_use]
pub fn name_ok(s: &str) -> bool {
    s.len() <= NAME_MAX
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars().all(|c| c.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_is_read_in_order_with_its_tables() {
        let l = Layout::parse([("speed", "f32"), ("heights", "f32[8]"), ("on", "bool")]).unwrap();
        assert_eq!(l.words(), 10);
        let h = l.field("heights").unwrap();
        assert_eq!((h.at, h.len, h.table, h.ty), (1, 8, true, SnapType::F32));
        assert_eq!(l.field("on").unwrap().at, 9);
        assert!(Layout::parse([("Speed", "f32")]).is_err(), "a lower-case letter first");
        assert!(Layout::parse([("a", "f32"), ("a", "u32")]).is_err(), "declared twice");
        assert!(Layout::parse([("a", "f64")]).is_err());
        assert!(Layout::parse([("a", "f32[0]")]).is_err());
        assert!(Layout::parse([("a", "f32[65]")]).is_err());
        let many: Vec<(String, &str)> = (0..5).map(|i| (format!("t{i}"), "u32[64]")).collect();
        assert!(Layout::parse(many.iter().map(|(n, t)| (n.as_str(), *t))).is_err(), "past 256 words");
    }

    #[test]
    fn numbers_are_kept_at_their_type() {
        assert_eq!(SnapType::F32.word(0.5), Some(u64::from(0.5f32.to_bits())));
        assert_eq!(SnapType::I32.word(-2.0), Some((-2i64) as u64));
        assert_eq!(SnapType::I32.number((-2i64) as u64), -2.0);
        assert_eq!(SnapType::U32.word(-1.0), None);
        assert_eq!(SnapType::U32.word(1.5), None);
        assert_eq!(SnapType::F32.word(f64::INFINITY), None);
        assert_eq!(SnapType::F32.word(1e300), None);
    }
}
