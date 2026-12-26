//! The game's settings as the Insert menu shows them (`game.h`'s `GameSettingRow` and `game_setting*`): every setting
//! of the native system mods, as the settings service publishes them (`api::settings::MenuHandle`), laid out by their
//! sections; the renderer draws them in place by key and sets them as the player does. The rows' data is the
//! settings' own: their keys are the options file's lines (`tests/test_menu_ini_keys.py`'s FROZEN), never changed
//! here. (They are not #2411's `GameMenuRow`s, `game/menu/rows.c`'s static data: a setting is its mod's, declared by
//! it and gone with it, so the two kinds of row have names of their own.)
//!
//! The C list is made again from the service's snapshot when that changes (a value, a row shown or hidden); the list
//! before it is kept alongside, so a pointer the renderer holds stays valid until the list has been made again twice. Any thread: the snapshot is an `Arc` swapped whole, and a set is queued for the next
//! acquire phase.

use core::ffi::{c_char, c_int};
use std::ffi::CString;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use api::settings::{MenuHandle, MenuRow, SettingKind, SettingValue};

use crate::options::{c_str, put_text};

/// A row's kind (`GameSettingRow.kind`): on or off.
pub const GAME_SETTING_TOGGLE: i32 = 0;
/// A whole number in a range.
pub const GAME_SETTING_SLIDER: i32 = 1;
/// One of a list.
pub const GAME_SETTING_CHOICE: i32 = 2;
/// An action.
pub const GAME_SETTING_BUTTON: i32 = 3;
/// Text (a colour too, `#rrggbb`).
pub const GAME_SETTING_TEXT: i32 = 4;
/// A key and controller buttons.
pub const GAME_SETTING_KEYBIND: i32 = 5;
/// A heading.
pub const GAME_SETTING_HEADING: i32 = 6;

/// `GameSettingRow` of `game.h`.
#[repr(C)]
#[derive(Debug)]
pub struct GameSettingRow {
    key: *const c_char,
    label: *const c_char,
    help: *const c_char,
    tab: *const c_char,
    heading: *const c_char,
    after: *const c_char,
    before: *const c_char,
    order: c_int,
    kind: c_int,
    lo: c_int,
    hi: c_int,
    step: c_int,
    choices: *const *const c_char,
    nchoices: c_int,
    restart: c_int,
    preset_exempt: c_int,
    shown: c_int,
    mod_id: *const c_char,
    default_value: c_int,
    /// (version 70) a slider's unit: null when a value has a text of its own (the default's).
    unit: *const c_char,
}

/// One list made for the C, and the memory its pointers point into.
struct Built {
    from: Arc<Vec<MenuRow>>,
    rows: Vec<GameSettingRow>,
    _texts: Vec<CString>,
    _choices: Vec<Vec<*const c_char>>,
}

// SAFETY: a built list is never written after it is made; its pointers point into its own Vecs, which live as long as it.
unsafe impl Send for Built {}
// SAFETY: as Send: read-only once made.
unsafe impl Sync for Built {}

struct Lists {
    current: Arc<Built>,
    /// The renderer's capabilities' generation `current` was made with: its rows' listed choices (`choicesFrom`).
    caps: u64,
    /// The list before `current`, only held: a pointer the renderer took from it stays valid one list more.
    _before: Option<Arc<Built>>,
}

static HANDLE: OnceLock<MenuHandle> = OnceLock::new();
static LISTS: Mutex<Option<Lists>> = Mutex::new(None);
/// The control bridge's list: every setting, the area mods' too (#2434: the bridge sets them through the settings
/// service, not the renderer's rows).
static CONTROL_LISTS: Mutex<Option<Lists>> = Mutex::new(None);

/// The settings service's menu handle, given once at start (`game_init`).
pub fn set_handle(h: MenuHandle) {
    let _ = HANDLE.set(h);
}

