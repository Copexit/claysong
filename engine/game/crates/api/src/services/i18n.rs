//! `claysong/i18n`: a mod's translations. Its folder's `strings/<lang>.json` (a language code each: `en.json`,
//! `pt-BR.json`), each a JSON object of texts by key, nested objects joined with `.`. A key is looked up in the menu's
//! language (the renderer's status, `menu_lang`: the Menu language setting, Auto worked out to the game's), then that language's first part (`pt` for `pt-BR`), then English, then the key itself (said once in
//! the log when the mod has an `en.json` that lacks it). Its values fill it in: an object's by name (`{name}`), a list's
//! in order through its printf conversions (`%d`, `%s`, `%.1f`, `%2$s`: [`printf`]). A value is a string, a number, or a
//! text of its own, `{ key, vars }`, looked up in turn (the Insert menu's texts: a format and its values, a control's
//! name). docs/modding/i18n.md.
//!
//! A mod's files are read at its first lookup and kept until it stops (a hot reload starts it again, so an edited file is
//! read again then). Each lookup's text is kept too, by its key and values, until the language changes ([`DONE_MAX`] at
//! most): a mod asks again as often as it draws and needs no cache of its own.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use crate::bindings::I18nApi;
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::value::Value;

use super::Services;

/// The folder of a mod's translations.
pub const STRINGS_DIR: &str = "strings";
/// The largest strings file read, in bytes.
pub const FILE_MAX: usize = 4 << 20;
/// The longest key, in bytes: a mod keyed by its English texts has keys as long as its longest help (the Insert menu's
/// run to a thousand bytes and more).
pub const KEY_MAX: usize = 4096;
/// The language every lookup falls back to.
pub const FALLBACK: &str = "en";
/// The texts kept at most, every mod's (past it they are looked up again).
pub const DONE_MAX: usize = 8192;
/// The deepest a text's values nest (a text of texts: a list of names).
pub const DEPTH_MAX: usize = 16;
/// The longest text a lookup makes, in bytes (a width past it is left out).
pub const TEXT_MAX: usize = 64 << 10;

/// One mod's texts by language, then by key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Strings {
    /// Each language's texts, by its code as the file names it.
    pub langs: BTreeMap<String, BTreeMap<String, String>>,
}

/// Whether `code` is a language code a strings file may be named by: letters, then `-` and letters or digits parts
/// (`en`, `pt-BR`, `zh-Hans`, `es-419`), at most 35 bytes.
#[must_use]
pub fn lang_code_ok(code: &str) -> bool {
    crate::game_languages::code_ok(code)
}

/// A strings file's texts, nested objects flattened with `.`: every value a string, else why not.
pub fn parse(text: &[u8]) -> Result<BTreeMap<String, String>, String> {
    let v: serde_json::Value = serde_json::from_slice(text).map_err(|e| format!("not JSON: {e}"))?;
    let serde_json::Value::Object(o) = v else { return Err("not a JSON object of texts".into()) };
    let mut out = BTreeMap::new();
    flatten("", &o, &mut out)?;
    Ok(out)
}

fn flatten(
    prefix: &str,
    o: &serde_json::Map<String, serde_json::Value>,
    out: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    for (k, v) in o {
        let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        match v {
            serde_json::Value::String(s) => {
                out.insert(key, s.clone());
            }
            serde_json::Value::Object(inner) => flatten(&key, inner, out)?,
            _ => return Err(format!("\"{key}\" is not a text (a string) or an object of texts")),
        }
    }
    Ok(())
}

/// The languages tried for `lang`, in order: itself, its first part, English (each once).
#[must_use]
pub fn chain(lang: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in [lang, lang.split('-').next().unwrap_or(lang), FALLBACK] {
        if !l.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(l)) {
            out.push(l.to_owned());
        }
    }
    out
}

impl Strings {
    /// The text of `key` for `lang`, down [`chain`]: `None` when no language has it.
    #[must_use]
    pub fn lookup(&self, lang: &str, key: &str) -> Option<&str> {
        chain(lang)
            .iter()
            .find_map(|l| {
                self.langs.iter().find(|(code, _)| code.eq_ignore_ascii_case(l)).and_then(|(_, texts)| texts.get(key))
            })
            .map(String::as_str)
    }
}

