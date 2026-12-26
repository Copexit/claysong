//! A Canvas: its commands (`["draw", id, commands]`, the old channel's set, `docs/modding/ui.md#free-drawing-canvas`)
//! checked and kept as a [`CanvasList`], and drawn into a draw list's meshes, glyphs and images.
//!
//! **Anti-aliasing.** The renderer draws a mesh's triangles as they are, with no multisampling, so every edge carries
//! its own fringe, as the renderer's painter does (and Dear ImGui's draw lists did): a fill is its outline brought in by half a pixel and filled (lyon's
//! fill tessellator: concave and self-crossing shapes, non-zero), with a strip a pixel wide round it whose inner edge
//! is the colour and whose outer edge is transparent; a stroke is the polyline's own strip (miter joins, the miter held
//! to 4 times the width, butt ends), its core in the colour and a pixel of fringe each side. A stroke thinner than a
//! pixel is drawn a pixel wide with its alpha scaled down. The outline's side is found from its signed area, so a shape
//! drawn either way round fringes outward. (One subpath a shape: the commands have no holes.)

use lyon_tessellation::math::point;
use lyon_tessellation::path::Path;
use lyon_tessellation::{BuffersBuilder, FillOptions, FillRule, FillTessellator, FillVertex, VertexBuffers};
use serde_json::Value;

use crate::atlas::Atlas;
use crate::draw::{DrawList, Quad, Texture, Vertex, quad};
use crate::style::{Color, Theme, parse_color};
use crate::text::{self, Fonts, TextAlign, TextStyle};

/// Commands of one canvas, at most.
pub const CANVAS_CMDS: usize = 10_000;
/// Points of one path, at most.
pub const PATH_POINTS: usize = 1024;
/// Points of one canvas's paths together, at most.
pub const CANVAS_POINTS: usize = 40_000;
/// Bytes of one text command, at most.
pub const DRAW_TEXT: usize = 1024;
/// Bytes of one canvas's texts together, at most.
pub const CANVAS_TEXT: usize = 65_536;
/// Clips inside each other, at most.
pub const CLIP_DEPTH: usize = 16;
/// A coordinate's most (and least, negated), virtual px.
pub const DRAW_COORD: f64 = 16384.0;
/// An image's src, at most bytes.
const SRC_BYTES: usize = 256;

/// How an image fills its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// All of it, in proportion, centred.
    #[default]
    Contain,
    /// The box all covered, its middle shown.
    Cover,
    /// Stretched to the box.
    Fill,
    /// Its own size, centred, cut to the box.
    None,
}

named_enum::named_enum!(Fit { Contain => "contain", Cover => "cover", Fill => "fill", None => "none" });

/// One command, virtual px from the canvas's top-left.
#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// A rectangle, its corners rounded by `radius`.
    Rect {
        /// Its box.
        rect: [f32; 4],
        /// Its fill.
        fill: Option<Color>,
        /// Its outline.
        stroke: Option<Color>,
        /// The outline's width.
        line: f32,
        /// Its corners.
        radius: f32,
    },
    /// A line from `a` to `b`.
    Line {
        /// Its start.
        a: [f32; 2],
        /// Its end.
        b: [f32; 2],
        /// Its colour.
        color: Option<Color>,
        /// Its width.
        line: f32,
    },
    /// A circle.
    Circle {
        /// Its centre.
        c: [f32; 2],
        /// Its radius.
        r: f32,
        /// Its fill.
        fill: Option<Color>,
        /// Its outline.
        stroke: Option<Color>,
        /// The outline's width.
        line: f32,
    },
    /// Lines through points `first .. first + count` of [`CanvasList::points`].
    Path {
        /// Its first point.
        first: usize,
        /// Its points.
        count: usize,
        /// The shape's fill (at its top, with `fill_to`).
        fill: Option<Color>,
        /// The fill's colour at the shape's bottom: `fill` fades into it down the shape's height (`None`: one colour).
        fill_to: Option<Color>,
        /// Its line.
        stroke: Option<Color>,
        /// The line's width.
        line: f32,
        /// Back to the first point.
        closed: bool,
    },
    /// A line of text, bytes `first .. first + len` of [`CanvasList::text`]; `at` its top and its start, middle or
    /// end by `align`.
    Text {
        /// Where.
        at: [f32; 2],
        /// Its first byte.
        first: usize,
        /// Its bytes.
        len: usize,
        /// Its colour (`None`: the ink).
        color: Option<Color>,
        /// Its size, virtual px.
        size: f32,
        /// Across `at`.
        align: TextAlign,
        /// Bold.
        bold: bool,
        /// An outline in this colour round it, for a text over any ground (`None`: none).
        shadow: Option<Color>,
    },
    /// Image `src` of [`CanvasList::images`] in a box.
    Image {
        /// Its index in the images.
        src: usize,
        /// The box.
        rect: [f32; 4],
        /// What its pixels are multiplied by (`None`: white).
        tint: Option<Color>,
        /// How it fills the box.
        fit: Fit,
    },
    /// What follows cut to the box (and the clips open).
    Clip {
        /// The box.
        rect: [f32; 4],
    },
    /// The last clip open closed.
    Unclip,
}

/// A Canvas's commands, checked: never changed once made.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CanvasList {
    /// The commands, in order.
    pub cmds: Vec<Cmd>,
    /// The paths' points.
    pub points: Vec<[f32; 2]>,
    /// The texts, one after another.
    pub text: String,
    /// The images' srcs, each once.
    pub images: Vec<String>,
}

impl CanvasList {
    /// Every image command's src, each once.
    pub fn images(&self) -> impl Iterator<Item = &str> + '_ {
        self.images.iter().map(String::as_str)
    }

    /// Nothing is drawn.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cmds.is_empty()
    }
}

const NAMES: [&str; 8] = ["rect", "line", "circle", "path", "text", "image", "clip", "unclip"];
const PARTS: [usize; 8] = [9, 7, 7, 7, 9, 8, 5, 1];
const FORMS: [&str; 8] = [
    "[\"rect\", x, y, w, h, fill, stroke, lineWidth, radius]",
    "[\"line\", x1, y1, x2, y2, color, lineWidth]",
    "[\"circle\", x, y, r, fill, stroke, lineWidth]",
    "[\"path\", [x0, y0, x1, y1, ...], fill, stroke, lineWidth, closed, fillTo]",
    "[\"text\", x, y, text, color, size, align, bold, shadow]",
    "[\"image\", src, x, y, w, h, tint, fit]",
    "[\"clip\", x, y, w, h]",
    "[\"unclip\"]",
];

