//! Control tags in a text: the syntax a mod writes a message's colours, icons and pages in, made the message file's
//! own tag bytes, and read back from them. Ported from the tags half of `host/mod_text.c` (at 336075ba, the named
//! tags table).
//!
//! **A text with tags** is UTF-8 where `{{` is a `{` and `}}` a `}`, and `{...}` is a tag:
//!
//! - `{color:<word>}` `{/color}` `{icon:<word>}` `{pause:<0..65535>}` `{name}` `{page}`: named tags (Claysong's own
//!   names), each looked up in a [`Tags`] table;
//! - `{tag:<group>.<type>}` `{tag:<group>.<type>:<hex>}` `{/tag:<group>.<type>}`: a tag by its numbers, as the file
//!   has it, which needs no table.
//!
//! **A message file's tag** is 0x0E, u16 group, u16 type, u16 size and that many bytes of parameters, or a tag's end
//! 0x0F, u16 group, u16 type (in a UTF-16 file each of these a 16-bit unit, the parameters in bytes, an even number of
//! them): the LibMessageStudio format. Which numbers a named tag is in this game is the game's own (the game ships no
//! message project file that names them): [`Tags::game`] holds those of the supported build, found from where each
//! sits in the game's texts. `{pause}` and `{name}` have none in this game and are refused, as is any other name or
//! argument.
//!
//! The numbered form is what [`tagged_text`] gives for a tag the table does not name, so a text read with its tags and
//! written back keeps every byte of them.

use crate::bin::utf8_at;
use crate::text::Encoding;

/// Bytes of a tag's parameters, at most.
pub const TAG_PARAMS: usize = 255;

/// Bytes of a named tag's parameters a table entry holds, at most (the C's `params[16]`).
pub const NAMED_PARAMS: usize = 16;

/// One named tag as the game's files have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag {
    /// Its name: "color", "/color", "icon", "pause", "name" or "page".
    pub name: &'static str,
    /// Its argument ("highlight", "A"; "#" a number, its u16 little-endian the parameters), `None` for none.
    pub arg: Option<&'static str>,
    /// Written as a tag's end (0x0F) rather than a tag.
    pub end: bool,
    /// Its group.
    pub group: u16,
    /// Its type.
    pub ty: u16,
    /// Its parameters (at most [`NAMED_PARAMS`] bytes are used).
    pub params: &'static [u8],
}

/// A table of named tags: what `{color:highlight}` and the others are as bytes. A text is written and read with one,
/// usually [`Tags::game`]; tests give their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tags<'t>(pub &'t [Tag]);

/// The named tags of the supported game build: the LibMessageStudio format's page and colour tags (group 0), and the
/// game's button icons (group 1, type 4, a one-byte glyph). Found on a developer's PC from where each tag sits in the
/// game's own texts, as a file-format fact (as a structure's offset is); docs/dev/reference/content.md says how sure
/// each is. A colour ends as the game writes it: the colour tag again with index 0xFFFF, not a 0x0F end.
const GAME_TAGS: [Tag; 7] = [
    Tag { name: "page", arg: None, end: false, group: 0x00, ty: 0x04, params: &[] },
    Tag { name: "color", arg: Some("highlight"), end: false, group: 0x00, ty: 0x03, params: &[0x00, 0x00] },
    Tag { name: "/color", arg: None, end: false, group: 0x00, ty: 0x03, params: &[0xff, 0xff] },
    Tag { name: "icon", arg: Some("A"), end: false, group: 0x01, ty: 0x04, params: &[0x28] },
    Tag { name: "icon", arg: Some("B"), end: false, group: 0x01, ty: 0x04, params: &[0x27] },
    Tag { name: "icon", arg: Some("ZL"), end: false, group: 0x01, ty: 0x04, params: &[0x0f] },
    Tag { name: "icon", arg: Some("Plus"), end: false, group: 0x01, ty: 0x04, params: &[0x17] },
];

impl Tags<'static> {
    /// The game's own table (above).
    #[must_use]
    pub fn game() -> Tags<'static> {
        Tags(&GAME_TAGS)
    }
}

impl Default for Tags<'static> {
    fn default() -> Self {
        Tags::game()
    }
}

