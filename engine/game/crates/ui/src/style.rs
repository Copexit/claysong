//! Styles: typed definitions (a mod's `styles({...})`, the `["style", sid, def]` op), the theme's tokens, and the
//! resolver that turns a node's style ids and its state into one cached resolved style.
//!
//! A resolved style ([`Computed`]) is taffy's `Style`, parley's text properties and a small [`Visual`] of what is
//! painted: a definition's keys are those fields' own names (camelCase), so there is no layout or text model of our
//! own between a mod's style and the libraries that use it. The resolver merges three things only: the base
//! properties, the state variants that apply (hover, focus, press, selected, disabled, in that order) and the theme's
//! tokens, and caches the result by (the node's style ids, its state bits). Direction is taffy's own (`direction`,
//! inherited as CSS's is): RTL runs a row from the right; the sides of `padding`, `margin`, `inset` and `border` are
//! taffy's physical ones.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use parley::{Alignment, FontStyle, FontWeight, LineHeight, TextWrapMode};
use serde_json::Value;
use taffy::prelude::*;
use taffy::style::Overflow;

use crate::anim::{self, Motion, Transitions};
use crate::caps;

/// The states a style block can be for (`MKW_UI_STATE_*` as bits), in the order their blocks apply.
pub mod state {
    /// The pointer is over it.
    pub const HOVER: u8 = 1;
    /// It (or the Pressable it is inside) has the focus.
    pub const FOCUS: u8 = 2;
    /// It is held down.
    pub const PRESS: u8 = 4;
    /// It is the selected one (`selected`, a List's item, a Tab's title).
    pub const SELECTED: u8 = 8;
    /// It is disabled.
    pub const DISABLED: u8 = 16;
    /// The blocks' names, by bit order.
    pub const NAMES: [&str; 5] = ["hover", "focus", "press", "selected", "disabled"];
}

/// A colour token of the theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorToken {
    /// The text's own.
    Ink,
    /// Text that stands out.
    InkBright,
    /// Text that stays back.
    Muted,
    /// The accent.
    Accent,
    /// Text over the accent.
    AccentInk,
    /// A danger's red.
    Danger,
    /// A warning's amber.
    Warn,
    /// A good value's green.
    Good,
    /// A box over the game.
    Surface,
    /// A box over a surface.
    SurfaceRaised,
    /// A well inside a surface.
    SurfaceSunken,
    /// A box's edge.
    Border,
    /// The focus ring.
    Focus,
    /// The game behind a window, dimmed.
    Shade,
    /// A selected value's fill.
    Selected,
    /// A row under the pointer or with the focus: the accent, faint.
    Hover,
    /// A full screen's own ground (the start-up screen's).
    Backdrop,
    /// The soft light on it, at its centre.
    BackdropGlow,
    /// The Claysong wordmark's.
    Wordmark,
    /// A card over the live game (the Insert menu's, its help card): the theme's card colour at 90%.
    Card,
    /// The same at 70%, for a compact one.
    CardCompact,
    /// Soft ink: a tab's title, a Choice's chevrons, a key cap.
    Sand,
    /// The selected tab's fill.
    Tab,
    /// A tab's under the pointer.
    TabHover,
}

impl ColorToken {
    const ALL: [(&'static str, ColorToken); 24] = [
        ("ink", ColorToken::Ink),
        ("inkBright", ColorToken::InkBright),
        ("muted", ColorToken::Muted),
        ("accent", ColorToken::Accent),
        ("accentInk", ColorToken::AccentInk),
        ("danger", ColorToken::Danger),
        ("warn", ColorToken::Warn),
        ("good", ColorToken::Good),
        ("surface", ColorToken::Surface),
        ("surfaceRaised", ColorToken::SurfaceRaised),
        ("surfaceSunken", ColorToken::SurfaceSunken),
        ("border", ColorToken::Border),
        ("focus", ColorToken::Focus),
        ("shade", ColorToken::Shade),
        ("selected", ColorToken::Selected),
        ("hover", ColorToken::Hover),
        ("backdrop", ColorToken::Backdrop),
        ("backdropGlow", ColorToken::BackdropGlow),
        ("wordmark", ColorToken::Wordmark),
        ("card", ColorToken::Card),
        ("cardCompact", ColorToken::CardCompact),
        ("sand", ColorToken::Sand),
        ("tab", ColorToken::Tab),
        ("tabHover", ColorToken::TabHover),
    ];

    /// By its name without the `$`.
    #[must_use]
    pub fn by_name(s: &str) -> Option<Self> {
        Self::ALL.iter().find(|(n, _)| *n == s).map(|(_, t)| *t)
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|(_, t)| *t == self).unwrap_or(0)
    }
}

/// A size token of the theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SizeToken {
    /// Small text.
    TextSmall,
    /// The body's.
    TextBody,
    /// Large text.
    TextLarge,
    /// A title's.
    TextTitle,
    /// A step of the spacing scale, 0 to 8.
    Space(u8),
    /// A box's corners.
    Radius,
    /// A small control's (a checkbox's).
    RadiusSmall,
    /// A bar's ends, a badge's: round all the way, or the theme's small corners.
    RadiusPill,
    /// A card's over the live game.
    RadiusCard,
    /// A tab's.
    RadiusTab,
    /// A header tab's height.
    Tab,
    /// An input's row.
    Row,
}

impl SizeToken {
    /// By its name without the `$`.
    #[must_use]
    pub fn by_name(s: &str) -> Option<Self> {
        Some(match s {
            "text.small" => SizeToken::TextSmall,
            "text.body" => SizeToken::TextBody,
            "text.large" => SizeToken::TextLarge,
            "text.title" => SizeToken::TextTitle,
            "radius" => SizeToken::Radius,
            "radius.small" => SizeToken::RadiusSmall,
            "radius.pill" => SizeToken::RadiusPill,
            "radius.card" => SizeToken::RadiusCard,
            "radius.tab" => SizeToken::RadiusTab,
            "tab" => SizeToken::Tab,
            "row" => SizeToken::Row,
            _ => {
                let n = s.strip_prefix("space.")?;
                let n: u8 = n.parse().ok()?;
                if n > 8 {
                    return None;
                }
                SizeToken::Space(n)
            }
        })
    }
}

/// A colour as a style or a draw command gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    /// Linear light, premultiplied.
    Rgba([f32; 4]),
    /// The theme's.
    Token(ColorToken),
}

/// An sRGB byte as linear light.
#[must_use]
pub fn srgb_to_linear(b: u8) -> f32 {
    let c = f32::from(b) / 255.0;
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// `#rrggbbaa` bytes (sRGB, straight alpha) as linear premultiplied.
#[must_use]
pub fn rgba8(r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    let a = f32::from(a) / 255.0;
    [srgb_to_linear(r) * a, srgb_to_linear(g) * a, srgb_to_linear(b) * a, a]
}

/// A colour's text: `"#rrggbb"`, `"#rrggbbaa"` or `"$token"`.
pub fn parse_color(s: &str) -> Result<Color, String> {
    if let Some(t) = s.strip_prefix('$') {
        return ColorToken::by_name(t)
            .map(Color::Token)
            .ok_or_else(|| format!("\"{s}\" is no colour token (\"$ink\", \"$accent\", \"$surface\" ...)"));
    }
    let hex =
        s.strip_prefix('#').filter(|h| (h.len() == 6 || h.len() == 8) && h.bytes().all(|b| b.is_ascii_hexdigit()));
    let Some(hex) = hex else {
        return Err(format!("\"{s}\" is no colour: \"#rrggbb\", \"#rrggbbaa\" or a token such as \"$accent\""));
    };
    let byte = |i: usize| hex.get(i..i + 2).and_then(|p| u8::from_str_radix(p, 16).ok()).unwrap_or(0);
    let a = if hex.len() == 8 { byte(6) } else { 255 };
    Ok(Color::Rgba(rgba8(byte(0), byte(2), byte(4), a)))
}

/// A length as a style gives it: virtual px (of the 1920 x 1080 screen), a fraction of the parent's, `auto`, or a
/// size token.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Length {
    /// Virtual px.
    Px(f32),
    /// A fraction (`"50%"` is 0.5).
    Percent(f32),
    /// The layout's own.
    #[default]
    Auto,
    /// The theme's.
    Token(SizeToken),
}

