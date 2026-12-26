//! Declared settings (spec 11.5; `docs/modding/settings.md` has every rule for authors, and the launcher keeps
//! the same: `game/crates/api/vectors/manifest.json`): what a setting is, the values it takes, and its values' JSON forms.
//!
//! A script mod's settings come from its `mod.toml` ([`read`]); a native mod's from its
//! [`SettingDecl`](crate::settings::SettingDecl)s, made into the same [`SettingSpec`] by the settings service. The
//! checks and the JSON forms are the same for both.

use serde_json::Value as J;

use crate::json;
use crate::settings::{Codec, NativeUse, Reader, Section, Store};

/// Settings one mod declares, at most.
pub const SETTINGS_MAX: usize = 64;
/// The most bytes of a setting's id.
pub const ID_MAX: usize = 64;
/// The most bytes of a label, and of each choice's option.
pub const LABEL_MAX: usize = 128;
/// The most bytes of a help text.
pub const HELP_MAX: usize = 1024;
/// A choice's options, at most.
pub const OPTIONS_MAX: usize = 64;
/// The most bytes of a slider's or a number's unit.
pub const UNIT_MAX: usize = 16;
/// A text's `maxLength`, at most.
pub const TEXT_MAX: usize = 4096;
/// A text's `maxLength` when it gives none.
pub const TEXT_DEFAULT: usize = 256;
/// The most bytes of a key's or a button's name.
pub const KEY_MAX: usize = 32;
/// A slider's steps from its min to its max, at most (the menu moves it a step a press).
pub const STEPS_MAX: f64 = 10_000.0;

/// Where a setting's value is kept: the mod's storage scopes, in storage's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SettingScope {
    /// One value for the PC.
    Global,
    /// One value per mod list (the default).
    Profile,
    /// One value per save, following the game's save slot.
    Save,
}

named_enum::named_enum!(SettingScope { Global => "global", Profile => "profile", Save => "save" });

/// What a setting holds, with what each type has of its own.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingType {
    /// `true` or `false`.
    Toggle,
    /// One of a list, by index.
    Choice {
        /// The options' labels.
        options: Vec<String>,
    },
    /// A number from `min` to `max`, on a step from `min`.
    Slider {
        /// Its lowest.
        min: f64,
        /// Its highest.
        max: f64,
        /// Its step (1 when not given).
        step: f64,
        /// Its unit, `None` for none.
        unit: Option<String>,
    },
    /// A finite number, within its bounds when it has them (and on a step from `min`, or 0, when it has a step).
    Number {
        /// Its lowest, when it has one.
        min: Option<f64>,
        /// Its highest, when it has one.
        max: Option<f64>,
        /// Its step (0: any).
        step: f64,
        /// Its unit, `None` for none.
        unit: Option<String>,
    },
    /// Text of at most `max_length` bytes with no control character.
    Text {
        /// Its most bytes of UTF-8.
        max_length: usize,
        /// Shown as dots, never logged.
        secret: bool,
    },
    /// A key and a controller button: `{"key": name or null, "pad": name or null}`.
    Keybind,
    /// `"#rrggbb"`.
    Color,
    /// A button of a native mod's: no value (`null`), an action when pressed.
    Button,
    /// A control of the Controls page (Claysong's own `system/controls`): `true` or `false`, its Toggle column; its
    /// inputs are the host's lines (`api::settings::SettingKind::Binding`).
    Binding {
        /// It takes gamepad inputs (`"pad": true`).
        pad: bool,
        /// It has a Toggle column (`"toggle": true`).
        toggle: bool,
    },
}

impl SettingType {
    /// Its name in `mod.toml`.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            SettingType::Toggle => "toggle",
            SettingType::Choice { .. } => "choice",
            SettingType::Slider { .. } => "slider",
            SettingType::Number { .. } => "number",
            SettingType::Text { .. } => "text",
            SettingType::Keybind => "keybind",
            SettingType::Color => "color",
            SettingType::Button => "button",
            SettingType::Binding { .. } => "binding",
        }
    }
}

/// A `"displayScale"`, at most.
pub const DISPLAY_SCALE_MAX: f64 = 1e6;
/// The decimals a `"displayScale"` may have, at most (`0.0001`).
pub const DISPLAY_DECIMALS_MAX: usize = 4;

/// The decimals a value shown times `scale` is written with: as many as `scale` has (`0.1` one, `0.25` two, `10`
/// none); `None` for a scale with more than [`DISPLAY_DECIMALS_MAX`].
#[must_use]
pub fn scale_decimals(scale: f64) -> Option<usize> {
    if !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    (0..=DISPLAY_DECIMALS_MAX).find(|&d| {
        let k = scale * [1.0, 10.0, 100.0, 1000.0, 10000.0][d];
        (k - k.round()).abs() < 1e-9 * k.max(1.0)
    })
}

/// A value as a row with `scale` shows it (`40` at `0.1`: `"4.0"`); `None` for a scale [`scale_decimals`] refuses.
#[must_use]
pub fn scaled_text(value: f64, scale: f64) -> Option<String> {
    let d = scale_decimals(scale)?;
    Some(format!("{:.d$}", value * scale))
}

/// One declared setting.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingSpec {
    /// Its id: a lower-case letter, then letters, digits and `_` (a property name in every language the API has); one
    /// kept in the options file or for the run (`"store"`) may hold a `-` too, as an options line's key may.
    pub id: String,
    /// Its row's label.
    pub label: String,
    /// Its row's help, `None` for none.
    pub help: Option<String>,
    /// What it holds.
    pub kind: SettingType,
    /// Where its value is kept ("profile" when not given).
    pub scope: SettingScope,
    /// A change takes effect at the next start.
    pub restart: bool,
    /// Its default, in its canonical JSON form ([`json_of`] of it).
    pub default: J,
    /// Where its value is kept: `"store"` (`"options"`: `longshot_options.ini` under its id; `"run"`: for the run
    /// alone), else its scope's storage ([`Store::Global`], [`Store::Profile`], [`Store::Save`]).
    pub store: Store,
    /// Its row's place in the Insert menu (`"place"`: tab, section, after or before a key, order); `None` for the mod's
    /// own page in the Mods tab alone.
    pub place: Option<Section>,
    /// Quality presets leave it alone (`"presetExempt"`).
    pub preset_exempt: bool,
    /// Its row is shown only while this setting is not 0 or off (`"shownIf"`): one of the mod's own by its id, or
    /// another mod's as `<mod id>:<id>`.
    pub shown_if: Option<String>,
    /// Its row is locked while another setting is on (`"lockedBy"`): shown greyed out with a reason, the player's
    /// changes refused, and showing [`LockedBy::value`] meanwhile. `None`: never.
    pub locked_by: Option<LockedBy>,
    /// A choice's line of help per option, shown under its row (`"hints"`; empty for none).
    pub hints: Vec<String>,
    /// A slider's or a number's own text at its default (`"defaultText"`: `"100% (original)"`).
    pub default_text: Option<String>,
    /// A slider's or a number's value as its row shows it, times this (`"displayScale"`: `0.1` shows a value kept in
    /// tenths, `40`, as `4.0`); `None` the value itself. The value kept and set stays the unscaled one.
    pub display_scale: Option<f64>,
    /// (system mods only, until input movies name settings by key: the clean break takes it away) its old `HOS_OPT_*`
    /// number, which an input movie recorded before holds.
    pub legacy_id: Option<u16>,
    /// Its ids before (`"renamedFrom"`: one id or a list, newest first): a value kept under an old id and none under this
    /// one is read as this setting's, and written back under this id alone.
    pub renamed_from: Vec<String>,
    /// (Claysong's own area mods only) who reads it natively and how it is written: [`NativeUse`].
    pub native: NativeUse,
}

