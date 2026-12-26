//! `gfx.programs`: a mod's hooks on the game's own graphics programs, each by the program's key (16
//! hex digits, the renderer's log's), each its own permission: a watch (`watch`, `seen`: `gfx.seen`), an effect after
//! a program's draws (`afterDraw`: `gfx.afterdraw` and `gfx.shader`; an [`Effect`](super::gfx) of the gfx service's,
//! at [`EffectPoint::AfterDraw`]), a depth bias (`overridePipeline`: `gfx.pipeline`), a curve in place of a tone map
//! fit's in the programs of its shape (`patchCurve`: `gfx.curve`; matched by content, not by key) and a uniform-buffer
//! word scaled (`scaleConstant`: `gfx.constants`).
//!
//! The hooks are kept here and published whole to the renderer through [`ProgramSink`] (`longshot-game::programs`)
//! at the frame's end when any changed; the renderer reports the watched programs back once a present. The renderer
//! knows a program by its key alone: what a key draws is the mod's to know (a system mod's feature). Each hook is a
//! live effect in the journal: a stopped mod's are taken off.

use game_sites::MainThread;

use crate::bindings::{EffectPoint, GfxProgramsApi, HandleType, Permission, ProgramHookApi};
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::journal::LiveKey;
use crate::value::{Handle, Json};

use super::Services;
use super::curve::{self, CurveOp};
use super::gfx::ShaderFiles;
use super::host::{PipelineMatch, ProgramHook, ProgramHookKind, TargetShape};
use super::slots::Slots;

/// Hooks a mod has at once.
pub const HOOKS_PER_MOD: usize = 64;
/// Every mod's together.
pub const HOOKS_MAX: usize = 256;
/// A constant hook's factor, at most this far from 1 either way (`gpu/vk/program_hooks.h`'s `kFactorMax`).
pub const FACTOR_MAX: f64 = 1024.0;
/// `seen`'s presents, at most.
pub const SEEN_MAX: i64 = 600;
/// A history blend's weight, at most (`gpu/vk/program_hooks.h`'s `kHistoryWeightMax`).
pub const HISTORY_WEIGHT_MAX: f64 = 0.95;
/// A history blend's radius, at most.
pub const HISTORY_RADIUS_MAX: u32 = 4;
/// A depth bias's numbers, at most this large either way.
const BIAS_MAX: f64 = 1.0e7;

struct Hook {
    kind: ProgramHookKind,
    live: LiveKey,
}

/// The program hooks' state.
pub(crate) struct ProgramsService {
    hooks: Slots<Hook>,
    dirty: bool,
    published: bool,
}

impl Default for ProgramsService {
    fn default() -> Self {
        Self { hooks: Slots::new(HandleType::ProgramHook, HOOKS_MAX), dirty: false, published: false }
    }
}

/// A program's key from its 16 hex digits.
pub fn program_key(s: &str) -> ApiResult<u64> {
    if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::argument(format!(
            "{:?} is not a program key: 16 hex digits, as the renderer's log gives them",
            s.chars().take(40).collect::<String>()
        )));
    }
    u64::from_str_radix(s, 16).map_err(|_| ApiError::argument("not a program key"))
}

fn object<'v>(
    v: &'v serde_json::Value,
    what: &str,
    fields: &[&str],
) -> ApiResult<&'v serde_json::Map<String, serde_json::Value>> {
    let Some(o) = v.as_object() else {
        return Err(ApiError::argument(format!("{what} is an object {{ {} }}", fields.join(", "))));
    };
    if let Some(k) = o.keys().find(|k| !fields.contains(&k.as_str())) {
        return Err(ApiError::argument(format!(
            "{what} has no field {:?} ({})",
            k.chars().take(64).collect::<String>(),
            fields.join(", ")
        )));
    }
    Ok(o)
}

fn number(o: &serde_json::Map<String, serde_json::Value>, what: &str, key: &str) -> ApiResult<Option<f64>> {
    match o.get(key) {
        None => Ok(None),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| ApiError::argument(format!("{what}.{key} is a finite number"))),
    }
}