impl Length {
    /// Its px, a token's too (`Percent` and `Auto`: 0).
    #[must_use]
    pub fn px(self, theme: &Theme) -> f32 {
        match self {
            Length::Px(v) => v,
            Length::Token(t) => theme.size(t),
            _ => 0.0,
        }
    }

    fn with_auto<T: FromLength + FromPercent + TaffyAuto>(self, theme: &Theme) -> T {
        match self {
            Length::Px(v) => T::from_length(v),
            Length::Token(t) => T::from_length(theme.size(t)),
            Length::Percent(p) => T::from_percent(p),
            Length::Auto => T::AUTO,
        }
    }

    fn no_auto<T: FromLength + FromPercent>(self, theme: &Theme) -> T {
        match self {
            Length::Percent(p) => T::from_percent(p),
            l => T::from_length(l.px(theme)),
        }
    }
}

/// A box's shadow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    /// Its offset, virtual px.
    pub x: f32,
    /// Likewise, down.
    pub y: f32,
    /// Its blur radius, virtual px (sigma is half of it).
    pub blur: f32,
    /// How much larger than the box.
    pub spread: f32,
    /// Its colour.
    pub color: Color,
}

/// A box's radial gradient: `color` at its centre fading to the box's background `radius` away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gradient {
    /// Its centre across, a fraction of the box's width.
    pub x: f32,
    /// And down, of its height.
    pub y: f32,
    /// How far it reaches, virtual px.
    pub radius: f32,
    /// Its colour at the centre.
    pub color: Color,
}

/// A grid's tracks.
#[derive(Debug, Clone, PartialEq)]
pub enum Tracks {
    /// So many equal ones (`1fr` each).
    Count(u16),
    /// Each its own.
    List(Arc<[Track]>),
}

/// One grid track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Track {
    /// Virtual px.
    Px(f32),
    /// A share of the free room.
    Fr(f32),
    /// Its content's.
    Auto,
}

/// A grid line placement: a line's index, or a span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The grid's own.
    Auto,
    /// A line (1 the first; negative from the end).
    Line(i16),
    /// So many tracks.
    Span(u16),
}

/// A side of a rect property: `[left, right, top, bottom]` as taffy's `Rect` holds them; `None` keeps what was there.
pub type Sides = [Option<Length>; 4];

/// One property of a style, as read: the key's own field of taffy's `Style`, of parley's text properties, or of
/// [`Visual`], with its value still holding tokens.
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq)]
pub enum Prop {
    // (taffy::Style's)
    Display(Display),
    BoxSizing(BoxSizing),
    Position(Position),
    Direction(taffy::style::Direction),
    Overflow(Option<Overflow>, Option<Overflow>),
    Inset(Sides),
    Margin(Sides),
    Padding(Sides),
    Border(Sides),
    Size(Option<Length>, Option<Length>),
    MinSize(Option<Length>, Option<Length>),
    MaxSize(Option<Length>, Option<Length>),
    AspectRatio(Option<f32>),
    AlignItems(AlignItems),
    AlignSelf(Option<AlignItems>),
    JustifyItems(AlignItems),
    JustifySelf(Option<AlignItems>),
    AlignContent(AlignContent),
    JustifyContent(AlignContent),
    Gap(Option<Length>, Option<Length>),
    FlexDirection(FlexDirection),
    FlexWrap(FlexWrap),
    FlexBasis(Length),
    FlexGrow(f32),
    FlexShrink(f32),
    GridTemplateRows(Tracks),
    GridTemplateColumns(Tracks),
    GridAutoFlow(GridAutoFlow),
    GridRow(Place, Place),
    GridColumn(Place, Place),
    // (parley's)
    Color(Color),
    FontSize(Length),
    FontWeight(f32),
    FontStyle(FontStyle),
    LineHeight(LineHeight),
    LetterSpacing(f32),
    WordSpacing(f32),
    TextAlign(Alignment),
    TextWrapMode(TextWrapMode),
    // ([`Visual`]'s)
    Background(Color),
    BorderColor(Color),
    BorderRadius([Option<Length>; 4]),
    BoxShadow(Option<Shadow>),
    RadialGradient(Option<Gradient>),
    Opacity(f32),
    Accent(Color),
    Translate([f32; 2]),
    Scale(f32),
    Rotate(f32),
    // (animation's: [`crate::anim`])
    Transition(Transitions),
    Enter(Motion),
    Exit(Motion),
    Drift(anim::Drift),
}

/// A style's definition: its base properties, and those of each state, in the order given.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StyleDef {
    /// Always.
    pub base: Vec<Prop>,
    /// While the node is in that state ([`state::NAMES`]'s order).
    pub states: [Option<Vec<Prop>>; 5],
}

// ---- reading a definition ----

type R<T> = Result<T, String>;

#[allow(clippy::cast_possible_truncation)]
fn num(v: &Value, what: &str, lo: f64, hi: f64) -> R<f32> {
    match v.as_f64() {
        Some(n) if n.is_finite() && (lo..=hi).contains(&n) => Ok(n as f32),
        _ => Err(format!("{what} is a number from {lo} to {hi}")),
    }
}

fn word<'a>(v: &'a Value, what: &str, words: &[&str]) -> R<&'a str> {
    match v.as_str() {
        Some(s) if words.contains(&s) => Ok(s),
        _ => {
            Err(format!("{what} is one of {}", words.iter().map(|w| format!("\"{w}\"")).collect::<Vec<_>>().join(", ")))
        }
    }
}

/// A length: a number of virtual px, `"n%"`, `"auto"` (when `auto`) or `"$token"`.
pub fn length(v: &Value, what: &str, auto: bool) -> R<Length> {
    let bad = || {
        format!(
            "{what} is a number of virtual px (-{0} to {0}), \"n%\"{1} or a size token such as \"$space.2\"",
            caps::LENGTH,
            if auto { ", \"auto\"" } else { "" }
        )
    };
    match v {
        Value::Number(_) => num(v, what, -f64::from(caps::LENGTH), f64::from(caps::LENGTH)).map(Length::Px),
        Value::String(s) if auto && s == "auto" => Ok(Length::Auto),
        Value::String(s) if s.starts_with('$') => {
            s.strip_prefix('$').and_then(SizeToken::by_name).map(Length::Token).ok_or_else(bad)
        }
        Value::String(s) => {
            let p = s
                .strip_suffix('%')
                .and_then(|n| n.parse::<f32>().ok())
                .filter(|p| p.is_finite() && (0.0..=1000.0).contains(p));
            p.map(|p| Length::Percent(p / 100.0)).ok_or_else(bad)
        }
        _ => Err(bad()),
    }
}

fn color(v: &Value, what: &str) -> R<Color> {
    v.as_str()
        .ok_or_else(|| format!("{what} is a colour (\"#rrggbb\", \"#rrggbbaa\" or \"$accent\")"))
        .and_then(parse_color)
}

