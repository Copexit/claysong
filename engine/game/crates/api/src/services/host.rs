//! What only the game side's top crate (`longshot-game`, over the host and the renderer) can give the services: each a
//! trait here, set on the services once at start ([`Services::set_hosts`]). The services work without them: a part
//! that has none reads as absent (no memory map: every range unmapped; no post sink: effects wait unpublished; no audio
//! out: sounds load and play silently).

use std::path::PathBuf;
use std::sync::Arc;

use super::audio_mix::Pcm;

/// A part of the game's memory, as the host's map names it (`hos_mem_part`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemPart {
    /// Nothing the game was given in one piece.
    Unmapped,
    /// A module's code (r-x).
    Code,
    /// A module's read-only data.
    ReadOnly,
    /// A module's data (rw-).
    Data,
    /// The heap, as far as it has grown.
    Heap,
    /// An address region the game mapped.
    Region,
    /// Claysong's own objects.
    System,
}

impl MemPart {
    /// Its name, as a `MemoryError`'s reason says it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            MemPart::Unmapped => "unmapped",
            MemPart::Code => "code",
            MemPart::ReadOnly => "readOnly",
            MemPart::Data => "data",
            MemPart::Heap => "heap",
            MemPart::Region => "region",
            MemPart::System => "system",
        }
    }
}

/// The game's memory as the host maps it (`hos_mem.c`).
pub trait GameMemory: Send + Sync {
    /// The one part `[addr, addr + len)` lies wholly in, or [`MemPart::Unmapped`] (across two parts too).
    fn part(&self, addr: u64, len: u64) -> MemPart;
    /// Every part: its start, its size and its kind.
    fn parts(&self) -> Vec<(u64, u64, MemPart)>;
    /// Copies the bytes at `addr` out: `false` when a page has no memory behind it now (never faults, never commits).
    fn copy_out(&self, addr: u64, out: &mut [u8]) -> bool;
    /// Writes the bytes at `addr`, marked for the renderer's copies as the game's own writes are: `false` when a page
    /// has no memory behind it now.
    fn copy_in(&self, addr: u64, data: &[u8]) -> bool;
    /// Where the main module's image starts.
    fn main_base(&self) -> u64;
    /// Where the main module's code ends.
    fn main_code_end(&self) -> u64;
    /// Where the heap starts.
    fn heap_base(&self) -> u64;
}

/// The files the game is served (the mods' layers over the dump's RomFS, `hos_romfs_resolve`).
pub trait ServedFiles: Send + Sync {
    /// The host file the game is served for a RomFS path, `None` when none.
    fn served(&self, rel: &str) -> Option<PathBuf>;
}

/// One post-process pass, as the gfx service describes it (`game.h`'s `GamePass`): a mod's effect, at a point of the
/// gameplay upscale or at present.
#[derive(Debug, Clone, PartialEq)]
pub struct PostPass {
    /// Stable while the pass lives.
    pub id: u64,
    /// What it is.
    pub kind: PostKind,
    /// Where it runs.
    pub point: PostPoint,
    /// Lower first at one point.
    pub order: i32,
    /// A shader's GLSL fragment source.
    pub code: Option<String>,
    /// A shader's SPIR-V, as glslang compiled it and [`PostSink::check`] took it.
    pub spirv: Option<Arc<[u32]>>,
    /// A shader's parameters block, laid out as [`ShaderInfo`] says.
    pub block: Vec<u8>,
    /// Drawn (a mod's effect switched off stays listed).
    pub enabled: bool,
    /// Moves on with each change of the parameters or the switch.
    pub revision: u32,
    /// The mod whose pass it is.
    pub owner: String,
    /// An output effect's passes, in the order they run ([`PostKind::Output`]; empty for the other kinds).
    pub steps: Vec<PostStep>,
    /// An output effect takes linear light in nits while the game presents HDR (else it runs on the SDR picture
    /// before the HDR expansion, and not at all while the game presents its own HDR).
    pub hdr: bool,
    /// When an output effect is drawn: always, or only in frames that drew the game's 3D world, or only in those
    /// that did not (a pause, the map, a loading screen, a movie).
    pub when: OutputWhen,
    /// An output effect's before/after line, a share of the width (`Effect.setSplit`): the picture as given left of
    /// it, the effect right of it. `None`: the effect over all of it.
    pub split: Option<f32>,
    /// An output effect's nits in full floats while the game presents HDR (`nitsFormat: "rgba32f"`): the picture it is
    /// given and its last pass's image (half floats on a small or integrated GPU).
    pub nits32: bool,
    /// [`PostPoint::AfterDraw`]: the program (its key) after whose draws it runs; else 0.
    pub program: u64,
}