fn snapshot() -> Arc<Vec<MenuRow>> {
    let rows = HANDLE.get().map_or_else(|| Arc::new(Vec::new()), MenuHandle::rows);
    // (before the mod runtime's first publish: the renderer builds its menu once, at its first use, which may come
    // before the first acquire phase; the native mods' rows are known from their manifests)
    if rows.is_empty() { startup_rows() } else { rows }
}

/// The native system mods' rows as their manifests declare them, each with the options file's value (else its
/// default), each where its declaration places it: what the menu shows until the settings service publishes.
fn startup_rows() -> Arc<Vec<MenuRow>> {
    static ROWS: OnceLock<Arc<Vec<MenuRow>>> = OnceLock::new();
    Arc::clone(ROWS.get_or_init(|| {
        // (the run's values over the file's: the renderer reads its start's rows here before the first publish,
        // game_setting_get)
        let options: std::sync::Arc<dyn api::settings::OptionsFile> = crate::options::early_doc();
        let mut rows: Vec<MenuRow> = Vec::new();
        for man in crate::registry::NATIVE_MODS.iter().map(api::mods::NativeMod::manifest) {
            for d in man.settings.iter() {
                let stored = if d.store == api::settings::Store::Options {
                    api::settings::OptionsFile::line(&*options, &d.key).and_then(|t| line_of(&d.kind, &t))
                } else {
                    None
                };
                rows.push(MenuRow {
                    mod_id: man.id.to_string(),
                    key: d.key.to_string(),
                    label: d.label.to_string(),
                    help: d.help.to_string(),
                    kind: d.kind.clone(),
                    section: d.section.clone(),
                    restart: d.restart,
                    preset_exempt: d.preset_exempt,
                    value: stored.unwrap_or_else(|| d.default.clone()),
                    text: String::new(),
                    format: d.format.clone(),
                    default: d.default.clone(),
                    shown: true,
                    locked: String::new(),
                    native: d.native.clone(),
                });
            }
        }
        // (a row shown only while another is on: by that row's value now)
        let on: Vec<(String, bool)> =
            rows.iter().map(|r| (format!("{}:{}", r.mod_id, r.key), int_of(&r.value) != 0)).collect();
        let decls = crate::registry::NATIVE_MODS.iter().flat_map(|m| m.manifest().settings.iter());
        for (r, d) in rows.iter_mut().zip(decls) {
            if let Some(other) = d.shown_if.as_deref() {
                let full = if other.contains(':') { other.to_owned() } else { format!("{}:{other}", r.mod_id) };
                r.shown = on.iter().find(|(k, _)| *k == full).is_none_or(|(_, v)| *v);
            }
        }
        Arc::new(rows)
    }))
}

/// An options file line's text as a value of `kind` (a toggle's `1`/`0`, a choice's or a slider's number).
fn line_of(kind: &SettingKind, text: &str) -> Option<SettingValue> {
    let t = text.trim();
    match kind {
        SettingKind::Toggle => match t {
            "1" | "true" | "on" => Some(SettingValue::Bool(true)),
            "0" | "false" | "off" => Some(SettingValue::Bool(false)),
            _ => None,
        },
        _ => t.parse::<i64>().ok().map(SettingValue::Int),
    }
}

/// A row's kind as the C names it, and its range (`lo`, `hi`, `step`).
fn kind_of(k: &SettingKind) -> (i32, i32, i32, i32) {
    let int = |v: i64| i32::try_from(v).unwrap_or(if v < 0 { i32::MIN } else { i32::MAX });
    #[allow(clippy::cast_possible_truncation)]
    let round = |v: f64| int(v.round() as i64);
    match k {
        SettingKind::Toggle | SettingKind::Binding { .. } => (GAME_SETTING_TOGGLE, 0, 1, 1),
        SettingKind::Choice { choices, .. } => (GAME_SETTING_CHOICE, 0, int(choices.len() as i64 - 1).max(0), 1),
        SettingKind::Slider { lo, hi, step } => (GAME_SETTING_SLIDER, int(*lo), int(*hi), int(*step).max(1)),
        SettingKind::Number { lo, hi, step } => (GAME_SETTING_SLIDER, round(*lo), round(*hi), round(*step).max(1)),
        SettingKind::Text { .. } | SettingKind::Color => (GAME_SETTING_TEXT, 0, 0, 0),
        SettingKind::Keybind => (GAME_SETTING_KEYBIND, 0, 0, 0),
        SettingKind::Button => (GAME_SETTING_BUTTON, 0, 0, 0),
    }
}