fn flag(o: &serde_json::Map<String, serde_json::Value>, what: &str, key: &str) -> ApiResult<Option<bool>> {
    match o.get(key) {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or_else(|| ApiError::argument(format!("{what}.{key} is true or false"))),
    }
}

fn count(o: &serde_json::Map<String, serde_json::Value>, what: &str, key: &str, max: u32) -> ApiResult<Option<u32>> {
    match number(o, what, key)? {
        None => Ok(None),
        Some(n) if n.fract() == 0.0 && (0.0..=f64::from(max)).contains(&n) => Ok(Some(n as u32)),
        Some(_) => Err(ApiError::argument(format!("{what}.{key} is a whole number, 0 to {max}"))),
    }
}

/// A factor checked: 1/1024 to 1024.
fn factor_ok(f: f64) -> ApiResult<f32> {
    if f.is_finite() && (1.0 / FACTOR_MAX..=FACTOR_MAX).contains(&f) {
        Ok(f as f32)
    } else {
        Err(ApiError::argument(format!("a factor is 1/{FACTOR_MAX} to {FACTOR_MAX}")))
    }
}

/// `overridePipeline`'s options as a hook.
pub fn pipeline_of(v: &serde_json::Value) -> ApiResult<ProgramHookKind> {
    let o = object(v, "options", &["program", "target", "depthBias", "replace"])?;
    let draws = match (o.get("program"), o.get("target")) {
        (Some(p), None) => PipelineMatch::Program(program_key(
            p.as_str().ok_or_else(|| ApiError::argument("options.program is a program key"))?,
        )?),
        (None, Some(t)) => {
            let t = object(t, "options.target", &["colors", "depth", "square", "minSide", "maxSide"])?;
            let w = "options.target";
            let shape = TargetShape {
                colors: count(t, w, "colors", 8)?,
                depth: flag(t, w, "depth")?,
                square: flag(t, w, "square")?,
                min_side: count(t, w, "minSide", 32768)?.unwrap_or(0),
                max_side: count(t, w, "maxSide", 32768)?.unwrap_or(0),
            };
            if shape.max_side != 0 && shape.min_side > shape.max_side {
                return Err(ApiError::argument("options.target.minSide is not more than its maxSide"));
            }
            PipelineMatch::Shape(shape)
        }
        _ => return Err(ApiError::argument("options names the draws: a program, or a target shape (one of them)")),
    };
    let b =
        o.get("depthBias").ok_or_else(|| ApiError::argument("options.depthBias is { constant?, slope?, clamp? }"))?;
    let b = object(b, "options.depthBias", &["constant", "slope", "clamp"])?;
    let one = |k: &str| -> ApiResult<f32> {
        let n = number(b, "options.depthBias", k)?.unwrap_or(0.0);
        if n.abs() > BIAS_MAX {
            return Err(ApiError::argument(format!("options.depthBias.{k} is at most {BIAS_MAX} either way")));
        }
        Ok(n as f32)
    };
    Ok(ProgramHookKind::Pipeline {
        draws,
        constant: one("constant")?,
        slope: one("slope")?,
        clamp: one("clamp")?,
        replace: flag(o, "options", "replace")?.unwrap_or(false),
    })
}

/// A curve patch (`patchCurve`'s options, or a system mod's): what programs it takes and the curve.
#[derive(Debug, Clone, PartialEq)]
pub struct CurvePatch {
    /// The constants each program it takes holds in its code, 2 to 16; the first two each channel's fit's multiply-add
    /// (`x * find[0] + find[1]`).
    pub find: Vec<f32>,
    /// The luminance weights each channel's fit meets first after it: red, green, blue (three different numbers).
    pub weights: [f32; 3],
    /// The curve ([`curve::CurveBuilder`]).
    pub ops: Vec<CurveOp>,
}