/// When an output effect is drawn, by the frame's world (`gfx.outputEffect`'s `when`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputWhen {
    /// Every frame.
    #[default]
    Always,
    /// Frames that drew the game's 3D world (in the last 3 presents).
    World,
    /// Frames that did not.
    NoWorld,
}

impl OutputWhen {
    /// Its name in the options.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::World => "world",
            Self::NoWorld => "noWorld",
        }
    }
}

/// One pass of an output effect (`gfx.outputEffect`'s `passes`), as the renderer draws it (`game.h`'s
/// `GameOutStep`).
#[derive(Debug, Clone, PartialEq)]
pub struct PostStep {
    /// Its GLSL fragment source.
    pub code: String,
    /// Its SPIR-V, as [`PostSink::check`] took it.
    pub spirv: Arc<[u32]>,
    /// Its parameters block, laid out as its [`ShaderInfo`] says.
    pub block: Vec<u8>,
    /// The size of the image it draws (the last pass's is always the output's).
    pub size: StepSize,
    /// The format of that image (not the last pass's: the stage's).
    pub format: StepFormat,
    /// What it samples, binding by binding (binding 0 first).
    pub inputs: Vec<StepInput>,
    /// The params the renderer writes itself each frame: what, and its byte offset in the block.
    pub fills: Vec<(Fill, usize)>,
}

/// The size of an output effect pass's image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StepSize {
    /// The output picture's.
    Output,
    /// A share of the output's on each side (rounded, at least one pixel).
    Scale(f32),
    /// `lines` high, at most `max_scale` of the output's height when that is above 0 (rounded down, at least one
    /// line); as wide as the output's aspect makes it (rounded to the nearest pixel, at least one).
    Lines {
        /// Its height, before the cap.
        lines: u32,
        /// The cap, a share of the output's height (0: none).
        max_scale: f32,
    },
}

/// The format of an output effect pass's image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepFormat {
    /// Half floats: linear light or nits keep their range.
    Rgba16f,
    /// 8 bits a channel, 0 to 1: the SDR picture's own precision, a quarter of the memory.
    Rgba8,
    /// Full floats, twice a half float's memory: light whose small differences of large values a later pass needs.
    Rgba32f,
}

/// What a pass samples at one binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepInput {
    /// The image.
    pub from: InputFrom,
    /// Sampled nearest (else linear).
    pub nearest: bool,
    /// Outside the image reads opaque black (else the edge's pixel).
    pub black_edge: bool,
}

/// The image a pass samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputFrom {
    /// The pass before's (the picture for the first).
    Previous,
    /// The picture the effect is given.
    Picture,
    /// That pass's of the same effect, one before this one.
    Step(u32),
    /// The scene's depth at the render size (a `gfx.effect` at `beforeUpscale` with `inputs: ["depth"]`, binding 1).
    Depth,
}

/// A param the renderer writes into a pass's block each frame, by its name in the GLSL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// `SourceSize` (vec4): the first input's width, height and their reciprocals.
    SourceSize,
    /// `OutputSize` (vec4): this pass's image's.
    OutputSize,
    /// `FinalViewportSize` (vec4): the output picture's.
    FinalViewportSize,
    /// `hdr` (float): 1 while the pass sees linear light in nits, 0 on the SDR picture.
    Hdr,
    /// `paperWhite` (float): the nits SDR white is shown at (the Insert menu's HDR paper white; 80 in SDR).
    PaperWhite,
    /// `peakNits` (float): the display's peak the HDR picture is fitted under (the HDR peak row; 80 in SDR).
    PeakNits,
    /// `worldDrawn` (float): 1 when the frame drew the game's 3D world (in the last 3 presents), 0 in a pause, the
    /// map, a loading screen or a movie.
    WorldDrawn,
    /// `depthModel` (vec4): how a device depth `d` of the scene's goes back to a distance along the view, `y / (d -
    /// x)`, and the share of the depth image the scene fills (`z`, `w`: a `uv` times them samples it). A screen
    /// effect's with `inputs: ["depth"]` only.
    DepthModel,
}

