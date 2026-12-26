//! `claysong/settings-host`: the game's settings for the system mod that draws the Insert menu (`system/menu`,
//! TypeScript), which lays them out itself (its tabs, pages and headings its own, each row by its place): the
//! declarations, each row's state and its values' texts, the player's changes made by key, and the renderer's status
//! (its questions, the microphone test's levels). Data only: the mod draws everything. Its permission,
//! `settings.host`, is a system mod's alone (`docs/dev/reference/settings-declarations.md`).
//!
//! #2434: every declaration, row state, text and change is the settings service's (every setting with a place:
//! Claysong's own area mods' and any mod's). What only this PC knows comes from the renderer's capabilities
//! (`host_sys::settings_connection`): the lists a choice goes on with (`choicesFrom`), a row a capability hides (`needs`), the
//! settings locked here and why, an upscaler's reason. The renderer's buttons are pressed through its typed action; the
//! Play recording page is the host's recordings (`super::recordings`), the Controls grid the host's bindings.
//!
//! Every text the mod reads is in the menu's language, looked up in the mod's own strings (its i18n, `text_for`). A
//! change settles its Promise at once; the engine hands it to the mod at the next acquire phase. The engine pushes:
//! `changed` (the generation, the menu's state, the status, worded) when one of them moved on for that mod, and
//! `rowsChanged` with the rows it watches (read with `rows`) whose state really changed, each built again only when its
//! setting or something it reads moved on (`settings_push`): the mod never polls.

use std::collections::BTreeMap;
use std::sync::Arc;

use game_sites::MainThread;
use host_sys::bindings as hb;
use host_sys::bindings::slot as bind;
use host_sys::settings_connection as connection;

use super::menu_flow::{Effect, Target};
use serde_json::{Value as J, json};

use crate::settings::{AREA_MODS, MenuRow, SettingKind, SettingValue};
use host_sys::settings_connection::LsCapabilities;

use crate::bindings::{Permission, SettingsHostApi, SettingsHostChanged, SettingsHostRowsChanged};
use crate::call::{CallCx, ModId, Promise};
use crate::error::{ApiError, ApiResult};
use crate::script::ScriptHost;
use crate::value::{Json, ToValue, Value};

use super::Services;

/// The renderer's option that says the Insert menu is open (`MkwVkRenderer.option` 1).
pub const MENU_OPEN: i32 = 1;
/// Keys or values one call takes, at most.
pub const KEYS_MAX: usize = 4096;
/// A text row's text, at most.
pub const TEXT_MAX: usize = 4096;

/// What the service remembers between frames: what each mod watches and was told, the Play recording page's state and
/// the menu's questions.
#[derive(Debug, Default)]
pub(crate) struct SettingsHostService {
    /// The rows each mod watches and their states as last sent (`rowsChanged`).
    push: super::settings_push::Push,
    /// The generation, the menu's state and the status (raw) as each mod was last told (`changed`).
    told: BTreeMap<ModId, J>,
    /// The menu's binds made (`bind`): a fact the bindings' rows read.
    binds: u8,
    /// The steps made: [`super::settings_push::Fact::Live`]'s value.
    steps: u64,
    /// The page last told to the renderer ([`tell_page`]).
    page_told: Option<String>,
    /// The Play recording page's (the host's input recordings).
    recordings: super::recordings::Recordings,
    /// The menu's questions, the game's own: the Output resolution's preview and the restart asked at the close.
    flow: super::menu_flow::MenuFlow,
    /// The restart settings changed since the start as last worked out (`restart_pending`), with what they were worked
    /// out from: the settings' revision and the rows' list. Worked out again only when either moved on.
    changed_memo: Option<((u64, SameRows), Vec<String>)>,
    /// `restart_pending`'s answer kept for its frame, the settings' revision and the menu's questions: a step asks it
    /// three or four times.
    pending_kept: Option<(PendingKey, Vec<String>)>,
    /// `prompt_face`'s answer kept for its frame.
    face_kept: Option<(u64, i32)>,
}

/// What `restart_pending`'s kept answer was worked out at: the frame, the settings' revision, the menu's questions.
type PendingKey = (u64, Option<u64>, super::menu_flow::MenuFlow);

/// The rows' list as one value: equal to another only when it is the same list (its `Arc` held, so the address is
/// never another list's after this one is freed).
#[derive(Debug, Clone)]
struct SameRows(Arc<Vec<MenuRow>>);

impl PartialEq for SameRows {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The settings service's rows the menu shows: each with a place in the Insert menu (a mod's page of the Mods tab is
/// the Mods tab's).
fn placed(r: &MenuRow) -> bool {
    r.section.tab != "mods"
}

/// The settings service's rows looked up by key: each key's first placed row, the keys of a text row, and the placed
/// rows that take a restart, in order. Made once for each list of rows (the list is swapped whole when a row changes),
/// so a read of a page's rows looks each one up instead of scanning every mod's rows for each key.
struct RowIndex {
    rows: Arc<Vec<MenuRow>>,
    placed: std::collections::HashMap<String, usize>,
    text: std::collections::HashSet<String>,
    restart: Vec<String>,
    /// The placed rows with a `restartWhen`, by their place in `rows`.
    restart_when: Vec<usize>,
}

impl RowIndex {
    fn of(rows: &Arc<Vec<MenuRow>>) -> std::rc::Rc<Self> {
        thread_local! {
            static KEPT: std::cell::RefCell<Option<std::rc::Rc<RowIndex>>> = const { std::cell::RefCell::new(None) };
        }
        KEPT.with(|kept| {
            if let Some(i) = kept.borrow().as_ref().filter(|i| Arc::ptr_eq(&i.rows, rows)) {
                return std::rc::Rc::clone(i);
            }
            let mut placed_at = std::collections::HashMap::new();
            for (i, r) in rows.iter().enumerate().filter(|(_, r)| placed(r)) {
                placed_at.entry(r.key.clone()).or_insert(i);
            }
            let i = std::rc::Rc::new(Self {
                rows: Arc::clone(rows),
                placed: placed_at,
                text: rows
                    .iter()
                    .filter(|r| matches!(kind_name_of(&r.kind), "text" | "keybind"))
                    .map(|r| r.key.clone())
                    .collect(),
                restart: rows.iter().filter(|r| r.restart && placed(r)).map(|r| r.key.clone()).collect(),
                restart_when: (0..rows.len())
                    .filter(|&i| placed(&rows[i]) && rows[i].native.restart_when.is_some())
                    .collect(),
            });
            *kept.borrow_mut() = Some(std::rc::Rc::clone(&i));
            i
        })
    }

    /// `key`'s placed row.
    fn placed(&self, key: &str) -> Option<&MenuRow> {
        self.placed.get(key).and_then(|&i| self.rows.get(i))
    }
}

/// The declarations' generation: the settings service's declarations' (a mod that started or stopped), moved on by the
/// renderer's capabilities' (a list that grew, a card chosen) and by the menu's language (the menu's texts made again
/// in it), so the mod reads them again when any changes.
fn generation_of(rows: &[MenuRow]) -> u64 {
    use std::hash::{Hash, Hasher};
    // (the rows' list is swapped whole when one changes: its hash kept by its address and length, worked out again only
    // for a new one, not each frame)
    static KEPT: std::sync::Mutex<(usize, usize, u64)> = std::sync::Mutex::new((0, 0, 0));
    let at = (rows.as_ptr() as usize, rows.len());
    let mut kept = KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if (kept.0, kept.1) != at || kept.2 == 0 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        // (each field a declaration gives the menu: a mod declared again with other choices, range, unit, scale,
        // default, place or help moves it on, so the menu's kept pages are laid out again)
        for r in rows.iter().filter(|r| placed(r)) {
            (&r.mod_id, &r.key, &r.label, &r.help, format!("{:?}", r.kind), r.restart, r.preset_exempt).hash(&mut h);
            format!("{:?} {:?}", r.format, r.default).hash(&mut h);
            let s = &r.section;
            (&s.tab, &s.heading, s.order, &s.after, &s.before, format!("{:?}", r.native)).hash(&mut h);
        }
        *kept = (at.0, at.1, h.finish() | 1);
    }
    let h = kept.2;
    drop(kept);
    let caps = caps_generation();
    // (none said, or no status yet: 0, so a status that comes or goes with no language moves nothing)
    let lang = connection::status().map(|s| s.menu_lang()).filter(|l| !l.is_empty()).map_or(0, |l| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        l.hash(&mut h);
        h.finish()
    });
    // (a whole number JavaScript holds exactly: below 2^53)
    (caps.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ h ^ lang.rotate_left(17)) & ((1 << 53) - 1) | 1
}

/// The renderer's capabilities' generation plus 1 (0: none yet), asked of the renderer at most every
/// [`CAPS_EVERY_NS`]: `menu_capabilities` probes the upscalers and hashes every list each call, and this ran at every
/// frame on the main thread (0.18 % of its samples, Overworld Field) for a value that moves when a card, a monitor or a
/// list changes. A change is seen within a quarter of a second; none yet is asked again at once (the fake renderer
/// of the tests at every call).
fn caps_generation() -> u64 {
    static KEPT: std::sync::Mutex<(i64, u64)> = std::sync::Mutex::new((i64::MIN, 0));
    let now = host_sys::time::now_ns();
    let mut kept = KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if host_sys::FAKE || kept.1 == 0 || now.saturating_sub(kept.0) >= CAPS_EVERY_NS {
        *kept = (now, connection::capabilities().map_or(0, |c| c.generation.wrapping_add(1)));
    }
    kept.1
}

/// How long [`caps_generation`] keeps the renderer's answer.
const CAPS_EVERY_NS: i64 = 250_000_000;

/// A service row's kind as `SettingsHostDecl.kind` says it.
fn kind_name_of(k: &SettingKind) -> &'static str {
    match k {
        SettingKind::Toggle => "toggle",
        SettingKind::Choice { .. } => "choice",
        SettingKind::Slider { .. } | SettingKind::Number { .. } => "slider",
        SettingKind::Text { .. } | SettingKind::Color => "text",
        SettingKind::Keybind => "keybind",
        SettingKind::Button => "button",
        SettingKind::Binding { .. } => "binding",
    }
}

thread_local! {
    /// How often the menu read the settings on this thread, `[decls, rows, texts]` (a row each, a value each): the
    /// menu's cost tests'.
    static READS: std::cell::Cell<[u64; 3]> = const { std::cell::Cell::new([0; 3]) };
}

/// [`READS`] now.
#[must_use]
pub fn reads() -> [u64; 3] {
    READS.with(std::cell::Cell::get)
}

/// [`READS`] back to none: a new game of the fake game's (each test counts its own reads).
pub fn reset_reads() {
    READS.with(|r| r.set([0; 3]));
}

fn read_count(which: usize, n: usize) {
    READS.with(|r| {
        let mut v = r.get();
        if let Some(x) = v.get_mut(which) {
            *x = x.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
        }
        r.set(v);
    });
}

/// Dynamic resolution's key: a view of the Render resolution and the Upscaler, set through the options file.
const DYNAMIC_RESOLUTION: &str = "dynamic_resolution";

/// A literal text (`{ key, vars }` with no values): its own key, translated by the menu mod.
#[must_use]
pub fn text_json(text: &str) -> J {
    json!({ "key": text, "vars": [] })
}

/// A name that is no text to translate (a monitor's, a device's): shown as it is.
fn name_json(name: &str) -> J {
    json!({ "key": "%s", "vars": [name] })
}

/// An output size's choice as the old row named it: the picture it makes (the Aspect ratio's widening), `(native)` the
/// monitor's own, `(reduced)` the game's reduced one.
fn size_json(z: &host_sys::settings_connection::LsSize) -> J {
    let (w, h) = if z.picture_w != 0 { (z.picture_w, z.picture_h) } else { (z.w, z.h) };
    let key = if z.native != 0 {
        "%ux%u (native)"
    } else if z.reduced != 0 {
        "%ux%u (reduced)"
    } else {
        "%ux%u"
    };
    json!({ "key": key, "vars": [w, h] })
}

