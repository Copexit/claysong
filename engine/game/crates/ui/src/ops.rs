//! The wire format (game/DESIGN.md, "The wire format"): a batch's ops read from JSON ([`parse`]), the kinds, the
//! surfaces, and a node's props typed and checked against its kind ([`NodeProps::apply`]). Nothing here keeps state:
//! [`crate::shadow`] applies a batch whole and turns it into [`Change`]s for the UI thread.

use std::sync::Arc;

use serde_json::{Map, Value};

use crate::canvas::CanvasList;
use crate::caps;
use crate::style::StyleDef;

/// The kinds of node (the behaviour primitives).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A box of children.
    Box,
    /// Text, by the `text` op.
    Text,
    /// A PNG of the mod's folder.
    Image,
    /// A built-in icon.
    Icon,
    /// Something the player presses: focusable, with states.
    Pressable,
    /// A virtualised list of items.
    List,
    /// A number along a track.
    Slider,
    /// One of some options.
    Choice,
    /// A key or a button the player binds.
    Keybind,
    /// Text the player types.
    TextInput,
    /// What scrolls.
    Scroll,
    /// Free drawing, by the `draw` op.
    Canvas,
    /// The player's own controller's glyph, or a key cap.
    ButtonPrompt,
    /// A window: dragged, docked, closed by the player.
    Window,
    /// Panels, one shown, with a strip of titles.
    Tabs,
    /// A World root: its children over a point of the world (the main thread places it each frame).
    World,
    /// Two children over each other, each shown on its side of a divider the player drags (`value`).
    Compare,
    /// A place other mods' roots (and the mod's own) fill, by its name: its own children first, then theirs.
    Slot,
}

impl Kind {
    const ALL: [(&'static str, Kind); 18] = [
        ("Box", Kind::Box),
        ("Text", Kind::Text),
        ("Image", Kind::Image),
        ("Icon", Kind::Icon),
        ("Pressable", Kind::Pressable),
        ("List", Kind::List),
        ("Slider", Kind::Slider),
        ("Choice", Kind::Choice),
        ("Keybind", Kind::Keybind),
        ("TextInput", Kind::TextInput),
        ("Scroll", Kind::Scroll),
        ("Canvas", Kind::Canvas),
        ("ButtonPrompt", Kind::ButtonPrompt),
        ("Window", Kind::Window),
        ("Tabs", Kind::Tabs),
        ("World", Kind::World),
        ("Compare", Kind::Compare),
        ("Slot", Kind::Slot),
    ];

    /// By its name in a `create` op.
    #[must_use]
    pub fn by_name(s: &str) -> Option<Self> {
        Self::ALL.iter().find(|(n, _)| *n == s).map(|(_, k)| *k)
    }

    /// Its name.
    #[must_use]
    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(_, k)| *k == self).map_or("", |(n, _)| n)
    }

    /// It holds children.
    #[must_use]
    pub fn has_children(self) -> bool {
        matches!(
            self,
            Kind::Box
                | Kind::Pressable
                | Kind::List
                | Kind::Scroll
                | Kind::Window
                | Kind::Tabs
                | Kind::World
                | Kind::Compare
        )
    }

    /// The focus reaches it.
    #[must_use]
    pub fn focusable(self) -> bool {
        matches!(
            self,
            Kind::Pressable
                | Kind::Slider
                | Kind::Choice
                | Kind::Keybind
                | Kind::TextInput
                | Kind::Tabs
                | Kind::Compare
        )
    }

    /// It takes the input props (`disabled`, `help`, `focusKey`, `autoFocus`, `onFocus`, `onBlur`, `onReset`).
    #[must_use]
    pub fn is_input(self) -> bool {
        matches!(
            self,
            Kind::Pressable
                | Kind::Slider
                | Kind::Choice
                | Kind::Keybind
                | Kind::TextInput
                | Kind::List
                | Kind::Compare
        )
    }
}

/// The events a node asked for (its `on*` props): `MKW_UI_WANT_*`.
pub mod want {
    /// `onPress`.
    pub const PRESS: u32 = 1;
    /// `onChange`.
    pub const CHANGE: u32 = 2;
    /// `onSubmit`.
    pub const SUBMIT: u32 = 4;
    /// `onFocus`.
    pub const FOCUS: u32 = 8;
    /// `onBlur`.
    pub const BLUR: u32 = 16;
    /// `onClose`.
    pub const CLOSE: u32 = 32;
    /// `onLayout`.
    pub const LAYOUT: u32 = 64;
    /// `onMove`.
    pub const MOVE: u32 = 128;
    /// `onResize`.
    pub const RESIZE: u32 = 256;
    /// `onPointer`.
    pub const POINTER: u32 = 512;
    /// `onReset`.
    pub const RESET: u32 = 1024;
    /// `onRange`.
    pub const RANGE: u32 = 2048;
    /// `onOpen` (a debug page's Window).
    pub const OPEN: u32 = 4096;
}

/// Where a root is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// Over the game, in a cell of the screen's 3 x 3 grid (0 top-left ... 8 bottom-right); hidden while the game hides
    /// its HUD unless `alone`.
    Hud {
        /// Its cell.
        region: u8,
        /// Shown while the game hides its own HUD.
        alone: bool,
        /// Its place across the cell: 0 start, 1 centre, 2 end (default: the cell's own, the region's column).
        anchor: Option<u8>,
        /// Virtual px from the screen's edges (default 32).
        margin: u16,
    },
    /// A World root (its root a `World`): over its point of the world, as the main thread places it.
    World,
    /// Into the slot of this hash ([`slot_hash`] of its owner's mod id and its name).
    Slot {
        /// The slot's.
        hash: u64,
    },
    /// A window; it takes the focus when it opens if `focus`.
    Window {
        /// It takes the focus when it opens.
        focus: bool,
    },
    /// The mod's page in the Mods tab.
    Settings,
    /// The mod's debug page, the whole screen.
    Debug,
    /// The whole screen, over everything else: the engine's own screens alone (the start-up screen,
    /// `longshot-game` `screens`). No batch mounts it ("screen" is no surface a mod names): the engine sends its mount.
    Screen,
    /// The whole screen as `Screen`, but drawn by the host over the page it hosts (the Insert menu's prompts, which its
    /// page scrolls under): the engine's alone, as `Screen`.
    ScreenOverHost,
}

