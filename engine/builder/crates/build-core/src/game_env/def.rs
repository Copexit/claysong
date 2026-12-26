//! gpu/vk/switches.def's rows, read as gpu/vk/switches.h's `SW`, `GONE` and `SETTING` macros take them: `//` and `/* */` comments
//! anywhere outside a string, a row over several lines, adjacent strings joined. Plain Rust with no dependency: build-core's
//! build script parses the table with it (a table it cannot read is a compile error, never a failure at a start) and
//! writes the crate's copy of it.

/// One row of the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// `SW(name, kind, type, "unset", "summary")`.
    Sw {
        /// The switch's name.
        name: String,
        /// Its kind.
        kind: String,
        /// Its type.
        ty: String,
    },
    /// `GONE(name, "since", "became")`.
    Gone {
        /// The removed switch's name.
        name: String,
        /// The day its reads were deleted.
        since: String,
        /// What a run that still sets it gets.
        became: String,
    },
    /// `SETTING(name, "mod:key")`: a switch that sets a setting for the run (the game's run_set.rs).
    Setting {
        /// The switch's name.
        name: String,
        /// The setting it sets, `mod:key`.
        setting: String,
    },
}

/// The kinds a row may have (switches.h's `Kind`).
pub const KINDS: [&str; 6] = ["diag", "tune", "kill", "attempt", "hw", "player"];
/// The types a row may have.
pub const TYPES: [&str; 5] = ["bool", "int", "float", "string", "enum"];

/// An argument of a row: a word (a name, a kind, a type) or a string.
enum Arg {
    Word(String),
    Text(String),
}

struct Cursor<'a> {
    s: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn line(&self) -> usize {
        1 + self.s[..self.at.min(self.s.len())].iter().filter(|&&c| c == b'\n').count()
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    /// Spaces and comments passed over.
    fn skip(&mut self) -> Result<(), String> {
        loop {
            match (self.peek(), self.s.get(self.at + 1).copied()) {
                (Some(c), _) if c.is_ascii_whitespace() => self.at += 1,
                (Some(b'/'), Some(b'/')) => {
                    while self.peek().is_some_and(|c| c != b'\n') {
                        self.at += 1;
                    }
                }
                (Some(b'/'), Some(b'*')) => {
                    let start = self.line();
                    self.at += 2;
                    loop {
                        match (self.peek(), self.s.get(self.at + 1).copied()) {
                            (Some(b'*'), Some(b'/')) => {
                                self.at += 2;
                                break;
                            }
                            (Some(_), _) => self.at += 1,
                            (None, _) => return Err(format!("line {start}: a comment that does not end")),
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn word(&mut self) -> String {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_') {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.at]).into_owned()
    }

    /// A string literal (the cursor on its `"`), its escapes `\"`, `\\` and `\n` read.
    fn text(&mut self) -> Result<String, String> {
        let line = self.line();
        self.at += 1;
        let mut out = Vec::new();
        loop {
            match self.peek() {
                None | Some(b'\n') => return Err(format!("line {line}: a string that does not end")),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(String::from_utf8_lossy(&out).into_owned());
                }
                Some(b'\\') => {
                    let c =
                        self.s.get(self.at + 1).copied().ok_or(format!("line {line}: a string that does not end"))?;
                    out.push(if c == b'n' { b'\n' } else { c });
                    self.at += 2;
                }
                Some(c) => {
                    out.push(c);
                    self.at += 1;
                }
            }
        }
    }

    /// A macro's arguments, after its `(`: up to its `)`.
    fn args(&mut self) -> Result<Vec<Arg>, String> {
        let mut args = Vec::new();
        loop {
            self.skip()?;
            let line = self.line();
            let arg = match self.peek() {
                Some(b'"') => {
                    // (adjacent strings are one, as C joins them)
                    let mut t = self.text()?;
                    loop {
                        self.skip()?;
                        if self.peek() != Some(b'"') {
                            break;
                        }
                        t.push_str(&self.text()?);
                    }
                    Arg::Text(t)
                }
                Some(c) if c.is_ascii_alphanumeric() || c == b'_' => {
                    let w = self.word();
                    self.skip()?;
                    Arg::Word(w)
                }
                _ => return Err(format!("line {line}: a row's argument is a word or a string")),
            };
            args.push(arg);
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b')') => {
                    self.at += 1;
                    return Ok(args);
                }
                _ => return Err(format!("line {}: a comma or the row's end", self.line())),
            }
        }
    }
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

/// The rows of `def`, in order; the first thing that is none of a row, said with its line.
pub fn parse(def: &str) -> Result<Vec<Entry>, String> {
    let mut c = Cursor { s: def.as_bytes(), at: 0 };
    let mut out = Vec::new();
    loop {
        c.skip()?;
        if c.peek().is_none() {
            return Ok(out);
        }
        let line = c.line();
        let bad = |why: &str| format!("line {line}: {why}");
        let head = c.word();
        c.skip()?;
        if c.peek() != Some(b'(') || !matches!(head.as_str(), "SW" | "GONE" | "SETTING") {
            return Err(bad("neither SW(...), GONE(...) nor SETTING(...)"));
        }
        c.at += 1;
        let args = c.args()?;
        let entry = match (head.as_str(), args.as_slice()) {
            ("SW", [Arg::Word(name), Arg::Word(kind), Arg::Word(ty), Arg::Text(_), Arg::Text(_)]) => {
                if !KINDS.contains(&kind.as_str()) {
                    return Err(bad(&format!("{name}: no kind {kind}")));
                }
                if !TYPES.contains(&ty.as_str()) {
                    return Err(bad(&format!("{name}: no type {ty}")));
                }
                Entry::Sw { name: name.clone(), kind: kind.clone(), ty: ty.clone() }
            }
            ("GONE", [Arg::Word(name), Arg::Text(since), Arg::Text(became)]) => {
                Entry::Gone { name: name.clone(), since: since.clone(), became: became.clone() }
            }
            ("SETTING", [Arg::Word(name), Arg::Text(setting)]) if setting.contains(':') => {
                Entry::Setting { name: name.clone(), setting: setting.clone() }
            }
            ("SW", _) => return Err(bad("SW(name, kind, type, \"unset\", \"summary\")")),
            ("SETTING", _) => return Err(bad("SETTING(name, \"mod:key\")")),
            _ => return Err(bad("GONE(name, \"since\", \"became\")")),
        };
        let (Entry::Sw { name, .. } | Entry::Gone { name, .. } | Entry::Setting { name, .. }) = &entry;
        if !is_name(name) {
            return Err(bad(&format!("{name}: not a switch's name")));
        }
        out.push(entry);
    }
}