/// A setting's `"lockedBy"`: `{ setting = <id, or "owner/name:id">, why = <text>, value? = <a value of the setting> }`.
/// While `setting` is on (not 0 or off), the row is locked: greyed out, `why` under its help, the player's changes
/// refused, and it shows `value` (its own value otherwise). The setting's value is left as it is: what reads it holds it
/// to the other one itself (Pause in background and Mute in background: host/nn_audio.c).
#[derive(Debug, Clone, PartialEq)]
pub struct LockedBy {
    /// The setting that locks it, as a `"shownIf"` names one.
    pub setting: String,
    /// Why, shown under the row's help while it is locked.
    pub why: String,
    /// The value the row shows while it is locked, in its canonical JSON form; `None` its own.
    pub value: Option<J>,
}

impl SettingSpec {
    /// Its default as JSON text: what `get` gives while nothing is stored.
    #[must_use]
    pub fn default_json(&self) -> String {
        json_of(self, &self.default)
    }

    /// Whether it is a secret text (its value never logged).
    #[must_use]
    pub fn secret(&self) -> bool {
        matches!(self.kind, SettingType::Text { secret: true, .. })
    }
}

/// The names a keybind's key may have (the menu's keybind rows' and `claysong/ui`'s Keybind's): `key_names`', the one
/// table (A to Z, 0 to 9, F1 to F24, Num0 to Num9, and the named ones, the mouse's buttons too).
#[must_use]
pub fn key_ok(k: &str) -> bool {
    key_names::is_name(k)
}

/// The keys a keybind names by a word or a sign (beside A to Z, 0 to 9, F1 to F24 and Num0 to Num9).
pub(crate) fn key_names() -> Vec<&'static str> {
    key_names::NAMED.iter().map(|n| n.name).collect()
}

/// The names a controller button may have, by the Switch's own labels.
#[must_use]
pub fn pad_ok(p: &str) -> bool {
    pad_chord(p).is_some()
}

/// The controller's buttons in the API's order (`PadButton`'s): each by its `PadButton` name, and the Mods tab's name
/// where it has another (`Up`, `LStick`).
const PAD_NAMES: [(&str, &str); 16] = [
    ("a", "a"),
    ("b", "b"),
    ("x", "x"),
    ("y", "y"),
    ("l", "l"),
    ("r", "r"),
    ("zl", "zl"),
    ("zr", "zr"),
    ("plus", "plus"),
    ("minus", "minus"),
    ("ls", "lstick"),
    ("rs", "rstick"),
    ("dpadLeft", "left"),
    ("dpadUp", "up"),
    ("dpadRight", "right"),
    ("dpadDown", "down"),
];

/// A keybind's `pad`: one controller button or a chord of them joined with `+` (`"ZR"`, `"L+R"`, `"minus+rs"`), each
/// by its `PadButton` name or the Mods tab's (`Up`, `LStick`), in any case. Its buttons' bits in `PadButton`'s order,
/// `None` when a part is no button. The one reader of a pad: the manifest's check and `input.action` both.
#[must_use]
pub fn pad_chord(text: &str) -> Option<u32> {
    let mut out = 0;
    for part in text.split('+') {
        let i =
            PAD_NAMES.iter().position(|(n, alias)| n.eq_ignore_ascii_case(part) || alias.eq_ignore_ascii_case(part))?;
        out |= 1 << i;
    }
    Some(out)
}

fn color_ok(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// `v` on a step of `step` from `from`, within a millionth of a step (decimal steps such as 0.1 are not exact in binary).
fn on_step(v: f64, from: f64, step: f64) -> bool {
    let k = (v - from) / step;
    if !(k < 1e15 && k > -1e15) {
        return false; // (past where a double holds every step)
    }
    let r = (k.abs() + 0.5).trunc().copysign(k);
    (k - r).abs() < 1e-6
}

fn whole_in(v: &J, lo: f64, hi: f64) -> bool {
    v.as_f64().is_some_and(|n| n >= lo && n <= hi && n.fract() == 0.0)
}

fn finite(v: &J) -> bool {
    v.as_f64().is_some_and(f64::is_finite)
}

/// Text of at most `max` bytes with no control character (the empty text too).
pub(crate) fn setting_text_ok(s: &str, max: usize) -> bool {
    s.len() <= max && !s.bytes().any(|c| c < 0x20 || c == 0x7f)
}

/// Text of 1 to `max` bytes with no control character.
pub(crate) fn text_ok(s: &str, max: usize) -> bool {
    !s.is_empty() && setting_text_ok(s, max)
}

/// Whether `v` is one of `s`'s values; why not when it is not.
pub fn value_ok(s: &SettingSpec, v: &J) -> Result<(), String> {
    let g = |x: f64| json::printf_g(x, 6);
    match &s.kind {
        SettingType::Toggle => v.as_bool().map(|_| ()).ok_or_else(|| "a toggle is true or false".into()),
        SettingType::Choice { options } => {
            let n = options.len();
            // (a choice whose options go on with a list only the renderer or the host knows, `choicesFrom`: any index
            // past its own; the list's end is the codec's to check, api::settings::service options_lines)
            if s.native.choices_from.is_some() && whole_in(v, 0.0, f64::from(i32::MAX)) {
                return Ok(());
            }
            if whole_in(v, 0.0, n as f64 - 1.0) {
                Ok(())
            } else {
                Err(format!("a choice is the index of one of its {n} options, 0 to {}", n as i64 - 1))
            }
        }
        SettingType::Slider { min, max, step, .. } => {
            let Some(n) = v.as_f64().filter(|n| n >= min && n <= max) else {
                return Err(format!("a number from {} to {}", g(*min), g(*max)));
            };
            if !on_step(n, *min, *step) {
                return Err(format!("{} is not on a step of {} from {}", g(n), g(*step), g(*min)));
            }
            Ok(())
        }
        SettingType::Number { min, max, step, .. } => {
            let Some(n) = v.as_f64() else { return Err("a number".into()) };
            if min.is_some_and(|lo| n < lo) || max.is_some_and(|hi| n > hi) {
                return Err(match (min, max) {
                    (Some(lo), Some(hi)) => format!("a number from {} to {}", g(*lo), g(*hi)),
                    (Some(lo), None) => format!("a number of at least {}", g(*lo)),
                    (None, Some(hi)) => format!("a number of at most {}", g(*hi)),
                    (None, None) => unreachable!("a bound was passed"),
                });
            }
            let from = min.unwrap_or(0.0);
            if *step > 0.0 && !on_step(n, from, *step) {
                return Err(format!("{} is not on a step of {} from {}", g(n), g(*step), g(from)));
            }
            Ok(())
        }
        SettingType::Text { max_length, .. } => match v.as_str() {
            None => Err("a text is a string".into()),
            Some(t) if !setting_text_ok(t, *max_length) => {
                Err(format!("a text of at most {max_length} bytes, with no control character (no line break)"))
            }
            Some(_) => Ok(()),
        },
        SettingType::Keybind => {
            let Some(o) = v.as_object() else {
                return Err("a keybind is {\"key\": a key's name or null, \"pad\": a button's name or null}".into());
            };
            for (k, f) in o {
                let key = k == "key";
                if !key && k != "pad" {
                    let k: String = k.chars().take(32).collect();
                    return Err(format!("a keybind has \"key\" and \"pad\", not \"{k}\""));
                }
                if f.is_null() {
                    continue;
                }
                let ok = f.as_str().is_some_and(|n| if key { key_ok(n) } else { pad_ok(n) });
                if !ok {
                    return Err(if key {
                        "\"key\" is a key's name, such as \"F6\", \"K\" or \"Space\", or null".into()
                    } else {
                        "\"pad\" is a button's name, such as \"L\", \"ZR\" or \"Minus\", or null".into()
                    });
                }
            }
            Ok(())
        }
        SettingType::Color => {
            if v.as_str().is_some_and(color_ok) {
                Ok(())
            } else {
                Err("a color is \"#rrggbb\"".into())
            }
        }
        SettingType::Button => {
            if v.is_null() {
                Ok(())
            } else {
                Err("a button has no value".into())
            }
        }
        SettingType::Binding { toggle, .. } => match v.as_bool() {
            Some(on) if on && !toggle => Err("a binding with no Toggle column is false".into()),
            Some(_) => Ok(()),
            None => Err("a binding's value is its Toggle, true or false".into()),
        },
    }
}

/// A value of `s` (one [`value_ok`] took) as the JSON text a setting's value is kept as: numbers as the C wrote them,
/// a colour in lower case, a keybind as `{"key":..,"pad":..}`.
#[must_use]
pub fn json_of(s: &SettingSpec, v: &J) -> String {
    match &s.kind {
        SettingType::Toggle | SettingType::Binding { .. } => {
            if v.as_bool() == Some(true) { "true" } else { "false" }.into()
        }
        SettingType::Choice { .. } | SettingType::Slider { .. } | SettingType::Number { .. } => {
            json::number(v.as_f64().unwrap_or(0.0))
        }
        SettingType::Text { .. } => json::string(v.as_str().unwrap_or("")),
        SettingType::Color => json::string(&v.as_str().unwrap_or("#ffffff").to_ascii_lowercase()),
        SettingType::Keybind => {
            let part = |k: &str| v.get(k).and_then(J::as_str).map_or_else(|| "null".to_owned(), json::string);
            format!("{{\"key\":{},\"pad\":{}}}", part("key"), part("pad"))
        }
        SettingType::Button => "null".into(),
    }
}

/// A setting's id as `mod.toml` may give it: `line`, one kept in the options file or for the run, may hold a `-` or a
/// `:` (an options line's key as players' files hold it: `no-clip_flight`, `autosave:`).
fn id_ok(s: &str, line: bool) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= ID_MAX
        && b[0].is_ascii_lowercase()
        && b[1..].iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_' || (line && (c == b'-' || c == b':')))
}

