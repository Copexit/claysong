//! JSON as the mods' files hold it, read strictly by the C's rules (`host/mod_json.c`).
//!
//! Every JSON file people, mods and other programs write for the game is read here: a mod's manifest (its `mod.toml`, as JSON),
//! `profile.json` and `trust.json` (by the game and the launcher), the mods' stores and values, a UI batch, and the
//! content files a mod brings (patches, the content stage's plan and declarations, behaviour-tree changes). Each is read
//! by the same rules (RFC 8259, UTF-8 throughout, a byte order mark before the value allowed, escapes decoded, surrogate
//! pairs joined, a lone surrogate and `\u0000` refused), with the limits each file's reader chose ([`Rules`]).
//!
//! [`check`] only judges a text, for the readers that take their tree from elsewhere (serde for the manifest); [`parse`]
//! also gives the tree with each value's place in the text, for the readers that keep what they do not know byte for
//! byte (`profile.json`'s unknown keys, a store's values).

/// How deep arrays and objects may sit inside each other in the manifest, `profile.json` and the content files
/// (`MOD_JSON_DEPTH`).
pub const DEPTH: usize = 64;
/// How many values one array or object of the manifest may hold, and of a content file unless its reader gives another
/// cap (`MOD_JSON_MEMBERS`).
pub const MEMBERS: usize = 4096;
/// The most bytes the manifest or a content file may have (`MOD_JSON_MAX`, `MODRT_MANIFEST_MAX`).
pub const MAX: usize = 1 << 20;

/// Why a text is not JSON a reader takes: what, and where (the line and the column, counted in bytes from 1).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{what} at line {line}, column {column}")]
pub struct JsonError {
    /// What is wrong.
    pub what: String,
    /// Its line, from 1.
    pub line: usize,
    /// Its column in bytes, from 1.
    pub column: usize,
}

/// The limits of one reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// Arrays and objects inside each other, at most.
    pub depth: usize,
    /// Values in one array or object, at most (`None`: any).
    pub members: Option<usize>,
    /// The most bytes of the text (`None`: any).
    pub max_bytes: Option<usize>,
    /// A key twice in one object is refused (the manifest: parsers disagree on which one counts). Otherwise both are
    /// kept, in order.
    pub refuse_duplicate_keys: bool,
    /// A number's text of 64 bytes or more is refused (the manifest; the content files take it, its nearest double).
    pub refuse_long_numbers: bool,
    /// A number too large for a double is refused (the manifest, the content files), else read as an infinity.
    pub refuse_huge_numbers: bool,
}

impl Rules {
    /// The manifest's reader (`host/mod_json.c`).
    pub const MANIFEST: Rules = Rules {
        depth: DEPTH,
        members: Some(MEMBERS),
        max_bytes: Some(MAX),
        refuse_duplicate_keys: true,
        refuse_long_numbers: true,
        refuse_huge_numbers: true,
    };
    /// The files a mod brings for the game's content (patches, the content stage's plan and declarations,
    /// behaviour-tree changes): as the manifest's, but a number of any length (its reader's cap of members is often its
    /// own: `Rules { members: Some(n), ..Rules::CONTENT }`).
    pub const CONTENT: Rules = Rules {
        depth: DEPTH,
        members: Some(MEMBERS),
        max_bytes: Some(MAX),
        refuse_duplicate_keys: true,
        refuse_long_numbers: false,
        refuse_huge_numbers: true,
    };
    /// `profile.json`'s and `trust.json`'s reader (`host/mods_list.c`): keys twice are kept, any count, any number.
    pub const LIST: Rules = Rules {
        depth: DEPTH,
        members: None,
        max_bytes: None,
        refuse_duplicate_keys: false,
        refuse_long_numbers: false,
        refuse_huge_numbers: false,
    };
    /// A mod's value (a store's, a setting's): `LSAPI_VALUE_DEPTH` deep, keys twice kept as `JSON.parse` keeps them.
    pub const VALUE: Rules = Rules {
        depth: 64,
        members: None,
        max_bytes: None,
        refuse_duplicate_keys: false,
        refuse_long_numbers: false,
        refuse_huge_numbers: false,
    };
}