/// A bound as the messages print it (`%g`'s way for these: whole numbers without a point).
fn g(v: f64) -> String {
    if v.fract().abs() < f64::EPSILON && v.abs() < 1e15 {
        #[allow(clippy::cast_possible_truncation)]
        let i = v as i64;
        i.to_string()
    } else {
        v.to_string()
    }
}

#[allow(clippy::cast_possible_truncation)]
fn num(v: &Value, lo: f64, hi: f64) -> Option<f32> {
    v.as_f64().filter(|x| x.is_finite() && *x >= lo && *x <= hi).map(|x| x as f32)
}

/// A colour of a command: null (none), `"#rrggbb"`, `"#rrggbbaa"`, a token (`"$accent"`), or one of the old channel's
/// four token names without the `$`.
fn color(v: &Value) -> Result<Option<Color>, ()> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) => {
            let s = match s.as_str() {
                n @ ("accent" | "muted" | "danger" | "ink") => format!("${n}"),
                _ => s.clone(),
            };
            parse_color(&s).map(Some).map_err(|_| ())
        }
        _ => Err(()),
    }
}

/// The bulk commands, drawn from the batch's numbers (`blob`, an f32 each: the script's typed arrays, copied once):
/// `["polyline", xs, ys, n, x0, dx, color, lineWidth]`, `["area", xs, ys, n, x0, dx, base, fill, fillTo]` (xs -1:
/// x0 + i dx), `["rects", at, n, color]` (x, y, w, h each) and `["bars", n, x0, w, floor, ceil, scale, [at...],
/// [color...]]` (stacked parts, each n values from the floor up, `scale` px a unit, cut at `ceil`). Each made into
/// the plain commands here, natively: no number of them passes the script one by one.
const BULK: [&str; 4] = ["polyline", "area", "rects", "bars"];

/// A bulk command onto `list` (`blob` the batch's numbers from this canvas's first).
#[allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
fn bulk(list: &mut CanvasList, a: &[Value], blob: &[f32], k: usize) -> Result<(), String> {
    let name = a[0].as_str().unwrap_or_default();
    let c_ = DRAW_COORD;
    let say = |what: &str| format!("command {k} ({name}): {what}");
    let n = |i: usize, lo: f64, hi: f64, what: &str| {
        a.get(i)
            .and_then(|v| num(v, lo, hi))
            .ok_or_else(|| say(&format!("{what} is a number from {} to {}", g(lo), g(hi))))
    };
    let col = |i: usize, what: &str| {
        a.get(i)
            .ok_or(())
            .and_then(color)
            .map_err(|()| say(&format!("{what} is null, \"#rrggbb\", \"#rrggbbaa\" or a token")))
    };
    // (`len` numbers of the blob from the index at `i`; -1 none)
    let nums = |i: usize, len: usize, what: &str| -> Result<Option<&[f32]>, String> {
        match a.get(i).and_then(Value::as_i64) {
            Some(-1) => Ok(None),
            Some(at) if at >= 0 && (at as usize).checked_add(len).is_some_and(|e| e <= blob.len()) => {
                let s = &blob[at as usize..at as usize + len];
                if s.iter().all(|v| v.is_finite() && f64::from(v.abs()) <= c_) {
                    Ok(Some(s))
                } else {
                    Err(say(&format!("{what}: every number finite, from {} to {}", g(-c_), g(c_))))
                }
            }
            _ => Err(say(&format!("{what} is the batch's numbers' index (its typed array's)"))),
        }
    };
    let push_path =
        |list: &mut CanvasList, pts: &mut dyn Iterator<Item = [f32; 2]>, cmd: &dyn Fn(usize, usize) -> Cmd| {
            let first = list.points.len();
            #[allow(clippy::cast_possible_truncation)]
            let lim = DRAW_COORD as f32;
            list.points.extend(pts.map(|[x, y]| [x.clamp(-lim, lim), y.clamp(-lim, lim)]));
            let count = list.points.len() - first;
            if list.points.len() > CANVAS_POINTS || count > PATH_POINTS + 2 {
                list.points.truncate(first);
                return Err(say(&format!("a path has at most {PATH_POINTS} points, a canvas {CANVAS_POINTS}")));
            }
            if count >= 2 {
                list.cmds.push(cmd(first, count));
            }
            Ok(())
        };
    match name {
        "polyline" | "area" => {
            let len = n(3, 0.0, PATH_POINTS as f64, "n")? as usize;
            let xs = nums(1, len, "xs")?;
            let ys = nums(2, len, "ys")?.ok_or_else(|| say("ys is a typed array"))?;
            let (x0, dx) = (n(4, -c_, c_, "x0")?, n(5, -c_, c_, "dx")?);
            let x = |i: usize| xs.map_or(x0 + dx * i as f32, |xs| xs[i]);
            if name == "polyline" {
                let (stroke, line) = (col(6, "color")?, n(7, 0.0, 64.0, "lineWidth")?);
                let mut pts = (0..len).map(|i| [x(i), ys[i]]);
                push_path(list, &mut pts, &|first, count| Cmd::Path {
                    first,
                    count,
                    fill: None,
                    fill_to: None,
                    stroke,
                    line,
                    closed: false,
                })?;
            } else {
                let (base, fill, fill_to) = (n(6, -c_, c_, "base")?, col(7, "fill")?, col(8, "fillTo")?);
                if len >= 2 {
                    let mut pts = (0..len).map(|i| [x(i), ys[i]]).chain([[x(len - 1), base], [x(0), base]]);
                    push_path(list, &mut pts, &|first, count| Cmd::Path {
                        first,
                        count,
                        fill,
                        fill_to,
                        stroke: None,
                        line: 0.0,
                        closed: true,
                    })?;
                }
            }
        }
        "rects" => {
            let len = n(2, 0.0, CANVAS_CMDS as f64, "n")? as usize;
            if list.cmds.len() + len > CANVAS_CMDS {
                return Err(say(&format!("a Canvas draws at most {CANVAS_CMDS} commands")));
            }
            let r = nums(1, len * 4, "the rects")?.ok_or_else(|| say("the rects are a typed array"))?;
            let fill = col(3, "color")?;
            for q in r.as_chunks::<4>().0 {
                list.cmds.push(Cmd::Rect {
                    rect: rect(q[0], q[1], q[2].max(0.0), q[3].max(0.0)),
                    fill,
                    stroke: None,
                    line: 0.0,
                    radius: 0.0,
                });
            }
        }
        _ => {
            // bars: each part a shape, the tops of its running total left to right then the floor back, drawn from the
            // top part's down so each lower total covers the one above it
            let len = n(1, 0.0, PATH_POINTS as f64 / 2.0 - 1.0, "n")? as usize;
            let (x0, w, floor, ceil, scale) = (
                n(2, -c_, c_, "x0")?,
                n(3, 0.0, c_, "w")?,
                n(4, -c_, c_, "floor")?,
                n(5, -c_, c_, "ceil")?,
                n(6, 0.0, c_, "scale")?,
            );
            let (Some(Value::Array(ats)), Some(Value::Array(cols))) = (a.get(7), a.get(8)) else {
                return Err(say("its parts and their colours are arrays"));
            };
            if ats.len() != cols.len() || ats.len() > 16 {
                return Err(say("as many colours as parts, 16 parts at most"));
            }
            if list.cmds.len() + ats.len() > CANVAS_CMDS {
                return Err(say(&format!("a Canvas draws at most {CANVAS_CMDS} commands")));
            }
            let mut parts = Vec::with_capacity(ats.len());
            for (i, c) in cols.iter().enumerate() {
                let v = match ats[i].as_i64() {
                    Some(o) if o >= 0 && (o as usize).checked_add(len).is_some_and(|e| e <= blob.len()) => {
                        &blob[o as usize..o as usize + len]
                    }
                    _ => return Err(say("a part is the batch's numbers' index")),
                };
                if !v.iter().all(|x| x.is_finite()) {
                    return Err(say("a part's values are finite"));
                }
                parts.push((v, color(c).map_err(|()| say("a colour is \"#rrggbb\", \"#rrggbbaa\" or a token"))?));
            }
            let mut sums = vec![0.0f32; len * parts.len()];
            for i in 0..len {
                let mut s = 0.0;
                for (p, (v, _)) in parts.iter().enumerate() {
                    s += v[i].max(0.0);
                    sums[p * len + i] = s;
                }
            }
            let top = ceil.min(floor);
            for p in (0..parts.len()).rev() {
                let fill = parts[p].1;
                let y = |i: usize| (floor - sums[p * len + i] * scale).max(top);
                let mut pts = (0..len)
                    .flat_map(|i| {
                        let x = x0 + w * i as f32;
                        [[x, y(i)], [x + w, y(i)]]
                    })
                    .chain([[x0 + w * len as f32, floor], [x0, floor]]);
                push_path(list, &mut pts, &|first, count| Cmd::Path {
                    first,
                    count,
                    fill,
                    fill_to: None,
                    stroke: None,
                    line: 0.0,
                    closed: true,
                })?;
            }
        }
    }
    Ok(())
}