fn build(from: Arc<Vec<MenuRow>>, every: bool) -> Arc<Built> {
    let mut texts: Vec<CString> = Vec::new();
    let mut choices: Vec<Vec<*const c_char>> = Vec::new();
    // (a CString's buffer does not move when the Vec holding it grows: the pointer taken here stays valid)
    let mut text = |s: &str| -> *const c_char {
        let c = CString::new(s.replace('\0', "")).unwrap_or_default();
        let p = c.as_ptr();
        texts.push(c);
        p
    };
    let mut rows = Vec::with_capacity(from.len());
    // (without `every`, the area mods' settings are left out: the renderer asks this list only for other mods'
    // settings by key, menu_game_setting)
    for r in from.iter().filter(|r| every || !api::settings::AREA_MODS.contains(&r.mod_id.as_str())) {
        let (k, lo, mut hi, step) = kind_of(&r.kind);
        let (choice_ptrs, n) = match &r.kind {
            SettingKind::Choice { choices: c, .. } => {
                // (its own choices, then its list's from the renderer's capabilities (`choicesFrom`: the Output
                // resolution's sizes), as the menu shows them: the bridge names and sets them by these)
                let listed = r.native.choices_from.as_deref().map(api::services::settings_host::list_choice_texts);
                let mut v: Vec<*const c_char> = c.iter().map(|s| text(s)).collect();
                v.extend(listed.iter().flatten().map(|s| text(s)));
                hi = c_int::try_from(v.len()).unwrap_or(c_int::MAX).saturating_sub(1).max(0);
                let n = c_int::try_from(v.len()).unwrap_or(0);
                (v, n)
            }
            _ => (Vec::new(), 0),
        };
        let after = r.section.after.as_deref().map_or(core::ptr::null(), &mut text);
        let before = r.section.before.as_deref().map_or(core::ptr::null(), &mut text);
        rows.push(GameSettingRow {
            key: text(&r.key),
            label: text(&r.label),
            help: text(&r.help),
            tab: text(&r.section.tab),
            heading: text(&r.section.heading),
            after,
            before,
            order: r.section.order,
            kind: k,
            lo,
            hi,
            step,
            // (the Vec's buffer is moved into `choices` below, not reallocated: the pointer stays valid)
            choices: if choice_ptrs.is_empty() { core::ptr::null() } else { choice_ptrs.as_ptr() },
            nchoices: n,
            restart: c_int::from(r.restart),
            preset_exempt: c_int::from(r.preset_exempt),
            shown: c_int::from(r.shown),
            mod_id: text(&r.mod_id),
            default_value: int_of(&r.default),
            unit: match &r.kind {
                SettingKind::Slider { .. } if r.format.default_text.is_none() => text(&r.format.unit),
                _ => core::ptr::null(),
            },
        });
        choices.push(choice_ptrs);
    }
    Arc::new(Built { from, rows, _texts: texts, _choices: choices })
}

/// The list for the service's snapshot now, made again when the snapshot changed.
fn current() -> Arc<Built> {
    current_of(&LISTS, false)
}

/// A list ([`LISTS`], or every setting's: [`CONTROL_LISTS`]) for the snapshot now.
fn current_of(lists: &Mutex<Option<Lists>>, every: bool) -> Arc<Built> {
    let snap = snapshot();
    let caps = caps_generation();
    let mut g = lists.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(l) = g.as_ref()
        && Arc::ptr_eq(&l.current.from, &snap)
        && l.caps == caps
    {
        return Arc::clone(&l.current);
    }
    let new = build(snap, every);
    let before = g.take().map(|l| l.current);
    *g = Some(Lists { current: Arc::clone(&new), caps, _before: before });
    new
}

