//! `gfx.outputEffect`'s options read and checked (docs/modding/gfx.md#output-effects): an effect's passes, each a
//! shader of the mod's folder with the size and format of the image it draws, what it samples at each binding and
//! the params the renderer fills itself (`SourceSize`, `OutputSize`, `FinalViewportSize`, `hdr`, `paperWhite`,
//! `peakNits`: [`Fill`]). The shaders themselves are loaded and checked as `gfx.effect`'s are, by
//! [`super::gfx`].

use serde_json::Value as J;

use crate::error::{ApiError, ApiResult};

use super::host::{Fill, InputFrom, OutputWhen, ShaderInfo, StepFormat, StepInput, StepSize};

/// Passes an output effect has, at most.
pub const PASSES_MAX: usize = 8;
/// Inputs a pass samples, at most (bindings 0 to 3).
pub const INPUTS_MAX: usize = 4;
/// An output effect's `order`, at most this far either way.
pub const ORDER_LIMIT: i64 = 100;
/// A pass's `size.lines`, at most (an 8K output's height).
pub const LINES_MAX: u64 = 4320;
/// A pass's `size.scale`, at most.
pub const SCALE_MAX: f64 = 4.0;

/// One pass as the options give it, its shader not read yet.
#[derive(Debug, Clone, PartialEq)]
pub struct PassSpec {
    /// Its shader's path in the mod's folder.
    pub shader: String,
    /// Its image's size.
    pub size: StepSize,
    /// Its image's format.
    pub format: StepFormat,
    /// What it samples, binding by binding.
    pub inputs: Vec<StepInput>,
    /// Its first params, by name (`None`: all 0).
    pub params: Option<J>,
}

/// An output effect as the options give it.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputSpec {
    /// Its passes, in order.
    pub passes: Vec<PassSpec>,
    /// It takes linear nits while the game presents HDR.
    pub hdr: bool,
    /// Its nits in full floats (`nitsFormat: "rgba32f"`).
    pub nits32: bool,
    /// Its place among the output effects.
    pub order: i32,
    /// When it is drawn, by the frame's world.
    pub when: OutputWhen,
}

fn keys_only(o: &serde_json::Map<String, J>, what: &str, allowed: &[&str]) -> ApiResult<()> {
    match o.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(ApiError::argument(format!(
            "{what} has no field {:?} ({})",
            k.chars().take(64).collect::<String>(),
            allowed.join(", ")
        ))),
        None => Ok(()),
    }
}

fn size_of(at: &str, v: &J) -> ApiResult<StepSize> {
    let bad = || {
        ApiError::argument(format!(
            "{at} is {{ scale }} (above 0, at most {SCALE_MAX}) or {{ lines, maxScale? }} (1 to {LINES_MAX} lines; maxScale above 0, at most 1)"
        ))
    };
    let o = v.as_object().ok_or_else(bad)?;
    if let Some(s) = o.get("scale") {
        keys_only(o, at, &["scale"])?;
        let s = s.as_f64().filter(|s| *s > 0.0 && *s <= SCALE_MAX).ok_or_else(bad)?;
        return Ok(StepSize::Scale(s as f32));
    }
    keys_only(o, at, &["lines", "maxScale"])?;
    let lines = o.get("lines").and_then(J::as_u64).filter(|l| (1..=LINES_MAX).contains(l)).ok_or_else(bad)?;
    let max_scale = match o.get("maxScale") {
        None => 0.0,
        Some(m) => m.as_f64().filter(|m| *m > 0.0 && *m <= 1.0).ok_or_else(bad)? as f32,
    };
    Ok(StepSize::Lines { lines: u32::try_from(lines).map_err(|_| bad())?, max_scale })
}