/// One command onto `list` (`k` its index, `depth` the clips open; `blob` the batch's numbers, a bulk one's).
#[allow(clippy::too_many_lines)]
fn one(list: &mut CanvasList, c: &Value, k: usize, depth: &mut usize, blob: &[f32]) -> Result<(), String> {
    const SAY: &str =
        "a command is an array that starts with its name (rect, line, circle, path, text, image, clip, unclip)";
    let Value::Array(a) = c else { return Err(format!("command {k}: {SAY}")) };
    let Some(name) = a.first().and_then(Value::as_str) else { return Err(format!("command {k}: {SAY}")) };
    if BULK.contains(&name) {
        return bulk(list, a, blob, k);
    }
    let Some(op) = NAMES.iter().position(|n| *n == name) else {
        let shown: String = name.chars().take(20).collect();
        return Err(format!(
            "command {k}: \"{shown}\" is no command (rect, line, circle, path, text, image, clip, unclip)"
        ));
    };
    let opn = NAMES[op];
    if a.len() != PARTS[op] {
        return Err(format!("command {k} ({opn}) is {}", FORMS[op]));
    }
    let c_ = DRAW_COORD;
    let n = |i: usize, lo: f64, hi: f64, what: &str| {
        a.get(i)
            .and_then(|v| num(v, lo, hi))
            .ok_or_else(|| format!("command {k} ({opn}): {what} is a number from {} to {}", g(lo), g(hi)))
    };
    let col = |i: usize, what: &str| {
        a.get(i).ok_or(()).and_then(color).map_err(|()| {
            format!("command {k} ({opn}): {what} is null, \"#rrggbb\", \"#rrggbbaa\" or a colour token (\"$accent\")")
        })
    };
    let cmd = match opn {
        "rect" => Cmd::Rect {
            rect: rect(n(1, -c_, c_, "x")?, n(2, -c_, c_, "y")?, n(3, 0.0, c_, "w")?, n(4, 0.0, c_, "h")?),
            fill: col(5, "fill")?,
            stroke: col(6, "stroke")?,
            line: n(7, 0.0, 64.0, "lineWidth")?,
            radius: n(8, 0.0, c_ / 2.0, "radius")?,
        },
        "line" => Cmd::Line {
            a: [n(1, -c_, c_, "x1")?, n(2, -c_, c_, "y1")?],
            b: [n(3, -c_, c_, "x2")?, n(4, -c_, c_, "y2")?],
            color: col(5, "color")?,
            line: n(6, 0.0, 64.0, "lineWidth")?,
        },
        "circle" => Cmd::Circle {
            c: [n(1, -c_, c_, "x")?, n(2, -c_, c_, "y")?],
            r: n(3, 0.0, c_ / 2.0, "r")?,
            fill: col(4, "fill")?,
            stroke: col(5, "stroke")?,
            line: n(6, 0.0, 64.0, "lineWidth")?,
        },
        "path" => {
            let pts = match a.get(1) {
                Some(Value::Array(p)) if p.len() % 2 == 0 && p.len() >= 4 && p.len() <= 2 * PATH_POINTS => p,
                _ => {
                    return Err(format!(
                        "command {k} (path): its points are [x0, y0, x1, y1, ...], 2 to {PATH_POINTS} points"
                    ));
                }
            };
            let first = list.points.len();
            if first + pts.len() / 2 > CANVAS_POINTS {
                return Err(format!(
                    "command {k} (path): a canvas's paths have at most {CANVAS_POINTS} points together"
                ));
            }
            let say = || format!("command {k} (path): a point's x and y are numbers from {} to {}", g(-c_), g(c_));
            for [x, y] in pts.as_chunks::<2>().0 {
                let x = num(x, -c_, c_).ok_or_else(say)?;
                let y = num(y, -c_, c_).ok_or_else(say)?;
                list.points.push([x, y]);
            }
            let Some(Value::Bool(closed)) = a.get(5) else {
                list.points.truncate(first);
                return Err(format!("command {k} (path): closed is true or false"));
            };
            Cmd::Path {
                first,
                count: pts.len() / 2,
                fill: col(2, "fill")?,
                fill_to: col(6, "fillTo")?,
                stroke: col(3, "stroke")?,
                line: n(4, 0.0, 64.0, "lineWidth")?,
                closed: *closed,
            }
        }
        "text" => {
            let at = [n(1, -c_, c_, "x")?, n(2, -c_, c_, "y")?];
            let Some(t) = a.get(3).and_then(Value::as_str).filter(|t| t.len() <= DRAW_TEXT) else {
                return Err(format!("command {k} (text): its text is a string of at most {DRAW_TEXT} bytes"));
            };
            if list.text.len() + t.len() > CANVAS_TEXT {
                return Err(format!("command {k} (text): a canvas's texts are at most {CANVAS_TEXT} bytes together"));
            }
            let color = col(4, "color")?;
            let size = n(5, 8.0, 96.0, "size")?;
            let align = match a.get(6).and_then(Value::as_str) {
                Some("start") => TextAlign::Start,
                Some("center") => TextAlign::Center,
                Some("end") => TextAlign::End,
                _ => return Err(format!("command {k} (text): align is \"start\", \"center\" or \"end\"")),
            };
            let Some(Value::Bool(bold)) = a.get(7) else {
                return Err(format!("command {k} (text): bold is true or false"));
            };
            let shadow = col(8, "shadow")?;
            let first = list.text.len();
            list.text.push_str(t);
            Cmd::Text { at, first, len: t.len(), color, size, align, bold: *bold, shadow }
        }
        "image" => {
            let Some(src) = a.get(1).and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= SRC_BYTES) else {
                return Err(format!("command {k} (image): its src is a path of the mod's folder"));
            };
            let r = rect(n(2, -c_, c_, "x")?, n(3, -c_, c_, "y")?, n(4, 0.0, c_, "w")?, n(5, 0.0, c_, "h")?);
            let tint = col(6, "tint")?;
            let fit =
                a.get(7).and_then(Value::as_str).and_then(Fit::by_name).ok_or_else(|| {
                    format!("command {k} (image): fit is \"contain\", \"cover\", \"fill\" or \"none\"")
                })?;
            let src = match list.images.iter().position(|s| s == src) {
                Some(i) => i,
                None => {
                    list.images.push(src.to_owned());
                    list.images.len() - 1
                }
            };
            Cmd::Image { src, rect: r, tint, fit }
        }
        "clip" => {
            let r = rect(n(1, -c_, c_, "x")?, n(2, -c_, c_, "y")?, n(3, 0.0, c_, "w")?, n(4, 0.0, c_, "h")?);
            *depth += 1;
            if *depth > CLIP_DEPTH {
                return Err(format!("command {k} (clip): clips go {CLIP_DEPTH} deep at most"));
            }
            Cmd::Clip { rect: r }
        }
        _ => {
            if *depth == 0 {
                return Err(format!("command {k} (unclip): no clip is open"));
            }
            *depth -= 1;
            Cmd::Unclip
        }
    };
    list.cmds.push(cmd);
    Ok(())
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> [f32; 4] {
    [x, y, x + w, y + h]
}