impl Surface {
    /// The permission that shows it.
    #[must_use]
    pub fn permission(self) -> &'static str {
        match self {
            Surface::Hud { .. } | Surface::Slot { .. } => "ui.hud",
            Surface::World => "gfx.world",
            Surface::Window { .. } => "ui.window",
            Surface::Settings | Surface::Debug => "ui.settings",
            Surface::Screen | Surface::ScreenOverHost => "engine",
        }
    }
}

/// The HUD's regions by name.
pub const REGIONS: [&str; 9] =
    ["top-left", "top", "top-right", "left", "center", "right", "bottom-left", "bottom", "bottom-right"];

/// An Image's fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// All of it in the box.
    #[default]
    Contain,
    /// The box covered.
    Cover,
    /// Stretched.
    Fill,
    /// Its own size.
    None,
}

/// A Scroll's axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Axis {
    /// Down.
    #[default]
    Block,
    /// Across.
    Inline,
    /// Both.
    Both,
}

/// A Window's dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dock {
    /// At the top edge, centred along it.
    Top,
    /// At the bottom.
    Bottom,
    /// At the inline start.
    Start,
    /// At the inline end.
    End,
}

impl Dock {
    /// Its name in the wire format.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Start => "start",
            Self::End => "end",
        }
    }
}

/// A ButtonPrompt's action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Action {
    /// Confirm.
    #[default]
    Confirm,
    /// Back.
    Back,
    /// Up and down.
    UpDown,
    /// Left and right.
    LeftRight,
    /// The shoulders.
    Tabs,
    /// A key, by `keyName`.
    Key,
    /// The Insert menu's compact: Right Shift, the pad's Y.
    Compact,
}

impl Action {
    /// Its name in a batch and a test.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Action::Confirm => "confirm",
            Action::Back => "back",
            Action::UpDown => "updown",
            Action::LeftRight => "leftright",
            Action::Tabs => "tabs",
            Action::Key => "key",
            Action::Compact => "compact",
        }
    }
}

/// A hint a mod gives the host's controller bar (`hints`): an action, its label, and a key's name for `Key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    /// What the player presses (its glyph or key cap by the input's mode).
    pub action: Action,
    /// What it does.
    pub label: Arc<str>,
    /// For `Key`: the key's name ("F", "Space").
    pub key_name: Option<Arc<str>>,
}

/// The hints of a `hints` prop: at most 8 of `{ action, label, keyName? }`.
fn hints(v: &Value, what: &str) -> R<Arc<[Hint]>> {
    let Some(a) = v.as_array().filter(|a| a.len() <= 8) else {
        return Err(format!("{what} is an array of at most 8 {{ action, label }}"));
    };
    a.iter()
        .enumerate()
        .map(|(i, x)| {
            let at = format!("{what}[{i}]");
            let action = match word(
                x.get("action").unwrap_or(&Value::Null),
                &format!("{at}.action"),
                &["confirm", "back", "updown", "leftright", "tabs", "key", "compact"],
            )? {
                "back" => Action::Back,
                "updown" => Action::UpDown,
                "leftright" => Action::LeftRight,
                "tabs" => Action::Tabs,
                "compact" => Action::Compact,
                "key" => Action::Key,
                _ => Action::Confirm,
            };
            let label = text(x.get("label").unwrap_or(&Value::Null), &format!("{at}.label"), 64)?;
            let key_name = match x.get("keyName") {
                None | Some(Value::Null) => None,
                Some(k) => Some(text(k, &format!("{at}.keyName"), 32)?),
            };
            if action == Action::Key && key_name.is_none() {
                return Err(format!("{at}: a \"key\" hint names its key (keyName)"));
            }
            Ok(Hint { action, label, key_name })
        })
        .collect()
}

/// A node's props, typed; each `None` when not given.
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NodeProps {
    /// Its styles, later ones over earlier ones.
    pub style: Option<Arc<[u32]>>,
    /// [`want`].
    pub want: u32,
    pub disabled: bool,
    /// A Pressable's `selected`.
    pub selected: bool,
    /// A List's or a Tabs' selected index.
    pub selected_index: Option<u32>,
    pub help: Option<Arc<str>>,
    /// An input's name: the host's help box's title (the Insert menu's), and what a screen reader would say.
    pub label: Option<Arc<str>>,
    pub focus_key: Option<Arc<str>>,
    pub auto_focus: bool,
    /// A Box's `focusRow`: it is the row of the control inside it, the focus's highlight drawn on it in the keys' and
    /// the pad's mode (a settings row: its label and its control), the pointer's hover still on the control alone.
    pub focus_row: bool,
    /// A Slot's `epoch`: when it moves on, each root filling it hears `onOpen` (its host chose it again: back to its top).
    pub epoch: u32,
    /// A Choice's `banner`: drawn as its icon (`name`) in the host's banner, at its action's place, a menu of its
    /// options (its value -1: none chosen); reached from the hosted page's top Tabs like a last tab.
    pub banner: bool,
    /// `hints`: what the host's controller bar shows while the focus is in it (its nearest given wins).
    pub hints: Option<Arc<[Hint]>>,
    pub max_lines: Option<u32>,
    pub src: Option<Arc<str>>,
    pub fit: Fit,
    pub icon: Option<u16>,
    /// An Image's or an Icon's pixels multiplied by this colour (none: as they are; an Icon's built-in shape: its ink).
    pub tint: Option<crate::style::Color>,
    /// A World's.
    pub world: WorldProps,
    /// A Slot's name.
    pub slot: Option<Arc<str>>,
    /// A ModPage's: the mod whose settings page fills it (a Slot with `of`).
    pub slot_of: Option<Arc<str>>,
    pub count: u32,
    pub item_size: f32,
    pub first: u32,
    /// A Slider's value, a Choice's index.
    pub value: f64,
    /// A Keybind's or a TextInput's value.
    pub text: Option<Arc<str>>,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub commit_on_release: bool,
    /// A Choice's options, a Tabs' titles.
    pub options: Arc<[Arc<str>]>,
    pub pad: bool,
    pub placeholder: Option<Arc<str>>,
    pub max_length: Option<u32>,
    pub multiline: bool,
    pub axis: Axis,
    pub follow_end: bool,
    /// A Slider's unit, after its value.
    pub unit: Option<Arc<str>>,
    /// A Slider's value shown times this (`displayScale`), with as many decimals as it has (`0.1`: 40 shows as
    /// `4.0`); `None` as it is.
    pub scale: Option<f64>,
    /// A Window over the whole screen (no drag, no resize).
    pub fullscreen: bool,
    pub action: Action,
    pub key_name: Option<Arc<str>>,
    pub title: Option<Arc<str>>,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub resizable: bool,
    pub dock: Option<Dock>,
    pub pass_input: bool,
    /// A Window's or a HUD root Box's `density`: everything in it at this scale (none: 1).
    pub density: Option<f32>,
    /// A Box's `inert`: its controls take no focus and no pointer.
    pub inert: bool,
    /// Its `cursor` (`input::cursor`): the system cursor's shape over it, over the one its kind gives.
    pub cursor: Option<u32>,
    /// A Box's or a Scroll's `page`: the Scroll it is in (or is) keeps an offset for it by this name, and it the
    /// control focused last, while the game runs.
    pub page: Option<Arc<str>>,
    /// A Window's `closeOn`: one of its mod's declared actions, let through the window while it has the focus only to
    /// close it.
    pub close_on: Option<Arc<str>>,
    /// Their strings' bytes and 16 for each prop given (the cap).
    pub bytes: usize,
}