/// The renderer's capabilities' generation (0 none yet), read at most every 100 ms: the lists are asked for a row at a
/// time, and each read of the capabilities is a copy of their whole table.
fn caps_generation() -> u64 {
    static KEPT: Mutex<Option<(std::time::Instant, u64)>> = Mutex::new(None);
    let mut k = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let now = std::time::Instant::now();
    if let Some((at, g)) = *k
        && now.duration_since(at) < std::time::Duration::from_millis(100)
    {
        return g;
    }
    let g = host_sys::settings_connection::capabilities().map_or(0, |c| c.generation.wrapping_add(1));
    *k = Some((now, g));
    g
}

fn row_of<'a>(snap: &'a [MenuRow], key: &str) -> Option<&'a MenuRow> {
    snap.iter().find(|r| r.key == key)
}

/// A value as the C's int reads it: a toggle 0 or 1, a choice's index, a slider's value; 0 for the rest.
#[must_use]
pub fn int_of(v: &SettingValue) -> i32 {
    match v {
        SettingValue::Bool(b) => i32::from(*b),
        SettingValue::Int(i) => i32::try_from(*i).unwrap_or(0),
        #[allow(clippy::cast_possible_truncation)]
        SettingValue::Number(n) => n.round() as i32,
        _ => 0,
    }
}

/// The C's int for a row of this kind, as the value the settings take; `None` for a kind an int cannot set.
#[must_use]
pub fn value_of(k: &SettingKind, v: i32) -> Option<SettingValue> {
    match k {
        SettingKind::Toggle | SettingKind::Binding { .. } => Some(SettingValue::Bool(v != 0)),
        SettingKind::Choice { .. } | SettingKind::Slider { .. } => Some(SettingValue::Int(i64::from(v))),
        SettingKind::Number { .. } => Some(SettingValue::Number(f64::from(v))),
        SettingKind::Button => Some(SettingValue::None),
        SettingKind::Text { .. } | SettingKind::Color | SettingKind::Keybind => None,
    }
}

/// Sets the game's setting `key` from the C's int (the menu, an input movie): `false` for no such row, or a kind an
/// int cannot set. Made at the next acquire phase.
pub fn set(key: &str, v: i32) -> bool {
    // (Set up for a weak laptop: the game's own press, a preset of its rules, engine_rules weak_laptop_lines)
    if key == "weak_laptop"
        && let Some(doc) = crate::settings_now::opened()
    {
        doc.weak_laptop();
        return true;
    }
    let Some(h) = HANDLE.get() else { return false };
    let snap = h.rows();
    let Some(r) = row_of(&snap, key) else { return false };
    let Some(value) = value_of(&r.kind, v) else { return false };
    h.set(&r.mod_id, key, value);
    true
}

/// The game's setting `key` as the C's int ([`int_of`]), `None` for no such row. Any thread.
#[must_use]
pub fn get(key: &str) -> Option<i32> {
    row_of(&snapshot(), key).map(|r| int_of(&r.value))
}

/// How many rows.
#[unsafe(no_mangle)]
pub extern "C" fn game_setting_count() -> c_int {
    c_int::try_from(current().rows.len()).unwrap_or(c_int::MAX)
}

/// How many settings the control bridge lists: every one with a place, the area mods' too.
#[unsafe(no_mangle)]
pub extern "C" fn game_control_setting_count() -> c_int {
    c_int::try_from(current_of(&CONTROL_LISTS, true).rows.len()).unwrap_or(c_int::MAX)
}

