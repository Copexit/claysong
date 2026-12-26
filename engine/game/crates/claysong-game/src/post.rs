//! The post-process passes the renderer draws (`game.h`'s `game_post_passes`): mods' GLSL effects and output effects
//! (Claysong's CRT filter and colour-vision correction among them), as the API's gfx service publishes them
//! (game/DESIGN.md, "The post-process interface"), and what the renderer reports back of each (`game_post_report`).
//!
//! The list is published whole. The renderer reads it from its own thread at any time, and keeps the pointer until
//! it sees a new generation; so the list stays valid until the generation has changed twice: the one before the
//! current is kept alongside it.
//!
//! [`Sink`] is the gfx service's `PostSink` over this: it publishes, reads the reports, and checks a shader's SPIR-V
//! against the effects' template ([`api::spirv`], `fx_spirv_check` and `fx_spirv_source` in Rust).

use core::ffi::{c_char, c_int};
use std::collections::BTreeMap;
use std::ffi::CString;
use std::sync::{Arc, Mutex, PoisonError};

use api::services::host::{
    Fill, InputFrom, OutputWhen, PassReport, PostKind, PostPass, PostPoint, PostSink, PostStep, RendererFacts,
    ShaderInfo, StepFormat, StepSize,
};

/// A pass's kind (`GamePass.kind`): a mod's GLSL screen effect. (1 and 2 were the CRT filter's and colour vision's, output
/// effects of game/mods/crt and game/mods/colour-vision now.)
pub const GAME_PASS_SHADER: u32 = 3;
/// A pass's kind: one pass of an output effect (`gfx.outputEffect`), at [`GAME_PASS_PRESENT`].
pub const GAME_PASS_OUTPUT_FX: u32 = 4;

/// Where a pass runs (`GamePass.point`): before the upscaler.
pub const GAME_PASS_BEFORE_UPSCALE: u32 = 0;
/// After the upscaler, at the output size, before the game's HUD.
pub const GAME_PASS_AFTER_UPSCALE: u32 = 1;
/// After those, still before the HUD.
pub const GAME_PASS_OUTPUT: u32 = 2;
/// On the whole picture as presented: the output effects'.
pub const GAME_PASS_PRESENT: u32 = 3;
/// On the colour target of each draw of `GamePass.program`, right after that draw (`gfx.programs.afterDraw`).
pub const GAME_PASS_AFTER_DRAW: u32 = 4;

/// An output effect's image size (`GameOutStep.size`): the output's.
pub const GAME_OUT_SIZE_OUTPUT: u32 = 0;
/// A share of the output each side (`GameOutStep.scale`).
pub const GAME_OUT_SIZE_SCALE: u32 = 1;
/// `GameOutStep.lines` high, as wide as the output's aspect makes it.
pub const GAME_OUT_SIZE_LINES: u32 = 2;

/// An output effect's image format (`GameOutStep.format`; the last pass's is the stage's).
pub const GAME_OUT_RGBA16F: u32 = 0;
/// RGBA8.
pub const GAME_OUT_RGBA8: u32 = 1;
/// RGBA32F.
pub const GAME_OUT_RGBA32F: u32 = 2;

/// What a binding samples (`GameOutInput.from`): the pass before's image.
pub const GAME_OUT_FROM_PREVIOUS: u32 = 0;
/// The picture the effect takes.
pub const GAME_OUT_FROM_PICTURE: u32 = 1;
/// An earlier pass's image, `GameOutInput.step`.
pub const GAME_OUT_FROM_STEP: u32 = 2;
/// The scene's depth at the render size, at binding 1 of a screen effect (`GAME_PASS_SHADER` at
/// `GAME_PASS_BEFORE_UPSCALE`, its `out` set) that asked for it (`gfx.effect`'s `inputs: ["depth"]`).
pub const GAME_OUT_FROM_DEPTH: u32 = 3;