/// A `"draw"` op's commands checked and kept. `Err` says which command and why, in the old channel's words.
pub fn parse(cmds: &Value) -> Result<CanvasList, String> {
    parse_with(cmds, &[])
}

/// [`parse`] with the batch's numbers its bulk commands draw from (`blob`, from this canvas's first).
pub fn parse_with(cmds: &Value, blob: &[f32]) -> Result<CanvasList, String> {
    let Value::Array(cmds) = cmds else { return Err("a Canvas's commands are an array".into()) };
    if cmds.len() > CANVAS_CMDS {
        return Err(format!("a Canvas draws at most {CANVAS_CMDS} commands (it has {})", cmds.len()));
    }
    let mut list = CanvasList { cmds: Vec::with_capacity(cmds.len()), ..CanvasList::default() };
    let mut depth = 0;
    for (k, c) in cmds.iter().enumerate() {
        one(&mut list, c, k, &mut depth, blob)?;
    }
    Ok(list)
}

// ---- geometry: fills and strokes with their fringes ----

/// The fringe's width, target px.
const AA: f32 = 1.0;
/// Most a miter may be, times the half width (its squared inverse length's cap: 1 / cos^2 at most 16).
const MITER: f32 = 16.0;

/// A mesh being made: vertices and indices into them.
#[derive(Debug, Default, Clone)]
pub(crate) struct Mesh {
    pub(crate) v: Vec<Vertex>,
    pub(crate) i: Vec<u32>,
}

impl Mesh {
    fn base(&self) -> u32 {
        u32::try_from(self.v.len()).unwrap_or(u32::MAX)
    }

    /// The mesh into `out` (cut to `clip`), and emptied.
    pub(crate) fn flush(&mut self, out: &mut DrawList, clip: u32) {
        out.mesh(&self.v, &self.i, clip);
        self.v.clear();
        self.i.clear();
    }
}

/// The fringe's outer colour.
const CLEAR: [f32; 4] = [0.0; 4];

fn scaled(c: [f32; 4], k: f32) -> [f32; 4] {
    [c[0] * k, c[1] * k, c[2] * k, c[3] * k]
}

/// The points with each one equal to the one before (and the last equal to the first, when closed) left out.
fn dedup(pts: &[[f32; 2]], closed: bool) -> Vec<[f32; 2]> {
    let mut out: Vec<[f32; 2]> = Vec::with_capacity(pts.len());
    for p in pts {
        if !(p[0].is_finite() && p[1].is_finite()) {
            continue;
        }
        if out.last().is_none_or(|q| (q[0] - p[0]).abs() > 1e-4 || (q[1] - p[1]).abs() > 1e-4) {
            out.push(*p);
        }
    }
    if closed
        && out.len() > 1
        && let (Some(f), Some(l)) = (out.first().copied(), out.last().copied())
        && (f[0] - l[0]).abs() <= 1e-4
        && (f[1] - l[1]).abs() <= 1e-4
    {
        out.pop();
    }
    out
}