impl Fill {
    /// Every fill, with its name and its floats.
    pub const ALL: [(Self, &'static str, usize); 8] = [
        (Self::SourceSize, "SourceSize", 4),
        (Self::OutputSize, "OutputSize", 4),
        (Self::FinalViewportSize, "FinalViewportSize", 4),
        (Self::Hdr, "hdr", 1),
        (Self::PaperWhite, "paperWhite", 1),
        (Self::PeakNits, "peakNits", 1),
        (Self::WorldDrawn, "worldDrawn", 1),
        (Self::DepthModel, "depthModel", 4),
    ];

    /// The fill a param of this name is, with the floats it must have.
    #[must_use]
    pub fn named(name: &str) -> Option<(Self, usize)> {
        Self::ALL.iter().find(|(_, n, _)| *n == name).map(|(f, _, c)| (*f, *c))
    }
}

/// One parameter of a shader's block, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderParam {
    /// Its name in the GLSL.
    pub name: String,
    /// Its byte offset in the block.
    pub offset: usize,
    /// Its floats: 1 for a float, 2 to 4 for a vector.
    pub components: usize,
}

/// What the renderer's check of a shader found (`fx_spirv_check`, `fx_spirv_source`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShaderInfo {
    /// Its parameters.
    pub params: Vec<ShaderParam>,
    /// The block's bytes.
    pub block_bytes: usize,
    /// The samplers it declares, a bit for each binding (bit 0 the picture, `scene`): a screen effect of
    /// `gfx.effect` has bit 0 alone, an output effect's pass up to 4.
    pub inputs: u32,
    /// The GLSL source the SPIR-V keeps (glslang's `-g`), `None` when it keeps none.
    pub source: Option<String>,
}

/// A pass's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PostKind {
    /// A mod's GLSL effect.
    Shader,
    /// A mod's output effect (`gfx.outputEffect`): its passes at present ([`PostPass::steps`]).
    Output,
}

/// Where in the picture's making a pass runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PostPoint {
    /// On the scene, before the upscaler.
    BeforeUpscale,
    /// After the upscaler.
    AfterUpscale,
    /// On the finished picture, the HUD included.
    Output,
    /// On a program's colour target after each of its draws ([`PostPass::program`]: `gfx.programs.afterDraw`).
    AfterDraw,
    /// At present: after the HUD, frame generation and Claysong's overlays' place, on the picture as the display takes
    /// it (an output effect's).
    Present,
}

/// What the renderer reports of a shader pass (its compile, its GPU time).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PassReport {
    /// It runs.
    pub running: bool,
    /// It was stopped (over its budget, a compile error), and why.
    pub stopped: Option<String>,
    /// It cannot run on this renderer, or not here now.
    pub unsupported: bool,
    /// Why it is not drawn here now (with `unsupported`).
    pub why: Option<String>,
    /// Its GPU time last frame, in milliseconds.
    pub gpu_ms: Option<f64>,
}

/// The renderer's state now, as `gfx.renderer()` reads it (`LsRendererStatus.render_state` and `memory_tier`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RendererFacts {
    /// The memory and quality tier the Quality preset or Auto picked, 1 Minimum to 5 Ultra (`None`: not known yet).
    pub tier: Option<u8>,
    /// It presents HDR10 (the Insert menu's HDR on, and the display takes it).
    pub hdr: bool,
    /// It presents the game's own HDR10 picture (Native HDR).
    pub native_hdr: bool,
    /// The Insert menu is open.
    pub menu_open: bool,
}

/// Where the post-process passes go: `longshot-game::post` publishes them to the renderer (`game_post_passes`).
pub trait PostSink: Send + Sync {
    /// The passes to draw from the next frame on, in place of the last list.
    fn publish(&self, passes: &[PostPass]);
    /// What the renderer last reported of a shader pass, by its id (`None`: nothing yet).
    fn report(&self, id: u64) -> Option<PassReport>;
    /// A shader's SPIR-V checked against the effects' template: its parameters and the source it keeps, or why it is
    /// refused.
    fn check(&self, spirv: &[u32]) -> Result<ShaderInfo, String>;
    /// The renderer's state now.
    fn renderer(&self) -> RendererFacts {
        RendererFacts::default()
    }
    /// The ReShade preset's before/after line, a share of the width (`None`: none): `gfx.setReShadeSplit`.
    fn reshade_split(&self, _split: Option<f32>) {}
}

