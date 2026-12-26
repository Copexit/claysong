//! The engine's side of Claysong's own registries (Modding API spec 9.8, "Built-in registry"): the lists mods share
//! through `claysong/mods` (`together.rs`), read and resolved by the game.
//!
//! - `keybinds`: every running mod's keybind settings (and its debug page's key, and a native system mod's keybind
//!   settings, which the game's settings menu sets), with the entries mods add for keys bound another way, are one list
//!   (the renderer adds Claysong's own keys to the page, and their clashes with these); two that share a key or a controller chord clash, and the Mods tab's Keybinds
//!   page shows them, each rebound in place when it is a setting ([`KeyBinding`]).
//! - `commands`: named commands with typed arguments, one command palette (the Mods tab's Commands page): the player's
//!   choice is checked against the command's arguments and delivered to its mod at the next together step, as
//!   `command(entry, run)` of `claysong/mods` hears it ([`Command`]).
//! - `hud`: each mod's HUD roots, which the player moves to another region of the screen or hides (the Mods tab's HUD
//!   page): kept in the mod's store (`$hudLayout`) and applied as the UI's snapshot is built ([`HudPlace`]). An entry
//!   names a root for the page (`{ id, label }`).
//! - `markers`: points in the world, one marker layer: drawn by the world layer as a ring and a label
//!   ([`Services::markers_step`], whose shapes `gfx.rs` publishes with the mods' own) and listed to any minimap that reads the
//!   registry.
//! - `items`, `locations`, `actors`: tables mods read through the registry itself; the engine draws nothing of them.
//!
//! A malformed entry of a built-in registry is left out of what the game resolves (and counted on the pages): a mod
//! that adds one still sees it in `list()`, as any other mod's entry.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use game_sites::MainThread;
use serde_json::Value as J;

use crate::bindings::Permission;
use crate::call::ModId;
use crate::manifest::setting::{SettingType, key_ok};
use crate::script::ScriptHost;
use crate::settings::service::DEBUG_KEY;
use crate::value::{Json, Value};

use super::Services;
use super::host::{WorldDraw, WorldDrawShape};
use super::together::local_ok;

/// A command's arguments, at most.
pub const COMMAND_ARGS: usize = 8;
/// A label's bytes (a command's, an argument's, a binding's, a HUD root's), at most.
pub const LABEL_BYTES: usize = 64;
/// A command's help, at most bytes.
pub const HELP_BYTES: usize = 256;
/// A choice argument's options, at most.
pub const ARG_OPTIONS: usize = 16;
/// A text argument's value, at most bytes.
pub const ARG_TEXT_BYTES: usize = 256;
/// Commands waiting for the next together step, all mods together; more are dropped.
pub const COMMANDS_QUEUED: usize = 16;
/// A marker's label, at most bytes.
pub const MARKER_LABEL_BYTES: usize = 64;
/// Markers drawn, all mods together (the first in load order).
pub const MARKERS_DRAWN: usize = 256;
/// A HUD layout's text in the mod's store, at most bytes.
pub const HUD_LAYOUT_BYTES: usize = 4096;
/// A marker is not drawn past this many metres from the eye.
const MARKER_FAR: f32 = 150.0;

// ---- keybinds

/// One key or chord bound to a mod's action, as the Keybinds page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBinding {
    /// The mod's id.
    pub mod_id: String,
    /// Its keybind setting's id (`setting`), or its registry entry's `id`.
    pub action: String,
    /// What it does.
    pub label: String,
    /// The key (`None`: none).
    pub key: Option<String>,
    /// The controller's button or chord (`None`: none).
    pub pad: Option<String>,
    /// A keybind setting of the mod's: the page rebinds it (the mod's setting, by `action`).
    pub setting: bool,
    /// The bindings it clashes with, by their place in the list.
    pub clashes: Vec<usize>,
}

/// A chord's buttons, lower case, sorted, each once (`"l+rs"` and `"RS+L"` are one chord), a keybind setting's names
/// of the Switch's labels taken as `PadButton`'s (`"LStick"` is `ls`, `"Up"` is `dpadUp`): `None` for an empty one.
#[must_use]
pub fn chord(p: &str) -> Option<Vec<String>> {
    let name = |s: &str| {
        let s = s.trim().to_ascii_lowercase();
        match s.as_str() {
            "lstick" => "ls".to_owned(),
            "rstick" => "rs".to_owned(),
            "up" | "down" | "left" | "right" => format!("dpad{s}"),
            _ => s,
        }
    };
    let mut b: Vec<String> = p.split('+').map(name).filter(|s| !s.is_empty()).collect();
    b.sort();
    b.dedup();
    (!b.is_empty()).then_some(b)
}