/// Why a text with tags cannot be written. Each message is the C's; `tag` is the tag's text between its braces (its
/// first 60 bytes).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TagError {
    /// A tag with an odd number of parameter bytes, for a UTF-16 file.
    #[error("a tag's parameters are an even number of bytes in a UTF-16 message file")]
    OddParams,
    /// `{tag:...}` or `{/tag:...}` without its numbers.
    #[error("the tag {{{tag}}} names its numbers: {{{}:<group>.<type>}}{} (0 to 65535 each)", tag_word(.end), tag_more(.end))]
    Numbers {
        /// The tag's text.
        tag: String,
        /// A tag's end (`{/tag:...}`).
        end: bool,
    },
    /// `{/tag:G.T:hex}`.
    #[error("the tag {{{tag}}}: a tag's end has no parameters")]
    EndParams {
        /// The tag's text.
        tag: String,
    },
    /// Parameters of a wrong length.
    #[error("the tag {{{tag}}}: its parameters are 1 to 255 bytes, two hex digits each")]
    ParamsLength {
        /// The tag's text.
        tag: String,
    },
    /// Parameters that are not hex.
    #[error("the tag {{{tag}}}: its parameters are hex digits")]
    ParamsHex {
        /// The tag's text.
        tag: String,
    },
    /// A name that is no named tag.
    #[error(
        "the tag {{{tag}}} is not one Claysong knows (color, /color, icon, pause, name, page, or tag:<group>.<type>; \
         {{{{ and }}}} for braces)"
    )]
    Unknown {
        /// The tag's text.
        tag: String,
    },
    /// `{page:...}`, `{name:...}`, `{/color:...}`.
    #[error("the tag {{{tag}}}: {{{name}}} takes nothing after it")]
    TakesNothing {
        /// The tag's text.
        tag: String,
        /// The named tag.
        name: &'static str,
    },
    /// `{pause}` without its number.
    #[error("the tag {{{tag}}}: {{{name}:<n>}} takes a number from 0 to 65535")]
    TakesNumber {
        /// The tag's text.
        tag: String,
        /// The named tag.
        name: &'static str,
    },
    /// `{color}` or `{icon}` without a name.
    #[error("the tag {{{tag}}}: {{{name}:<name>}} takes a name, 1 to 24 letters, digits and _")]
    TakesName {
        /// The tag's text.
        tag: String,
        /// The named tag.
        name: &'static str,
    },
    /// A named tag the table has no entry of at all.
    #[error(
        "the tag {{{tag}}} is not in this build: this game has no such tag (read.text with {{ tags: true }} gives a \
         text's tags as {{tag:<group>.<type>:<hex>}}, which a text may hold)"
    )]
    NotInBuild {
        /// The tag's text.
        tag: String,
    },
    /// A named tag whose argument the table has not.
    #[error("the tag {{{tag}}}: the game has no {name} of that name")]
    NoSuchArg {
        /// The tag's text.
        tag: String,
        /// The named tag.
        name: &'static str,
    },
    /// A lone `}`.
    #[error("a '}}' that ends no tag (}}}} is a '}}')")]
    StrayClose,
    /// A `{` with no tag after it.
    #[error("a '{{' that starts no tag ({{{{ is a '{{'; a tag is {{<name>}})")]
    StrayOpen,
    /// A NUL in the text.
    #[error("a text holds a NUL")]
    Nul,
    /// A control character other than a tab or a line break: the game reads 0x0E and 0x0F as a tag's start, and
    /// would read past the text.
    #[error("a text holds the control character U+{0:04X}: only tabs and line breaks (tags are written {{...}})")]
    Control(u32),
}

/// `tag` or `/tag`, for [`TagError::Numbers`].
fn tag_word(end: &bool) -> &'static str {
    if *end { "/tag" } else { "tag" }
}

/// What else a tag (not a tag's end) may be written as, for [`TagError::Numbers`].
fn tag_more(end: &bool) -> &'static str {
    if *end { "" } else { " or {tag:<group>.<type>:<hex>}" }
}

impl TagError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            TagError::OddParams => "text.tag_odd_params",
            TagError::Numbers { .. } => "text.tag_numbers",
            TagError::EndParams { .. } => "text.tag_end_params",
            TagError::ParamsLength { .. } => "text.tag_params_length",
            TagError::ParamsHex { .. } => "text.tag_params_hex",
            TagError::Unknown { .. } => "text.tag_unknown",
            TagError::TakesNothing { .. } => "text.tag_takes_nothing",
            TagError::TakesNumber { .. } => "text.tag_takes_number",
            TagError::TakesName { .. } => "text.tag_takes_name",
            TagError::NotInBuild { .. } => "text.tag_not_in_build",
            TagError::NoSuchArg { .. } => "text.tag_no_such_arg",
            TagError::StrayClose => "text.stray_close",
            TagError::StrayOpen => "text.stray_open",
            TagError::Nul => "text.nul",
            TagError::Control(_) => "text.control",
        }
    }
}