/// One shape of the world layer, as the renderer draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldDraw {
    /// Its id, stable while it lives.
    pub id: u64,
    /// What it is.
    pub shape: WorldDrawShape,
    /// Its colour, RGBA 0 to 1.
    pub color: [f32; 4],
    /// A line's width, in pixels.
    pub width: f32,
    /// Hidden behind the scene (0), faded (1) or drawn over it (2).
    pub occlude: u8,
    /// Not drawn past this many metres from the eye (0: no limit).
    pub max_distance: f32,
    /// Faded over its last this many metres.
    pub fade: f32,
}

/// A billboard's image: a PNG of the mod's, decoded once when the billboard was made.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldImage {
    /// Its id, never used again for another image in a run: the renderer keeps its texture by it.
    pub id: u64,
    /// Its pixels, RGBA8, rows top first.
    pub rgba: Arc<[u8]>,
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
}

/// A mod's glTF model, read (`gfx.model`): what the renderer copies once, by its id, and draws at each
/// [`WorldDrawShape::Model`].
#[derive(Debug)]
pub struct WorldMesh {
    /// Its id, never another mesh's in a run: the renderer keeps its buffers by it.
    pub id: u64,
    /// Its vertices, triangles, parts and textures.
    pub model: content::assets::gltf::Model,
    /// Its bytes charged to its mod while anything holds it (none in a test's).
    pub charge: Option<super::models::Charge>,
}

impl PartialEq for WorldMesh {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

/// A world shape's geometry, in metres of the game's world.
#[derive(Debug, Clone, PartialEq)]
pub enum WorldDrawShape {
    /// A line from a to b.
    Line([f32; 3], [f32; 3]),
    /// An axis-aligned box from min to max.
    Box([f32; 3], [f32; 3]),
    /// A circle on the ground plane.
    Circle {
        /// Its centre.
        center: [f32; 3],
        /// Its radius.
        radius: f32,
    },
    /// A billboard facing the camera.
    Billboard {
        /// Where.
        at: [f32; 3],
        /// Its text.
        text: Option<String>,
        /// An image of the mod's.
        image: Option<WorldImage>,
        /// Its background colour.
        background: [f32; 4],
        /// Its size in metres (or pixels when `pixels`).
        size: f32,
        /// Sized in pixels on the screen, not metres in the world.
        pixels: bool,
    },
    /// A model of the mod's.
    Model {
        /// Its mesh.
        mesh: Arc<WorldMesh>,
        /// The world from its own space: 3 rows of 4, its rotation and scale, then its position.
        transform: [f32; 12],
    },
}

/// A draw's targets, as a pipeline hook by shape matches them: each `None` any.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TargetShape {
    /// The colour targets bound.
    pub colors: Option<u32>,
    /// A depth target bound.
    pub depth: Option<bool>,
    /// Square.
    pub square: Option<bool>,
    /// The width, at least (0: no bound).
    pub min_side: u32,
    /// The width, at most (0: no bound).
    pub max_side: u32,
}

/// The draws a pipeline hook changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipelineMatch {
    /// The program's, by its key.
    Program(u64),
    /// Every draw into targets of this shape.
    Shape(TargetShape),
}

/// What a program hook asks of the renderer (`game.h`'s `GameProgramHook`).
#[derive(Debug, Clone, PartialEq)]
pub enum ProgramHookKind {
    /// Note each present whether the program was drawn (`gfx.programs.watch`).
    Watch {
        /// Its key.
        program: u64,
    },
    /// A depth bias on the draws it matches (`gfx.programs.overridePipeline`): Vulkan's constant, slope and clamp
    /// factors, added to the game's or (`replace`) in their place.
    Pipeline {
        /// The draws.
        draws: PipelineMatch,
        /// The constant factor.
        constant: f32,
        /// The slope factor.
        slope: f32,
        /// The clamp.
        clamp: f32,
        /// In place of the game's.
        replace: bool,
    },
    /// A curve in place of a tone map fit's, in every fragment program of the fit's shape whose code holds the `find`
    /// constants (`gfx.programs.patchCurve`; [`super::curve`]).
    Curve {
        /// The constants each program it takes holds; the first two each channel's fit's multiply-add.
        find: Arc<[f32]>,
        /// The luminance weights that tell the channels apart: red, green, blue.
        weights: [f32; 3],
        /// The curve, `game.h`'s words (4 an operation, [`super::curve::encode`]).
        ops: Arc<[u32]>,
    },
    /// One float word of a uniform buffer of the program scaled where positive, by `factor` (`power` 1) or its
    /// reciprocal (-1), as it is uploaded (`gfx.programs.scaleConstant`).
    Constant {
        /// Its key.
        program: u64,
        /// The buffer, 3 to 18 (the shaders' `c3`...).
        buffer: u32,
        /// The word in it.
        word: u32,
        /// The factor.
        factor: f32,
        /// 1, or -1 for a word holding a reciprocal.
        power: i32,
    },
    /// The program's first colour target blended with its own last result after each of its draws
    /// (`gfx.programs.blendHistory`).
    History {
        /// Its key.
        program: u64,
        /// The last result's share, above 0 and at most 0.95.
        weight: f32,
        /// The neighbourhood bounding the last result, 1 to 4; 0 none.
        radius: u32,
        /// The channels blended: bit 0 R to bit 3 A.
        channels: u32,
    },
}