/// Each binding's clashes found: another binding with the same key (any case), or the same chord.
pub fn find_clashes(list: &mut [KeyBinding]) {
    let keys: Vec<Option<String>> = list.iter().map(|b| b.key.as_ref().map(|k| k.to_ascii_lowercase())).collect();
    let chords: Vec<Option<Vec<String>>> = list.iter().map(|b| b.pad.as_deref().and_then(chord)).collect();
    for i in 0..list.len() {
        let mut c = Vec::new();
        for j in 0..list.len() {
            let same_key = keys[i].is_some() && keys[i] == keys[j];
            let same_pad = chords[i].is_some() && chords[i] == chords[j];
            if i != j && (same_key || same_pad) {
                c.push(j);
            }
        }
        list[i].clashes = c;
    }
}

/// A `keybinds` entry: `{ id, label, key?, pad? }` (a key's name as a keybind setting's, a chord of button names).
fn binding_of(mod_id: &str, e: &J) -> Option<KeyBinding> {
    let o = e.as_object()?;
    if o.keys().any(|k| !matches!(k.as_str(), "id" | "label" | "key" | "pad")) {
        return None;
    }
    let id = o.get("id")?.as_str().filter(|s| local_ok(s))?;
    let label = label_of(o.get("label"))?;
    let key = match o.get("key") {
        None | Some(J::Null) => None,
        Some(k) => Some(k.as_str().filter(|k| key_ok(k))?.to_owned()),
    };
    let pad = match o.get("pad") {
        None | Some(J::Null) => None,
        Some(p) => {
            let p = p.as_str().filter(|p| p.len() <= 64)?;
            chord(p)?;
            Some(p.to_owned())
        }
    };
    Some(KeyBinding {
        mod_id: mod_id.to_owned(),
        action: id.to_owned(),
        label,
        key,
        pad,
        setting: false,
        clashes: Vec::new(),
    })
}

/// A label: 1 to [`LABEL_BYTES`] bytes with no control character.
fn label_of(v: Option<&J>) -> Option<String> {
    let s = v?.as_str()?;
    (!s.is_empty() && s.len() <= LABEL_BYTES && !s.chars().any(char::is_control)).then(|| s.to_owned())
}

// ---- commands

/// A command's argument's kind.
#[derive(Debug, Clone, PartialEq)]
pub enum ArgKind {
    /// On or off.
    Toggle,
    /// One of its options (its value the option's text).
    Choice(Vec<String>),
    /// A number from `min` to `max` in steps of `step` (0: any).
    Number {
        /// Its lowest.
        min: f64,
        /// Its highest.
        max: f64,
        /// Its step.
        step: f64,
    },
    /// Text of at most [`ARG_TEXT_BYTES`] bytes.
    Text,
}

/// One argument of a command.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandArg {
    /// Its name (the key of the arguments' object the mod gets).
    pub name: String,
    /// What the palette calls it.
    pub label: String,
    /// Its kind.
    pub kind: ArgKind,
    /// Its value until the player chooses another.
    pub default: J,
}

/// One command of the palette.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    /// The mod's id.
    pub mod_id: String,
    /// Its id, unique among the mod's.
    pub id: String,
    /// What the palette calls it.
    pub label: String,
    /// More about it (`""` none).
    pub help: String,
    /// Its arguments, in order.
    pub args: Vec<CommandArg>,
}

fn finite(v: Option<&J>) -> Option<f64> {
    v?.as_f64().filter(|n| n.is_finite() && n.abs() <= 1e9)
}