/// The choices a row's own go on with (`choicesFrom`), from this PC's capabilities; none for a list they do not carry.
fn list_choices(list: &str, caps: Option<&LsCapabilities>) -> Vec<J> {
    let Some(c) = caps else { return Vec::new() };
    match list {
        "outputSizes" => c.sizes().iter().map(size_json).collect(),
        "monitors" => c.monitors().iter().map(|n| name_json(n)).collect(),
        "gpus" => c.gpus().iter().enumerate().map(|(i, n)| gpu_choice(i, n)).collect(),
        "audioOutputs" => c.outputs().iter().map(|n| name_json(n)).collect(),
        "microphones" => c.mics().iter().map(|n| name_json(n)).collect(),
        "reshadePresets" => c.reshade_files().iter().map(|n| name_json(n)).collect(),
        // (a shape, "21:9"; the monitor's own named so, as the Aspect ratio row named it; "" its shape not known)
        "aspects" => c
            .aspects()
            .into_iter()
            .map(|(shape, own)| match (shape.is_empty(), own) {
                (true, _) => text_json("Monitor's shape"),
                (false, true) => json!({ "key": "%s (monitor's)", "vars": [shape] }),
                (false, false) => name_json(&shape),
            })
            .collect(),
        // (each language by its own name: never translated)
        "menuLanguages" => c.menu_langs().iter().map(|n| name_json(n)).collect(),
        // (the game's, then those the mods on add: the codec's values past the game's 16, api::game_languages; only
        // after all 16, or the mods' would take the game's places)
        "gameLanguages" => {
            let game = c.game_langs();
            let added = if game.len() == crate::game_languages::STOCK.len() {
                crate::game_languages::added()
            } else {
                Vec::new()
            };
            game.iter().map(|n| name_json(n)).chain(added.iter().map(|a| name_json(&a.lang.name))).collect()
        }
        "nfcTags" => c.nfc_tags().iter().map(|n| name_json(n)).collect(),
        _ => Vec::new(),
    }
}

/// The choices `list` (a row's `choicesFrom`) goes on with now, each as its English text (`"%ux%u"` with its numbers):
/// the control bridge's rows (longshot-game's menu.rs), which name a choice by its text.
#[must_use]
pub fn list_choice_texts(list: &str) -> Vec<String> {
    list_choices(list, connection::capabilities().as_ref()).iter().map(plain_text).collect()
}

/// A text value (`{"key", "vars"}`) with its `%s`, `%u` and `%d` filled in from its vars, in order; `%%` a `%`.
fn plain_text(t: &J) -> String {
    let key = t.get("key").and_then(J::as_str).unwrap_or("");
    let mut vars = t.get("vars").and_then(J::as_array).into_iter().flatten();
    let mut out = String::with_capacity(key.len() + 8);
    let mut chars = key.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.peek() {
                Some('s' | 'u' | 'd') => {
                    chars.next();
                    match vars.next() {
                        Some(J::String(s)) => out.push_str(s),
                        Some(v) => out.push_str(&v.to_string()),
                        None => {}
                    }
                    continue;
                }
                Some('%') => {
                    chars.next();
                    out.push('%');
                    continue;
                }
                _ => {}
            }
        }
        out.push(c);
    }
    out
}

/// A row's choices, its own then its list's, then the chosen device while it is not connected (its last entry).
fn choices_of(r: &MenuRow, caps: Option<&LsCapabilities>) -> Vec<J> {
    let SettingKind::Choice { choices, .. } = &r.kind else { return Vec::new() };
    let mut out: Vec<J> = choices.iter().map(|c| text_json(c)).collect();
    if r.key == "frame_generation_target"
        && let Some(label) = caps.and_then(|c| crate::settings::facts::display_hz_choice(c.refresh_mhz))
        && let Some(first) = out.first_mut()
    {
        *first = label;
    }
    if let Some(list) = &r.native.choices_from {
        out.extend(list_choices(list, caps));
        if let Some(missing) = connection::status().as_ref().and_then(|s| missing_choice(list, s)) {
            out.push(missing);
        }
    }
    out
}

/// The chosen device of `list` while it is not connected (the renderer's status says so), by the name the options file
/// keeps, as the old rows named it; `None` while it is.
fn missing_choice(list: &str, s: &connection::LsRendererStatus) -> Option<J> {
    let (bit, name, fallback) = match list {
        "audioOutputs" => (connection::ROW_OUTPUT_MISSING, "audio_output_device_name", Some("Selected output")),
        "monitors" => (connection::ROW_MONITOR_MISSING, "fullscreen_monitor_name", Some("Selected monitor")),
        "microphones" => (connection::ROW_MIC_MISSING, "microphone_device", None),
        _ => return None,
    };
    (s.row_bits & bit != 0)
        .then(|| not_connected(crate::settings::service::options_line(name).unwrap_or_default().trim_end(), fallback))
}

/// A chosen device that is not connected, as its row's last entry: its saved name (else `fallback`, "Selected
/// output"), then " (not connected)".
fn not_connected(name: &str, fallback: Option<&str>) -> J {
    let name = match (name.is_empty(), fallback) {
        (true, Some(f)) => text_json(f),
        _ => json!({ "key": "%s", "vars": [name] }),
    };
    json!({ "key": "%s%s", "vars": [name, text_json(" (not connected)")] })
}

/// A GPU of the list by its index and name (`"0: NVIDIA GeForce RTX 3090"`), `Device N` when it has none.
fn gpu_choice(i: usize, name: &str) -> J {
    if name.is_empty() {
        json!({ "key": "%d: Device %d", "vars": [i, i] })
    } else {
        json!({ "key": "%d: %s", "vars": [i, name] })
    }
}

/// A row's whole number as the options file and the menu hold it.
fn int_of_value(v: &SettingValue) -> i64 {
    match v {
        SettingValue::Bool(b) => i64::from(*b),
        SettingValue::Int(i) => *i,
        #[allow(clippy::cast_possible_truncation, reason = "a row's number, far within i64")]
        SettingValue::Number(n) => n.round() as i64,
        _ => 0,
    }
}

/// A service row's whole-number range, step and default as the options file holds them (a choice's `first` plus its
/// index): `(lo, hi, step, default)`. A choice's `n` is how many choices it has (its list's too).
fn numbers_of(r: &MenuRow, n: usize) -> (i64, i64, i64, i64) {
    let first = r.native.first;
    let int = int_of_value;
    match &r.kind {
        SettingKind::Toggle => (0, 1, 1, int(&r.default)),
        SettingKind::Choice { .. } => {
            let n = i64::try_from(n).unwrap_or(i64::MAX).saturating_sub(1).max(0);
            (first, first.saturating_add(n), 1, first.saturating_add(int(&r.default)))
        }
        SettingKind::Slider { lo, hi, step } => (*lo, *hi, (*step).max(1), int(&r.default)),
        #[allow(clippy::cast_possible_truncation, reason = "a row's number, far within i64")]
        SettingKind::Number { lo, hi, step } => {
            (lo.round() as i64, hi.round() as i64, (step.round() as i64).max(1), int(&r.default))
        }
        // (a binding's gamepad inputs: none, then each of the host's)
        SettingKind::Binding { .. } => (-1, i64::from(hb::PAD_N) - 1, 1, 1),
        _ => (0, 0, 1, 0),
    }
}

/// A settings service's row as the mod reads its declaration (`caps`: the lists its choices go on with).
#[must_use]
pub fn service_decl_json(r: &MenuRow, caps: Option<&LsCapabilities>) -> J {
    let choices = choices_of(r, caps);
    let (lo, hi, step, default) = numbers_of(r, choices.len());
    let hi = top_in(r, caps).map_or(hi, |t| hi.min(t).max(lo));
    let unit = match &r.kind {
        // (a row whose values' texts are the game's own words: none, so the menu asks for them, `texts`)
        SettingKind::Slider { .. } if !r.native.text_when.is_empty() => None,
        SettingKind::Slider { .. } | SettingKind::Number { .. } => Some(r.format.unit.to_string()),
        _ => None,
    };
    let text_of = |t: &Option<String>| text_json(t.as_deref().unwrap_or(""));
    let confirm = r.native.confirm.as_deref().unwrap_or("");
    let hints = matches!(&r.kind, SettingKind::Choice { hints, .. } if !hints.is_empty()) || r.restart;
    json!({
        "key": r.key, "page": r.section.tab, "section": r.section.heading, "kind": kind_name_of(&r.kind),
        "label": text_json(&r.label), "help": text_json(&r.help), "lo": lo, "hi": hi, "step": step, "default": default,
        "choices": choices, "opens": "", "verb": text_of(&r.native.verb), "confirm": text_json(confirm), "unit": unit,
        "displayScale": r.format.scale,
        "mod": r.mod_id, "after": r.section.after, "before": r.section.before, "order": r.section.order,
        "notPickable": not_pickable(r, caps),
        "shownOrder": r.native.shown_order.iter().map(|i| i.saturating_add(r.native.first)).collect::<Vec<_>>(),
        "flags": {
            "restart": r.restart, "presetExempt": r.preset_exempt, "stopsAtEnds": r.native.stops_at_ends,
            "wraps": r.native.wraps, "commitOnRelease": r.native.commit_on_release, "hints": hints,
            "game": !AREA_MODS.contains(&r.mod_id.as_str()),
        },
    })
}

/// The top a row's values stop at on this PC (`"choiceTop"`), `None` for none.
fn top_of(r: &MenuRow) -> Option<i64> {
    r.native.choice_top.as_ref()?;
    top_in(r, connection::capabilities().as_ref())
}

/// [`top_of`] from capabilities read already (the declarations' read: one capabilities read for all its rows).
fn top_in(r: &MenuRow, caps: Option<&LsCapabilities>) -> Option<i64> {
    let name = r.native.choice_top.as_deref()?;
    let (most, refresh_mhz) = caps.map_or((0, 0), |c| (i64::from(c.dlss_fg_most), c.refresh_mhz));
    crate::settings::decl::choice_top(name, most, refresh_mhz)
}