/// What a named tag takes after its colon.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Arg {
    None,
    Word,
    Number,
}

/// The named tags Claysong knows, and what each takes.
const NAMED: [(&str, Arg); 6] = [
    ("color", Arg::Word),
    ("/color", Arg::None),
    ("icon", Arg::Word),
    ("pause", Arg::Number),
    ("name", Arg::None),
    ("page", Arg::None),
];

/// Where a text's bytes go: nowhere (only checked), or a buffer in an encoding.
struct Sink {
    out: Option<(Encoding, Vec<u8>)>,
}

impl Sink {
    fn unit(&mut self, v: u16) {
        if let Some((enc, b)) = &mut self.out {
            match enc {
                Encoding::Utf8 => b.push(v as u8),
                Encoding::Utf16 => b.extend_from_slice(&v.to_le_bytes()),
            }
        }
    }
    fn bytes(&mut self, d: &[u8]) {
        if let Some((_, b)) = &mut self.out {
            b.extend_from_slice(d);
        }
    }
    fn u16(&mut self, v: u16) {
        self.bytes(&v.to_le_bytes());
    }
    /// One character: its UTF-8 as it is, or its UTF-16 units (a surrogate pair past U+FFFF).
    fn char(&mut self, utf8: &[u8], cp: u32) {
        match self.out.as_ref().map(|(enc, _)| *enc) {
            None => {}
            Some(Encoding::Utf8) => self.bytes(utf8),
            Some(Encoding::Utf16) => {
                if cp >= 0x1_0000 {
                    let c = cp - 0x1_0000;
                    self.u16(0xD800 | (c >> 10) as u16);
                    self.u16(0xDC00 | (c & 0x3FF) as u16);
                } else {
                    self.u16(cp as u16);
                }
            }
        }
    }
    fn utf16(&self) -> bool {
        matches!(self.out, Some((Encoding::Utf16, _)))
    }
    /// A tag's bytes (only checked when there is no buffer).
    fn tag(&mut self, end: bool, group: u16, ty: u16, params: &[u8]) -> Result<(), TagError> {
        if self.utf16() && !params.len().is_multiple_of(2) {
            return Err(TagError::OddParams);
        }
        if self.out.is_none() {
            return Ok(());
        }
        self.unit(if end { 0x0F } else { 0x0E });
        self.u16(group);
        self.u16(ty);
        if !end {
            self.u16(params.len() as u16);
            self.bytes(params);
        }
        Ok(())
    }
}

/// Decimal digits, 1 to 6 of them, at most `max`.
fn number(s: &[u8], max: u32) -> Option<u32> {
    if s.is_empty() || s.len() > 6 || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let v = s.iter().fold(0u32, |v, &c| v * 10 + u32::from(c - b'0'));
    (v <= max).then_some(v)
}

/// The tag's text as its errors show it: its first 60 bytes (cut back to a character's start).
fn shown(t: &str) -> String {
    let mut end = t.len().min(60);
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    t[..end].to_owned()
}