/// One program hook, as the renderer takes it.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgramHook {
    /// Stable while it lives.
    pub id: u64,
    /// The mod whose hook it is.
    pub owner: String,
    /// What it asks.
    pub kind: ProgramHookKind,
}

/// Where the program hooks go: `longshot-game::programs` publishes them to the renderer (`game_program_hooks`) and
/// keeps what it reports of the watched programs (`game_programs_seen`).
pub trait ProgramSink: Send + Sync {
    /// The hooks to apply from the next draw on, in place of the last list.
    fn publish(&self, hooks: &[ProgramHook]);
    /// The presents since a watched program was last drawn (0: in the last; `None`: never, or not reported yet).
    fn seen(&self, program: u64) -> Option<u64>;
}

/// Where the controller speaker's routes go (`audio.routeToPad`): `longshot-game::pad_routes` keeps them for the host,
/// which reads the player's sound archives and routes each sound it finds (`game.h`'s `game_pad_route_*`).
pub trait PadRouteSink: Send + Sync {
    /// The routes from now on, in the order they were made, in place of the last list.
    fn publish(&self, routes: &[super::pad_routes::PadRoute]);
}

/// Where the world layer goes: the renderer draws it in the scene.
pub trait WorldSink: Send + Sync {
    /// The shapes to draw from the next frame on, in place of the last list.
    fn publish(&self, shapes: &[WorldDraw]);
}

/// The audio mix's output: the host's audio bus, which takes the mods' mixed frames (`hos_audio_bus`).
pub trait AudioOut: Send + Sync {
    /// The output's sample rate, in Hz.
    fn rate(&self) -> u32;
    /// Whether the game's sub mixes are known as groups (music, effects, voices) in this build.
    fn groups_known(&self) -> bool;
    /// A group's gain from now (1 is as the game plays it), faded over `fade_s` seconds.
    fn set_group_gain(&self, group: u8, gain: f32, fade_s: f32);
}

/// Decodes a mod's Ogg Vorbis file whole (at most [`super::audio_mix::FILE_MAX`]), on the audio service's decoding
/// thread. The decoder is the host's (`longshot-game`'s, over lewton): `api` takes no codec crate; WAV it reads itself.
pub trait AudioDecode: Send + Sync {
    /// The file's samples (1 or 2 channels, more mixed down to 2, at its own rate: the mixer resamples), or why not. A
    /// result of more than `max_bytes` (2 a sample) is refused, before its samples are made when the file says its
    /// length.
    fn decode(&self, bytes: &[u8], max_bytes: usize) -> Result<Pcm, String>;
}

/// What a streamed file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamInfo {
    /// The channels it gives: 1 or 2 (a file of more is mixed down to 2).
    pub channels: u8,
    /// Its rate, Hz (8000 to 192000).
    pub rate: u32,
    /// Its length in frames, as its last page says; `None` when that says none.
    pub frames: Option<u64>,
}

/// Opens streamed sounds (`audio.load(path, { stream: true })`): the host's (`longshot-game`'s, over lewton).
pub trait AudioStreams: Send + Sync {
    /// A streamed file checked (Ogg Vorbis, 8000 to 192000 Hz): a decoder over its bytes, or why not.
    fn open(&self, file: Arc<[u8]>) -> Result<Box<dyn StreamDecoder>, String>;
}

/// One streamed voice's decoder, used by the decoding thread alone.
pub trait StreamDecoder: Send {
    /// Its channels, rate and length.
    fn info(&self) -> StreamInfo;
    /// Up to `frames` frames, interleaved (`info().channels` a frame) at its own rate, appended to `out`: how many (0
    /// at its end).
    fn read(&mut self, out: &mut Vec<i16>, frames: usize) -> Result<usize, String>;
    /// Back to its start (a looping voice).
    fn rewind(&mut self) -> Result<(), String>;
}