/// A patch checked, as a hook.
pub fn curve_hook(p: &CurvePatch) -> ApiResult<ProgramHookKind> {
    if !(curve::FIND_MIN..=curve::FIND_MAX).contains(&p.find.len()) || p.find.iter().any(|f| !f.is_finite()) {
        return Err(ApiError::argument(format!(
            "options.find is {} to {} finite numbers",
            curve::FIND_MIN,
            curve::FIND_MAX
        )));
    }
    let [r, g, b] = p.weights;
    if !(r.is_finite() && g.is_finite() && b.is_finite()) || r == g || g == b || r == b {
        return Err(ApiError::argument("options.weights is three different finite numbers: red, green, blue"));
    }
    curve::check(&p.ops).map_err(|e| ApiError::argument(format!("options.curve: {e}")))?;
    Ok(ProgramHookKind::Curve { find: p.find.as_slice().into(), weights: p.weights, ops: curve::encode(&p.ops).into() })
}

/// `patchCurve`'s options as a patch.
pub fn curve_of(v: &serde_json::Value) -> ApiResult<CurvePatch> {
    let o = object(v, "options", &["find", "weights", "curve"])?;
    let floats = |key: &str, max: usize| -> ApiResult<Vec<f32>> {
        let list = o.get(key).and_then(serde_json::Value::as_array);
        let list = list
            .filter(|l| l.len() <= max)
            .ok_or_else(|| ApiError::argument(format!("options.{key} is a list of numbers")))?;
        list.iter()
            .map(|n| {
                n.as_f64()
                    .filter(|n| n.is_finite())
                    .map(|n| n as f32)
                    .ok_or_else(|| ApiError::argument(format!("options.{key} is a list of finite numbers")))
            })
            .collect()
    };
    let find = floats("find", curve::FIND_MAX)?;
    let w = floats("weights", 3)?;
    let weights: [f32; 3] =
        w.try_into().map_err(|_| ApiError::argument("options.weights is three numbers: red, green, blue"))?;
    let ops = curve::of_json(o.get("curve").unwrap_or(&serde_json::Value::Null))?;
    Ok(CurvePatch { find, weights, ops })
}

/// `scaleConstant`'s options as a hook.
pub fn constant_of(program: u64, v: &serde_json::Value) -> ApiResult<ProgramHookKind> {
    let o = object(v, "options", &["buffer", "word", "factor", "reciprocal"])?;
    let buffer = count(o, "options", "buffer", 18)?.ok_or_else(|| ApiError::argument("options.buffer is 3 to 18"))?;
    if buffer < 3 {
        return Err(ApiError::argument("options.buffer is one of the program's uniform buffers, 3 to 18 (c3...)"));
    }
    let word = count(o, "options", "word", 16383)?
        .ok_or_else(|| ApiError::argument("options.word is the word in the buffer, 0 to 16383"))?;
    let factor =
        factor_ok(number(o, "options", "factor")?.ok_or_else(|| ApiError::argument("options.factor is a number"))?)?;
    let power = if flag(o, "options", "reciprocal")?.unwrap_or(false) { -1 } else { 1 };
    Ok(ProgramHookKind::Constant { program, buffer, word, factor, power })
}

/// `blendHistory`'s options as a hook.
pub fn history_of(program: u64, v: &serde_json::Value) -> ApiResult<ProgramHookKind> {
    let o = object(v, "options", &["weight", "radius", "channels"])?;
    let weight = number(o, "options", "weight")?
        .filter(|w| *w > 0.0 && *w <= HISTORY_WEIGHT_MAX)
        .ok_or_else(|| ApiError::argument(format!("options.weight is above 0 and at most {HISTORY_WEIGHT_MAX}")))?;
    let radius = count(o, "options", "radius", HISTORY_RADIUS_MAX)?.unwrap_or(0);
    let channels = match o.get("channels") {
        None => 0xF,
        Some(c) => {
            let text = c.as_str().unwrap_or("");
            let mut bits = 0u32;
            for ch in text.chars() {
                let bit = match ch {
                    'r' => 1,
                    'g' => 2,
                    'b' => 4,
                    'a' => 8,
                    _ => 0,
                };
                if bit == 0 || bits & bit != 0 {
                    bits = 0;
                    break;
                }
                bits |= bit;
            }
            if bits == 0 {
                return Err(ApiError::argument("options.channels is some of \"rgba\", each once"));
            }
            bits
        }
    };
    Ok(ProgramHookKind::History { program, weight: weight as f32, radius, channels })
}