/// One of `"reads"`: another mod's id and one of its settings' (`system/cheats:debug_tools`).
#[must_use]
pub fn read_ok(s: &str) -> bool {
    s.split_once(':').is_some_and(|(m, k)| super::id_valid(m) && id_ok(k, true))
}

/// A `"shownIf"`: a setting's id, or a mod's id and a setting's (`system/crt:crt_filter`).
fn shown_if_ok(s: &str) -> bool {
    match s.split_once(':') {
        Some((m, k)) => super::id_valid(m) && id_ok(k, true),
        None => id_ok(s, true),
    }
}

/// A setting's `"place"`: `{"tab": .., "section"?: .., "after"? | "before"?: <key>, "order"?: <integer>}`, each name 1
/// to 64 bytes with no control character.
pub(crate) fn place_of(p: &J) -> Result<crate::settings::Section, String> {
    let Some(o) = p.as_object() else {
        return Err("an object of \"tab\", \"section\", \"after\", \"before\" and \"order\"".into());
    };
    if let Some(k) = o.keys().find(|k| !["tab", "section", "after", "before", "order"].contains(&k.as_str())) {
        return Err(format!("\"{}\" is not a field of a place", k.chars().take(32).collect::<String>()));
    }
    let name = |field: &str| -> Result<Option<String>, String> {
        match o.get(field) {
            None => Ok(None),
            Some(v) => match v.as_str() {
                Some(s) if text_ok(s, 64) => Ok(Some(s.to_owned())),
                _ => Err(format!("\"{field}\" is a row's key or a section's id, 1 to 64 bytes")),
            },
        }
    };
    let Some(tab) = name("tab")? else { return Err("\"tab\" is required".into()) };
    let (after, before) = (name("after")?, name("before")?);
    if after.is_some() && before.is_some() {
        return Err("one of \"after\" and \"before\"".into());
    }
    let order = match o.get("order") {
        None => 0,
        Some(v) => match v.as_i64().and_then(|n| i32::try_from(n).ok()) {
            Some(n) => n,
            None => return Err("\"order\" is a whole number".into()),
        },
    };
    Ok(crate::settings::Section {
        tab: tab.into(),
        heading: name("section")?.unwrap_or_default().into(),
        order,
        after: after.map(Into::into),
        before: before.map(Into::into),
    })
}

/// The `"type"`s a setting may have, by name (`button` and `binding`: Claysong's own built-in mods only).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ty {
    Toggle,
    Choice,
    Slider,
    Number,
    Text,
    Keybind,
    Color,
    Button,
    Binding,
}

impl Ty {
    const ALL: [(&'static str, Ty); 9] = [
        ("toggle", Ty::Toggle),
        ("choice", Ty::Choice),
        ("slider", Ty::Slider),
        ("number", Ty::Number),
        ("text", Ty::Text),
        ("keybind", Ty::Keybind),
        ("color", Ty::Color),
        ("button", Ty::Button),
        ("binding", Ty::Binding),
    ];

    fn by_name(s: &str) -> Option<Ty> {
        Self::ALL.iter().find(|(n, _)| *n == s).map(|(_, t)| *t)
    }

    fn name(self) -> &'static str {
        Self::ALL.iter().find(|(_, t)| *t == self).map_or("", |(n, _)| n)
    }

    /// A slider's or a number's: `min`, `max`, `step`, `unit`, `defaultText`, `displayScale`.
    fn ranged(self) -> bool {
        matches!(self, Ty::Slider | Ty::Number)
    }
}

/// The fields of one entry of `"settings"`, each read by its kind; a field at fault is named in the message.
struct Fields<'a>(&'a serde_json::Map<String, J>);

impl Fields<'_> {
    fn get(&self, field: &str) -> Option<&J> {
        self.0.get(field)
    }

    fn has(&self, field: &str) -> bool {
        self.0.contains_key(field)
    }

    /// `true` or `false`, `false` when it is not given.
    fn flag(&self, field: &str) -> Result<bool, String> {
        self.get(field).map_or(Ok(false), |v| v.as_bool().ok_or_else(|| format!("\"{field}\" is true or false")))
    }

    /// A string that `ok` takes, `None` when it is not given; `why` otherwise.
    fn text(
        &self,
        field: &str,
        ok: impl Fn(&str) -> bool,
        why: impl FnOnce() -> String,
    ) -> Result<Option<String>, String> {
        match self.get(field) {
            None => Ok(None),
            Some(J::String(s)) if ok(s) => Ok(Some(s.clone())),
            Some(_) => Err(why()),
        }
    }

    /// Text of 1 to `max` bytes with no control character.
    fn short(&self, field: &str, max: usize) -> Result<Option<String>, String> {
        self.text(field, |s| text_ok(s, max), || format!("\"{field}\" is text of 1 to {max} bytes"))
    }

    /// A list of strings, each one `ok` takes; `why` otherwise.
    fn texts(&self, field: &str, ok: impl Fn(&str) -> bool, why: impl Fn() -> String) -> Result<Vec<String>, String> {
        let Some(list) = self.get(field).map(|v| v.as_array().ok_or_else(&why)).transpose()? else {
            return Ok(Vec::new());
        };
        list.iter().map(|v| v.as_str().filter(|s| ok(s)).map(str::to_owned).ok_or_else(&why)).collect()
    }
}