/// One read of the game's data as the mods left it (`content.read`), named and checked by the service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadJob {
    /// A row of a table (`RSDB/<table>`), by its key.
    Row {
        /// The table's name (`ActorInfo`).
        table: String,
        /// The row's key.
        key: String,
    },
    /// A text by its label, in a language's text archive.
    Text {
        /// The archive's language code (`USen`), or the game's own language when `None`.
        language: Option<String>,
        /// The message file (`ActorMsg/Enemy.msbt`).
        file: String,
        /// The label.
        label: String,
        /// With its tags, as content.text writes them.
        tags: bool,
    },
    /// An actor's name.
    ActorName {
        /// The language, as for a text.
        language: Option<String>,
        /// The actor.
        actor: String,
        /// With its tags.
        tags: bool,
    },
    /// A map's place name.
    MapName {
        /// The language.
        language: Option<String>,
        /// The map.
        map: String,
        /// With its tags.
        tags: bool,
    },
    /// An actor's component's values, from its pack.
    Component {
        /// The actor.
        actor: String,
        /// The component's reference (`Life`).
        name: String,
    },
    /// A map's placements, filtered.
    Placements {
        /// The map.
        map: String,
        /// Only those with this parameter.
        param: Option<String>,
        /// Only this actor's.
        actor: Option<String>,
    },
}

/// The bytes of a part of an answer a reader sends in parts, about (a part ends after the member that passes them).
pub const PART_BYTES: usize = 64 << 10;
/// A reader sending parts waits while the parts settled and not yet handed to the mods pass this many bytes.
pub const PART_WAIT_BYTES: usize = 8 << 20;

/// Why a reader's answer in parts stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartStop {
    /// The promise was let go (its mod stopped): the read stops, and nothing settles.
    Gone,
    /// The part was refused (it is no value), with why: the read fails.
    Refused(String),
}

/// Where a reader sends an answer in parts, so no one large answer (a map's placements) is parsed whole on the main
/// thread (`api::call::Settlements::part`).
pub trait PartSink {
    /// One part: a JSON array's text whose members follow the parts before it; `last` resolves the promise with every
    /// part's members. Waits while more than [`PART_WAIT_BYTES`] wait to be handed to the mods.
    fn part(&mut self, json: &str, last: bool) -> Result<(), PartStop>;
}

/// What `content.read` reads with: the files the layers serve, decompressed (the host's zstd), read through
/// `content::read`. Called on the service's reader thread.
pub trait ContentReader: Send + Sync {
    /// The read's answer as a structured value's JSON text (`None`: null, nothing of that name), or why it failed:
    /// `Err((class, message))` with `class` an `ArgumentError` for a name the game has not (no table, no archive of
    /// that language) or a `HostError` for a file that cannot be read.
    fn read(&self, job: &ReadJob) -> Result<Option<String>, (crate::error::ErrorClass, String)>;

    /// The read's answer sent in parts through `out`, for a job whose answer is an array it makes in parts (a map's
    /// placements): `Some(Ok(true))` sent (its last part, or stopped as `out` said), `Some(Ok(false))` nothing of that
    /// name (null), `Some(Err(..))` why it failed (the parts before it dropped); `None` when it reads that job whole
    /// ([`ContentReader::read`]).
    fn read_parts(
        &self,
        job: &ReadJob,
        out: &mut dyn PartSink,
    ) -> Option<Result<bool, (crate::error::ErrorClass, String)>> {
        let _ = (job, out);
        None
    }
}

/// A mod's serial hook site reached on the game's main thread, told there and then (game/DESIGN.md, "Serial in-place
/// listeners and engine rows"): `longshot-game` takes the main thread's token from `phase::in_place` and the runtime
/// without waiting, and calls [`super::Services::visit_now`]. Called on the thread that reached the site, once the
/// hooks have seen it is the acquire phase's.
pub trait InPlace: Send + Sync {
    /// Row `row`'s visit (a slot's first row: its whole chain) told now: the site's answer, `visit` holding the values
    /// to write back and the answer passed on. `None`: missed (inside the phase's run, inside another visit, or the
    /// runtime in use further up this thread: a script's host call reached the game's code), not told, answering 0.
    fn visit(&self, row: usize, visit: &mut super::hooks::HookVisit) -> Option<game_sites::modsite::Answer>;
}