/// What a value is.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number (its value as a double; its text is the span's).
    Number(f64),
    /// A string, decoded.
    String(String),
    /// An array's values, in order.
    Array(Vec<Node>),
    /// An object's members, in the text's order (a key twice kept twice unless the rules refuse it).
    Object(Vec<(String, Node)>),
}

/// One value of a text, with where it is: `text[start..end]` is its JSON text exactly as written.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// What it is.
    pub kind: Kind,
    /// Its first byte in the text.
    pub start: usize,
    /// One past its last byte.
    pub end: usize,
}

impl Node {
    /// An object's value of `key` (the first, when it has the key twice), `None` for none or not an object.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Node> {
        match &self.kind {
            Kind::Object(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// A string's text.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match &self.kind {
            Kind::String(s) => Some(s),
            _ => None,
        }
    }

    /// A number's value.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        match self.kind {
            Kind::Number(n) => Some(n),
            _ => None,
        }
    }

    /// Its text in `text` (the text it was parsed from).
    #[must_use]
    pub fn raw<'t>(&self, text: &'t str) -> &'t str {
        &text[self.start..self.end]
    }
}

/// Whether `text` is one JSON value by `rules`, nothing after it but white space.
pub fn check(text: &[u8], rules: Rules) -> Result<(), JsonError> {
    // (the same reading as parse's, the tree not built: no string, array or object kept but an object's keys, when
    // the rules refuse one twice. A UI batch is checked so every flush)
    scan(text, rules, false).map(|_| ())
}

/// The value of `text` by `rules`, with its places in the text (a byte order mark before it is skipped: the places
/// count it).
pub fn parse(text: &str, rules: Rules) -> Result<Node, JsonError> {
    parse_bytes(text.as_bytes(), rules)
}

/// The same over bytes that may not be UTF-8 (refused where they are not).
pub fn parse_bytes(text: &[u8], rules: Rules) -> Result<Node, JsonError> {
    scan(text, rules, true)
}

/// The value of `text`, its tree built when `keep` (else a node of the right places, its kind `Null`).
fn scan(text: &[u8], rules: Rules, keep: bool) -> Result<Node, JsonError> {
    let mut s = Scan { t: text, p: 0, rules, keep };
    if let Some(max) = rules.max_bytes
        && text.len() > max
    {
        return Err(s.fail(format!("a file larger than {max} bytes")));
    }
    if text.starts_with(b"\xEF\xBB\xBF") {
        s.p = 3;
    }
    let root = s.value(0)?;
    s.space();
    if s.p != text.len() {
        return Err(s.fail("text after the value"));
    }
    Ok(root)
}

struct Scan<'a> {
    t: &'a [u8],
    p: usize,
    rules: Rules,
    /// The tree built (parse), or only judged (check).
    keep: bool,
}