impl Services {
    fn program_hook_add(
        &self,
        main: &MainThread,
        id: &ModId,
        kind: ProgramHookKind,
        what: String,
    ) -> ApiResult<Handle> {
        let h = {
            let mut g = self.programs.borrow_mut();
            let mine = g.hooks.count_of(id);
            if mine >= HOOKS_PER_MOD {
                return Err(ApiError::limit(format!("the mod has {mine} program hooks already: release one first")));
            }
            let h = g
                .hooks
                .insert(id, Hook { kind, live: LiveKey::default() })
                .ok_or_else(|| ApiError::limit("the mods' program hooks are full"))?;
            g.dirty = true;
            h
        };
        let owner = id.clone();
        let live = self.live_add(main, id, what, move |s, _| {
            s.program_hook_drop(&owner, h);
        });
        if let Some(k) = self.programs.borrow_mut().hooks.get_mut(id, h) {
            k.live = live;
        }
        Ok(h)
    }

    fn program_hook_drop(&self, id: &ModId, h: Handle) -> Option<LiveKey> {
        let mut g = self.programs.borrow_mut();
        let k = g.hooks.remove(id, h)?;
        g.dirty = true;
        Some(k.live)
    }

    /// `ProgramHook.release()`.
    pub fn program_hook_release(&self, id: &ModId, h: Handle) {
        if let Some(k) = self.program_hook_drop(id, h) {
            self.live_end(k);
        }
    }

    fn sink_ok(&self) -> ApiResult<()> {
        if self.hosts().programs.is_none() {
            return Err(ApiError::not_available("gfx.programs (no renderer takes program hooks)"));
        }
        Ok(())
    }

    /// `gfx.programs.watch`.
    pub fn program_watch(&self, main: &MainThread, id: &ModId, program: &str) -> ApiResult<Handle> {
        self.sink_ok()?;
        let program = program_key(program)?;
        self.program_hook_add(
            main,
            id,
            ProgramHookKind::Watch { program },
            format!("a watch on program {program:016x}"),
        )
    }

    /// `gfx.programs.seen`.
    pub fn program_seen(&self, id: &ModId, program: &str, presents: i64) -> ApiResult<bool> {
        let program = program_key(program)?;
        if !(1..=SEEN_MAX).contains(&presents) {
            return Err(ApiError::argument(format!("presents is 1 to {SEEN_MAX}")));
        }
        let watched = self
            .programs
            .borrow()
            .hooks
            .iter()
            .any(|(_, o, k)| o == id && matches!(k.kind, ProgramHookKind::Watch { program: p } if p == program));
        if !watched {
            return Err(ApiError::argument(format!("the mod does not watch program {program:016x}: watch it first")));
        }
        let ago = self.hosts().programs.and_then(|p| p.seen(program));
        Ok(ago.is_some_and(|a| a < presents.unsigned_abs()))
    }

    /// `gfx.programs.afterDraw`, over the mod's folder's shaders or the ones a built-in mod carries.
    pub fn program_after_draw(
        &self,
        main: &MainThread,
        id: &ModId,
        program: &str,
        options: &serde_json::Value,
        files: ShaderFiles<'_>,
    ) -> ApiResult<Handle> {
        self.sink_ok()?;
        let program = program_key(program)?;
        let o = object(options, "options", &["shader", "params"])?;
        let Some(rel) = o.get("shader").and_then(serde_json::Value::as_str) else {
            return Err(ApiError::argument("options.shader is the path of a .glsl file in the mod's folder"));
        };
        let h = self.screen_effect_make(main, id, rel, o.get("params"), EffectPoint::AfterDraw, files)?;
        self.effect_program_set(id, h, program);
        Ok(h)
    }