/// What the renderer writes into a pass's block each frame (`GameOutFill.what`): SourceSize (vec4: width, height,
/// 1/width, 1/height).
pub const GAME_FILL_SOURCE_SIZE: u32 = 1;
/// OutputSize (vec4).
pub const GAME_FILL_OUTPUT_SIZE: u32 = 2;
/// FinalViewportSize (vec4).
pub const GAME_FILL_FINAL_VIEWPORT_SIZE: u32 = 3;
/// hdr (float).
pub const GAME_FILL_HDR: u32 = 4;
/// paperWhite (float).
pub const GAME_FILL_PAPER_WHITE: u32 = 5;
/// peakNits (float).
pub const GAME_FILL_PEAK_NITS: u32 = 6;
/// worldDrawn (float).
pub const GAME_FILL_WORLD_DRAWN: u32 = 7;
/// depthModel (vec4: a, b of the scene's depth `d = a + b / v` for a distance `v` along the view, and the share of the
/// depth image the scene fills, across and down). A screen effect's with the depth only.
pub const GAME_FILL_DEPTH_MODEL: u32 = 8;

/// When an output effect is drawn (`GamePass.when`): every frame.
pub const GAME_OUT_ALWAYS: u32 = 0;
/// Only in frames that drew the game's 3D world (in the last 3 presents).
pub const GAME_OUT_WORLD: u32 = 1;
/// Only in those that did not.
pub const GAME_OUT_NO_WORLD: u32 = 2;

/// The most bindings of an output effect's pass (`GameOutStep.inputs`).
pub const GAME_OUT_INPUTS: usize = 4;
/// The most fills of one (`GameOutStep.fills`).
pub const GAME_OUT_FILLS: usize = 8;

/// `GamePass` of `game.h`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GamePass {
    id: u64,
    kind: u32,
    point: u32,
    order: i32,
    code: *const c_char,
    code_len: u32,
    spirv: *const u32,
    spirv_words: u32,
    block: *const u8,
    block_len: u32,
    enabled: i32,
    revision: u32,
    owner: *const c_char,
    step: u32,
    steps: u32,
    hdr: u32,
    when: u32,
    split: f32,
    out: *const GameOutStep,
    program: u64,
}

/// `GameOutInput` of `game.h`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct GameOutInput {
    from: u32,
    step: u32,
    nearest: u32,
    black_edge: u32,
}

/// `GameOutFill` of `game.h`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct GameOutFill {
    what: u32,
    offset: u32,
}

/// `GameOutStep` of `game.h`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct GameOutStep {
    size: u32,
    scale: f32,
    lines: u32,
    max_scale: f32,
    format: u32,
    ninputs: u32,
    inputs: [GameOutInput; GAME_OUT_INPUTS],
    nfills: u32,
    fills: [GameOutFill; GAME_OUT_FILLS],
}

impl GameOutStep {
    fn of(st: &PostStep) -> Self {
        let mut o = Self::default();
        match st.size {
            StepSize::Output => {}
            StepSize::Scale(k) => (o.size, o.scale) = (GAME_OUT_SIZE_SCALE, k),
            StepSize::Lines { lines, max_scale } => {
                (o.size, o.lines, o.max_scale) = (GAME_OUT_SIZE_LINES, lines, max_scale);
            }
        }
        o.format = match st.format {
            StepFormat::Rgba16f => GAME_OUT_RGBA16F,
            StepFormat::Rgba8 => GAME_OUT_RGBA8,
            StepFormat::Rgba32f => GAME_OUT_RGBA32F,
        };
        for (d, i) in o.inputs.iter_mut().zip(&st.inputs) {
            let (from, step) = match i.from {
                InputFrom::Previous => (GAME_OUT_FROM_PREVIOUS, 0),
                InputFrom::Picture => (GAME_OUT_FROM_PICTURE, 0),
                InputFrom::Step(k) => (GAME_OUT_FROM_STEP, k),
                InputFrom::Depth => (GAME_OUT_FROM_DEPTH, 0),
            };
            *d = GameOutInput { from, step, nearest: u32::from(i.nearest), black_edge: u32::from(i.black_edge) };
            o.ninputs += 1;
        }
        for (d, (f, at)) in o.fills.iter_mut().zip(&st.fills) {
            *d = GameOutFill { what: fill_code(*f), offset: u32::try_from(*at).unwrap_or(u32::MAX) };
            o.nfills += 1;
        }
        o
    }
}

/// `GamePassList` of `game.h`.
#[repr(C)]
#[derive(Debug)]
pub struct GamePassList {
    generation: u64,
    count: u32,
    passes: *const GamePass,
}

/// One published list and the memory its pointers point into.
struct Published {
    list: GamePassList,
    _passes: Vec<GamePass>,
    _held: Vec<PostPass>,
    _texts: Vec<CString>,
    _outs: Vec<GameOutStep>,
}