/// The control bridge's setting `i`, NULL past the last; valid until the generation has changed twice.
#[unsafe(no_mangle)]
pub extern "C" fn game_control_setting_row(i: c_int) -> *const GameSettingRow {
    let built = current_of(&CONTROL_LISTS, true);
    // (held by CONTROL_LISTS until two generations later, as game_setting_row's)
    usize::try_from(i).ok().and_then(|i| built.rows.get(i)).map_or(core::ptr::null(), core::ptr::from_ref)
}

/// Row `i`, NULL past the last; valid until the generation has changed twice.
#[unsafe(no_mangle)]
pub extern "C" fn game_setting_row(i: c_int) -> *const GameSettingRow {
    let built = current();
    // (the list is held by LISTS until two generations later: the pointer outlives this Arc)
    usize::try_from(i).ok().and_then(|i| built.rows.get(i)).map_or(core::ptr::null(), core::ptr::from_ref)
}

/// A row's value now as an int (a toggle 0 or 1, a choice's index, a slider's value); 0 for no such row.
///
/// # Safety
///
/// `key` null or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_setting_get(key: *const c_char) -> c_int {
    // SAFETY: the caller's contract.
    let Some(key) = (unsafe { c_str(key) }) else { return 0 };
    row_of(&snapshot(), key).map_or(0, |r| int_of(&r.value))
}

/// Sets a row as the player does (the menu's thread); made at the next acquire phase.
///
/// # Safety
///
/// `key` null or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_setting_set(key: *const c_char, value: c_int) {
    // SAFETY: the caller's contract.
    if let Some(key) = unsafe { c_str(key) } {
        set(key, value);
    }
}

/// The text a row shows for `value`: a toggle's On or Off, a choice's label, a number in its format (its unit, or the
/// default's own text); for a text, a colour or a keybind, its value now.
fn text_of(r: &MenuRow, value: i32) -> String {
    match &r.kind {
        SettingKind::Toggle => if value != 0 { "On" } else { "Off" }.to_owned(),
        SettingKind::Choice { choices, .. } => {
            let Ok(i) = usize::try_from(value) else { return String::new() };
            if let Some(c) = choices.get(i) {
                return (*c).to_owned();
            }
            // (past its own: its list's, as its bridge row lists them, build)
            r.native.choices_from.as_deref().map_or_else(String::new, |l| {
                api::services::settings_host::list_choice_texts(l).get(i - choices.len()).cloned().unwrap_or_default()
            })
        }
        SettingKind::Slider { .. } | SettingKind::Number { .. } => {
            r.format.value_text(f64::from(value), value == int_of(&r.default))
        }
        _ => r.text.clone(),
    }
}

/// A row's text for `value`, into `out` of `cap` bytes (`""` for no such row).
///
/// # Safety
///
/// `key` null or NUL-terminated; `out` writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_setting_text(key: *const c_char, value: c_int, out: *mut c_char, cap: usize) {
    // SAFETY: the caller's contract.
    let text =
        unsafe { c_str(key) }.and_then(|k| row_of(&snapshot(), k).map(|r| text_of(r, value))).unwrap_or_default();
    // SAFETY: the caller's contract.
    unsafe { put_text(&text, out, cap) };
}

/// The settings not at their defaults, as a bug report says them (#2434: the game's, every mod's): a line each,
/// `<label>: <value> (default: <value>)`.
#[must_use]
pub fn changed_text(rows: &[MenuRow]) -> String {
    use api::settings::Codec;
    let mut out = String::new();
    for r in rows {
        let numeric = matches!(
            r.kind,
            SettingKind::Toggle | SettingKind::Choice { .. } | SettingKind::Slider { .. } | SettingKind::Number { .. }
        );
        if !numeric || r.value == r.default {
            continue;
        }
        // (a device chosen by its name, not the name: a device's name can be a person's)
        let now = if matches!(r.native.codec, Codec::Device | Codec::Monitor | Codec::Mic | Codec::Gpu) {
            "a device of this PC by its name".to_owned()
        } else {
            text_of(r, int_of(&r.value))
        };
        out += &format!("{}: {now} (default: {})\n", r.label, text_of(r, int_of(&r.default)));
    }
    out
}