/// One entry of `"settings"` read and checked as `settings.md` says; why not (the field at fault is `"settings"`).
/// `system`: Claysong's own system mod's manifest, which alone may name a `legacyId` (until input
/// movies name settings by key: the clean break) and have a `"button"`.
pub fn read(x: &J, system: bool) -> Result<SettingSpec, String> {
    let Some(obj) = x.as_object() else { return Err("an entry that is not an object".into()) };
    let f = Fields(obj);
    let store = match f.get("store") {
        None => None,
        Some(J::String(s)) if s == "options" => Some(Store::Options),
        Some(J::String(s)) if s == "run" => Some(Store::Run),
        Some(_) => {
            let id: String = f.get("id").and_then(J::as_str).unwrap_or("").chars().take(80).collect();
            return Err(format!("\"{id}\": \"store\" is \"options\" or \"run\""));
        }
    };
    let id = match f.get("id").and_then(J::as_str) {
        None => return Err("a setting without an \"id\" (a string)".into()),
        Some(id) if !id_ok(id, store.is_some()) => {
            let id: String = id.chars().take(80).collect();
            return Err(format!(
                "\"{id}\" is not a setting's id (a lower-case letter, then letters, digits and _, at most {ID_MAX})"
            ));
        }
        Some(id) => id.to_owned(),
    };
    let what = format!("\"{id}\"");
    read_fields(&f, system, store, id).map_err(|m| format!("{what}: {m}"))
}

/// [`read`] once the setting's id is known: why not, without the id.
fn read_fields(f: &Fields, system: bool, store: Option<Store>, id: String) -> Result<SettingSpec, String> {
    if f.has("native") {
        return Err("there is no \"native\" object: its fields (store, presetExempt, shownIf, hints, defaultText) are the setting's own".into());
    }
    let ty = match f.get("type").and_then(J::as_str).and_then(Ty::by_name) {
        Some(t @ (Ty::Button | Ty::Binding)) if !system => {
            return Err(format!("\"{}\" is for Claysong's own built-in mods", t.name()));
        }
        Some(t) => t,
        None => return Err("\"type\" is one of toggle, choice, slider, number, text, keybind, color".into()),
    };
    let label = (f.get("label").and_then(J::as_str).filter(|l| text_ok(l, LABEL_MAX)).map(str::to_owned))
        .ok_or_else(|| format!("\"label\" is text of 1 to {LABEL_MAX} bytes, with no control character"))?;
    let help = f.text(
        "help",
        |h| text_ok(h, HELP_MAX),
        || format!("\"help\" is text of 1 to {HELP_MAX} bytes, with no control character"),
    )?;
    let scope = match f.get("scope") {
        None => SettingScope::Profile,
        Some(_) if store.is_some() => return Err("\"store\" or \"scope\": one, not both".into()),
        Some(s) => {
            s.as_str().and_then(SettingScope::by_name).ok_or("\"scope\" is \"global\", \"profile\" or \"save\"")?
        }
    };
    let store = store.unwrap_or(match scope {
        SettingScope::Global => Store::Global,
        SettingScope::Profile => Store::Profile,
        SettingScope::Save => Store::Save,
    });
    // (a value kept in the options file or for the run is one for the PC: its scope as the checks see it)
    let pc = matches!(store, Store::Options | Store::Run);
    let scope = if pc { SettingScope::Global } else { scope };
    let preset_exempt = f.flag("presetExempt")?;
    let shown_if = f.text("shownIf", shown_if_ok, || {
        "\"shownIf\" is a setting's id, or a mod's id and a setting's: \"owner/name:id\"".into()
    })?;
    if f.has("hints") && ty != Ty::Choice {
        return Err("\"hints\" is for a choice".into());
    }
    if f.get("hints").is_some_and(|h| !h.is_array()) {
        return Err("\"hints\" is a list of texts, one an option".into());
    }
    let hints = f.texts(
        "hints",
        |h| setting_text_ok(h, HELP_MAX),
        || format!("a hint is text of at most {HELP_MAX} bytes, with no control character"),
    )?;
    // (a field of another type's is refused, so a mistyped setting is found here and not by a player)
    for field in ["defaultText", "displayScale"] {
        if f.has(field) && !ty.ranged() {
            return Err(format!("\"{field}\" is for a slider or a number"));
        }
    }
    let default_text = f.short("defaultText", LABEL_MAX)?;
    let display_scale = match f.get("displayScale") {
        None => None,
        Some(v) => Some(
            v.as_f64().filter(|k| *k > 0.0 && *k <= DISPLAY_SCALE_MAX && scale_decimals(*k).is_some()).ok_or_else(
                || {
                    format!(
                        "\"displayScale\" is a number above 0, at most {DISPLAY_SCALE_MAX}, with at most \
                 {DISPLAY_DECIMALS_MAX} decimals"
                    )
                },
            )?,
        ),
    };
    let legacy_id = match f.get("legacyId") {
        None => None,
        Some(_) if !system => return Err("\"legacyId\" is for Claysong's own built-in mods".into()),
        Some(v) => Some(
            v.as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .ok_or("\"legacyId\" is an option's old number, 0 to 65535")?,
        ),
    };
    let renamed_from = match f.get("renamedFrom") {
        None => Vec::new(),
        Some(v) => {
            let ids: Vec<&J> = match v {
                J::Array(a) => a.iter().collect(),
                one => vec![one],
            };
            let mut out: Vec<String> = Vec::with_capacity(ids.len());
            for v in ids {
                match v.as_str() {
                    Some(old) if id_ok(old, pc) && old != id && !out.iter().any(|o| o == old) => {
                        out.push(old.to_owned())
                    }
                    _ => {
                        return Err(
                            "\"renamedFrom\" is its old id, or a list of them: each a setting's id, not its own, once"
                                .into(),
                        );
                    }
                }
            }
            out
        }
    };
    let restart = f.flag("restart")?;
    let secret = f.flag("secret")?;
    if f.has("secret") && ty != Ty::Text {
        return Err("\"secret\" is for a text".into());
    }
    let place = f.get("place").map(place_of).transpose().map_err(|m| format!("\"place\": {m}"))?;
    let own: [(&str, &[Ty]); 7] = [
        ("toggle", &[Ty::Binding]),
        ("options", &[Ty::Choice]),
        ("min", &[Ty::Slider, Ty::Number]),
        ("max", &[Ty::Slider, Ty::Number]),
        ("step", &[Ty::Slider, Ty::Number]),
        ("unit", &[Ty::Slider, Ty::Number]),
        ("maxLength", &[Ty::Text]),
    ];
    for (field, types) in own {
        if f.has(field) && !types.contains(&ty) {
            return Err(format!("\"{field}\" is not a field of a {}", ty.name()));
        }
    }
    let unit = f.short("unit", UNIT_MAX)?;
    let mut spec = SettingSpec {
        id,
        label,
        help,
        kind: SettingType::Toggle,
        scope,
        restart,
        default: J::Bool(false),
        store,
        place,
        preset_exempt,
        shown_if,
        locked_by: None,
        hints,
        default_text,
        display_scale,
        legacy_id,
        renamed_from,
        native: NativeUse::default(),
    };
    (spec.kind, spec.default) = kind_of(f, ty, &mut spec, unit, secret)?;
    spec.native = native_of(f, system, &spec)?;
    spec.locked_by = locked_by_of(f, &spec)?;
    Ok(spec)
}