/// `text` with each `{name}` replaced by `vars`' value of that name (one `vars` lacks is left as it is).
#[must_use]
pub fn fill(text: &str, vars: &[(String, String)]) -> String {
    if vars.is_empty() || !text.contains('{') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after.find('}').and_then(|close| {
            let name = &after[..close];
            vars.iter().find(|(n, _)| n == name).map(|(_, v)| (v, close))
        });
        if let Some((v, close)) = value {
            out.push_str(v);
            rest = &after[close + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// A value a printf conversion takes: a number, or a text (a string, or a text of its own already looked up).
#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    /// A number.
    Number(f64),
    /// A text.
    Text(String),
}

impl Arg {
    fn number(&self) -> f64 {
        match self {
            Self::Number(n) => *n,
            Self::Text(t) => t.trim().parse().unwrap_or(0.0),
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Number(n) => number_text(*n),
            Self::Text(t) => t.clone(),
        }
    }
}

/// A number as `%s` and `{name}` give it: a whole one without a fraction.
fn number_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 { format!("{n:.0}") } else { n.to_string() }
}

/// One printf conversion's parts: `%[n$][flags][width][.precision][length]conv`.
#[derive(Default)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    zero: bool,
    width: usize,
    precision: Option<usize>,
}

impl Spec {
    /// `body` padded to the width (zeros after the sign for a number with `0`).
    fn pad(&self, body: String, numeric: bool) -> String {
        let len = body.chars().count();
        if len >= self.width {
            return body;
        }
        let fill = self.width - len;
        if self.left {
            return body + &" ".repeat(fill);
        }
        if self.zero && numeric {
            let sign = body.starts_with(['-', '+', ' ']);
            let (s, digits) = body.split_at(usize::from(sign));
            return format!("{s}{}{digits}", "0".repeat(fill));
        }
        " ".repeat(fill) + &body
    }

    /// `digits` with its sign: `-`, else `+` or a space as the flags say.
    fn signed(&self, digits: String, negative: bool) -> String {
        if negative {
            format!("-{digits}")
        } else if self.plus {
            format!("+{digits}")
        } else if self.space {
            format!(" {digits}")
        } else {
            digits
        }
    }
}

/// Reads digits at `b[*i..]` (at most 4: a width or precision past 9999 is no text's).
fn digits(b: &[u8], i: &mut usize) -> Option<usize> {
    let start = *i;
    while *i < b.len() && b[*i].is_ascii_digit() && *i - start < 4 {
        *i += 1;
    }
    std::str::from_utf8(&b[start..*i]).ok().and_then(|d| d.parse().ok())
}