/// `{left, right, top, bottom}` (each optional) or one length for all four.
fn sides(v: &Value, what: &str, auto: bool) -> R<Sides> {
    match v {
        Value::Object(o) => {
            let mut out = [None; 4];
            for (k, x) in o {
                let i = ["left", "right", "top", "bottom"]
                    .iter()
                    .position(|n| n == k)
                    .ok_or_else(|| format!("{what} has no \"{k}\" (left, right, top, bottom)"))?;
                out[i] = Some(length(x, &format!("{what}.{k}"), auto)?);
            }
            Ok(out)
        }
        _ => Ok([Some(length(v, what, auto)?); 4]),
    }
}

/// `{width, height}` (each optional) or one length for both.
fn size(v: &Value, what: &str, auto: bool) -> R<(Option<Length>, Option<Length>)> {
    match v {
        Value::Object(o) => {
            let mut w = None;
            let mut h = None;
            for (k, x) in o {
                match k.as_str() {
                    "width" => w = Some(length(x, &format!("{what}.width"), auto)?),
                    "height" => h = Some(length(x, &format!("{what}.height"), auto)?),
                    _ => return Err(format!("{what} has no \"{k}\" (width, height)")),
                }
            }
            Ok((w, h))
        }
        _ => {
            let l = length(v, what, auto)?;
            Ok((Some(l), Some(l)))
        }
    }
}

fn align_items(v: &Value, what: &str) -> R<AlignItems> {
    Ok(match word(v, what, &["start", "end", "flexStart", "flexEnd", "center", "baseline", "stretch"])? {
        "start" => AlignItems::START,
        "end" => AlignItems::END,
        "flexStart" => AlignItems::FLEX_START,
        "flexEnd" => AlignItems::FLEX_END,
        "center" => AlignItems::CENTER,
        "baseline" => AlignItems::BASELINE,
        _ => AlignItems::STRETCH,
    })
}

fn align_content(v: &Value, what: &str) -> R<AlignContent> {
    let words =
        ["start", "end", "flexStart", "flexEnd", "center", "stretch", "spaceBetween", "spaceAround", "spaceEvenly"];
    Ok(match word(v, what, &words)? {
        "start" => AlignContent::START,
        "end" => AlignContent::END,
        "flexStart" => AlignContent::FLEX_START,
        "flexEnd" => AlignContent::FLEX_END,
        "center" => AlignContent::CENTER,
        "stretch" => AlignContent::STRETCH,
        "spaceBetween" => AlignContent::SPACE_BETWEEN,
        "spaceAround" => AlignContent::SPACE_AROUND,
        _ => AlignContent::SPACE_EVENLY,
    })
}

fn overflow(v: &Value, what: &str) -> R<Overflow> {
    Ok(match word(v, what, &["visible", "clip", "hidden", "scroll"])? {
        "clip" => Overflow::Clip,
        "hidden" => Overflow::Hidden,
        "scroll" => Overflow::Scroll,
        _ => Overflow::Visible,
    })
}

fn tracks(v: &Value, what: &str) -> R<Tracks> {
    if let Some(n) = v.as_u64() {
        return u16::try_from(n)
            .ok()
            .filter(|n| (1..=caps::GRID_TRACKS).contains(n))
            .map(Tracks::Count)
            .ok_or_else(|| format!("{what} is a count from 1 to {}, or an array of tracks", caps::GRID_TRACKS));
    }
    let Some(list) = v.as_array().filter(|l| !l.is_empty() && l.len() <= usize::from(caps::GRID_TRACKS)) else {
        return Err(format!(
            "{what} is a count, or an array of 1 to {} tracks (n, \"nfr\", \"auto\")",
            caps::GRID_TRACKS
        ));
    };
    let mut out = Vec::with_capacity(list.len());
    for (i, t) in list.iter().enumerate() {
        let at = format!("{what}[{i}]");
        out.push(match t {
            Value::Number(_) => Track::Px(num(t, &at, 0.0, f64::from(caps::LENGTH))?),
            Value::String(s) if s == "auto" => Track::Auto,
            Value::String(s) => {
                let fr = s
                    .strip_suffix("fr")
                    .and_then(|n| n.parse::<f32>().ok())
                    .filter(|f| f.is_finite() && (0.0..=1000.0).contains(f));
                Track::Fr(fr.ok_or_else(|| format!("{at} is a number of px, \"nfr\" or \"auto\""))?)
            }
            _ => return Err(format!("{at} is a number of px, \"nfr\" or \"auto\"")),
        });
    }
    Ok(Tracks::List(out.into()))
}

/// `{start, end}` lines, or `{span}`.
fn placement(v: &Value, what: &str) -> R<(Place, Place)> {
    let Some(o) = v.as_object() else { return Err(format!("{what} is {{start, end}} or {{span}}")) };
    let one = |k: &str| -> R<Place> {
        match o.get(k) {
            None => Ok(Place::Auto),
            Some(x) => {
                #[allow(clippy::cast_possible_truncation)]
                let n = num(x, &format!("{what}.{k}"), -64.0, 64.0)? as i16;
                Ok(Place::Line(n))
            }
        }
    };
    for k in o.keys() {
        if !["start", "end", "span"].contains(&k.as_str()) {
            return Err(format!("{what} has no \"{k}\" (start, end, span)"));
        }
    }
    if let Some(s) = o.get("span") {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let n = num(s, &format!("{what}.span"), 1.0, f64::from(caps::GRID_TRACKS))? as u16;
        return Ok((one("start")?, Place::Span(n)));
    }
    Ok((one("start")?, one("end")?))
}

fn shadow(v: &Value, what: &str) -> R<Option<Shadow>> {
    if v.is_null() {
        return Ok(None);
    }
    let Some(o) = v.as_object() else {
        return Err(format!("{what} is {{x, y, blur, spread, color}} or null"));
    };
    for k in o.keys() {
        if !["x", "y", "blur", "spread", "color"].contains(&k.as_str()) {
            return Err(format!("{what} has no \"{k}\" (x, y, blur, spread, color)"));
        }
    }
    let n = |k: &str, lo: f64| o.get(k).map_or(Ok(0.0), |v| num(v, &format!("{what}.{k}"), lo, 512.0));
    Ok(Some(Shadow {
        x: n("x", -512.0)?,
        y: n("y", -512.0)?,
        blur: n("blur", 0.0)?,
        spread: n("spread", -512.0)?,
        color: o.get("color").map_or(Ok(Color::Token(ColorToken::Shade)), |c| color(c, &format!("{what}.color")))?,
    }))
}

fn gradient(v: &Value, what: &str) -> R<Option<Gradient>> {
    if v.is_null() {
        return Ok(None);
    }
    let Some(o) = v.as_object() else {
        return Err(format!("{what} is {{x, y, radius, color}} or null"));
    };
    for k in o.keys() {
        if !["x", "y", "radius", "color"].contains(&k.as_str()) {
            return Err(format!("{what} has no \"{k}\" (x, y, radius, color)"));
        }
    }
    let n = |k: &str, d: f32, lo: f64, hi: f64| o.get(k).map_or(Ok(d), |v| num(v, &format!("{what}.{k}"), lo, hi));
    let Some(c) = o.get("color") else { return Err(format!("{what} needs a \"color\"")) };
    Ok(Some(Gradient {
        x: n("x", 0.5, -4.0, 4.0)?,
        y: n("y", 0.5, -4.0, 4.0)?,
        radius: n("radius", 0.0, 0.0, 4096.0)?,
        color: color(c, &format!("{what}.color"))?,
    }))
}