impl Scan<'_> {
    fn fail(&self, what: impl Into<String>) -> JsonError {
        let (mut line, mut column) = (1, 1);
        for &c in &self.t[..self.p.min(self.t.len())] {
            if c == b'\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        JsonError { what: what.into(), line, column }
    }

    fn space(&mut self) {
        while self.p < self.t.len() && matches!(self.t[self.p], b' ' | b'\t' | b'\r' | b'\n') {
            self.p += 1;
        }
    }

    fn at(&self) -> Option<u8> {
        self.t.get(self.p).copied()
    }

    fn value(&mut self, depth: usize) -> Result<Node, JsonError> {
        self.space();
        let Some(c) = self.at() else { return Err(self.fail("the text ends early")) };
        let start = self.p;
        let kind = match c {
            b'{' | b'[' => return self.container(depth),
            b'"' => {
                let t = self.string(self.keep)?;
                if self.keep { Kind::String(t) } else { Kind::Null }
            }
            b'-' | b'0'..=b'9' => Kind::Number(self.number()?),
            _ => {
                let rest = &self.t[self.p..];
                let (kind, n) = if rest.starts_with(b"true") {
                    (Kind::Bool(true), 4)
                } else if rest.starts_with(b"false") {
                    (Kind::Bool(false), 5)
                } else if rest.starts_with(b"null") {
                    (Kind::Null, 4)
                } else {
                    return Err(self.fail("not JSON"));
                };
                self.p += n;
                kind
            }
        };
        Ok(Node { kind, start, end: self.p })
    }

    fn container(&mut self, depth: usize) -> Result<Node, JsonError> {
        let start = self.p;
        let object = self.t[self.p] == b'{';
        let close = if object { b'}' } else { b']' };
        if depth >= self.rules.depth {
            return Err(self.fail(format!("nested deeper than {}", self.rules.depth)));
        }
        self.p += 1;
        self.space();
        let mut items = Vec::new();
        let mut members = Vec::new();
        // (when the tree is not kept: the values counted, and an object's keys kept only to find one twice)
        let mut count = 0usize;
        let mut keys: Vec<String> = Vec::new();
        let want_keys = object && self.rules.refuse_duplicate_keys;
        if self.at() == Some(close) {
            self.p += 1;
        } else {
            loop {
                let key = if object {
                    self.space();
                    if self.at() != Some(b'"') {
                        return Err(self.fail("an object's key that is not a string"));
                    }
                    let k = self.string(self.keep || want_keys)?;
                    self.space();
                    if self.at() != Some(b':') {
                        return Err(self.fail("no ':' after a key"));
                    }
                    self.p += 1;
                    Some(k)
                } else {
                    None
                };
                let v = self.value(depth + 1)?;
                count += 1;
                match key {
                    Some(k) if self.keep => members.push((k, v)),
                    Some(k) if want_keys => keys.push(k),
                    Some(_) => {}
                    None if self.keep => items.push(v),
                    None => {}
                }
                if let Some(cap) = self.rules.members
                    && count > cap
                {
                    return Err(
                        self.fail(format!("more than {cap} values in one {}", if object { "object" } else { "array" }))
                    );
                }
                self.space();
                match self.at() {
                    Some(b',') => self.p += 1,
                    Some(c) if c == close => {
                        self.p += 1;
                        break;
                    }
                    _ => {
                        return Err(self.fail(if object {
                            "no ',' or '}' in an object"
                        } else {
                            "no ',' or ']' in an array"
                        }));
                    }
                }
            }
        }
        if want_keys && count > 1 {
            // (sorted, not each with every earlier one: a file of a hundred thousand keys took seconds that way)
            let mut keys: Vec<&str> = if self.keep {
                members.iter().map(|(k, _)| k.as_str()).collect()
            } else {
                keys.iter().map(String::as_str).collect()
            };
            keys.sort_unstable();
            if let Some(w) = keys.windows(2).find(|w| w[0] == w[1]) {
                // (its first 60 bytes, cut back to a character's start: the C's `%.60s`)
                let twice = cut(w[0], 60);
                return Err(self.fail(format!("the key \"{twice}\" twice in one object")));
            }
        }
        let kind = if object { Kind::Object(members) } else { Kind::Array(items) };
        Ok(Node { kind, start, end: self.p })
    }

    fn hex4(&mut self) -> Option<u32> {
        let h = self.t.get(self.p..self.p + 4)?;
        let mut v = 0;
        for &c in h {
            v = v * 16 + char::from(c).to_digit(16)?;
        }
        self.p += 4;
        Some(v)
    }

    /// At the opening quote: the decoded string (when `keep`; else only judged, "" given), past its closing quote.
    fn string(&mut self, keep: bool) -> Result<String, JsonError> {
        self.p += 1;
        let mut out = Vec::new();
        loop {
            let Some(c) = self.at() else { return Err(self.fail("a string without its end")) };
            match c {
                b'"' => {
                    self.p += 1;
                    // (every byte put in was checked UTF-8, or made from a scalar value)
                    return String::from_utf8(out).map_err(|_| self.fail("text that is not UTF-8"));
                }
                0..0x20 => return Err(self.fail("a control character in a string")),
                b'\\' => {
                    self.p += 1;
                    let Some(e) = self.at() else { return Err(self.fail("a string without its end")) };
                    self.p += 1;
                    let ch = match e {
                        b'"' | b'\\' | b'/' => char::from(e),
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.escape()?,
                        _ => return Err(self.fail("a bad escape in a string")),
                    };
                    if keep {
                        let mut b = [0; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
                    }
                }
                _ => {
                    let n = utf8_len(&self.t[self.p..]);
                    if n == 0 {
                        return Err(self.fail("text that is not UTF-8"));
                    }
                    if keep {
                        out.extend_from_slice(&self.t[self.p..self.p + n]);
                    }
                    self.p += n;
                }
            }
        }
    }

    /// After `\u`: the character, a surrogate pair joined.
    fn escape(&mut self) -> Result<char, JsonError> {
        let Some(mut v) = self.hex4() else { return Err(self.fail("a bad \\u escape")) };
        if (0xDC00..=0xDFFF).contains(&v) {
            return Err(self.fail("a lone surrogate"));
        }
        if (0xD800..=0xDBFF).contains(&v) {
            if self.t.get(self.p..self.p + 2) != Some(b"\\u") {
                return Err(self.fail("a lone surrogate"));
            }
            self.p += 2;
            match self.hex4() {
                Some(lo) if (0xDC00..=0xDFFF).contains(&lo) => v = 0x10000 + ((v - 0xD800) << 10) + (lo - 0xDC00),
                _ => return Err(self.fail("a lone surrogate")),
            }
        }
        if v == 0 {
            return Err(self.fail("\\u0000 in a string"));
        }
        char::from_u32(v).ok_or_else(|| self.fail("a bad \\u escape"))
    }

    /// `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`
    fn number(&mut self) -> Result<f64, JsonError> {
        let t = self.t;
        let digit = |i: usize| t.get(i).is_some_and(u8::is_ascii_digit);
        let mut q = self.p;
        if t[q] == b'-' {
            q += 1;
        }
        if !digit(q) {
            return Err(self.fail("a bad number"));
        }
        if t[q] == b'0' {
            q += 1;
        } else {
            while digit(q) {
                q += 1;
            }
        }
        if t.get(q) == Some(&b'.') {
            q += 1;
            if !digit(q) {
                return Err(self.fail("a bad number"));
            }
            while digit(q) {
                q += 1;
            }
        }
        if matches!(t.get(q), Some(b'e' | b'E')) {
            q += 1;
            if matches!(t.get(q), Some(b'+' | b'-')) {
                q += 1;
            }
            if !digit(q) {
                return Err(self.fail("a bad number"));
            }
            while digit(q) {
                q += 1;
            }
        }
        if self.rules.refuse_long_numbers && q - self.p >= 64 {
            return Err(self.fail("a number too long"));
        }
        // (ASCII digits, signs, '.' and 'e': UTF-8, and Rust's parse takes JSON's grammar)
        let v: f64 = std::str::from_utf8(&t[self.p..q]).ok().and_then(|s| s.parse().ok()).unwrap_or(f64::INFINITY);
        if self.rules.refuse_huge_numbers && !v.is_finite() {
            return Err(self.fail("a number too large"));
        }
        self.p = q;
        Ok(v)
    }
}

/// The first `max` bytes of `s`, cut back to a character's start.
fn cut(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The length of the well-formed UTF-8 sequence that starts `b` (1 to 4), 0 when there is none: no overlong form, no
/// surrogate, nothing past U+10FFFF.
#[must_use]
pub fn utf8_len(b: &[u8]) -> usize {
    let Some(&c) = b.first() else { return 0 };
    if c < 0x80 {
        return 1;
    }
    let n = match c {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return 0,
    };
    match b.get(..n) {
        Some(seq) if std::str::from_utf8(seq).is_ok() => n,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_rules_refuse_what_the_c_refused() {
        let bad = [
            "{\"a\":1,\"a\":2}",
            "\"\\ud800\"",
            "\"\\udc00x\"",
            "\"\\u0000\"",
            "[1,]",
            "{} x",
            "\"\u{1}\"",
            "1e400",
            "01",
        ];
        for t in bad {
            assert!(parse(t, Rules::MANIFEST).is_err(), "{t}");
            // (check, which builds no tree, judges alike, at the same place)
            assert_eq!(
                check(t.as_bytes(), Rules::MANIFEST).unwrap_err(),
                parse(t, Rules::MANIFEST).unwrap_err(),
                "{t}"
            );
        }
        let few = Rules { members: Some(2), ..Rules::MANIFEST };
        for t in ["[1,2,3]", "{\"a\":1,\"b\":2,\"c\":3}", "{\"k\":{\"x\":\"\\u00e9\",\"x\":1}}"] {
            assert_eq!(check(t.as_bytes(), few).unwrap_err(), parse(t, few).unwrap_err(), "{t}");
        }
        assert!(check("{\"a\":[1,\"\\u00e9\",{\"b\":null}],\"c\":\"d\"}".as_bytes(), Rules::MANIFEST).is_ok());
        assert!(parse("\u{feff}{\"a\":[1,2,{\"b\":null}]}", Rules::MANIFEST).is_ok());
        assert!(parse("{\"a\":1,\"a\":2}", Rules::LIST).is_ok(), "the list keeps keys twice");
        let deep = format!("{}{}", "[".repeat(64), "]".repeat(64));
        assert!(parse(&deep, Rules::MANIFEST).is_ok());
        let deeper = format!("{}{}", "[".repeat(65), "]".repeat(65));
        assert!(parse(&deeper, Rules::MANIFEST).is_err());
        let many = format!("[{}0]", "0,".repeat(MEMBERS));
        assert!(parse(&many, Rules::MANIFEST).is_err());
        assert!(parse_bytes(b"\"\xC0\x80\"", Rules::LIST).is_err(), "an overlong form");
        assert!(parse_bytes(b"\"\xED\xA0\x80\"", Rules::LIST).is_err(), "a surrogate in UTF-8");
    }

    #[test]
    fn errors_say_where() {
        let e = parse("{\n  \"a\": x}", Rules::MANIFEST).unwrap_err();
        assert_eq!((e.line, e.column), (2, 8));
    }

    #[test]
    fn spans_are_the_texts_own() {
        let t = "{ \"k\" : [1, 2.50] }";
        let n = parse(t, Rules::LIST).unwrap();
        assert_eq!(n.get("k").unwrap().raw(t), "[1, 2.50]");
        let s = parse("\"a\\u00e9\\ud83d\\ude00\"", Rules::LIST).unwrap();
        assert_eq!(s.as_str(), Some("aé😀"));
    }

    #[test]
    fn content_rules_take_long_numbers_but_no_infinity() {
        let long = format!("1{}", "0".repeat(70));
        assert!(parse(&long, Rules::MANIFEST).is_err());
        assert!(parse(&long, Rules::CONTENT).is_ok());
        assert_eq!(parse("1e999", Rules::CONTENT).unwrap_err().what, "a number too large");
        assert_eq!(parse("1e999", Rules::LIST).unwrap().as_f64(), Some(f64::INFINITY));
    }

    #[test]
    fn a_key_twice_is_named_by_its_first_60_bytes() {
        let key = "\u{e9}".repeat(40);
        let e = parse(&format!("{{\"{key}\":1,\"{key}\":2}}"), Rules::CONTENT).unwrap_err();
        assert_eq!(e.what, format!("the key \"{}\" twice in one object", "\u{e9}".repeat(30)));
    }

    #[test]
    fn keeps_the_size_limit() {
        let mut big = vec![b' '; MAX];
        big[0] = b'1';
        assert!(parse_bytes(&big, Rules::CONTENT).is_ok());
        big.push(b' ');
        let e = parse_bytes(&big, Rules::CONTENT).unwrap_err();
        assert_eq!((e.what.as_str(), e.line, e.column), ("a file larger than 1048576 bytes", 1, 1));
    }
}