fn arg_of(v: &J) -> Option<CommandArg> {
    let o = v.as_object()?;
    const FIELDS: [&str; 8] = ["name", "label", "type", "options", "min", "max", "step", "default"];
    if o.keys().any(|k| !FIELDS.contains(&k.as_str())) {
        return None;
    }
    let name = o.get("name")?.as_str().filter(|s| local_ok(s))?.to_owned();
    let label = match o.get("label") {
        None => name.clone(),
        l => label_of(l)?,
    };
    let (kind, fallback) = match o.get("type")?.as_str()? {
        "toggle" => (ArgKind::Toggle, J::Bool(false)),
        "choice" => {
            let opts = o.get("options")?.as_array()?;
            if opts.is_empty() || opts.len() > ARG_OPTIONS {
                return None;
            }
            let opts: Vec<String> = opts.iter().map(|x| label_of(Some(x))).collect::<Option<_>>()?;
            let first = J::String(opts[0].clone());
            (ArgKind::Choice(opts), first)
        }
        "number" => {
            let min = finite(o.get("min")).unwrap_or(0.0);
            let max = finite(o.get("max")).unwrap_or(100.0);
            let step = finite(o.get("step")).unwrap_or(1.0);
            if min > max || step < 0.0 {
                return None;
            }
            (ArgKind::Number { min, max, step }, J::from(min))
        }
        "text" => (ArgKind::Text, J::String(String::new())),
        _ => return None,
    };
    if !matches!(kind, ArgKind::Choice(_)) && o.contains_key("options")
        || !matches!(kind, ArgKind::Number { .. }) && ["min", "max", "step"].iter().any(|k| o.contains_key(*k))
    {
        return None;
    }
    let mut a = CommandArg { name, label, kind, default: fallback };
    if let Some(d) = o.get("default") {
        a.default = arg_value(&a, d)?;
    }
    Some(a)
}

/// `v` as argument `a`'s value, or `None` when it is not one of its values.
#[must_use]
pub fn arg_value(a: &CommandArg, v: &J) -> Option<J> {
    match &a.kind {
        ArgKind::Toggle => v.as_bool().map(J::Bool),
        ArgKind::Choice(opts) => v.as_str().filter(|s| opts.iter().any(|o| o == s)).map(|s| J::String(s.to_owned())),
        ArgKind::Number { min, max, step } => {
            let n = v.as_f64().filter(|n| n.is_finite() && n >= min && n <= max)?;
            if *step > 0.0 {
                let k = (n - min) / step;
                if (k - k.round()).abs() > 1e-6 {
                    return None;
                }
            }
            serde_json::Number::from_f64(n).map(J::Number)
        }
        ArgKind::Text => v
            .as_str()
            .filter(|s| s.len() <= ARG_TEXT_BYTES && !s.chars().any(char::is_control))
            .map(|s| J::String(s.to_owned())),
    }
}

/// A `commands` entry: `{ id, label, help?, args? }`.
fn command_of(mod_id: &str, e: &J) -> Option<Command> {
    let o = e.as_object()?;
    if o.keys().any(|k| !matches!(k.as_str(), "id" | "label" | "help" | "args")) {
        return None;
    }
    let id = o.get("id")?.as_str().filter(|s| local_ok(s))?.to_owned();
    let label = label_of(o.get("label"))?;
    let help = match o.get("help") {
        None => String::new(),
        Some(h) => h.as_str().filter(|h| h.len() <= HELP_BYTES && !h.chars().any(char::is_control))?.to_owned(),
    };
    let args = match o.get("args") {
        None => Vec::new(),
        Some(a) => {
            let a = a.as_array().filter(|a| a.len() <= COMMAND_ARGS)?;
            let args: Vec<CommandArg> = a.iter().map(arg_of).collect::<Option<_>>()?;
            if (1..args.len()).any(|i| args[..i].iter().any(|b| b.name == args[i].name)) {
                return None;
            }
            args
        }
    };
    Some(Command { mod_id: mod_id.to_owned(), id, label, help, args })
}

/// The arguments the player chose (an object by name; one left out is its default) checked against the command's:
/// the whole object the mod gets, or why not.
pub fn command_args(c: &Command, given: &J) -> Result<J, String> {
    let empty = serde_json::Map::new();
    let given = match given {
        J::Null => &empty,
        J::Object(o) => o,
        _ => return Err("a command's arguments are an object of its arguments by name".into()),
    };
    if let Some(k) = given.keys().find(|k| !c.args.iter().any(|a| &a.name == *k)) {
        let k: String = k.chars().take(40).collect();
        return Err(format!("the command {} has no argument \"{k}\"", c.id));
    }
    let mut out = serde_json::Map::new();
    for a in &c.args {
        let v = match given.get(&a.name) {
            None => a.default.clone(),
            Some(v) => arg_value(a, v).ok_or_else(|| format!("{} is not a value of the argument {}", v, a.name))?,
        };
        out.insert(a.name.clone(), v);
    }
    Ok(J::Object(out))
}