// SAFETY: a published list is never written again; its pointers point into its own Vecs (and the Arcs its passes
// hold), which live as long as it.
unsafe impl Send for Published {}
// SAFETY: as Send: read-only once made.
unsafe impl Sync for Published {}

struct Lists {
    current: Arc<Published>,
    /// The list before `current`, only held: a pointer the renderer took from it stays valid one generation more.
    _before: Option<Arc<Published>>,
}

/// `GameOutFill.what` of a fill.
fn fill_code(f: Fill) -> u32 {
    match f {
        Fill::SourceSize => GAME_FILL_SOURCE_SIZE,
        Fill::OutputSize => GAME_FILL_OUTPUT_SIZE,
        Fill::FinalViewportSize => GAME_FILL_FINAL_VIEWPORT_SIZE,
        Fill::Hdr => GAME_FILL_HDR,
        Fill::PaperWhite => GAME_FILL_PAPER_WHITE,
        Fill::PeakNits => GAME_FILL_PEAK_NITS,
        Fill::WorldDrawn => GAME_FILL_WORLD_DRAWN,
        Fill::DepthModel => GAME_FILL_DEPTH_MODEL,
    }
}

/// `GamePass.kind` of a kind.
fn kind_code(k: PostKind) -> u32 {
    match k {
        PostKind::Shader => GAME_PASS_SHADER,
        PostKind::Output => GAME_PASS_OUTPUT_FX,
    }
}

/// `GamePass.point` of a point.
fn point_code(p: PostPoint) -> u32 {
    match p {
        PostPoint::BeforeUpscale => GAME_PASS_BEFORE_UPSCALE,
        PostPoint::AfterUpscale => GAME_PASS_AFTER_UPSCALE,
        PostPoint::Output => GAME_PASS_OUTPUT,
        PostPoint::Present => GAME_PASS_PRESENT,
        PostPoint::AfterDraw => GAME_PASS_AFTER_DRAW,
    }
}

fn make(generation: u64, passes: &[PostPass]) -> Arc<Published> {
    let mut held: Vec<PostPass> = passes.to_vec();
    held.sort_by_key(|p| (point_code(p.point), p.order, p.id));
    // (an output effect's passes' images, made first: the entries point into this Vec, which never grows after)
    let outs: Vec<GameOutStep> = held.iter().flat_map(|p| p.steps.iter().map(GameOutStep::of)).collect();
    let mut texts = Vec::new();
    let mut out = Vec::with_capacity(held.len());
    let mut next_out = 0usize;
    let text = |t: &str| CString::new(t.replace('\0', "")).unwrap_or_default();
    let len = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    for p in &held {
        let owner = text(&p.owner);
        let base = GamePass {
            id: p.id,
            kind: kind_code(p.kind),
            point: point_code(p.point),
            order: p.order,
            code: core::ptr::null(),
            code_len: 0,
            spirv: core::ptr::null(),
            spirv_words: 0,
            block: core::ptr::null(),
            block_len: 0,
            enabled: i32::from(p.enabled),
            revision: p.revision,
            owner: owner.as_ptr(),
            step: 0,
            steps: 0,
            hdr: if p.hdr { 1 + u32::from(p.nits32) } else { 0 },
            when: match p.when {
                OutputWhen::Always => GAME_OUT_ALWAYS,
                OutputWhen::World => GAME_OUT_WORLD,
                OutputWhen::NoWorld => GAME_OUT_NO_WORLD,
            },
            split: p.split.unwrap_or(-1.0),
            out: core::ptr::null(),
            program: p.program,
        };
        if p.kind == PostKind::Output {
            let n = len(p.steps.len());
            for (k, st) in p.steps.iter().enumerate() {
                // (a CString's buffer does not move when the CString is moved into the Vec: the pointers stay valid)
                let code = text(&st.code);
                out.push(GamePass {
                    code: code.as_ptr(),
                    code_len: len(code.as_bytes().len()),
                    spirv: st.spirv.as_ptr(),
                    spirv_words: len(st.spirv.len()),
                    block: if st.block.is_empty() { core::ptr::null() } else { st.block.as_ptr() },
                    block_len: len(st.block.len()),
                    step: len(k),
                    steps: n,
                    out: outs.get(next_out).map_or(core::ptr::null(), |o| o as *const GameOutStep),
                    ..base
                });
                next_out += 1;
                texts.push(code);
            }
        } else {
            let code = p.code.as_deref().map(text);
            let (code_ptr, code_len) =
                code.as_ref().map_or((core::ptr::null(), 0), |c| (c.as_ptr(), len(c.as_bytes().len())));
            let (spirv, spirv_words) =
                p.spirv.as_ref().map_or((core::ptr::null(), 0), |s| (s.as_ptr(), u32::try_from(s.len()).unwrap_or(0)));
            out.push(GamePass {
                code: code_ptr,
                code_len,
                spirv,
                spirv_words,
                block: if p.block.is_empty() { core::ptr::null() } else { p.block.as_ptr() },
                block_len: u32::try_from(p.block.len()).unwrap_or(0),
                // (a screen effect with the scene's depth: its inputs and fills; null for the others)
                out: if p.steps.is_empty() {
                    core::ptr::null()
                } else {
                    outs.get(next_out).map_or(core::ptr::null(), |o| o as *const GameOutStep)
                },
                ..base
            });
            next_out += p.steps.len();
            texts.extend(code);
        }
        texts.push(owner);
    }
    let list = GamePassList { generation, count: u32::try_from(out.len()).unwrap_or(0), passes: out.as_ptr() };
    Arc::new(Published { list, _passes: out, _held: held, _texts: texts, _outs: outs })
}