/// The settings not at their defaults ([`changed_text`]), into `out` of `cap` bytes, NUL-ended: the bug report's
/// "Changes from the defaults".
///
/// # Safety
///
/// `out` writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_settings_changed(out: *mut c_char, cap: usize) {
    let text = changed_text(&snapshot());
    // SAFETY: the caller's contract.
    unsafe { put_text(&text, out, cap) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::settings::Section;

    fn row(key: &str, kind: SettingKind, value: SettingValue) -> MenuRow {
        MenuRow {
            mod_id: "system/test".into(),
            key: key.into(),
            label: key.into(),
            help: String::new(),
            kind,
            section: Section { tab: "gameplay".into(), heading: "".into(), order: 0, after: None, before: None },
            restart: false,
            preset_exempt: false,
            value,
            text: "50%".into(),
            format: api::settings::Format::PERCENT,
            default: SettingValue::Int(45),
            shown: true,
            locked: String::new(),
            native: api::settings::NativeUse::default(),
        }
    }

    #[test]
    fn values_go_to_ints_and_back_by_kind() {
        assert_eq!(value_of(&SettingKind::Toggle, 3), Some(SettingValue::Bool(true)));
        assert_eq!(value_of(&SettingKind::Slider { lo: 0, hi: 10, step: 1 }, 4), Some(SettingValue::Int(4)));
        assert_eq!(value_of(&SettingKind::Keybind, 1), None);
        assert_eq!(int_of(&SettingValue::Bool(true)), 1);
        assert_eq!(int_of(&SettingValue::Number(2.6)), 3);
    }

    #[test]
    fn a_row_shows_its_value_as_text() {
        let choices: &'static [&'static str] = &["Off", "Low", "High"];
        let c = row(
            "shadows",
            SettingKind::Choice { choices: choices.into(), hints: (&[] as &[&str]).into() },
            SettingValue::Int(1),
        );
        assert_eq!(text_of(&c, 2), "High");
        assert_eq!(text_of(&c, 9), "");
        let s = row("walk_speed", SettingKind::Slider { lo: 0, hi: 100, step: 5 }, SettingValue::Int(50));
        assert_eq!(text_of(&s, 50), "50%", "the value now, its unit in it");
        assert_eq!(text_of(&s, 40), "40%", "any value, its unit in it (the row's text while it moves)");
        let fov = MenuRow {
            format: api::settings::Format::percent_with_default("100% (original)"),
            default: SettingValue::Int(100),
            ..row("field_of_view", SettingKind::Slider { lo: 50, hi: 150, step: 5 }, SettingValue::Int(120))
        };
        assert_eq!(text_of(&fov, 100), "100% (original)", "the default's own text");
        assert_eq!(text_of(&fov, 120), "120%");
        let scaled = MenuRow {
            format: api::settings::Format { unit: "x".into(), default_text: None, scale: Some(0.1) },
            ..row("turf_mult", SettingKind::Slider { lo: 0, hi: 100, step: 1 }, SettingValue::Int(10))
        };
        assert_eq!(text_of(&scaled, 45), "4.5x", "times its displayScale, with its decimals");
    }

    /// The bug report's "Changes from the defaults" (tests/test_bug_report_defaults.py's cases, the renderer's
    /// formatter gone with its rows): a setting at its default is not listed, a changed one is, by its label, its
    /// value's text and its default's; a device chosen by its name is said as one, never by the name; a toggle and a
    /// key binding at their defaults stay out.
    #[test]
    fn the_bug_report_lists_the_changed_settings_and_no_device_names() {
        let choices: &'static [&'static str] = &["Off", "Low", "High"];
        let choice = |key: &str, v: i64, d: i64| MenuRow {
            default: SettingValue::Int(d),
            ..row(
                key,
                SettingKind::Choice { choices: choices.into(), hints: (&[] as &[&str]).into() },
                SettingValue::Int(v),
            )
        };
        let mic = MenuRow {
            native: api::settings::NativeUse { codec: api::settings::Codec::Mic, ..Default::default() },
            ..choice("microphone", 2, 1)
        };
        let on = MenuRow {
            default: SettingValue::Bool(true),
            ..row("sprint", SettingKind::Toggle, SettingValue::Bool(true))
        };
        let fov = MenuRow {
            label: "Field of view".into(),
            format: api::settings::Format::percent_with_default("100% (original)"),
            default: SettingValue::Int(100),
            ..row("field_of_view", SettingKind::Slider { lo: 50, hi: 150, step: 5 }, SettingValue::Int(110))
        };
        let text = changed_text(&[choice("shadows", 2, 1), choice("unchanged", 1, 1), mic, on, fov]);
        assert_eq!(
            text,
            "shadows: High (default: Low)\nmicrophone: a device of this PC by its name (default: Low)\n\
             Field of view: 110% (default: 100% (original))\n"
        );
    }

    /// A row whose choices go on with a list of the renderer's (`choicesFrom`: Output resolution's sizes) has them on the
    /// control bridge's row, by their text, and its range reaches them: the bridge set "1280x720" by its text (l8 run 5
    /// and 6: only "Game's (2048x1152)", 0 to 0).
    #[test]
    fn a_rows_listed_choices_are_on_its_bridge_row() {
        let _one = crate::settings_now::FAKE_CONNECTION.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        use host_sys::settings_connection::{LsCapabilities, LsSize, fake_set};
        let mut caps = LsCapabilities::default();
        for (i, (w, h)) in [(1280u16, 720u16), (1920, 1080)].into_iter().enumerate() {
            caps.sizes[i] = LsSize { w, h, ..LsSize::default() };
        }
        caps.n_sizes = 2;
        fake_set(Some(caps.clone()), None);
        let own: &'static [&'static str] = &["Game's (2048x1152)"];
        let mut r = row(
            "output_res",
            SettingKind::Choice { choices: own.into(), hints: (&[] as &[&str]).into() },
            SettingValue::Int(0),
        );
        r.native.choices_from = Some("outputSizes".into());
        let b = build(Arc::new(vec![r]), false);
        fake_set(None, None);
        assert_eq!(b.rows[0].nchoices, 3);
        assert_eq!((b.rows[0].lo, b.rows[0].hi), (0, 2), "the range reaches the listed sizes");
        let text = |i: usize| {
            // SAFETY: test: the built list owns what its pointers point at.
            unsafe { core::ffi::CStr::from_ptr(*b.rows[0].choices.add(i)) }.to_str().unwrap().to_owned()
        };
        assert_eq!((text(0), text(1), text(2)), ("Game's (2048x1152)".into(), "1280x720".into(), "1920x1080".into()));
        // (and its value's text, the bridge's row's text: a listed size by its own)
        fake_set(Some(caps), None);
        let said = text_of(&b.from[0], 2);
        fake_set(None, None);
        assert_eq!(said, "1920x1080");
    }

    #[test]
    fn the_list_points_into_itself() {
        let choices: &'static [&'static str] = &["A", "B"];
        let rows = Arc::new(vec![
            row("sprint", SettingKind::Toggle, SettingValue::Bool(true)),
            row(
                "pick",
                SettingKind::Choice { choices: choices.into(), hints: (&[] as &[&str]).into() },
                SettingValue::Int(0),
            ),
        ]);
        let b = build(rows, false);
        assert_eq!(b.rows.len(), 2);
        assert_eq!(b.rows[1].nchoices, 2);
        // SAFETY: test: the built list owns what its pointers point at.
        let second = unsafe { core::ffi::CStr::from_ptr(*b.rows[1].choices.add(1)) };
        assert_eq!(second.to_str().unwrap(), "B");
        // SAFETY: as above.
        assert_eq!(unsafe { core::ffi::CStr::from_ptr(b.rows[0].key) }.to_str().unwrap(), "sprint");
    }
}