// ---- hud

/// Where the player put one of a mod's HUD roots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HudPlace {
    /// The region it is moved to (`MKWVK_UI_REGION_*`), `None`: the mod's own.
    pub region: Option<u8>,
    /// Hidden.
    pub hidden: bool,
}

/// The regions' names, in their numbers' order (`MKWVK_UI_REGION_*`, as `<Hud region>` names them).
pub const REGION_NAMES: [&str; 9] =
    ["top-left", "top", "top-right", "left", "center", "right", "bottom-left", "bottom", "bottom-right"];

/// A mod's HUD layout as its store keeps it: `{ "<root>": { "region"?: name, "hidden"?: true } }`. What is not that
/// is left out.
#[must_use]
pub fn hud_layout_of(text: &str) -> BTreeMap<String, HudPlace> {
    let mut out = BTreeMap::new();
    let Ok(J::Object(o)) = serde_json::from_str::<J>(text) else { return out };
    for (k, v) in o {
        let Some(p) = v.as_object() else { continue };
        let region = p.get("region").and_then(J::as_str).and_then(|r| REGION_NAMES.iter().position(|n| *n == r));
        let place = HudPlace {
            region: region.and_then(|r| u8::try_from(r).ok()),
            hidden: p.get("hidden").and_then(J::as_bool).unwrap_or(false),
        };
        if place != HudPlace::default() {
            out.insert(k, place);
        }
    }
    out
}

/// The layout as its store keeps it (a root at its own place left out).
#[must_use]
pub fn hud_layout_text(places: &BTreeMap<String, HudPlace>) -> String {
    let mut o = serde_json::Map::new();
    for (k, p) in places {
        if *p == HudPlace::default() {
            continue;
        }
        let mut m = serde_json::Map::new();
        if let Some(r) = p.region.and_then(|r| REGION_NAMES.get(usize::from(r))) {
            m.insert("region".into(), J::String((*r).to_owned()));
        }
        if p.hidden {
            m.insert("hidden".into(), J::Bool(true));
        }
        o.insert(k.clone(), J::Object(m));
    }
    J::Object(o).to_string()
}

/// One of a mod's HUD roots, as the HUD page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HudRoot {
    /// The mod's id.
    pub mod_id: String,
    /// Its name among the mod's roots: its `<Hud id>`, else `#` and its place among them (`#1` the first mounted).
    pub key: String,
    /// What the page calls it: the `hud` entry's label for it, its title, else `HUD`.
    pub label: String,
    /// The mod's own region for it.
    pub region: u8,
    /// Where the player put it.
    pub place: HudPlace,
}

// ---- markers

/// One point of the marker layer.
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    /// The mod's id.
    pub mod_id: String,
    /// Its entry's number in the registry (stable while it lives).
    pub n: u32,
    /// Where, metres of the game's world.
    pub at: [f64; 3],
    /// The map it is on (`None`: every map).
    pub map: Option<String>,
    /// Its label (`None`: none).
    pub label: Option<String>,
    /// Its colour, `0xRRGGBB` (`None`: the accent).
    pub color: Option<u32>,
}

/// A `markers` entry: `{ x, y, z, map?, label?, color? }` (metres; `"#rrggbb"`).
fn marker_of(mod_id: &str, n: u32, e: &J) -> Option<Marker> {
    let o = e.as_object()?;
    if o.keys().any(|k| !matches!(k.as_str(), "x" | "y" | "z" | "map" | "label" | "color")) {
        return None;
    }
    let c = |k: &str| o.get(k)?.as_f64().filter(|v| v.is_finite() && v.abs() <= 1e6);
    let at = [c("x")?, c("y").unwrap_or(0.0), c("z")?];
    let map = match o.get("map") {
        None | Some(J::Null) => None,
        Some(m) => Some(m.as_str().filter(|m| !m.is_empty() && m.len() <= 64 && m.is_ascii())?.to_owned()),
    };
    let label = match o.get("label") {
        None | Some(J::Null) => None,
        l => Some(label_of(l).filter(|l| l.len() <= MARKER_LABEL_BYTES)?),
    };
    let color = match o.get("color") {
        None | Some(J::Null) => None,
        Some(v) => {
            let hex = v.as_str()?.strip_prefix('#').filter(|h| h.len() == 6)?;
            Some(u32::from_str_radix(hex, 16).ok()?)
        }
    };
    Some(Marker { mod_id: mod_id.to_owned(), n, at, map, label, color })
}

