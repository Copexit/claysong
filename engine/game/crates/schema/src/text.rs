//! Text helpers that must behave as the Python generator's did, so the outputs come out byte for byte the same:
//! Python's idea of white space, `wrap`, `md_anchor`, `json.dumps` of a string, and the regular expressions of
//! generate.py as plain matchers.

/// Whether Python's `str.isspace` holds for `c`: Unicode's white space, and the four separators U+001C to U+001F.
pub(crate) fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `s.strip()`.
pub(crate) fn py_strip(s: &str) -> &str {
    s.trim_matches(is_py_space)
}

/// `s.rstrip()`.
pub(crate) fn py_rstrip(s: &str) -> &str {
    s.trim_end_matches(is_py_space)
}

/// `" ".join(s.split())`: the words of `s`, one space between them.
pub(crate) fn squash(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for w in s.split(is_py_space).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

/// generate.py's `wrap`: the words of `doc` in lines of at most `width` characters (a longer word on its own line).
pub(crate) fn wrap(doc: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut line_len = 0usize;
    for w in squash(doc).split(' ') {
        let n = w.chars().count();
        if !line.is_empty() && line_len + 1 + n > width {
            lines.push(std::mem::take(&mut line));
            line.push_str(w);
            line_len = n;
        } else if line.is_empty() {
            line.push_str(w);
            line_len = n;
        } else {
            line.push(' ');
            line.push_str(w);
            line_len += 1 + n;
        }
    }
    lines.push(line);
    lines
}

/// A heading's anchor as the docs' Markdown makes it: lower case, only `a-z 0-9 space -`, spaces made `-`.
pub(crate) fn md_anchor(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == ' ' || *c == '-')
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// `json.dumps(s)`: a JSON string, every character outside printable ASCII escaped (`\uXXXX`, lower-case hex,
/// characters past U+FFFF as their two surrogates).
pub(crate) fn json_str_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}

/// Every match of `[A-Za-z_][A-Za-z0-9_]*` in `s`, in order.
pub(crate) fn idents(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(&s[start..i]);
        } else {
            i += 1;
        }
    }
    out
}

/// `s` with every `/* ... */` taken out (the shortest each time; an unclosed one stays).
pub(crate) fn strip_block_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("/*") {
        let Some(len) = rest[start + 2..].find("*/") else { break };
        out.push_str(&rest[..start]);
        rest = &rest[start + 2 + len + 2..];
    }
    out.push_str(rest);
    out
}

// ---- generate.py's name patterns ----

fn lower_camel(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_lowercase()) && c.all(|x| x.is_ascii_alphanumeric())
}

/// `MEMBER`: lowerCamelCase ASCII (`[a-z][A-Za-z0-9]*`).
pub(crate) fn is_member(s: &str) -> bool {
    lower_camel(s)
}

/// `TYPENAME`: UpperCamelCase ASCII.
pub(crate) fn is_type_name(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_uppercase()) && c.all(|x| x.is_ascii_alphanumeric())
}

/// `ERRNAME`: an UpperCamelCase name ending in `Error`, with something before it.
pub(crate) fn is_error_name(s: &str) -> bool {
    s.len() > "Error".len() && is_type_name(s) && s.ends_with("Error")
}

/// `PERMNAME`: dotted lower-case words, then `:<word>` or `:*` for a pattern.
pub(crate) fn is_permission_name(s: &str) -> bool {
    let (dotted, arg) = match s.split_once(':') {
        Some((d, a)) => (d, Some(a)),
        None => (s, None),
    };
    let word = |w: &str| {
        let mut c = w.chars();
        c.next().is_some_and(|f| f.is_ascii_lowercase()) && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit())
    };
    let arg_ok = match arg {
        None => true,
        Some("*") => true,
        Some(a) => a
            .strip_prefix('<')
            .and_then(|a| a.strip_suffix('>'))
            .is_some_and(|w| !w.is_empty() && w.chars().all(|x| x.is_ascii_lowercase())),
    };
    dotted.split('.').all(word) && arg_ok
}