    /// `gfx.programs.overridePipeline`.
    pub fn program_pipeline(&self, main: &MainThread, id: &ModId, options: &serde_json::Value) -> ApiResult<Handle> {
        self.sink_ok()?;
        let kind = pipeline_of(options)?;
        self.program_hook_add(main, id, kind, "a pipeline hook".into())
    }

    /// `gfx.programs.patchCurve`.
    pub fn program_curve(&self, main: &MainThread, id: &ModId, patch: &CurvePatch) -> ApiResult<Handle> {
        self.sink_ok()?;
        let kind = curve_hook(patch)?;
        self.program_hook_add(main, id, kind, format!("a curve patch of {} operations", patch.ops.len()))
    }

    /// `gfx.programs.scaleConstant`.
    pub fn program_constant(
        &self,
        main: &MainThread,
        id: &ModId,
        program: &str,
        options: &serde_json::Value,
    ) -> ApiResult<Handle> {
        self.sink_ok()?;
        let program = program_key(program)?;
        let kind = constant_of(program, options)?;
        self.program_hook_add(main, id, kind, format!("a constant of program {program:016x} scaled"))
    }

    /// `gfx.programs.blendHistory`: one a program.
    pub fn program_history(
        &self,
        main: &MainThread,
        id: &ModId,
        program: &str,
        options: &serde_json::Value,
    ) -> ApiResult<Handle> {
        self.sink_ok()?;
        let program = program_key(program)?;
        let kind = history_of(program, options)?;
        let taken = self
            .programs
            .borrow()
            .hooks
            .iter()
            .any(|(_, _, k)| matches!(k.kind, ProgramHookKind::History { program: p, .. } if p == program));
        if taken {
            return Err(ApiError::argument(format!(
                "program {program:016x}'s target is blended with its history already"
            )));
        }
        self.program_hook_add(main, id, kind, format!("program {program:016x}'s target blended with its history"))
    }

    /// `ProgramHook.setFactor`.
    pub fn program_factor_set(&self, id: &ModId, h: Handle, factor: f64) -> ApiResult<()> {
        let mut g = self.programs.borrow_mut();
        let k = g.hooks.get_mut(id, h).ok_or_else(|| ApiError::stale("program hook"))?;
        let ProgramHookKind::Constant { factor: f, .. } = &mut k.kind else {
            return Err(ApiError::argument("setFactor is a scaleConstant hook's"));
        };
        let n = factor_ok(factor)?;
        if *f != n {
            *f = n;
            g.dirty = true;
        }
        Ok(())
    }

    /// At the frame's end: the hooks published when any changed.
    pub(crate) fn programs_step(&mut self) {
        let hosts = self.hosts();
        let g = self.programs.get_mut();
        if !g.dirty {
            return;
        }
        g.dirty = false;
        let out: Vec<ProgramHook> = g
            .hooks
            .iter()
            .map(|(h, owner, k)| ProgramHook {
                id: u64::from(h.id) << 32 | u64::from(h.generation),
                owner: owner.to_string(),
                kind: k.kind.clone(),
            })
            .collect();
        if out.is_empty() && !g.published {
            return;
        }
        g.published = !out.is_empty();
        if let Some(p) = &hosts.programs {
            p.publish(&out);
        }
    }
}

impl GfxProgramsApi for Services {
    fn watch(&self, cx: &mut CallCx<'_>, program: &str) -> ApiResult<Handle> {
        let main = cx.main()?;
        self.program_watch(main, cx.mod_id, program)
    }

    fn seen(&self, cx: &mut CallCx<'_>, program: &str, presents: i64) -> ApiResult<bool> {
        self.program_seen(cx.mod_id, program, presents)
    }