/// The markers' shapes for the world layer: a ring on the ground and a line up from it, and the label above, each
/// faded behind the scene and not drawn past [`MARKER_FAR`] metres.
#[must_use]
#[allow(clippy::cast_possible_truncation)]
pub fn marker_shapes(markers: &[Marker]) -> Vec<WorldDraw> {
    let mut out = Vec::new();
    for (i, m) in markers.iter().take(MARKERS_DRAWN).enumerate() {
        let rgb = m.color.unwrap_or(0x00E0_B040);
        let color = [
            f32::from(((rgb >> 16) & 0xFF) as u8) / 255.0,
            f32::from(((rgb >> 8) & 0xFF) as u8) / 255.0,
            f32::from((rgb & 0xFF) as u8) / 255.0,
            1.0,
        ];
        let at = [m.at[0] as f32, m.at[1] as f32, m.at[2] as f32];
        let top = [at[0], at[1] + 2.0, at[2]];
        // (ids of their own: the top bit set, never a mod's shape's, whose ids are a handle's)
        let id = |k: u64| (1u64 << 63) | ((i as u64) << 2) | k;
        let base = WorldDraw {
            id: id(0),
            shape: WorldDrawShape::Circle { center: at, radius: 0.5 },
            color,
            width: 3.0,
            occlude: 1,
            max_distance: MARKER_FAR,
            fade: MARKER_FAR / 5.0,
        };
        out.push(WorldDraw { id: id(1), shape: WorldDrawShape::Line(at, top), ..base.clone() });
        if let Some(l) = &m.label {
            out.push(WorldDraw {
                id: id(2),
                shape: WorldDrawShape::Billboard {
                    at: [top[0], top[1] + 0.3, top[2]],
                    text: Some(l.clone()),
                    image: None,
                    background: [0.0, 0.0, 0.0, 0.6],
                    size: 24.0,
                    pixels: true,
                },
                ..base.clone()
            });
        }
        out.push(base);
    }
    out
}

// ---- the view

/// What the Mods tab shows of the built-in registries.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SharedView {
    /// Every binding, in load order (each mod's settings, then its entries), with its clashes.
    pub keybinds: Vec<KeyBinding>,
    /// The palette's commands, in load order.
    pub commands: Vec<Command>,
    /// The mods' HUD roots, in load order, each mod's in the order mounted.
    pub hud: Vec<HudRoot>,
    /// Entries of `keybinds`, `commands` and `hud` left out as malformed.
    pub refused: usize,
}

/// The service's state (`Services::shared`).
#[derive(Debug, Default)]
pub(crate) struct SharedService {
    /// The commands the player ran, for the next together step: the mod, the command, its arguments.
    pending: Vec<(ModId, String, Json)>,
    /// Each mod's HUD layout, read from its store the first time it is needed.
    pub(crate) hud: BTreeMap<ModId, Arc<BTreeMap<String, HudPlace>>>,
    /// The marker layer as last drawn: its entries (mod, number) and the map it was drawn for, and its shapes.
    markers_seen: (Vec<(ModId, u32)>, Option<String>),
    marker_shapes: Arc<Vec<WorldDraw>>,
}

impl Services {
    /// A built-in registry's entries as the game reads them: each mod's, in load order, then the order added, each
    /// parsed (an entry that is not JSON's value is left out).
    fn builtin_entries(&self, name: &str) -> Vec<(String, u32, J)> {
        self.registry_entries(name)
            .into_iter()
            .filter_map(|(id, n, json)| serde_json::from_str(json.as_str()).ok().map(|v| (id.to_string(), n, v)))
            .collect()
    }