static LISTS: Mutex<Option<Lists>> = Mutex::new(None);
static REPORTS: Mutex<BTreeMap<u64, PassReport>> = Mutex::new(BTreeMap::new());

/// Publishes the passes to draw from the next frame on, in place of the last list (the gfx service, main thread).
pub fn publish(passes: &[PostPass]) {
    let mut g = LISTS.lock().unwrap_or_else(PoisonError::into_inner);
    let generation = g.as_ref().map_or(1, |l| l.current.list.generation + 1);
    let new = make(generation, passes);
    let before = g.take().map(|l| l.current);
    *g = Some(Lists { current: new, _before: before });
    drop(g);
    // (the reports of passes that are gone)
    REPORTS.lock().unwrap_or_else(PoisonError::into_inner).retain(|id, _| passes.iter().any(|p| p.id == *id));
}

/// The passes to draw this frame. Any thread; valid until the generation changes twice.
#[unsafe(no_mangle)]
pub extern "C" fn game_post_passes() -> *const GamePassList {
    let mut g = LISTS.lock().unwrap_or_else(PoisonError::into_inner);
    let l = g.get_or_insert_with(|| Lists { current: make(0, &[]), _before: None });
    &raw const l.current.list
}

/// A shader pass's state in `game_post_report`: not made yet (its pipeline compiles).
pub const GAME_PASS_WAITING: c_int = 0;
/// It runs.
pub const GAME_PASS_RUNNING: c_int = 1;
/// Stopped (over its budget, a compile error): `why` says.
pub const GAME_PASS_STOPPED: c_int = 2;
/// This renderer cannot run it.
pub const GAME_PASS_UNSUPPORTED: c_int = 3;

/// The renderer's report of a shader pass: its state (`GAME_PASS_WAITING` .. `GAME_PASS_UNSUPPORTED`), its GPU time last frame in microseconds (0: not
/// measured), and why it stopped (null: none). The renderer's thread.
///
/// # Safety
///
/// `why` null or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_post_report(id: u64, st: c_int, gpu_us: u32, why: *const c_char) {
    // SAFETY: the caller's contract.
    let why = unsafe { crate::options::c_str(why) }.map(str::to_owned);
    let unsupported = st == GAME_PASS_UNSUPPORTED;
    let report = PassReport {
        running: st == GAME_PASS_RUNNING,
        stopped: (st == GAME_PASS_STOPPED).then(|| why.clone().unwrap_or_else(|| "stopped by the renderer".into())),
        unsupported,
        why: why.filter(|_| unsupported),
        gpu_ms: (gpu_us > 0).then(|| f64::from(gpu_us) / 1000.0),
    };
    REPORTS.lock().unwrap_or_else(PoisonError::into_inner).insert(id, report);
}

/// The gfx service's sink of passes.
#[derive(Debug, Default, Clone, Copy)]
pub struct Sink;

impl PostSink for Sink {
    fn publish(&self, passes: &[PostPass]) {
        publish(passes);
    }

    fn report(&self, id: u64) -> Option<PassReport> {
        REPORTS.lock().unwrap_or_else(PoisonError::into_inner).get(&id).cloned()
    }