    fn after_draw(&self, cx: &mut CallCx<'_>, program: &str, options: &Json) -> ApiResult<Handle> {
        if !self.holds_p(cx.mod_id, Permission::GfxShader) {
            return Err(ApiError::permission("gfx.shader"));
        }
        let main = cx.main()?;
        let o = options.to_value()?;
        let id = cx.mod_id.clone();
        self.compiles_uncounted(cx, || self.program_after_draw(main, &id, program, &o, ShaderFiles::Folder))
    }

    fn blend_history(&self, cx: &mut CallCx<'_>, program: &str, options: &Json) -> ApiResult<Handle> {
        let main = cx.main()?;
        let o = options.to_value()?;
        self.program_history(main, cx.mod_id, program, &o)
    }

    fn override_pipeline(&self, cx: &mut CallCx<'_>, options: &Json) -> ApiResult<Handle> {
        let main = cx.main()?;
        let o = options.to_value()?;
        self.program_pipeline(main, cx.mod_id, &o)
    }

    fn patch_curve(&self, cx: &mut CallCx<'_>, options: &Json) -> ApiResult<Handle> {
        let main = cx.main()?;
        let patch = curve_of(&options.to_value()?)?;
        self.program_curve(main, cx.mod_id, &patch)
    }

    fn scale_constant(&self, cx: &mut CallCx<'_>, program: &str, options: &Json) -> ApiResult<Handle> {
        let main = cx.main()?;
        let o = options.to_value()?;
        self.program_constant(main, cx.mod_id, program, &o)
    }
}

impl ProgramHookApi for Services {
    fn set_factor(&self, cx: &mut CallCx<'_>, this: Handle, factor: f64) -> ApiResult<()> {
        self.program_factor_set(cx.mod_id, this, factor)
    }