/// One property read.
#[allow(clippy::too_many_lines)]
fn property(k: &str, v: &Value) -> R<Prop> {
    Ok(match k {
        "display" => Prop::Display(match word(v, k, &["flex", "grid", "block", "none"])? {
            "grid" => Display::Grid,
            "block" => Display::Block,
            "none" => Display::None,
            _ => Display::Flex,
        }),
        "boxSizing" => Prop::BoxSizing(if word(v, k, &["borderBox", "contentBox"])? == "contentBox" {
            BoxSizing::ContentBox
        } else {
            BoxSizing::BorderBox
        }),
        "position" => Prop::Position(if word(v, k, &["relative", "absolute"])? == "absolute" {
            Position::Absolute
        } else {
            Position::Relative
        }),
        "direction" => Prop::Direction(if word(v, k, &["ltr", "rtl"])? == "rtl" {
            taffy::style::Direction::Rtl
        } else {
            taffy::style::Direction::Ltr
        }),
        "overflow" => match v {
            Value::Object(o) => {
                let ax = |a: &str| o.get(a).map(|x| overflow(x, &format!("overflow.{a}"))).transpose();
                Prop::Overflow(ax("x")?, ax("y")?)
            }
            _ => {
                let o = overflow(v, k)?;
                Prop::Overflow(Some(o), Some(o))
            }
        },
        "inset" => Prop::Inset(sides(v, k, true)?),
        "margin" => Prop::Margin(sides(v, k, true)?),
        "padding" => Prop::Padding(sides(v, k, false)?),
        "border" => Prop::Border(sides(v, k, false)?),
        "size" => {
            let (w, h) = size(v, k, true)?;
            Prop::Size(w, h)
        }
        "minSize" => {
            let (w, h) = size(v, k, true)?;
            Prop::MinSize(w, h)
        }
        "maxSize" => {
            let (w, h) = size(v, k, true)?;
            Prop::MaxSize(w, h)
        }
        "aspectRatio" => Prop::AspectRatio(if v.is_null() { None } else { Some(num(v, k, 0.01, 100.0)?) }),
        "alignItems" => Prop::AlignItems(align_items(v, k)?),
        "alignSelf" => Prop::AlignSelf(if *v == "auto" { None } else { Some(align_items(v, k)?) }),
        "justifyItems" => Prop::JustifyItems(align_items(v, k)?),
        "justifySelf" => Prop::JustifySelf(if *v == "auto" { None } else { Some(align_items(v, k)?) }),
        "alignContent" => Prop::AlignContent(align_content(v, k)?),
        "justifyContent" => Prop::JustifyContent(align_content(v, k)?),
        "gap" => {
            let (w, h) = size(v, k, false)?;
            Prop::Gap(w, h)
        }
        "flexDirection" => Prop::FlexDirection(match word(v, k, &["row", "column", "rowReverse", "columnReverse"])? {
            "row" => FlexDirection::Row,
            "rowReverse" => FlexDirection::RowReverse,
            "columnReverse" => FlexDirection::ColumnReverse,
            _ => FlexDirection::Column,
        }),
        "flexWrap" => Prop::FlexWrap(match word(v, k, &["noWrap", "wrap", "wrapReverse"])? {
            "wrap" => FlexWrap::Wrap,
            "wrapReverse" => FlexWrap::WrapReverse,
            _ => FlexWrap::NoWrap,
        }),
        "flexBasis" => Prop::FlexBasis(length(v, k, true)?),
        "flexGrow" => Prop::FlexGrow(num(v, k, 0.0, 64.0)?),
        "flexShrink" => Prop::FlexShrink(num(v, k, 0.0, 64.0)?),
        "gridTemplateRows" => Prop::GridTemplateRows(tracks(v, k)?),
        "gridTemplateColumns" => Prop::GridTemplateColumns(tracks(v, k)?),
        "gridAutoFlow" => Prop::GridAutoFlow(match word(v, k, &["row", "column", "rowDense", "columnDense"])? {
            "column" => GridAutoFlow::Column,
            "rowDense" => GridAutoFlow::RowDense,
            "columnDense" => GridAutoFlow::ColumnDense,
            _ => GridAutoFlow::Row,
        }),
        "gridRow" => {
            let (s, e) = placement(v, k)?;
            Prop::GridRow(s, e)
        }
        "gridColumn" => {
            let (s, e) = placement(v, k)?;
            Prop::GridColumn(s, e)
        }
        "color" => Prop::Color(color(v, k)?),
        "fontSize" => {
            let l = length(v, k, false)?;
            if let Length::Px(px) = l
                && !(caps::TEXT_PX_MIN..=caps::TEXT_PX_MAX).contains(&px)
            {
                return Err(format!(
                    "fontSize is from {} to {} virtual px, or a token",
                    caps::TEXT_PX_MIN,
                    caps::TEXT_PX_MAX
                ));
            }
            if matches!(l, Length::Percent(_)) {
                return Err("fontSize is virtual px or a token such as \"$text.body\"".into());
            }
            Prop::FontSize(l)
        }
        "fontWeight" => Prop::FontWeight(match v {
            Value::String(s) if s == "normal" => 400.0,
            Value::String(s) if s == "bold" => 700.0,
            _ => num(v, k, 100.0, 900.0).map_err(|_| "fontWeight is 100 to 900, \"normal\" or \"bold\"".to_string())?,
        }),
        "fontStyle" => Prop::FontStyle(if word(v, k, &["normal", "italic"])? == "italic" {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        }),
        "lineHeight" => Prop::LineHeight(match v {
            Value::Object(o) if o.len() == 1 && o.contains_key("px") => {
                LineHeight::Absolute(num(&o["px"], "lineHeight.px", 1.0, 512.0)?)
            }
            _ => LineHeight::FontSizeRelative(
                num(v, k, 0.5, 4.0)
                    .map_err(|_| "lineHeight is a multiple of the size (0.5 to 4) or {px}".to_string())?,
            ),
        }),
        "letterSpacing" => Prop::LetterSpacing(num(v, k, -64.0, 64.0)?),
        "wordSpacing" => Prop::WordSpacing(num(v, k, -64.0, 64.0)?),
        "textAlign" => Prop::TextAlign(match word(v, k, &["start", "end", "left", "right", "center", "justify"])? {
            "end" => Alignment::End,
            "left" => Alignment::Left,
            "right" => Alignment::Right,
            "center" => Alignment::Center,
            "justify" => Alignment::Justify,
            _ => Alignment::Start,
        }),
        "textWrapMode" => Prop::TextWrapMode(if word(v, k, &["wrap", "noWrap"])? == "noWrap" {
            TextWrapMode::NoWrap
        } else {
            TextWrapMode::Wrap
        }),
        "background" => Prop::Background(color(v, k)?),
        "borderColor" => Prop::BorderColor(color(v, k)?),
        "borderRadius" => Prop::BorderRadius(match v {
            Value::Object(o) => {
                let mut r = [None; 4];
                for (key, x) in o {
                    let i =
                        ["topLeft", "topRight", "bottomRight", "bottomLeft"].iter().position(|n| n == key).ok_or_else(
                            || format!("borderRadius has no \"{key}\" (topLeft, topRight, bottomRight, bottomLeft)"),
                        )?;
                    r[i] = Some(length(x, &format!("borderRadius.{key}"), false)?);
                }
                r
            }
            _ => [Some(length(v, k, false)?); 4],
        }),
        "boxShadow" => Prop::BoxShadow(shadow(v, k)?),
        "radialGradient" => Prop::RadialGradient(gradient(v, k)?),
        "opacity" => Prop::Opacity(num(v, k, 0.0, 1.0)?),
        "accent" => Prop::Accent(color(v, k)?),
        "translate" => Prop::Translate(anim::point(v, k)?),
        "scale" => Prop::Scale(num(v, k, 0.0, 16.0)?),
        "rotate" => Prop::Rotate(num(v, k, -360.0, 360.0)?),
        "transition" => Prop::Transition(anim::transitions(v, k)?),
        "enter" => Prop::Enter(anim::motion(v, k, false)?),
        "exit" => Prop::Exit(anim::motion(v, k, true)?),
        "drift" => Prop::Drift(anim::drift(v, k)?),
        _ => return Err(format!("a style has no property \"{k}\"")),
    })
}