    fn check(&self, spirv: &[u32]) -> Result<ShaderInfo, String> {
        api::spirv::check(spirv)
    }

    fn renderer(&self) -> RendererFacts {
        // (the renderer's status; nothing known with none)
        host_sys::settings_connection::status()
            .map_or_else(|| facts(0, 0), |s| facts(i32::from(s.render_state), i32::from(s.memory_tier)))
    }

    fn reshade_split(&self, split: Option<f32>) {
        host_sys::options::set_renderer(RESHADE_SPLIT_OPTION, reshade_split_value(split));
    }
}

/// `HOS_OPT_RESHADE_SPLIT` (gpu/vk/vk_api.h): the ReShade preset's before/after line, in ten-thousandths of the width.
const RESHADE_SPLIT_OPTION: i32 = 3996;

/// The line as `HOS_OPT_RESHADE_SPLIT` takes it: 0 to 10000, -1 for none.
fn reshade_split_value(split: Option<f32>) -> i32 {
    split.map_or(-1, |s| (s.clamp(0.0, 1.0) * 10000.0).round() as i32)
}

/// The renderer's state from its answers: `HOS_RENDER_HDR` 1, `HOS_RENDER_NATIVE_HDR` 2, `HOS_RENDER_MENU_OPEN` 4; a
/// tier of 1 to 5.
fn facts(state: i32, tier: i32) -> RendererFacts {
    RendererFacts {
        tier: u8::try_from(tier).ok().filter(|t| (1..=5).contains(t)),
        hdr: state & 1 != 0,
        native_hdr: state & 2 != 0,
        menu_open: state & 4 != 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list is one for the process: the tests take turns.
    static TURN: Mutex<()> = Mutex::new(());

    fn pass(id: u64, kind: PostKind, order: i32) -> PostPass {
        PostPass {
            id,
            kind,
            point: PostPoint::Output,
            order,
            code: None,
            spirv: None,
            block: Vec::new(),
            enabled: true,
            revision: 0,
            owner: "local/sepia".into(),
            steps: Vec::new(),
            hdr: false,
            when: OutputWhen::Always,
            split: None,
            nits32: false,
            program: 0,
        }
    }

    #[test]
    fn an_effect_after_a_programs_draws_carries_its_program() {
        let p = PostPass { point: PostPoint::AfterDraw, program: 0x1234, ..pass(9, PostKind::Shader, 0) };
        let l = make(1, &[p]);
        // SAFETY: one entry, as made.
        let e = unsafe { &*l.list.passes };
        assert_eq!((e.point, e.program), (4, 0x1234));
    }

    #[test]
    fn lists_are_sorted_by_point_then_order_and_the_one_before_is_kept() {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        publish(&[pass(1, PostKind::Shader, 10), pass(2, PostKind::Shader, 0)]);
        let first = game_post_passes();
        publish(&[]);
        // SAFETY: test: the list before the current one is still kept, so the old pointer is valid.
        let l = unsafe { &*first };
        assert_eq!(l.count, 2);
        // SAFETY: as above: count passes at passes.
        let ids: Vec<u64> = unsafe { core::slice::from_raw_parts(l.passes, 2) }.iter().map(|p| p.id).collect();
        assert_eq!(ids, [2, 1]);
    }

    #[test]
    fn an_output_effect_is_an_entry_a_pass_with_its_images() {
        use api::services::host::StepInput;
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let step = |size, k: u8| PostStep {
            code: format!("// pass {k}"),
            spirv: vec![0x0723_0203, u32::from(k)].into(),
            block: vec![k; 8],
            size,
            format: StepFormat::Rgba8,
            inputs: vec![StepInput { from: InputFrom::Step(0), nearest: true, black_edge: true }],
            fills: vec![(Fill::OutputSize, 4)],
        };
        let mut fx = pass(9, PostKind::Output, 0);
        fx.point = PostPoint::Present;
        fx.hdr = true;
        fx.when = OutputWhen::NoWorld;
        fx.split = Some(0.25);
        fx.steps = vec![step(StepSize::Lines { lines: 240, max_scale: 0.5 }, 1), step(StepSize::Output, 2)];
        publish(&[fx, pass(3, PostKind::Shader, 0)]);
        // SAFETY: test: the list just published, valid until it is published twice more.
        let l = unsafe { &*game_post_passes() };
        assert_eq!(l.count, 3);
        // SAFETY: as above: count passes at passes.
        let ps = unsafe { core::slice::from_raw_parts(l.passes, 3) };
        assert_eq!(ps.iter().map(|p| (p.id, p.kind, p.point)).collect::<Vec<_>>(), [(3, 3, 2), (9, 4, 3), (9, 4, 3)]);
        assert_eq!((ps[1].step, ps[1].steps, ps[2].step, ps[1].hdr, ps[1].when), (0, 2, 1, 1, 2));
        assert_eq!((ps[1].split, ps[0].split), (0.25, -1.0), "the line, or none");
        // SAFETY: as above: an output pass's out points into the published list's own steps.
        let (a, b) = unsafe { (&*ps[1].out, &*ps[2].out) };
        assert_eq!((a.size, a.lines, a.max_scale, a.format, a.ninputs, a.nfills), (2, 240, 0.5, 1, 1, 1));
        assert_eq!((a.inputs[0].from, a.inputs[0].nearest, a.inputs[0].black_edge), (2, 1, 1));
        assert_eq!((a.fills[0].what, a.fills[0].offset), (GAME_FILL_OUTPUT_SIZE, 4));
        assert_eq!(b.size, 0);
        assert_eq!((ps[2].spirv_words, ps[2].block_len), (2, 8));
        assert!(ps[0].out.is_null());
    }

    #[test]
    fn a_screen_effect_with_the_depth_carries_its_inputs_and_fill() {
        use api::services::host::StepInput;
        let step = PostStep {
            code: "// depth".into(),
            spirv: vec![0x0723_0203].into(),
            block: vec![0; 32],
            size: StepSize::Output,
            format: StepFormat::Rgba16f,
            inputs: vec![
                StepInput { from: InputFrom::Picture, nearest: false, black_edge: false },
                StepInput { from: InputFrom::Depth, nearest: true, black_edge: false },
            ],
            fills: vec![(Fill::DepthModel, 16)],
        };
        let mut fx = pass(5, PostKind::Shader, 0);
        fx.point = PostPoint::BeforeUpscale;
        fx.steps = vec![step];
        // (an output effect after it in the list: its out is its own, not the depth effect's)
        let mut out = pass(6, PostKind::Output, 0);
        out.point = PostPoint::Present;
        out.steps = vec![PostStep {
            code: "// out".into(),
            spirv: vec![0x0723_0203].into(),
            block: Vec::new(),
            size: StepSize::Output,
            format: StepFormat::Rgba8,
            inputs: vec![StepInput { from: InputFrom::Picture, nearest: false, black_edge: false }],
            fills: Vec::new(),
        }];
        let l = make(1, &[out, fx, pass(7, PostKind::Shader, 0)]);
        // SAFETY: three entries, as made.
        let ps = unsafe { core::slice::from_raw_parts(l.list.passes, 3) };
        assert_eq!(ps.iter().map(|p| p.id).collect::<Vec<_>>(), [5, 7, 6]);
        // SAFETY: the depth effect's out points into the list's own steps.
        let d = unsafe { &*ps[0].out };
        assert_eq!((d.ninputs, d.inputs[1].from, d.nfills), (2, GAME_OUT_FROM_DEPTH, 1));
        assert_eq!((d.fills[0].what, d.fills[0].offset), (GAME_FILL_DEPTH_MODEL, 16));
        assert!(ps[1].out.is_null(), "a screen effect without the depth has no out");
        // SAFETY: as above.
        assert_eq!(unsafe { &*ps[2].out }.format, GAME_OUT_RGBA8, "the output effect's out is its own");
    }

    #[test]
    fn the_renderers_state_is_read_from_its_bits() {
        assert_eq!(facts(0, 0), RendererFacts::default());
        let f = facts(1 | 2 | 4, 3);
        assert_eq!(f, RendererFacts { tier: Some(3), hdr: true, native_hdr: true, menu_open: true });
        assert_eq!(facts(1, 9).tier, None, "a tier past Ultra is not one");
    }

    #[test]
    fn a_report_is_read_back_by_its_pass() {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        publish(&[pass(7, PostKind::Shader, 0)]);
        // SAFETY: test: a static NUL-terminated string.
        unsafe { game_post_report(7, GAME_PASS_STOPPED, 0, c"over budget".as_ptr()) };
        let r = Sink.report(7).unwrap();
        assert_eq!(r.stopped.as_deref(), Some("over budget"));
        assert!(!r.running);
    }
}
