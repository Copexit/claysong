//! Versions (`"1.2.0"`), mods' ids (`"owner/name"`) and the entries of `"dependencies"`.

use std::fmt;

/// The largest part of a version.
pub const VERSION_PART_MAX: u32 = 65_535;
/// The most bytes of an owner or a name in a mod's id.
pub const ID_PART: usize = 64;

/// A version: three whole numbers from 0 to 65535. Ordered part by part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Version {
    /// The first part.
    pub major: u32,
    /// The second part.
    pub minor: u32,
    /// The third part.
    pub patch: u32,
}

impl Version {
    /// A version of these parts.
    #[must_use]
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self { major, minor, patch }
    }

    /// `"1.2.0"`: three whole numbers from 0 to 65535 with no leading zeros. With `allow_short` (a dependency's) it may
    /// stop after one or two (`"2"`, `"2.1"`: the rest 0).
    #[must_use]
    pub fn parse(s: &str, allow_short: bool) -> Option<Self> {
        let mut part = [0u32; 3];
        let mut n = 0;
        let mut rest = s;
        loop {
            let (v, after) = number(rest)?;
            part[n] = v;
            n += 1;
            if after.is_empty() {
                break;
            }
            if n == 3 || !after.starts_with('.') {
                return None;
            }
            rest = &after[1..];
        }
        if n < 3 && !allow_short {
            return None;
        }
        Some(Self::new(part[0], part[1], part[2]))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// One whole number from 0 to 65535 at the start of `s`, no leading zero: it and what follows it.
pub(crate) fn number(s: &str) -> Option<(u32, &str)> {
    let b = s.as_bytes();
    if !b.first().is_some_and(u8::is_ascii_digit) || (b[0] == b'0' && b.get(1).is_some_and(u8::is_ascii_digit)) {
        return None;
    }
    let mut v = 0u32;
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        v = v * 10 + u32::from(b[i] - b'0');
        if v > VERSION_PART_MAX {
            return None;
        }
        i += 1;
    }
    Some((v, &s[i..]))
}

/// A lower-case letter or a digit.
pub(crate) fn lower_or_digit(c: u8) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

/// One part of an id: 1 to 64 of a-z 0-9 . _ -, starting and ending with a letter or a digit, no two of . _ - together.
fn id_part(s: &[u8]) -> bool {
    if s.is_empty() || s.len() > ID_PART || !lower_or_digit(s[0]) || !lower_or_digit(s[s.len() - 1]) {
        return false;
    }
    s.iter().enumerate().all(|(i, &c)| {
        lower_or_digit(c) || (matches!(c, b'-' | b'_' | b'.') && s.get(i + 1).is_some_and(|&n| lower_or_digit(n)))
    })
}

/// Whether `id` is a mod's id: `"owner/name"`, each part as [`ID_PART`] says.
#[must_use]
pub fn id_valid(id: &str) -> bool {
    id.split_once('/').is_some_and(|(owner, name)| id_part(owner.as_bytes()) && id_part(name.as_bytes()))
}

/// What a dependency is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DepKind {
    /// (no prefix) loads after it; does not load without it.
    Required,
    /// `?` loads after it when it loads.
    Optional,
    /// `(?)` the same, not shown to players.
    Hidden,
    /// `!` cannot be enabled together.
    Incompatible,
    /// `~` required, but does not order (breaks a cycle).
    Unordered,
}

impl DepKind {
    /// Whether it needs the other mod to load (required or unordered).
    #[must_use]
    pub fn needs(self) -> bool {
        matches!(self, DepKind::Required | DepKind::Unordered)
    }
}

/// How a dependency's version is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DepOp {
    /// Any version.
    Any,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `=`
    Eq,
    /// `>=`
    Ge,
    /// `>`
    Gt,
}

/// One entry of `"dependencies"`: `"? owner/name >= 1.2"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Dep {
    /// What it is.
    pub kind: DepKind,
    /// The mod's id, or `"claysong"` (the Claysong release).
    pub id: String,
    /// How its version is compared.
    pub op: DepOp,
    /// The version compared with (`op` not [`DepOp::Any`]).
    pub version: Version,
}

impl Dep {
    /// Whether `v` is a version this dependency takes.
    #[must_use]
    pub fn takes(&self, v: Version) -> bool {
        match self.op {
            DepOp::Any => true,
            DepOp::Lt => v < self.version,
            DepOp::Le => v <= self.version,
            DepOp::Eq => v == self.version,
            DepOp::Ge => v >= self.version,
            DepOp::Gt => v > self.version,
        }
    }