/// A definition's base properties, and each state's block (hover, focus, press, selected, disabled).
type Blocks = (Vec<Prop>, [Option<Vec<Prop>>; 5]);

fn block(v: &Value, what: &str, states: bool) -> R<Blocks> {
    let Some(o) = v.as_object() else {
        return Err(format!("{what} is an object of properties"));
    };
    if o.len() > caps::STYLE_PROPS {
        return Err(format!("{what} has more than {} properties", caps::STYLE_PROPS));
    }
    let mut base = Vec::with_capacity(o.len());
    let mut st: [Option<Vec<Prop>>; 5] = Default::default();
    for (k, x) in o {
        if x.is_null() && !["boxShadow", "radialGradient", "aspectRatio"].contains(&k.as_str()) {
            continue; // (null: the property not given)
        }
        if let Some(i) = state::NAMES.iter().position(|n| n == k) {
            if !states {
                return Err(format!("{what}: a state block ({k}) holds properties only, not another state"));
            }
            st[i] = Some(block(x, &format!("{what}.{k}"), false)?.0);
            continue;
        }
        base.push(property(k, x).map_err(|e| format!("{what}: {e}"))?);
    }
    Ok((base, st))
}

/// A definition read: a `["style", sid, def]` op's `def`.
pub fn parse_def(v: &Value) -> R<StyleDef> {
    let (base, states) = block(v, "the style", true)?;
    Ok(StyleDef { base, states })
}

// ---- the theme ----

/// The theme the player chose (the Menu theme), as tokens' values; `generation` changes with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// One more each time it changes.
    pub generation: u64,
    colors: [[f32; 4]; 24],
    corners: Corners,
}

/// A theme's corners, virtual px: the `$radius` tokens' values.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Corners {
    small: f32,
    radius: f32,
    tab: f32,
    card: f32,
    pill: f32,
}

/// The Modern themes' (the card's the launcher's side card's, 14 of its px).
const MODERN: Corners = Corners { small: 7.0, radius: 10.0, tab: 11.0, card: 19.0, pill: 999.0 };

/// Classic's: a bit rounded, less than the Modern themes' at every step.
const CLASSIC: Corners = Corners { small: 3.0, radius: 4.0, tab: 5.0, card: 8.0, pill: 6.0 };

/// The spacing scale, virtual px.
pub const SPACE: [f32; 9] = [0.0, 4.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0];

impl Theme {
    /// Modern dark (`vk_ui_theme.h` `set_theme(kModernDark)`).
    #[must_use]
    pub fn modern_dark() -> Self {
        // (the Claysong Launcher's palette, docs: Claysong design system's "Launcher palette": a warm dark brown, cream
        //  ink, mustard focus and selection, light gold accents, sage for what is on)
        Self {
            generation: 1,
            colors: [
                rgba8(242, 227, 198, 255), // ink: cream
                rgba8(255, 246, 229, 255), // inkBright
                rgba8(196, 176, 146, 255), // muted: muted sand
                rgba8(227, 180, 81, 255),  // accent: light gold
                rgba8(26, 18, 9, 255),     // accentInk
                rgba8(214, 118, 86, 255),  // danger: russet, lighter to read on brown
                rgba8(216, 168, 64, 255),  // warn: mustard
                rgba8(169, 196, 126, 255), // good: light sage
                rgba8(33, 23, 16, 250),    // surface: the launcher's page
                rgba8(51, 38, 27, 245),    // surfaceRaised: its card
                rgba8(22, 16, 11, 250),    // surfaceSunken: its well
                rgba8(75, 59, 46, 255),    // border: its line
                rgba8(216, 168, 64, 255),  // focus: mustard
                rgba8(8, 5, 3, 185),       // shade
                rgba8(216, 168, 64, 255),  // selected
                rgba8(216, 168, 64, 30),   // hover: mustard, faint
                rgba8(13, 10, 8, 255),     // backdrop: its black
                rgba8(45, 29, 18, 255),    // backdropGlow
                rgba8(242, 227, 198, 255), // wordmark
                rgba8(13, 10, 8, 230),     // card: the launcher's side card (its black), at 90%
                rgba8(13, 10, 8, 179),     // cardCompact: at 70%
                rgba8(216, 188, 140, 255), // sand
                rgba8(33, 23, 16, 255),    // tab: the launcher's page
                rgba8(22, 16, 11, 255),    // tabHover: its well
            ],
            corners: MODERN,
        }
    }

    /// Modern blue: the menu's palette before the launcher's (slate greys, a soft blue for the focus and selection),
    /// on the new layout and controls.
    #[must_use]
    pub fn modern_blue() -> Self {
        Self {
            generation: 1,
            colors: [
                rgba8(226, 230, 238, 255), // ink
                rgba8(255, 255, 255, 255), // inkBright
                rgba8(140, 148, 164, 255), // muted
                rgba8(138, 174, 255, 255), // accent: soft blue
                rgba8(8, 14, 32, 255),     // accentInk
                rgba8(236, 110, 90, 255),  // danger
                rgba8(224, 160, 64, 255),  // warn
                rgba8(95, 208, 138, 255),  // good
                rgba8(21, 23, 30, 250),    // surface: slate
                rgba8(29, 32, 41, 238),    // surfaceRaised
                rgba8(10, 12, 17, 245),    // surfaceSunken
                rgba8(255, 255, 255, 64),  // border
                rgba8(110, 148, 250, 255), // focus
                rgba8(5, 6, 9, 185),       // shade
                rgba8(110, 148, 250, 255), // selected
                rgba8(138, 174, 255, 44),  // hover
                rgba8(8, 9, 12, 255),      // backdrop
                rgba8(14, 18, 29, 255),    // backdropGlow
                rgba8(236, 240, 248, 255), // wordmark
                rgba8(14, 16, 21, 230),    // card: its dark slate, at 90%
                rgba8(14, 16, 21, 179),    // cardCompact: at 70%
                rgba8(190, 197, 210, 255), // sand
                rgba8(38, 42, 54, 255),    // tab
                rgba8(24, 27, 35, 255),    // tabHover
            ],
            corners: MODERN,
        }
    }

    /// Classic (the game's own pause menu's tan and gold).
    #[must_use]
    pub fn classic() -> Self {
        Self {
            generation: 1,
            colors: [
                rgba8(240, 232, 214, 255),
                rgba8(255, 250, 240, 255),
                rgba8(168, 156, 136, 255),
                rgba8(214, 170, 96, 255),
                rgba8(36, 24, 8, 255),
                rgba8(236, 110, 90, 255),
                rgba8(224, 160, 64, 255),
                rgba8(95, 208, 138, 255),
                rgba8(36, 28, 19, 248),
                rgba8(60, 47, 32, 240),
                rgba8(20, 15, 9, 248),
                rgba8(122, 98, 64, 170),
                rgba8(222, 152, 40, 255),
                rgba8(8, 5, 2, 185),
                rgba8(222, 152, 40, 255),
                rgba8(214, 170, 96, 52),
                rgba8(14, 10, 6, 255),
                rgba8(25, 18, 10, 255),
                rgba8(246, 232, 204, 255),
                rgba8(26, 20, 13, 230),    // card
                rgba8(26, 20, 13, 179),    // cardCompact
                rgba8(214, 204, 184, 255), // sand
                rgba8(60, 47, 32, 255),    // tab
                rgba8(36, 28, 19, 255),    // tabHover
            ],
            corners: CLASSIC,
        }
    }