/// `FEATURE`: dotted lowerCamelCase.
pub(crate) fn is_feature_name(s: &str) -> bool {
    s.split('.').all(lower_camel)
}

/// `MODULE`: `claysong`, then `/word` parts of lower case, digits and `-`.
pub(crate) fn is_module_name(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("claysong") else { return false };
    if rest.is_empty() {
        return true;
    }
    let Some(rest) = rest.strip_prefix('/') else { return false };
    rest.split('/').all(|p| {
        let mut c = p.chars();
        c.next().is_some_and(|f| f.is_ascii_lowercase())
            && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '-')
    })
}

/// `VERSION`: `major.minor`, no leading zeros.
pub(crate) fn is_version(s: &str) -> bool {
    let num = |p: &str| {
        p == "0" || (p.starts_with(|c: char| ('1'..='9').contains(&c)) && p.bytes().all(|b| b.is_ascii_digit()))
    };
    s.split_once('.').is_some_and(|(a, b)| num(a) && num(b))
}

/// A version's two numbers (a checked version: [`is_version`]).
pub(crate) fn version_parts(s: &str) -> (u64, u64) {
    let (a, b) = s.split_once('.').unwrap_or((s, "0"));
    (a.parse().unwrap_or(u64::MAX), b.parse().unwrap_or(u64::MAX))
}

/// A claim's name: `[a-z0-9][a-z0-9._:/-]{0,127}`.
pub(crate) fn is_claim_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..].iter().all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._:/-".contains(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_breaks_at_the_width_and_keeps_long_words_whole() {
        assert_eq!(wrap("a  b\n c", 108), vec!["a b c"]);
        assert_eq!(wrap("aaa bbb ccc", 7), vec!["aaa bbb", "ccc"]);
        assert_eq!(wrap("abcdefghij x", 4), vec!["abcdefghij", "x"]);
        assert_eq!(wrap("", 10), vec![""]);
    }

    #[test]
    fn white_space_is_pythons() {
        assert_eq!(squash(" a\u{1f}b\u{a0}c "), "a b c");
        assert_eq!(py_strip("\u{1c} x \n"), "x");
    }

    #[test]
    fn anchors_are_the_docs() {
        assert_eq!(md_anchor("claysong/game"), "claysonggame");
        assert_eq!(md_anchor("Vec3 (record)"), "vec3-record");
        assert_eq!(md_anchor("Store (interface)"), "store-interface");
    }

    #[test]
    fn json_strings_escape_as_python() {
        assert_eq!(json_str_ascii("a\"b\\é\u{1F600}\u{7f}"), "\"a\\\"b\\\\\\u00e9\\ud83d\\ude00\\u007f\"");
    }

    #[test]
    fn identifiers_and_comments() {
        assert_eq!(
            idents("set<K extends SettingId>(id: K, 9x)"),
            vec!["set", "K", "extends", "SettingId", "id", "K", "x"]
        );
        assert_eq!(strip_block_comments("a /* b */ c /* d"), "a  c /* d");
    }

    #[test]
    fn name_patterns() {
        assert!(is_member("setLife") && !is_member("SetLife") && !is_member("set_life") && !is_member(""));
        assert!(is_error_name("ArgumentError") && !is_error_name("Error") && !is_error_name("Argument"));
        assert!(is_permission_name("state.read") && is_permission_name("net:<origin>") && is_permission_name("net:*"));
        assert!(!is_permission_name("State") && !is_permission_name("net:<>") && !is_permission_name("a..b"));
        assert!(is_feature_name("player.state.life") && !is_feature_name("player..x"));
        assert!(
            is_module_name("claysong") && is_module_name("claysong/ui/jsx-runtime") && !is_module_name("claysong/")
        );
        assert!(is_version("0.1") && is_version("10.0") && !is_version("01.1") && !is_version("1"));
        assert!(is_claim_name("audio.groups") && !is_claim_name("Camera") && !is_claim_name(""));
    }
}