fn input_of(at: &str, pass: usize, v: &J) -> ApiResult<StepInput> {
    let o =
        v.as_object().ok_or_else(|| ApiError::argument(format!("{at} is an object {{ from?, filter?, edge? }}")))?;
    keys_only(o, at, &["from", "filter", "edge"])?;
    let from = match o.get("from") {
        None => InputFrom::Previous,
        Some(J::String(s)) if s == "previous" => InputFrom::Previous,
        Some(J::String(s)) if s == "picture" => InputFrom::Picture,
        Some(n) => match n.as_u64().filter(|k| *k < pass as u64) {
            Some(k) => InputFrom::Step(u32::try_from(k).unwrap_or(0)),
            None => {
                return Err(ApiError::argument(format!(
                    "{at}.from is \"previous\", \"picture\" or the index of a pass before this one (0 to {})",
                    pass.saturating_sub(1)
                )));
            }
        },
    };
    let nearest = match o.get("filter").map(J::as_str) {
        None | Some(Some("linear")) => false,
        Some(Some("nearest")) => true,
        _ => return Err(ApiError::argument(format!("{at}.filter is \"linear\" or \"nearest\""))),
    };
    let black_edge = match o.get("edge").map(J::as_str) {
        None | Some(Some("clamp")) => false,
        Some(Some("black")) => true,
        _ => return Err(ApiError::argument(format!("{at}.edge is \"clamp\" or \"black\""))),
    };
    if pass == 0 && from == InputFrom::Previous {
        // (the first pass's "previous" is the picture)
        return Ok(StepInput { from: InputFrom::Picture, nearest, black_edge });
    }
    Ok(StepInput { from, nearest, black_edge })
}

/// `gfx.outputEffect`'s options, checked.
pub fn spec_of(options: &J) -> ApiResult<OutputSpec> {
    let o = options
        .as_object()
        .ok_or_else(|| ApiError::argument("options is an object { passes, hdr?, nitsFormat?, order?, when? }"))?;
    keys_only(o, "options", &["passes", "hdr", "nitsFormat", "order", "when"])?;
    let nits32 = match o.get("nitsFormat").map(J::as_str) {
        None | Some(Some("rgba16f")) => false,
        Some(Some("rgba32f")) => true,
        _ => return Err(ApiError::argument("options.nitsFormat is \"rgba16f\" or \"rgba32f\"")),
    };
    let list = o
        .get("passes")
        .and_then(J::as_array)
        .filter(|l| (1..=PASSES_MAX).contains(&l.len()))
        .ok_or_else(|| ApiError::argument(format!("options.passes is a list of 1 to {PASSES_MAX} passes")))?;
    let hdr = match o.get("hdr") {
        None => false,
        Some(J::Bool(b)) => *b,
        Some(_) => return Err(ApiError::argument("options.hdr is true or false")),
    };
    let order = match o.get("order") {
        None => 0,
        Some(n) => {
            n.as_i64().filter(|n| n.abs() <= ORDER_LIMIT).and_then(|n| i32::try_from(n).ok()).ok_or_else(|| {
                ApiError::argument(format!("options.order is a whole number from -{ORDER_LIMIT} to {ORDER_LIMIT}"))
            })?
        }
    };
    let when = match o.get("when").map(J::as_str) {
        None | Some(Some("always")) => OutputWhen::Always,
        Some(Some("world")) => OutputWhen::World,
        Some(Some("noWorld")) => OutputWhen::NoWorld,
        _ => return Err(ApiError::argument("options.when is \"always\", \"world\" or \"noWorld\"")),
    };
    let mut passes = Vec::with_capacity(list.len());
    for (i, p) in list.iter().enumerate() {
        let at = format!("options.passes[{i}]");
        let po = p.as_object().ok_or_else(|| {
            ApiError::argument(format!("{at} is an object {{ shader, size?, format?, inputs?, params? }}"))
        })?;
        keys_only(po, &at, &["shader", "size", "format", "inputs", "params"])?;
        let shader = po
            .get("shader")
            .and_then(J::as_str)
            .ok_or_else(|| ApiError::argument(format!("{at}.shader is the path of a .glsl file in the mod's folder")))?
            .to_owned();
        let last = i + 1 == list.len();
        let size = match po.get("size") {
            None => StepSize::Output,
            Some(_) if last => {
                return Err(ApiError::argument(format!(
                    "{at}.size: the last pass draws the output itself, at its size"
                )));
            }
            Some(v) => size_of(&format!("{at}.size"), v)?,
        };
        let format = match po.get("format").map(J::as_str) {
            None | Some(Some("rgba16f")) => StepFormat::Rgba16f,
            Some(Some("rgba8")) if !last => StepFormat::Rgba8,
            Some(Some("rgba32f")) if !last => StepFormat::Rgba32f,
            Some(Some("rgba8" | "rgba32f")) => {
                return Err(ApiError::argument(format!(
                    "{at}.format: the last pass draws the output, in the stage's format"
                )));
            }
            _ => return Err(ApiError::argument(format!("{at}.format is \"rgba16f\", \"rgba8\" or \"rgba32f\""))),
        };
        let inputs = match po.get("inputs") {
            None => {
                let from = if i == 0 { InputFrom::Picture } else { InputFrom::Previous };
                vec![StepInput { from, nearest: false, black_edge: false }]
            }
            Some(J::Array(l)) if (1..=INPUTS_MAX).contains(&l.len()) => l
                .iter()
                .enumerate()
                .map(|(k, v)| input_of(&format!("{at}.inputs[{k}]"), i, v))
                .collect::<ApiResult<_>>()?,
            Some(_) => return Err(ApiError::argument(format!("{at}.inputs is a list of 1 to {INPUTS_MAX} inputs"))),
        };
        passes.push(PassSpec { shader, size, format, inputs, params: po.get("params").cloned() });
    }
    if nits32 && !hdr {
        return Err(ApiError::argument("options.nitsFormat is for an effect that takes nits (hdr: true)"));
    }
    Ok(OutputSpec { passes, hdr, nits32, order, when })
}