/// A row's values shown only, never picked: its declaration's (`"notPickable"`), then each choice whose capability
/// (`"choiceNeeds"`) this PC or build has not (an upscaler the GPU, the driver or the build cannot run), so the menu lists
/// such a choice only while it is the value (a saved one: shown by its name, its hint saying why it does not run). With
/// no capabilities yet, every choice is offered. The values and the saved settings keep their numbers.
fn not_pickable(r: &MenuRow, caps: Option<&LsCapabilities>) -> Vec<i64> {
    let mut out = r.native.not_pickable.clone();
    if let Some(c) = caps {
        for (i, need) in r.native.choice_needs.iter().enumerate() {
            let v = i64::try_from(i).unwrap_or(i64::MAX).saturating_add(r.native.first);
            if !need.is_empty() && !c.has(need) && !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// Whether a row takes `v` from a set: not one of its values shown only ([`not_pickable`]), nor past its top.
fn pickable(r: &MenuRow, v: i64) -> bool {
    !not_pickable(r, connection::capabilities().as_ref()).contains(&v) && top_of(r).is_none_or(|t| v <= t)
}

/// The declarations `decls` answers: the settings service's placed rows, then the Play recording page's, each whose key
/// is one of `keys` or whose page is one of `pages`, in that order, every field given.
fn read_decls(rows: &[MenuRow], keys: &[String], pages: &[String]) -> J {
    let wanted = |key: &str, page: &str| keys.iter().any(|k| k == key) || pages.iter().any(|p| p == page);
    let caps = connection::capabilities();
    let mut list: Vec<J> = rows
        .iter()
        .filter(|r| placed(r) && wanted(&r.key, &r.section.tab))
        .map(|r| service_decl_json(r, caps.as_ref()))
        .collect();
    list.extend(
        super::recordings::decls()
            .into_iter()
            .filter(|d| wanted(d["key"].as_str().unwrap_or(""), d["page"].as_str().unwrap_or(""))),
    );
    J::Array(list)
}

/// A list argument of strings, at most [`KEYS_MAX`].
fn strings_of(v: &Json, what: &str) -> ApiResult<Vec<String>> {
    list_of(v, what)?
        .into_iter()
        .map(|k| match k {
            J::String(s) => Ok(s),
            _ => Err(ApiError::argument(format!("{what}: each a string"))),
        })
        .collect()
}

/// A change of a row its mod locked, refused: why, as its row says.
fn locked(r: &MenuRow) -> ApiError {
    ApiError::settings_host("locked", r.locked.clone())
}

/// A list argument of strings or numbers, at most [`KEYS_MAX`].
fn list_of(v: &Json, what: &str) -> ApiResult<Vec<J>> {
    match v.to_value()? {
        J::Array(a) if a.len() <= KEYS_MAX => Ok(a),
        J::Array(a) => Err(ApiError::argument(format!("{what}: {} of them, at most {KEYS_MAX}", a.len()))),
        _ => Err(ApiError::argument(format!("{what}: a list"))),
    }
}

/// A value from a number the mod gave (a whole number in `i32`).
fn int_of(v: &J) -> Option<i32> {
    v.as_i64().and_then(|n| i32::try_from(n).ok())
}

/// A renderer's answer to a set as the Promise settles.
fn settle_set(r: i32, key: &str, promise: Promise) {
    match r {
        1 => promise.resolve(Value::Bool(true)),
        0 => promise.reject(ApiError::settings_host("unknown_row", format!("The menu has no row \"{key}\"."))),
        -1 => promise.reject(ApiError::settings_host("fixed", "This setting is fixed on this PC.")),
        -3 => promise.reject(ApiError::settings_host("taken", "Another control uses that input: ask first.")),
        _ => promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value.")),
    }
}

/// An input of a binding's slot as the renderer's code: a gamepad's by its code, a key by its name, the toggle 0 or 1;
/// `Ok(None)` clears the slot.
fn input_code(slot: i64, input: &Json) -> ApiResult<(u16, Option<u16>)> {
    let slot = u16::try_from(slot)
        .ok()
        .filter(|s| *s <= bind::TOGGLE)
        .ok_or_else(|| ApiError::argument(format!("slot {slot}: 0 to {}", bind::TOGGLE)))?;
    let code = match input.to_value()? {
        J::Null => None,
        J::String(name) if bind::KEY.contains(&slot) => {
            let vk = host_sys::input::key_vk(&name)
                .and_then(|v| u16::try_from(v).ok())
                .ok_or_else(|| ApiError::argument(format!("{name:?} is no key's name (a Keybind's: \"F6\", \"A\")")))?;
            Some(vk)
        }
        J::Bool(on) if slot == bind::TOGGLE => Some(u16::from(on)),
        J::Number(n) if !bind::KEY.contains(&slot) => Some(
            n.as_u64()
                .and_then(|c| u16::try_from(c).ok())
                .filter(|c| *c != 0xFFFF)
                .ok_or_else(|| ApiError::argument(format!("input {n}: a whole number, 0 to 65534")))?,
        ),
        _ => {
            return Err(ApiError::argument(
                "input: a gamepad's code (slots 0 and 1), a key's name (2 and 3), 0 or 1 (4), or null",
            ));
        }
    };
    Ok((slot, code))
}

/// A key's name as a text: its own (`"F7"`), `Key %d` for one with none, `None` for no key.
fn key_text(vk: i32) -> J {
    if vk <= 0 {
        return json!({ "key": "None", "vars": [] });
    }
    hb::key_name(vk).map_or_else(|| json!({ "key": "Key %d", "vars": [vk] }), |n| json!({ "key": n, "vars": [] }))
}

/// A binding's state as the mod reads it, from the host's inputs (`host_sys::bindings`) and its setting's row (its
/// Toggle's value and default; none: off, Sprint's on), with the gamepad's inputs it takes, named on `face`'s controller.
fn binding_json(r: Option<&MenuRow>, button: i32, face: i32) -> J {
    let (pad, toggle) = (hb::has_pad(button), hb::has_toggle(button));
    let lit = |t: &str| json!({ "key": t, "vars": [] });
    let pads = pad.then(|| [0, 1].map(|slot| lit(hb::pad_name(hb::binding(hb::Set::Pad, button, slot), face))));
    let keys = [0, 1].map(|slot| key_text(hb::binding(hb::Set::Key, button, slot)));
    let on = r.map_or(button == hb::SPRINT, |r| r.value == SettingValue::Bool(true));
    let default = r.map_or(button == hb::SPRINT, |r| r.default == SettingValue::Bool(true));
    // (None first, its code null: a gamepad slot can be left unbound, and one that is shows None, not the first button)
    let inputs: Vec<J> = if pad {
        std::iter::once(json!({ "code": null, "name": lit("None") }))
            .chain((0..hb::PAD_N).map(|c| json!({ "code": c, "name": lit(hb::pad_name(c, face)) })))
            .collect()
    } else {
        Vec::new()
    };
    json!({ "pad": pads, "keys": keys, "toggle": toggle.then(|| lit(if on { "On" } else { "Off" })),
        "isDefault": hb::is_default(button) && (!toggle || on == default), "inputs": inputs })
}

/// A binding's row's text: its inputs' names (its gamepad's two, then its keys), tab-separated, each a text key of
/// its own (the menu mod looks each up), so the row's state moves on when the host's inputs do and its line is drawn
/// again.
fn binding_text(button: i32, face: i32) -> String {
    let pads =
        hb::has_pad(button).then(|| [0, 1].map(|slot| hb::pad_name(hb::binding(hb::Set::Pad, button, slot), face)));
    let keys = [0, 1].map(|slot| match hb::binding(hb::Set::Key, button, slot) {
        vk if vk <= 0 => "None".to_owned(),
        vk => hb::key_name(vk).unwrap_or_else(|| format!("Key {vk}")),
    });
    pads.into_iter().flatten().map(str::to_owned).chain(keys).collect::<Vec<_>>().join("\t")
}

/// A binding's question before `code` goes to its slot (`"F7 is used by Jump."`: the input, then the controls that use
/// it, each its name: [`hb::LABELS`]), `""` when no other control uses it.
fn binding_question(button: i32, slot: u16, code: Option<u16>, face: i32) -> J {
    let none = json!({ "key": "", "vars": [] });
    let Some(code) = code.map(i32::from) else { return none };
    let set = if bind::PAD.contains(&slot) {
        hb::Set::Pad
    } else if bind::KEY.contains(&slot) {
        hb::Set::Key
    } else {
        return none;
    };
    let conflicts = hb::conflicts(set, button, i32::from(slot & 1), code);
    let mut names: Option<J> = None;
    for b in (0..64).filter(|b| conflicts >> b & 1 != 0) {
        let Some(name) = usize::try_from(b).ok().and_then(|i| hb::LABELS.get(i)) else { continue };
        let one = json!({ "key": name, "vars": [] });
        names = Some(match names {
            None => json!({ "key": "%s", "vars": [one] }),
            Some(before) => json!({ "key": "%s, %s", "vars": [before, one] }),
        });
    }
    let Some(names) = names else { return none };
    let input = match set {
        hb::Set::Pad => json!({ "key": hb::pad_name(code, face), "vars": [] }),
        hb::Set::Key => key_text(code),
    };
    json!({ "key": "%s is used by %s.", "vars": [input, names] })
}

/// A settings service's row's state as the mod reads it: its value as the options file holds it (a choice's `first`
/// plus its index), shown as its `shownIf` and its capability (`needs`) say, its value's text, a choice's hint (and
/// "Takes effect after a restart" when `pending` says so), and why it is locked: its mod's reason, else this PC's.
fn service_state_json(r: &MenuRow, caps: Option<&LsCapabilities>, pending: bool) -> J {
    let index = int_of_value(&r.value);
    let choice = matches!(r.kind, SettingKind::Choice { .. });
    let value = if choice { index.saturating_add(r.native.first) } else { index };
    let mut hint = match &r.kind {
        SettingKind::Choice { hints, .. } => {
            text_json(usize::try_from(index).ok().and_then(|i| hints.get(i)).copied().unwrap_or(""))
        }
        _ => text_json(""),
    };
    // (an upscaler's choice this PC does not run: why, as the renderer says it)
    if let (Some(c), Some(need)) = (caps, usize::try_from(index).ok().and_then(|i| r.native.choice_needs.get(i))) {
        let vendor = match need.as_str() {
            "dlss" | "dlaa" => Some(0),
            "fsr3" | "fsr4" | "fsr4Aa" => Some(1),
            "xess" | "xessAa" => Some(2),
            _ => None,
        };
        if !need.is_empty()
            && !c.has(need)
            && let Some(why) = vendor.map(|v| c.upscaler_why()[v].clone()).filter(|w| !w.is_empty())
        {
            hint = text_json(&why);
        }
    }
    if pending {
        hint = if hint["key"] == "" {
            text_json("Takes effect after a restart")
        } else {
            json!({ "key": "%s\n\n%s", "vars": [hint, text_json("Takes effect after a restart")] })
        };
    }
    let text = if choice {
        usize::try_from(index)
            .ok()
            .and_then(|i| choices_of(r, caps).get(i).cloned())
            .unwrap_or_else(|| text_json(&r.text))
    } else if let SettingValue::Keybind { key, .. } = &r.value {
        // (a keybind's key's name as its Keybind takes it, `""` none)
        text_json(key.as_deref().unwrap_or(""))
    } else {
        text_json(&r.text)
    };
    let shown = r.shown && r.native.needs.as_deref().is_none_or(|n| caps.is_some_and(|c| c.has(n)));
    let locked = if r.locked.is_empty() {
        caps.and_then(|c| c.locked().into_iter().find(|(k, _)| *k == r.key)).map_or(String::new(), |(_, why)| why)
    } else {
        r.locked.clone()
    };
    json!({ "value": value, "shown": shown, "fixed": false, "text": text, "hint": hint, "locked": text_json(&locked) })
}

/// A settings service's row's value for the renderer's number `v` (a choice's `first` plus its index), `None` for one
/// it does not take.
fn service_value(r: &MenuRow, v: i64) -> Option<SettingValue> {
    Some(match &r.kind {
        SettingKind::Toggle | SettingKind::Binding { .. } => SettingValue::Bool(v != 0),
        SettingKind::Choice { .. } => {
            let i = v.checked_sub(r.native.first)?;
            let n = choices_of(r, connection::capabilities().as_ref()).len();
            (0..i64::try_from(n).ok()?).contains(&i).then_some(SettingValue::Int(i))?
        }
        SettingKind::Slider { .. } => SettingValue::Int(v),
        #[allow(clippy::cast_precision_loss, reason = "a whole number the menu set, far within f64's")]
        SettingKind::Number { .. } => SettingValue::Number(v as f64),
        SettingKind::Button => SettingValue::None,
        // (a keybind's key is put by its name, `put_text`; a set puts its default back, its Delete)
        SettingKind::Keybind => r.default.clone(),
        _ => return None,
    })
}

/// The text of a settings service's row's value `v` (as the options file holds it), as its row shows it before its
/// `textWhen` (`Services::rules_text`).
fn service_text(r: &MenuRow, v: i64, caps: Option<&LsCapabilities>) -> J {
    match &r.kind {
        SettingKind::Toggle | SettingKind::Binding { .. } => text_json(if v != 0 { "On" } else { "Off" }),
        SettingKind::Choice { .. } => usize::try_from(v.saturating_sub(r.native.first))
            .ok()
            .and_then(|i| choices_of(r, caps).get(i).cloned())
            .unwrap_or_else(|| text_json("")),
        #[allow(clippy::cast_precision_loss, reason = "a whole number the menu set, far within f64's")]
        SettingKind::Slider { .. } | SettingKind::Number { .. } => {
            text_json(&r.format.value_text(v as f64, SettingValue::Int(v) == r.default))
        }
        _ => text_json(""),
    }
}

/// An output size's `WxH` for `output_res`'s value `v` (the game's own: none).
fn size_of_value(r: &MenuRow, v: i64) -> Option<(u32, u32)> {
    let own = match &r.kind {
        SettingKind::Choice { choices, .. } => i64::try_from(choices.len()).ok()?,
        _ => return None,
    };
    let i = usize::try_from(v.checked_sub(r.native.first)?.checked_sub(own)?).ok()?;
    let caps = connection::capabilities()?;
    let z = caps.sizes().get(i)?;
    Some((u32::from(z.w), u32::from(z.h)))
}

/// The renderer's status as the mod reads it (`status`): its question waiting, the Output resolution preview's seconds
/// left, the microphone test, the upscaler running, whether the menu is open.
#[must_use]
pub fn status_json(s: Option<&host_sys::settings_connection::LsRendererStatus>) -> J {
    let question = match s.map_or(0, |s| s.question) {
        1 => "restart",
        2 => "keep",
        _ => "",
    };
    json!({
        "question": question,
        "previewSeconds": s.map_or(0, |s| s.preview_seconds.max(0)),
        "mic": {
            "state": s.map_or(0, |s| s.mic_state),
            "levels": s.map_or([0, 0], |s| [s.mic_levels[0].clamp(0, 1000), s.mic_levels[1].clamp(0, 1000)]),
        },
        "upscaler": s.and_then(|s| upscaler_id(s.upscaler)),
        "menuOpen": host_sys::settings_connection::menu_open(),
    })
}

/// The vendor's upscaler running, by the status's number (`HOS_UPSCALER_*`: 1 DLSS, 2 FSR, 3 XeSS), as
/// `SettingsHostUpscaler` names it.
fn upscaler_id(n: u8) -> Option<&'static str> {
    match n {
        1 => Some("dlss"),
        2 => Some("fsr"),
        3 => Some("xess"),
        _ => None,
    }
}

impl Services {
    /// The settings service's rows now.
    fn menu_rows(&self) -> Arc<Vec<MenuRow>> {
        self.settings.borrow().menu().rows()
    }

    /// The controller the gamepad's inputs are named on: the Button prompts setting's, Auto the host's face.
    fn prompt_face(&self) -> i32 {
        let frame = self.frame_no.get();
        if let Some((f, face)) = self.settings_host.borrow().face_kept
            && f == frame
        {
            return face;
        }
        let face = self.prompt_face_now();
        self.settings_host.borrow_mut().face_kept = Some((frame, face));
        face
    }

    /// [`Self::prompt_face`] worked out.
    fn prompt_face_now(&self) -> i32 {
        // (Button prompts applies at the next start: the face this run shows is the start's choice)
        let at_start = self.hosts().at_start.and_then(|a| a.int_at_start("button_prompts"));
        let prompts = at_start.unwrap_or_else(|| {
            self.service_row("button_prompts").map_or(0, |r| match r.value {
                SettingValue::Int(i) => i,
                _ => 0,
            })
        });
        hb::prompt_face(prompts)
    }

    /// The settings a restart applies (`status().restart`): the keys of the placed native settings that take a restart
    /// and hold another value than at the start, in the menu's order, then `"mods"` when the mods changed.
    fn restart_pending(&self) -> Vec<String> {
        let key = (
            self.frame_no.get(),
            self.hosts().at_start.and_then(|a| a.revision()),
            self.settings_host.borrow().flow.clone(),
        );
        if let Some((k, v)) = self.settings_host.borrow().pending_kept.as_ref()
            && *k == key
        {
            return v.clone();
        }
        let out = self.restart_pending_now();
        self.settings_host.borrow_mut().pending_kept = Some((key, out.clone()));
        out
    }

    /// [`Self::restart_pending`] worked out.
    fn restart_pending_now(&self) -> Vec<String> {
        let Some(at) = self.hosts().at_start else { return Vec::new() };
        // (every placed setting that takes a restart, a mod's too (Skip title screen), as the renderer's question asked
        // for each of its rows that did)
        let rows = self.menu_rows();
        // (the options file's lines are compared only when a setting or the rows changed: not each frame)
        let key = at.revision().map(|r| (r, SameRows(Arc::clone(&rows))));
        let memo = key.as_ref().and_then(|k| {
            self.settings_host.borrow().changed_memo.as_ref().filter(|(was, _)| *was == *k).map(|(_, v)| v.clone())
        });
        let mut out = memo.unwrap_or_else(|| {
            let index = RowIndex::of(&rows);
            let keys: Vec<&str> = index.restart.iter().map(String::as_str).collect();
            let changed = at.changed_since_start(&keys);
            // (kept only when no change came in while it was worked out: another thread's setting, published after
            // the revision was read, would be in the next revision, not in this answer)
            if let Some(k) = key.clone()
                && at.revision() == Some(k.0)
            {
                self.settings_host.borrow_mut().changed_memo = Some((k, changed.clone()));
            }
            changed
        });
        // (a kept preview's size runs now: not one a restart applies)
        if let Some((started, now)) = at.output_sizes()
            && self.settings_host.borrow().flow.running(started) == now
        {
            out.retain(|k| k != "output_res");
        }
        // (the rows whose restart the renderer says (`restartWhen`), #2748: Frame generation where the replay's queue's
        // priority follows it, Frame generation by where NVIDIA Streamline would start or stop, before Vulkan)
        let index = RowIndex::of(&rows);
        let status = connection::status();
        let caps = connection::capabilities();
        for r in index.restart_when.iter().filter_map(|&i| index.rows.get(i)) {
            let value = int_of_value(&r.value) + r.native.first;
            let holds = r.native.restart_when.as_ref().is_some_and(|e| {
                self.with_facts(value, J::Null, false, status.as_ref(), caps.as_ref(), |n| e.eval(n).truth())
            });
            if holds && !out.contains(&r.key) {
                out.push(r.key.clone());
            }
        }
        if at.mods_changed() {
            out.push("mods".to_owned());
        }
        out
    }

    /// A change of the Output resolution to `text`'s size, asked as the live preview when it takes one: true when the
    /// renderer took it (nothing set until the player keeps it).
    fn preview_asked(&self, target: Target, text: &str) -> bool {
        let Some(size) = super::menu_flow::size_of(text) else { return false };
        let Some(at) = self.hosts().at_start else { return false };
        let Some((started, _)) = at.output_sizes() else { return false };
        let mut sv = self.settings_host.borrow_mut();
        if !sv.flow.wants_preview(size, started, at.preview_held(), false) {
            return false;
        }
        if connection::preview(connection::Preview::Request(size.0, size.1)) != 1 {
            return false;
        }
        sv.flow.start(target, size);
        true
    }

    /// What a question's answer or the preview's end does.
    fn menu_effect(&self, e: Effect) {
        let set = |t: &Target| match t {
            Target::Row(v) => self.set_service("output_res", i64::from(*v)),
            Target::Field(text) => self.put_service("custom_output_size", text),
        };
        match e {
            Effect::Revert => {
                let _ = connection::preview(connection::Preview::Revert);
            }
            Effect::Keep(t, size) => {
                if connection::preview(connection::Preview::Keep) == 1 && set(&t) {
                    self.settings_host.borrow_mut().flow.kept(size);
                } else {
                    host_sys::log::info("menu: the output resolution's preview could not be kept; the size before it");
                    let _ = connection::preview(connection::Preview::Revert);
                }
            }
            Effect::Fallback(t) => {
                // (refused before it showed: the change waits for a restart, as any other size)
                let _ = connection::preview(connection::Preview::Revert);
                let _ = set(&t);
            }
            Effect::Restart => {
                host_sys::log::info(&format!("menu: restart now, to apply {}", self.restart_pending().join(", ")));
                let at = self.hosts().at_start;
                restart_now(&|| at.as_ref().map_or((), |a| a.save_now()), &|a| {
                    let _ = connection::action(a);
                });
            }
            Effect::Later => {
                self.settings_host.borrow_mut().flow.held = false;
                let _ = connection::action(connection::Action::HoldClose(false));
                let _ = connection::action(connection::Action::Close);
            }
        }
    }

    /// A frame of the menu's questions: the preview polled, the menu's close held while closing it asks to restart.
    fn menu_flow_step(&self) {
        let previewing = self.settings_host.borrow().flow.previewing();
        if previewing {
            let seconds = connection::preview(connection::Preview::Seconds);
            let effect = self.settings_host.borrow_mut().flow.poll(seconds, connection::menu_open());
            if let Some(e) = effect {
                self.menu_effect(e);
            }
        }
        let pending = self.restart_pending();
        if let Some(at) = self.hosts().at_start {
            let count = at.auto_count();
            self.settings_host.borrow_mut().flow.auto_set(count, &pending, connection::menu_open());
        }
        let want = self.settings_host.borrow().flow.should_ask(&pending);
        let mut sv = self.settings_host.borrow_mut();
        if want != sv.flow.held && connection::action(connection::Action::HoldClose(want)) == 1 {
            sv.flow.held = want;
        }
    }

    /// Dynamic resolution's run value kept as the options file shows it (the Render resolution's `shownIf` reads it):
    /// set when it is not, after the Render resolution or the Upscaler changed.
    fn dynamic_resolution_follow(&self) {
        let Some(on) = self.hosts().at_start.and_then(|a| a.dynamic_resolution()) else { return };
        let Some(row) = self.service_row(DYNAMIC_RESOLUTION) else { return };
        if row.value != SettingValue::Bool(on) {
            self.settings.borrow().menu().set(&row.mod_id, &row.key, SettingValue::Bool(on));
        }
    }

    /// The facts of a row at `value` ([`crate::settings::facts`]) handed to `f`: `hint` its own line, `missing` its
    /// chosen device not connected.
    #[allow(clippy::too_many_arguments, reason = "each fact's source, as the caller has it")]
    fn with_facts<R>(
        &self,
        value: i64,
        hint: J,
        missing: bool,
        status: Option<&connection::LsRendererStatus>,
        caps: Option<&LsCapabilities>,
        f: impl FnOnce(&mut crate::settings::facts::Ctx<'_>) -> R,
    ) -> R {
        let rows = self.menu_rows();
        let index = RowIndex::of(&rows);
        let setting = |k: &str| index.placed(k).map(|r| int_of_value(&r.value) + r.native.first);
        let setting_text = |k: &str| {
            rows.iter().find(|r| r.key == k).and_then(|r| match &r.value {
                SettingValue::Text(t) => Some(t.clone()),
                _ => None,
            })
        };
        let at = self.hosts().at_start;
        let mut ctx = crate::settings::facts::Ctx {
            value,
            status,
            caps,
            laptop: at.as_ref().is_some_and(|a| a.laptop_applied()),
            dynamic_resolution: at.as_ref().and_then(|a| a.dynamic_resolution()),
            gyro: host_sys::input::gyro_status(),
            missing,
            hint,
            setting: &setting,
            setting_text: &setting_text,
        };
        f(&mut ctx)
    }

    /// What the game makes of a row's state beyond its setting's: a binding's inputs, a device row's missing device,
    /// and its declaration's data (`valueFrom`, `textWhen`, `hintWhen`, `lockedWhen`, `hideWhen`) over the facts now.
    fn rules_state(
        &self,
        r: &MenuRow,
        j: &mut J,
        status: Option<&connection::LsRendererStatus>,
        caps: Option<&LsCapabilities>,
    ) {
        use crate::settings::when::{Names, Rule, Val};
        if matches!(r.kind, SettingKind::Binding { .. })
            && let Some(button) = hb::button_of(&r.key)
        {
            j["text"] = text_json(&binding_text(button, self.prompt_face()));
            return;
        }
        let missing = self.missing_now(r, j, status, caps);
        let n = &r.native;
        if n.hint_when.is_empty()
            && n.text_when.is_empty()
            && n.note_when.is_empty()
            && n.locked_when.is_empty()
            && n.hide_when.is_none()
            && n.value_from.is_none()
        {
            return;
        }
        let value = int_of(&j["value"]).map_or(0, i64::from);
        self.with_facts(value, j["hint"].clone(), missing, status, caps, |ctx| {
            if let Some(v) = n.value_from.as_deref().and_then(|f| ctx.get(f)) {
                let v = match v {
                    Val::Int(i) => i,
                    Val::Str(_) => 0,
                };
                j["value"] = json!(v);
                ctx.value = v;
            }
            if let Some(t) = Rule::first(&n.text_when, &*ctx) {
                j["text"] = t;
            }
            if let Some(h) = Rule::first(&n.hint_when, &*ctx) {
                j["hint"] = h;
            }
            if let Some(l) = Rule::first(&n.locked_when, &*ctx) {
                j["locked"] = l;
            }
            if n.hide_when.as_ref().is_some_and(|e| e.eval(&*ctx).truth()) {
                j["shown"] = json!(false);
            }
            if !n.note_when.is_empty() {
                // (each value's note: its rules with `value` that value)
                let now = ctx.value;
                let count = i64::try_from(choices_of(r, caps).len()).unwrap_or(0);
                let notes: Vec<J> = (n.first..n.first.saturating_add(count))
                    .map(|v| {
                        ctx.value = v;
                        Rule::first(&n.note_when, &*ctx).unwrap_or_else(|| text_json(""))
                    })
                    .collect();
                ctx.value = now;
                j["notes"] = J::Array(notes);
            }
        });
    }

    /// Row `r`'s value `v`'s text by its `textWhen` (a slider whose values are words), `None` for none.
    fn rules_text(&self, r: &MenuRow, v: i64) -> Option<J> {
        if r.native.text_when.is_empty() {
            return None;
        }
        let (status, caps) = (connection::status(), connection::capabilities());
        self.with_facts(v, J::Null, false, status.as_ref(), caps.as_ref(), |ctx| {
            crate::settings::when::Rule::first(&r.native.text_when, &*ctx)
        })
    }

    /// A device row on its chosen device while that is not connected (its last entry, [`missing_choice`]): its value
    /// and text the entry's; true when it is.
    fn missing_now(
        &self,
        r: &MenuRow,
        j: &mut J,
        status: Option<&connection::LsRendererStatus>,
        caps: Option<&LsCapabilities>,
    ) -> bool {
        let Some(list) = r.native.choices_from.as_deref() else { return false };
        let Some(entry) = status.and_then(|s| missing_choice(list, s)) else { return false };
        let n = choices_of(r, caps).len();
        j["value"] = json!(i64::try_from(n).unwrap_or(1).saturating_sub(1).saturating_add(r.native.first));
        j["text"] = entry;
        true
    }

    /// Whether `key` is a binding (the Controls grid's).
    fn is_binding(&self, key: &str) -> bool {
        self.service_row(key).is_some_and(|r| matches!(r.kind, SettingKind::Binding { .. }))
    }

    /// The settings service's row of `key` set to `v` (as the options file holds it): true when it takes it.
    fn set_service(&self, key: &str, v: i64) -> bool {
        let Some(row) = self.service_row(key) else { return false };
        let Some(value) = service_value(&row, v) else { return false };
        self.settings.borrow().menu().set(&row.mod_id, &row.key, value);
        true
    }

    /// The settings service's text row of `key` set to `text`, or its keybind row to the key `text` names (`""`: none):
    /// true when it is one and takes it.
    fn put_service(&self, key: &str, text: &str) -> bool {
        let Some(row) = self.service_row(key) else { return false };
        let value = match (&row.kind, &row.value) {
            (SettingKind::Text { .. }, _) => SettingValue::Text(text.to_owned()),
            (SettingKind::Keybind, SettingValue::Keybind { pad, .. })
                if text.is_empty() || key_names::is_name(text) =>
            {
                SettingValue::Keybind { key: (!text.is_empty()).then(|| text.to_owned()), pad: pad.clone() }
            }
            _ => return false,
        };
        self.settings.borrow().menu().set(&row.mod_id, &row.key, value);
        true
    }

    /// The settings service's placed row of `key`.
    fn service_row(&self, key: &str) -> Option<MenuRow> {
        RowIndex::of(&self.menu_rows()).placed(key).cloned()
    }

    /// The facts the rows read now ([`super::settings_push::Fact`]): plain copies of the renderer's status and the
    /// start's values.
    fn row_facts(&self) -> super::settings_push::Facts {
        use super::settings_push::{FACTS, Fact, status_facts};
        let mut f = [0; FACTS];
        status_facts(connection::status().as_ref(), &mut f);
        let at = self.hosts().at_start;
        let sv = self.settings_host.borrow();
        f[Fact::Bindings as usize] |= i64::from(sv.binds) << 8;
        // (the Play recording rows: read live only while the menu shows them)
        f[Fact::Live as usize] = if connection::menu_open() { i64::try_from(sv.steps).unwrap_or(0) } else { 0 };
        drop(sv);
        f[Fact::Laptop as usize] = i64::from(at.as_ref().is_some_and(|a| a.laptop_applied()));
        f[Fact::DynamicResolution as usize] = at.and_then(|a| a.dynamic_resolution()).map_or(-1, i64::from);
        f[Fact::PromptFace as usize] = i64::from(self.prompt_face());
        f[Fact::Gyro as usize] = i64::from(host_sys::input::gyro_status());
        f
    }

    /// `settingsHost.changed` to each mod holding `settings.host` that was told another generation, menu state or
    /// status than the game's now, and `rowsChanged` with the rows it watches (read with `rows`) whose state really
    /// changed: only rows whose setting, a setting they read or a fact they read moved on are built again
    /// (`settings_push`). The acquire phase, after the game's moments; nothing is read while no mod holds
    /// `settings.host`.
    pub(crate) fn settings_host_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        if !self.held_by_any_p(Permission::SettingsHost) {
            return;
        }
        let holders: Vec<ModId> = {
            let perms = self.perms.borrow();
            self.running
                .borrow()
                .keys()
                .filter(|id| perms.holds_p(id.as_str(), Permission::SettingsHost))
                .cloned()
                .collect()
        };
        self.menu_flow_step();
        self.dynamic_resolution_follow();
        let rows = self.menu_rows();
        let generation = generation_of(&rows);
        let menu_open = host_sys::settings_connection::menu_open();
        let status = self.status_raw();
        let told = json!({ "generation": generation, "menuOpen": menu_open, "status": status });
        let mut tell = Vec::new();
        {
            let mut sv = self.settings_host.borrow_mut();
            sv.steps = sv.steps.wrapping_add(1);
            // (the menu closed: the page shown is told again at its next open, as the renderer's own page goes with it)
            if !menu_open {
                sv.page_told = None;
            }
            sv.told.retain(|id, _| holders.contains(id));
            for id in &holders {
                if sv.told.get(id) != Some(&told) {
                    sv.told.insert(id.clone(), told.clone());
                    tell.push(id.clone());
                }
            }
        }
        let facts = self.row_facts();
        let pending = self.restart_pending();
        // (taken out while the rows are built: a recording row's state is the service's too)
        let mut push = std::mem::take(&mut self.settings_host.borrow_mut().push);
        let pushed = push.step(generation, &holders, &rows, facts, &pending, |keys| self.rows_raw(keys));
        self.settings_host.borrow_mut().push = push;
        let generation = i64::try_from(generation).unwrap_or(i64::MAX);
        for id in tell {
            if let Some(n) = super::event_number("settingsHost.changed") {
                let status = Json::from_value(&self.status_said(&id, status.clone())).unwrap_or_else(|_| Json::null());
                let payload = SettingsHostChanged { generation, menu_open, status };
                scripts.fire(main, self, n, &payload.to_value(), Some(&id));
            }
        }
        if pushed.is_empty() {
            return;
        }
        let index = RowIndex::of(&rows);
        for (id, list) in pushed {
            let Some(n) = super::event_number("settingsHost.rowsChanged") else { break };
            let said: serde_json::Map<String, J> =
                list.into_iter().map(|(k, j)| (k.clone(), self.said_row(&id, index.text.contains(&k), j))).collect();
            let rows = Json::from_value(&J::Object(said)).unwrap_or_else(|_| Json::null());
            scripts.fire(main, self, n, &SettingsHostRowsChanged { rows }.to_value(), Some(&id));
        }
    }

    /// The status (as [`Self::status_raw`] gives it) in mod `id`'s words: a restart's settings by their labels.
    fn status_said(&self, id: &ModId, mut j: J) -> J {
        let label = |k: &str| match self.service_row(k) {
            _ if k == "mods" => self.text_for(id, "the mods", None),
            // (its `restartLabel` when it has one: Frame generation by's is NVIDIA Streamline's, which Frame generation
            // and the Upscaler change too)
            Some(r) => self.text_for(id, r.native.restart_label.as_deref().unwrap_or(&r.label), None),
            None => k.to_owned(),
        };
        let restart: Vec<String> =
            j["restart"].as_array().map_or_else(Vec::new, |ks| ks.iter().filter_map(J::as_str).map(label).collect());
        j["restart"] = json!(restart);
        j
    }

    /// The renderer's status as `status` gives it, before its words are looked up: `restart` the keys.
    fn status_raw(&self) -> J {
        let st = host_sys::settings_connection::status();
        let mut j = status_json(st.as_ref());
        // (the questions are the game's: the preview's countdown, the restart once the player closed the menu)
        let pending = self.restart_pending();
        let close_asked = st.as_ref().is_some_and(|s| s.close_asked != 0);
        let (question, seconds) = self.settings_host.borrow().flow.question(close_asked, &pending);
        j["question"] = json!(question);
        j["previewSeconds"] = json!(seconds);
        j["restart"] = json!(if question == "restart" { pending } else { Vec::new() });
        // (a mod's permission prompt waits: the menu shows the Mods tab, which draws it, whatever tab was chosen; the
        //  renderer opens the menu for it once, game_mods_state)
        j["prompt"] = json!(self.perms.borrow().menu().waiting() != 0);
        j
    }

    /// The rows of `keys` now, before their words are looked up (null for a key with none).
    fn rows_raw<K: AsRef<str>>(&self, keys: &[K]) -> Vec<J> {
        let index = RowIndex::of(&self.menu_rows());
        let caps = connection::capabilities();
        let status = connection::status();
        let pending = self.restart_pending();
        keys.iter()
            .map(|k| {
                let k = k.as_ref();
                if super::recordings::owns(k) {
                    return self.settings_host.borrow_mut().recordings.state(k).unwrap_or(J::Null);
                }
                let Some(r) = index.placed(k) else { return J::Null };
                let mut j = service_state_json(r, caps.as_ref(), pending.iter().any(|p| p == k));
                self.rules_state(r, &mut j, status.as_ref(), caps.as_ref());
                j
            })
            .collect()
    }

    /// A text of the game's (`{ key, vars }`) in mod `id`'s words (key `""`: nothing).
    fn say(&self, id: &ModId, t: &J) -> String {
        let key = t.get("key").and_then(J::as_str).unwrap_or("");
        let vars = t.get("vars").filter(|v| v.as_array().is_some_and(|a| !a.is_empty()));
        self.text_for(id, key, vars)
    }

    /// Each text of `j` named in `fields` in mod `id`'s words (a list's each).
    fn said(&self, id: &ModId, mut j: J, fields: &[&str]) -> J {
        for f in fields {
            let Some(v) = j.get_mut(*f) else { continue };
            let said = match &*v {
                J::Array(list) => J::Array(list.iter().map(|t| J::String(self.say(id, t))).collect()),
                J::Null => J::Null,
                t => J::String(self.say(id, t)),
            };
            *v = said;
        }
        j
    }

    /// A row's state in mod `id`'s words: a text row's text the player's as typed, a binding's each input's name.
    fn said_row(&self, id: &ModId, typed: bool, mut j: J) -> J {
        if j.is_null() {
            return j;
        }
        let key = j["text"]["key"].as_str().unwrap_or("").to_owned();
        let text = if typed {
            key
        } else if key.contains('\t') {
            key.split('\t').map(|p| self.text_for(id, p, None)).collect::<Vec<_>>().join("\t")
        } else {
            self.say(id, &j["text"])
        };
        j["text"] = J::String(text);
        self.said(id, j, &["hint", "locked", "notes"])
    }
}

impl SettingsHostApi for Services {
    fn state(&self, _cx: &mut CallCx<'_>) -> ApiResult<Json> {
        let why: Option<&str> = None;
        let ops: &[&str] = {
            &[
                "decls",
                "rows",
                "texts",
                "set",
                "press",
                "putText",
                "binding",
                "bindQuestion",
                "bind",
                "status",
                "answer",
            ]
        };
        Json::from_value(&json!({
            "channel": why.is_none(), "why": why, "ops": ops, "generation": generation_of(&self.menu_rows()),
            "menuOpen": host_sys::settings_connection::menu_open(),
            "upscaler": connection::status().and_then(|s| upscaler_id(s.upscaler)),
        }))
    }

    fn decls(&self, cx: &mut CallCx<'_>, keys: &Json, pages: &Json) -> ApiResult<Json> {
        let keys = strings_of(keys, "keys")?;
        let pages = strings_of(pages, "pages")?;
        let rows = self.menu_rows();
        read_count(0, 1);
        let J::Array(list) = read_decls(&rows, &keys, &pages) else { return Err(ApiError::argument("decls")) };
        let decls: Vec<J> = list
            .into_iter()
            .map(|d| self.said(cx.mod_id, d, &["label", "help", "verb", "confirm", "choices"]))
            .collect();
        Json::tree(json!({ "generation": generation_of(&rows), "decls": decls }))
    }

    fn rows(&self, cx: &mut CallCx<'_>, keys: &Json) -> ApiResult<Json> {
        let keys = list_of(keys, "keys")?;
        let keys = keys
            .iter()
            .map(|k| k.as_str().ok_or_else(|| ApiError::argument("keys: each a row's key, a string")))
            .collect::<ApiResult<Vec<&str>>>()?;
        read_count(1, keys.len());
        let rows = self.menu_rows();
        tell_page(&mut self.settings_host.borrow_mut().page_told, &rows, &keys, &|a| {
            let _ = connection::action(a);
        });
        let now = self.rows_raw(&keys);
        // (what it read is watched: `rowsChanged` when one of them really changes)
        self.settings_host.borrow_mut().push.watch(cx.mod_id, generation_of(&rows), &keys, &now);
        let index = RowIndex::of(&rows);
        let typed = |k: &str| index.text.contains(k);
        let out = keys.iter().zip(now).map(|(k, j)| self.said_row(cx.mod_id, typed(k), j)).collect();
        Json::from_value(&J::Array(out))
    }

    fn texts(&self, cx: &mut CallCx<'_>, key: &str, values: &Json) -> ApiResult<Json> {
        let values = list_of(values, "values")?;
        read_count(2, values.len());
        let mut out = Vec::with_capacity(values.len());
        for v in &values {
            let v = int_of(v).ok_or_else(|| ApiError::argument("values: each a whole number"))?;
            let caps = connection::capabilities();
            let t = self.service_row(key).map_or_else(
                || text_json(""),
                |r| self.rules_text(&r, i64::from(v)).unwrap_or_else(|| service_text(&r, i64::from(v), caps.as_ref())),
            );
            out.push(J::String(self.say(cx.mod_id, &t)));
        }
        Json::from_value(&J::Array(out))
    }

    fn set(&self, _cx: &mut CallCx<'_>, key: &str, value: i64, promise: Promise) -> ApiResult<()> {
        let Ok(v) = i32::try_from(value) else {
            promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value."));
            return Ok(());
        };
        // (a binding's slot is bind's, never a set's: its bits would name a slot. Only a binding's: another row's
        // value may be negative, as the Frame rate cap's -1)
        if !set_takes(self.is_binding(key), v) {
            return Err(ApiError::argument(format!("value {value}: a binding's inputs are bound with bind()")));
        }
        // (a value shown only, or past the row's top here: no step of it reaches it)
        if self.service_row(key).is_some_and(|r| !pickable(&r, i64::from(v))) {
            promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value."));
            return Ok(());
        }
        // (a game row its mod locked takes no change, also through the renderer's mirror of it)
        if let Some(row) = self.service_row(key).filter(|r| !r.locked.is_empty()) {
            promise.reject(locked(&row));
            return Ok(());
        }
        if key == "output_res"
            && let Some((w, h)) = self.service_row(key).and_then(|r| size_of_value(&r, i64::from(v)))
            && self.preview_asked(Target::Row(v), &format!("{w}x{h}"))
        {
            promise.resolve(Value::Bool(true));
            return Ok(());
        }
        if key == DYNAMIC_RESOLUTION
            && let Some(at) = self.hosts().at_start
            && at.set_dynamic_resolution(v != 0)
        {
            // (a change of a scaling row of the preset's: the Quality preset is Custom from now on)
            let _ = self.set_service("quality_preset", 0);
            self.dynamic_resolution_follow();
            promise.resolve(Value::Bool(true));
        } else if self.set_service(key, i64::from(v)) {
            promise.resolve(Value::Bool(true));
        } else if self.service_row(key).is_some() {
            promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value."));
        } else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu has no row \"{key}\".")));
        }
        Ok(())
    }

    fn press(&self, _cx: &mut CallCx<'_>, key: &str, promise: Promise) -> ApiResult<()> {
        let lock = self.service_row(key).filter(|r| !r.locked.is_empty());
        if let Some(row) = lock {
            promise.reject(locked(&row));
        } else if super::recordings::owns(key) {
            let drift = self.service_row("drift_correction").map_or(1, |r| match r.value {
                SettingValue::Int(i) => i,
                _ => 1,
            });
            self.settings_host.borrow_mut().recordings.press(key, super::recordings::sync_of(drift));
            promise.resolve(Value::Bool(true));
        } else if key == "weak_laptop" && self.hosts().at_start.is_some_and(|a| a.weak_laptop()) {
            // (Set up for a weak laptop: the game's rules, a preset of its own, engine_rules weak_laptop_lines)
            promise.resolve(Value::Bool(true));
        } else if let Some((row, button)) = self
            .service_row(key)
            .filter(|r| matches!(r.kind, SettingKind::Binding { .. }))
            .and_then(|r| Some((r, hb::button_of(key)?)))
        {
            // (a binding's Reset: the host's, not the renderer's (its MENU_PRESS has none: unknown_row): its inputs, and
            // its Toggle (its own setting), back to their defaults)
            hb::reset(button);
            self.settings.borrow().menu().set(&row.mod_id, &row.key, row.default.clone());
            self.binds_moved();
            promise.resolve(Value::Bool(true));
        } else if connection::action(connection::Action::Press(key)) == 1 {
            // (the renderer's buttons: its MENU_PRESS table)
            promise.resolve(Value::Bool(true));
        } else if let Some(row) = self.service_row(key).filter(|r| r.kind == SettingKind::Button) {
            self.settings.borrow().menu().set(&row.mod_id, &row.key, SettingValue::None);
            promise.resolve(Value::Bool(true));
        } else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu took no press of \"{key}\".")));
        }
        Ok(())
    }

    fn put_text(&self, _cx: &mut CallCx<'_>, key: &str, text: &str, promise: Promise) -> ApiResult<()> {
        if text.len() > TEXT_MAX {
            return Err(ApiError::argument(format!("text: {} bytes, at most {TEXT_MAX}", text.len())));
        }
        if key == "custom_output_size"
            && let Err(why) = crate::settings::output_text_line(text)
        {
            // (a size the field does not take: why, as its line said it)
            promise.reject(ApiError::settings_host("off_step", why));
        } else if (key == "custom_output_size" && self.preview_asked(Target::Field(text.to_owned()), text))
            || self.put_service(key, text)
        {
            promise.resolve(Value::Bool(true));
        } else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu took no text of \"{key}\".")));
        }
        Ok(())
    }

    fn status(&self, cx: &mut CallCx<'_>) -> ApiResult<Json> {
        Json::from_value(&self.status_said(cx.mod_id, self.status_raw()))
    }

    fn answer(&self, _cx: &mut CallCx<'_>, yes: bool, promise: Promise) -> ApiResult<()> {
        let pending = self.restart_pending();
        let close_asked = host_sys::settings_connection::status().is_some_and(|s| s.close_asked != 0);
        let effect = self.settings_host.borrow_mut().flow.answer(yes, close_asked, &pending);
        let taken = effect.is_some();
        if let Some(e) = effect {
            self.menu_effect(e);
        }
        promise.resolve(Value::Bool(taken));
        Ok(())
    }

    fn binding(&self, cx: &mut CallCx<'_>, key: &str) -> ApiResult<Json> {
        let Some(button) = hb::button_of(key) else { return Ok(Json::null()) };
        let mut b = binding_json(self.service_row(key).as_ref(), button, self.prompt_face());
        b = self.said(cx.mod_id, b, &["pad", "keys", "toggle"]);
        if let Some(inputs) = b["inputs"].as_array_mut() {
            for i in inputs {
                i["name"] = J::String(self.say(cx.mod_id, &i["name"]));
            }
        }
        Json::from_value(&b)
    }

    fn bind_question(&self, cx: &mut CallCx<'_>, key: &str, slot: i64, input: &Json) -> ApiResult<String> {
        let (slot, code) = input_code(slot, input)?;
        let Some(button) = hb::button_of(key) else { return Ok(String::new()) };
        Ok(self.say(cx.mod_id, &binding_question(button, slot, code, self.prompt_face())))
    }

    fn bind(
        &self,
        _cx: &mut CallCx<'_>,
        key: &str,
        slot: i64,
        input: &Json,
        swap: bool,
        promise: Promise,
    ) -> ApiResult<()> {
        let (slot, code) = input_code(slot, input)?;
        if slot == bind::TOGGLE {
            // (a control's Toggle is its bind_* setting)
            if self.set_service(key, i64::from(code.unwrap_or(0) != 0)) {
                promise.resolve(Value::Bool(true));
            } else {
                promise.reject(ApiError::settings_host("unknown_row", format!("The menu has no row \"{key}\".")));
            }
            return Ok(());
        }
        let Some(button) = hb::button_of(key) else {
            promise.reject(ApiError::settings_host("unknown_row", format!("The menu has no row \"{key}\".")));
            return Ok(());
        };
        let (set, at) = if bind::PAD.contains(&slot) { (hb::Set::Pad, slot) } else { (hb::Set::Key, slot - 2) };
        if set == hb::Set::Pad && !hb::has_pad(button) {
            promise.reject(ApiError::settings_host("off_step", "No step of this setting reaches that value."));
            return Ok(());
        }
        match hb::bind(set, button, i32::from(at), code.map(i32::from), swap) {
            hb::Bound::Done => {
                self.binds_moved();
                promise.resolve(Value::Bool(true));
            }
            hb::Bound::Taken => settle_set(-3, key, promise),
            hb::Bound::Refused => settle_set(-2, key, promise),
        }
        Ok(())
    }
}