type R<T = ()> = Result<T, String>;

/// A whole number from `lo` to `hi`.
pub fn int(v: &Value, what: &str, lo: u32, hi: u32) -> R<u32> {
    v.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (lo..=hi).contains(n))
        .ok_or_else(|| format!("{what} is a whole number from {lo} to {hi}"))
}

/// A number from `lo` to `hi`.
pub fn number(v: &Value, what: &str, lo: f64, hi: f64) -> R<f64> {
    v.as_f64()
        .filter(|n| n.is_finite() && (lo..=hi).contains(n))
        .ok_or_else(|| format!("{what} is a number from {lo} to {hi}"))
}

/// The decimals a Slider's `scale` writes its value with: as many as it has (`0.1` one, `10` none), at most 4; `None`
/// for one with more.
#[must_use]
pub fn decimals(scale: f64) -> Option<usize> {
    if !(scale.is_finite() && scale > 0.0) {
        return None;
    }
    (0..=4).find(|&d| {
        let k = scale * [1.0, 10.0, 100.0, 1000.0, 10000.0][d];
        (k - k.round()).abs() < 1e-9 * k.max(1.0)
    })
}

fn boolean(v: &Value, what: &str) -> R<bool> {
    v.as_bool().ok_or_else(|| format!("{what} is true or false"))
}

/// Text of at most `max` bytes.
pub fn text(v: &Value, what: &str, max: usize) -> R<Arc<str>> {
    match v.as_str() {
        Some(s) if s.len() <= max => Ok(Arc::from(s)),
        Some(_) => Err(format!("{what} is at most {max} bytes")),
        None => Err(format!("{what} is text")),
    }
}

fn texts(v: &Value, what: &str) -> R<Arc<[Arc<str>]>> {
    let Some(a) = v.as_array().filter(|a| a.len() <= caps::OPTIONS) else {
        return Err(format!("{what} is an array of at most {} texts", caps::OPTIONS));
    };
    a.iter().enumerate().map(|(i, x)| text(x, &format!("{what}[{i}]"), caps::OPTION_BYTES)).collect()
}

fn word<'a>(v: &'a Value, what: &str, words: &[&str]) -> R<&'a str> {
    match v.as_str() {
        Some(s) if words.contains(&s) => Ok(s),
        _ => {
            Err(format!("{what} is one of {}", words.iter().map(|w| format!("\"{w}\"")).collect::<Vec<_>>().join(", ")))
        }
    }
}

/// A style list: an id, or an array of them.
pub fn style_list(v: &Value) -> R<Arc<[u32]>> {
    let one = |x: &Value| int(x, "a style id", 1, MAX_ID);
    match v {
        Value::Array(a) if a.len() <= caps::STYLE_LIST => a.iter().map(one).collect(),
        Value::Array(_) => Err(format!("style is at most {} ids", caps::STYLE_LIST)),
        _ => Ok(Arc::from([one(v)?])),
    }
}

/// The largest id.
pub const MAX_ID: u32 = 0x7FFF_FFFF;

/// An Icon's `src` for the game's icon of an item: this, then the item's name (no path of a mod's file has a ':').
pub const ITEM_PREFIX: &str = "item:";

