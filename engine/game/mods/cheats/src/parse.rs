//! An Atmosphere cheat file read into its cheats: a line `[name]` starts a cheat, `{name}` a master cheat (always on),
//! and the words of eight hex digits on the lines after it are its opcodes. Anything else on those lines is passed
//! over, as are lines before the first cheat. A UTF-8 byte order mark at the start is left out; lines end with `\n`
//! or `\r\n`, and spaces and tabs around a line, a name or a word do not count.

use std::collections::HashMap;

use crate::key::SwitchKey;

/// One cheat as its file has it: its name, whether it is a master cheat, its words and its switch key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCheat {
    /// Its name, as shown (a name that is not UTF-8 shows its bad bytes as U+FFFD).
    pub name: String,
    /// It was written `{name}`: a master cheat, always on.
    pub master: bool,
    /// Its opcodes' words, in order.
    pub words: Vec<u32>,
    /// Its switch key (made from the name's own bytes).
    pub key: SwitchKey,
}

const BOM: &[u8] = b"\xEF\xBB\xBF";

fn is_blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

fn trim_blanks(mut s: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = s
        && is_blank(*first)
    {
        s = rest;
    }
    while let [rest @ .., last] = s
        && is_blank(*last)
    {
        s = rest;
    }
    s
}

/// A line without the spaces and tabs before it and the `\r`, spaces and tabs after it.
fn trim_line(mut s: &[u8]) -> &[u8] {
    while let [rest @ .., last] = s
        && (is_blank(*last) || *last == b'\r')
    {
        s = rest;
    }
    while let [first, rest @ ..] = s
        && is_blank(*first)
    {
        s = rest;
    }
    s
}

/// A word: exactly eight hex digits. (The C took any eight characters `strtoul` read whole, so `0x123456`,
/// `+1234567` and `-1234567` were words too, the last one negated.)
fn word(token: &[u8]) -> Option<u32> {
    if token.len() != 8 || !token.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let text = std::str::from_utf8(token).ok()?;
    u32::from_str_radix(text, 16).ok()
}

/// The cheats of the file `text` of the mod in the folder `mod_folder`, in the file's order.
#[must_use]
pub fn parse(text: &[u8], mod_folder: &str) -> Vec<ParsedCheat> {
    let text = text.strip_prefix(BOM).unwrap_or(text);
    let mut cheats: Vec<ParsedCheat> = Vec::new();
    let mut seen: HashMap<Vec<u8>, u32> = HashMap::new();
    for line in text.split(|&b| b == b'\n') {
        let line = trim_line(line);
        if let [open @ (b'[' | b'{'), inner @ .., b']' | b'}'] = line {
            let name = trim_blanks(inner);
            let repeat = seen.entry(name.to_vec()).or_insert(0);
            *repeat += 1;
            cheats.push(ParsedCheat {
                name: String::from_utf8_lossy(name).into_owned(),
                master: *open == b'{',
                words: Vec::new(),
                key: SwitchKey::new(mod_folder, name, *repeat),
            });
        } else if let Some(cheat) = cheats.last_mut() {
            cheat.words.extend(line.split(|&b| is_blank(b)).filter_map(word));
        }
    }
    cheats
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cheats_their_kinds_and_words() {
        let text = concat!(
            "\u{FEFF}[Section]\r\n\r\n",
            "{Master Code}\r\n580F0000 01234567\r\n\r\n",
            "[Moon Jump]\n  04100000 00000010 0000ABCD  \n\t20000000\n",
        );
        let cheats = parse(text.as_bytes(), "Mod");
        assert_eq!(cheats.len(), 3);
        assert_eq!(cheats[0].name, "Section");
        assert!(!cheats[0].master);
        assert!(cheats[0].words.is_empty());
        assert_eq!(cheats[1].name, "Master Code");
        assert!(cheats[1].master);
        assert_eq!(cheats[1].words, [0x580F_0000, 0x0123_4567]);
        assert_eq!(cheats[2].name, "Moon Jump");
        assert_eq!(cheats[2].words, [0x0410_0000, 0x0000_0010, 0x0000_ABCD, 0x2000_0000]);
        assert_eq!(cheats[2].key, SwitchKey::new("Mod", b"Moon Jump", 1));
    }

    #[test]
    fn a_name_is_trimmed_and_its_repeats_numbered() {
        let cheats = parse(b"[ Moon Jump\t]\n[Moon Jump]\n{Moon Jump}\n[Other]\n", "Infinite");
        assert_eq!(cheats[0].name, "Moon Jump");
        assert_eq!(cheats[0].key.as_str(), "cheat_2b566ca1");
        assert_eq!(cheats[1].key.as_str(), "cheat_092c58fc");
        assert_eq!(cheats[2].key, SwitchKey::new("Infinite", b"Moon Jump", 3));
        assert_eq!(cheats[3].key, SwitchKey::new("Infinite", b"Other", 1));
    }

    #[test]
    fn only_eight_hex_digits_make_a_word() {
        let cheats = parse(b"[A]\n0x123456 +1234567 -1234567 1234567 123456789 1234567G abcdef01 ABCDEF01\n", "M");
        assert_eq!(cheats[0].words, [0xABCD_EF01, 0xABCD_EF01]);
    }

    #[test]
    fn words_before_the_first_cheat_and_odd_lines_are_passed_over() {
        let cheats = parse(b"04000000 00000000 00000001\nnot a cheat ]\n[A]\nsome text 04000000\n[]\n", "M");
        assert_eq!(cheats.len(), 2);
        assert_eq!(cheats[0].words, [0x0400_0000]);
        assert_eq!(cheats[1].name, "");
    }

    #[test]
    fn mixed_brackets_count_and_the_opening_one_decides() {
        let cheats = parse(b"{A]\n[B}\n", "M");
        assert!(cheats[0].master);
        assert!(!cheats[1].master);
    }

    #[test]
    fn a_name_that_is_not_utf8_keeps_its_bytes_in_its_key() {
        let cheats = parse(b"[Caf\xE9]\n", "M");
        assert_eq!(cheats[0].name, "Caf\u{FFFD}");
        assert_eq!(cheats[0].key, SwitchKey::new("M", b"Caf\xE9", 1));
    }
}