/// `format` with its printf conversions filled from `args` in order (`%2$s` the second): `d i u` a whole number, `f F e
/// E g G` a number, `x X o` a whole number in base 16 or 8, `c` a character (a number's code point, a text's first), `s`
/// a text, `%%` a percent sign. A conversion past the values, or one it does not know, is left as it is: a translation's
/// mistake shows, never a panic. `*` widths are not taken (left as they are).
#[must_use]
pub fn printf(format: &str, args: &[Arg]) -> String {
    if !format.contains('%') {
        return format.to_owned();
    }
    let b = format.as_bytes();
    let mut out = String::with_capacity(format.len() + 16);
    let mut next = 0usize;
    let mut i = 0usize;
    let mut plain = 0usize;
    while i < b.len() {
        if b[i] != b'%' {
            i += 1;
            continue;
        }
        out.push_str(&format[plain..i]);
        let start = i;
        i += 1;
        if b.get(i) == Some(&b'%') {
            out.push('%');
            i += 1;
            plain = i;
            continue;
        }
        // (an explicit position: digits then $)
        let mut at = None;
        let mark = i;
        if let Some(n) = digits(b, &mut i)
            && b.get(i) == Some(&b'$')
            && n > 0
        {
            at = Some(n - 1);
            i += 1;
        } else {
            i = mark;
        }
        let mut spec = Spec::default();
        while let Some(&f) = b.get(i) {
            match f {
                b'-' => spec.left = true,
                b'+' => spec.plus = true,
                b' ' => spec.space = true,
                b'0' => spec.zero = true,
                b'#' => {}
                _ => break,
            }
            i += 1;
        }
        spec.width = digits(b, &mut i).unwrap_or(0);
        if b.get(i) == Some(&b'.') {
            i += 1;
            spec.precision = Some(digits(b, &mut i).unwrap_or(0));
        }
        while matches!(b.get(i), Some(b'h' | b'l' | b'L' | b'q' | b'j' | b'z' | b't')) {
            i += 1;
        }
        let conv = b.get(i).copied();
        let index = at.unwrap_or(next);
        let arg = args.get(index);
        let made = match (conv, arg) {
            (Some(c @ (b'd' | b'i' | b'u')), Some(a)) => {
                let n = a.number().trunc();
                let n = if c == b'u' { n.abs() } else { n };
                Some(spec.pad(spec.signed(number_text(n.abs()), n < 0.0), true))
            }
            (Some(c @ (b'f' | b'F' | b'e' | b'E' | b'g' | b'G')), Some(a)) => {
                let n = a.number();
                let p = spec.precision.unwrap_or(6).min(30);
                let body = match c {
                    b'e' | b'E' => {
                        let t = format!("{:.p$e}", n.abs());
                        if c == b'E' { t.to_uppercase() } else { t }
                    }
                    b'g' | b'G' => number_text(n.abs()),
                    _ => format!("{:.p$}", n.abs()),
                };
                // (no "-0.0": a negative number that rounds to nothing has no sign)
                let negative = n < 0.0 && body.chars().any(|d| d.is_ascii_digit() && d != '0');
                Some(spec.pad(spec.signed(body, negative), true))
            }
            (Some(c @ (b'x' | b'X' | b'o')), Some(a)) => {
                let n = a.number().trunc().abs();
                // (a number past u64 is no text's: 0)
                let w = if n < 1.8e19 { n as u64 } else { 0 };
                let body = match c {
                    b'x' => format!("{w:x}"),
                    b'X' => format!("{w:X}"),
                    _ => format!("{w:o}"),
                };
                Some(spec.pad(body, true))
            }
            (Some(b'c'), Some(a)) => {
                let ch = match a {
                    Arg::Number(n) => {
                        let code = if (0.0..=f64::from(u32::MAX)).contains(n) { *n as u32 } else { 0xFFFD };
                        char::from_u32(code).map(String::from).unwrap_or_default()
                    }
                    Arg::Text(t) => t.chars().next().map(String::from).unwrap_or_default(),
                };
                Some(spec.pad(ch, false))
            }
            (Some(b's'), Some(a)) => {
                let t = a.text();
                let t = match spec.precision {
                    Some(p) => t.chars().take(p).collect(),
                    None => t,
                };
                Some(spec.pad(t, false))
            }
            _ => None,
        };
        match made {
            Some(m) => {
                out.push_str(&m);
                i += 1;
                if at.is_none() {
                    next += 1;
                }
            }
            None => {
                // (left as it is: what was read of it, then on)
                i = (i + usize::from(conv.is_some())).min(b.len());
                out.push_str(&format[start..i]);
            }
        }
        plain = i;
        if out.len() > TEXT_MAX {
            break;
        }
    }
    if plain < b.len() && out.len() <= TEXT_MAX {
        out.push_str(&format[plain..]);
    }
    out
}

/// A `vars` argument as JSON: a script's object or list (structured, or as the text a variadic `value` gives it, its JSON).
fn vars_json(v: Option<&Value>) -> Option<serde_json::Value> {
    fn of(v: &Value) -> Option<serde_json::Value> {
        Some(match v {
            Value::String(s) => serde_json::Value::String(s.clone()),
            Value::Int(i) => serde_json::Value::from(*i),
            Value::Number(n) => serde_json::Value::from(*n),
            Value::Record(fields) => {
                serde_json::Value::Object(fields.iter().filter_map(|(k, v)| of(v).map(|j| (k.clone(), j))).collect())
            }
            Value::List(items) => serde_json::Value::Array(items.iter().filter_map(of).collect()),
            Value::Json(j) => serde_json::from_str(j.as_str()).ok()?,
            Value::Text(t) => serde_json::from_str(t).ok()?,
            _ => return None,
        })
    }
    v.and_then(of)
}