    /// By the Menu theme's number (0 Modern dark, 1 Classic, 2 Modern blue), its generation `generation`.
    #[must_use]
    pub fn by_number(n: i32, generation: u64) -> Self {
        let mut t = match n {
            1 => Self::classic(),
            2 => Self::modern_blue(),
            _ => Self::modern_dark(),
        };
        t.generation = generation;
        t
    }

    /// A colour's value.
    #[must_use]
    pub fn color(&self, c: Color) -> [f32; 4] {
        match c {
            Color::Rgba(v) => v,
            Color::Token(t) => self.colors[t.index()],
        }
    }

    /// A size token's virtual px.
    #[must_use]
    pub fn size(&self, t: SizeToken) -> f32 {
        match t {
            SizeToken::TextSmall => 21.0,
            SizeToken::TextBody => 27.0,
            SizeToken::TextLarge => 32.0,
            SizeToken::TextTitle => 36.0,
            SizeToken::Space(n) => SPACE.get(usize::from(n)).copied().unwrap_or(0.0),
            SizeToken::Radius => self.corners.radius,
            SizeToken::RadiusSmall => self.corners.small,
            SizeToken::RadiusPill => self.corners.pill,
            SizeToken::RadiusCard => self.corners.card,
            SizeToken::RadiusTab => self.corners.tab,
            SizeToken::Tab => 57.0,
            SizeToken::Row => 60.0,
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::modern_dark()
    }
}

// ---- resolving ----

/// What a style paints that is neither layout nor text: the box's fill, its border's colour (its widths are the
/// layout's `border`), its corners, its shadow, its opacity, and a widget's accent. Values made concrete.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Visual {
    /// Linear, premultiplied (transparent: none).
    pub background: [f32; 4],
    /// Likewise.
    pub border_color: [f32; 4],
    /// Corners, virtual px: top-left, top-right, bottom-right, bottom-left.
    pub radius: [f32; 4],
    /// Its shadow and its colour.
    pub shadow: Option<(Shadow, [f32; 4])>,
    /// Its radial gradient and that one's centre colour (linear, premultiplied).
    pub gradient: Option<(Gradient, [f32; 4])>,
    /// 0 to 1: the node and what is under it.
    pub opacity: f32,
    /// A widget's fill, thumb, caret and selection.
    pub accent: [f32; 4],
    /// Its move as painted (and its children's), virtual px: no place in the layout.
    pub translate: [f32; 2],
    /// Its scale as painted (and its children's), about its middle (1 none).
    pub scale: f32,
    /// An Icon's turn about its middle, degrees clockwise.
    pub rotate: f32,
}

/// The text's properties a style gives (parley's), each `None` when it gives none: a Text inherits those from its
/// parent ([`Inherited::child`]).
#[allow(missing_docs)]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextProps {
    pub color: Option<[f32; 4]>,
    pub font_size: Option<f32>,
    pub font_weight: Option<FontWeight>,
    pub font_style: Option<FontStyle>,
    pub line_height: Option<LineHeight>,
    pub letter_spacing: Option<f32>,
    pub word_spacing: Option<f32>,
    pub align: Option<Alignment>,
    pub wrap: Option<TextWrapMode>,
}

/// A node's style resolved: taffy's `Style`, parley's text properties, and [`Visual`] (game/DESIGN.md, "Styles").
#[derive(Debug, Clone)]
pub struct Computed {
    /// The layout, as taffy takes it.
    pub layout: Style,
    /// The text's.
    pub text: TextProps,
    /// The paint's.
    pub visual: Visual,
    /// The style gives `direction` (else it is the parent's).
    pub direction_set: bool,
    /// The style gives `flexDirection` (else a Window's and a Scroll's children run down, a Box's across).
    pub flex_direction_set: bool,
    /// Its `transition`s, property by property.
    pub transition: Option<Transitions>,
    /// Its `enter`: played as it first shows.
    pub enter: Option<Motion>,
    /// Its `exit`: played as it goes (a HUD root's, a window's).
    pub exit: Option<Motion>,
    /// Its `drift`: a move at a constant speed, every present.
    pub drift: Option<anim::Drift>,
}

impl Default for Computed {
    fn default() -> Self {
        Self {
            layout: Style { position: Position::Relative, ..Style::default() },
            text: TextProps::default(),
            visual: Visual { opacity: 1.0, scale: 1.0, ..Visual::default() },
            direction_set: false,
            flex_direction_set: false,
            transition: None,
            enter: None,
            exit: None,
            drift: None,
        }
    }
}

fn track_list(t: &Tracks) -> Vec<GridTemplateComponent<String>> {
    match t {
        Tracks::Count(n) => evenly_sized_tracks(*n),
        Tracks::List(l) => l
            .iter()
            .map(|t| match *t {
                Track::Px(v) => GridTemplateComponent::from_length(v),
                Track::Fr(f) => GridTemplateComponent::from_fr(f),
                Track::Auto => GridTemplateComponent::AUTO,
            })
            .collect(),
    }
}

fn grid_place(p: Place) -> GridPlacement<String> {
    match p {
        Place::Auto => GridPlacement::Auto,
        Place::Line(i) => line(i),
        Place::Span(n) => span(n),
    }
}