/// The params of a pass's shader the renderer fills, by their names, with their offsets; an ArgumentError for one of
/// those names of the wrong size. And that its shader samples nothing `inputs` does not give.
pub fn fills_of(at: &str, info: &ShaderInfo, inputs: usize) -> ApiResult<Vec<(Fill, usize)>> {
    let given = if inputs >= 32 { u32::MAX } else { (1u32 << inputs) - 1 };
    if info.inputs & !given != 0 {
        let b = (info.inputs & !given).trailing_zeros();
        return Err(ApiError::argument(format!(
            "{at}: its shader samples binding {b}, which the pass's inputs do not give (inputs[{b}])"
        )));
    }
    let mut out = Vec::new();
    for p in &info.params {
        if let Some((f, n)) = Fill::named(&p.name) {
            if f == Fill::DepthModel {
                return Err(ApiError::argument(format!(
                    "{at}: param \"depthModel\" is a screen effect's at beforeUpscale with inputs: [\"depth\"] (an output effect has no depth)"
                )));
            }
            if p.components != n {
                return Err(ApiError::argument(format!(
                    "{at}: param {:?} is the renderer's, a {}",
                    p.name,
                    if n == 1 { "float".to_owned() } else { format!("vec{n}") }
                )));
            }
            out.push((f, p.offset));
        }
    }
    Ok(out)
}

/// The params of a JSON object that a block has, written by name into it as its shader lays them out: the names it
/// took (a name it has not is left for another pass's block). A param the renderer fills is refused.
pub fn apply_known(info: &ShaderInfo, v: &J, block: &mut [u8]) -> ApiResult<Vec<String>> {
    let Some(o) = v.as_object() else {
        return Err(ApiError::argument("params is an object of numbers and lists of numbers, by name"));
    };
    let mut took = Vec::new();
    for (k, val) in o {
        if Fill::named(k).is_some() {
            return Err(ApiError::argument(format!("param {k:?} is filled by the renderer each frame: it is not set")));
        }
        let Some(p) = info.params.iter().find(|p| &p.name == k) else { continue };
        let vals: Option<Vec<f32>> = match val {
            J::Number(n) if p.components == 1 => n.as_f64().map(|f| vec![f as f32]),
            J::Array(a) if p.components > 1 && a.len() == p.components => {
                a.iter().map(|x| x.as_f64().map(|f| f as f32)).collect()
            }
            _ => None,
        };
        let Some(vals) = vals.filter(|v| v.iter().all(|f| f.is_finite())) else {
            return Err(ApiError::argument(if p.components == 1 {
                format!("param {:?} is a number", p.name)
            } else {
                format!("param {:?} is a list of {} numbers", p.name, p.components)
            }));
        };
        for (i, f) in vals.iter().enumerate() {
            let at = p.offset + 4 * i;
            if let Some(dst) = block.get_mut(at..at + 4) {
                dst.copy_from_slice(&f.to_le_bytes());
            }
        }
        took.push(k.clone());
    }
    Ok(took)
}

/// The names of `v` (an object) that none of `took` holds: params no pass has.
pub fn unknown(v: &J, took: &[String]) -> Option<String> {
    v.as_object()?.keys().find(|k| !took.contains(k)).map(|k| k.chars().take(64).collect())
}

#[cfg(test)]
mod tests {
    use super::super::host::ShaderParam;
    use super::*;
    use serde_json::json;

