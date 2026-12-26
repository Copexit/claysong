//! The game's languages: the 16 the game has (its text archives `Mals/<code>.Product.<n>.sarc.zs`), and the ones mods
//! add (a mod's `gameLanguages`, docs/modding/i18n.md#game-languages): each an id of its own, its name on the Game
//! language row, and the language of the game's it is played in (its `base`: what the game is told, whose text archive
//! the mod's texts change).
//!
//! The languages mods add for this run are set once at the start, after the mods are found and before the game asks
//! its language ([`publish`], longshot-game's `game_init`): the host (`host/nn_applet.c`), the Game language row
//! (`settings_host`'s `gameLanguages`, `options_store`'s `Codec::Language`) and the merged-file step read them.

use std::sync::RwLock;

/// The game's own languages, in the Game language row's order after its Auto (`gpu/vk/vk_menu_i18n.cpp` `kGameLangs`,
/// `host/nn_applet.c` `languages`).
pub const STOCK: [&str; 16] = [
    "en-US", "en-GB", "fr", "fr-CA", "de", "it", "es", "es-419", "pt-BR", "nl", "pl", "ru", "ja", "ko", "zh-Hans",
    "zh-Hant",
];

/// Each of [`STOCK`] by its own name, as the Game language row shows them (`gpu/vk/vk_menu_i18n.cpp` `kGameLangs`).
pub const STOCK_NAMES: [&str; 16] = [
    "English (US)",
    "English (UK)",
    "Français (France)",
    "Français (Canada)",
    "Deutsch",
    "Italiano",
    "Español (España)",
    "Español (Latinoamérica)",
    "Português (Brasil)",
    "Nederlands",
    "Polski",
    "Русский",
    "日本語",
    "한국어",
    "简体中文",
    "繁體中文",
];

/// Languages one mod adds, at most.
pub const PER_MOD: usize = 8;
/// Bytes of a language's name, at most.
pub const NAME_MAX: usize = 64;
/// Languages mods add in all, at most (the Game language row's list is the renderer's 16 and these, under its 32).
pub const MAX: usize = 16;

/// A language a mod adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameLanguage {
    /// Its id, a language code that is none of the game's (`en-US-x-retold`, `sv`): what the settings keep.
    pub id: String,
    /// Its name on the Game language row (`English (Retold)`).
    pub name: String,
    /// The game's language it is played in, one of [`STOCK`] as spelled there.
    pub base: String,
}

/// A language added for this run: the language and the mod that adds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    /// The language.
    pub lang: GameLanguage,
    /// Its mod's id.
    pub mod_id: String,
}

/// Whether `code` is a language code: letters, then `-` and letters or digits parts (`en`, `pt-BR`, `zh-Hans`,
/// `es-419`, `en-US-x-retold`), at most 35 bytes. A mod's `strings/` files are named by one too.
#[must_use]
pub fn code_ok(code: &str) -> bool {
    let mut parts = code.split('-');
    let first = parts.next().unwrap_or_default();
    code.len() <= 35
        && (2..=8).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_alphabetic())
        && parts.all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The game's language `code` names, any case, as [`STOCK`] spells it.
#[must_use]
pub fn stock(code: &str) -> Option<&'static str> {
    STOCK.iter().copied().find(|c| c.eq_ignore_ascii_case(code))
}

static ADDED: RwLock<Vec<Added>> = RwLock::new(Vec::new());
/// The id of the language the run is played in when a mod adds it ([`set_active`]).
static ACTIVE: RwLock<Option<String>> = RwLock::new(None);

/// The language the run is played in, as the host chose it at the start (`hos_game_language_id`): a mod's language's
/// id, or one of the game's (no mod's: the mods' texts of no language apply).
pub fn set_active(id: &str) {
    *ACTIVE.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(id.to_owned());
}

/// The language a mod adds that the run is played in, `None` when it is one of the game's.
#[must_use]
pub fn active() -> Option<Added> {
    let id = ACTIVE.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()?;
    find(&id)
}