impl Computed {
    #[allow(clippy::too_many_lines)]
    fn apply(&mut self, p: &Prop, theme: &Theme) {
        let s = &mut self.layout;
        let side = |r: &mut taffy::geometry::Rect<LengthPercentageAuto>, v: &Sides| {
            for (i, x) in v.iter().enumerate() {
                if let Some(l) = x {
                    let val = l.with_auto(theme);
                    match i {
                        0 => r.left = val,
                        1 => r.right = val,
                        2 => r.top = val,
                        _ => r.bottom = val,
                    }
                }
            }
        };
        let side_lp = |r: &mut taffy::geometry::Rect<LengthPercentage>, v: &Sides| {
            for (i, x) in v.iter().enumerate() {
                if let Some(l) = x {
                    let val = l.no_auto(theme);
                    match i {
                        0 => r.left = val,
                        1 => r.right = val,
                        2 => r.top = val,
                        _ => r.bottom = val,
                    }
                }
            }
        };
        match p {
            Prop::Display(d) => s.display = *d,
            Prop::BoxSizing(b) => s.box_sizing = *b,
            Prop::Position(x) => s.position = *x,
            Prop::Direction(d) => {
                s.direction = *d;
                self.direction_set = true;
            }
            Prop::Overflow(x, y) => {
                if let Some(x) = x {
                    s.overflow.x = *x;
                }
                if let Some(y) = y {
                    s.overflow.y = *y;
                }
            }
            Prop::Inset(v) => side(&mut s.inset, v),
            Prop::Margin(v) => side(&mut s.margin, v),
            Prop::Padding(v) => side_lp(&mut s.padding, v),
            Prop::Border(v) => side_lp(&mut s.border, v),
            Prop::Size(w, h) => {
                if let Some(w) = w {
                    s.size.width = w.with_auto(theme);
                }
                if let Some(h) = h {
                    s.size.height = h.with_auto(theme);
                }
            }
            Prop::MinSize(w, h) => {
                if let Some(w) = w {
                    s.min_size.width = w.with_auto(theme);
                }
                if let Some(h) = h {
                    s.min_size.height = h.with_auto(theme);
                }
            }
            Prop::MaxSize(w, h) => {
                if let Some(w) = w {
                    s.max_size.width = w.with_auto(theme);
                }
                if let Some(h) = h {
                    s.max_size.height = h.with_auto(theme);
                }
            }
            Prop::AspectRatio(a) => s.aspect_ratio = *a,
            Prop::AlignItems(a) => s.align_items = *a,
            Prop::AlignSelf(a) => s.align_self = *a,
            Prop::JustifyItems(a) => s.justify_items = *a,
            Prop::JustifySelf(a) => s.justify_self = *a,
            Prop::AlignContent(a) => s.align_content = *a,
            Prop::JustifyContent(a) => s.justify_content = *a,
            Prop::Gap(w, h) => {
                if let Some(w) = w {
                    s.gap.width = w.no_auto(theme);
                }
                if let Some(h) = h {
                    s.gap.height = h.no_auto(theme);
                }
            }
            Prop::FlexDirection(d) => {
                s.flex_direction = *d;
                self.flex_direction_set = true;
            }
            Prop::FlexWrap(w) => s.flex_wrap = *w,
            Prop::FlexBasis(b) => s.flex_basis = b.with_auto(theme),
            Prop::FlexGrow(g) => s.flex_grow = *g,
            Prop::FlexShrink(g) => s.flex_shrink = *g,
            Prop::GridTemplateRows(t) => s.grid_template_rows = track_list(t),
            Prop::GridTemplateColumns(t) => s.grid_template_columns = track_list(t),
            Prop::GridAutoFlow(f) => s.grid_auto_flow = *f,
            Prop::GridRow(a, b) => s.grid_row = taffy::geometry::Line { start: grid_place(*a), end: grid_place(*b) },
            Prop::GridColumn(a, b) => {
                s.grid_column = taffy::geometry::Line { start: grid_place(*a), end: grid_place(*b) };
            }
            Prop::Color(c) => self.text.color = Some(theme.color(*c)),
            Prop::FontSize(l) => self.text.font_size = Some(l.px(theme)),
            Prop::FontWeight(w) => self.text.font_weight = Some(FontWeight::new(*w)),
            Prop::FontStyle(f) => self.text.font_style = Some(*f),
            Prop::LineHeight(l) => self.text.line_height = Some(*l),
            Prop::LetterSpacing(v) => self.text.letter_spacing = Some(*v),
            Prop::WordSpacing(v) => self.text.word_spacing = Some(*v),
            Prop::TextAlign(a) => self.text.align = Some(*a),
            Prop::TextWrapMode(w) => self.text.wrap = Some(*w),
            Prop::Background(c) => self.visual.background = theme.color(*c),
            Prop::BorderColor(c) => self.visual.border_color = theme.color(*c),
            Prop::BorderRadius(r) => {
                for (i, x) in r.iter().enumerate() {
                    if let Some(l) = x {
                        self.visual.radius[i] = l.px(theme);
                    }
                }
            }
            Prop::BoxShadow(sh) => self.visual.shadow = sh.map(|s| (s, theme.color(s.color))),
            Prop::RadialGradient(g) => self.visual.gradient = g.map(|g| (g, theme.color(g.color))),
            Prop::Opacity(o) => self.visual.opacity = *o,
            Prop::Accent(c) => self.visual.accent = theme.color(*c),
            Prop::Translate(t) => self.visual.translate = *t,
            Prop::Scale(k) => self.visual.scale = *k,
            Prop::Rotate(d) => self.visual.rotate = *d,
            Prop::Transition(t) => self.transition.get_or_insert_with(Transitions::default).merge(t),
            Prop::Enter(m) => self.enter = Some(*m),
            Prop::Exit(m) => self.exit = Some(*m),
            Prop::Drift(d) => self.drift = Some(*d),
        }
    }

    /// It animates (a transition or an enter).
    #[must_use]
    pub fn animates(&self) -> bool {
        self.transition.is_some() || self.enter.is_some() || self.drift.is_some()
    }

    /// It cuts what is under it (`overflow` other than visible).
    #[must_use]
    pub fn clips(&self) -> bool {
        self.layout.overflow.x != Overflow::Visible || self.layout.overflow.y != Overflow::Visible
    }
}

/// What a node inherits from its parent, made concrete.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inherited {
    /// The text's colour.
    pub color: [f32; 4],
    /// Its size, virtual px.
    pub font_size: f32,
    /// Its weight.
    pub font_weight: f32,
    /// Italic.
    pub italic: bool,
    /// Its lines' height, a multiple of its size.
    pub line_height: f32,
    /// Between letters, virtual px.
    pub letter_spacing: f32,
    /// Between words, virtual px.
    pub word_spacing: f32,
    /// Its lines across.
    pub align: Alignment,
    /// It wraps.
    pub wrap: bool,
    /// The direction.
    pub direction: Direction,
}

impl Inherited {
    /// At a root: the theme's ink at the body's size, left to right.
    #[must_use]
    pub fn root(theme: &Theme) -> Self {
        Self {
            color: theme.color(Color::Token(ColorToken::Ink)),
            font_size: theme.size(SizeToken::TextBody),
            font_weight: 400.0,
            italic: false,
            line_height: 1.3,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            align: Alignment::Start,
            wrap: true,
            direction: Direction::Ltr,
        }
    }

    /// A child's, with its own style's.
    #[must_use]
    pub fn child(&self, c: &Computed) -> Self {
        let t = &c.text;
        let font_size = t.font_size.unwrap_or(self.font_size);
        Self {
            color: t.color.unwrap_or(self.color),
            font_size,
            font_weight: t.font_weight.map_or(self.font_weight, FontWeight::value),
            italic: t.font_style.map_or(self.italic, |s| s != FontStyle::Normal),
            line_height: match t.line_height {
                Some(LineHeight::FontSizeRelative(m) | LineHeight::MetricsRelative(m)) => m,
                Some(LineHeight::Absolute(px)) if font_size > 0.0 => px / font_size,
                _ => self.line_height,
            },
            letter_spacing: t.letter_spacing.unwrap_or(self.letter_spacing),
            word_spacing: t.word_spacing.unwrap_or(self.word_spacing),
            align: t.align.unwrap_or(self.align),
            wrap: t.wrap.map_or(self.wrap, |w| w == TextWrapMode::Wrap),
            direction: if c.direction_set {
                if c.layout.direction.is_rtl() { Direction::Rtl } else { Direction::Ltr }
            } else {
                self.direction
            },
        }
    }
}

/// Which way the text and the inline axis run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    /// Left to right.
    #[default]
    Ltr,
    /// Right to left.
    Rtl,
}

/// A mod's styles by id, and the cache of resolved ones by (its style ids, the state bits that matter).
#[derive(Debug, Default)]
pub struct Resolver {
    defs: HashMap<u32, Arc<StyleDef>>,
    cache: HashMap<(Arc<[u32]>, u8), Rc<Computed>>,
    theme_generation: u64,
    /// Resolutions done (not found in the cache), for the metrics.
    pub misses: u64,
}

impl Resolver {
    /// A style defined.
    pub fn define(&mut self, sid: u32, def: Arc<StyleDef>) {
        self.defs.insert(sid, def);
    }

    /// Whether style `sid` is defined.
    #[must_use]
    pub fn has(&self, sid: u32) -> bool {
        self.defs.contains_key(&sid)
    }

    /// A style let go, and the resolutions that named it.
    pub fn undefine(&mut self, sid: u32) {
        if self.defs.remove(&sid).is_some() {
            self.cache.retain(|(ids, _), _| !ids.contains(&sid));
        }
    }

    /// Every style and every resolution gone (a reset).
    pub fn clear(&mut self) {
        self.defs.clear();
        self.cache.clear();
    }