/// A JSON value as a printf argument: a number, a string, or a text of its own looked up with `look` (anything else
/// none).
fn arg_of(v: &serde_json::Value, look: &mut dyn FnMut(&str, Option<&serde_json::Value>) -> String) -> Option<Arg> {
    match v {
        serde_json::Value::Number(n) => n.as_f64().map(Arg::Number),
        serde_json::Value::String(s) => Some(Arg::Text(s.clone())),
        serde_json::Value::Object(o) => {
            let key = o.get("key")?.as_str()?;
            Some(Arg::Text(look(key, o.get("vars"))))
        }
        _ => None,
    }
}

/// `text` filled from `vars`: an object's by name, a list's through its printf conversions; each value that is a text of
/// its own looked up with `look`.
pub fn fill_vars(
    text: &str,
    vars: Option<&serde_json::Value>,
    look: &mut dyn FnMut(&str, Option<&serde_json::Value>) -> String,
) -> String {
    match vars {
        Some(serde_json::Value::Array(list)) => {
            let args: Vec<Arg> = list.iter().map(|v| arg_of(v, look).unwrap_or(Arg::Text(String::new()))).collect();
            printf(text, &args)
        }
        Some(serde_json::Value::Object(o)) => {
            let named: Vec<(String, String)> =
                o.iter().filter_map(|(k, v)| arg_of(v, look).map(|a| (k.clone(), a.text()))).collect();
            fill(text, &named)
        }
        _ => text.to_owned(),
    }
}

/// The language lookups are made in now: the menu's, `en` when the renderer gives none.
#[must_use]
pub fn menu_lang() -> String {
    let code = host_sys::settings_connection::status().map(|s| s.menu_lang()).unwrap_or_default();
    if lang_code_ok(&code) { code } else { FALLBACK.to_owned() }
}

/// The mods' strings read so far, the keys said missing, and the texts looked up in the language now.
#[derive(Default)]
pub(crate) struct I18n {
    by_mod: BTreeMap<ModId, Arc<Strings>>,
    said: BTreeSet<(ModId, String)>,
    /// The menu's language as read in a frame (its number): asked of the renderer once a frame, not once a lookup.
    lang: Option<(u64, String)>,
    /// The texts looked up, by mod and by their key and values, in the language `done_lang` (another clears them).
    done: HashMap<(ModId, String), String>,
    done_lang: String,
}

impl I18n {
    pub(crate) fn gone(&mut self, id: &ModId) {
        self.by_mod.remove(id);
        self.said.retain(|(m, _)| m != id);
        self.done.retain(|(m, _), _| m != id);
    }

    /// A text kept for `lang` (none once the language moved on: the kept ones are cleared).
    fn kept(&mut self, lang: &str, id: &ModId, ask: &str) -> Option<String> {
        if self.done_lang != lang {
            self.done.clear();
            lang.clone_into(&mut self.done_lang);
            return None;
        }
        self.done.get(&(id.clone(), ask.to_owned())).cloned()
    }

    fn keep(&mut self, id: &ModId, ask: String, text: &str) {
        if self.done.len() >= DONE_MAX {
            self.done.clear();
        }
        self.done.insert((id.clone(), ask), text.to_owned());
    }
}

impl Services {
    /// The menu's language this frame ([`menu_lang`], read once a frame: a read asks the renderer for its status, and a
    /// tab's drawing makes many lookups).
    fn lang_now(&self) -> String {
        let frame = self.frame_no.get();
        let mut i = self.i18n.borrow_mut();
        match &i.lang {
            Some((f, l)) if *f == frame => l.clone(),
            _ => {
                let l = menu_lang();
                i.lang = Some((frame, l.clone()));
                l
            }
        }
    }