/// A setting's `"lockedBy"` ([`LockedBy`]), checked: its setting named as a `"shownIf"` names one, its reason text of 1
/// to [`HELP_MAX`] bytes, and its value one the setting takes. Not for a button (nothing to lock).
fn locked_by_of(f: &Fields, spec: &SettingSpec) -> Result<Option<LockedBy>, String> {
    let Some(v) = f.get("lockedBy") else { return Ok(None) };
    let shape =
        || "\"lockedBy\" is { setting = <id, or \"owner/name:id\">, why = <text>, value? = <a value> }".to_owned();
    let o = v.as_object().ok_or_else(shape)?;
    if o.keys().any(|k| !matches!(k.as_str(), "setting" | "why" | "value")) {
        return Err(shape());
    }
    if matches!(spec.kind, SettingType::Button) {
        return Err("\"lockedBy\" is for a setting with a value, not a button".into());
    }
    let setting = o.get("setting").and_then(J::as_str).filter(|s| shown_if_ok(s)).ok_or_else(shape)?.to_owned();
    if setting == spec.id {
        return Err("\"lockedBy\" names another setting, not this one".into());
    }
    let why = o
        .get("why")
        .and_then(J::as_str)
        .filter(|w| !w.is_empty() && setting_text_ok(w, HELP_MAX))
        .ok_or_else(|| format!("\"lockedBy\"'s \"why\" is text of 1 to {HELP_MAX} bytes, with no control character"))?
        .to_owned();
    let value = match o.get("value") {
        None => None,
        Some(v) => {
            value_ok(spec, v).map_err(|m| format!("\"lockedBy\"'s \"value\": {m}"))?;
            Some(serde_json::from_str(&json_of(spec, v)).unwrap_or_else(|_| v.clone()))
        }
    };
    Ok(Some(LockedBy { setting, why, value }))
}

/// A setting's type and its default, from its type's own fields; `spec` holds the fields common to every type (its
/// `kind` is set to the type's while its default is checked).
fn kind_of(
    f: &Fields,
    ty: Ty,
    spec: &mut SettingSpec,
    unit: Option<String>,
    secret: bool,
) -> Result<(SettingType, J), String> {
    let def = f.get("default");
    Ok(match ty {
        Ty::Toggle => {
            let d = def.map_or(Some(false), J::as_bool).ok_or("its default is true or false")?;
            (SettingType::Toggle, J::Bool(d))
        }
        Ty::Choice => {
            let list = f.get("options").and_then(J::as_array).filter(|l| (1..=OPTIONS_MAX).contains(&l.len()));
            if list.is_none() {
                return Err(format!("\"options\" is a list of 1 to {OPTIONS_MAX} labels"));
            }
            let options = f.texts(
                "options",
                |o| text_ok(o, LABEL_MAX),
                || format!("an option is text of 1 to {LABEL_MAX} bytes, with no control character"),
            )?;
            if let Some(twice) = super::twice(options.iter().map(String::as_str)) {
                let twice: String = twice.chars().take(80).collect();
                return Err(format!("the option \"{twice}\" twice"));
            }
            let n = options.len();
            if let Some(d) = def
                && !whole_in(d, 0.0, n as f64 - 1.0)
            {
                return Err(format!("its default is an option's index, 0 to {}", n - 1));
            }
            if !spec.hints.is_empty() && spec.hints.len() != n {
                return Err(format!("\"hints\" has one line an option: {n}"));
            }
            (SettingType::Choice { options }, J::from(def.and_then(J::as_f64).unwrap_or(0.0)))
        }
        Ty::Slider | Ty::Number => {
            let (lo, hi, step) = (f.get("min"), f.get("max"), f.get("step"));
            if [lo, hi, step].into_iter().flatten().any(|v| !finite(v)) {
                return Err("\"min\", \"max\" and \"step\" are numbers".into());
            }
            let slider = ty == Ty::Slider;
            if slider && (lo.is_none() || hi.is_none()) {
                return Err("a slider has \"min\" and \"max\"".into());
            }
            let min = lo.and_then(J::as_f64);
            let max = hi.and_then(J::as_f64);
            if let (Some(a), Some(b)) = (min, max)
                && !(a < b || (!slider && a == b))
            {
                return Err("\"min\" is less than \"max\"".into());
            }
            let step = step.and_then(J::as_f64);
            if step.is_some_and(|s| s <= 0.0) {
                return Err("\"step\" is more than 0".into());
            }
            let step = step.unwrap_or(if slider { 1.0 } else { 0.0 });
            // (a row's arrows and drag step through at most STEPS_MAX; a hidden setting has no row: a system mod's
            // alone, native_of refuses it to a player's mod)
            let hidden = f.get("hidden").and_then(J::as_bool) == Some(true);
            if slider && !hidden && (max.unwrap_or(0.0) - min.unwrap_or(0.0)) / step > STEPS_MAX {
                return Err(format!("more than {} steps from \"min\" to \"max\"", STEPS_MAX as i64));
            }
            if def.is_some_and(|d| !finite(d)) {
                return Err("its default is a number".into());
            }
            let kind = if slider {
                SettingType::Slider { min: min.unwrap_or(0.0), max: max.unwrap_or(0.0), step, unit }
            } else {
                SettingType::Number { min, max, step, unit }
            };
            let d = J::from(def.and_then(J::as_f64).unwrap_or_else(|| min.unwrap_or(0.0)));
            spec.kind = kind.clone();
            if let Err(why) = value_ok(spec, &d) {
                let none = if def.is_some() { "" } else { " (none given: min, or 0)" };
                return Err(format!("its default{none} is not one of its values: {why}"));
            }
            (kind, d)
        }
        Ty::Text => {
            let max_length = match f.get("maxLength") {
                None => TEXT_DEFAULT,
                Some(m) if whole_in(m, 1.0, TEXT_MAX as f64) => m.as_f64().unwrap_or(0.0) as usize,
                Some(_) => return Err(format!("\"maxLength\" is 1 to {TEXT_MAX} (bytes)")),
            };
            let d = f.text(
                "default",
                |d| setting_text_ok(d, max_length),
                || format!("its default is text of at most {max_length} bytes, with no control character"),
            )?;
            (SettingType::Text { max_length, secret }, J::String(d.unwrap_or_default()))
        }
        Ty::Keybind => {
            let (key, pad) = match def {
                None => (None, None),
                Some(J::String(k)) => {
                    // ("F6": the key alone; a "pad" beside it, the controller's button or chord: settings.md)
                    if !key_ok(k) {
                        let k: String = k.chars().take(32).collect();
                        return Err(format!("its default \"{k}\" is not a key's name"));
                    }
                    let pad = match f.get("pad") {
                        None | Some(J::Null) => None,
                        Some(J::String(p)) if pad_ok(p) => Some(p.clone()),
                        Some(_) => {
                            return Err(
                                "\"pad\" is a controller button or a chord joined with +, such as \"ZR\" or \"L+R\""
                                    .into(),
                            );
                        }
                    };
                    (Some(k.clone()), pad)
                }
                Some(d) => {
                    spec.kind = SettingType::Keybind;
                    value_ok(spec, d).map_err(|why| format!("its default: {why}"))?;
                    let s = |k: &str| d.get(k).and_then(J::as_str).map(str::to_owned);
                    (s("key"), s("pad"))
                }
            };
            (SettingType::Keybind, keybind(key.as_deref(), pad.as_deref()))
        }
        Ty::Binding => {
            let kind = SettingType::Binding { pad: f.flag("pad")?, toggle: f.flag("toggle")? };
            let d = def.cloned().unwrap_or(J::Bool(false));
            spec.kind = kind.clone();
            value_ok(spec, &d).map_err(|why| format!("its default: {why}"))?;
            if spec.store != Store::Options {
                return Err("a binding is kept in the options file (store = \"options\")".into());
            }
            (kind, d)
        }
        Ty::Button => {
            if def.is_some() {
                return Err("a button has no default".into());
            }
            (SettingType::Button, J::Null)
        }
        Ty::Color => {
            let d = f.text("default", color_ok, || "its default is \"#rrggbb\"".into())?;
            (SettingType::Color, J::String(d.map_or_else(|| "#ffffff".to_owned(), |c| c.to_ascii_lowercase())))
        }
    })
}