/// A slot's hash: its owner's mod id and its name (FNV-1a over both, a 0 between), what a slot's filler and the slot
/// itself are matched by.
#[must_use]
pub fn slot_hash(owner: &str, name: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in owner.bytes().chain([0]).chain(name.bytes()) {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Where a World root stands: a point of the world (metres), or an actor the main thread follows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorldAt {
    /// A point.
    Point([f64; 3]),
    /// An actor, by its handle's id and generation.
    Actor {
        /// Its id.
        id: u32,
        /// Its generation.
        generation: u32,
    },
}

/// A World root's props.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldProps {
    /// Where.
    pub at: Option<WorldAt>,
    /// Metres from it.
    pub offset: [f32; 3],
    /// Shown within this many metres of the camera.
    pub max_distance: f32,
    /// Faded over its last metres (none: a fifth of `max_distance`).
    pub fade: Option<f32>,
    /// Behind the scene: [`occlude`].
    pub occlude: u8,
    /// Its height in the world, metres (0: its own size on the screen).
    pub metres: f32,
}

impl Default for WorldProps {
    fn default() -> Self {
        Self { at: None, offset: [0.0; 3], max_distance: 30.0, fade: None, occlude: occlude::HIDE, metres: 0.0 }
    }
}

/// A World root behind the scene (`MKW_UI_OCCLUDE_*`).
pub mod occlude {
    /// Drawn anyway.
    pub const NONE: u8 = 0;
    /// Hidden.
    pub const HIDE: u8 = 1;
    /// Dimmed to under a third.
    pub const FADE: u8 = 2;
    /// Drawn in the scene, each pixel tested against its depth.
    pub const DEPTH: u8 = 3;
}

fn vec3(v: &Value, what: &str) -> R<[f64; 3]> {
    let o = v.as_object().ok_or_else(|| format!("{what} is {{ x, y, z }}, metres"))?;
    let mut out = [0.0; 3];
    for (i, k) in ["x", "y", "z"].iter().enumerate() {
        out[i] = o.get(*k).map_or(Err(format!("{what} is {{ x, y, z }}, metres")), |x| number(x, what, -1e7, 1e7))?;
    }
    Ok(out)
}

/// Each `on*` prop's [`want`] bit and the kinds that take it (`None`: every kind).
fn handler(k: &str) -> Option<(u32, Option<&'static [Kind]>)> {
    use Kind as K;
    const INPUTS: &[Kind] = &[K::Pressable, K::Slider, K::Choice, K::Keybind, K::TextInput, K::List, K::Compare];
    Some(match k {
        "onLayout" => (want::LAYOUT, None),
        "onPress" => (want::PRESS, Some(&[K::Pressable, K::List])),
        "onChange" => {
            (want::CHANGE, Some(&[K::Slider, K::Choice, K::Keybind, K::TextInput, K::List, K::Tabs, K::Compare]))
        }
        "onSubmit" => (want::SUBMIT, Some(&[K::TextInput])),
        "onFocus" => (want::FOCUS, Some(INPUTS)),
        "onBlur" => (want::BLUR, Some(INPUTS)),
        "onReset" => (want::RESET, Some(INPUTS)),
        "onClose" => (want::CLOSE, Some(&[K::Window])),
        "onMove" => (want::MOVE, Some(&[K::Window])),
        "onResize" => (want::RESIZE, Some(&[K::Window])),
        "onPointer" => (want::POINTER, Some(&[K::Canvas])),
        "onRange" => (want::RANGE, Some(&[K::List])),
        // (a Window opened; a Box at a slot filler's root: the slot it fills chosen again (its `epoch` moved on))
        "onOpen" => (want::OPEN, Some(&[K::Window, K::Box])),
        _ => return None,
    })
}

impl NodeProps {
    /// `obj`'s props over these, for a node of `kind`: a prop set to null is taken off. `src` checks an Image's path
    /// (the caller's rule: a path of the mod's folder).
    #[allow(clippy::too_many_lines)]
    pub fn apply(&mut self, kind: Kind, obj: &Map<String, Value>, src: &dyn Fn(&str) -> R) -> R {
        use Kind as K;
        for (k, v) in obj {
            let k = k.as_str();
            let off = v.is_null();
            let only = |kinds: &[Kind]| -> R {
                if kinds.contains(&kind) { Ok(()) } else { Err(format!("a {} takes no \"{k}\"", kind.name())) }
            };
            if let Some((bit, kinds)) = handler(k) {
                if let Some(kinds) = kinds {
                    only(kinds)?;
                }
                if off || v == &Value::Bool(false) {
                    self.want &= !bit;
                } else {
                    boolean(v, k)?;
                    self.want |= bit;
                }
                continue;
            }
            let input = || if kind.is_input() { Ok(()) } else { Err(format!("a {} takes no \"{k}\"", kind.name())) };
            match k {
                "style" => self.style = if off { None } else { Some(style_list(v)?) },
                "disabled" => {
                    input()?;
                    self.disabled = !off && boolean(v, k)?;
                }
                "help" => {
                    input()?;
                    self.help = if off { None } else { Some(text(v, k, 1024)?) };
                }
                "label" => {
                    input()?;
                    self.label = if off { None } else { Some(text(v, k, 256)?) };
                }
                "focusKey" => {
                    input()?;
                    self.focus_key = if off { None } else { Some(text(v, k, 128)?) };
                }
                "autoFocus" => {
                    input()?;
                    self.auto_focus = !off && boolean(v, k)?;
                }
                "hints" => {
                    self.hints = if off { None } else { Some(hints(v, k)?) };
                }
                "banner" => {
                    only(&[K::Choice])?;
                    self.banner = !off && boolean(v, k)?;
                }
                "density" => {
                    only(&[K::Window, K::Box])?;
                    #[allow(clippy::cast_possible_truncation)]
                    let n = if off { None } else { Some(number(v, k, 0.5, 1.0)? as f32) };
                    self.density = n;
                }
                "page" => {
                    only(&[K::Box, K::Scroll])?;
                    self.page = if off { None } else { Some(text(v, k, 128)?) };
                }
                "cursor" => {
                    // (what the pointer finds: the inputs, Tabs, Canvas, Scroll; the rest take no pointer)
                    only(&[
                        K::Pressable,
                        K::Slider,
                        K::Choice,
                        K::Keybind,
                        K::TextInput,
                        K::List,
                        K::Compare,
                        K::Tabs,
                        K::Canvas,
                        K::Scroll,
                    ])?;
                    self.cursor = if off {
                        None
                    } else {
                        let names = crate::input::cursor::NAMES;
                        let w = word(v, k, &names.map(|(n, _)| n))?;
                        names.iter().find(|(n, _)| *n == w).map(|(_, c)| *c)
                    };
                }
                "inert" => {
                    only(&[K::Box])?;
                    self.inert = !off && boolean(v, k)?;
                }
                "focusRow" => {
                    // (a Pressable that is its own row: no edge under the pointer)
                    only(&[K::Box, K::Pressable])?;
                    self.focus_row = !off && boolean(v, k)?;
                }
                "selected" => {
                    only(&[K::Pressable, K::List, K::Tabs, K::Scroll])?;
                    if kind == K::Pressable {
                        self.selected = !off && boolean(v, k)?;
                    } else {
                        self.selected_index = if off { None } else { Some(int(v, k, 0, caps::LIST_ITEMS)?) };
                    }
                }
                "maxLines" => {
                    only(&[K::Text])?;
                    self.max_lines = if off { None } else { Some(int(v, k, 1, 1000)?) };
                }
                "src" => {
                    only(&[K::Image])?;
                    self.src = if off {
                        None
                    } else {
                        let s = text(v, k, 256)?;
                        src(&s).map_err(|e| format!("src: {e}"))?;
                        Some(s)
                    };
                }
                "fit" => {
                    only(&[K::Image])?;
                    self.fit = if off {
                        Fit::Contain
                    } else {
                        match word(v, k, &["contain", "cover", "fill", "none"])? {
                            "cover" => Fit::Cover,
                            "fill" => Fit::Fill,
                            "none" => Fit::None,
                            _ => Fit::Contain,
                        }
                    };
                }
                "at" => {
                    only(&[K::World])?;
                    self.world.at = if off {
                        None
                    } else if let Some(a) = v.get("actor") {
                        let id = a.get("id").map_or(Err("at's actor is { id, generation }".to_string()), |x| {
                            int(x, "at's actor's id", 1, MAX_ID)
                        })?;
                        let generation =
                            a.get("generation").map_or(Err("at's actor is { id, generation }".to_string()), |x| {
                                int(x, "at's actor's generation", 0, u32::MAX)
                            })?;
                        Some(WorldAt::Actor { id, generation })
                    } else {
                        Some(WorldAt::Point(vec3(v, "at")?))
                    };
                }
                "offset" => {
                    only(&[K::World])?;
                    #[allow(clippy::cast_possible_truncation)]
                    let o = if off { [0.0; 3] } else { vec3(v, "offset")?.map(|x| x as f32) };
                    self.world.offset = o;
                }
                "maxDistance" => {
                    only(&[K::World])?;
                    #[allow(clippy::cast_possible_truncation)]
                    let d = if off { 30.0 } else { number(v, k, 0.0, 1000.0)? as f32 };
                    self.world.max_distance = d;
                }
                "fade" => {
                    only(&[K::World])?;
                    #[allow(clippy::cast_possible_truncation)]
                    let f = if off { None } else { Some(number(v, k, 0.0, 1000.0)? as f32) };
                    self.world.fade = f;
                }
                "occlude" => {
                    only(&[K::World])?;
                    self.world.occlude = match v {
                        Value::Null | Value::Bool(true) => occlude::HIDE,
                        Value::Bool(false) => occlude::NONE,
                        _ => match word(v, k, &["hide", "fade", "none", "depth"])? {
                            "fade" => occlude::FADE,
                            "none" => occlude::NONE,
                            "depth" => occlude::DEPTH,
                            _ => occlude::HIDE,
                        },
                    };
                }
                "metres" => {
                    only(&[K::World])?;
                    #[allow(clippy::cast_possible_truncation)]
                    let m = if off { 0.0 } else { number(v, k, 0.05, 100.0)? as f32 };
                    self.world.metres = m;
                }
                "name" if kind == K::Slot => {
                    self.slot = if off { None } else { Some(text(v, k, 64)?) };
                }
                "epoch" => {
                    only(&[K::Slot])?;
                    self.epoch = if off { 0 } else { int(v, k, 0, u32::MAX)? };
                }
                "of" => {
                    only(&[K::Slot])?;
                    self.slot_of = if off { None } else { Some(text(v, k, 128)?) };
                }
                "item" => {
                    // (the game's own icon of an item, an image the main thread reads: its src is "item:" and the name)
                    only(&[K::Icon])?;
                    self.src = if off {
                        None
                    } else {
                        let s: Arc<str> = Arc::from(format!("{ITEM_PREFIX}{}", text(v, k, 63)?));
                        src(&s).map_err(|e| format!("item: {e}"))?;
                        Some(s)
                    };
                }
                "tint" => {
                    only(&[K::Image, K::Icon])?;
                    self.tint = if off {
                        None
                    } else {
                        let t = v.as_str().ok_or("tint is a colour: \"#rrggbb\", \"#rrggbbaa\" or a token")?;
                        Some(crate::style::parse_color(t)?)
                    };
                }
                "name" => {
                    only(&[K::Icon, K::Choice])?;
                    self.icon = if off {
                        None
                    } else {
                        let n = v.as_str().unwrap_or("");
                        let i = crate::icons::icon(n).ok_or_else(|| format!("\"{n}\" is no built-in icon"))?;
                        Some(u16::try_from(i).unwrap_or(0))
                    };
                }
                "count" => {
                    only(&[K::List])?;
                    self.count = if off { 0 } else { int(v, k, 0, caps::LIST_ITEMS)? };
                }
                "itemSize" => {
                    only(&[K::List])?;
                    #[allow(clippy::cast_possible_truncation)]
                    let n = if off { 0.0 } else { number(v, k, 1.0, 4096.0)? as f32 };
                    self.item_size = n;
                }
                "first" => {
                    only(&[K::List])?;
                    self.first = if off { 0 } else { int(v, k, 0, caps::LIST_ITEMS)? };
                }
                "value" => match kind {
                    K::Slider => self.value = if off { 0.0 } else { number(v, k, -1e12, 1e12)? },
                    K::Compare => self.value = if off { 0.5 } else { number(v, k, 0.0, 1.0)? },
                    K::Choice => {
                        // (-1: none chosen, a banner menu's)
                        self.value = if off {
                            0.0
                        } else if v.as_i64() == Some(-1) {
                            -1.0
                        } else {
                            f64::from(int(v, k, 0, 63)?)
                        };
                    }
                    K::Keybind => self.text = if off { None } else { Some(text(v, k, 64)?) },
                    K::TextInput => self.text = if off { None } else { Some(text(v, k, caps::TEXT_BYTES)?) },
                    _ => return Err(format!("a {} takes no \"value\"", kind.name())),
                },
                "min" | "max" | "step" => {
                    only(&[K::Slider])?;
                    let n = if off { 0.0 } else { number(v, k, -1e12, 1e12)? };
                    match k {
                        "min" => self.min = n,
                        "max" => self.max = n,
                        _ => self.step = n.max(0.0),
                    }
                }
                "commitOnRelease" => {
                    only(&[K::Slider])?;
                    self.commit_on_release = !off && boolean(v, k)?;
                }
                "options" | "titles" => {
                    only(if k == "options" { &[K::Choice, K::Slider] } else { &[K::Tabs] })?;
                    self.options = if off { Arc::from([]) } else { texts(v, k)? };
                }
                "pad" => {
                    only(&[K::Keybind])?;
                    self.pad = !off && boolean(v, k)?;
                }
                "placeholder" => {
                    only(&[K::TextInput])?;
                    self.placeholder = if off { None } else { Some(text(v, k, 1024)?) };
                }
                "maxLength" => {
                    only(&[K::TextInput])?;
                    #[allow(clippy::cast_possible_truncation)]
                    let most = caps::TEXT_BYTES as u32;
                    self.max_length = if off { None } else { Some(int(v, k, 1, most)?) };
                }
                "multiline" => {
                    only(&[K::TextInput])?;
                    self.multiline = !off && boolean(v, k)?;
                }
                "axis" => {
                    only(&[K::Scroll])?;
                    self.axis = if off {
                        Axis::Block
                    } else {
                        match word(v, k, &["block", "inline", "both"])? {
                            "inline" => Axis::Inline,
                            "both" => Axis::Both,
                            _ => Axis::Block,
                        }
                    };
                }
                "unit" => {
                    only(&[K::Slider])?;
                    self.unit = if off { None } else { Some(text(v, k, 32)?) };
                }
                "displayScale" => {
                    only(&[K::Slider])?;
                    self.scale = if off {
                        None
                    } else {
                        let n = number(v, k, 1e-4, 1e6)?;
                        if decimals(n).is_none() {
                            return Err(format!("{k}: a number with at most 4 decimals"));
                        }
                        Some(n)
                    };
                }
                "fullscreen" => {
                    only(&[K::Window])?;
                    self.fullscreen = !off && boolean(v, k)?;
                }
                "follow" => {
                    only(&[K::Scroll, K::List])?;
                    self.follow_end = !off && word(v, k, &["none", "end"])? == "end";
                }
                "action" => {
                    only(&[K::ButtonPrompt])?;
                    self.action = if off {
                        Action::Confirm
                    } else {
                        match word(v, k, &["confirm", "back", "updown", "leftright", "tabs", "key", "compact"])? {
                            "back" => Action::Back,
                            "updown" => Action::UpDown,
                            "leftright" => Action::LeftRight,
                            "tabs" => Action::Tabs,
                            "compact" => Action::Compact,
                            "key" => Action::Key,
                            _ => Action::Confirm,
                        }
                    };
                }
                "keyName" => {
                    only(&[K::ButtonPrompt])?;
                    self.key_name = if off { None } else { Some(text(v, k, 32)?) };
                }
                "title" => {
                    only(&[K::Window])?;
                    self.title = if off { None } else { Some(text(v, k, 256)?) };
                }
                "x" | "y" | "width" | "height" => {
                    only(&[K::Window])?;
                    let lo = if matches!(k, "x" | "y") { 0.0 } else { 1.0 };
                    #[allow(clippy::cast_possible_truncation)]
                    let n = if off { None } else { Some(number(v, k, lo, 8192.0)? as f32) };
                    match k {
                        "x" => self.x = n,
                        "y" => self.y = n,
                        "width" => self.width = n,
                        _ => self.height = n,
                    }
                }
                "resizable" | "passInput" => {
                    only(&[K::Window])?;
                    let b = !off && boolean(v, k)?;
                    if k == "resizable" {
                        self.resizable = b;
                    } else {
                        self.pass_input = b;
                    }
                }
                "closeOn" => {
                    only(&[K::Window])?;
                    self.close_on = if off { None } else { Some(text(v, k, 64)?) };
                }
                "dock" => {
                    only(&[K::Window])?;
                    self.dock = if off {
                        None
                    } else {
                        Some(match word(v, k, &["top", "bottom", "start", "end"])? {
                            "top" => Dock::Top,
                            "bottom" => Dock::Bottom,
                            "start" => Dock::Start,
                            _ => Dock::End,
                        })
                    };
                }
                _ => return Err(format!("a {} takes no \"{k}\"", kind.name())),
            }
        }
        if kind == Kind::Slider && self.max < self.min {
            return Err("a Slider's max is at least its min".into());
        }
        self.bytes = self.weigh();
        if self.bytes > caps::PROPS_BYTES {
            return Err(format!("its props are more than {} bytes", caps::PROPS_BYTES));
        }
        Ok(())
    }

    fn weigh(&self) -> usize {
        let s = |o: &Option<Arc<str>>| o.as_ref().map_or(0, |s| s.len() + 16);
        s(&self.help)
            + s(&self.focus_key)
            + s(&self.page)
            + s(&self.src)
            + s(&self.text)
            + s(&self.placeholder)
            + s(&self.key_name)
            + s(&self.title)
            + s(&self.close_on)
            + self.options.iter().map(|o| o.len() + 16).sum::<usize>()
            + self.style.as_ref().map_or(0, |l| 16 + 4 * l.len())
            + 16 * 8
    }
}

/// One op of a batch, its JSON borrowed.
#[derive(Debug, Clone, PartialEq)]
pub enum Op<'a> {
    /// `["style", sid, def]`.
    Style(u32, &'a Value),
    /// `["unstyle", sid]`: a style no node names any more, let go.
    Unstyle(u32),
    /// `["create", id, kind, props]`.
    Create(u32, Kind, Option<&'a Map<String, Value>>),
    /// `["set", id, props]`.
    Set(u32, &'a Map<String, Value>),
    /// `["text", id, string]`.
    Text(u32, &'a str),
    /// `["insert", parent, id, before]` (0: last).
    Insert {
        /// The parent.
        parent: u32,
        /// The node.
        id: u32,
        /// Its sibling after, 0 none.
        before: u32,
    },
    /// `["remove", id]`.
    Remove(u32),
    /// `["reset"]`.
    Reset,
    /// `["mount", id, surface, opts]`.
    Mount(u32, Surface),
    /// `["unmount", id]`.
    Unmount(u32),
    /// `["draw", id, commands]`, or `["draw", id, commands, at]`: its bulk commands' numbers from index `at` of the
    /// batch's (`Shadow::commit_with`'s blob).
    Draw(u32, &'a Value, usize),
    /// `["lifetime", id, seconds]`: a mounted root goes after them (`mount(..., { for })`).
    Lifetime(u32, f32),
}

impl Op<'_> {
    /// Its name, for a refusal's message.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Op::Style(..) => "style",
            Op::Unstyle(_) => "unstyle",
            Op::Create(..) => "create",
            Op::Set(..) => "set",
            Op::Text(..) => "text",
            Op::Insert { .. } => "insert",
            Op::Remove(_) => "remove",
            Op::Reset => "reset",
            Op::Mount(..) => "mount",
            Op::Unmount(_) => "unmount",
            Op::Draw(..) => "draw",
            Op::Lifetime(..) => "lifetime",
        }
    }
}

/// Why a batch was refused: the op (from 0) and what.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("op {at} ({op}): {why}")]
pub struct Refused {
    /// Its index in the batch.
    pub at: usize,
    /// Its name.
    pub op: &'static str,
    /// Why.
    pub why: String,
}

fn id(v: Option<&Value>, what: &str) -> R<u32> {
    v.ok_or_else(|| format!("it has no {what}")).and_then(|v| int(v, what, 1, MAX_ID))
}

fn surface(name: &Value, opts: Option<&Value>) -> R<Surface> {
    let o = match opts {
        None | Some(Value::Null) => None,
        Some(Value::Object(o)) => Some(o),
        Some(_) => return Err("its options are an object or null".into()),
    };
    let allowed: &[&str] = match name.as_str() {
        Some("hud") => &["region", "hideWithGame", "id", "title", "anchor", "margin"],
        Some("window") => &["focus"],
        Some("settings" | "debug" | "world") => &[],
        Some("slot") => &["hash"],
        _ => return Err("its surface is \"hud\", \"window\", \"settings\", \"debug\", \"world\" or \"slot\"".into()),
    };
    if let Some(o) = o {
        for k in o.keys() {
            if !allowed.contains(&k.as_str()) {
                return Err(format!("a {} mount takes no \"{k}\"", name.as_str().unwrap_or("")));
            }
        }
    }
    let get = |k: &str| o.and_then(|o| o.get(k));
    Ok(match name.as_str() {
        Some("hud") => Surface::Hud {
            region: match get("region") {
                None => 0,
                Some(r) => {
                    let w = word(r, "region", &REGIONS)?;
                    u8::try_from(REGIONS.iter().position(|x| *x == w).unwrap_or(0)).unwrap_or(0)
                }
            },
            alone: get("hideWithGame").map(|v| boolean(v, "hideWithGame")).transpose()? == Some(false),
            anchor: match get("anchor") {
                None | Some(Value::Null) => None,
                Some(a) => Some(match word(a, "anchor", &["start", "center", "end"])? {
                    "start" => 0,
                    "center" => 1,
                    _ => 2,
                }),
            },
            margin: match get("margin") {
                None | Some(Value::Null) => 32,
                Some(m) => u16::try_from(int(m, "margin", 0, 512)?).unwrap_or(32),
            },
        },
        Some("world") => Surface::World,
        Some("slot") => Surface::Slot {
            // (the main thread's: the slot's owner and name made one number before the batch is checked)
            hash: get("hash")
                .and_then(Value::as_str)
                .and_then(|h| u64::from_str_radix(h, 16).ok())
                .ok_or("a slot mount's hash is the main thread's")?,
        },
        Some("window") => {
            Surface::Window { focus: get("focus").map(|v| boolean(v, "focus")).transpose()?.unwrap_or(false) }
        }
        Some("settings") => Surface::Settings,
        _ => Surface::Debug,
    })
}

fn one(a: &[Value]) -> R<Op<'_>> {
    let name = a.first().and_then(Value::as_str).ok_or("an op is an array, its name first")?;
    let want = |n: usize| -> R { if a.len() == n { Ok(()) } else { Err(format!("a {name} op has {n} parts")) } };
    Ok(match name {
        "style" => {
            want(3)?;
            if !a[2].is_object() {
                return Err("a style's definition is an object".into());
            }
            Op::Style(id(a.get(1), "style id")?, &a[2])
        }
        "unstyle" => {
            want(2)?;
            Op::Unstyle(id(a.get(1), "style id")?)
        }
        "create" => {
            want(4)?;
            let kind = a[2]
                .as_str()
                .and_then(Kind::by_name)
                .ok_or_else(|| format!("{} is no kind (Box, Text, Pressable, List ...)", a[2]))?;
            let props = match &a[3] {
                Value::Null => None,
                Value::Object(o) => Some(o),
                _ => return Err("its props are an object or null".into()),
            };
            Op::Create(id(a.get(1), "id")?, kind, props)
        }
        "set" => {
            want(3)?;
            let Value::Object(o) = &a[2] else { return Err("its props are an object".into()) };
            Op::Set(id(a.get(1), "id")?, o)
        }
        "text" => {
            want(3)?;
            let t = a[2].as_str().ok_or("its text is a string")?;
            if t.len() > caps::TEXT_BYTES {
                return Err(format!("a text is at most {} bytes", caps::TEXT_BYTES));
            }
            Op::Text(id(a.get(1), "id")?, t)
        }
        "insert" => {
            want(4)?;
            let before = int(&a[3], "before", 0, MAX_ID)?;
            Op::Insert { parent: id(a.get(1), "parent")?, id: id(a.get(2), "id")?, before }
        }
        "remove" => {
            want(2)?;
            Op::Remove(id(a.get(1), "id")?)
        }
        "reset" => {
            want(1)?;
            Op::Reset
        }
        "mount" => {
            want(4)?;
            Op::Mount(id(a.get(1), "id")?, surface(&a[2], a.get(3))?)
        }
        "unmount" => {
            want(2)?;
            Op::Unmount(id(a.get(1), "id")?)
        }
        "lifetime" => {
            want(3)?;
            #[allow(clippy::cast_possible_truncation)]
            let secs = number(&a[2], "its seconds", 0.0, 86_400.0)? as f32;
            Op::Lifetime(id(a.get(1), "id")?, secs)
        }
        "draw" => {
            if a.len() != 3 && a.len() != 4 {
                return Err("a draw op has 3 or 4 parts".into());
            }
            if !a[2].is_array() {
                return Err("its commands are an array".into());
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let at = match a.get(3) {
                None => 0,
                Some(v) => {
                    v.as_u64().filter(|n| *n <= u64::from(u32::MAX)).ok_or("its numbers' index is a whole number")?
                        as usize
                }
            };
            Op::Draw(id(a.get(1), "id")?, &a[2], at)
        }
        _ => return Err(format!("\"{name}\" is no op")),
    })
}

/// A batch's ops read (not yet checked against the tree): the first that is not well formed refuses it.
pub fn parse(batch: &Value) -> Result<Vec<Op<'_>>, Refused> {
    let Some(list) = batch.as_array() else {
        return Err(Refused { at: 0, op: "batch", why: "a batch is an array of ops".into() });
    };
    if list.len() > caps::OPS {
        return Err(Refused { at: 0, op: "batch", why: format!("a batch has at most {} ops", caps::OPS) });
    }
    let mut out = Vec::with_capacity(list.len());
    for (at, v) in list.iter().enumerate() {
        let Some(a) = v.as_array() else {
            return Err(Refused { at, op: "?", why: "an op is an array, its name first".into() });
        };
        let op_name = a.first().and_then(Value::as_str).unwrap_or("?");
        let named: &'static str = OP_NAMES.iter().find(|n| **n == op_name).copied().unwrap_or("?");
        out.push(one(a).map_err(|why| Refused { at, op: named, why })?);
    }
    Ok(out)
}

const OP_NAMES: [&str; 11] =
    ["style", "unstyle", "create", "set", "text", "insert", "remove", "reset", "mount", "unmount", "draw"];

/// What the UI thread is told of a batch kept: the same, typed and whole.
#[derive(Debug, Clone)]
pub enum Change {
    /// A style defined.
    Style(u32, Arc<StyleDef>),
    /// A style let go (no node names it).
    Unstyle(u32),
    /// A node made.
    Create(u32, Kind, Arc<NodeProps>),
    /// A node's props, whole.
    Props(u32, Arc<NodeProps>),
    /// A Text's text.
    Text(u32, Arc<str>),
    /// A node put in its place.
    Insert {
        /// Its parent.
        parent: u32,
        /// It.
        id: u32,
        /// Its sibling after (0 none).
        before: u32,
    },
    /// A node and its subtree gone.
    Remove(u32),
    /// Everything of the mod's gone.
    Reset,
    /// A root mounted.
    Mount(u32, Surface),
    /// A root unmounted.
    Unmount(u32),
    /// A Canvas's commands.
    Draw(u32, Arc<CanvasList>),
    /// A root mounted goes after these seconds, playing its exit.
    Lifetime(u32, f32),
}

impl Change {
    /// As the mod's batch said it, for `mod test`'s record of a batch: its op's name and its node (or style), and a
    /// Text's text (`["text", id, text]`).
    #[must_use]
    pub fn summary(&self) -> serde_json::Value {
        let (op, id) = match self {
            Self::Style(id, _) => ("style", *id),
            Self::Unstyle(id) => ("unstyle", *id),
            Self::Create(id, ..) => ("create", *id),
            Self::Props(id, _) => ("set", *id),
            Self::Text(id, t) => return serde_json::json!(["text", id, &**t]),
            Self::Insert { id, .. } => ("insert", *id),
            Self::Remove(id) => ("remove", *id),
            Self::Reset => return serde_json::json!(["reset"]),
            Self::Mount(id, _) => ("mount", *id),
            Self::Unmount(id) => ("unmount", *id),
            Self::Draw(id, _) => ("draw", *id),
            Self::Lifetime(id, _) => ("lifetime", *id),
        };
        serde_json::json!([op, id])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no_src(_: &str) -> R {
        Ok(())
    }

    #[test]
    fn a_batch_reads_each_op_and_names_the_first_wrong_one() {
        let b = json!([["style", 1, {"padding": 8}], ["create", 2, "Box", {"style": 1}], ["insert", 3, 2, 0],
            ["mount", 2, "hud", {"region": "top-right"}]]);
        let ops = parse(&b).unwrap();
        assert_eq!(ops.len(), 4);
        assert_eq!(ops[3], Op::Mount(2, Surface::Hud { region: 2, alone: false, anchor: None, margin: 32 }));
        let bad = json!([["create", 1, "Box", null], ["create", 2, "Div", null]]);
        let e = parse(&bad).unwrap_err();
        assert_eq!((e.at, e.op), (1, "create"));
        assert!(e.why.contains("no kind"));
        assert!(parse(&json!([["mount", 1, "window", {"region": "top"}]])).is_err());
        assert!(parse(&json!([["text", 1]])).is_err());
    }

    #[test]
    fn props_are_checked_against_the_kind() {
        let mut p = NodeProps::default();
        let o = json!({"onPress": true, "disabled": true, "style": [1, 2]});
        p.apply(Kind::Pressable, o.as_object().unwrap(), &no_src).unwrap();
        assert_eq!(p.want, want::PRESS);
        assert!(p.disabled);
        assert_eq!(p.style.as_deref(), Some(&[1, 2][..]));
        let mut q = NodeProps::default();
        let e = q.apply(Kind::Text, json!({"onPress": true}).as_object().unwrap(), &no_src).unwrap_err();
        assert!(e.contains("a Text takes no \"onPress\""));
        p.apply(Kind::Pressable, json!({"onPress": null, "disabled": null}).as_object().unwrap(), &no_src).unwrap();
        assert_eq!(p.want, 0);
        assert!(!p.disabled);
        let mut s = NodeProps::default();
        assert!(s.apply(Kind::Slider, json!({"min": 5, "max": 1}).as_object().unwrap(), &no_src).is_err());
    }

    #[test]
    fn a_cursor_is_one_of_its_names_on_what_the_pointer_finds() {
        use crate::input::cursor;
        let mut p = NodeProps::default();
        p.apply(Kind::Canvas, json!({"cursor": "crosshair"}).as_object().unwrap(), &no_src).unwrap();
        assert_eq!(p.cursor, Some(cursor::CROSSHAIR));
        p.apply(Kind::Canvas, json!({"cursor": null}).as_object().unwrap(), &no_src).unwrap();
        assert_eq!(p.cursor, None, "taken off: its kind's again");
        let e = p.apply(Kind::Canvas, json!({"cursor": "hand"}).as_object().unwrap(), &no_src).unwrap_err();
        assert!(e.contains("\"pointer\""), "{e}");
        let e = p.apply(Kind::Box, json!({"cursor": "pointer"}).as_object().unwrap(), &no_src).unwrap_err();
        assert!(e.contains("a Box takes no \"cursor\""), "{e}");
    }
}