    /// A mod's strings, read at its first lookup (a file that is not a strings file is logged once and left out).
    fn strings(&self, i18n: &RefCell<I18n>, id: &ModId) -> Arc<Strings> {
        if let Some(s) = i18n.borrow().by_mod.get(id) {
            return Arc::clone(s);
        }
        let mut s = Strings::default();
        if let Some(root) = self.mod_root(id) {
            for e in self.disk.list(&root.join(STRINGS_DIR)).unwrap_or_default() {
                let Some(code) = e.name.as_deref().and_then(|n| n.strip_suffix(".json")) else { continue };
                if !lang_code_ok(code) {
                    host_sys::log::warn(&format!("mods: {id}: strings/{code}.json: not a language code: left out"));
                    continue;
                }
                let read = self.mod_file(id, &format!("{STRINGS_DIR}/{code}.json"), FILE_MAX).and_then(|b| parse(&b));
                match read {
                    Ok(texts) => {
                        s.langs.insert(code.to_owned(), texts);
                    }
                    Err(why) => host_sys::log::warn(&format!("mods: {id}: strings/{code}.json: {why}: left out")),
                }
            }
        }
        let s = Arc::new(s);
        i18n.borrow_mut().by_mod.insert(id.clone(), Arc::clone(&s));
        s
    }
}

impl Services {
    /// `key`'s text in `lang` filled from `vars`, its values that are texts of their own looked up the same way
    /// ([`DEPTH_MAX`] deep).
    fn look_up(
        &self,
        id: &ModId,
        strings: &Strings,
        lang: &str,
        key: &str,
        vars: Option<&serde_json::Value>,
        depth: usize,
    ) -> String {
        if depth > DEPTH_MAX || key.len() > KEY_MAX {
            return key.to_owned();
        }
        // (an empty key, a text of its own with nothing in it, is nothing)
        let text = if key.is_empty() {
            ""
        } else if let Some(t) = strings.lookup(lang, key) {
            t
        } else {
            // (said when English, the mod's own words, lacks it too: a mod keyed by its English texts has no en.json)
            if strings.langs.contains_key(FALLBACK) && self.i18n.borrow_mut().said.insert((id.clone(), key.to_owned()))
            {
                host_sys::log::info(&format!(
                    "mods: {id}: no text for \"{key}\" in {lang} or English: the key is shown"
                ));
            }
            // (the key is the English of a mod keyed by its English words: its parts filled in as a text's)
            key
        };
        fill_vars(text, vars, &mut |k, v| self.look_up(id, strings, lang, k, v, depth + 1))
    }
}

impl Services {
    /// `key` filled from `vars` in mod `id`'s strings, in the menu's language: `t`'s lookup, for a service that gives a
    /// mod finished words (`claysong/settings-host`). Kept by its key and values until the language changes.
    /// Mod `id`'s word for `key` in the menu's language now, as if its strings said `text` (a test's).
    #[cfg(test)]
    pub(crate) fn word_for_tests(&self, id: &ModId, key: &str, text: &str) {
        let lang = self.lang_now();
        let mut i = self.i18n.borrow_mut();
        let _ = i.kept(&lang, id, key);
        i.keep(id, key.to_owned(), text);
    }

    pub(crate) fn text_for(&self, id: &ModId, key: &str, vars: Option<&serde_json::Value>) -> String {
        if key.is_empty() || key.len() > KEY_MAX {
            return key.to_owned();
        }
        let lang = self.lang_now();
        let ask = match vars {
            Some(v) => format!("{key}\0{v}"),
            None => key.to_owned(),
        };
        if let Some(text) = self.i18n.borrow_mut().kept(&lang, id, &ask) {
            return text;
        }
        let strings = self.strings(&self.i18n, id);
        let text = self.look_up(id, &strings, &lang, key, vars, 0);
        self.i18n.borrow_mut().keep(id, ask, &text);
        text
    }
}

impl I18nApi for Services {
    fn t(&self, cx: &mut CallCx<'_>, key: &str, vars: &[Value]) -> ApiResult<String> {
        if key.is_empty() || key.len() > KEY_MAX {
            return Err(ApiError::limit(format!("a text's key is 1 to {KEY_MAX} bytes")));
        }
        Ok(self.text_for(cx.mod_id, key, vars_json(vars.first()).as_ref()))
    }

    fn lang(&self, _cx: &mut CallCx<'_>) -> ApiResult<String> {
        Ok(self.lang_now())
    }