/// The fields of [`NativeUse`] (Claysong's own system mods only: a player's mod refused any of them).
fn native_of(f: &Fields, system: bool, spec: &SettingSpec) -> Result<NativeUse, String> {
    const FIELDS: [&str; 28] = [
        "switchScale",
        "hidden",
        "switch",
        "switchValues",
        "switchAdd",
        "hintWhen",
        "textWhen",
        "noteWhen",
        "lockedWhen",
        "hideWhen",
        "valueFrom",
        "restartWhen",
        "restartLabel",
        "abi",
        "needs",
        "choiceNeeds",
        "choicesFrom",
        "codec",
        "first",
        "shownIn",
        "verb",
        "confirm",
        "stopsAtEnds",
        "wraps",
        "commitOnRelease",
        "notPickable",
        "shownOrder",
        "choiceTop",
    ];
    let mut n = NativeUse::default();
    if !system {
        return match FIELDS.iter().find(|field| f.has(field)) {
            Some(field) => Err(format!("\"{field}\" is for Claysong's own built-in mods")),
            None => Ok(n),
        };
    }
    let choice = matches!(spec.kind, SettingType::Choice { .. });
    // (one of a fixed list: `why` names them)
    let one_of = |field: &str, max: usize, names: &[&str]| -> Result<Option<String>, String> {
        let t = f.short(field, max)?;
        match t {
            Some(t) if !names.contains(&t.as_str()) => Err(format!("\"{field}\" is one of {}", names.join(", "))),
            t => Ok(t),
        }
    };
    if let Some(a) = f.get("abi") {
        const WHY: &str = "\"abi\" is a list of \"renderer\" and \"host\"";
        for r in a.as_array().ok_or(WHY)? {
            let r = r.as_str().and_then(Reader::by_name).ok_or(WHY)?;
            if n.abi.contains(&r) {
                return Err(format!("\"abi\" names \"{}\" twice", r.name()));
            }
            n.abi.push(r);
        }
        if matches!(spec.kind, SettingType::Button) && !n.abi.is_empty() {
            return Err("a button has no value to read: no \"abi\"".into());
        }
    }
    let capabilities = crate::settings::decl::CAPABILITIES;
    n.needs = one_of("needs", 32, capabilities)?;
    if let Some(l) = f.get("choiceNeeds") {
        let SettingType::Choice { options } = &spec.kind else { return Err("\"choiceNeeds\" is for a choice".into()) };
        if l.as_array().is_none_or(|l| l.len() != options.len()) {
            return Err(format!("\"choiceNeeds\" has one entry an option: {}", options.len()));
        }
        n.choice_needs = f.texts(
            "choiceNeeds",
            |c| c.is_empty() || capabilities.contains(&c),
            || "a \"choiceNeeds\" entry is \"\" or a capability".into(),
        )?;
    }
    if f.has("choicesFrom") && !choice {
        f.short("choicesFrom", 32)?;
        return Err("\"choicesFrom\" is for a choice".into());
    }
    n.choices_from = one_of("choicesFrom", 32, crate::settings::decl::CHOICE_LISTS)?;
    if matches!(spec.kind, SettingType::Binding { .. }) {
        n.codec = Codec::Binding; // (its line is its toggle_<name>: a binding names no codec)
        if f.has("codec") {
            return Err("a binding's codec is its own: no \"codec\"".into());
        }
    }
    if let Some(c) = f.short("codec", 16)? {
        n.codec = Codec::by_name(&c)
            .filter(|c| *c != Codec::Binding)
            .ok_or("\"codec\" is int, size, device, monitor, mic, gpu, aspect, view or language")?;
        if !matches!(spec.store, Store::Options) && n.codec != Codec::View {
            return Err("\"codec\" is for a setting kept in the options file (store = \"options\")".into());
        }
    }
    if let Some(first) = f.get("first") {
        if !choice {
            return Err("\"first\" is for a choice".into());
        }
        n.first = first
            .as_i64()
            .filter(|v| (-1000..=1000).contains(v))
            .ok_or("\"first\" is a whole number, -1000 to 1000")?;
    }
    if let Some(l) = f.get("shownIn") {
        if spec.shown_if.is_none() {
            return Err("\"shownIn\" goes with a \"shownIf\"".into());
        }
        let list = l.as_array().filter(|l| (1..=OPTIONS_MAX).contains(&l.len()));
        let list = list.ok_or("\"shownIn\" is a list of 1 or more whole numbers")?;
        n.shown_in = list
            .iter()
            .map(|v| v.as_i64().ok_or("\"shownIn\" is a list of whole numbers"))
            .collect::<Result<_, _>>()?;
    }
    n.verb = f.short("verb", LABEL_MAX)?;
    n.confirm = f.short("confirm", HELP_MAX)?;
    if (n.verb.is_some() || n.confirm.is_some())
        && !matches!(spec.kind, SettingType::Button | SettingType::Choice { .. })
        && !(n.verb.is_none() && matches!(spec.kind, SettingType::Toggle))
    {
        return Err("\"verb\" is for a button (or a choice with a press), \"confirm\" for those or a toggle (asked before it turns on)".into());
    }
    n.stops_at_ends = f.flag("stopsAtEnds")?;
    n.wraps = f.flag("wraps")?;
    n.commit_on_release = f.flag("commitOnRelease")?;
    if n.wraps && n.stops_at_ends {
        return Err("\"wraps\" or \"stopsAtEnds\": one, not both".into());
    }
    if let Some(l) = f.get("notPickable") {
        let SettingType::Choice { options } = &spec.kind else { return Err("\"notPickable\" is for a choice".into()) };
        let list = l.as_array().filter(|l| (1..options.len()).contains(&l.len()));
        let list = list.ok_or("\"notPickable\" is a list of some of its options' indexes")?;
        for v in list {
            let i = v.as_i64().filter(|i| usize::try_from(*i).is_ok_and(|i| i < options.len()));
            n.not_pickable.push(i.ok_or("\"notPickable\" is a list of its options' indexes")?);
        }
    }
    if let Some(l) = f.get("shownOrder") {
        let SettingType::Choice { options } = &spec.kind else { return Err("\"shownOrder\" is for a choice".into()) };
        let bad = || format!("\"shownOrder\" is each of its {} options' indexes once", options.len());
        let list = l.as_array().filter(|l| l.len() == options.len()).ok_or_else(bad)?;
        for v in list {
            let i = v.as_i64().filter(|i| usize::try_from(*i).is_ok_and(|i| i < options.len()));
            let i = i.filter(|i| !n.shown_order.contains(i)).ok_or_else(bad)?;
            n.shown_order.push(i);
        }
    }
    if f.has("choiceTop") && !matches!(spec.kind, SettingType::Choice { .. } | SettingType::Slider { .. }) {
        f.short("choiceTop", 32)?;
        return Err("\"choiceTop\" is for a choice or a slider".into());
    }
    n.choice_top = one_of("choiceTop", 32, crate::settings::decl::CHOICE_TOPS)?;
    n.switch = f.short("switch", 64)?;
    if let Some(name) = &n.switch {
        let ok = ["RX_", "HOS_", "CLAYSONG_"].iter().any(|p| name.starts_with(p))
            && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if !ok {
            return Err("\"switch\" is an environment switch's name (RX_..., HOS_... or CLAYSONG_...)".into());
        }
    }
    if let Some(l) = f.get("switchValues") {
        let SettingType::Choice { options } = &spec.kind else { return Err("\"switchValues\" is for a choice".into()) };
        let list = l.as_array().filter(|l| l.len() == options.len());
        let list = list.ok_or("\"switchValues\" is a text per option")?;
        for v in list {
            n.switch_values
                .push(v.as_str().filter(|t| t.len() <= 32).ok_or("\"switchValues\" is a text per option")?.to_owned());
        }
    }
    if let Some(v) = f.get("switchAdd") {
        if !matches!(spec.kind, SettingType::Slider { .. }) {
            return Err("\"switchAdd\" is for a slider".into());
        }
        n.switch_add = v.as_i64().filter(|v| (0..=1).contains(v)).ok_or("\"switchAdd\" is 0 or 1")?;
    }
    if let Some(v) = f.get("switchScale") {
        if !matches!(spec.kind, SettingType::Slider { .. }) {
            return Err("\"switchScale\" is for a slider".into());
        }
        n.switch_scale = Some(
            v.as_i64().filter(|v| *v != 0 && v.abs() <= 1_000_000).ok_or("\"switchScale\" is a whole number, not 0")?,
        );
    }
    if (!n.switch_values.is_empty() || n.switch_add != 0 || n.switch_scale.is_some()) && n.switch.is_none() {
        return Err("\"switchValues\" and \"switchAdd\" go with a \"switch\"".into());
    }
    n.hidden = f.flag("hidden")?;
    if n.hidden && (spec.place.is_some() || matches!(spec.kind, SettingType::Button)) {
        return Err("a hidden setting has no row: no \"place\", and no button".into());
    }
    if n.hidden && !matches!(spec.store, Store::Options | Store::Run) {
        return Err(
            "a hidden setting is kept in the options file or for the run (store = \"options\" or \"run\")".into()
        );
    }
    use crate::settings::when::{Expr, Rule};
    let rules = |field: &str| -> Result<Vec<Rule>, String> {
        f.get(field).map_or(Ok(Vec::new()), |v| Rule::list(v).map_err(|m| format!("\"{field}\": {m}")))
    };
    n.hint_when = rules("hintWhen")?;
    n.text_when = rules("textWhen")?;
    n.note_when = rules("noteWhen")?;
    if !n.note_when.is_empty() && !matches!(spec.kind, SettingType::Choice { .. }) {
        return Err("\"noteWhen\" is for a choice".into());
    }
    n.locked_when = rules("lockedWhen")?;
    let expr = |field: &str| -> Result<Option<Expr>, String> {
        match f.get(field) {
            None => Ok(None),
            Some(J::String(e)) => Expr::parse(e).map(Some).map_err(|m| format!("\"{field}\": {m}")),
            Some(_) => Err(format!("\"{field}\" is an expression, a string")),
        }
    };
    n.hide_when = expr("hideWhen")?;
    n.restart_when = expr("restartWhen")?;
    n.value_from = f.short("valueFrom", 64)?;
    n.restart_label = f.short("restartLabel", LABEL_MAX)?;
    Ok(n)
}