impl Services {
    /// The host's controls changed (a bind, a swap, a binding's Reset): every binding's row is built again, and the
    /// controls' lines and the Layout preset are written as the host now holds them.
    fn binds_moved(&self) {
        let mut sv = self.settings_host.borrow_mut();
        sv.binds = sv.binds.wrapping_add(1);
        drop(sv);
        if let Some(a) = self.hosts().at_start {
            a.controls_changed();
        }
    }
}

/// Whether a `set` of `v` is one (a binding's input is `bind`'s alone, its slot bits never a set's value).
fn set_takes(binding: bool, v: i32) -> bool {
    !(binding && v & (bind::ASK | bind::SWAP) != 0)
}

/// The page the menu shows told to the renderer (`Action::Page`) when it moved: the page of the first placed row among
/// the keys `rows` read (the menu reads a page's rows as it shows it; a key of no row, the Play recording page's, says
/// nothing). The renderer runs the microphone test while it is Audio (menu_on_tab).
fn tell_page(told: &mut Option<String>, rows: &[MenuRow], keys: &[&str], act: &dyn Fn(connection::Action<'_>)) {
    let page = keys.iter().find_map(|k| rows.iter().find(|r| r.key == *k && placed(r) && !r.section.tab.is_empty()));
    let Some(page) = page.map(|r| r.section.tab.as_ref()) else { return };
    if told.as_deref() != Some(page) {
        act(connection::Action::Page(page));
        *told = Some(page.to_owned());
    }
}

/// Restart now, in the old order: nothing lost. The options file written and the pipeline cache saved whole, then the
/// renderer's Restart pressed (the window closes, the game starts again).
fn restart_now(save_options: &dyn Fn(), act: &dyn Fn(connection::Action<'_>)) {
    save_options();
    act(connection::Action::SaveCache);
    act(connection::Action::Press("restart"));
}

#[cfg(test)]
mod tests {
    #[test]
    fn restart_now_saves_before_it_restarts() {
        use std::cell::RefCell;
        let log = RefCell::new(Vec::new());
        restart_now(&|| log.borrow_mut().push("options".to_owned()), &|a| log.borrow_mut().push(format!("{a:?}")));
        assert_eq!(*log.borrow(), ["options", "SaveCache", "Press(\"restart\")"], "the saves first, then the restart");
    }

    #[test]
    fn the_rows_read_tell_the_renderer_the_page_shown() {
        use std::cell::RefCell;
        let row = |key: &str, tab: &str| MenuRow {
            mod_id: "system/audio".into(),
            key: key.into(),
            label: key.into(),
            help: String::new(),
            kind: SettingKind::Button,
            section: crate::settings::Section {
                tab: tab.to_owned().into(),
                heading: "".into(),
                order: 0,
                after: None,
                before: None,
            },
            restart: false,
            preset_exempt: true,
            value: SettingValue::None,
            text: String::new(),
            format: crate::settings::Format::PLAIN,
            default: SettingValue::None,
            shown: true,
            locked: String::new(),
            native: crate::settings::NativeUse::default(),
        };
        let rows = [row("test_microphone", "audio"), row("vsync", "graphics"), row("fov", "mods")];
        let log = RefCell::new(Vec::new());
        let act = |a: connection::Action<'_>| log.borrow_mut().push(format!("{a:?}"));
        let mut told = None;
        tell_page(&mut told, &rows, &["@question", "test_microphone"], &act);
        tell_page(&mut told, &rows, &["test_microphone"], &act);
        tell_page(&mut told, &rows, &["fov", "recording_1"], &act);
        tell_page(&mut told, &rows, &["vsync"], &act);
        assert_eq!(
            *log.borrow(),
            ["Page(\"audio\")", "Page(\"graphics\")"],
            "Audio told once (the mic test runs there: menu_on_tab), nothing for keys of no placed row, then Graphics"
        );
    }

    #[test]
    fn a_negative_value_is_a_rows_and_a_slots_bits_only_a_bindings() {
        assert!(set_takes(false, -1), "the Frame rate cap's Uncapped, -1: a choice's value, not a binding's slot");
        assert!(set_takes(false, 6));
        assert!(!set_takes(true, -1), "a binding's set with the slot bits is bind's");
        assert!(!set_takes(true, bind::ASK | 3));
        assert!(set_takes(true, 3));
    }

    use super::*;

    /// A mod's permission prompt waiting is in the status (`prompt`): the menu shows the Mods tab, which draws it, while
    /// it waits. Without it the menu opened for a prompt on whatever tab was chosen, with nothing to answer, and opened
    /// again at once when closed: stuck open.
    #[test]
    fn a_waiting_permission_prompt_is_in_the_status() {
        host_sys::fake::reset();
        let s = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        assert_eq!(s.status_raw()["prompt"], json!(false), "none waits");
        let m = crate::manifest::parse(
            br#"{"id":"a/b","name":"B","version":"1.0.0","api":"0.3","runtime":"js","entry":"m.js","permissions":["ui.hud"]}"#,
            crate::manifest::Reader::Player,
        )
        .unwrap();
        {
            let mut p = s.perms.borrow_mut();
            p.set_prompts_drawn(true);
            p.prompt_start(&m, vec![crate::manifest::ManifestPermission::parse("ui.hud").unwrap()], false);
        }
        assert_eq!(s.status_raw()["prompt"], json!(true), "one waits");
        let serial = s.perms.borrow().menu().waiting();
        s.perms.borrow().answer(serial, true);
        assert_eq!(s.status_raw()["prompt"], json!(false), "answered");
    }

    /// The texts a mod reads are its words: each looked up (a key its strings lack is itself, filled), a binding's
    /// inputs each, a text row's the player's as typed.
    #[test]
    fn the_texts_read_are_the_mods_words() {
        host_sys::fake::reset();
        let s = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        let id = ModId::new("system/menu");
        let row =
            |text: J| json!({ "value": 0, "text": text, "hint": text_json(""), "locked": text_json("Locked here") });
        let r = s.said_row(&id, false, row(json!({ "key": "%ux%u", "vars": [1920, 1080] })));
        assert_eq!(r["text"], "1920x1080");
        assert_eq!(r["hint"], "");
        assert_eq!(r["locked"], "Locked here");
        assert_eq!(s.said_row(&id, false, row(text_json("A\tF7")))["text"], "A\tF7");
        assert_eq!(s.said_row(&id, true, row(text_json("%d typed")))["text"], "%d typed");
        assert_eq!(s.said_row(&id, false, J::Null), J::Null);
        let d = s.said(
            &id,
            json!({ "label": text_json("VSync"), "choices": [text_json("Off"), name_json("HDMI-1")],
            "verb": text_json("") }),
            &["label", "choices", "verb"],
        );
        assert_eq!(d, json!({ "label": "VSync", "choices": ["Off", "HDMI-1"], "verb": "" }));
    }

    /// A pushed row is worded for each mod that watches it in its own strings (`rowsChanged` as `rows` gives it).
    #[test]
    fn two_mods_each_get_their_own_words() {
        host_sys::fake::reset();
        let s = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        let (menu, other) = (ModId::new("system/menu"), ModId::new("system/overlay"));
        s.word_for_tests(&menu, "Off", "Aus");
        let row = json!({ "value": 0, "text": text_json("Off"), "hint": text_json(""), "locked": text_json("") });
        assert_eq!(s.said_row(&menu, false, row.clone())["text"], "Aus");
        assert_eq!(s.said_row(&other, false, row)["text"], "Off");
    }

    #[test]
    fn a_binding_input_is_its_slots_code() {
        let j = |t: &str| Json::parse(t).expect("json");
        assert_eq!(input_code(0, &j("5")).expect("pad"), (0, Some(5)));
        assert_eq!(input_code(2, &j("null")).expect("clear"), (2, None));
        assert_eq!(input_code(4, &j("true")).expect("toggle"), (4, Some(1)));
        assert!(input_code(2, &j("5")).is_err(), "a key by its name");
        assert!(input_code(0, &j("\"F7\"")).is_err(), "a pad's input by its code");
        assert!(input_code(5, &j("1")).is_err(), "no slot 5");
        assert!(input_code(0, &j("65535")).is_err(), "the clear code is null's");
    }

    /// A choice of the graphics area's, as the settings service gives its row.
    fn choice(key: &str, own: &[&'static str], list: Option<&str>, value: i64) -> MenuRow {
        MenuRow {
            mod_id: "system/graphics".into(),
            key: key.into(),
            label: key.into(),
            help: String::new(),
            kind: SettingKind::Choice { choices: own.to_vec().into(), hints: Vec::new().into() },
            section: crate::settings::Section {
                tab: "graphics".into(),
                heading: "".into(),
                order: 0,
                after: None,
                before: None,
            },
            restart: true,
            preset_exempt: true,
            value: SettingValue::Int(value),
            text: String::new(),
            format: crate::settings::Format::PLAIN,
            default: SettingValue::Int(0),
            shown: true,
            locked: String::new(),
            native: crate::settings::NativeUse { choices_from: list.map(str::to_owned), ..Default::default() },
        }
    }

    #[test]
    fn a_row_declared_again_with_another_format_or_default_moves_the_generation_on() {
        let first = choice("upscale_sharpness", &["Off", "On"], None, 0);
        let (mut unit, mut scale, mut default) = (first.clone(), first.clone(), first.clone());
        unit.format = crate::settings::Format::PERCENT;
        scale.format.scale = Some(0.1);
        default.default = SettingValue::Int(1);
        // (each list kept alive to the end: the generation is kept by the list's address, as the service swaps it)
        let lists: Vec<Vec<MenuRow>> = [first, unit, scale, default].into_iter().map(|r| vec![r]).collect();
        let g: Vec<u64> = lists.iter().map(|l| generation_of(l)).collect();
        assert_ne!(g[1], g[0], "another unit: the page laid out again");
        assert_ne!(g[2], g[0], "another display scale");
        assert_ne!(g[3], g[0], "another default");
    }

    #[test]
    fn a_choices_list_and_its_texts_are_this_pcs() {
        let mut caps = LsCapabilities { n_sizes: 2, n_locked: 1, ..LsCapabilities::default() };
        caps.sizes[0] = host_sys::settings_connection::LsSize {
            w: 2560,
            h: 1440,
            picture_w: 3440,
            picture_h: 1440,
            ..Default::default()
        };
        caps.sizes[1] = host_sys::settings_connection::LsSize { w: 3840, h: 2160, native: 1, ..Default::default() };
        caps.locked[0].key[..10].copy_from_slice(b"output_res");
        caps.locked[0].why[..4].copy_from_slice(b"Busy");
        let r = choice("output_res", &["Game's (2048x1152)"], Some("outputSizes"), 2);
        let d = service_decl_json(&r, Some(&caps));
        assert_eq!((d["lo"].clone(), d["hi"].clone()), (json!(0), json!(2)), "its own, then the PC's two");
        assert_eq!(d["choices"][1], json!({ "key": "%ux%u", "vars": [3440, 1440] }), "the picture it makes");
        assert_eq!(d["choices"][2], json!({ "key": "%ux%u (native)", "vars": [3840, 2160] }));
        let st = service_state_json(&r, Some(&caps), true);
        assert_eq!(st["text"], d["choices"][2]);
        assert_eq!(st["locked"], text_json("Busy"), "locked here, as the renderer says why");
        assert_eq!(st["hint"], text_json("Takes effect after a restart"));
        assert_eq!(service_value(&r, 3), None, "past the list");
        let none = service_decl_json(&r, None);
        assert_eq!(none["hi"], 0, "no capabilities yet: its own choice alone");
    }

    #[test]
    fn the_menus_language_moves_the_generation_on() {
        use host_sys::settings_connection::{LsRendererStatus, fake_set};
        let lang = |code: &str| {
            let mut st = LsRendererStatus::default();
            st.menu_lang[..code.len()].copy_from_slice(code.as_bytes());
            fake_set(None, Some(st));
        };
        lang("en");
        let en = generation_of(&[]);
        assert_eq!(generation_of(&[]), en, "the same while nothing changed");
        lang("fr");
        let fr = generation_of(&[]);
        assert_ne!(fr, en, "another language: the menu's texts made again");
        assert!(fr < 1 << 53, "a number JavaScript holds exactly");
        lang("en");
        assert_eq!(generation_of(&[]), en, "back to English");
        fake_set(None, None);
    }

    #[test]
    fn a_custom_output_size_is_checked_as_its_field_did() {
        use crate::settings::output_text_line as line;
        assert_eq!(line(""), Ok("0x0".to_owned()), "emptied: the game's own");
        assert_eq!(line(" 3443x1441 "), Ok("3440x1440".to_owned()), "each rounded down to a multiple of 8");
        assert!(line("3440").is_err(), "no height");
        assert!(line("600x400").is_err(), "too small");
        assert!(line("1000x1000").is_err(), "squarer than 5:4");
        assert!(line("5760x1080").is_ok() && line("5768x1080").is_err(), "48:9 at most");
    }

    #[test]
    fn a_choice_this_pc_cannot_run_is_listed_only_while_it_is_the_value() {
        let mut r = choice("dlss", &["Game's own", "NVIDIA DLSS", "NVIDIA DLAA", "AMD FSR 3.1"], None, 0);
        r.native.choice_needs = vec![String::new(), "dlss".into(), "dlaa".into(), "fsr3".into()];
        r.native.shown_order = vec![0, 3, 2, 1];
        let at = |c: &str| host_sys::settings_connection::CAP_NAMES.iter().position(|n| *n == c).unwrap();
        let caps = LsCapabilities { has: 1 << at("fsr3"), ..LsCapabilities::default() };
        let d = service_decl_json(&r, Some(&caps));
        assert_eq!(d["notPickable"], json!([1, 2]), "DLSS and DLAA do not run here: not offered");
        assert_eq!(d["choices"].as_array().map(Vec::len), Some(4), "the values keep their numbers");
        assert_eq!(d["shownOrder"], json!([0, 3, 2, 1]), "its list's order, by value");
        assert_eq!(service_decl_json(&r, None)["notPickable"], json!([]), "no capabilities yet: every one offered");
        // (a saved DLSS on a PC without it: still the value, shown by its name)
        r.value = SettingValue::Int(1);
        assert_eq!(service_state_json(&r, Some(&caps), false)["text"], text_json("NVIDIA DLSS"));
    }

    #[test]
    fn frame_generation_target_filters_stops_and_labels_display_hz() {
        let mut r = choice("frame_generation_target", &["Display Hz", "60", "72", "90", "120"], None, 4);
        r.native.choice_top = Some("displayHzTarget".into());

        // Unknown refresh: all stops remain visible and Display Hz has no (N) suffix.
        let d0 = service_decl_json(&r, Some(&LsCapabilities::default()));
        assert_eq!((d0["lo"].clone(), d0["hi"].clone()), (json!(0), json!(4)));
        assert_eq!(d0["choices"][0], text_json("Display Hz"));

        // 60 Hz display: stops above 60 are hidden (hi == 1), Display Hz shows "(60)",
        // and a saved INI value of 4 (120 FPS) is preserved without mutation.
        let caps60 = LsCapabilities { refresh_mhz: 60_000, ..LsCapabilities::default() };
        let d60 = service_decl_json(&r, Some(&caps60));
        assert_eq!((d60["lo"].clone(), d60["hi"].clone()), (json!(0), json!(1)));
        assert_eq!(d60["choices"][0], json!({ "key": "%s (%d)", "vars": [text_json("Display Hz"), 60] }));
        assert_eq!(service_state_json(&r, Some(&caps60), false)["value"], json!(4));

        // 90 Hz and 119.98 Hz (~120 Hz) displays expose stops up to 90 and 120 respectively.
        let caps90 = LsCapabilities { refresh_mhz: 90_000, ..LsCapabilities::default() };
        let d90 = service_decl_json(&r, Some(&caps90));
        assert_eq!(d90["hi"], json!(3));
        assert_eq!(d90["choices"][0], json!({ "key": "%s (%d)", "vars": [text_json("Display Hz"), 90] }));

        let caps120 = LsCapabilities { refresh_mhz: 119_980, ..LsCapabilities::default() };
        let d120 = service_decl_json(&r, Some(&caps120));
        assert_eq!(d120["hi"], json!(4));
        assert_eq!(d120["choices"][0], json!({ "key": "%s (%d)", "vars": [text_json("Display Hz"), 120] }));
    }

    #[test]
    fn frame_rate_cap_first_offset_feeds_framegen_hints() {
        use crate::manifest::{Reader, Version, parse_toml};
        use crate::settings::decl::{SettingDecl, decl_of};
        use crate::settings::when::Names;

        host_sys::fake::reset();
        let main = game_sites::MainThread::for_tests();
        let path = format!("{}/../../mods/graphics/mod.toml", env!("CARGO_MANIFEST_DIR"));
        let man = parse_toml(&std::fs::read(path).expect("graphics mod.toml"), Reader::System).expect("parse");
        let decls: Vec<SettingDecl> = man.settings.iter().map(decl_of).collect();
        let services = Services::for_tests(Arc::new(crate::disk::MemDisk::new()));
        services.settings.borrow_mut().declare_native("system/graphics", Version::new(1, 0, 0), &decls);
        // Switch frame_generation to Auto (choice index 1); leave frame_rate_cap at its mod.toml default (choice index 2 = "60 (the console's)", first = -2 -> INI 0).
        services.settings.borrow().menu().set("system/graphics", "frame_generation", SettingValue::Int(1));
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);

        let caps120 = LsCapabilities { refresh_mhz: 120_000, ..LsCapabilities::default() };
        let status = connection::LsRendererStatus::default();
        let (cap_val, hint) = services.with_facts(1, J::Null, false, Some(&status), Some(&caps120), |ctx| {
            (ctx.get("frame_rate_cap"), ctx.text("framegen.uxHint"))
        });
        assert_eq!(
            cap_val,
            Some(crate::settings::when::Val::Int(0)),
            "default choice index 2 + first (-2) = INI 0 (60 FPS)"
        );
        assert_eq!(
            hint,
            Some(json!({
                "key": "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS.",
                "vars": [60, 120, 2, 2, 60]
            }))
        );

        // Choice index 0 ("45", first = -2 -> INI -2) resolves to 45 FPS and triggers the uneven-pacing warning.
        services.settings.borrow().menu().set("system/graphics", "frame_rate_cap", SettingValue::Int(0));
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        let (cap_45, warn) = services.with_facts(1, J::Null, false, Some(&status), Some(&caps120), |ctx| {
            (ctx.get("frame_rate_cap"), ctx.text("framegen.uxHint"))
        });
        assert_eq!(cap_45, Some(crate::settings::when::Val::Int(-2)));
        assert_eq!(
            warn,
            Some(json!({
                "key": "! %d -> %d FPS: uneven pacing, so motion can look less smooth. For %d FPS, try a %s FPS game cap, or change Visual FPS target.",
                "vars": [45, 120, 120, "30, 40, 60"]
            }))
        );

        // Choice index 9 ("Custom", first = -2 -> INI 7) reads frame_rate_cap_custom (40 FPS -> 40 -> 120 FPS 3x).
        services.settings.borrow().menu().set("system/graphics", "frame_rate_cap", SettingValue::Int(9));
        services.settings.borrow().menu().set("system/graphics", "frame_rate_cap_custom", SettingValue::Int(40));
        services.settings.borrow_mut().fire(&main, &mut services.storage.borrow_mut(), &[]);
        let (cap_custom, hint_40) = services.with_facts(1, J::Null, false, Some(&status), Some(&caps120), |ctx| {
            (ctx.get("frame_rate_cap"), ctx.text("framegen.capHint"))
        });
        assert_eq!(cap_custom, Some(crate::settings::when::Val::Int(7)));
        assert_eq!(
            hint_40,
            Some(json!({
                "key": "> %d -> %d FPS (%dx): even pacing. Fixed %dx gives lower input delay if your PC holds %d FPS.",
                "vars": [40, 120, 3, 3, 40]
            }))
        );
    }

    #[test]
    fn a_row_a_capability_hides_is_not_shown() {
        let mut r = choice("nvidia_reflex", &["Off", "On"], None, 0);
        r.native.needs = Some("reflex".into());
        assert_eq!(service_state_json(&r, None, false)["shown"], false);
        let caps = LsCapabilities { has: 1 << 12, ..LsCapabilities::default() };
        assert_eq!(service_state_json(&r, Some(&caps), false)["shown"], true, "Reflex here");
    }

    #[test]
    fn a_game_rows_scale_and_lock_reach_the_menu() {
        let r = MenuRow {
            mod_id: "system/grass".into(),
            key: "sim_turf_fade_start".into(),
            label: "Fade start".into(),
            help: String::new(),
            kind: SettingKind::Slider { lo: 0, hi: 649, step: 1 },
            section: crate::settings::Section {
                tab: "sim_turf_settings".into(),
                heading: "".into(),
                order: 20,
                after: None,
                before: None,
            },
            restart: false,
            preset_exempt: true,
            value: SettingValue::Int(64),
            text: "6.4m".into(),
            format: crate::settings::Format { unit: "m".into(), default_text: None, scale: Some(0.1) },
            default: SettingValue::Int(0),
            shown: true,
            locked: "Visit an area with simulated turf to tune it.".into(),
            native: crate::settings::NativeUse::default(),
        };
        let d = service_decl_json(&r, None);
        assert_eq!(d["displayScale"], json!(0.1));
        assert_eq!(d["unit"], "m");
        let s = service_state_json(&r, None, false);
        assert_eq!(s["locked"], json!({ "key": "Visit an area with simulated turf to tune it.", "vars": [] }));
        assert_eq!(s["value"], 64, "the value unscaled");
        assert_eq!(service_text(&r, 125, None), text_json("12.5m"), "a value's text scaled");
        let plain = MenuRow { format: crate::settings::Format::PLAIN, locked: String::new(), ..r };
        assert_eq!(service_decl_json(&plain, None)["displayScale"], J::Null);
        assert_eq!(service_state_json(&plain, None, false)["locked"], json!({ "key": "", "vars": [] }));
    }

    #[test]
    fn a_bindings_inputs_and_question_are_the_hosts() {
        use host_sys::bindings::fake;
        host_sys::fake::reset();
        let a = hb::button_of("bind_a").expect("a control");
        let b = hb::button_of("bind_b").expect("a control");
        fake::bind(hb::Set::Pad, a, 0, 1);
        fake::bind(hb::Set::Key, a, 0, 0x76);
        fake::bind(hb::Set::Key, b, 0, 0x20);
        let r = MenuRow {
            mod_id: "system/controls".into(),
            key: "bind_a".into(),
            label: "A".into(),
            help: String::new(),
            kind: SettingKind::Binding { pad: true, toggle: true },
            section: crate::settings::Section {
                tab: "controls_page".into(),
                heading: "bindings".into(),
                order: 10,
                after: None,
                before: None,
            },
            restart: false,
            preset_exempt: true,
            value: SettingValue::Bool(true),
            text: "On".into(),
            format: crate::settings::Format::PLAIN,
            default: SettingValue::Bool(false),
            shown: true,
            locked: String::new(),
            native: crate::settings::NativeUse::default(),
        };
        let j = binding_json(Some(&r), a, 0);
        assert_eq!(j["pad"][0], json!({ "key": "A", "vars": [] }), "the Switch's names");
        assert_eq!(j["pad"][1], json!({ "key": "None", "vars": [] }));
        assert_eq!(j["keys"][0], json!({ "key": "F7", "vars": [] }));
        assert_eq!(j["keys"][1], json!({ "key": "None", "vars": [] }));
        assert_eq!(j["toggle"], json!({ "key": "On", "vars": [] }));
        assert_eq!(j["isDefault"], false, "its toggle is not its default");
        assert_eq!(j["inputs"].as_array().map(Vec::len), Some(22), "None, then the gamepad's 21");
        assert_eq!(j["inputs"][0], json!({ "code": null, "name": { "key": "None", "vars": [] } }), "None unbinds");
        assert_eq!(j["inputs"][0]["name"], j["pad"][1], "an unbound slot shows None, not the first button");
        let q = binding_question(a, bind::KEY[1], Some(0x20), 0);
        assert_eq!(
            q,
            json!({ "key": "%s is used by %s.", "vars": [{ "key": "Space", "vars": [] },
            { "key": "%s", "vars": [{ "key": "B", "vars": [] }] }] })
        );
        assert_eq!(binding_question(a, bind::KEY[1], Some(0x41), 0)["key"], "", "no other control uses it");
        assert_eq!(binding_text(a, 0), "A\tNone\tF7\tNone", "the row's text: its inputs, tab-separated");
        assert_eq!(
            binding_json(None, hb::SPRINT, 0)["toggle"],
            json!({ "key": "On", "vars": [] }),
            "Sprint's, by default"
        );
    }
}
