//! The engine's own texts in the menu's language: what the game draws itself, not a mod (the start-up screen, the menu
//! frame's prompts, the fallback menu; the FPS counter's are the fps-counter mod's own, #2434). One strings set, `game/strings/<lang>.json`, in the mods'
//! format (`claysong/i18n`: keyed by the English text), built into the game. The renderer asks through
//! `MkwVkHost.engine_text` ([`game_engine_text`]); the fallback menu with [`text`]. A text no file has is the English.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, CString, c_char};
use std::sync::OnceLock;

use api::services::i18n::{Strings, chain, menu_lang, parse};

/// Each language's file, as built in.
const FILES: [(&str, &str); 14] = [
    ("en", include_str!("../../../strings/en.json")),
    ("pt-BR", include_str!("../../../strings/pt-BR.json")),
    ("es-419", include_str!("../../../strings/es-419.json")),
    ("es", include_str!("../../../strings/es.json")),
    ("fr", include_str!("../../../strings/fr.json")),
    ("de", include_str!("../../../strings/de.json")),
    ("it", include_str!("../../../strings/it.json")),
    ("nl", include_str!("../../../strings/nl.json")),
    ("pl", include_str!("../../../strings/pl.json")),
    ("ru", include_str!("../../../strings/ru.json")),
    ("ja", include_str!("../../../strings/ja.json")),
    ("ko", include_str!("../../../strings/ko.json")),
    ("zh-Hans", include_str!("../../../strings/zh-Hans.json")),
    ("zh-Hant", include_str!("../../../strings/zh-Hant.json")),
];

/// The strings, and each text as the C string handed to the renderer by (language code in lower case, English) (kept
/// for the run: the pointer stays valid).
struct Engine {
    strings: Strings,
    c: HashMap<(String, String), CString>,
}

fn engine() -> &'static Engine {
    static E: OnceLock<Engine> = OnceLock::new();
    E.get_or_init(|| {
        let mut langs = BTreeMap::new();
        for (code, text) in FILES {
            match parse(text.as_bytes()) {
                Ok(t) => {
                    langs.insert(code.to_owned(), t);
                }
                Err(why) => host_sys::log::warn(&format!("engine strings: {code}.json: {why}")),
            }
        }
        let strings = Strings { langs };
        let mut c = HashMap::new();
        for (code, texts) in &strings.langs {
            for (en, tx) in texts {
                if let Ok(s) = CString::new(tx.as_str()) {
                    c.insert((code.to_ascii_lowercase(), en.clone()), s);
                }
            }
        }
        Engine { strings, c }
    })
}

/// `english` in `lang` (down `pt-BR`, `pt`, `en`), or `english` itself.
#[must_use]
pub fn text_in(lang: &str, english: &str) -> String {
    engine().strings.lookup(lang, english).unwrap_or(english).to_owned()
}

/// `english` in the menu's language.
#[must_use]
pub fn text(english: &str) -> String {
    text_in(&menu_lang(), english)
}

/// `MkwVkHost.engine_text`: `english` in `lang` as a C string valid for the run, or `english` itself (never null for a
/// non-null `english`). Any thread.
///
/// # Safety
/// `lang` and `english` are null or NUL-ended strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_engine_text(lang: *const c_char, english: *const c_char) -> *const c_char {
    if english.is_null() {
        return english;
    }
    // SAFETY: the caller's NUL-ended strings, read for this call alone.
    let (Ok(en), lang) = (unsafe { CStr::from_ptr(english) }.to_str(), unsafe { c_str(lang) }) else {
        return english;
    };
    let e = engine();
    for l in chain(lang) {
        if let Some(s) = e.c.get(&(l.to_ascii_lowercase(), en.to_owned())) {
            return s.as_ptr();
        }
    }
    english
}

/// A C string or "" (null, or not UTF-8).
unsafe fn c_str<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        return "";
    }
    // SAFETY: the caller's NUL-ended string.
    unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_every_text_and_keeps_its_conversions() {
        let e = engine();
        assert_eq!(e.strings.langs.len(), FILES.len(), "a file did not parse");
        let en = &e.strings.langs["en"];
        let conv = |s: &str| s.match_indices('%').map(|(i, _)| s[i..].chars().nth(1)).collect::<Vec<_>>();
        for (code, texts) in &e.strings.langs {
            assert_eq!(texts.keys().collect::<Vec<_>>(), en.keys().collect::<Vec<_>>(), "{code}: not English's texts");
            for (k, v) in texts {
                assert!(!v.is_empty(), "{code}: {k}");
                assert_eq!(conv(k), conv(v), "{code}: {k:?} and {v:?}");
                if code != "en" && k.len() > 12 && !k.starts_with('%') {
                    assert_ne!(k, v, "{code}: {k:?} is not translated");
                }
            }
        }
    }

    #[test]
    fn a_text_in_a_language_its_first_part_or_english() {
        assert_eq!(text_in("fr", "Preparing shaders"), "Préparation des shaders");
        assert_eq!(text_in("fr-CA", "Quit"), text_in("fr", "Quit"), "a region falls back to its language");
        assert_eq!(text_in("xx", "Quit"), "Quit");
        assert_eq!(text_in("fr", "No such text"), "No such text");
        let lang = CString::new("de").unwrap();
        let en = CString::new("Resume").unwrap();
        // SAFETY: two NUL-ended strings.
        let got = unsafe { CStr::from_ptr(game_engine_text(lang.as_ptr(), en.as_ptr())) };
        assert_eq!(got.to_str().unwrap(), "Fortsetzen");
        let none = CString::new("Not one").unwrap();
        // SAFETY: as above.
        assert_eq!(unsafe { game_engine_text(lang.as_ptr(), none.as_ptr()) }, none.as_ptr(), "the English itself");
    }
}