/// The game's own item icons, for `<Icon item>` (`images.rs`): an item's icon in the pause menu's textures, a mod's
/// new item's too (the file the game is served), made RGBA8 by the renderer's decoder. Called on the images' thread;
/// the pixels go to the renderer alone, never to a script.
pub trait ItemIcons: Send + Sync {
    /// The icon of the item `item` (an actor's name, checked by the caller): its width, height and RGBA8 pixels, or
    /// why there is none.
    fn icon(&self, item: &str) -> Result<(u32, u32, Vec<u8>), String>;
}

/// What the renderer draws of what mods ask of it. A feature it does not draw is absent (`has()` false, its calls
/// NotAvailableError) and a prompt is not asked, rather than a mod waiting for ever for what no one shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drawn {
    /// The Mods tab draws the permission prompt and the player answers it (`game.h`'s `GameModsSnapshot.prompt`,
    /// `game_mod_prompt_answer`): mods may be asked for permissions (`permissions.request`, a switch-on's, a start's).
    pub prompts: bool,
    /// The renderer runs a mod's shader passes (`GAME_PASS_SHADER`) and reports them (`game_post_report`):
    /// `gfx.effect`.
    pub effects: bool,
    /// The renderer draws the world layer (`game_world_draws`): `gfx.world`.
    pub world: bool,
    /// The renderer draws the world layer's models (`game_world_models`): `gfx.model` and `gfx.world.model`.
    pub models: bool,
    /// The renderer applies the program hooks (`game_program_hooks`, `game_programs_seen`): `gfx.programs`.
    pub programs: bool,
}

/// One cheat a folder brings, as the Mods tab lists it (the cheats system mod's list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheatLine {
    /// Its name.
    pub name: String,
    /// The folder of the mod that brings it.
    pub folder: String,
    /// Why it is not supported (`""` it is).
    pub note: String,
    /// 0 a heading, 1 a data cheat (switched), 2 a master code, 3 not supported.
    pub kind: u8,
    /// It runs.
    pub on: bool,
}

/// The Mods tab's side of the game (`longshot-game`): the loader's snapshot, its edits, the map's reload, the
/// restart, the cheats; for `claysong/mods-host`.
pub trait ModsTabHost: Send + Sync {
    /// The newest snapshot of the tab (`reading`: it is open, its rows built again each frame while it is).
    fn snapshot(&self, reading: bool) -> Arc<crate::loader::TabSnapshot>;
    /// The game holds a channel to Claysong Builder.
    fn builder(&self) -> bool;
    /// The Safe start: 0 none, 1 set for the game (`HOS_NO_MODS`), 2 the builder's for this start.
    fn safe_start(&self) -> u8;
    /// The sandbox off or partial, in words (empty: the game is confined whole), for the tab's first line.
    fn sandbox(&self) -> String {
        String::new()
    }
    /// An edit queued for the loader's next acquire phase.
    fn edit(&self, e: crate::loader::Edit);
    /// The map reloaded (the list's Reload the map): whether it was asked.
    fn reload_map(&self) -> bool;
    /// Everything saved and the game started again now (the menu's Restart).
    fn restart(&self);
    /// The cheats the folders bring, in the list's order.
    fn cheats(&self) -> Vec<CheatLine>;
    /// A data cheat switched, at the cheats mod's next frame.
    fn cheat_set(&self, index: usize, on: bool);
}

/// The host's parts the services use, each optional.
#[derive(Clone, Default)]
pub struct Hosts {
    /// The game's memory map.
    pub memory: Option<Arc<dyn GameMemory>>,
    /// The files the game is served.
    pub files: Option<Arc<dyn ServedFiles>>,
    /// The post-process passes' sink.
    pub post: Option<Arc<dyn PostSink>>,
    /// The world layer's sink.
    pub world: Option<Arc<dyn WorldSink>>,
    /// The program hooks' sink.
    pub programs: Option<Arc<dyn ProgramSink>>,
    /// The controller speaker's routes' sink.
    pub pad: Option<Arc<dyn PadRouteSink>>,
    /// The audio mix's output.
    pub audio: Option<Arc<dyn AudioOut>>,
    /// The Ogg Vorbis decoder, for sounds decoded whole.
    pub decode: Option<Arc<dyn AudioDecode>>,
    /// The Ogg Vorbis streams, for streamed sounds.
    pub streams: Option<Arc<dyn AudioStreams>>,
    /// The reader of the game's data, for `content.read`.
    pub reader: Option<Arc<dyn ContentReader>>,
    /// The mods' serial sites told in place (none: every visit is told at the next frame).
    pub in_place: Option<Arc<dyn InPlace>>,
    /// Where UI goes (none: no UI thread, `claysong/ui` not available).
    pub ui: Option<Arc<dyn super::ui::UiSink>>,
    /// The game's item icons, for `<Icon item>`.
    pub icons: Option<Arc<dyn ItemIcons>>,
    /// What the renderer draws of the mods' asks (nothing: [`Drawn::default`]).
    pub drawn: Drawn,
    /// The Mods tab, for `claysong/mods-host`.
    pub mods_tab: Option<Arc<dyn ModsTabHost>>,
    /// The screen effects' compiler: a mod's `.glsl` to SPIR-V when the mod asks for the effect (none: a mod's effects
    /// are refused, the system mods' prebuilt ones aside).
    pub shaders: Option<Arc<dyn ShaderCompiler>>,
    /// The settings as this run started with them (none: the start's are taken to be today's).
    pub at_start: Option<Arc<dyn SettingsAtStart>>,
}