    /// Styles defined.
    #[must_use]
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    /// None.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    /// Whether `ids` say `display: "none"`, whatever the state (the last of them that says).
    #[must_use]
    pub fn gone(&self, ids: &[u32]) -> bool {
        let of = |id: &u32| self.defs.get(id).into_iter().flat_map(|d| d.base.iter());
        let mut display = ids.iter().flat_map(of).filter_map(|p| match p {
            Prop::Display(d) => Some(*d),
            _ => None,
        });
        display.next_back() == Some(Display::None)
    }

    /// `ids` in `state` under `theme`: the base properties of each in order, then each state's that applies (hover,
    /// focus, press, selected, disabled), the tokens made values; cached until the theme changes.
    pub fn resolve(&mut self, ids: &Arc<[u32]>, state: u8, theme: &Theme) -> Rc<Computed> {
        if self.theme_generation != theme.generation {
            self.theme_generation = theme.generation;
            self.cache.clear();
        }
        // (only the states some block of these styles is for matter: a node hovered with no hover block shares the
        //  plain one)
        let used = ids.iter().filter_map(|i| self.defs.get(i)).fold(0u8, |m, d| {
            d.states.iter().enumerate().fold(m, |m, (b, s)| if s.is_some() { m | (1 << b) } else { m })
        });
        let state = state & used;
        if let Some(c) = self.cache.get(&(Arc::clone(ids), state)) {
            return Rc::clone(c);
        }
        self.misses += 1;
        let mut c = Computed::default();
        c.visual.accent = theme.color(Color::Token(ColorToken::Accent));
        for i in ids.iter() {
            if let Some(d) = self.defs.get(i) {
                for p in &d.base {
                    c.apply(p, theme);
                }
            }
        }
        for b in 0..5 {
            if state & (1 << b) == 0 {
                continue;
            }
            for i in ids.iter() {
                if let Some(Some(s)) = self.defs.get(i).map(|d| &d.states[b]) {
                    for p in s {
                        c.apply(p, theme);
                    }
                }
            }
        }
        // (an Rc: taffy's Style is neither Send nor Sync, and the resolver and the layouts are the UI thread's alone)
        let c = Rc::new(c);
        if self.cache.len() >= caps::STYLE_CACHE {
            self.cache.clear();
        }
        self.cache.insert((Arc::clone(ids), state), Rc::clone(&c));
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn colours_are_linear_and_premultiplied() {
        let Color::Rgba(c) = parse_color("#ffffff80").unwrap() else { panic!() };
        assert!((c[3] - 128.0 / 255.0).abs() < 1e-6);
        assert!((c[0] - c[3]).abs() < 1e-6);
        let Color::Rgba(g) = parse_color("#808080").unwrap() else { panic!() };
        assert!((g[0] - 0.2158).abs() < 1e-3);
        assert_eq!(parse_color("$accent"), Ok(Color::Token(ColorToken::Accent)));
        assert!(parse_color("$nope").is_err());
        assert!(parse_color("red").is_err());
    }

    #[test]
    fn a_definitions_keys_are_taffys_parleys_and_the_visuals() {
        let d = parse_def(&json!({
            "padding": {"left": 8, "top": 4}, "size": {"width": "50%"}, "flexDirection": "row",
            "fontSize": "$text.title", "borderRadius": "$radius", "background": "$surface",
            "focus": { "background": "$accent" }, "disabled": { "opacity": 0.5 }
        }))
        .unwrap();
        assert_eq!(d.base.len(), 6);
        assert!(d.states[1].is_some() && d.states[4].is_some() && d.states[0].is_none());
        assert!(parse_def(&json!({ "focus": { "hover": {} } })).is_err());
        assert!(parse_def(&json!({ "colour": "#fff" })).unwrap_err().contains("no property \"colour\""));
        assert!(parse_def(&json!({ "fontSize": 200 })).is_err());
        assert!(parse_def(&json!({ "padding": {"start": 1} })).is_err());
    }

    #[test]
    fn the_resolver_merges_in_order_and_caches_by_the_states_that_matter() {
        let mut r = Resolver::default();
        r.define(
            1,
            Arc::new(parse_def(&json!({ "background": "#ff0000", "focus": { "background": "#00ff00" } })).unwrap()),
        );
        r.define(2, Arc::new(parse_def(&json!({ "border": 2, "padding": {"left": 6} })).unwrap()));
        let t = Theme::default();
        let ids: Arc<[u32]> = Arc::from([1, 2]);
        let plain = r.resolve(&ids, 0, &t);
        let hover = r.resolve(&ids, state::HOVER, &t);
        assert!(Rc::ptr_eq(&plain, &hover), "no hover block: the plain one");
        let focus = r.resolve(&ids, state::FOCUS, &t);
        assert_eq!(focus.visual.background, rgba8(0, 255, 0, 255));
        assert_eq!(plain.layout.border.left, LengthPercentage::length(2.0));
        assert_eq!(plain.layout.padding.left, LengthPercentage::length(6.0));
        assert_eq!(plain.layout.padding.top, LengthPercentage::length(0.0));
        assert_eq!(r.misses, 2);
        let again = r.resolve(&ids, 0, &Theme::by_number(1, 2));
        assert!(!Rc::ptr_eq(&plain, &again), "a new theme resolves again");
    }

    #[test]
    fn the_menu_themes_by_number_each_a_full_token_set() {
        let all = [Theme::by_number(0, 1), Theme::by_number(1, 1), Theme::by_number(2, 1)];
        assert_eq!(all[0], Theme::modern_dark());
        assert_eq!(all[1], Theme::classic());
        assert_eq!(all[2], Theme::modern_blue());
        assert_eq!(Theme::by_number(9, 1), Theme::modern_dark(), "an unknown number: the default");
        for t in &all {
            assert!(t.colors.iter().all(|c| c[3] > 0.0), "every token set: {t:?}");
        }
        // (Modern blue: the slate surface and the soft blue focus of the menu before the launcher's palette)
        assert_eq!(all[2].color(Color::Token(ColorToken::Surface)), rgba8(21, 23, 30, 250));
        assert_eq!(all[2].color(Color::Token(ColorToken::Focus)), rgba8(110, 148, 250, 255));
    }

    #[test]
    fn the_themes_corners_the_moderns_the_same_classics_smaller_at_every_step() {
        let [dark, classic, blue] = [Theme::modern_dark(), Theme::classic(), Theme::modern_blue()];
        for t in [
            SizeToken::RadiusSmall,
            SizeToken::Radius,
            SizeToken::RadiusTab,
            SizeToken::RadiusCard,
            SizeToken::RadiusPill,
        ] {
            let (d, c, b) = (dark.size(t), classic.size(t), blue.size(t));
            assert!((d - b).abs() < f32::EPSILON, "{t:?}: Modern blue's {b}, Modern dark's {d}");
            assert!(c > 0.0 && c < d, "{t:?}: Classic a bit rounded, less than the others: {c}, {d}");
        }
    }

    #[test]
    fn text_and_direction_are_inherited() {
        let t = Theme::default();
        let mut r = Resolver::default();
        r.define(1, Arc::new(parse_def(&json!({ "fontSize": "$text.title", "direction": "rtl" })).unwrap()));
        let c = r.resolve(&Arc::from([1]), 0, &t);
        let root = Inherited::root(&t);
        let k = root.child(&c);
        assert_eq!(k.font_size, 36.0);
        assert_eq!(k.direction, Direction::Rtl);
        assert_eq!(k.color, root.color);
        assert_eq!(k.child(&Computed::default()).direction, Direction::Rtl);
    }
}