    #[test]
    fn options_read_with_their_defaults() {
        let s = spec_of(&json!({ "passes": [
            { "shader": "a.glsl", "size": { "lines": 240, "maxScale": 0.5 }, "format": "rgba8" },
            { "shader": "b.glsl", "inputs": [{ "filter": "nearest", "edge": "black" }, { "from": "picture" }, { "from": 0 }] },
        ], "order": -10 }))
        .unwrap();
        assert_eq!((s.hdr, s.nits32, s.order, s.when, s.passes.len()), (false, false, -10, OutputWhen::Always, 2));
        let f = spec_of(&json!({ "passes": [{ "shader": "a.glsl", "format": "rgba32f" }, { "shader": "b.glsl" }],
            "hdr": true, "nitsFormat": "rgba32f" }))
        .unwrap();
        assert!(f.nits32 && f.passes[0].format == StepFormat::Rgba32f);
        assert!(
            spec_of(&json!({ "passes": [{ "shader": "a.glsl" }], "nitsFormat": "rgba32f" })).is_err(),
            "nits need hdr"
        );
        let w = spec_of(&json!({ "passes": [{ "shader": "a.glsl" }], "when": "noWorld" })).unwrap();
        assert_eq!(w.when, OutputWhen::NoWorld);
        assert_eq!(s.passes[0].size, StepSize::Lines { lines: 240, max_scale: 0.5 });
        assert_eq!(s.passes[0].format, StepFormat::Rgba8);
        assert_eq!(s.passes[0].inputs, [StepInput { from: InputFrom::Picture, nearest: false, black_edge: false }]);
        assert_eq!(s.passes[1].size, StepSize::Output);
        assert_eq!(
            s.passes[1].inputs,
            [
                StepInput { from: InputFrom::Previous, nearest: true, black_edge: true },
                StepInput { from: InputFrom::Picture, nearest: false, black_edge: false },
                StepInput { from: InputFrom::Step(0), nearest: false, black_edge: false },
            ]
        );
    }

    #[test]
    fn bad_options_say_why() {
        let bad = |v: J| spec_of(&v).unwrap_err().to_string();
        assert!(bad(json!({ "passes": [] })).contains("1 to 8"));
        assert!(bad(json!({ "passes": [{ "shader": "a.glsl", "size": { "scale": 0.5 } }] })).contains("last pass"));
        assert!(bad(json!({ "passes": [{ "shader": "a.glsl", "format": "rgba8" }] })).contains("last pass"));
        assert!(bad(json!({ "passes": [{ "shader": "a.glsl", "inputs": [{ "from": 0 }] }] })).contains("before this"));
        assert!(
            bad(json!({ "passes": [{ "shader": "a.glsl", "size": { "scale": 9 } }, { "shader": "b.glsl" }] }))
                .contains("scale")
        );
        assert!(bad(json!({ "passes": [{ "shader": "a.glsl" }], "order": 101 })).contains("-100 to 100"));
        assert!(bad(json!({ "passes": [{ "shader": "a.glsl" }], "at": "output" })).contains("no field"));
        assert!(bad(json!({ "passes": [{ "shader": "a.glsl" }], "when": "menus" })).contains("noWorld"));
    }

    fn info(params: &[(&str, usize, usize)], inputs: u32) -> ShaderInfo {
        ShaderInfo {
            params: params
                .iter()
                .map(|(n, o, c)| ShaderParam { name: (*n).into(), offset: *o, components: *c })
                .collect(),
            block_bytes: 64,
            inputs,
            source: None,
        }
    }

    #[test]
    fn the_renderers_params_are_found_and_kept_from_the_mod() {
        let i = info(&[("SourceSize", 0, 4), ("OutputSize", 16, 4), ("style", 32, 1), ("worldDrawn", 36, 1)], 1);
        assert_eq!(
            fills_of("p", &i, 1).unwrap(),
            [(Fill::SourceSize, 0), (Fill::OutputSize, 16), (Fill::WorldDrawn, 36)]
        );
        assert!(fills_of("p", &info(&[("hdr", 0, 2)], 1), 1).unwrap_err().to_string().contains("a float"));
        assert!(fills_of("p", &info(&[], 0b101), 2).unwrap_err().to_string().contains("binding 2"));
        let mut b = vec![0; 64];
        assert_eq!(apply_known(&i, &json!({ "style": 2, "other": 1 }), &mut b).unwrap(), ["style"]);
        assert_eq!(&b[32..36], &2.0f32.to_le_bytes());
        assert!(apply_known(&i, &json!({ "OutputSize": [1, 2, 3, 4] }), &mut b).is_err());
        assert_eq!(unknown(&json!({ "style": 1, "other": 1 }), &["style".into()]).as_deref(), Some("other"));
    }
}