/// Twice the signed area (positive: clockwise on a y-down screen).
fn area2(pts: &[[f32; 2]]) -> f32 {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

fn normalize(x: f32, y: f32) -> [f32; 2] {
    let l = (x * x + y * y).sqrt();
    if l > 1e-6 { [x / l, y / l] } else { [0.0, 0.0] }
}

/// Each point's miter normal (the mean of its edges' normals, scaled so an offset along it keeps the edges' distance,
/// held to [`MITER`]), on each edge's (dy, -dx) side: outward for a shape of positive [`area2`].
fn miters(pts: &[[f32; 2]], closed: bool) -> Vec<[f32; 2]> {
    let n = pts.len();
    let edge = |i: usize| -> [f32; 2] {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let d = normalize(b[0] - a[0], b[1] - a[1]);
        [d[1], -d[0]]
    };
    let edges: Vec<[f32; 2]> = (0..if closed { n } else { n - 1 }).map(edge).collect();
    (0..n)
        .map(|i| {
            let (n0, n1) = if closed {
                (edges[(i + n - 1) % n], edges[i])
            } else if i == 0 {
                (edges[0], edges[0])
            } else if i == n - 1 {
                (edges[n - 2], edges[n - 2])
            } else {
                (edges[i - 1], edges[i])
            };
            let m = [(n0[0] + n1[0]) * 0.5, (n0[1] + n1[1]) * 0.5];
            let d2 = m[0] * m[0] + m[1] * m[1];
            if d2 > 1e-6 {
                let inv = (1.0 / d2).min(MITER);
                [m[0] * inv, m[1] * inv]
            } else {
                n0
            }
        })
        .collect()
}

/// A closed shape filled in `color` (target px), its edge anti-aliased.
pub(crate) fn fill_polygon(pts: &[[f32; 2]], color: [f32; 4], mesh: &mut Mesh) {
    fill_graded(pts, color, color, mesh);
}

/// A closed shape filled from `top` at its highest point to `bottom` at its lowest (target px), blended by y, its edge
/// anti-aliased.
pub(crate) fn fill_graded(pts: &[[f32; 2]], top: [f32; 4], bottom: [f32; 4], mesh: &mut Mesh) {
    let pts = dedup(pts, true);
    if pts.len() < 3 || (top[3] <= 0.0 && bottom[3] <= 0.0) {
        return;
    }
    let (y0, y1) = pts.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    let span = y1 - y0;
    let at = |p: [f32; 2]| -> [f32; 4] {
        if top == bottom || span <= 1e-6 {
            return top;
        }
        let t = ((p[1] - y0) / span).clamp(0.0, 1.0);
        std::array::from_fn(|k| top[k] + (bottom[k] - top[k]) * t)
    };
    let mut ms = miters(&pts, true);
    if area2(&pts) < 0.0 {
        for m in &mut ms {
            *m = [-m[0], -m[1]];
        }
    }
    let h = AA * 0.5;
    let inner: Vec<[f32; 2]> = pts.iter().zip(&ms).map(|(p, m)| [p[0] - m[0] * h, p[1] - m[1] * h]).collect();
    let outer: Vec<[f32; 2]> = pts.iter().zip(&ms).map(|(p, m)| [p[0] + m[0] * h, p[1] + m[1] * h]).collect();
    // (the inside: lyon's fill of the outline brought in)
    let mut b = Path::builder();
    b.begin(point(inner[0][0], inner[0][1]));
    for p in &inner[1..] {
        b.line_to(point(p[0], p[1]));
    }
    b.end(true);
    let path = b.build();
    let mut buffers: VertexBuffers<Vertex, u32> = VertexBuffers::new();
    let fill = FillOptions::default().with_fill_rule(FillRule::NonZero).with_tolerance(0.1);
    let ok = FillTessellator::new()
        .tessellate_path(
            &path,
            &fill,
            &mut BuffersBuilder::new(&mut buffers, |v: FillVertex| {
                let pos = v.position().to_array();
                Vertex { pos, color: at(pos) }
            }),
        )
        .is_ok();
    if ok {
        let base = mesh.base();
        mesh.v.extend_from_slice(&buffers.vertices);
        mesh.i.extend(buffers.indices.iter().map(|i| i.saturating_add(base)));
    }
    // (the fringe: a strip from the colour to nothing)
    let n = pts.len();
    let base = mesh.base();
    for i in 0..n {
        mesh.v.push(Vertex { pos: inner[i], color: at(inner[i]) });
        mesh.v.push(Vertex { pos: outer[i], color: CLEAR });
    }
    strip(mesh, base, n, 2, 0, true);
}

/// The quads between rings `a` and `a + 1` of `n` points each made of `per` vertices a point (ring `a` its vertex
/// `a` of each point), the last joined to the first when closed.
fn strip(mesh: &mut Mesh, base: u32, n: usize, per: u32, a: u32, closed: bool) {
    let n32 = u32::try_from(n).unwrap_or(0);
    let segs = if closed { n32 } else { n32.saturating_sub(1) };
    for s in 0..segs {
        let i = base + s * per;
        let j = base + ((s + 1) % n32) * per;
        let (i0, i1, j0, j1) = (i + a, i + a + 1, j + a, j + a + 1);
        mesh.i.extend_from_slice(&[i0, i1, j1, i0, j1, j0]);
    }
}

/// A line through `pts` (target px) `width` wide in `color`, back to the first point when `closed`, anti-aliased.
pub(crate) fn stroke_polyline(pts: &[[f32; 2]], closed: bool, width: f32, color: [f32; 4], mesh: &mut Mesh) {
    let pts = dedup(pts, closed);
    if pts.len() < 2 || color[3] <= 0.0 || !(width.is_finite() && width > 0.0) {
        return;
    }
    let closed = closed && pts.len() > 2;
    let (w, color) = if width < AA { (AA, scaled(color, width / AA)) } else { (width, color) };
    let core = (w - AA) * 0.5;
    let out = core + AA;
    let ms = miters(&pts, closed);
    let n = pts.len();
    let base = mesh.base();
    for (p, m) in pts.iter().zip(&ms) {
        let at = |d: f32| [p[0] + m[0] * d, p[1] + m[1] * d];
        mesh.v.push(Vertex { pos: at(out), color: CLEAR });
        mesh.v.push(Vertex { pos: at(core), color });
        mesh.v.push(Vertex { pos: at(-core), color });
        mesh.v.push(Vertex { pos: at(-out), color: CLEAR });
    }
    for a in 0..3 {
        strip(mesh, base, n, 4, a, closed);
    }
}

/// A circle's points (target px), as many as keep it within a quarter of a pixel of round.
pub(crate) fn circle_points(c: [f32; 2], r: f32) -> Vec<[f32; 2]> {
    arc_points(c, r, 0.0, std::f32::consts::TAU, true)
}

/// An arc's points from angle `a0` to `a1` (radians, 0 at +x, y down); without its end point when `closed`.
pub(crate) fn arc_points(c: [f32; 2], r: f32, a0: f32, a1: f32, closed: bool) -> Vec<[f32; 2]> {
    let r = r.max(0.0);
    let sweep = (a1 - a0).abs();
    let per_turn = if r > 0.25 { std::f32::consts::PI / (1.0 - 0.25 / r).acos() } else { 8.0 };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = ((per_turn * sweep / std::f32::consts::TAU).ceil() as usize).clamp(4, 512);
    let last = if closed { n } else { n + 1 };
    #[allow(clippy::cast_precision_loss)]
    (0..last)
        .map(|i| {
            let a = a0 + (a1 - a0) * (i as f32) / (n as f32);
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect()
}

/// A rounded rect's outline (target px: left, top, right, bottom), clockwise from its top-left corner.
fn rounded_points(r: [f32; 4], radius: f32) -> Vec<[f32; 2]> {
    let rad = radius.min((r[2] - r[0]) * 0.5).min((r[3] - r[1]) * 0.5).max(0.0);
    if rad < 0.5 {
        return vec![[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]];
    }
    use std::f32::consts::{FRAC_PI_2, PI};
    let mut p = arc_points([r[0] + rad, r[1] + rad], rad, PI, PI + FRAC_PI_2, false);
    p.extend(arc_points([r[2] - rad, r[1] + rad], rad, -FRAC_PI_2, 0.0, false));
    p.extend(arc_points([r[2] - rad, r[3] - rad], rad, 0.0, FRAC_PI_2, false));
    p.extend(arc_points([r[0] + rad, r[3] - rad], rad, FRAC_PI_2, PI, false));
    p
}

/// Drawing a canvas: where it is and what its colours and texts come from.
struct Pen<'a> {
    origin: [f32; 2],
    scale: f32,
    ink: [f32; 4],
    theme: &'a Theme,
}

impl Pen<'_> {
    fn at(&self, p: [f32; 2]) -> [f32; 2] {
        [self.origin[0] + p[0] * self.scale, self.origin[1] + p[1] * self.scale]
    }

    fn rect(&self, r: [f32; 4]) -> [f32; 4] {
        let a = self.at([r[0], r[1]]);
        let b = self.at([r[2], r[3]]);
        [a[0], a[1], b[0], b[1]]
    }

    fn color(&self, c: Option<Color>) -> Option<[f32; 4]> {
        c.map(|c| self.theme.color(c))
    }
}

/// An image's id, width and height by its src (`None`: not ready).
pub type ImageOf<'a> = &'a dyn Fn(&str) -> Option<(u32, u32, u32)>;

/// `list` drawn with the canvas's top-left at `origin` (target px), `scale` target px a virtual px, inside `clip`:
/// its shapes as meshes, its texts through the atlas, its images as quads (`image` gives an image's id and size by
/// its src; one not ready is left out). `ink` is the text's colour where a command gives none.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn paint(
    list: &CanvasList,
    origin: [f32; 2],
    scale: f32,
    clip: u32,
    ink: [f32; 4],
    theme: &Theme,
    fonts: &mut Fonts,
    atlas: &mut Atlas,
    image: ImageOf<'_>,
    out: &mut DrawList,
) {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let pen = Pen { origin, scale, ink, theme };
    let mut clips = vec![clip];
    let mut mesh = Mesh::default();
    for cmd in &list.cmds {
        let cur = clips.last().copied().unwrap_or(clip);
        match cmd {
            Cmd::Rect { rect, fill, stroke, line, radius } => {
                let r = pen.rect(*rect);
                let pts = rounded_points(r, radius * scale);
                if let Some(c) = pen.color(*fill) {
                    fill_polygon(&pts, c, &mut mesh);
                }
                if let Some(c) = pen.color(*stroke) {
                    stroke_polyline(&pts, true, line * scale, c, &mut mesh);
                }
            }
            Cmd::Line { a, b, color, line } => {
                if let Some(c) = pen.color(*color) {
                    stroke_polyline(&[pen.at(*a), pen.at(*b)], false, line * scale, c, &mut mesh);
                }
            }
            Cmd::Circle { c, r, fill, stroke, line } => {
                let pts = circle_points(pen.at(*c), r * scale);
                if let Some(col) = pen.color(*fill) {
                    fill_polygon(&pts, col, &mut mesh);
                }
                if let Some(col) = pen.color(*stroke) {
                    stroke_polyline(&pts, true, line * scale, col, &mut mesh);
                }
            }
            Cmd::Path { first, count, fill, fill_to, stroke, line, closed } => {
                let Some(raw) = list.points.get(*first..first.saturating_add(*count)) else { continue };
                let pts: Vec<[f32; 2]> = raw.iter().map(|p| pen.at(*p)).collect();
                if let Some(c) = pen.color(*fill) {
                    fill_graded(&pts, c, pen.color(*fill_to).unwrap_or(c), &mut mesh);
                }
                if let Some(c) = pen.color(*stroke) {
                    stroke_polyline(&pts, *closed, line * scale, c, &mut mesh);
                }
            }
            Cmd::Text { at, first, len, color, size, align, bold, shadow } => {
                mesh.flush(out, cur);
                let Some(t) = list.text.get(*first..first.saturating_add(*len)) else { continue };
                let style = TextStyle {
                    size: *size,
                    weight: if *bold { 700.0 } else { 400.0 },
                    wrap: false,
                    ..TextStyle::default()
                };
                let l = text::layout(fonts, t, &style, scale);
                let w = l.size().0 * scale;
                let k = match align {
                    TextAlign::Center => 0.5,
                    TextAlign::End => 1.0,
                    TextAlign::Start | TextAlign::Justify => 0.0,
                };
                let p = pen.at(*at);
                let c = pen.color(*color).unwrap_or(pen.ink);
                let at = [p[0] - w * k, p[1]];
                if let Some(sh) = pen.color(*shadow) {
                    // (an outline: the text at the four diagonal steps, a step a 28th of its size, a pixel at least)
                    let o = (size / 28.0 * scale).max(1.0);
                    for (dx, dy) in [(-o, -o), (o, -o), (-o, o), (o, o)] {
                        text::paint(&l, [at[0] + dx, at[1] + dy], w, sh, cur, atlas, out);
                    }
                }
                text::paint(&l, at, w, c, cur, atlas, out);
            }
            Cmd::Image { src, rect, tint, fit } => {
                mesh.flush(out, cur);
                let Some(src) = list.images.get(*src) else { continue };
                let Some((id, iw, ih)) = image(src) else { continue };
                let tint = pen.color(*tint).unwrap_or([1.0; 4]);
                image_quad(pen.rect(*rect), id, iw, ih, *fit, tint, cur, out);
            }
            Cmd::Clip { rect } => {
                mesh.flush(out, cur);
                let c = out.clip(cur, pen.rect(*rect), [0.0; 4]);
                clips.push(c);
            }
            Cmd::Unclip => {
                mesh.flush(out, cur);
                if clips.len() > 1 {
                    clips.pop();
                }
            }
        }
    }
    let cur = clips.last().copied().unwrap_or(clip);
    mesh.flush(out, cur);
}