/// The languages the mods add, each mod's in its `gameLanguages` order, the mods in the list's: an id twice, or more
/// than [`MAX`], is the first mod's. The languages kept, and each one left out with why.
#[must_use]
pub fn keep(mods: impl IntoIterator<Item = (String, Vec<GameLanguage>)>) -> (Vec<Added>, Vec<(Added, &'static str)>) {
    let mut kept: Vec<Added> = Vec::new();
    let mut out = Vec::new();
    for (mod_id, langs) in mods {
        for lang in langs {
            let a = Added { lang, mod_id: mod_id.clone() };
            if stock(&a.lang.id).is_some() {
                out.push((a, "it is one of the game's own languages"));
            } else if kept.iter().any(|k| k.lang.id.eq_ignore_ascii_case(&a.lang.id)) {
                out.push((a, "another mod above it in the list adds a language of that id"));
            } else if kept.len() >= MAX {
                out.push((a, "the mods add more than 16 languages"));
            } else {
                kept.push(a);
            }
        }
    }
    (kept, out)
}

/// The languages the loading mods add, set for the run ([`keep`]'s). Returns each language left out, and why (the
/// caller says them in the log).
pub fn publish(mods: impl IntoIterator<Item = (String, Vec<GameLanguage>)>) -> Vec<(Added, &'static str)> {
    let (kept, out) = keep(mods);
    *ADDED.write().unwrap_or_else(std::sync::PoisonError::into_inner) = kept;
    out
}

/// The languages the mods add for this run, in the Game language row's order (after the game's).
#[must_use]
pub fn added() -> Vec<Added> {
    ADDED.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// The language a mod adds of id `id` (any case), for this run.
#[must_use]
pub fn find(id: &str) -> Option<Added> {
    ADDED
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|a| a.lang.id.eq_ignore_ascii_case(id))
        .cloned()
}

/// The game's language `code` is played in: itself when it is one of the game's ([`STOCK`]'s spelling), a mod's
/// language's base when a loading mod adds it, `None` otherwise.
#[must_use]
pub fn played_in(code: &str) -> Option<String> {
    stock(code).map(str::to_owned).or_else(|| find(code).map(|a| a.lang.base))
}

/// The game's language a language no loading mod adds falls back to: its code's first parts, while they are one of the
/// game's (`en-US-x-retold`: `en-US`), else `None` (English (US), the host's own).
#[must_use]
pub fn fallback(code: &str) -> Option<&'static str> {
    let mut s = code;
    while let Some(i) = s.rfind('-') {
        s = &s[..i];
        if let Some(c) = stock(s) {
            return Some(c);
        }
    }
    None
}

/// The Game language row's value of `code` (its choice's place after the row's Auto): the game's `k` (1 to 16) for
/// the `k`-th of [`STOCK`], `16 + k` for the `k`-th language the mods add, 0 for none.
#[must_use]
pub fn row_value(code: &str) -> i64 {
    let code = code.split([' ', '\t']).next().unwrap_or("");
    if let Some(i) = STOCK.iter().position(|c| c.eq_ignore_ascii_case(code)) {
        return i as i64 + 1;
    }
    let added = ADDED.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    added.iter().position(|a| a.lang.id.eq_ignore_ascii_case(code)).map_or(0, |i| (STOCK.len() + i) as i64 + 1)
}

/// The code of the Game language row's value `n` ([`row_value`]'s), `None` for 0 or past the list.
#[must_use]
pub fn row_code(n: i64) -> Option<String> {
    let i = usize::try_from(n.checked_sub(1)?).ok()?;
    if let Some(c) = STOCK.get(i) {
        return Some((*c).to_owned());
    }
    ADDED.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(i - STOCK.len()).map(|a| a.lang.id.clone())
}

#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn lang(id: &str, base: &str) -> GameLanguage {
        GameLanguage { id: id.to_owned(), name: format!("{id}'s name"), base: base.to_owned() }
    }

    #[test]
    fn codes() {
        assert!(code_ok("en-US-x-retold") && code_ok("sv") && code_ok("zh-Hans"));
        assert!(!code_ok("e") && !code_ok("en_US") && !code_ok("en--US") && !code_ok("-en"));
        assert_eq!(stock("PT-br"), Some("pt-BR"));
        assert_eq!(fallback("en-US-x-retold"), Some("en-US"));
        assert_eq!(fallback("fr-x-old"), Some("fr"));
        assert_eq!(fallback("sv"), None);
    }

    #[test]
    fn the_runs_languages() {
        let _g = TEST_LOCK.lock().unwrap();
        let left = publish([
            ("a/one".to_owned(), vec![lang("en-US-x-retold", "en-US"), lang("sv", "en-GB")]),
            ("b/two".to_owned(), vec![lang("SV", "de")]),
        ]);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].0.mod_id, "b/two");
        assert_eq!(played_in("en-us-x-RETOLD").as_deref(), Some("en-US"));
        assert_eq!(played_in("sv").as_deref(), Some("en-GB"));
        assert_eq!(played_in("ja").as_deref(), Some("ja"));
        assert_eq!(played_in("xx"), None);
        assert_eq!(row_value("ja"), 13);
        assert_eq!(row_value("sv"), 18);
        assert_eq!(row_value("xx"), 0);
        assert_eq!(row_code(17).as_deref(), Some("en-US-x-retold"));
        assert_eq!(row_code(16).as_deref(), Some("zh-Hant"));
        assert_eq!(row_code(19), None);
        assert_eq!(row_code(0), None);
        set_active("SV");
        assert_eq!(active().map(|a| a.mod_id).as_deref(), Some("a/one"));
        set_active("ja");
        assert!(active().is_none());
        publish(std::iter::empty());
        assert_eq!(row_value("sv"), 0);
    }
}