    /// The bindings of every running mod: its keybind settings (and its debug page's key), then its `keybinds`
    /// entries, with their clashes found. `refused`: the entries left out.
    fn keybinds(&self, refused: &mut usize) -> Vec<KeyBinding> {
        let order = Rc::clone(&self.load_order.borrow());
        let entries = self.builtin_entries("keybinds");
        let mut out = Vec::new();
        for id in order.iter().filter(|id| self.runs(id)) {
            let mut own = Vec::new();
            let (settings, storage) = (self.settings.borrow(), self.storage.borrow());
            if let Some(m) = self.manifest(id.as_str()) {
                let mut keys: Vec<(String, String)> = m
                    .settings
                    .iter()
                    .filter(|s| s.kind == SettingType::Keybind)
                    .map(|s| (s.id.clone(), s.label.clone()))
                    .collect();
                if m.asks(Permission::UiSettings) {
                    keys.push((DEBUG_KEY.to_owned(), "Open debug page".to_owned()));
                }
                for (key, label) in keys {
                    if let Ok(Some((k, p))) = settings.keybind(&storage, id.as_str(), &m, &key) {
                        own.push(key.clone());
                        out.push(KeyBinding {
                            mod_id: id.to_string(),
                            action: key,
                            label,
                            key: k,
                            pad: p,
                            setting: true,
                            clashes: Vec::new(),
                        });
                    }
                }
            }
            // (a native system mod's keybind settings: the game's settings menu's rows, set there, not on the page)
            for (key, label, (k, p)) in settings.native_keybinds(&storage, id.as_str()) {
                if own.contains(&key) {
                    continue;
                }
                own.push(key.clone());
                out.push(KeyBinding {
                    mod_id: id.to_string(),
                    action: key,
                    label,
                    key: k,
                    pad: p,
                    setting: false,
                    clashes: Vec::new(),
                });
            }
            for (_, _, e) in entries.iter().filter(|(o, _, _)| o == id.as_str()) {
                match binding_of(id.as_str(), e) {
                    // (an entry for one of its settings: the setting is listed)
                    Some(b) if own.contains(&b.action) => {}
                    Some(b) if b.key.is_some() || b.pad.is_some() => out.push(b),
                    Some(_) => {}
                    None => *refused += 1,
                }
            }
        }
        find_clashes(&mut out);
        out
    }

    /// The palette's commands now: the `commands` entries of running mods, each mod's ids once (a later one with an
    /// id it already has is left out).
    fn commands(&self, refused: &mut usize) -> Vec<Command> {
        let mut out: Vec<Command> = Vec::new();
        for (id, _, e) in self.builtin_entries("commands") {
            if !self.runs(&ModId::new(id.as_str())) {
                continue;
            }
            match command_of(&id, &e) {
                Some(c) if !out.iter().any(|o| o.mod_id == c.mod_id && o.id == c.id) => out.push(c),
                _ => *refused += 1,
            }
        }
        out
    }

    /// The marker layer: the `markers` entries of running mods on `map` (or on every map), in load order.
    #[must_use]
    pub fn markers(&self, map: Option<&str>) -> Vec<Marker> {
        self.builtin_entries("markers")
            .into_iter()
            .filter(|(id, _, _)| self.runs(&ModId::new(id.as_str())))
            .filter_map(|(id, n, e)| marker_of(&id, n, &e))
            .filter(|m| m.map.is_none() || m.map.as_deref() == map)
            .collect()
    }

    /// The marker layer looked at again for this frame (its entries and the map): `true` when its shapes changed
    /// ([`Services::marker_shapes_now`] has them). Nothing is parsed while neither changed.
    pub(crate) fn markers_step(&self) -> bool {
        let entries: Vec<(ModId, u32)> =
            self.registry_entries("markers").into_iter().map(|(id, n, _)| (id, n)).collect();
        // (the map only matters while there are markers)
        let map = if entries.is_empty() { None } else { self.game_state_now().map };
        if self.shared.borrow().markers_seen == (entries.clone(), map.clone()) {
            return false;
        }
        let shapes = marker_shapes(&self.markers(map.as_deref()));
        let mut s = self.shared.borrow_mut();
        s.markers_seen = (entries, map);
        s.marker_shapes = Arc::new(shapes);
        true
    }

    /// The marker layer's shapes as [`Services::markers_step`] last made them.
    pub(crate) fn marker_shapes_now(&self) -> Arc<Vec<WorldDraw>> {
        Arc::clone(&self.shared.borrow().marker_shapes)
    }

    /// A mod's HUD layout (the player's places for its roots), read from its store the first time.
    pub(crate) fn hud_layout(&self, id: &ModId) -> Arc<BTreeMap<String, HudPlace>> {
        if let Some(l) = self.shared.borrow().hud.get(id) {
            return Arc::clone(l);
        }
        let text = self
            .manifest(id.as_str())
            .map(|m| self.settings.borrow().hud_layout(&self.storage.borrow(), id.as_str(), m.version));
        let l = Arc::new(text.map(|t| hud_layout_of(&t)).unwrap_or_default());
        self.shared.borrow_mut().hud.insert(id.clone(), Arc::clone(&l));
        l
    }