/// An image `w` x `h` texels fitted into `bx` (target px) as `fit` says, cut to the box: one IMAGE quad.
#[allow(clippy::too_many_arguments)]
pub(crate) fn image_quad(
    bx: [f32; 4],
    id: u32,
    w: u32,
    h: u32,
    fit: Fit,
    tint: [f32; 4],
    clip: u32,
    out: &mut DrawList,
) {
    if w == 0 || h == 0 || bx[2] <= bx[0] || bx[3] <= bx[1] {
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let (iw, ih) = (w as f32, h as f32);
    let (bw, bh) = (bx[2] - bx[0], bx[3] - bx[1]);
    // (the picture's size on the target)
    let (dw, dh) = match fit {
        Fit::Fill => (bw, bh),
        Fit::None => (iw, ih),
        Fit::Contain => {
            let k = (bw / iw).min(bh / ih);
            (iw * k, ih * k)
        }
        Fit::Cover => {
            let k = (bw / iw).max(bh / ih);
            (iw * k, ih * k)
        }
    };
    let x0 = bx[0] + (bw - dw) * 0.5;
    let y0 = bx[1] + (bh - dh) * 0.5;
    // (cut to the box: the picture's part that shows, and its uv)
    let r = crate::draw::intersect([x0, y0, x0 + dw, y0 + dh], bx);
    if r[2] <= r[0] || r[3] <= r[1] {
        return;
    }
    let uv = [(r[0] - x0) / dw, (r[1] - y0) / dh, (r[2] - x0) / dw, (r[3] - y0) / dh];
    out.quad(Quad { rect: r, uv, color: tint, kind: quad::IMAGE, clip, ..Quad::default() }, Texture::Image(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(json: &str) -> Result<CanvasList, String> {
        parse(&serde_json::from_str(json).unwrap())
    }

    #[test]
    fn commands_are_checked_and_kept() {
        let l = parsed(
            r##"[["rect",0,0,10,10,"$accent",null,1,2],["path",[0,0,5,5,10,0],"#ff000080",null,1,true,null],
                ["text",1,2,"hi","ink",20,"center",false,null],["image","a.png",0,0,4,4,null,"cover"],
                ["image","a.png",4,0,4,4,null,"fill"]]"##,
        )
        .unwrap();
        assert_eq!(l.cmds.len(), 5);
        assert_eq!(l.points.len(), 3);
        assert_eq!(l.text, "hi");
        assert_eq!(l.images().collect::<Vec<_>>(), ["a.png"], "each src once");
        assert!(matches!(l.cmds[2], Cmd::Text { align: TextAlign::Center, len: 2, .. }));
        assert!(parsed("[]").unwrap().is_empty());
    }

    #[test]
    fn bad_commands_say_where_in_the_old_words() {
        assert_eq!(
            parsed(r#"[["rect",0,0,10]]"#).unwrap_err(),
            "command 0 (rect) is [\"rect\", x, y, w, h, fill, stroke, lineWidth, radius]"
        );
        assert_eq!(parsed(r#"[["unclip"]]"#).unwrap_err(), "command 0 (unclip): no clip is open");
        assert!(parsed(r#"[["blob"]]"#).unwrap_err().contains("is no command"));
        let clips: Vec<String> = (0..17).map(|_| "[\"clip\",0,0,1,1]".to_owned()).collect();
        assert_eq!(
            parsed(&format!("[{}]", clips.join(","))).unwrap_err(),
            "command 16 (clip): clips go 16 deep at most"
        );
        assert!(
            parsed(r#"[["line",0,0,99999,0,null,1]]"#).unwrap_err().contains("x2 is a number from -16384 to 16384")
        );
        assert_eq!(
            parsed(r#"[["circle",0,0,99999,null,null,1]]"#).unwrap_err(),
            "command 0 (circle): r is a number from 0 to 8192"
        );
        assert!(parsed(r#"[["rect",0,0,1,1,"pink",null,1,0]]"#).unwrap_err().contains("fill is null"));
        let many: Vec<&str> = (0..=CANVAS_CMDS).map(|_| "[\"unclip\"]").collect();
        assert!(parsed(&format!("[{}]", many.join(","))).unwrap_err().contains("at most 10000 commands"));
        let pts: Vec<String> = (0..=PATH_POINTS).map(|i| format!("{i},0")).collect();
        let path = format!("[[\"path\",[{}],null,\"$ink\",1,false,null]]", pts.join(","));
        assert!(parsed(&path).unwrap_err().contains("2 to 1024 points"));
        let long = "x".repeat(DRAW_TEXT + 1);
        assert!(
            parsed(&format!("[[\"text\",0,0,\"{long}\",null,20,\"start\",false,null]]"))
                .unwrap_err()
                .contains("1024 bytes")
        );
    }

    #[test]
    fn a_fill_has_a_fringe_whose_outer_edge_is_transparent() {
        let mut m = Mesh::default();
        let sq = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        fill_polygon(&sq, [1.0, 0.0, 0.0, 1.0], &mut m);
        let clear = m.v.iter().filter(|v| v.color == [0.0; 4]).count();
        assert_eq!(clear, 4, "one transparent vertex a corner");
        // (the transparent ones are outside the square, the coloured ones inside)
        for v in &m.v {
            let inside = v.pos[0] > 0.0 && v.pos[0] < 10.0 && v.pos[1] > 0.0 && v.pos[1] < 10.0;
            assert_eq!(inside, v.color[3] > 0.0, "{v:?}");
        }
        // (and the same drawn the other way round)
        let mut back = Mesh::default();
        let rev: Vec<[f32; 2]> = sq.iter().rev().copied().collect();
        fill_polygon(&rev, [1.0; 4], &mut back);
        for v in &back.v {
            let inside = v.pos[0] > 0.0 && v.pos[0] < 10.0 && v.pos[1] > 0.0 && v.pos[1] < 10.0;
            assert_eq!(inside, v.color[3] > 0.0);
        }
        assert!(m.i.iter().all(|i| (*i as usize) < m.v.len()));
        assert_eq!(m.i.len() % 3, 0);
    }

    #[test]
    fn a_graded_fill_fades_from_its_top_to_its_bottom() {
        let l = parsed(r##"[["path",[0,0,10,0,10,10,0,10],"#ff0000ff",null,1,true,"#ff000000"]]"##).unwrap();
        assert!(matches!(l.cmds[0], Cmd::Path { fill_to: Some(_), .. }));
        let mut m = Mesh::default();
        let sq = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        fill_graded(&sq, [1.0, 0.0, 0.0, 1.0], [0.0; 4], &mut m);
        let inside: Vec<&Vertex> = m.v.iter().filter(|v| v.color[3] > 0.0).collect();
        assert!(!inside.is_empty());
        for v in inside {
            assert!((v.color[3] - (1.0 - v.pos[1] / 10.0)).abs() < 1e-4, "alpha by y: {v:?}");
        }
    }

    #[test]
    fn a_stroke_is_a_core_with_a_fringe_each_side() {
        let mut m = Mesh::default();
        stroke_polyline(&[[0.0, 5.0], [20.0, 5.0]], false, 3.0, [1.0; 4], &mut m);
        assert_eq!(m.v.len(), 8);
        let ys: Vec<f32> = m.v.iter().filter(|v| v.color[3] < 1e-6).map(|v| (v.pos[1] - 5.0).abs()).collect();
        assert!(ys.iter().all(|d| (d - 2.0).abs() < 1e-4), "the fringe ends half a pixel past the width: {ys:?}");
        let mut thin = Mesh::default();
        stroke_polyline(&[[0.0, 0.0], [5.0, 5.0]], false, 0.5, [1.0; 4], &mut thin);
        assert!(thin.v.iter().any(|v| (v.color[3] - 0.5).abs() < 1e-4), "half a pixel: half its alpha");
    }

    #[test]
    fn paint_turns_commands_into_meshes_clips_and_images() {
        let l = parsed(
            r##"[["clip",0,0,50,50],["circle",25,25,10,"#ffffff",null,1],["unclip"],
                ["image","a.png",0,0,20,10,null,"contain"]]"##,
        )
        .unwrap();
        let mut out = DrawList::new();
        let mut fonts = Fonts::new();
        fonts.set_system_auto(false);
        let mut atlas = Atlas::new();
        let theme = Theme::modern_dark();
        let images = |s: &str| (s == "a.png").then_some((7, 10, 10));
        paint(&l, [100.0, 100.0], 2.0, 0, [1.0; 4], &theme, &mut fonts, &mut atlas, &images, &mut out);
        assert_eq!(out.clips.len(), 2);
        assert_eq!(out.clips[1].rect, [100.0, 100.0, 200.0, 200.0]);
        let mesh = out.batches.iter().find(|b| b.kind == crate::draw::batch::MESH).unwrap();
        assert_eq!(mesh.clip, 1);
        let q = out.quads.iter().find(|q| q.kind == quad::IMAGE).unwrap();
        assert_eq!(q.rect, [110.0, 100.0, 130.0, 120.0], "contain: a 20 px square in the middle of 40 x 20");
        assert_eq!(out.textures, vec![Texture::Image(7)]);
    }

    /// The bulk commands read their numbers from the batch's (the script's typed arrays), made into plain paths and
    /// rects natively; a bad index or number refuses them.
    #[test]
    fn bulk_commands_draw_from_the_batchs_numbers() {
        let blob = [
            0.0, 10.0, 20.0, /* ys */ 5.0, 6.0, 7.0, /* rects */ 1.0, 2.0, 3.0, 4.0, /* parts */ 1.0,
            2.0, 3.0, 1.0, 1.0, 2.0,
        ];
        let cmds = serde_json::json!([
            ["polyline", -1, 3, 3, 100.0, 4.0, "#ff0000", 2.0],
            ["area", 0, 3, 3, 0.0, 1.0, 50.0, "#00ff00", null],
            ["rects", 6, 1, "#0000ff"],
            ["bars", 3, 0.0, 2.0, 40.0, 0.0, 10.0, [10, 13], ["#111111", "#222222"]],
        ]);
        let l = parse_with(&cmds, &blob).unwrap();
        let pts = |i: usize| match l.cmds[i] {
            Cmd::Path { first, count, .. } => l.points[first..first + count].to_vec(),
            _ => panic!("command {i} is no path"),
        };
        assert_eq!(pts(0), vec![[100.0, 5.0], [104.0, 6.0], [108.0, 7.0]], "xs -1: x0 + i dx");
        assert_eq!(pts(1), vec![[0.0, 5.0], [10.0, 6.0], [20.0, 7.0], [20.0, 50.0], [0.0, 50.0]], "down to its base");
        assert!(matches!(l.cmds[2], Cmd::Rect { rect: [1.0, 2.0, 4.0, 6.0], .. }));
        // (the top part's shape first, its running total; the lower part's over it)
        assert_eq!(pts(3)[..2], [[0.0, 20.0], [2.0, 20.0]], "1 + 1 units, 10 px each, from the floor at 40");
        assert_eq!(pts(4)[..2], [[0.0, 30.0], [2.0, 30.0]]);
        assert_eq!(pts(3)[4], [4.0, 0.0], "cut at ceil: 3 + 2 units are 50 px, the ceiling 40 up");
        for bad in [
            serde_json::json!([["polyline", -1, 14, 3, 0.0, 1.0, null, 1.0]]),
            serde_json::json!([["rects", 0, 9, null]]),
            serde_json::json!([["bars", 3, 0.0, 2.0, 40.0, 0.0, 10.0, [10], []]]),
        ] {
            assert!(parse_with(&bad, &blob).is_err(), "{bad}");
        }
        assert!(
            parse_with(&serde_json::json!([["polyline", -1, 0, 2, 0.0, 1.0, null, 1.0]]), &[f32::NAN, 1.0]).is_err()
        );
    }
}