/// One tag, `t` its text between the braces.
fn tag(t: &str, sink: &mut Sink, tags: Tags<'_>) -> Result<(), TagError> {
    let (name, arg) = match t.split_once(':') {
        Some((n, a)) => (n, Some(a)),
        None => (t, None),
    };
    if name == "tag" || name == "/tag" {
        let end = name == "/tag";
        let numbers_error = || TagError::Numbers { tag: shown(t), end };
        let arg = arg.ok_or_else(numbers_error)?;
        let (g, rest) = arg.split_once('.').ok_or_else(numbers_error)?;
        let (ty, hex) = match rest.split_once(':') {
            Some((ty, hex)) => (ty, Some(hex)),
            None => (rest, None),
        };
        let g = number(g.as_bytes(), 65535).ok_or_else(numbers_error)?;
        let ty = number(ty.as_bytes(), 65535).ok_or_else(numbers_error)?;
        let mut params = Vec::new();
        if let Some(h) = hex {
            if end {
                return Err(TagError::EndParams { tag: shown(t) });
            }
            let h = h.as_bytes();
            if h.is_empty() || h.len() % 2 != 0 || h.len() / 2 > TAG_PARAMS {
                return Err(TagError::ParamsLength { tag: shown(t) });
            }
            for pair in h.chunks(2) {
                let digits = std::str::from_utf8(pair).ok().filter(|p| p.bytes().all(|c| c.is_ascii_hexdigit()));
                let byte = digits.and_then(|p| u8::from_str_radix(p, 16).ok());
                params.push(byte.ok_or_else(|| TagError::ParamsHex { tag: shown(t) })?);
            }
        }
        return sink.tag(end, g as u16, ty as u16, &params);
    }
    let Some(&(named, kind)) = NAMED.iter().find(|(n, _)| *n == name) else {
        return Err(TagError::Unknown { tag: shown(t) });
    };
    let mut num = 0;
    match kind {
        Arg::None if arg.is_some() => return Err(TagError::TakesNothing { tag: shown(t), name: named }),
        Arg::Number => {
            num = arg
                .and_then(|a| number(a.as_bytes(), 65535))
                .ok_or_else(|| TagError::TakesNumber { tag: shown(t), name: named })?;
        }
        Arg::Word => {
            let ok = arg.is_some_and(|a| {
                !a.is_empty() && a.len() <= 24 && a.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            });
            if !ok {
                return Err(TagError::TakesName { tag: shown(t), name: named });
            }
        }
        Arg::None => {}
    }
    let mut any = false;
    let found = tags.0.iter().filter(|x| x.name == named).find(|x| {
        any = true;
        match kind {
            Arg::None => x.arg.is_none(),
            Arg::Number => x.arg == Some("#"),
            Arg::Word => x.arg == arg,
        }
    });
    let Some(e) = found else {
        return Err(if any {
            TagError::NoSuchArg { tag: shown(t), name: named }
        } else {
            TagError::NotInBuild { tag: shown(t) }
        });
    };
    if kind == Arg::Number {
        return sink.tag(e.end, e.group, e.ty, &(num as u16).to_le_bytes());
    }
    let n = e.params.len().min(NAMED_PARAMS);
    sink.tag(e.end, e.group, e.ty, &e.params[..n])
}

/// The text with its tags into the sink, its terminator after it.
fn tagged(s: &str, sink: &mut Sink, tags: Tags<'_>) -> Result<(), TagError> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if (c == b'{' || c == b'}') && b.get(i + 1) == Some(&c) {
            sink.char(&b[i..=i], u32::from(c));
            i += 2;
            continue;
        }
        if c == b'}' {
            return Err(TagError::StrayClose);
        }
        if c == b'{' {
            let e = b[i + 1..].iter().position(|&x| x == b'}' || x == b'{').map(|k| i + 1 + k);
            match e {
                Some(e) if b[e] == b'}' && e > i + 1 => {
                    tag(&s[i + 1..e], sink, tags)?;
                    i = e + 1;
                }
                _ => return Err(TagError::StrayOpen),
            }
            continue;
        }
        // (the text is a str, so every sequence is UTF-8; a NUL and the C0 controls but tab and line breaks are
        // refused: the game's reader takes 0x0E and 0x0F as a tag's header and reads its size from the text after)
        let (k, cp) = utf8_at(&b[i..]).unwrap_or((1, u32::from(c)));
        if cp == 0 {
            return Err(TagError::Nul);
        }
        if cp < 0x20 && !matches!(cp, 0x09 | 0x0A | 0x0D) {
            return Err(TagError::Control(cp));
        }
        sink.char(&b[i..i + k], cp);
        i += k;
    }
    sink.unit(0);
    Ok(())
}

/// A text checked as a text with tags against a table, naming the tag or brace that is wrong.
pub fn check_with(s: &str, tags: Tags<'_>) -> Result<(), TagError> {
    tagged(s, &mut Sink { out: None }, tags)
}

/// A text as a message text in the encoding, its tags made the file's tag bytes and its terminator after it.
pub fn encode(encoding: Encoding, s: &str, tags: Tags<'_>) -> Result<Vec<u8>, TagError> {
    let mut sink = Sink { out: Some((encoding, Vec::with_capacity(s.len() + 2))) };
    tagged(s, &mut sink, tags)?;
    Ok(sink.out.map(|(_, b)| b).unwrap_or_default())
}