/// A keybind's value: `{"key": key or null, "pad": pad or null}`.
#[must_use]
pub fn keybind(key: Option<&str>, pad: Option<&str>) -> J {
    let mut m = serde_json::Map::new();
    m.insert("key".into(), key.map_or(J::Null, |k| J::String(k.to_owned())));
    m.insert("pad".into(), pad.map_or(J::Null, |p| J::String(p.to_owned())));
    J::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_scale_is_a_sliders_or_a_numbers_with_its_decimals() {
        let read = |j: J| super::read(&j, false);
        let s = read(json!({"id": "m", "type": "slider", "min": 0, "max": 100, "label": "M", "displayScale": 0.1}))
            .unwrap();
        assert_eq!(s.display_scale, Some(0.1));
        assert_eq!(
            read(json!({"id": "n", "type": "number", "label": "N", "displayScale": 10})).unwrap().display_scale,
            Some(10.0)
        );
        for bad in [json!(0), json!(-1), json!(0.00001), json!(2e6), json!("0.1")] {
            assert!(
                read(json!({"id": "m", "type": "slider", "min": 0, "max": 1, "label": "M", "displayScale": bad}))
                    .is_err(),
                "{bad}"
            );
        }
        assert!(read(json!({"id": "t", "type": "toggle", "label": "T", "displayScale": 0.1})).is_err());
        assert_eq!([0.1, 0.25, 10.0, 1.0, 0.0001].map(scale_decimals), [Some(1), Some(2), Some(0), Some(0), Some(4)]);
        assert_eq!(scale_decimals(0.00001), None);
        assert_eq!(scaled_text(40.0, 0.1).as_deref(), Some("4.0"));
        assert_eq!(scaled_text(5.0, 0.01).as_deref(), Some("0.05"));
        assert_eq!(scaled_text(3.0, 10.0).as_deref(), Some("30"));
    }
    use serde_json::json;

    fn spec(x: J) -> Result<SettingSpec, String> {
        read(&x, false)
    }

    #[test]
    fn defaults_and_their_json() {
        let s =
            spec(json!({"id": "speed", "type": "slider", "label": "Speed", "min": 0, "max": 10, "step": 0.5})).unwrap();
        assert_eq!(s.default_json(), "0");
        assert!(value_ok(&s, &json!(2.5)).is_ok());
        assert!(value_ok(&s, &json!(2.4)).is_err());
        let c = spec(json!({"id": "tint", "type": "color", "label": "Tint", "default": "#ABCDEF"})).unwrap();
        assert_eq!(c.default_json(), "\"#abcdef\"");
        let k = spec(json!({"id": "go", "type": "keybind", "label": "Go", "default": "F6"})).unwrap();
        assert_eq!(k.default_json(), "{\"key\":\"F6\",\"pad\":null}");
        let t = spec(json!({"id": "name", "type": "text", "label": "Name", "default": "a\"b"})).unwrap();
        assert_eq!(t.default_json(), "\"a\\\"b\"");
        let n = spec(json!({"id": "n", "type": "number", "label": "N", "min": 1})).unwrap();
        assert_eq!(n.default_json(), "1", "min when no default is given");
    }

    #[test]
    fn refusals_name_the_setting() {
        let e = spec(json!({"id": "n", "type": "number", "label": "N", "min": 1, "max": 2, "default": 3})).unwrap_err();
        assert!(e.starts_with("\"n\": its default is not one of its values"), "{e}");
        assert!(spec(json!({"id": "t", "type": "toggle", "label": "T", "secret": true})).is_err());
        assert!(spec(json!({"id": "t", "type": "toggle", "label": "T", "options": []})).is_err());
    }

    #[test]
    fn any_mods_setting_may_say_its_place() {
        let at = json!({"id": "t", "type": "toggle", "label": "T",
                        "place": {"tab": "gameplay", "before": "bug_report", "order": 500}});
        let p = spec(at).expect("a player's mod's, as a built-in's").place.expect("its place");
        assert_eq!((&*p.tab, &*p.heading, p.order), ("gameplay", "", 500));
        assert_eq!((p.after, p.before.as_deref()), (None, Some("bug_report")));
        for bad in [
            json!({"section": "screen"}),
            json!({"tab": "graphics", "after": "a", "before": "b"}),
            json!({"tab": "graphics", "order": 1.5}),
            json!({"tab": "graphics", "row": 1}),
        ] {
            assert!(read(&json!({"id": "t", "type": "toggle", "label": "T", "place": bad}), true).is_err());
        }
        assert!(spec(json!({"id": "s", "type": "slider", "label": "S", "min": 0, "max": 100_000})).is_err());
    }

    #[test]
    fn a_setting_kept_in_the_options_file_and_its_rows_fields() {
        let s = spec(json!({"id": "crt_filter", "type": "choice", "label": "CRT", "options": ["Off", "On"],
                            "store": "options", "presetExempt": true, "hints": ["", "Yes."]}))
        .unwrap();
        assert_eq!((s.store, s.scope, s.preset_exempt), (Store::Options, SettingScope::Global, true));
        assert_eq!(s.hints, ["", "Yes."]);
        let r = spec(json!({"id": "no-clip_flight", "type": "toggle", "label": "F", "store": "run",
                            "shownIf": "system/cheats:cheats_on"}))
        .unwrap();
        assert_eq!((r.store, r.shown_if.as_deref()), (Store::Run, Some("system/cheats:cheats_on")));
        let d = spec(json!({"id": "fov", "type": "slider", "label": "F", "min": 50, "max": 150, "default": 100,
                            "defaultText": "100% (original)"}))
        .unwrap();
        assert_eq!((d.store, d.default_text.as_deref()), (Store::Profile, Some("100% (original)")));
        for bad in [
            json!({"id": "no-clip", "type": "toggle", "label": "T"}),
            json!({"id": "t", "type": "toggle", "label": "T", "store": "disk"}),
            json!({"id": "t", "type": "toggle", "label": "T", "store": "options", "scope": "save"}),
            json!({"id": "t", "type": "toggle", "label": "T", "hints": ["a"]}),
            json!({"id": "c", "type": "choice", "label": "C", "options": ["a", "b"], "hints": ["a"]}),
            json!({"id": "t", "type": "toggle", "label": "T", "defaultText": "x"}),
            json!({"id": "t", "type": "toggle", "label": "T", "presetExempt": 1}),
            json!({"id": "t", "type": "toggle", "label": "T", "shownIf": "Not an id"}),
            json!({"id": "t", "type": "toggle", "label": "T", "legacyId": 4}),
            json!({"id": "b", "type": "button", "label": "B"}),
        ] {
            assert!(spec(bad.clone()).is_err(), "{bad}");
        }
        let b = read(&json!({"id": "b", "type": "button", "label": "B", "legacyId": 4}), true).unwrap();
        assert_eq!((b.kind, b.default, b.legacy_id), (SettingType::Button, J::Null, Some(4)));
    }

    #[test]
    fn a_renamed_setting_names_its_old_ids() {
        let one = spec(json!({"id": "speed", "type": "toggle", "label": "S", "renamedFrom": "pace"})).unwrap();
        assert_eq!(one.renamed_from, ["pace"]);
        let two =
            spec(json!({"id": "speed", "type": "toggle", "label": "S", "renamedFrom": ["pace", "step"]})).unwrap();
        assert_eq!(two.renamed_from, ["pace", "step"]);
        for bad in [json!("speed"), json!(["pace", "pace"]), json!("Not an id"), json!(4), json!([1])] {
            let d = json!({"id": "speed", "type": "toggle", "label": "S", "renamedFrom": bad});
            assert!(spec(d.clone()).is_err(), "{d}");
        }
    }

    #[test]
    fn a_keybinds_pad_beside_its_key_is_its_default_chord() {
        // (settings.md: a default may be just a key's name, with "pad" beside it, a controller chord for its action)
        let k =
            spec(json!({ "id": "turbo", "type": "keybind", "label": "T", "default": "T", "pad": "zl+zr" })).unwrap();
        assert_eq!(k.default_json(), "{\"key\":\"T\",\"pad\":\"zl+zr\"}");
        let k = spec(json!({ "id": "m", "type": "keybind", "label": "M", "default": { "key": "F7", "pad": "L+R" } }));
        assert_eq!(k.unwrap().default_json(), "{\"key\":\"F7\",\"pad\":\"L+R\"}");
        let e =
            spec(json!({ "id": "t", "type": "keybind", "label": "T", "default": "T", "pad": "zl+home" })).unwrap_err();
        assert!(e.contains("a chord joined with +"), "{e}");
    }

    #[test]
    fn key_and_pad_names() {
        for k in ["A", "7", "F1", "F24", "Num5", "Space", "\\"] {
            assert!(key_ok(k), "{k}");
        }
        for k in ["F0", "F25", "a", "Num", "Esc"] {
            assert!(!key_ok(k), "{k}");
        }
        assert!(pad_ok("ZR") && !pad_ok("Home"));
        assert!(pad_ok("zl+zr") && pad_ok("minus+RS") && pad_ok("L+R") && !pad_ok("l+") && !pad_ok("q"));
        assert_eq!(pad_chord("l+R"), Some(1 << 4 | 1 << 5));
        assert_eq!(pad_chord("Up"), pad_chord("dpadUp"));
    }

    #[test]
    fn a_binding_is_the_controls_toggle_kept_in_its_toggle_line() {
        let b = read(
            &json!({"id": "bind_a", "type": "binding", "label": "A", "pad": true, "toggle": true, "store": "options"}),
            true,
        )
        .unwrap();
        assert_eq!(b.kind, SettingType::Binding { pad: true, toggle: true });
        assert_eq!((b.default.clone(), b.native.codec), (J::Bool(false), Codec::Binding));
        assert_eq!(b.native.codec.binding_line(&b.id).as_deref(), Some("toggle_a"));
        assert!(value_ok(&b, &J::Bool(true)).is_ok() && value_ok(&b, &J::from(1)).is_err());
        let keys = json!({"id": "bind_walk", "type": "binding", "label": "Walk", "store": "options", "default": true});
        assert!(read(&keys, true).unwrap_err().contains("no Toggle column"), "a control with no Toggle is off");
        let mine = json!({"id": "bind_x", "type": "binding", "label": "X", "store": "options"});
        assert!(read(&mine, false).unwrap_err().contains("built-in"), "a player's mod has none");
        let loose = json!({"id": "bind_x", "type": "binding", "label": "X"});
        assert!(read(&loose, true).unwrap_err().contains("options file"));
        let coded = json!({"id": "bind_x", "type": "binding", "label": "X", "store": "options", "codec": "int"});
        assert!(read(&coded, true).unwrap_err().contains("codec"));
        assert!(read(&json!({"id": "t", "type": "toggle", "label": "T", "toggle": true}), true).is_err());
    }

    #[test]
    fn an_absent_keybind_part_is_null() {
        // (a mod.toml cannot write null: leaving "pad" or "key" out says the same)
        let with = |d: J| spec(json!({"id": "m", "type": "keybind", "label": "M", "default": d})).unwrap().default;
        assert_eq!(with(json!({"key": "F7"})), with(json!({"key": "F7", "pad": null})));
        assert_eq!(with(json!({"pad": "L"})), with(json!({"key": null, "pad": "L"})));
        assert_eq!(with(json!({})), with(json!({"key": null, "pad": null})));
    }
}