    /// Whether it is on the Claysong release, not a mod.
    #[must_use]
    pub fn is_claysong(&self) -> bool {
        self.id == "claysong"
    }

    /// One entry's text read, or why not.
    pub fn parse(s: &str) -> Result<Dep, String> {
        let mut p = s.trim_start_matches(' ');
        let kind = if let Some(r) = p.strip_prefix("(?)") {
            p = r;
            DepKind::Hidden
        } else if let Some(r) = p.strip_prefix('?') {
            p = r;
            DepKind::Optional
        } else if let Some(r) = p.strip_prefix('!') {
            p = r;
            DepKind::Incompatible
        } else if let Some(r) = p.strip_prefix('~') {
            p = r;
            DepKind::Unordered
        } else {
            DepKind::Required
        };
        p = p.trim_start_matches(' ');
        let idn = p.find([' ', '<', '>', '=']).unwrap_or(p.len());
        let id = &p[..idn];
        if id.is_empty() {
            return Err(format!("\"{s}\": no mod named"));
        }
        let claysong = id == "claysong";
        if !claysong && !id_valid(id) {
            return Err(format!("\"{s}\": \"{id}\" is not a mod's id (owner/name)"));
        }
        if claysong && kind != DepKind::Required {
            return Err(format!("\"{s}\": claysong takes no prefix"));
        }
        let mut dep = Dep { kind, id: id.to_owned(), op: DepOp::Any, version: Version::default() };
        p = p[idn..].trim_start_matches(' ');
        if p.is_empty() {
            return Ok(dep);
        }
        let (op, n) = if p.starts_with("<=") {
            (DepOp::Le, 2)
        } else if p.starts_with(">=") {
            (DepOp::Ge, 2)
        } else if p.starts_with('<') {
            (DepOp::Lt, 1)
        } else if p.starts_with('>') {
            (DepOp::Gt, 1)
        } else if p.starts_with('=') && !p[1..].starts_with('=') {
            (DepOp::Eq, 1)
        } else {
            return Err(format!("\"{s}\": not an operator (<, <=, =, >=, >)"));
        };
        p = p[n..].trim_start_matches(' ');
        let vn = p.find(' ').unwrap_or(p.len());
        let ver = &p[..vn];
        if ver.len() >= 32 {
            return Err(format!("\"{s}\": not a version"));
        }
        dep.version = Version::parse(ver, true).ok_or_else(|| format!("\"{s}\": \"{ver}\" is not a version"))?;
        dep.op = op;
        if !p[vn..].trim_start_matches(' ').is_empty() {
            return Err(format!("\"{s}\": something after the version"));
        }
        if kind == DepKind::Incompatible {
            return Err(format!("\"{s}\": an incompatible mod takes no version"));
        }
        Ok(dep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(Version::parse("1.2.0", false), Some(Version::new(1, 2, 0)));
        assert_eq!(Version::parse("2.1", true), Some(Version::new(2, 1, 0)));
        for bad in ["1.2", "01.0.0", "1.0.0-rc1", "1.65536.0", "1.0.0.0", "", "1..0"] {
            assert_eq!(Version::parse(bad, false), None, "{bad}");
        }
        assert!(Version::new(1, 10, 0) > Version::new(1, 9, 9));
    }

    #[test]
    fn ids() {
        for ok in ["a/b", "mooki/hd-grass", "a1/b.c_d"] {
            assert!(id_valid(ok), "{ok}");
        }
        for bad in ["A/b", "a", "a/b/c", "-a/b", "a/b--c", "a/b.", "a/"] {
            assert!(!id_valid(bad), "{bad}");
        }
    }

    #[test]
    fn dependencies() {
        let d = Dep::parse("? a/c >= 1.1").unwrap();
        assert_eq!((d.kind, d.op, d.version), (DepKind::Optional, DepOp::Ge, Version::new(1, 1, 0)));
        assert_eq!(Dep::parse("a/g<2").unwrap().op, DepOp::Lt);
        assert_eq!(Dep::parse("(?) a/d").unwrap().kind, DepKind::Hidden);
        for bad in ["! a/f >= 1.0.0", "? claysong", "a/b == 1.0.0", "a/b >= 1.0.0.0", "a/b >=", "", "nope"] {
            assert!(Dep::parse(bad).is_err(), "{bad}");
        }
        assert!(Dep::parse("a/b >= 1.0.0").unwrap().takes(Version::new(1, 0, 0)));
    }
}
