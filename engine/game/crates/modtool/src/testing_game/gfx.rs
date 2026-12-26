//! The fake game's renderer of the mods' world shapes (`gfx.world`): it takes the lists the gfx service publishes, as
//! the game's renderer does (`longshot-game::world`), and gives a test what it would draw this frame
//! (`game.gfx.world.items()`): a line as itself, a box as its 12 edges, a circle as its segments, a billboard as its
//! text or its image's quad.

use std::sync::{Mutex, PoisonError};

use api::services::gfx::WORLD_CIRCLE_SEGMENTS;
use api::services::host::{
    PassReport, PostPass, PostSink, RendererFacts, ShaderInfo, WorldDraw, WorldDrawShape, WorldSink,
};
use serde_json::{Value as J, json};

/// The last list published.
#[derive(Default)]
pub struct FakeWorld {
    shapes: Mutex<Vec<WorldDraw>>,
}

impl WorldSink for FakeWorld {
    fn publish(&self, shapes: &[WorldDraw]) {
        *self.shapes.lock().unwrap_or_else(PoisonError::into_inner) = shapes.to_vec();
    }
}

fn v3(p: [f32; 3]) -> J {
    json!({ "x": f64::from(p[0]), "y": f64::from(p[1]), "z": f64::from(p[2]) })
}

/// RGBA 0 to 1 packed in a number (0xff5040ff).
fn packed(c: [f32; 4]) -> u32 {
    c.iter().fold(0, |n, v| (n << 8) | (v.clamp(0.0, 1.0) * 255.0).round() as u32)
}

impl FakeWorld {
    /// What the renderer draws now: `[{ kind: "line" | "quad" | "text", a, b?, color, size, occlude, maxDistance,
    /// fade, text?, image?, background?, pixels?, shape }]`.
    pub fn items(&self) -> J {
        let shapes = self.shapes.lock().unwrap_or_else(PoisonError::into_inner);
        let mut out = Vec::new();
        for d in shapes.iter() {
            let occlude = ["hide", "fade", "none"].get(usize::from(d.occlude)).copied().unwrap_or("none");
            let base = json!({ "color": packed(d.color), "size": d.width, "occlude": occlude,
                "maxDistance": d.max_distance, "fade": d.fade, "shape": d.id >> 32 });
            let mut line = |a: [f32; 3], b: [f32; 3]| {
                let mut i = base.clone();
                i["kind"] = json!("line");
                i["a"] = v3(a);
                i["b"] = v3(b);
                out.push(i);
            };
            match &d.shape {
                WorldDrawShape::Line(a, b) => line(*a, *b),
                WorldDrawShape::Box(lo, hi) => {
                    let c = |k: usize| [[lo, hi][k & 1][0], [lo, hi][(k >> 1) & 1][1], [lo, hi][(k >> 2) & 1][2]];
                    for k in 0..8 {
                        for bit in [1, 2, 4] {
                            if k & bit == 0 {
                                line(c(k), c(k | bit));
                            }
                        }
                    }
                }
                WorldDrawShape::Circle { center, radius } => {
                    let at = |i: usize| {
                        let t = std::f32::consts::TAU * i as f32 / WORLD_CIRCLE_SEGMENTS as f32;
                        [center[0] + radius * t.cos(), center[1], center[2] + radius * t.sin()]
                    };
                    for i in 0..WORLD_CIRCLE_SEGMENTS {
                        line(at(i), at(i + 1));
                    }
                }
                WorldDrawShape::Billboard { at, text, image, background, size, pixels } => {
                    let mut i = base.clone();
                    i["kind"] = json!(if text.is_some() { "text" } else { "quad" });
                    i["a"] = v3(*at);
                    i["size"] = json!(size);
                    i["text"] = json!(text);
                    i["image"] = json!(image.as_ref().map(|m| m.id));
                    i["background"] = if background[3] > 0.0 { json!(packed(*background)) } else { J::Null };
                    i["pixels"] = json!(pixels);
                    out.push(i);
                }
                WorldDrawShape::Model { transform, .. } => {
                    let mut i = base.clone();
                    i["kind"] = json!("model");
                    i["a"] = v3([transform[3], transform[7], transform[11]]);
                    out.push(i);
                }
            }
        }
        J::Array(out)
    }
}

/// The fake renderer's post-process passes (`gfx.effect`): it takes the lists the gfx service publishes, checks a
/// mod's shader with the renderer's own check (`api::spirv`), and reports each pass as a test says
/// (`game.gfx.report`).
#[derive(Default)]
pub struct FakePost {
    reports: Mutex<std::collections::HashMap<u64, PassReport>>,
    renderer: Mutex<RendererFacts>,
    /// The ReShade before/after line last set (`gfx.setReShadeSplit`; `game.gfx.reshadeSplit`).
    reshade_split: Mutex<Option<f32>>,
}