/// One tag of a file as text: its name when the table names it, else its numbers.
fn tag_text(out: &mut String, end: bool, g: u16, t: u16, params: &[u8], tags: Tags<'_>) {
    for x in tags.0 {
        if x.end != end || x.group != g || x.ty != t {
            continue;
        }
        // (a named tag's name and argument are at most 20 bytes, as the C's buffer held)
        if x.name.len() + x.arg.map_or(0, str::len) > 20 {
            continue;
        }
        if !end && x.arg == Some("#") {
            if params.len() == 2 {
                out.push_str(&format!("{{{}:{}}}", x.name, u16::from_le_bytes([params[0], params[1]])));
                return;
            }
            continue;
        }
        if !end && (params.len() > NAMED_PARAMS || params != x.params) {
            continue;
        }
        match x.arg {
            Some(a) => out.push_str(&format!("{{{}:{a}}}", x.name)),
            None => out.push_str(&format!("{{{}}}", x.name)),
        }
        return;
    }
    out.push_str(if end { "{/tag:" } else { "{tag:" });
    out.push_str(&format!("{g}.{t}"));
    if !params.is_empty() {
        out.push(':');
        for p in params {
            out.push_str(&format!("{p:02x}"));
        }
    }
    out.push('}');
}

/// A message text's bytes as a text with tags, up to its terminator: each tag the table names by its name, another by
/// its numbers; `{` and `}` doubled; a byte that is not UTF-8 (a UTF-8 file's) or a lone surrogate (a UTF-16 file's)
/// as U+FFFD. A tag cut short by the text's end ends the text there.
#[must_use]
pub fn tagged_text(text: &[u8], encoding: Encoding, tags: Tags<'_>) -> String {
    let unit = match encoding {
        Encoding::Utf8 => 1,
        Encoding::Utf16 => 2,
    };
    let at = |i: usize| -> u16 {
        match encoding {
            Encoding::Utf8 => u16::from(text[i]),
            Encoding::Utf16 => u16::from_le_bytes([text[i], text[i + 1]]),
        }
    };
    let u16_at = |i: usize| u16::from_le_bytes([text[i], text[i + 1]]);
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i + unit <= text.len() {
        let u = at(i);
        if u == 0 {
            break;
        }
        if u == 0x0E || u == 0x0F {
            let start = u == 0x0E;
            let hdr = unit + 4 + if start { 2 } else { 0 };
            if text.len() - i < hdr {
                break;
            }
            let (g, t) = (u16_at(i + unit), u16_at(i + unit + 2));
            let n = if start { usize::from(u16_at(i + unit + 4)) } else { 0 };
            if n > text.len() - i - hdr {
                break;
            }
            tag_text(&mut out, !start, g, t, &text[i + hdr..i + hdr + n], tags);
            i += hdr + n;
            continue;
        }
        let cp = match encoding {
            Encoding::Utf8 => match utf8_at(&text[i..]) {
                Some((k, cp)) => {
                    i += k;
                    cp
                }
                None => {
                    out.push('\u{FFFD}');
                    i += 1;
                    continue;
                }
            },
            Encoding::Utf16 => {
                i += 2;
                let mut cp = u32::from(u);
                if (0xD800..=0xDBFF).contains(&cp) && i + 1 < text.len() {
                    let lo = u32::from(u16_at(i));
                    if (0xDC00..=0xDFFF).contains(&lo) {
                        cp = 0x1_0000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                        i += 2;
                    }
                }
                cp
            }
        };
        let c = char::from_u32(cp).unwrap_or('\u{FFFD}');
        if c == '{' || c == '}' {
            out.push(c);
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MADE_UP: [Tag; 3] = [
        Tag { name: "color", arg: Some("red"), end: false, group: 0, ty: 3, params: &[0x01, 0x00] },
        Tag { name: "pause", arg: Some("#"), end: false, group: 1, ty: 0, params: &[] },
        Tag { name: "page", arg: None, end: true, group: 0, ty: 4, params: &[] },
    ];

    #[test]
    fn encodes_named_and_numbered_tags_in_utf8() {
        let t = Tags(&MADE_UP);
        let b = encode(Encoding::Utf8, "a{color:red}b{pause:258}{page}{tag:7.9:0aff}{{x}}", t).unwrap();
        let mut want = vec![b'a', 0x0E, 0, 0, 3, 0, 2, 0, 1, 0, b'b', 0x0E, 1, 0, 0, 0, 2, 0, 2, 1];
        want.extend_from_slice(&[0x0F, 0, 0, 4, 0]);
        want.extend_from_slice(&[0x0E, 7, 0, 9, 0, 2, 0, 0x0a, 0xff]);
        want.extend_from_slice(b"{x}\0");
        assert_eq!(b, want);
        // and read back: the named ones by name, the numbered one by its numbers
        assert_eq!(tagged_text(&b, Encoding::Utf8, t), "a{color:red}b{pause:258}{page}{tag:7.9:0aff}{{x}}");
    }

    #[test]
    fn encodes_utf16_with_surrogates() {
        let b = encode(Encoding::Utf16, "é😀{/tag:1.2}", Tags(&[])).unwrap();
        assert_eq!(b, [0xE9, 0, 0x3D, 0xD8, 0x00, 0xDE, 0x0F, 0, 1, 0, 2, 0, 0, 0]);
        assert_eq!(tagged_text(&b, Encoding::Utf16, Tags(&[])), "é😀{/tag:1.2}");
        assert_eq!(encode(Encoding::Utf16, "{tag:1.2:0a}", Tags(&[])), Err(TagError::OddParams));
    }

    #[test]
    fn the_game_table_names_its_tags() {
        let g = Tags::game();
        for text in ["{page}", "{color:highlight}x{/color}", "{icon:A}{icon:B}{icon:ZL}{icon:Plus}"] {
            let b = encode(Encoding::Utf8, text, g).unwrap();
            assert_eq!(tagged_text(&b, Encoding::Utf8, g), text);
        }
        assert_eq!(check_with("{name}", g).unwrap_err().code(), "text.tag_not_in_build");
        assert_eq!(check_with("{pause:3}", g).unwrap_err().code(), "text.tag_not_in_build");
        assert_eq!(
            check_with("{icon:X}", g).unwrap_err().to_string(),
            "the tag {icon:X}: the game has no icon of that name"
        );
    }

    #[test]
    fn refuses_what_is_wrong_naming_it() {
        let g = Tags::game();
        let e = |s: &str| check_with(s, g).unwrap_err().to_string();
        assert_eq!(e("a}"), "a '}' that ends no tag (}} is a '}')");
        assert_eq!(e("a{b"), "a '{' that starts no tag ({{ is a '{'; a tag is {<name>})");
        assert_eq!(e("{}"), "a '{' that starts no tag ({{ is a '{'; a tag is {<name>})");
        assert_eq!(
            e("{bold}"),
            "the tag {bold} is not one Claysong knows (color, /color, icon, pause, name, page, or tag:<group>.<type>; {{ and }} for braces)"
        );
        assert_eq!(e("{page:1}"), "the tag {page:1}: {page} takes nothing after it");
        assert_eq!(e("{color:}"), "the tag {color:}: {color:<name>} takes a name, 1 to 24 letters, digits and _");
        assert_eq!(
            e("{tag:1}"),
            "the tag {tag:1} names its numbers: {tag:<group>.<type>} or {tag:<group>.<type>:<hex>} (0 to 65535 each)"
        );
        assert_eq!(
            e("{/tag:1.70000}"),
            "the tag {/tag:1.70000} names its numbers: {/tag:<group>.<type>} (0 to 65535 each)"
        );
        assert_eq!(e("{/tag:1.2:00}"), "the tag {/tag:1.2:00}: a tag's end has no parameters");
        assert_eq!(e("{tag:1.2:0}"), "the tag {tag:1.2:0}: its parameters are 1 to 255 bytes, two hex digits each");
        assert_eq!(e("{tag:1.2:zz}"), "the tag {tag:1.2:zz}: its parameters are hex digits");
        assert_eq!(e("a\0b"), "a text holds a NUL");
        assert!(check_with("plain {{text}} with braces", g).is_ok());
    }

    #[test]
    fn reads_bad_bytes_as_replacement() {
        assert_eq!(tagged_text(b"a\xFFb\0c", Encoding::Utf8, Tags::game()), "a\u{FFFD}b");
        // a tag cut short ends the text
        assert_eq!(tagged_text(&[b'a', 0x0E, 1, 0], Encoding::Utf8, Tags::game()), "a");
        // a lone surrogate
        assert_eq!(tagged_text(&[0x00, 0xD8, b'a', 0], Encoding::Utf16, Tags::game()), "\u{FFFD}a");
    }

    #[test]
    fn a_control_character_is_refused_but_tabs_and_line_breaks() {
        assert_eq!(check_with("a\u{e}\u{2}\u{0}b", Tags::game()), Err(TagError::Control(0x0E)));
        assert_eq!(check_with("a\u{f}", Tags::game()).map_err(|e| e.code()), Err("text.control"));
        assert_eq!(check_with("a\tb\r\nc", Tags::game()), Ok(()));
    }
}