    /// The player put one of a mod's HUD roots (by its key) at `place` (the Mods tab's HUD page): kept in the mod's
    /// store, shown from the next snapshot. `false` when the mod has no manifest or its store refused it.
    pub fn hud_place_set(&self, id: &str, key: &str, place: HudPlace) -> bool {
        let mid = ModId::new(id);
        let Some(m) = self.manifest(id) else { return false };
        if key.is_empty() || key.len() > LABEL_BYTES {
            return false;
        }
        let mut places = (*self.hud_layout(&mid)).clone();
        if place == HudPlace::default() {
            places.remove(key);
        } else {
            places.insert(key.to_owned(), place);
        }
        let text = hud_layout_text(&places);
        if text.len() > HUD_LAYOUT_BYTES {
            return false;
        }
        let ok = self.settings.borrow_mut().hud_layout_set(&mut self.storage.borrow_mut(), id, m.version, &text);
        if ok {
            self.shared.borrow_mut().hud.insert(mid, Arc::new(places));
        }
        ok
    }

    /// The mods' HUD roots, as the HUD page lists them.
    fn hud_roots(&self, refused: &mut usize) -> Vec<HudRoot> {
        let order = Rc::clone(&self.load_order.borrow());
        let entries = self.builtin_entries("hud");
        let mut out = Vec::new();
        for id in order.iter().filter(|id| self.runs(id)) {
            let roots = self.ui_hud_roots(id);
            if roots.is_empty() {
                continue;
            }
            let mut labels: BTreeMap<String, String> = BTreeMap::new();
            for (_, _, e) in entries.iter().filter(|(o, _, _)| o == id.as_str()) {
                let o = e.as_object();
                let key = o.and_then(|o| o.get("id")).and_then(J::as_str).filter(|k| !k.is_empty() && k.len() <= 64);
                match (key, label_of(o.and_then(|o| o.get("label")))) {
                    (Some(k), Some(l)) if o.is_some_and(|o| o.len() == 2) => {
                        labels.insert(k.to_owned(), l);
                    }
                    _ => *refused += 1,
                }
            }
            let places = self.hud_layout(id);
            for (key, title, region) in roots {
                let label = labels.get(&key).cloned().or(title).unwrap_or_else(|| "HUD".to_owned());
                let place = places.get(&key).copied().unwrap_or_default();
                out.push(HudRoot { mod_id: id.to_string(), key, label, region, place });
            }
        }
        out
    }

    /// What the Mods tab shows of the built-in registries now.
    #[must_use]
    pub fn shared_view(&self) -> SharedView {
        let mut refused = 0;
        let keybinds = self.keybinds(&mut refused);
        let commands = self.commands(&mut refused);
        let hud = self.hud_roots(&mut refused);
        SharedView { keybinds, commands, hud, refused }
    }

    /// The player ran a mod's command from the palette (the Mods tab's edit, on the main thread) with the arguments
    /// chosen: checked against the command as the mod gave it now, and delivered at the next together step. `Err`
    /// says why not (the log has it).
    pub fn command_run(&self, id: &str, command: &str, args: &J) -> Result<(), String> {
        let mid = ModId::new(id);
        if !self.runs(&mid) {
            return Err(format!("{id} is not running"));
        }
        let mut refused = 0;
        let Some(c) = self.commands(&mut refused).into_iter().find(|c| c.mod_id == id && c.id == command) else {
            return Err(format!("{id} has no command {command} now"));
        };
        let args = command_args(&c, args)?;
        let json = Json::from_value(&args).map_err(|e| e.message)?;
        let mut s = self.shared.borrow_mut();
        if s.pending.len() >= COMMANDS_QUEUED {
            return Err(format!("more than {COMMANDS_QUEUED} commands wait for the next frame"));
        }
        s.pending.push((mid, c.id, json));
        Ok(())
    }

    /// The commands the player ran, delivered to their mods (`"command"`: its id and its arguments), in the order
    /// run: the together step's first part.
    pub(crate) fn commands_deliver(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        let pending = std::mem::take(&mut self.shared.get_mut().pending);
        for (id, command, args) in pending {
            if self.runs(&id) {
                scripts.deliver(main, self, &id, "command", &[Value::String(command), Value::Json(args)]);
            }
        }
    }
}

#[cfg(test)]
mod tests;