impl PostSink for FakePost {
    fn publish(&self, _passes: &[PostPass]) {}

    fn report(&self, id: u64) -> Option<PassReport> {
        self.reports.lock().unwrap_or_else(PoisonError::into_inner).get(&id).cloned()
    }

    fn check(&self, spirv: &[u32]) -> Result<ShaderInfo, String> {
        api::spirv::check(spirv)
    }

    fn renderer(&self) -> RendererFacts {
        *self.renderer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn reshade_split(&self, split: Option<f32>) {
        *self.reshade_split.lock().unwrap_or_else(PoisonError::into_inner) = split;
    }
}

/// The fake game's renderer side of `gfx.programs`: the hooks last published kept, no program ever drawn; a test reads
/// the constant hooks (`game.gfx.constants`).
#[derive(Default)]
pub struct FakePrograms {
    hooks: Mutex<Vec<api::services::host::ProgramHook>>,
    seen: Mutex<std::collections::HashMap<u64, u64>>,
}

impl api::services::host::ProgramSink for FakePrograms {
    fn publish(&self, hooks: &[api::services::host::ProgramHook]) {
        *self.hooks.lock().unwrap_or_else(PoisonError::into_inner) = hooks.to_vec();
    }

    fn seen(&self, program: u64) -> Option<u64> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).get(&program).copied()
    }
}

impl FakePrograms {
    /// The constant hooks last published, in their order: `{ owner, program, buffer, word, factor, reciprocal }`, the
    /// program as its 16 hex digits.
    pub fn constants(&self) -> J {
        let hooks = self.hooks.lock().unwrap_or_else(PoisonError::into_inner);
        let list = hooks.iter().filter_map(|h| match h.kind {
            api::services::host::ProgramHookKind::Constant { program, buffer, word, factor, power } => Some(json!({
                "owner": h.owner,
                "program": format!("{program:016x}"),
                "buffer": buffer,
                "word": word,
                "factor": factor,
                "reciprocal": power < 0,
            })),
            _ => None,
        });
        J::Array(list.collect())
    }
}

impl FakePost {
    /// The ReShade before/after line the renderer was last given (`null`: none).
    pub fn reshade_split_now(&self) -> Option<f32> {
        *self.reshade_split.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl FakePost {
    /// The renderer's state a test sets (`game.gfx.setRenderer`): `{ tier?, hdr?, nativeHdr?, menuOpen? }`, each
    /// left out as it was (a tier of null: not known).
    pub fn set_renderer(&self, a: &J) -> Result<(), String> {
        let mut f = self.renderer.lock().unwrap_or_else(PoisonError::into_inner);
        let flag = |k: &str, now: bool| match &a[k] {
            J::Null => Ok(now),
            J::Bool(b) => Ok(*b),
            _ => Err(format!("gfx.setRenderer: {k} is true or false")),
        };
        f.hdr = flag("hdr", f.hdr)?;
        f.native_hdr = flag("nativeHdr", f.native_hdr)?;
        f.menu_open = flag("menuOpen", f.menu_open)?;
        if f.native_hdr {
            f.hdr = true;
        }
        if let Some(t) = a.get("tier") {
            f.tier = match t {
                J::Null => None,
                t => Some(
                    t.as_u64()
                        .and_then(|t| u8::try_from(t).ok())
                        .filter(|t| (1..=5).contains(t))
                        .ok_or("gfx.setRenderer: tier is 1 (Minimum) to 5 (Ultra), or null")?,
                ),
            };
        }
        Ok(())
    }

    /// What the renderer says of the pass `id`: `{ state: "waiting" | "running" | "stopped" | "unsupported", reason,
    /// gpuMs }`.
    pub fn set_report(&self, id: u64, a: &J) {
        let state = a["state"].as_str().unwrap_or("running");
        let reason = a["reason"].as_str().map(str::to_owned);
        let r = PassReport {
            running: state == "running",
            stopped: (state == "stopped").then(|| reason.unwrap_or_else(|| "stopped by the renderer".into())),
            unsupported: state == "unsupported",
            why: a["reason"].as_str().filter(|_| state == "unsupported").map(str::to_owned),
            gpu_ms: a["gpuMs"].as_f64(),
        };
        self.reports.lock().unwrap_or_else(PoisonError::into_inner).insert(id, r);
    }
}