/// The game's settings as this run started with them, beside today's (`longshot-game`'s snapshots): what a setting
/// that applies at the next start runs with, and which of them changed since. Any thread.
pub trait SettingsAtStart: Send + Sync {
    /// A native setting's whole-number value at the start (the snapshot's field), `None` for one it has none of.
    fn int_at_start(&self, key: &str) -> Option<i64>;
    /// Which of `keys` hold another value now than at the start (an output size by its width and height).
    fn changed_since_start(&self, keys: &[&str]) -> Vec<String>;
    /// Whether the mods' order or switches changed since the start.
    fn mods_changed(&self) -> bool;
    /// A number that moves on with every change of the settings now (the options file's snapshot made again), for
    /// what is worked out from them to be kept until it does; `None`: not told (worked out each time).
    fn revision(&self) -> Option<u64> {
        None
    }
    /// The Output resolution's size at the start and now (`(0, 0)` the game's own), `None` with no snapshot.
    fn output_sizes(&self) -> Option<((u32, u32), (u32, u32))> {
        None
    }
    /// Whether the Output resolution takes no live preview this run: handheld at the start, or the size the
    /// run's (`LONGSHOT_SET`).
    fn preview_held(&self) -> bool {
        true
    }
    /// The options file written now, if a write is owed (Restart now: before the game closes).
    fn save_now(&self) {}
    /// The controls' lines (`pad_`/`key_`) and the Layout preset written as the host holds the bindings now (a bind
    /// made in the menu).
    fn controls_changed(&self) {}
    /// Dynamic resolution as its row shows it (a view of the Render resolution and the Upscaler); `None`: no options
    /// file (the fake game's: the row's own run value).
    fn dynamic_resolution(&self) -> Option<bool> {
        None
    }
    /// Dynamic resolution turned on or off: the Render resolution's and the Upscaler's lines set. False: no options
    /// file.
    fn set_dynamic_resolution(&self, _on: bool) -> bool {
        false
    }
    /// How many times Auto (this PC) set its rows this run (a first start, or the hardware changed): each time, the
    /// rows it changed that take a restart count as the player's Later ([`super::menu_flow::MenuFlow::auto_set`]).
    fn auto_count(&self) -> u32 {
        0
    }
    /// Set up for a weak laptop pressed: its rows set as a preset of the game's (Minimum's and lighter still). False: no
    /// options file.
    fn weak_laptop(&self) -> bool {
        false
    }
    /// Whether Set up for a weak laptop was applied this run (its row says so).
    fn laptop_applied(&self) -> bool {
        false
    }
}

/// A mod's screen effect compiled from its GLSL (the `effect-compiler` crate): a fragment shader for Vulkan 1.0 that
/// keeps its source. Any thread.
pub trait ShaderCompiler: Send + Sync {
    /// `source`, the file named `file_name` (its own name, no folder), as SPIR-V words; else the compiler's errors,
    /// one a line (`line: error: why`, or ` why` with no place).
    fn compile(&self, source: &str, file_name: &str) -> Result<Vec<u32>, String>;
}

impl super::Services {
    /// The host's parts, given once at start by `longshot-game`.
    pub fn set_hosts(&self, hosts: Hosts) {
        self.perms.borrow_mut().set_prompts_drawn(hosts.drawn.prompts);
        *self.hosts.borrow_mut() = hosts;
    }

    pub(crate) fn hosts(&self) -> Hosts {
        self.hosts.borrow().clone()
    }
}