    fn release(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        self.program_hook_release(cx.mod_id, this);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_program_key_is_16_hex_digits() {
        assert_eq!(program_key("1a7482c0ec9991ea").unwrap(), 0x1a74_82c0_ec99_91ea);
        assert_eq!(program_key("1A7482C0EC9991EA").unwrap(), 0x1a74_82c0_ec99_91ea);
        for bad in
            ["", "1a7482c0ec9991e", "1a7482c0ec9991ea0", "0x7482c0ec9991ea", "1a7482c0ec9991eg", "+a7482c0ec9991ea"]
        {
            assert!(program_key(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_curve_patch_is_read_and_checked() {
        let o = json!({ "find": [2.51, 0.03, 2.43], "weights": [0.3, 0.59, 0.11],
                        "curve": [["imm", 2], ["mul", 0, 5], ["mul", 1, 5], ["mul", 2, 5]] });
        let p = curve_of(&o).unwrap();
        assert_eq!(p.find, vec![2.51, 0.03, 2.43]);
        let ProgramHookKind::Curve { find, weights, ops } = curve_hook(&p).unwrap() else { panic!("not a curve") };
        assert_eq!((find.len(), weights, ops.len()), (3, [0.3, 0.59, 0.11], 16));
        for bad in [
            json!({ "find": [2.51], "weights": [0.3, 0.59, 0.11], "curve": [["imm", 1], ["imm", 1], ["imm", 1]] }),
            json!({ "find": [2.51, 0.03], "weights": [0.3, 0.3, 0.11], "curve": [["imm", 1], ["imm", 1], ["imm", 1]] }),
            json!({ "find": [2.51, 0.03], "weights": [0.3, 0.59], "curve": [["imm", 1], ["imm", 1], ["imm", 1]] }),
            json!({ "find": [2.51, 0.03], "weights": [0.3, 0.59, 0.11], "curve": [["imm", 1]] }),
            json!({ "find": [2.51, 0.03], "weights": [0.3, 0.59, 0.11], "curve": [], "extra": 1 }),
        ] {
            assert!(curve_of(&bad).and_then(|p| curve_hook(&p)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_constant_hook_is_checked() {
        let k = constant_of(5, &json!({ "buffer": 3, "word": 46, "factor": 4, "reciprocal": true })).unwrap();
        assert_eq!(k, ProgramHookKind::Constant { program: 5, buffer: 3, word: 46, factor: 4.0, power: -1 });
        let k = constant_of(5, &json!({ "buffer": 18, "word": 0, "factor": 0.5 })).unwrap();
        assert!(matches!(k, ProgramHookKind::Constant { power: 1, .. }));
        for bad in [
            json!({ "buffer": 2, "word": 0, "factor": 2 }),
            json!({ "buffer": 19, "word": 0, "factor": 2 }),
            json!({ "buffer": 3.5, "word": 0, "factor": 2 }),
            json!({ "buffer": 3, "word": 16384, "factor": 2 }),
            json!({ "buffer": 3, "word": -1, "factor": 2 }),
            json!({ "buffer": 3, "word": 0, "factor": 0 }),
            json!({ "buffer": 3, "word": 0, "factor": 2000 }),
            json!({ "buffer": 3, "word": 0 }),
            json!({ "buffer": 3, "word": 0, "factor": 2, "power": 2 }),
            json!({ "buffer": 3, "word": 0, "factor": 2, "reciprocal": 1 }),
            json!(7),
        ] {
            assert!(constant_of(5, &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_history_hook_is_checked() {
        let k = history_of(7, &json!({ "weight": 0.85, "channels": "gb" })).unwrap();
        assert_eq!(k, ProgramHookKind::History { program: 7, weight: 0.85, radius: 0, channels: 0b0110 });
        let k = history_of(7, &json!({ "weight": 0.5, "radius": 4 })).unwrap();
        assert_eq!(k, ProgramHookKind::History { program: 7, weight: 0.5, radius: 4, channels: 0xF });
        for bad in [
            json!({}),
            json!({ "weight": 0 }),
            json!({ "weight": 0.96 }),
            json!({ "weight": 0.5, "radius": 5 }),
            json!({ "weight": 0.5, "radius": 1.5 }),
            json!({ "weight": 0.5, "channels": "" }),
            json!({ "weight": 0.5, "channels": "gg" }),
            json!({ "weight": 0.5, "channels": "x" }),
            json!({ "weight": 0.5, "channels": 6 }),
            json!({ "weight": 0.5, "blend": 1 }),
        ] {
            assert!(history_of(7, &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_pipeline_hook_names_a_program_or_a_shape() {
        let k =
            pipeline_of(&json!({ "program": "0000000000000abc", "depthBias": { "constant": 3, "slope": 4 } })).unwrap();
        assert_eq!(
            k,
            ProgramHookKind::Pipeline {
                draws: PipelineMatch::Program(0xabc),
                constant: 3.0,
                slope: 4.0,
                clamp: 0.0,
                replace: false
            }
        );
        let k = pipeline_of(&json!({
            "target": { "colors": 0, "depth": true, "square": true, "maxSide": 768 },
            "depthBias": { "constant": 250000 },
            "replace": true,
        }))
        .unwrap();
        let ProgramHookKind::Pipeline { draws: PipelineMatch::Shape(s), replace: true, .. } = k else {
            panic!("{k:?}")
        };
        assert_eq!(
            s,
            TargetShape { colors: Some(0), depth: Some(true), square: Some(true), min_side: 0, max_side: 768 }
        );
        for bad in [
            json!({ "depthBias": {} }),
            json!({ "program": "0000000000000abc", "target": {}, "depthBias": {} }),
            json!({ "program": "0000000000000abc" }),
            json!({ "program": "abc", "depthBias": {} }),
            json!({ "program": "0000000000000abc", "depthBias": { "units": 1 } }),
            json!({ "program": "0000000000000abc", "depthBias": { "constant": 1e9 } }),
            json!({ "target": { "minSide": 800, "maxSide": 768 }, "depthBias": {} }),
            json!({ "target": { "colors": 9 }, "depthBias": {} }),
            json!({ "target": { "wide": true }, "depthBias": {} }),
        ] {
            assert!(pipeline_of(&bad).is_err(), "{bad}");
        }
    }
}