    fn langs(&self, cx: &mut CallCx<'_>) -> ApiResult<Vec<String>> {
        Ok(self.strings(&self.i18n, cx.mod_id).langs.keys().cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings() -> Strings {
        let mut s = Strings::default();
        s.langs.insert(
            "en".into(),
            parse(br#"{"hello": "Hello, {name}!", "menu": {"close": "Close"}, "only_en": "E"}"#).unwrap(),
        );
        s.langs.insert("pt".into(), parse(br#"{"hello": "Ola, {name}!", "menu": {"close": "Fechar"}}"#).unwrap());
        s.langs.insert("pt-BR".into(), parse(br#"{"hello": "Oi, {name}!"}"#).unwrap());
        s
    }

    #[test]
    fn a_key_falls_back_to_the_base_language_then_english() {
        let s = strings();
        assert_eq!(s.lookup("pt-BR", "hello"), Some("Oi, {name}!"), "the exact language first");
        assert_eq!(s.lookup("pt-BR", "menu.close"), Some("Fechar"), "then its first part: nested keys joined with .");
        assert_eq!(s.lookup("pt-BR", "only_en"), Some("E"), "then English");
        assert_eq!(s.lookup("ja", "menu.close"), Some("Close"));
        assert_eq!(s.lookup("PT-br", "hello"), Some("Oi, {name}!"), "codes in any case");
        assert_eq!(s.lookup("pt-BR", "nowhere"), None, "the caller shows the key");
        assert_eq!(chain("en"), ["en"]);
    }

    #[test]
    fn placeholders_are_filled_by_name() {
        let vars = vec![("name".to_owned(), "Hero".to_owned()), ("n".to_owned(), "3".to_owned())];
        assert_eq!(fill("Hello, {name}! {n} hearts", &vars), "Hello, Hero! 3 hearts");
        assert_eq!(fill("{missing} and {name}", &vars), "{missing} and Hero", "an unknown one is left as it is");
        assert_eq!(fill("a { brace", &vars), "a { brace");
        let none = &mut |k: &str, _: Option<&serde_json::Value>| k.to_owned();
        let rec = Value::Record(vec![("name".into(), Value::String("Ana".into())), ("n".into(), Value::Int(2))]);
        assert_eq!(fill_vars("{name} {n}", vars_json(Some(&rec)).as_ref(), none), "Ana 2");
        let text = Value::Text(r#"{"name":"Guardian","n":3,"x":[1]}"#.into());
        assert_eq!(
            fill_vars("{name} {n}", vars_json(Some(&text)).as_ref(), none),
            "Guardian 3",
            "a script's object as its JSON"
        );
    }

    #[test]
    fn printf_conversions_are_filled_in_order() {
        let n = Arg::Number;
        let s = |t: &str| Arg::Text(t.into());
        assert_eq!(printf("%d of %d", &[n(3.0), n(9.0)]), "3 of 9");
        assert_eq!(printf("%s is used by %s.", &[s("F7"), s("Jump")]), "F7 is used by Jump.");
        assert_eq!(printf("Base %.0f", &[n(59.94)]), "Base 60");
        assert_eq!(printf("%.1fx, %.2f", &[n(1.25), n(0.5)]), "1.2x, 0.50");
        assert_eq!(printf("Testing: %d%% -> %d%%", &[n(12.0), n(48.0)]), "Testing: 12% -> 48%");
        assert_eq!(printf("%u:%02u", &[n(3.0), n(7.0)]), "3:07");
        assert_eq!(printf("%ux%u", &[n(1920.0), n(1080.0)]), "1920x1080");
        assert_eq!(printf("%d ms", &[n(-20.0)]), "-20 ms");
        assert_eq!(printf("%5d|%-4d|%+d", &[n(42.0), n(7.0), n(3.0)]), "   42|7   |+3");
        assert_eq!(printf("%03d", &[n(-5.0)]), "-05");
        assert_eq!(printf("Preset %c", &[s("K")]), "Preset K");
        assert_eq!(printf("%c", &[n(65.0)]), "A");
        assert_eq!(printf("%lld pipelines, %x", &[n(1234.0), n(255.0)]), "1234 pipelines, ff");
        assert_eq!(printf("%2$s, %1$s", &[s("a"), s("b")]), "b, a", "a translation's own order");
        assert_eq!(printf("%d %s", &[s("12"), n(5.0)]), "12 5", "a number's text and a text's number");
        assert_eq!(printf("%d of %d", &[n(3.0)]), "3 of %d", "past the values: left as it is");
        assert_eq!(printf("100% sure %y", &[]), "100% sure %y", "no conversion: as it is");
        assert_eq!(printf("%", &[n(1.0)]), "%");
        assert_eq!(printf("80%", &[n(1.0)]), "80%");
        assert!(printf("%99999d", &[n(1.0)]).len() < 20_000, "a width past 9999 is not taken whole");
    }

    #[test]
    fn a_value_that_is_a_text_of_its_own_is_looked_up_in_turn() {
        let s = strings();
        let mut look = |k: &str, v: Option<&serde_json::Value>| -> String {
            fill_vars(s.lookup("pt", k).unwrap_or(k), v, &mut |k2, _| s.lookup("pt", k2).unwrap_or(k2).to_owned())
        };
        let vars = serde_json::json!([{ "key": "menu.close", "vars": [] }, "F7", 2]);
        assert_eq!(fill_vars("%s: %s (%d)", Some(&vars), &mut look), "Fechar: F7 (2)");
        let named = serde_json::json!({ "name": { "key": "menu.close" } });
        assert_eq!(fill_vars("{name}!", Some(&named), &mut look), "Fechar!");
    }

    #[test]
    fn a_long_english_key_is_looked_up() {
        // (the Insert menu's help texts are keys of a thousand bytes and more: system/menu faulted on 256)
        let long = "a".repeat(1200);
        let mut s = Strings::default();
        s.langs.insert("fr".into(), [(long.clone(), "b".to_owned())].into_iter().collect());
        assert_eq!(s.lookup("fr", &long), Some("b"));
        assert!(long.len() <= KEY_MAX);
    }

    #[test]
    fn lookups_are_kept_until_the_language_changes() {
        host_sys::fake::reset();
        let disk = Arc::new(crate::disk::MemDisk::new());
        let s = Services::for_tests(disk);
        let id = ModId::new("system/menu");
        let mut i = s.i18n.borrow_mut();
        assert_eq!(i.kept("fr", &id, "Off"), None, "nothing kept yet");
        i.keep(&id, "Off".into(), "Désactivé");
        assert_eq!(i.kept("fr", &id, "Off").as_deref(), Some("Désactivé"), "kept in its language");
        assert_eq!(i.kept("fr", &ModId::new("other"), "Off"), None, "each mod its own");
        assert_eq!(i.kept("de", &id, "Off"), None, "another language clears them");
        assert_eq!(i.kept("fr", &id, "Off"), None);
        for n in 0..=DONE_MAX {
            i.keep(&id, format!("k{n}"), "x");
        }
        assert!(i.done.len() <= DONE_MAX, "at most DONE_MAX");
        i.keep(&id, "a".into(), "b");
        i.gone(&id);
        assert!(i.done.is_empty(), "a mod that stops: its texts go");
    }

    #[test]
    fn the_menus_language_is_asked_of_the_renderer_once_a_frame() {
        use host_sys::settings_connection::{LsRendererStatus, fake_set};
        host_sys::fake::reset();
        let lang = |code: &str| {
            let mut st = LsRendererStatus::default();
            st.menu_lang[..code.len()].copy_from_slice(code.as_bytes());
            fake_set(None, Some(st));
        };
        let s = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        lang("fr");
        assert_eq!(s.lang_now(), "fr");
        lang("de");
        assert_eq!(s.lang_now(), "fr", "the frame's language until the next: one read in a frame");
        s.frame_no.set(s.frame_no.get() + 1);
        assert_eq!(s.lang_now(), "de", "read again the next frame");
        fake_set(None, None);
        s.frame_no.set(s.frame_no.get() + 1);
        assert_eq!(s.lang_now(), "en", "English with no renderer");
    }

    #[test]
    fn a_strings_file_is_an_object_of_texts_named_by_a_language() {
        assert!(parse(br#"{"a": 1}"#).is_err(), "a number is no text");
        assert!(parse(b"[]").is_err());
        assert_eq!(parse(br#"{"a": {"b": {"c": "x"}}}"#).unwrap().get("a.b.c").map(String::as_str), Some("x"));
        for good in ["en", "pt-BR", "zh-Hans", "es-419"] {
            assert!(lang_code_ok(good), "{good}");
        }
        for bad in ["", "e", "english!", "pt_BR", "en-", "../x"] {
            assert!(!lang_code_ok(bad), "{bad}");
        }
    }
}
